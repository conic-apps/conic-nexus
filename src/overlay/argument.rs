// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::borrow::Cow;
use std::net::{Ipv4Addr, SocketAddr};

type CowString = Cow<'static, str>;

/// A single TCP/UDP port-forwarding rule handed to the EasyTier CLI.
#[derive(Clone, Debug)]
pub struct PortForward {
    pub local: SocketAddr,
    pub remote: SocketAddr,
    pub proto: Proto,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    pub fn name(&self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
        }
    }
}

/// A command-line switch for `easytier-core`. Kept as data so that the flows
/// can describe the mesh without touching process spawning themselves.
#[derive(Clone)]
pub enum Argument {
    NoTun,
    Compression(CowString),
    MultiThread,
    LatencyFirst,
    EnableKcpProxy,
    NetworkName(CowString),
    NetworkSecret(CowString),
    PublicServer(CowString),
    Listener { address: SocketAddr, proto: Proto },
    PortForward(PortForward),
    Dhcp,
    HostName(CowString),
    IPv4(Ipv4Addr),
    TcpWhitelist(u16),
    UdpWhitelist(u16),
    P2POnly,
    NoListener,
}
