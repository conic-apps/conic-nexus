// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::addresses::local_addresses;
use crate::logline;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

/// Advertises a virtual LAN Minecraft server on the LAN-discovery multicast
/// groups so that `MinecraftScanner` (and any other server-lister) can find it.
pub struct FakeServer {
    pub port: u16,
    _keepalive: mpsc::Sender<()>,
}

impl FakeServer {
    pub fn create(port: u16, motd: String) -> FakeServer {
        let (tx, rx) = mpsc::channel::<()>();
        std::thread::spawn(move || announce(port, motd, rx));
        FakeServer {
            port,
            _keepalive: tx,
        }
    }
}

fn announce(port: u16, motd: String, signal: Receiver<()>) {
    static V4_GROUP: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 2, 60)), 4445);
    static V6_GROUP: SocketAddr = SocketAddr::new(
        IpAddr::V6(Ipv6Addr::new(0xFF75, 0x230, 0, 0, 0, 0, 0, 0x60)),
        4445,
    );

    let sockets: Vec<(UdpSocket, &'static SocketAddr)> = local_addresses()
        .iter()
        .filter_map(|address| -> Option<(UdpSocket, &'static SocketAddr)> {
            let socket = UdpSocket::bind((*address, 0)).ok()?;
            let target = match address {
                IpAddr::V4(_) => {
                    socket.set_broadcast(true).ok()?;
                    socket.set_multicast_ttl_v4(4).ok()?;
                    socket.set_multicast_loop_v4(true).ok()?;
                    &V4_GROUP
                }
                IpAddr::V6(_) => {
                    socket.set_multicast_loop_v6(true).ok()?;
                    &V6_GROUP
                }
            };
            Some((socket, target))
        })
        .collect();

    let payload = format!("[MOTD]{motd}[/MOTD][AD]{port}[/AD]");

    loop {
        if matches!(signal.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
            break;
        }
        for (socket, target) in &sockets {
            if let Err(error) = socket.send_to(payload.as_bytes(), target) {
                logline!("FakeServer", "cannot announce to {target}: {error}");
            }
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
}
