// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: LGPL-3.0-only

//! In-process EasyTier mesh runtime backed directly by the `easytier` crate.
//!
//! Replaces the legacy embedded-7z subprocess model (`easytier-core` +
//! `easytier-cli` over loopback RPC) so Conic Nexus compiles and runs natively
//! on every Rust target including FreeBSD (`x86_64` / `aarch64`) and Linux
//! (`x86_64` / `aarch64` / `armv7`).

use crate::logline;
use crate::overlay::argument::{Argument, PortForward, Proto};
use crate::overlay::{EasyTierMember, NatType, PeerQuery};
use easytier::common::config::{
    ConfigFileControl, ConfigLoader, NetworkIdentity, PeerConfig, PortForwardConfig,
    TomlConfigLoader, gen_default_flags,
};
use easytier::launcher::NetworkInstance;
use easytier::proto::api::config::{
    ConfigPatchAction, InstanceConfigPatch, PatchConfigRequest, PortForwardPatch,
};
use easytier::proto::api::instance::{
    ListPeerRequest, ListPortForwardRequest, ListRouteRequest, ShowNodeInfoRequest,
    list_peer_route_pair,
};
use easytier::proto::common::{
    CompressionAlgoPb, NatType as ProtoNatType, PortForwardConfigPb, SocketType,
};
use easytier::proto::rpc_types::controller::BaseController;
use easytier::rpc_service::InstanceRpcService;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime};

/// No-op kept for API compatibility with callers that previously extracted
/// embedded EasyTier executables before starting a session.
pub fn ensure(_data_dir: &Path) -> io::Result<()> {
    Ok(())
}

/// Cloneable handle used to query an active in-process EasyTier instance
/// without holding the session lock.
#[derive(Clone)]
pub struct QueryHandle {
    instance: Arc<Mutex<NetworkInstance>>,
}

impl QueryHandle {
    pub fn query_peers(&self) -> Option<PeerQuery> {
        let api_service = self.instance.lock().get_api_service()?;
        query_peers_via_service(api_service)
    }
}

/// A running in-process EasyTier mesh instance.
pub struct EasyTier {
    instance: Arc<Mutex<NetworkInstance>>,
}

pub fn create(_data_dir: &Path, args: Vec<Argument>) -> io::Result<EasyTier> {
    let config = build_config(&args).map_err(io::Error::other)?;
    logline!(
        "Overlay",
        "Starting in-process EasyTier instance (network={})",
        config.get_network_identity().network_name
    );

    let mut instance = NetworkInstance::new(config, ConfigFileControl::STATIC_CONFIG);
    instance
        .start()
        .map_err(|error| io::Error::other(format!("failed to start EasyTier: {error}")))?;

    Ok(EasyTier {
        instance: Arc::new(Mutex::new(instance)),
    })
}

