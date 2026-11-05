// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::engine::{ContextConfig, Emitter};
use crate::flows::{check_mc_conn, mesh_arguments};
use crate::ident;
use crate::lan::scanner::MinecraftScanner;
use crate::logline;
use crate::notice::Notice;
use crate::overlay;
use crate::overlay::argument::Argument;
use crate::overlay::publics::fetch_public_nodes;
use crate::peer::{ProfileDraft, Role};
use crate::room::Room;
use crate::session::{SessionError, SessionStateId};
use crate::{MOTD, VENDOR};
use std::borrow::Cow;
use std::net::Ipv4Addr;
use std::thread;
use std::time::{Duration, SystemTime};

/// How long the host may search for a LAN Minecraft server before giving up.
const SCAN_DEADLINE: Duration = Duration::from_secs(60);
/// A guest profile with no heartbeat for this long is pruned from the roster.
const GUEST_STALE: Duration = Duration::from_secs(30);

/// Host half of a room: find a real LAN server to mirror, stand up the mesh
/// node and the scaffolding API, then keep the room healthy.
pub fn run_host(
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

    let host_motd = config.motd.clone().unwrap_or_else(|| MOTD.to_string());
    let scanner = MinecraftScanner::create(move |motd| motd != host_motd);

    let scan_started = SystemTime::now();
    let port = 'scan: loop {
        thread::sleep(Duration::from_millis(200));
        if let Some(port) = scanner.get_ports().first().copied() {
            break 'scan port;
        }
        if scan_started.elapsed().is_ok_and(|age| age >= SCAN_DEADLINE) {
            logline!(
                "Host",
                "no LAN Minecraft server found within {SCAN_DEADLINE:?}"
            );
            let _ = emitter.set_exception(token, SessionError::HostScanTimeout);
            return;
        }
        if emitter.is_shutdown() || !emitter.can_capture(token) {
            return;
        }
    };

    let token = match emitter.transition(token, |session| {
        session.port = Some(port);
        SessionStateId::HostStarting
    }) {
        Some(token) => token,
        None => return,
    };

    let scaffolding_port = emitter.scaffolding_port();

    let mut args = mesh_arguments(&room, &public_nodes);
    args.push(Argument::HostName(Cow::Owned(format!(
        "scaffolding-mc-server-{scaffolding_port}"
    ))));
    args.push(Argument::IPv4(Ipv4Addr::new(10, 144, 144, 1)));
    args.push(Argument::TcpWhitelist(scaffolding_port));
    args.push(Argument::TcpWhitelist(port));
    args.push(Argument::UdpWhitelist(port));

    let easytier = match overlay::create(&config.data_dir, args) {
        Ok(mesh) => mesh,
        Err(error) => {
            logline!("Host", "cannot start easytier-core: {error}");
            let _ = emitter.set_exception(token, SessionError::OverlaySpawnFailed);
            return;
        }
    };

    let machine_id = ident::machine_id(&config.data_dir)
        .unwrap_or_else(|| "00000000000000000000000000000000".to_string());
    let host_profile = ProfileDraft {
        machine_id,
        name: player_name.unwrap_or_else(|| "Conic Nexus Anonymous Host".to_string()),
        vendor: VENDOR.to_string(),
        kind: Role::Host,
    }
    .build();

    let token = match emitter.transition(token, |session| {
        session.easytier = Some(easytier);
        session.port = Some(port);
        session.profiles = vec![(SystemTime::now(), host_profile)];
        SessionStateId::HostOk
    }) {
        Some(token) => token,
        None => return,
    };

    emitter.emit(Notice::HostReady {
        room_code: room.code.clone(),
        port,
    });

    let monitor = emitter.clone();
    thread::spawn(move || {
        let mut offline_streak = 0;
        loop {
            thread::sleep(Duration::from_secs(5));

            if check_mc_conn(port) {
                offline_streak = 0;
            } else {
                offline_streak += 1;
                if offline_streak >= 3 {
                    let _ = monitor.set_exception(token, SessionError::PingServerRst);
                    return;
                }
            }

            let (changed, left) = {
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
                    session.state = SessionStateId::Exception;
                    session.error = Some(SessionError::HostEasytierCrash);
                    session.commit();
                    monitor.emit(Notice::StateChanged {
                        state: session.state,
                        version: session.version(),
                    });
                    return;
                }

                let mut changed = false;
                let mut left = Vec::new();
                let now = SystemTime::now();
                for i in (1..session.profiles.len()).rev() {
                    let (seen_at, profile) = &session.profiles[i];
                    if now
                        .duration_since(*seen_at)
                        .is_ok_and(|age| age >= GUEST_STALE)
                    {
                        left.push(profile.machine_id().to_string());
                        session.profiles.remove(i);
                        changed = true;
                    }
                }
                (changed, left)
            };

            if changed {
                monitor.commit_shared(|_| {});
                for machine_id in left {
                    monitor.emit(Notice::PlayerLeft { machine_id });
                }
            }
        }
    });
}
