// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::io;
use std::net::{Ipv4Addr, TcpListener};

/// Categories of well-known ports that must be allocated dynamically.
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum Need {
    Scaffolding = 0,
    OverlayRpc = 1,
    Minecraft = 2,
}

impl Need {
    fn fallback(self) -> u16 {
        20_000 + self as u16
    }

    /// Asks the OS for a free TCP port. `request_specific` is preferred when a
    /// particular port value matters (e.g. mirroring the host's Minecraft port).
    pub fn claim(self) -> u16 {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|socket| socket.local_addr())
            .map(|address| address.port())
            .unwrap_or_else(|_| self.fallback())
    }
}

/// Validates that `port` is available by binding it; returns the port again on
/// success so callers can immediately hand it to the OS. The probe binds the
/// same wildcard address the subsequent forward listener uses (`0.0.0.0`), so
/// it cannot "succeed" while another process holds the port on the wildcard.
pub fn reserve(port: u16) -> io::Result<u16> {
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))?;
    Ok(listener.local_addr()?.port())
}