fn build_config(args: &[Argument]) -> Result<TomlConfigLoader, String> {
    let cfg = TomlConfigLoader::default();
    let mut flags = gen_default_flags();
    let mut network_name = String::new();
    let mut network_secret = String::new();
    let mut peers: Vec<PeerConfig> = Vec::new();
    let mut listeners = Vec::new();
    let mut no_listener = false;
    let mut port_forwards: Vec<PortForwardConfig> = Vec::new();
    let mut tcp_whitelist: Vec<String> = Vec::new();
    let mut udp_whitelist: Vec<String> = Vec::new();

    for argument in args {
        match argument {
            Argument::NoTun => flags.no_tun = true,
            Argument::Compression(method) => {
                flags.data_compress_algo = match method.as_ref() {
                    "zstd" => CompressionAlgoPb::Zstd as i32,
                    _ => CompressionAlgoPb::None as i32,
                };
            }
            Argument::MultiThread => flags.multi_thread = true,
            Argument::LatencyFirst => flags.latency_first = true,
            Argument::EnableKcpProxy => flags.enable_kcp_proxy = true,
            Argument::P2POnly => flags.p2p_only = true,
            Argument::PublicServer(server) => {
                let uri = server
                    .parse()
                    .map_err(|error| format!("invalid public server URI '{server}': {error}"))?;
                peers.push(PeerConfig {
                    uri,
                    peer_public_key: None,
                });
            }
            Argument::NetworkName(name) => network_name = name.to_string(),
            Argument::NetworkSecret(secret) => network_secret = secret.to_string(),
            Argument::Listener { address, proto } => {
                let raw = format!("{}://{address}", proto.name());
                let uri = raw
                    .parse()
                    .map_err(|error| format!("invalid listener URI '{raw}': {error}"))?;
                listeners.push(uri);
            }
            Argument::NoListener => no_listener = true,
            Argument::PortForward(PortForward {
                local,
                remote,
                proto,
            }) => {
                port_forwards.push(PortForwardConfig {
                    bind_addr: *local,
                    dst_addr: *remote,
                    proto: proto.name().to_string(),
                });
            }
            Argument::Dhcp => cfg.set_dhcp(true),
            Argument::HostName(name) => cfg.set_hostname(Some(name.to_string())),
            Argument::IPv4(address) => {
                let cidr = format!("{address}/24")
                    .parse()
                    .map_err(|error| format!("invalid IPv4 '{address}': {error}"))?;
                cfg.set_ipv4(Some(cidr));
            }
            Argument::TcpWhitelist(port) => tcp_whitelist.push(port.to_string()),
            Argument::UdpWhitelist(port) => udp_whitelist.push(port.to_string()),
        }
    }

    cfg.set_inst_name(network_name.clone());
    cfg.set_network_identity(NetworkIdentity::new(network_name, network_secret));
    cfg.set_peers(peers);
    if no_listener {
        cfg.set_listeners(Vec::new());
    } else if !listeners.is_empty() {
        cfg.set_listeners(listeners);
    }
    if !port_forwards.is_empty() {
        cfg.set_port_forwards(port_forwards);
    }
    if !tcp_whitelist.is_empty() {
        cfg.set_tcp_whitelist(tcp_whitelist);
    }
    if !udp_whitelist.is_empty() {
        cfg.set_udp_whitelist(udp_whitelist);
    }
    cfg.set_flags(flags);
    Ok(cfg)
}

/// Runs an async RPC call synchronously without colliding with any Tokio
/// runtime that might already be active on the caller's thread.
fn run_async<F, T>(future: F) -> Option<T>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let execute = move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        Some(rt.block_on(future))
    };
    if tokio::runtime::Handle::try_current().is_ok() {
        thread::spawn(execute).join().ok().flatten()
    } else {
        execute()
    }
}

impl EasyTier {
    pub fn is_alive(&self) -> bool {
        self.instance.lock().is_easytier_running()
    }

    pub fn pid(&self) -> u32 {
        std::process::id()
    }

    pub fn rpc(&self) -> u16 {
        0
    }

    pub fn query_handle(&self) -> QueryHandle {
        QueryHandle {
            instance: Arc::clone(&self.instance),
        }
    }

    /// Queries the mesh membership through the in-process EasyTier RPC service.
    pub fn get_players(&self) -> Option<PeerQuery> {
        let api_service = self.instance.lock().get_api_service()?;
        query_peers_via_service(api_service)
    }

