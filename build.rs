// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: LGPL-3.0-only

// Records the crate version and linked EasyTier version for the vendor banner.

use std::env;
use std::fs;
use std::path::Path;

fn main() {
    println!("cargo::rerun-if-changed=Cargo.toml");

    let manifest = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("Cargo.toml");
    let text = fs::read_to_string(manifest).unwrap();
    let easytier_version = parse_easytier_version(&text).unwrap_or_else(|| "v2.6.4".to_string());

    println!("cargo::rustc-env=CONNECT_ET_VERSION={easytier_version}");
    println!(
        "cargo::rustc-env=CONNECT_VERSION={}",
        env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "snapshot".into())
    );
}

fn parse_easytier_version(manifest: &str) -> Option<String> {
    let mut in_section = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == "[package.metadata.easytier]";
            continue;
        }
        if in_section
            && let Some(rest) = trimmed.strip_prefix("version")
            && let Some(value) = rest.trim_start().strip_prefix('=')
        {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}
