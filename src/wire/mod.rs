// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::io;
use std::time::Duration;

pub mod client;
pub mod handlers;
pub mod server;

/// Read/write timeout applied to every scaffolding connection.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(64);

/// Outcome of handling one scaffolding request.
pub enum PacketResponse {
    Ok { data: Vec<u8> },
    Fail { status: u8, data: Vec<u8> },
}

impl PacketResponse {
    pub fn ok(data: Vec<u8>) -> io::Result<PacketResponse> {
        Ok(PacketResponse::Ok { data })
    }

    pub fn fail(status: u8, data: Vec<u8>) -> io::Result<PacketResponse> {
        Ok(PacketResponse::Fail { status, data })
    }
}