    /// Registers port-forwarding rules through EasyTier's in-process config RPC.
    pub fn add_port_forward(&self, forwards: &[PortForward]) -> Result<(), Vec<String>> {
        let Some(api_service) = self.wait_for_api_service() else {
            logline!(
                "Overlay",
                "in-process EasyTier RPC service did not become ready in time"
            );
            return Err(forwards.iter().map(describe).collect());
        };

        let mut pending: Vec<&PortForward> = forwards.iter().collect();
        for _ in 0..2 {
            let mut remaining = Vec::new();
            for forward in pending {
                if let Err(error) = submit_port_forward(Arc::clone(&api_service), forward) {
                    logline!(
                        "Overlay",
                        "port-forward add failed for {}: {error}",
                        describe(forward)
                    );
                    remaining.push(forward);
                }
            }

            pending = match installed_forwards(Arc::clone(&api_service)) {
                Some(installed) => remaining
                    .into_iter()
                    .filter(|forward| {
                        let key = (forward.proto.clone(), forward.local, forward.remote);
                        !installed.contains_key(&key)
                    })
                    .collect(),
                None => remaining,
            };

            if pending.is_empty() {
                return Ok(());
            }
            thread::sleep(RPC_READY_POLL);
        }

        let failures: Vec<String> = pending.iter().map(|forward| describe(forward)).collect();
        logline!(
            "Overlay",
            "cannot install {} port-forwarding rule(s): {failures:?}",
            failures.len()
        );
        Err(failures)
    }

    fn wait_for_api_service(&self) -> Option<Arc<dyn InstanceRpcService>> {
        let deadline = SystemTime::now() + RPC_READY_GRACE;
        while SystemTime::now() < deadline {
            if let Some(service) = self.instance.lock().get_api_service() {
                return Some(service);
            }
            thread::sleep(RPC_READY_POLL);
        }
        None
    }
}

const RPC_READY_GRACE: Duration = Duration::from_secs(10);
const RPC_READY_POLL: Duration = Duration::from_millis(100);

fn submit_port_forward(
    api_service: Arc<dyn InstanceRpcService>,
    forward: &PortForward,
) -> io::Result<()> {
    let socket_type = match forward.proto {
        Proto::Tcp => SocketType::Tcp,
        Proto::Udp => SocketType::Udp,
    };
    let bind_addr = forward.local;
    let dst_addr = forward.remote;
    let result = run_async(async move {
        let request = PatchConfigRequest {
            instance: None,
            patch: Some(InstanceConfigPatch {
                port_forwards: vec![PortForwardPatch {
                    action: ConfigPatchAction::Add.into(),
                    cfg: Some(PortForwardConfigPb {
                        bind_addr: Some(bind_addr.into()),
                        dst_addr: Some(dst_addr.into()),
                        socket_type: socket_type.into(),
                    }),
                }],
                ..Default::default()
            }),
        };
        api_service
            .get_config_service()
            .patch_config(BaseController::default(), request)
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    });
    match result {
        Some(Ok(())) => Ok(()),
        Some(Err(error)) => Err(io::Error::other(error)),
        None => Err(io::Error::other("failed to execute port-forward RPC")),
    }
}

fn installed_forwards(
    api_service: Arc<dyn InstanceRpcService>,
) -> Option<HashMap<(Proto, SocketAddr, SocketAddr), ()>> {
    let response = run_async(async move {
        api_service
            .get_port_forward_manage_service()
            .list_port_forward(BaseController::default(), ListPortForwardRequest::default())
            .await
            .ok()
    })??;

    let mut rules = HashMap::new();
    for cfg in response.cfgs {
        let proto = match SocketType::try_from(cfg.socket_type).ok()? {
            SocketType::Tcp => Proto::Tcp,
            SocketType::Udp => Proto::Udp,
        };
        let local = proto_socket_addr(cfg.bind_addr?)?;
        let remote = proto_socket_addr(cfg.dst_addr?)?;
        rules.insert((proto, local, remote), ());
    }
    Some(rules)
}

fn proto_socket_addr(addr: easytier::proto::common::SocketAddr) -> Option<SocketAddr> {
    let port = addr.port as u16;
    match addr.ip? {
        easytier::proto::common::socket_addr::Ip::Ipv4(v4) => {
            let bytes = v4.addr.to_be_bytes();
            Some(SocketAddr::V4(SocketAddrV4::new(
                Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]),
                port,
            )))
        }
        easytier::proto::common::socket_addr::Ip::Ipv6(v6) => {
            let parts = [v6.part1, v6.part2, v6.part3, v6.part4];
            let mut bytes = [0u8; 16];
            for (i, part) in parts.iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&part.to_be_bytes());
            }
            Some(SocketAddr::V6(SocketAddrV6::new(
                Ipv6Addr::from(bytes),
                port,
                0,
                0,
            )))
        }
    }
}

