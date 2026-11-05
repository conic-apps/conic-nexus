// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::logline;
use crate::wire::TIMEOUT;
use socket2::{Domain, SockAddr, Socket, Type};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{io, thread};

/// A scaffolding request handler.
pub type HandleFn = dyn Fn(&[u8], Vec<u8>) -> io::Result<super::PacketResponse> + Send + Sync;

/// A handler registered for one `namespace:path` pair.
pub struct RegisteredHandler {
    namespace: &'static str,
    path: &'static str,
    function: Box<HandleFn>,
}

impl RegisteredHandler {
    pub fn new(
        namespace: &'static str,
        path: &'static str,
        function: impl Fn(&[u8], Vec<u8>) -> io::Result<super::PacketResponse> + Send + Sync + 'static,
    ) -> RegisteredHandler {
        RegisteredHandler {
            namespace,
            path,
            function: Box::new(function),
        }
    }
}

/// The scaffolding TCP server: an accept loop that hands every connection to
/// its own thread, reads one request frame, and replies with one response.
pub struct ScaffoldServer {
    shutdown: Arc<AtomicBool>,
    port: u16,
}

impl ScaffoldServer {
    pub fn start(
        handlers: Vec<RegisteredHandler>,
        requested: u16,
    ) -> io::Result<(u16, ScaffoldServer)> {
        let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
        socket.set_reuse_address(true)?;
        socket.bind(&SockAddr::from(SocketAddrV4::new(
            Ipv4Addr::UNSPECIFIED,
            requested,
        )))?;
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        socket.listen(128)?;

        let port = socket.local_addr()?.as_socket().unwrap().port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&shutdown);
        let handlers = Arc::new(handlers);

        thread::spawn(move || {
            let listener: TcpListener = socket.into();
            loop {
                if flag.load(Ordering::Acquire) {
                    break;
                }
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            || error.kind() == io::ErrorKind::TimedOut =>
                    {
                        continue;
                    }
                    Err(error) => {
                        logline!("Scaffold", "accept failed: {error}");
                        continue;
                    }
                };
                if flag.load(Ordering::Acquire) {
                    break;
                }
                let handlers = Arc::clone(&handlers);
                thread::spawn(move || {
                    loop {
                        if let Err(error) = serve(&mut stream, &handlers) {
                            logline!("Scaffold", "connection closed: {error}");
                            break;
                        }
                    }
                });
            }
        });

        Ok((port, ScaffoldServer { shutdown, port }))
    }

    pub fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Release);
        // Knock the accept loop out of a blocking accept() right away.
        let _ = TcpStream::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port));
    }
}

/// Reads and answers a single request frame: `[kind-len][kind][body-len][body]`
/// in, `[status][body-len][body]` out.
fn serve(stream: &mut TcpStream, handlers: &[RegisteredHandler]) -> io::Result<()> {
    let mut kind_len = [0u8; 1];
    stream.read_exact(&mut kind_len)?;
    let mut kind = vec![0u8; kind_len[0] as usize];
    stream.read_exact(&mut kind)?;
    let kind = String::from_utf8(kind)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let mut parts = kind.splitn(3, ':');
    let (Some(namespace), Some(path)) = (parts.next(), parts.next()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "request kind must be `namespace:path`",
        ));
    };

    let mut body_len = [0u8; 4];
    stream.read_exact(&mut body_len)?;
    let mut body = vec![0u8; u32::from_be_bytes(body_len) as usize];
    stream.read_exact(&mut body)?;

    let handle = handlers
        .iter()
        .find(|registered| registered.namespace == namespace && registered.path == path)
        .map(|registered| registered.function.as_ref())
        .unwrap_or(&unknown_handle);

    let (status, mut data) = match handle(&body, Vec::with_capacity(64)) {
        Ok(super::PacketResponse::Ok { data }) => (0, data),
        Ok(super::PacketResponse::Fail { status, data }) => (status, data),
        Err(error) => (255, format!("{error:?}").into_bytes()),
    };

    let mut frame = Vec::with_capacity(5 + data.len());
    frame.push(status);
    frame.extend_from_slice(&(data.len() as u32).to_be_bytes());
    frame.append(&mut data);

    stream.write_all(&frame)?;
    stream.flush()
}

fn unknown_handle(_: &[u8], mut data: Vec<u8>) -> io::Result<super::PacketResponse> {
    data.extend_from_slice(b"Requested protocol hasn't been implemented.");
    super::PacketResponse::fail(255, data)
}
