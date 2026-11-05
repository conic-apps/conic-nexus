// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::lan::fakeserver::FakeServer;
use crate::overlay::EasyTier;
use crate::peer::Profile;
use crate::room::Room;
use serde::Serialize;
use std::time::SystemTime;

/// High-level lifecycle states exposed through the snapshot/event API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[repr(u8)]
pub enum SessionStateId {
    Waiting = 0,
    HostScanning = 1,
    HostStarting = 2,
    HostOk = 3,
    GuestConnecting = 4,
    GuestStarting = 5,
    GuestOk = 6,
    Exception = 7,
}

/// Failure causes reported when the session lands in `Exception`.
///
/// The values are stable: they travel through the snapshot/event API as
/// `u32` codes and must never be reordered once a consumer depends on them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[repr(u32)]
pub enum SessionError {
    /// Could not establish or keep a connection to the host's scaffolding
    /// server (locate timeout, refused/reset, or unreachable during the
    /// fingerprint phase).
    PingHostFail = 0,
    /// A peer answered TCP but its scaffolding fingerprint did not match,
    /// so it is definitively not a genuine host.
    FingerprintMismatch = 1,
    /// The host's scaffolding server explicitly rejected a request
    /// (Fail status, or the session is closed).
    ScaffoldingRejected = 2,
    /// A scaffolding response was malformed (invalid roster, duplicate
    /// machine id, missing host, ...).
    ScaffoldingInvalidResponse = 3,
    /// The host's Minecraft server connection was lost.
    PingServerRst = 4,
    /// The host's EasyTier node process exited.
    HostEasytierCrash = 5,
    /// The guest's EasyTier node process exited.
    GuestEasytierCrash = 6,
    /// An easytier-core / easytier-cli process could not be spawned.
    OverlaySpawnFailed = 7,
    /// Port-forwarding rules could not all be installed.
    PortForwardFailed = 8,
    /// The host could not find a LAN Minecraft server within the deadline.
    HostScanTimeout = 9,
}

/// Mutable state shared between the engine and the running flows.
pub struct Session {
    pub state: SessionStateId,
    index: u64,
    sharing: u64,
    pub room: Option<Room>,
    pub profiles: Vec<(SystemTime, Profile)>,
    pub easytier: Option<EasyTier>,
    pub server: Option<FakeServer>,
    pub port: Option<u16>,
    pub error: Option<SessionError>,
}

impl Session {
    pub fn waiting() -> Session {
        Session {
            state: SessionStateId::Waiting,
            index: 0,
            sharing: 0,
            room: None,
            profiles: Vec::new(),
            easytier: None,
            server: None,
            port: None,
            error: None,
        }
    }

    pub fn state(&self) -> SessionStateId {
        self.state
    }

    pub fn version(&self) -> u64 {
        self.index
    }

    pub fn token(&self) -> u64 {
        self.index
    }

    /// Whether a flow holding `token` may still mutate the session. A `commit`
    /// bumps the index past outstanding tokens; a `commit_shared` does not.
    pub fn can_capture(&self, token: u64) -> bool {
        self.index - self.sharing <= token
    }

    /// Exclusive commit: invalidates every previously issued token.
    pub fn commit(&mut self) -> u64 {
        self.index += 1;
        self.sharing = 0;
        self.index
    }

    /// Shared commit: bumps the version without revoking outstanding tokens.
    pub fn commit_shared(&mut self) -> u64 {
        self.index += 1;
        self.sharing += 1;
        self.index
    }

    pub fn reset_to_waiting(&mut self) -> u64 {
        self.state = SessionStateId::Waiting;
        self.room = None;
        self.profiles.clear();
        self.easytier = None;
        self.server = None;
        self.port = None;
        self.error = None;
        self.commit()
    }

    /// Checks the per-state field invariants of the flat session layout.
    /// Called with `debug_assert!` after every exclusive transition so an
    /// illegal combination of fields is caught as early as possible.
    pub fn check_invariants(&self) -> bool {
        match self.state {
            SessionStateId::Waiting => self.room.is_none(),
            SessionStateId::Exception => self.error.is_some(),
            SessionStateId::HostOk => self.port.is_some(),
            SessionStateId::GuestOk => self.port.is_some() && self.server.is_some(),
            _ => true,
        }
    }
}
