// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: LGPL-3.0-only

/// Requests submitted by the host application and consumed by the engine.
#[derive(Debug)]
pub enum Command {
    CreateRoom {
        player_name: Option<String>,
        room_code: Option<String>,
        public_nodes: Vec<String>,
    },
    JoinRoom {
        room_code: String,
        player_name: Option<String>,
        public_nodes: Vec<String>,
    },
    SetWaiting,
    Shutdown,
}
