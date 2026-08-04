// SPDX-License-Identifier: MIT OR Apache-2.0

// Copyright (c) 2026-present ConicMC Project Developers
use crate::engine::Emitter;
use crate::notice::Notice;
use crate::peer::{Profile, ProfileDraft, Role};
use crate::session::SessionStateId;
use crate::wire::server::RegisteredHandler;
use crate::wire::PacketResponse;
use serde_json::{json, Value};
use std::io;
use std::time::SystemTime;

const NAMED_PROTOCOLS: [(&str, &str); 5] = [
    ("c", "ping"),
    ("c", "protocols"),
    ("c", "server_port"),
    ("c", "player_ping"),
    ("c", "player_profiles_list"),
];

/// Builds the handler table the scaffolding server dispatches requests to.
pub fn build(emitter: &Emitter) -> Vec<RegisteredHandler> {
    vec![
        RegisteredHandler::new("c", "ping", |request, mut data| {
            data.extend_from_slice(request);
            PacketResponse::ok(data)
        }),
        RegisteredHandler::new("c", "protocols", |_, mut data| {
            for (index, (namespace, path)) in NAMED_PROTOCOLS.iter().enumerate() {
                data.extend_from_slice(namespace.as_bytes());
                data.push(b':');
                data.extend_from_slice(path.as_bytes());
                if index != NAMED_PROTOCOLS.len() - 1 {
                    data.push(0);
                }
            }
            PacketResponse::ok(data)
        }),
        {
            let emitter = emitter.clone();
            RegisteredHandler::new("c", "server_port", move |_, data| {
                let port = {
                    let session = emitter.session().lock();
                    if session.state == SessionStateId::HostOk {
                        session.port
                    } else {
                        None
                    }
                };
                match port {
                    Some(port) => {
                        let mut data = data;
                        data.extend_from_slice(&port.to_be_bytes());
                        PacketResponse::ok(data)
                    }
                    None => PacketResponse::fail(32, data),
                }
            })
        },
        {
            let emitter = emitter.clone();
            RegisteredHandler::new("c", "player_ping", move |request, response| {
                let body: Value = serde_json::from_slice(request)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                let name = required(&body, "name")?;
                let machine_id = required(&body, "machine_id")?;
                let vendor = required(&body, "vendor")?;

                enum Outcome {
                    Ack,
                    Renamed,
                    Joined(Profile),
                    Rejected(&'static str),
                }

                let outcome = {
                    let mut session = emitter.session().lock();
                    match session
                        .profiles
                        .iter()
                        .position(|(_, profile)| profile.machine_id() == machine_id)
                    {
                        Some(index) if index >= 1 => {
                            session.profiles[index].0 = SystemTime::now();
                            if session.profiles[index].1.name() == name {
                                Outcome::Ack
                            } else {
                                session.profiles[index].1.rename(name.to_string());
                                Outcome::Renamed
                            }
                        }
                        Some(_) => Outcome::Rejected(
                            "IllegalStateException: Cannot modify host, machine_id may conflict.",
                        ),
                        None => {
                            let profile = ProfileDraft {
                                machine_id: machine_id.to_string(),
                                name: name.to_string(),
                                vendor: vendor.to_string(),
                                kind: Role::Guest,
                            }
                            .build();
                            session.profiles.push((SystemTime::now(), profile.clone()));
                            Outcome::Joined(profile)
                        }
                    }
                };

                match outcome {
                    Outcome::Ack => PacketResponse::ok(response),
                    Outcome::Renamed => {
                        emitter.commit_shared(|_| {});
                        PacketResponse::ok(response)
                    }
                    Outcome::Joined(profile) => {
                        emitter.commit_shared(|_| {});
                        emitter.emit(Notice::PlayerJoined { profile });
                        PacketResponse::ok(response)
                    }
                    Outcome::Rejected(message) => Err(io::Error::other(message)),
                }
            })
        },
        {
            let emitter = emitter.clone();
            RegisteredHandler::new("c", "player_profiles_list", move |_, mut data| {
                let profiles: Vec<Value> = {
                    let session = emitter.session().lock();
                    if session.state != SessionStateId::HostOk {
                        return Err(io::Error::other(
                            "IllegalStateException: Expecting HostOk.",
                        ));
                    }
                    session
                        .profiles
                        .iter()
                        .map(|(_, profile)| {
                            json!({
                                "name": profile.name(),
                                "machine_id": profile.machine_id(),
                                "vendor": profile.vendor(),
                                "kind": role_name(profile.kind()),
                            })
                        })
                        .collect()
                };
                serde_json::to_writer(&mut data, &profiles)?;
                PacketResponse::ok(data)
            })
        },
    ]
}

fn required<'a>(object: &'a Value, key: &str) -> io::Result<&'a str> {
    object
        .as_object()
        .and_then(|map| map.get(key))
        .and_then(Value::as_str)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing field"))
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Host => "HOST",
        Role::Local => "LOCAL",
        Role::Guest => "GUEST",
    }
}
