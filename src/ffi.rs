// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

//! C ABI surface of Conic Nexus, a multiplayer runtime component loaded by the
//! Conic launcher (typically through libloader). The launcher interacts with
//! this library exclusively through the symbols declared in
//! `include/conic_nexus.h`.
//!
//! The handle is a stable pointer to a `HandleRecord` which owns an
//! `Arc<ConicContext>`. The record is deliberately leaked after destruction so
//! that calls with a stale handle fail with `CONIC_NEXUS_ERR_INVALID_HANDLE`
//! instead of dereferencing freed memory.

use crate::engine::{ConicContext, ContextConfig};
use crate::overlay::NatType;
use crate::room::Room;
use crate::session::SessionStateId;
use std::cell::UnsafeCell;
use std::ffi::{CString, c_char, c_void};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const CONIC_NEXUS_OK: i32 = 0;
const CONIC_NEXUS_ERR_INVALID_HANDLE: i32 = -1;
const CONIC_NEXUS_ERR_INVALID_ARGUMENT: i32 = -2;
const CONIC_NEXUS_ERR_BAD_STATE: i32 = -3;
const CONIC_NEXUS_ERR_INVALID_ROOM_CODE: i32 = -4;
const CONIC_NEXUS_ERR_ALREADY_ACTIVE: i32 = -5;
const CONIC_NEXUS_ERR_INTERNAL: i32 = -6;
const CONIC_NEXUS_ERR_OUT_OF_MEMORY: i32 = -7;
const CONIC_NEXUS_ERR_NO_EVENT: i32 = -8;
const CONIC_NEXUS_ERR_SHUTTING_DOWN: i32 = -9;

#[allow(non_camel_case_types)]
pub type conic_nexus_handle = *mut c_void;

#[repr(C)]
pub struct ConicNexusString {
    data: *const c_char,
    len: u32,
}

#[repr(C)]
pub struct ConicNexusEvent {
    sequence: u64,
    r#type: i32,
    payload: ConicNexusString,
}

#[repr(C)]
pub struct ConicNexusState {
    version: u64,
    state: i32,
    room_code: ConicNexusString,
    detail: ConicNexusString,
}

#[repr(C)]
pub struct ConicNexusConfig {
    public_nodes: *const ConicNexusString,
    public_nodes_count: u32,
    data_dir: ConicNexusString,
    motd: ConicNexusString,
}

#[repr(C)]
pub struct ConicNexusPeer {
    hostname: ConicNexusString,
    ipv4: ConicNexusString,
    is_local: i32,
    nat: i32,
}

struct HandleRecord {
    destroyed: AtomicBool,
    context: UnsafeCell<Option<Arc<ConicContext>>>,
}

impl HandleRecord {
    fn boxed(context: Arc<ConicContext>) -> conic_nexus_handle {
        Box::into_raw(Box::new(HandleRecord {
            destroyed: AtomicBool::new(false),
            context: UnsafeCell::new(Some(context)),
        })) as conic_nexus_handle
    }

    fn borrow(handle: conic_nexus_handle) -> Result<&'static HandleRecord, i32> {
        if handle.is_null() {
            return Err(CONIC_NEXUS_ERR_INVALID_HANDLE);
        }
        let record = unsafe { &*(handle as *const HandleRecord) };
        if record.destroyed.load(Ordering::Acquire) {
            return Err(CONIC_NEXUS_ERR_INVALID_HANDLE);
        }
        Ok(record)
    }

    fn with<T>(&self, f: impl FnOnce(&ConicContext) -> Result<T, i32>) -> Result<T, i32> {
        if self.destroyed.load(Ordering::Acquire) {
            return Err(CONIC_NEXUS_ERR_INVALID_HANDLE);
        }
        let context = unsafe { &*self.context.get() };
        match context.as_ref() {
            Some(ctx) => f(ctx),
            None => Err(CONIC_NEXUS_ERR_INVALID_HANDLE),
        }
    }
}

