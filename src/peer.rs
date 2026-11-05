// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use serde::Serialize;

/// Role of a player within a room. Serialized with UPPERCASE names so the
/// scaffolding API and snapshots stay byte-compatible with the ecosystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
#[repr(u8)]
pub enum Role {
    Host = 0,
    Local = 1,
    Guest = 2,
}

/// A player identity exchanged over the wire. The fields are intentionally
/// ordered (machine_id, name, vendor, kind) to match the JSON emitted by the
/// `c:player_profiles_list` handler.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Profile {
    machine_id: String,
    name: String,
    vendor: String,
    kind: Role,
}

/// Builder for a `Profile` whose fields have not yet been assigned.
#[derive(Debug, Clone)]
pub struct ProfileDraft {
    pub machine_id: String,
    pub name: String,
    pub vendor: String,
    pub kind: Role,
}

impl ProfileDraft {
    pub fn build(self) -> Profile {
        Profile {
            machine_id: self.machine_id,
            name: self.name,
            vendor: self.vendor,
            kind: self.kind,
        }
    }
}

impl Profile {
    pub fn machine_id(&self) -> &str {
        &self.machine_id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn vendor(&self) -> &str {
        &self.vendor
    }

    pub fn kind(&self) -> Role {
        self.kind
    }

    pub fn rename(&mut self, name: String) {
        self.name = name;
    }
}
