// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use std::collections::VecDeque;
use std::fmt::Arguments;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const CAPACITY: usize = 512;

static RING: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

pub fn write(scope: &str, args: Arguments<'_>) {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let line = format!("[{stamp:>13}] [{scope}] {args}");

    // Debug builds also echo to stderr so the diagnostics survive even when no
    // consumer drains the ring (e.g. the test harness and dev launchers).
    #[cfg(debug_assertions)]
    eprintln!("{line}");

    if let Ok(mut ring) = RING.get_or_init(|| Mutex::new(VecDeque::new())).lock() {
        if ring.len() >= CAPACITY {
            ring.pop_front();
        }
        ring.push_back(line);
    }
}

pub fn recent(limit: usize) -> Vec<String> {
    let ring = RING.get_or_init(|| Mutex::new(VecDeque::new()));
    let guard = ring.lock().unwrap();
    guard.iter().rev().take(limit).cloned().rev().collect()
}
