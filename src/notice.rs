// SPDX-License-Identifier: MIT OR Apache-2.0

// Copyright (c) 2026-present ConicMC Project Developers
use crate::peer::Profile;
use crate::session::SessionStateId;
use serde_json::{json, Value};

/// An event delivered to the host application through the FFI queue.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    StateChanged {
        state: SessionStateId,
        version: u64,
    },
    PlayerJoined {
        profile: Profile,
    },
    PlayerLeft {
        machine_id: String,
    },
    HostReady {
        room_code: String,
        port: u16,
    },
    GuestReady {
        url: String,
    },
    Fault {
        code: u32,
        message: String,
    },
}

impl Notice {
    pub fn payload_json(&self) -> Value {
        match self {
            Notice::StateChanged { state, version } => {
                json!({ "state": *state as u8, "version": version })
            }
            Notice::PlayerJoined { profile } => {
                let profile = serde_json::to_value(profile).unwrap_or_default();
                json!({ "profile": profile })
            }
            Notice::PlayerLeft { machine_id } => json!({ "machine_id": machine_id }),
            Notice::HostReady { room_code, port } => json!({ "room": room_code, "port": port }),
            Notice::GuestReady { url } => json!({ "url": url }),
            Notice::Fault { code, message } => json!({ "code": code, "message": message }),
        }
    }

    pub fn type_id(&self) -> u8 {
        match self {
            Notice::StateChanged { .. } => 0,
            Notice::PlayerJoined { .. } => 1,
            Notice::PlayerLeft { .. } => 2,
            Notice::HostReady { .. } => 3,
            Notice::GuestReady { .. } => 4,
            Notice::Fault { .. } => 5,
        }
    }
}