fn caught<T>(f: impl FnOnce() -> Result<T, i32>) -> Result<T, i32> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(_) => Err(CONIC_NEXUS_ERR_INTERNAL),
    }
}

fn make_string(value: String) -> ConicNexusString {
    let c = CString::new(value).unwrap_or_else(|_| CString::new("\0").expect("nul byte"));
    let len = c.as_bytes().len() as u32;
    ConicNexusString {
        data: c.into_raw(),
        len,
    }
}

fn read_string(value: &ConicNexusString) -> Result<String, i32> {
    if value.data.is_null() || value.len == 0 {
        return Ok(String::new());
    }
    let bytes = unsafe { std::slice::from_raw_parts(value.data as *const u8, value.len as usize) };
    String::from_utf8(bytes.to_vec()).map_err(|_| CONIC_NEXUS_ERR_INVALID_ARGUMENT)
}

fn free_string(value: &mut ConicNexusString) {
    if !value.data.is_null() {
        unsafe { drop(CString::from_raw(value.data as *mut c_char)) };
        value.data = null_mut();
        value.len = 0;
    }
}

fn room_code_from_c(room_code: *const c_char) -> Result<Option<String>, i32> {
    if room_code.is_null() {
        return Ok(None);
    }
    let raw = unsafe { std::ffi::CStr::from_ptr(room_code) };
    let value = raw.to_str().map_err(|_| CONIC_NEXUS_ERR_INVALID_ARGUMENT)?;
    if value.is_empty() {
        return Ok(None);
    }
    match Room::parse(value) {
        Some(_) => Ok(Some(value.to_string())),
        None => Err(CONIC_NEXUS_ERR_INVALID_ROOM_CODE),
    }
}

fn player_name_from_c(player_name: *const c_char) -> Result<Option<String>, i32> {
    if player_name.is_null() {
        return Ok(None);
    }
    let raw = unsafe { std::ffi::CStr::from_ptr(player_name) };
    let value = raw.to_str().map_err(|_| CONIC_NEXUS_ERR_INVALID_ARGUMENT)?;
    Ok(if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    })
}

fn require_waiting(ctx: &ConicContext) -> Result<(), i32> {
    if ctx.emitter().session().lock().state() == SessionStateId::Waiting {
        Ok(())
    } else {
        Err(CONIC_NEXUS_ERR_ALREADY_ACTIVE)
    }
}

