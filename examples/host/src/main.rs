// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Host example for the Conic Nexus C ABI.
//!
//! Build the library first from the crate root (`cargo build`), then run:
//!
//!     cd examples/host
//!     cargo run
//!
//! The example loads `libconic_nexus.dylib` at runtime through libloader,
//! creates a room (the library mints the room code), prints the code, and
//! streams session events until you press Ctrl-C. Join the room from the
//! `examples/guest` binary with the printed code.
//!
//! Optional argument: the player name shown to guests (default "Example Host").
//!
//! Environment overrides:
//!   CONIC_NEXUS_LIB        path to `libconic_nexus.dylib`
//!                          (default: ../../target/debug/libconic_nexus.dylib)
//!   CONIC_NEXUS_MESH_PEERS whitespace/comma-separated EasyTier peer URLs,
//!                          handed to the library as `public_nodes`
//!                          (default: the public rendezvous list)

use libloader::libloading::Library;
use std::env;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const CONIC_NEXUS_OK: i32 = 0;
const CONIC_NEXUS_ERR_NO_EVENT: i32 = -8;

#[repr(C)]
struct ConicNexusString {
    data: *const c_char,
    len: u32,
}

#[repr(C)]
struct ConicNexusConfig {
    public_nodes: *const ConicNexusString,
    public_nodes_count: u32,
    data_dir: ConicNexusString,
    motd: ConicNexusString,
}

#[repr(C)]
struct ConicNexusState {
    version: u64,
    state: i32,
    room_code: ConicNexusString,
    detail: ConicNexusString,
}

#[repr(C)]
struct ConicNexusEvent {
    sequence: u64,
    r#type: i32,
    payload: ConicNexusString,
}

type Create = extern "C" fn() -> *mut c_void;
type Destroy = extern "C" fn(*mut c_void);
type Configure = extern "C" fn(*mut c_void, *const ConicNexusConfig) -> i32;
type CreateRoom = extern "C" fn(*mut c_void, *const c_char, *const c_char) -> i32;
type GetState = extern "C" fn(*mut c_void, *mut ConicNexusState) -> i32;
type PollEvent = extern "C" fn(*mut c_void, *mut ConicNexusEvent) -> i32;
type Version = extern "C" fn() -> *const c_char;
type FreeState = extern "C" fn(*mut ConicNexusState);
type FreeEvent = extern "C" fn(*mut ConicNexusEvent);

struct Api {
    _library: Library,
    create: Create,
    destroy: Destroy,
    configure: Configure,
    create_room: CreateRoom,
    get_state: GetState,
    poll_event: PollEvent,
    version: Version,
    free_state: FreeState,
    free_event: FreeEvent,
}

impl Api {
    fn load(path: &PathBuf) -> Result<Api, Box<dyn std::error::Error>> {
        let library = unsafe { Library::new(path) }?;
        macro_rules! sym {
            ($name: literal, $ty: ty) => {
                *unsafe { library.get::<$ty>(&$name[..])? }
            };
        }
        Ok(Api {
            create: sym!(b"conic_nexus_create", Create),
            destroy: sym!(b"conic_nexus_destroy", Destroy),
            configure: sym!(b"conic_nexus_configure", Configure),
            create_room: sym!(b"conic_nexus_create_room", CreateRoom),
            get_state: sym!(b"conic_nexus_get_state", GetState),
            poll_event: sym!(b"conic_nexus_poll_event", PollEvent),
            version: sym!(b"conic_nexus_version", Version),
            free_state: sym!(b"conic_nexus_free_state", FreeState),
            free_event: sym!(b"conic_nexus_free_event", FreeEvent),
            _library: library,
        })
    }
}

