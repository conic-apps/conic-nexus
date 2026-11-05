// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::engine::{ContextConfig, Emitter};
use crate::flows::{check_mc_conn, mesh_arguments};
use crate::ident;
use crate::lan::fakeserver::FakeServer;
use crate::logline;
use crate::notice::Notice;
use crate::overlay::argument::{Argument, PortForward, Proto};
use crate::overlay::publics::fetch_public_nodes;
use crate::overlay::{self, EasyTierMember};
use crate::peer::{Profile, ProfileDraft, Role};
use crate::ports::Need;
use crate::room::Room;
use crate::session::{SessionError, SessionStateId};
use crate::wire::PacketResponse;
use crate::wire::client::ScaffoldClient;
use crate::{MOTD, VENDOR};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// Payload used to prove a scaffolding server is a genuine peer before
/// trusting anything it says.
const FINGERPRINT: [u8; 16] = [
    0x41, 0x57, 0x48, 0x44, 0x86, 0x37, 0x40, 0x59, 0x57, 0x44, 0x92, 0x43, 0x96, 0x99, 0x85, 0x01,
];

/// Hostname prefix a host's mesh node advertises to expose its scaffolding API.
const SERVER_PREFIX: &str = "scaffolding-mc-server-";

/// How long the fingerprint handshake may keep retrying while the peer stays
/// unreachable (as opposed to answering with the wrong bytes).
const VERIFY_ATTEMPTS: usize = 60;
const VERIFY_INTERVAL: Duration = Duration::from_secs(4);

