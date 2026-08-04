// SPDX-License-Identifier: MIT OR Apache-2.0

// Copyright (c) 2026-present ConicMC Project Developers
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
