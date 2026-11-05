// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::overlay::argument::{Argument, Proto};
use crate::room::Room;
use socket2::{Domain, SockAddr, Socket, Type};
use std::borrow::Cow;
use std::mem::MaybeUninit;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

pub mod guest;
pub mod host;

pub use guest::run_guest;
pub use host::run_host;

/// Standard mesh flags shared by both hosts and guests. Listener ports are 0 so
/// EasyTier picks free UDP/TCP ports for peer connections.
fn mesh_arguments(room: &Room, public_servers: &[String]) -> Vec<Argument> {
    let mut args = Vec::with_capacity(32);
    args.push(Argument::NetworkName(Cow::Owned(room.network.clone())));
    args.push(Argument::NetworkSecret(Cow::Owned(room.secret.clone())));
    for server in public_servers {
        args.push(Argument::PublicServer(Cow::Owned(server.clone())));
    }
    args.extend_from_slice(&[
        Argument::NoTun,
        Argument::Compression(Cow::Borrowed("zstd")),
        Argument::MultiThread,
        Argument::LatencyFirst,
        Argument::EnableKcpProxy,
        Argument::Listener {
            address: SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)),
            proto: Proto::Udp,
        },
        Argument::Listener {
            address: SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)),
            proto: Proto::Tcp,
        },
        // Listeners bind ephemeral ports (port 0), so host and guest that happen
        // to run on the same machine cannot collide (e.g. both binding 11010).
        // Keep both ends dialable: with `--p2p-only` peers refuse relay, so a
        // data tunnel can only form over a direct P2P connection, which needs at
        // least one endpoint that accepts an inbound dial. Never use
        // `--no-listener` here; it turns a node into a dial-out-only client and
        // makes it unreachable for p2p-only peers behind NAT.
        Argument::P2POnly,
    ]);
    args
}

/// How long one Minecraft handshake probe may take. Bounded so a hung port
/// cannot stall the caller (e.g. a monitor thread) for a long time.
const MC_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Probes whether something accepts the Minecraft legacy server-list handshake
/// (`0xFE`, answered by `0xFF`) on the loopback interface at `port`. The
/// caller decides how often to run this; it never sleeps on its own.
pub fn check_mc_conn(port: u16) -> bool {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    socket.set_read_timeout(Some(MC_PROBE_TIMEOUT)).unwrap();
    socket.set_write_timeout(Some(MC_PROBE_TIMEOUT)).unwrap();

    let handshake = socket
        .connect_timeout(
            &SockAddr::from(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)),
            MC_PROBE_TIMEOUT,
        )
        .is_ok()
        && socket.send(&[0xFE]).is_ok();

    let mut byte: [MaybeUninit<u8>; 1] = [MaybeUninit::uninit(); 1];
    handshake
        && matches!(socket.recv(&mut byte), Ok(size) if size >= 1)
        && unsafe { byte[0].assume_init() } == 0xFF
}