/// Guest half of a room: connect to the host over the mesh, mirror the host's
/// Minecraft port locally, and keep the profile roster in sync.
pub fn run_guest(
    emitter: Emitter,
    token: u64,
    room: Room,
    player_name: Option<String>,
    requested_nodes: Vec<String>,
    config: ContextConfig,
) {
    let public_nodes = fetch_public_nodes(&room.code, {
        let mut nodes = requested_nodes;
        nodes.extend(config.public_nodes);
        nodes
    });

    let mut args = mesh_arguments(&room, &public_nodes);
    args.push(Argument::Dhcp);
    args.push(Argument::TcpWhitelist(0));
    args.push(Argument::UdpWhitelist(0));

    let easytier = match overlay::create(&config.data_dir, args) {
        Ok(mesh) => mesh,
        Err(error) => {
            logline!("Guest", "cannot start easytier-core: {error}");
            let _ = emitter.set_exception(token, SessionError::OverlaySpawnFailed);
            return;
        }
    };
    logline!(
        "Guest",
        "easytier-core spawned (rpc={}, pid={}); entering locate",
        easytier.rpc_port(),
        easytier.pid()
    );

    let token = match emitter.transition(token, |session| {
        session.easytier = Some(easytier);
        SessionStateId::GuestStarting
    }) {
        Some(token) => token,
        None => return,
    };

    let locate_started = Instant::now();
    let (scaffolding_local_port, host_ip) = 'locate: {
        for attempt in 0..5 {
            thread::sleep(Duration::from_secs(3));
            logline!(
                "Guest",
                "locate: attempt {}/5 (elapsed {:.1}s)",
                attempt + 1,
                locate_started.elapsed().as_secs_f64()
            );

            let (alive, players) = {
                let mut session = emitter.session().lock();
                if !session.can_capture(token) {
                    return;
                }
                let Some(mesh) = session.easytier.as_mut() else {
                    return;
                };
                (mesh.is_alive(), mesh.get_players())
            };
            if !alive {
                logline!("Guest", "locate: easytier-core exited (GuestEasytierCrash)");
                let _ = emitter.set_exception(token, SessionError::GuestEasytierCrash);
                return;
            }
            let Some(players) = players else {
                logline!(
                    "Guest",
                    "locate: peer query returned no table (RPC not ready or unparseable); retrying"
                );
                continue;
            };
            logline!("Guest", "locate: raw peer table: {}", players.raw);
            for member in &players.members {
                logline!(
                    "Guest",
                    "locate: peer {} hostname={:?} ipv4={} cost={} nat={:?} id={:?} machine_id={:?}",
                    if member.is_local { "local" } else { "remote" },
                    member.hostname,
                    member
                        .address
                        .map(|address| address.to_string())
                        .unwrap_or_else(|| "none".into()),
                    if member.is_local { "Local" } else { "peer" },
                    member.nat,
                    member.id,
                    member.machine_id,
                );
            }
            let Some(host) = locate_host(&players.members) else {
                logline!(
                    "Guest",
                    "locate: no scaffolding host in the table yet; retrying"
                );
                continue;
            };
            logline!(
                "Guest",
                "locate: matched host scaffolding at ipv4={}, server_port={}",
                host.address,
                host.server_port
            );

            let local_port = Need::Scaffolding.claim();
            logline!(
                "Guest",
                "locate: claimed local scaffolding port {local_port}"
            );
            let forwarded = {
                let mut session = emitter.session().lock();
                let Some(mesh) = session.easytier.as_mut() else {
                    return;
                };
                mesh.add_port_forward(&[PortForward {
                    local: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, local_port).into(),
                    remote: SocketAddrV4::new(host.address, host.server_port).into(),
                    proto: Proto::Tcp,
                }])
            };
            if let Err(failures) = forwarded {
                logline!(
                    "Guest",
                    "locate: scaffolding port-forward install failed: {failures:?} (PortForwardFailed)"
                );
                let _ = emitter.set_exception(token, SessionError::PortForwardFailed);
                return;
            }

            logline!(
                "Guest",
                "locate: forward installed 127.0.0.1:{local_port} -> {}:{} (elapsed {:.1}s)",
                host.address,
                host.server_port,
                locate_started.elapsed().as_secs_f64()
            );
            break 'locate (local_port, host.address);
        }

        logline!(
            "Guest",
            "locate: gave up after 5 attempts ({:.1}s): host not found (PingHostFail)",
            locate_started.elapsed().as_secs_f64()
        );
        let _ = emitter.set_exception(token, SessionError::PingHostFail);
        return;
    };

    logline!(
        "Guest",
        "scaffolding is reachable at {}:{scaffolding_local_port}",
        host_ip
    );

    let verify_started = Instant::now();
    let client = 'verify: {
        for attempt in 0..VERIFY_ATTEMPTS {
            logline!(
                "Guest",
                "fingerprint: probe {}/{} on 127.0.0.1:{scaffolding_local_port} (elapsed {:.1}s)",
                attempt + 1,
                VERIFY_ATTEMPTS,
                verify_started.elapsed().as_secs_f64()
            );
            match probe_fingerprint(scaffolding_local_port) {
                ProbeResult::Verified(client) => {
                    logline!(
                        "Guest",
                        "fingerprint: verified after {}/{} probes in {:.1}s",
                        attempt + 1,
                        VERIFY_ATTEMPTS,
                        verify_started.elapsed().as_secs_f64()
                    );
                    break 'verify client;
                }
                ProbeResult::Mismatch => {
                    logline!(
                        "Guest",
                        "fingerprint: peer answered but the fingerprint did not match; aborting (FingerprintMismatch)"
                    );
                    let _ = emitter.set_exception(token, SessionError::FingerprintMismatch);
                    return;
                }
                ProbeResult::Unreachable => {
                    logline!(
                        "Guest",
                        "fingerprint: host unreachable; retrying in {}s",
                        VERIFY_INTERVAL.as_secs()
                    );
                    thread::sleep(VERIFY_INTERVAL);
                }
            }

            let alive = emitter
                .session()
                .lock()
                .easytier
                .as_ref()
                .map(|mesh| mesh.is_alive())
                .unwrap_or(false);
            if !alive {
                logline!(
                    "Guest",
                    "fingerprint: easytier-core exited (GuestEasytierCrash)"
                );
                let _ = emitter.set_exception(token, SessionError::GuestEasytierCrash);
                return;
            }
        }

        logline!(
            "Guest",
            "fingerprint: all {VERIFY_ATTEMPTS} probes unreachable ({:.1}s); giving up (PingHostFail)",
            verify_started.elapsed().as_secs_f64()
        );
        let _ = emitter.set_exception(token, SessionError::PingHostFail);
        return;
    };

    logline!("Guest", "server_port: requesting the host's Minecraft port");
    let server_port_started = Instant::now();
    let Some(server_port_bytes) =
        client.call_ok(("c", "server_port"), |_| {}, || !emitter.can_capture(token))
    else {
        let error = rpc_failure(&client);
        logline!(
            "Guest",
            "server_port: rpc failed (session {}): error={error:?}",
            if client.is_alive() { "alive" } else { "closed" }
        );
        let _ = emitter.set_exception(token, error);
        return;
    };
    let port = match server_port_bytes.as_slice() {
        [high, low] => u16::from_be_bytes([*high, *low]),
        _ => {
            logline!(
                "Guest",
                "server_port: malformed reply ({} bytes, want 2): ScaffoldingInvalidResponse",
                server_port_bytes.len()
            );
            let _ = emitter.set_exception(token, SessionError::ScaffoldingInvalidResponse);
            return;
        }
    };
    logline!(
        "Guest",
        "server_port: host reports Minecraft port {port} ({} bytes in {:.1}ms)",
        server_port_bytes.len(),
        server_port_started.elapsed().as_secs_f64() * 1000.0
    );

    logline!(
        "Guest",
        "port_forward: mirroring host Minecraft port {port}"
    );
    let port_forward_started = Instant::now();
    let local_port = match crate::ports::reserve(port) {
        Ok(port) => {
            logline!("Guest", "port_forward: reserved local port {port}");
            port
        }
        Err(_) => {
            let fallback = Need::Minecraft.claim();
            logline!(
                "Guest",
                "port_forward: local port {port} unavailable, falling back to {fallback}"
            );
            fallback
        }
    };
    {
        let mut session = emitter.session().lock();
        let Some(mesh) = session.easytier.as_mut() else {
            return;
        };
        let forwards = [
            PortForward {
                local: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, local_port).into(),
                remote: SocketAddrV4::new(host_ip, port).into(),
                proto: Proto::Tcp,
            },
            PortForward {
                local: SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, local_port).into(),
                remote: SocketAddrV4::new(host_ip, port).into(),
                proto: Proto::Udp,
            },
            PortForward {
                local: SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, local_port, 0, 0).into(),
                remote: SocketAddrV4::new(host_ip, port).into(),
                proto: Proto::Tcp,
            },
            PortForward {
                local: SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, local_port, 0, 0).into(),
                remote: SocketAddrV4::new(host_ip, port).into(),
                proto: Proto::Udp,
            },
        ];
        for forward in &forwards {
            logline!(
                "Guest",
                "port_forward: installing {} {} -> {}",
                forward.proto.name(),
                forward.local,
                forward.remote
            );
        }
        if let Err(failures) = mesh.add_port_forward(&forwards) {
            logline!(
                "Guest",
                "port_forward: install failed: {failures:?} (PortForwardFailed)"
            );
            let _ = emitter.set_exception(token, SessionError::PortForwardFailed);
            return;
        }
    }
    logline!(
        "Guest",
        "port_forward: all rules installed in {:.1}ms",
        port_forward_started.elapsed().as_secs_f64() * 1000.0
    );

    if check_mc_conn(local_port) {
        logline!(
            "Guest",
            "minecraft: port {local_port} answered the handshake"
        );
    } else {
        logline!(
            "Guest",
            "minecraft: port {local_port} not answering yet; the tunnel is still warming up"
        );
    }

    let machine_id = ident::machine_id(&config.data_dir)
        .unwrap_or_else(|| "00000000000000000000000000000000".to_string());
    logline!(
        "Guest",
        "ready: machine_id={machine_id}, local Minecraft port {local_port}; entering GuestOk"
    );
    let local_profile = ProfileDraft {
        machine_id,
        name: player_name.unwrap_or_else(|| "Conic Nexus Anonymous Guest".to_string()),
        vendor: VENDOR.to_string(),
        kind: Role::Local,
    }
    .build();

    let guest_motd = config.motd.clone().unwrap_or_else(|| MOTD.to_string());
    let token = match emitter.transition(token, |session| {
        session.server = Some(FakeServer::create(local_port, guest_motd));
        session.port = Some(local_port);
        session.profiles = vec![(SystemTime::now(), local_profile.clone())];
        SessionStateId::GuestOk
    }) {
        Some(token) => token,
        None => return,
    };

    let url = if local_port == 25565 {
        "127.0.0.1".into()
    } else {
        format!("127.0.0.1:{local_port}")
    };
    logline!(
        "Guest",
        "ready: GuestReady emitted (url={url}); monitor loop started"
    );
    emitter.emit(Notice::GuestReady { url });

    let monitor = emitter.clone();
    let local_machine_id = local_profile.machine_id().to_string();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(5));

            if client
                .call_ok(
                    ("c", "player_ping"),
                    |body| {
                        let _ = serde_json::to_writer(
                            body,
                            &serde_json::json!({
                                "machine_id": local_profile.machine_id(),
                                "name": local_profile.name(),
                                "vendor": local_profile.vendor(),
                            }),
                        );
                    },
                    || !monitor.can_capture(token),
                )
                .is_none()
            {
                let error = rpc_failure(&client);
                logline!(
                    "Guest",
                    "monitor: player_ping failed (session {}): error={error:?}",
                    if client.is_alive() { "alive" } else { "closed" }
                );
                let _ = monitor.set_exception(token, error);
                return;
            }

            let roster_bytes = match client.call_ok(
                ("c", "player_profiles_list"),
                |_| {},
                || !monitor.can_capture(token),
            ) {
                Some(data) => data,
                None => {
                    let error = rpc_failure(&client);
                    logline!(
                        "Guest",
                        "monitor: player_profiles_list failed (session {}): error={error:?}",
                        if client.is_alive() { "alive" } else { "closed" }
                    );
                    let _ = monitor.set_exception(token, error);
                    return;
                }
            };
            let Some(server_players) =
                parse_roster(&roster_bytes, &local_machine_id, &local_profile)
            else {
                logline!(
                    "Guest",
                    "monitor: roster invalid (ScaffoldingInvalidResponse): raw={:?}",
                    String::from_utf8_lossy(&roster_bytes)
                );
                let _ = monitor.set_exception(token, SessionError::ScaffoldingInvalidResponse);
                return;
            };

            let action = {
                let mut session = monitor.session().lock();
                if !session.can_capture(token) {
                    return;
                }
                let alive = session
                    .easytier
                    .as_ref()
                    .map(|mesh| mesh.is_alive())
                    .unwrap_or(false);
                if !alive {
                    logline!(
                        "Guest",
                        "monitor: easytier-core exited (GuestEasytierCrash)"
                    );
                    Action::Exception(SessionError::GuestEasytierCrash)
                } else {
                    reconcile(&mut session.profiles, server_players)
                }
            };

            match action {
                Action::None => {}
                Action::Shared { joined, left } => {
                    if !joined.is_empty() || !left.is_empty() {
                        logline!(
                            "Guest",
                            "monitor: roster changed, joined={:?} left={:?}",
                            joined
                                .iter()
                                .map(|p| p.machine_id().to_string())
                                .collect::<Vec<_>>(),
                            left
                        );
                    }
                    monitor.commit_shared(|_| {});
                    for profile in joined {
                        monitor.emit(Notice::PlayerJoined { profile });
                    }
                    for machine_id in left {
                        monitor.emit(Notice::PlayerLeft { machine_id });
                    }
                }
                Action::Exception(error) => {
                    logline!("Guest", "monitor: reconcile failed: error={error:?}");
                    let _ = monitor.set_exception(token, error);
                    return;
                }
            }
        }
    });
}