fn read_string(value: &ConicNexusString) -> String {
    if value.data.is_null() || value.len == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(value.data as *const u8, value.len as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

/// Parses `CONIC_NEXUS_MESH_PEERS` (whitespace- or comma-separated EasyTier
/// peer URLs) into C strings so they can be handed to the library as
/// `public_nodes`, letting the mesh form through a custom relay instead of the
/// public rendezvous servers.
fn mesh_peers_from_env() -> Vec<CString> {
    env::var("CONIC_NEXUS_MESH_PEERS")
        .map(|value| {
            value
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|node| !node.is_empty())
                .map(|node| CString::new(node).expect("mesh peer has NUL"))
                .collect()
        })
        .unwrap_or_default()
}

fn configure(api: &Api, handle: *mut c_void, data_dir: &std::path::Path, motd: &CStr) {
    let mesh_peers = mesh_peers_from_env();
    let mesh_peer_refs: Vec<ConicNexusString> = mesh_peers
        .iter()
        .map(|node| ConicNexusString {
            data: node.as_ptr(),
            len: node.as_bytes().len() as u32,
        })
        .collect();
    let _ = std::fs::create_dir_all(data_dir);
    let data_dir_c = CString::new(data_dir.to_string_lossy().as_bytes()).unwrap();
    let config = ConicNexusConfig {
        public_nodes: if mesh_peer_refs.is_empty() {
            ptr::null()
        } else {
            mesh_peer_refs.as_ptr()
        },
        public_nodes_count: mesh_peer_refs.len() as u32,
        data_dir: ConicNexusString {
            data: data_dir_c.as_ptr(),
            len: data_dir_c.as_bytes().len() as u32,
        },
        motd: ConicNexusString {
            data: motd.as_ptr(),
            len: motd.to_bytes().len() as u32,
        },
    };
    if (api.configure)(handle, &config) != CONIC_NEXUS_OK {
        eprintln!("conic_nexus_configure failed");
        std::process::exit(1);
    }
}

fn poll_event(api: &Api, handle: *mut c_void) -> Option<(u64, i32, String)> {
    let mut raw = ConicNexusEvent {
        sequence: 0,
        r#type: 0,
        payload: ConicNexusString {
            data: ptr::null(),
            len: 0,
        },
    };
    let rc = (api.poll_event)(handle, &mut raw);
    if rc == CONIC_NEXUS_ERR_NO_EVENT {
        return None;
    }
    if rc != CONIC_NEXUS_OK {
        eprintln!("conic_nexus_poll_event failed: {rc}");
        std::process::exit(1);
    }
    let event = (raw.sequence, raw.r#type, read_string(&raw.payload));
    (api.free_event)(&mut raw);
    Some(event)
}

/// Reads the current session snapshot via `conic_nexus_get_state`.
fn session_snapshot(api: &Api, handle: *mut c_void) -> (i32, String) {
    let mut state = ConicNexusState {
        version: 0,
        state: 0,
        room_code: ConicNexusString {
            data: ptr::null(),
            len: 0,
        },
        detail: ConicNexusString {
            data: ptr::null(),
            len: 0,
        },
    };
    if (api.get_state)(handle, &mut state) != CONIC_NEXUS_OK {
        return (-1, String::new());
    }
    let snapshot = (state.state, read_string(&state.room_code));
    (api.free_state)(&mut state);
    snapshot
}

fn event_name(id: i32) -> &'static str {
    match id {
        0 => "StateChanged",
        1 => "PlayerJoined",
        2 => "PlayerLeft",
        3 => "HostReady",
        4 => "GuestReady",
        5 => "Fault",
        _ => "?",
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let player_name = env::args()
        .nth(1)
        .unwrap_or_else(|| "Example Host".to_string());

    let lib_path = env::var_os("CONIC_NEXUS_LIB")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("../../target/debug/libconic_nexus.dylib"));
    if !lib_path.is_file() {
        eprintln!(
            "{} not found — build the library first (`cargo build` at the crate root).",
            lib_path.display()
        );
        std::process::exit(1);
    }
    let api = Api::load(&lib_path)?;
    let version = unsafe { CStr::from_ptr((api.version)()) }.to_string_lossy();
    println!("conic-nexus {version} loaded from {}", lib_path.display());

    let handle = (api.create)();
    if handle.is_null() {
        eprintln!("conic_nexus_create failed");
        std::process::exit(1);
    }

    configure(
        &api,
        handle,
        &env::temp_dir().join("conic-nexus-host-example"),
        c"§a§lConic Nexus Host Example",
    );

    let name = CString::new(player_name.clone())?;
    if (api.create_room)(handle, name.as_ptr(), ptr::null()) != CONIC_NEXUS_OK {
        eprintln!("conic_nexus_create_room failed");
        (api.destroy)(handle);
        std::process::exit(1);
    }
    println!("creating room as {player_name}…");

    let stop = Arc::new(AtomicBool::new(false));
    ctrlc::set_handler({
        let stop = stop.clone();
        move || stop.store(true, Ordering::SeqCst)
    })?;
    println!("press Ctrl-C to stop");

    let mut hosted = false;
    while !stop.load(Ordering::SeqCst) {
        if let Some((sequence, kind, payload)) = poll_event(&api, handle) {
            println!("#{sequence:>4} {:<16} {payload}", event_name(kind));
            match kind {
                3 if !hosted => {
                    let (state, room) = session_snapshot(&api, handle);
                    println!("\nroom is open (state={state}) — share this code: {room}\n");
                    hosted = true;
                }
                5 => {
                    eprintln!("session faulted: {payload}");
                    (api.destroy)(handle);
                    std::process::exit(1);
                }
                _ => {}
            }
        } else {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    println!("\nstopping…");
    (api.destroy)(handle);
    println!("host destroyed");
    Ok(())
}
