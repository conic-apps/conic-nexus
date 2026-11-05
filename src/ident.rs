// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::logline;
use rand_core::{OsRng, TryRngCore};
use std::fs;
use std::path::Path;

/// Reads the per-machine identifier from `<data_dir>/machine-id`, creating a
/// fresh random 16-byte (hex-encoded) value on first use. The identifier is
/// what allows a returning guest to be recognized as the same player.
pub fn machine_id(data_dir: &Path) -> Option<String> {
    let file = data_dir.join("machine-id");

    if let Ok(existing) = fs::read_to_string(&file) {
        let existing = existing.trim();
        if existing.len() == 32 && existing.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Some(existing.to_owned());
        }
    }

    let mut bytes = [0u8; 16];
    OsRng.try_fill_bytes(&mut bytes).ok()?;
    let id = hex::encode(bytes);

    if let Err(error) = fs::write(&file, &id) {
        logline!(
            "MachineID",
            "cannot persist machine id at {}: {error}",
            file.display()
        );
    }
    Some(id)
}
