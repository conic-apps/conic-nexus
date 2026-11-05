// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::overlay::argument::Argument;
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

pub mod argument;
pub mod process;
pub mod publics;

/// A peer visible inside the EasyTier mesh.
#[derive(Debug)]
pub struct EasyTierMember {
    pub hostname: String,
    pub address: Option<Ipv4Addr>,
    pub is_local: bool,
    pub nat: NatType,
    /// The peer id reported by EasyTier. Not every version exposes one.
    pub id: Option<String>,
    /// The node's machine id when the mesh reports it. EasyTier's `peer` table
    /// does not expose it, so this is almost always `None`; `None` is itself
    /// diagnostic when comparing versions.
    pub machine_id: Option<String>,
}

/// The raw JSON returned by `easytier-cli ... peer` together with the parsed
/// members, so callers can log exactly what the mesh reported.
#[derive(Debug)]
pub struct PeerQuery {
    pub raw: String,
    pub members: Vec<EasyTierMember>,
}

/// NAT classification reported by EasyTier's RPC.
#[derive(Clone, Debug, PartialEq)]
pub enum NatType {
    Unknown,
    OpenInternet,
    NoPAT,
    FullCone,
    Restricted,
    PortRestricted,
    Symmetric,
    SymmetricUdpWall,
    SymmetricEasyIncrease,
    SymmetricEasyDecrease,
}

/// Spawns `easytier-core` for `data_dir` with the given arguments.
pub fn create(data_dir: &Path, args: Vec<Argument>) -> io::Result<EasyTier> {
    process::create(data_dir, args).map(EasyTier)
}

/// Queries the mesh membership of a running node through its RPC endpoint.
/// Spawns `easytier-cli` and parses the `peer` listing, keeping the raw output.
pub fn query_peers(rpc: u16, cli: &Path) -> Option<PeerQuery> {
    process::query_peers(rpc, cli)
}

/// Handle to a running mesh node.
pub struct EasyTier(pub(crate) process::EasyTier);

impl EasyTier {
    pub fn is_alive(&self) -> bool {
        self.0.is_alive()
    }

    pub fn pid(&self) -> u32 {
        self.0.pid()
    }

    pub fn rpc_port(&self) -> u16 {
        self.0.rpc()
    }

    pub fn cli_path(&self) -> PathBuf {
        self.0.cli().to_path_buf()
    }

    pub fn get_players(&self) -> Option<PeerQuery> {
        self.0.get_players()
    }

    /// Installs `forwards`, retrying only rules the mesh has not confirmed.
    /// Returns the rules that could not be installed.
    pub fn add_port_forward(&self, forwards: &[argument::PortForward]) -> Result<(), Vec<String>> {
        self.0.add_port_forward(forwards)
    }
}