/// Classifies why an RPC call on a verified host scaffolding session failed.
fn rpc_failure(client: &ScaffoldClient) -> SessionError {
    if client.is_alive() {
        SessionError::ScaffoldingRejected
    } else {
        SessionError::PingHostFail
    }
}

enum Action {
    None,
    Shared {
        joined: Vec<Profile>,
        left: Vec<String>,
    },
    Exception(SessionError),
}

/// Resolved information about the host's scaffolding service inside the mesh.
struct HostTarget {
    address: Ipv4Addr,
    server_port: u16,
}

/// Locates the scaffolding node announced by the host inside the mesh.
fn locate_host(players: &[EasyTierMember]) -> Option<HostTarget> {
    let (address, server_port) = players.iter().find_map(
        |EasyTierMember {
             hostname,
             address,
             is_local,
             ..
         }| {
            let port = hostname.strip_prefix(SERVER_PREFIX)?.parse::<u16>().ok()?;
            if *is_local {
                None
            } else {
                Some((*address.as_ref()?, port))
            }
        },
    )?;
    Some(HostTarget {
        address,
        server_port,
    })
}

/// Outcome of one fingerprint probe against a scaffolding port.
enum ProbeResult {
    Verified(ScaffoldClient),
    /// The peer answered the RPC but is definitively not a genuine host: it
    /// rejected the request (Fail status) or echoed the wrong bytes, so
    /// retrying cannot help.
    Mismatch,
    /// The peer did not complete a TCP connection, or the connection was torn
    /// down before a response arrived. Either is transient: retry.
    Unreachable,
}

