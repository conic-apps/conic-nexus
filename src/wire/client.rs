// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::logline;
use crate::wire::{PacketResponse, TIMEOUT};
use socket2::{Domain, SockAddr, Socket, Type};
use std::io;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

/// How long the TCP connect + RPC handshake may take. Bounded so that probing
/// an unreachable host cannot stall the caller for the full steady-state
/// timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// One in-flight request: the fully-encoded frame plus the callback to answer.
struct Request {
    frame: Vec<u8>,
    answer: Box<dyn FnOnce(Option<PacketResponse>) + Send + 'static>,
}

/// A synchronous request/response client to the scaffolding server.
///
/// A single worker thread owns the TCP socket; callers enqueue frames through
/// the channel and block until the matching response (or the death of the
/// connection) arrives.
pub struct ScaffoldClient {
    queue: mpsc::Sender<Request>,
    alive: Arc<AtomicBool>,
}

impl ScaffoldClient {
    pub fn open(address: IpAddr, port: u16) -> io::Result<ScaffoldClient> {
        let mut socket = Socket::new(
            match address {
                IpAddr::V4(_) => Domain::IPV4,
                IpAddr::V6(_) => Domain::IPV6,
            },
            Type::STREAM,
            None,
        )?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        socket.connect_timeout(
            &SockAddr::from(SocketAddr::new(address, port)),
            CONNECT_TIMEOUT,
        )?;

        let (queue, receiver) = mpsc::channel::<Request>();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_check = Arc::clone(&alive);

        thread::spawn(move || {
            for request in receiver {
                let response = exchange(&mut socket, request.frame);
                if let Err(error) = response {
                    logline!("ScaffoldClient", "session closed: {error}");
                    alive_check.store(false, Ordering::Release);
                    (request.answer)(None);
                    return;
                }
                (request.answer)(Some(response.unwrap()));
            }
        });

        Ok(ScaffoldClient { queue, alive })
    }

    /// Whether the worker thread still owns a live connection.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// Sends `kind` with a body produced by `encode`, then waits for the reply.
    /// `cancelled` is polled while waiting so a caller losing its capture can
    /// abort an in-flight request promptly. Returns `None` if the peer failed
    /// the request, the session died, or the caller cancelled.
    pub fn call(
        &self,
        kind: (&str, &str),
        encode: impl FnOnce(&mut Vec<u8>),
        cancelled: impl Fn() -> bool,
    ) -> Option<PacketResponse> {
        let (answer_tx, answer_rx) = mpsc::channel();
        let frame = build_frame(kind, encode);
        self.queue
            .send(Request {
                frame,
                answer: Box::new(move |value| {
                    let _ = answer_tx.send(value);
                }),
            })
            .ok()?;

        loop {
            match answer_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Some(response)) => return Some(response),
                Ok(None) => return None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(mpsc::RecvTimeoutError::Timeout) if cancelled() => {
                    logline!(
                        "ScaffoldClient",
                        "{}:{} aborted: caller lost capture",
                        kind.0,
                        kind.1
                    );
                    return None;
                }
                Err(mpsc::RecvTimeoutError::Timeout) if !self.alive.load(Ordering::Acquire) => {
                    logline!(
                        "ScaffoldClient",
                        "{}:{} failed: session has closed",
                        kind.0,
                        kind.1
                    );
                    return None;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// Sends `kind` and normalizes the reply: returns the payload bytes for a
    /// successful call, or `None` for a failure, a closed session, or a
    /// cancellation. See [`Self::call`] for `cancelled`.
    pub fn call_ok(
        &self,
        kind: (&str, &str),
        encode: impl FnOnce(&mut Vec<u8>),
        cancelled: impl Fn() -> bool,
    ) -> Option<Vec<u8>> {
        match self.call(kind, encode, cancelled)? {
            PacketResponse::Ok { data } => Some(data),
            PacketResponse::Fail { status, data } => {
                logline!(
                    "ScaffoldClient",
                    "{}:{} rejected with status {status}: {}",
                    kind.0,
                    kind.1,
                    String::from_utf8_lossy(&data)
                );
                None
            }
        }
    }
}

/// Writes the frame and reads the response frame on a single connection.
fn exchange(socket: &mut Socket, frame: Vec<u8>) -> io::Result<PacketResponse> {
    socket.write_all(&frame)?;
    socket.flush()?;
    drop(frame);

    let mut header = [0u8; 5];
    socket.read_exact(&mut header)?;
    let status = header[0];
    let body_len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; body_len];
    socket.read_exact(&mut body)?;

    Ok(if status == 0 {
        PacketResponse::Ok { data: body }
    } else {
        PacketResponse::Fail { status, data: body }
    })
}

/// Encodes `[kind-len][kind][body-len][body]`.
fn build_frame(kind: (&str, &str), encode: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut frame = Vec::with_capacity(kind.0.len() + kind.1.len() + 1 + 4);
    frame.push((kind.0.len() + kind.1.len() + 1) as u8);
    frame.extend_from_slice(kind.0.as_bytes());
    frame.push(b':');
    frame.extend_from_slice(kind.1.as_bytes());

    let body_at = frame.len();
    frame.extend_from_slice(&0u32.to_be_bytes());
    encode(&mut frame);
    let body_len = (frame.len() - body_at - 4) as u32;
    frame[body_at..body_at + 4].copy_from_slice(&body_len.to_be_bytes());
    frame
}