static VERSION: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_create() -> conic_nexus_handle {
    match caught(|| {
        let ctx =
            ConicContext::create(ContextConfig::default()).map_err(|_| CONIC_NEXUS_ERR_INTERNAL)?;
        Ok(HandleRecord::boxed(ctx))
    }) {
        Ok(handle) => handle,
        Err(_) => null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_destroy(handle: conic_nexus_handle) {
    let Ok(record) = HandleRecord::borrow(handle) else {
        return;
    };
    if record.destroyed.swap(true, Ordering::AcqRel) {
        return;
    }
    let context = unsafe { (*record.context.get()).take() };
    if let Some(ctx) = context {
        ctx.destroy();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_configure(
    handle: conic_nexus_handle,
    config: *const ConicNexusConfig,
) -> i32 {
    let result = caught(|| {
        let record = HandleRecord::borrow(handle)?;
        record.with(|ctx| {
            let mut public_nodes = Vec::new();
            let mut data_dir = std::env::temp_dir().join("conic-nexus");
            let mut motd = None;

            if !config.is_null() {
                let config = unsafe { &*config };
                if !config.public_nodes.is_null() {
                    for i in 0..config.public_nodes_count as usize {
                        let node = unsafe { &*config.public_nodes.add(i) };
                        public_nodes.push(read_string(node)?);
                    }
                }
                let dir = read_string(&config.data_dir)?;
                if !dir.is_empty() {
                    data_dir = PathBuf::from(dir);
                }
                let motd_value = read_string(&config.motd)?;
                if !motd_value.is_empty() {
                    motd = Some(motd_value);
                }
            }

            if ctx.emitter().session().lock().state() != SessionStateId::Waiting {
                return Err(CONIC_NEXUS_ERR_BAD_STATE);
            }
            ctx.set_config(ContextConfig {
                public_nodes,
                data_dir,
                motd,
            });
            Ok(())
        })
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_create_room(
    handle: conic_nexus_handle,
    player_name: *const c_char,
    room_code: *const c_char,
) -> i32 {
    let result = caught(|| {
        let record = HandleRecord::borrow(handle)?;
        record.with(|ctx| {
            let room_code = room_code_from_c(room_code)?;
            let player_name = player_name_from_c(player_name)?;
            require_waiting(ctx)?;
            ctx.submit_create_room(player_name, room_code, Vec::new());
            Ok(())
        })
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_join_room(
    handle: conic_nexus_handle,
    room_code: *const c_char,
    player_name: *const c_char,
) -> i32 {
    let result = caught(|| {
        let record = HandleRecord::borrow(handle)?;
        record.with(|ctx| {
            if room_code.is_null() {
                return Err(CONIC_NEXUS_ERR_INVALID_ARGUMENT);
            }
            let code = unsafe { std::ffi::CStr::from_ptr(room_code) }
                .to_str()
                .map_err(|_| CONIC_NEXUS_ERR_INVALID_ARGUMENT)?;
            if Room::parse(code).is_none() {
                return Err(CONIC_NEXUS_ERR_INVALID_ROOM_CODE);
            }
            let player_name = player_name_from_c(player_name)?;
            require_waiting(ctx)?;
            ctx.submit_join_room(code.to_string(), player_name, Vec::new());
            Ok(())
        })
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_reset_to_waiting(handle: conic_nexus_handle) -> i32 {
    let result = caught(|| {
        let record = HandleRecord::borrow(handle)?;
        record.with(|ctx| {
            ctx.submit_set_waiting();
            Ok(())
        })
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_get_state(
    handle: conic_nexus_handle,
    out: *mut ConicNexusState,
) -> i32 {
    let result = caught(|| {
        let record = HandleRecord::borrow(handle)?;
        record.with(|ctx| {
            if out.is_null() {
                return Err(CONIC_NEXUS_ERR_INVALID_ARGUMENT);
            }
            let snapshot = ctx.session_snapshot();
            let state = ConicNexusState {
                version: snapshot.version,
                state: snapshot.state as i32,
                room_code: make_string(snapshot.room_code),
                detail: make_string(snapshot.detail.to_string()),
            };
            unsafe { *out = state };
            Ok(())
        })
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_poll_event(
    handle: conic_nexus_handle,
    out: *mut ConicNexusEvent,
) -> i32 {
    let result = caught(|| {
        let record = HandleRecord::borrow(handle)?;
        record.with(|ctx| {
            if out.is_null() {
                return Err(CONIC_NEXUS_ERR_INVALID_ARGUMENT);
            }
            let Some(event) = ctx.poll_event() else {
                return Err(CONIC_NEXUS_ERR_NO_EVENT);
            };
            let event = ConicNexusEvent {
                sequence: ctx.emitter().next_sequence(),
                r#type: event.type_id() as i32,
                payload: make_string(event.payload_json().to_string()),
            };
            unsafe { *out = event };
            Ok(())
        })
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_room_code_is_valid(room_code: *const c_char) -> bool {
    if room_code.is_null() {
        return false;
    }
    let value = unsafe { std::ffi::CStr::from_ptr(room_code) };
    match value.to_str() {
        Ok(value) => Room::is_valid(value),
        Err(_) => false,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_version() -> *const c_char {
    VERSION.as_ptr() as *const c_char
}

/// Maps a `NatType` onto the EasyTier NAT codes used by the C ABI.
fn nat_code(nat: &NatType) -> i32 {
    match nat {
        NatType::Unknown => 0,
        NatType::OpenInternet => 1,
        NatType::NoPAT => 2,
        NatType::FullCone => 3,
        NatType::Restricted => 4,
        NatType::PortRestricted => 5,
        NatType::Symmetric => 6,
        NatType::SymmetricUdpWall => 7,
        NatType::SymmetricEasyIncrease => 8,
        NatType::SymmetricEasyDecrease => 9,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_query_peers(
    handle: conic_nexus_handle,
    out: *mut *mut ConicNexusPeer,
    count: *mut u32,
) -> i32 {
    let result = caught(|| {
        let record = HandleRecord::borrow(handle)?;
        record.with(|ctx| {
            if out.is_null() || count.is_null() {
                return Err(CONIC_NEXUS_ERR_INVALID_ARGUMENT);
            }

            // Only the RPC endpoint and the CLI path are needed; the query
            // itself spawns a process, so it must not hold the session lock.
            let emitter = ctx.emitter();
            let session = emitter.session().lock();
            let (rpc, cli) = match session.easytier.as_ref() {
                Some(mesh) => (mesh.rpc_port(), mesh.cli_path()),
                None => return Err(CONIC_NEXUS_ERR_BAD_STATE),
            };
            drop(session);

            let players = crate::overlay::query_peers(rpc, &cli)
                .ok_or(CONIC_NEXUS_ERR_INTERNAL)?
                .members;

            let peers: Vec<ConicNexusPeer> = players
                .into_iter()
                .map(|member| ConicNexusPeer {
                    hostname: make_string(member.hostname),
                    ipv4: make_string(
                        member
                            .address
                            .map(|address| address.to_string())
                            .unwrap_or_default(),
                    ),
                    is_local: member.is_local as i32,
                    nat: nat_code(&member.nat),
                })
                .collect();

            let len = peers.len() as u32;
            let ptr = if peers.is_empty() {
                null_mut()
            } else {
                Box::into_raw(peers.into_boxed_slice()) as *mut ConicNexusPeer
            };
            unsafe {
                *out = ptr;
                *count = len;
            }
            Ok(())
        })
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_free_peers(peers: *mut ConicNexusPeer, count: u32) {
    if peers.is_null() {
        return;
    }
    let _ = caught(|| {
        let slice = unsafe { std::slice::from_raw_parts_mut(peers, count as usize) };
        for peer in slice.iter_mut() {
            free_string(&mut peer.hostname);
            free_string(&mut peer.ipv4);
        }
        drop(unsafe { Box::from_raw(slice as *mut [ConicNexusPeer]) });
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_recent_logs(limit: u32, out: *mut ConicNexusString) -> i32 {
    let result = caught(|| {
        if out.is_null() {
            return Err(CONIC_NEXUS_ERR_INVALID_ARGUMENT);
        }
        let lines = crate::log::recent(limit as usize);
        let payload = serde_json::to_string(&lines).map_err(|_| CONIC_NEXUS_ERR_INTERNAL)?;
        unsafe { *out = make_string(payload) };
        Ok(())
    });
    match result {
        Ok(()) => CONIC_NEXUS_OK,
        Err(code) => code,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_free_string(value: *mut ConicNexusString) {
    if value.is_null() {
        return;
    }
    let _ = caught(|| {
        free_string(unsafe { &mut *value });
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_free_state(value: *mut ConicNexusState) {
    if value.is_null() {
        return;
    }
    let _ = caught(|| {
        let state = unsafe { &mut *value };
        free_string(&mut state.room_code);
        free_string(&mut state.detail);
        Ok(())
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn conic_nexus_free_event(value: *mut ConicNexusEvent) {
    if value.is_null() {
        return;
    }
    let _ = caught(|| {
        let event = unsafe { &mut *value };
        free_string(&mut event.payload);
        Ok(())
    });
}