/// Connects to `port` and asks for the fingerprint echo, logging exactly why
/// any probe failed so a fault can be attributed to the mesh, the peer, or the
/// scaffolding implementation.
fn probe_fingerprint(port: u16) -> ProbeResult {
    let client = match ScaffoldClient::open(IpAddr::V4(Ipv4Addr::LOCALHOST), port) {
        Ok(client) => client,
        Err(error) => {
            logline!(
                "Guest",
                "fingerprint: TCP connect to 127.0.0.1:{port} failed: {error}"
            );
            return ProbeResult::Unreachable;
        }
    };
    match client.call(
        ("c", "ping"),
        |body| body.extend_from_slice(&FINGERPRINT),
        || false,
    ) {
        Some(PacketResponse::Ok { data }) if data.as_slice() == FINGERPRINT => {
            ProbeResult::Verified(client)
        }
        Some(PacketResponse::Ok { data }) => {
            logline!(
                "Guest",
                "fingerprint: echo mismatch on 127.0.0.1:{port}: sent 16-byte fingerprint, got {} bytes {data:02x?}",
                data.len()
            );
            ProbeResult::Mismatch
        }
        Some(PacketResponse::Fail { status, data }) => {
            logline!(
                "Guest",
                "fingerprint: RPC rejected on 127.0.0.1:{port} with status {status}: {:?}",
                String::from_utf8_lossy(&data)
            );
            ProbeResult::Mismatch
        }
        None => {
            logline!(
                "Guest",
                "fingerprint: session on 127.0.0.1:{port} closed mid-exchange (tunnel dropped or remote reset)"
            );
            ProbeResult::Unreachable
        }
    }
}