fn query_peers_via_service(api_service: Arc<dyn InstanceRpcService>) -> Option<PeerQuery> {
    let (my_info, peers, routes) = run_async(async move {
        let ctrl = BaseController::default();
        let my_info = api_service
            .get_peer_manage_service()
            .show_node_info(ctrl.clone(), ShowNodeInfoRequest::default())
            .await
            .ok()?
            .node_info?;
        let peers = api_service
            .get_peer_manage_service()
            .list_peer(ctrl.clone(), ListPeerRequest::default())
            .await
            .ok()?
            .peer_infos;
        let routes = api_service
            .get_peer_manage_service()
            .list_route(ctrl, ListRouteRequest::default())
            .await
            .ok()?
            .routes;
        Some((my_info, peers, routes))
    })??;

    let mut members = Vec::new();
    let local_ip = my_info
        .ipv4_addr
        .split('/')
        .next()
        .and_then(|ip| Ipv4Addr::from_str(ip).ok());
    let local_nat = my_info
        .stun_info
        .as_ref()
        .map(|s| map_nat(s.udp_nat_type))
        .unwrap_or(NatType::Unknown);
    members.push(EasyTierMember {
        hostname: my_info.hostname.clone(),
        address: local_ip,
        is_local: true,
        nat: local_nat,
        id: Some(my_info.peer_id.to_string()),
        machine_id: None,
    });

    for pair in list_peer_route_pair(peers, routes) {
        let Some(route) = pair.route else {
            continue;
        };
        if route.peer_id == my_info.peer_id {
            continue;
        }
        let address = route.ipv4_addr.and_then(|inet| inet.address).map(|v4| {
            let bytes = v4.addr.to_be_bytes();
            Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3])
        });
        let nat = route
            .stun_info
            .as_ref()
            .map(|s| map_nat(s.udp_nat_type))
            .unwrap_or(NatType::Unknown);
        members.push(EasyTierMember {
            hostname: route.hostname,
            address,
            is_local: false,
            nat,
            id: Some(route.peer_id.to_string()),
            machine_id: None,
        });
    }

    let raw = serde_json::to_string(
        &members
            .iter()
            .map(|m| {
                serde_json::json!({
                    "hostname": m.hostname,
                    "ipv4": m.address.map(|a| a.to_string()).unwrap_or_default(),
                    "is_local": m.is_local,
                    "id": m.id,
                })
            })
            .collect::<Vec<_>>(),
    )
    .unwrap_or_default();

    Some(PeerQuery { raw, members })
}

fn map_nat(code: i32) -> NatType {
    match ProtoNatType::try_from(code).unwrap_or(ProtoNatType::Unknown) {
        ProtoNatType::Unknown => NatType::Unknown,
        ProtoNatType::OpenInternet => NatType::OpenInternet,
        ProtoNatType::NoPat => NatType::NoPAT,
        ProtoNatType::FullCone => NatType::FullCone,
        ProtoNatType::Restricted => NatType::Restricted,
        ProtoNatType::PortRestricted => NatType::PortRestricted,
        ProtoNatType::Symmetric => NatType::Symmetric,
        ProtoNatType::SymUdpFirewall => NatType::SymmetricUdpWall,
        ProtoNatType::SymmetricEasyInc => NatType::SymmetricEasyIncrease,
        ProtoNatType::SymmetricEasyDec => NatType::SymmetricEasyDecrease,
    }
}

fn describe(forward: &PortForward) -> String {
    format!(
        "{} {} -> {}",
        forward.proto.name(),
        forward.local,
        forward.remote
    )
}

impl Drop for EasyTier {
    fn drop(&mut self) {
        logline!("Overlay", "Stopping in-process EasyTier instance.");
    }
}
