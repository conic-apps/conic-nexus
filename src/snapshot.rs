// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::peer::Profile;
use crate::session::{Session, SessionError, SessionStateId};
use serde::Serialize;
use serde_json::{Value, json};
use std::time::SystemTime;
/// Serializes just the profiles of a session, dropping the last-seen timestamps.
struct Profiles<'a>(&'a [(SystemTime, Profile)]);

impl Serialize for Profiles<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut sequence = serializer.serialize_seq(Some(self.0.len()))?;
        for (_, profile) in self.0 {
            sequence.serialize_element(profile)?;
        }
        sequence.end()
    }
}

/// Point-in-time view of a session, matching the FFI `state` contract.
pub struct Snapshot {
    pub state: SessionStateId,
    pub version: u64,
    pub room_code: String,
    pub detail: Value,
}

impl Snapshot {
    pub fn from(session: &Session) -> Snapshot {
        let room_code = session
            .room
            .as_ref()
            .map(|room| room.code.clone())
            .unwrap_or_default();

        let overlay = session.easytier.as_ref().map(|mesh| {
            json!({
                "pid": mesh.pid(),
                "alive": mesh.is_alive(),
                "rpc_port": mesh.rpc_port(),
            })
        });

        let detail = match session.state {
            SessionStateId::HostOk => json!({
                "port": session.port,
                "profiles": Profiles(&session.profiles),
                "overlay": overlay,
            }),
            SessionStateId::GuestStarting | SessionStateId::GuestOk => json!({
                "url": guest_url(session.port),
                "profiles": Profiles(&session.profiles),
                "overlay": overlay,
            }),
            SessionStateId::Exception => json!({
                "error": {
                    "code": session.error.map(|error| error as u32).unwrap_or(0),
                    "message": session.error.map(error_message).unwrap_or_default(),
                }
            }),
            _ => json!({}),
        };

        Snapshot {
            state: session.state,
            version: session.version(),
            room_code,
            detail,
        }
    }
}

fn guest_url(port: Option<u16>) -> String {
    match port {
        Some(25565) | None => "127.0.0.1".to_string(),
        Some(port) => format!("127.0.0.1:{port}"),
    }
}

fn error_message(error: SessionError) -> &'static str {
    match error {
        SessionError::PingHostFail => "cannot reach the host",
        SessionError::FingerprintMismatch => "peer fingerprint does not match",
        SessionError::ScaffoldingRejected => "the host rejected the request",
        SessionError::ScaffoldingInvalidResponse => "invalid scaffolding response",
        SessionError::PingServerRst => "Minecraft server connection lost",
        SessionError::HostEasytierCrash => "host EasyTier process exited",
        SessionError::GuestEasytierCrash => "guest EasyTier process exited",
        SessionError::OverlaySpawnFailed => "failed to spawn an EasyTier process",
        SessionError::PortForwardFailed => "failed to install port forwards",
        SessionError::HostScanTimeout => "no LAN Minecraft server found in time",
    }
}