/// Turns the host's `c:player_profiles_list` JSON into local `Profile`s,
/// marking the local player and validating that exactly one host is present.
fn parse_roster(
    raw: &[u8],
    local_machine_id: &str,
    local_profile: &Profile,
) -> Option<Vec<Profile>> {
    let root: Value = serde_json::from_slice(raw).ok()?;
    let list = root.as_array()?;

    let mut players = Vec::with_capacity(list.len() + 1);
    let mut host = false;
    let mut local = false;

    for item in list {
        let object = item.as_object()?;
        let name = object.get("name")?.as_str()?;
        let machine_id = object.get("machine_id")?.as_str()?;
        let vendor = object.get("vendor")?.as_str()?;

        let kind = if machine_id == local_machine_id {
            if local {
                return None;
            }
            local = true;
            Role::Local
        } else {
            match object.get("kind")?.as_str()? {
                "HOST" if !host => {
                    host = true;
                    Role::Host
                }
                "GUEST" => Role::Guest,
                _ => return None,
            }
        };

        players.push(
            ProfileDraft {
                machine_id: machine_id.to_string(),
                name: name.to_string(),
                vendor: vendor.to_string(),
                kind,
            }
            .build(),
        );
    }

    if !host {
        return None;
    }
    if !local {
        players.push(local_profile.clone());
    }

    players.sort_by_key(|profile| profile.machine_id().to_string());
    if players
        .windows(2)
        .any(|pair| pair[0].machine_id() == pair[1].machine_id())
    {
        return None;
    }
    Some(players)
}

/// Merges the authoritative roster from the host into the local session's
/// profiles. The host's list is treated as a snapshot: profiles it no longer
/// lists are removed, freshly listed ones are added, and renamed ones are
/// updated in place.
fn reconcile(current: &mut Vec<(SystemTime, Profile)>, server_players: Vec<Profile>) -> Action {
    let incoming: HashMap<String, Profile> = server_players
        .into_iter()
        .map(|profile| (profile.machine_id().to_string(), profile))
        .collect();

    let mut changed = false;
    let mut joined = Vec::new();
    let mut left = Vec::new();

    for i in (0..current.len()).rev() {
        let (_, profile) = &mut current[i];
        match profile.kind() {
            Role::Host => match incoming.get(profile.machine_id()) {
                Some(server) if server.kind() == Role::Host => {
                    if profile.name() != server.name() {
                        profile.rename(server.name().to_string());
                        changed = true;
                    }
                }
                _ => return Action::Exception(SessionError::ScaffoldingInvalidResponse),
            },
            Role::Local => {}
            Role::Guest => match incoming.get(profile.machine_id()) {
                Some(server) if server.kind() == Role::Guest => {
                    if profile.name() != server.name() {
                        profile.rename(server.name().to_string());
                        changed = true;
                    }
                }
                Some(_) => return Action::Exception(SessionError::ScaffoldingInvalidResponse),
                None => {
                    left.push(profile.machine_id().to_string());
                    current.remove(i);
                    changed = true;
                }
            },
        }
    }

    let present: HashSet<String> = current
        .iter()
        .map(|(_, profile)| profile.machine_id().to_string())
        .collect();
    for (machine_id, profile) in incoming {
        if profile.kind() == Role::Local || present.contains(&machine_id) {
            continue;
        }
        current.push((SystemTime::now(), profile.clone()));
        joined.push(profile);
        changed = true;
    }

    if changed {
        Action::Shared { joined, left }
    } else {
        Action::None
    }
}
