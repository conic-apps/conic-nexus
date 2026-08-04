// SPDX-License-Identifier: MIT OR Apache-2.0

// Copyright (c) 2026-present ConicMC Project Developers
#![allow(dead_code)]

//! Conic Nexus: a protocol-compatible multiplayer runtime for the Conic
//! launcher, exposed as a component through a C ABI.
//!
//! The launcher loads this library at runtime (typically through libloader) and
//! drives it exclusively through the C ABI declared in
//! `include/conic_nexus.h`. This crate is a fresh implementation written
//! against the observed behavior of the Terracotta ecosystem's wire protocol.
//! It shares no source code with `conic-terracotta` (an AGPL port) or the
//! upstream `Terracotta` project; the on-the-wire formats, room-code scheme and
//! EasyTier conventions it speaks are required for interoperability.

pub mod ffi;

mod addresses;
mod command;
mod engine;
mod flows;
mod ident;
mod lan;
mod log;
mod notice;
mod overlay;
mod peer;
mod ports;
mod room;
mod session;
mod snapshot;
mod wire;

/// Releases the embedded EasyTier binaries (`easytier-core` and `easytier-cli`)
/// into `directory` without starting any session. Used by the example tools and
/// the interconnect test harness.
#[doc(hidden)]
pub fn extract_easytier(directory: &std::path::Path) -> std::io::Result<()> {
    overlay::process::ensure(directory)
}

/// Emit a line into the crate-wide log (stderr in debug builds plus a ring
/// buffer kept for diagnostics).
#[macro_export]
macro_rules! logline {
    ($scope:expr, $($arg:tt)*) => {
        $crate::log::write($scope, format_args!($($arg)*))
    };
}

/// Default message shown by the guest's virtual LAN server. The host uses its
/// own configured MOTD to ignore servers it should not host.
pub const MOTD: &str = "§a§lConic Nexus";

/// Self-reported client identification sent with heartbeat packets.
pub static VENDOR: &str = concat!(
    "Conic Nexus ",
    env!("CONNECT_VERSION"),
    ", EasyTier ",
    env!("CONNECT_ET_VERSION")
);

/// Error categories reported inside the `Fault` notice payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ErrorCode {
    InvalidRoomCode = 1,
    Busy = 2,
    Internal = 3,
    NotImplemented = 4,
}
