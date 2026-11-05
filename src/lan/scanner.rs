// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::addresses::local_addresses;
use crate::logline;
use socket2::{Domain, SockAddr, Socket, Type};
use std::io;
use std::mem::MaybeUninit;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};
use std::str::FromStr;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};
use std::{mem, thread};

/// Passively listens on the Minecraft LAN-discovery multicast group and
/// records every announced server whose MOTD passes the caller's filter.
pub struct MinecraftScanner {
    ports: Arc<Mutex<Vec<u16>>>,
    _keepalive: mpsc::Sender<()>,
}

impl MinecraftScanner {
    pub fn create<F>(accept: F) -> MinecraftScanner
    where
        F: Fn(&str) -> bool + Send + 'static,
    {
        let (tx, rx) = mpsc::channel::<()>();
        let ports = Arc::new(Mutex::new(Vec::new()));

        let sink = Arc::clone(&ports);
        thread::spawn(move || {
            if let Err(error) = listen(rx, sink, accept) {
                logline!("Scanner", "cannot scan: {error}");
            }
        });

        MinecraftScanner {
            ports,
            _keepalive: tx,
        }
    }

    pub fn get_ports(&self) -> Vec<u16> {
        self.ports.lock().unwrap().clone()
    }
}

fn listen<F>(signal: Receiver<()>, output: Arc<Mutex<Vec<u16>>>, accept: F) -> io::Result<()>
where
    F: Fn(&str) -> bool + Send + 'static,
{
    let sockets: Vec<Socket> = local_addresses()
        .iter()
        .filter_map(|address| {
            let socket = match address {
                IpAddr::V4(ip) => {
                    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None).ok()?;
                    socket.set_reuse_address(true).ok()?;
                    socket
                        .bind(&SockAddr::from(SocketAddrV4::new(*ip, 4445)))
                        .ok()?;
                    socket
                        .join_multicast_v4(
                            &Ipv4Addr::from_str("224.0.2.60").unwrap(),
                            &Ipv4Addr::UNSPECIFIED,
                        )
                        .ok()?;
                    socket
                }
                IpAddr::V6(ip) => {
                    let socket = Socket::new(Domain::IPV6, Type::DGRAM, None).ok()?;
                    socket.set_only_v6(true).ok()?;
                    socket.set_reuse_address(true).ok()?;
                    socket
                        .bind(&SockAddr::from(SocketAddrV6::new(*ip, 4445, 0, 0)))
                        .ok()?;
                    socket
                        .join_multicast_v6(&Ipv6Addr::from_str("FF75:230::60").unwrap(), 0)
                        .ok()?;
                    socket
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_millis(500)))
                .ok()?;
            Some(socket)
        })
        .collect();

    logline!(
        "Scanner",
        "listening on {} socket(s) for LAN announcements",
        sockets.len()
    );

    let mut buffer: [MaybeUninit<u8>; 8192] = [const { MaybeUninit::uninit() }; 8192];
    let mut seen: Vec<(u16, SystemTime)> = Vec::new();

    loop {
        let mut dirty = false;

        if matches!(signal.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
            return Ok(());
        }

        let now = SystemTime::now();
        for i in (0..seen.len()).rev() {
            let expired = now
                .duration_since(seen[i].1)
                .is_ok_and(|age| age.as_millis() >= 5_000);
            if expired {
                dirty = true;
                seen.remove(i);
            }
        }

        for socket in &sockets {
            let Ok((length, _)) = socket.recv_from(&mut buffer) else {
                continue;
            };
            // SAFETY: `length` bytes have been initialized by recv_from.
            let bytes = unsafe { mem::transmute::<&[MaybeUninit<u8>], &[u8]>(&buffer[..length]) };
            let text = String::from_utf8_lossy(bytes);

            let Some(between) = extract(&text, "[MOTD]", "[/MOTD]") else {
                continue;
            };
            if !accept(between) {
                continue;
            }

            let Some(port_text) = extract(&text, "[AD]", "[/AD]") else {
                continue;
            };
            let Ok(port) = port_text.parse::<u16>() else {
                continue;
            };

            let mut existed = false;
            for i in 0..seen.len() {
                if seen[i].0 == port {
                    existed = true;
                    seen.remove(i);
                    break;
                }
            }
            seen.push((port, SystemTime::now()));
            if !existed {
                dirty = true;
            }
            break;
        }

        if dirty {
            let mut output = output.lock().unwrap();
            output.clear();
            output.extend(seen.iter().map(|(port, _)| *port));
            logline!(
                "Scanner",
                "announced servers now: [{}]",
                seen.iter()
                    .map(|(port, _)| port.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
}

fn extract<'a>(text: &'a str, open: &str, close: &str) -> Option<&'a str> {
    let begin = text.find(open)? + open.len();
    let end = text.find(close)?;
    (end > begin).then(|| &text[begin..end])
}
