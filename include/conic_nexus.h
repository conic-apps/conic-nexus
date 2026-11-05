/*
 * Conic Nexus
 * Copyright 2022-2026 ConicMC developers. All rights reserved.
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

// Conic Nexus: a protocol-compatible multiplayer runtime for the Conic
// launcher, exposed as a component through a C ABI. The launcher loads this
// library at runtime (typically through libloader) and drives it exclusively
// through the symbols declared below.

#ifndef CONIC_NEXUS_H
#define CONIC_NEXUS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(_WIN32) || defined(__CYGWIN__)
#define CONIC_API __declspec(dllexport)
#else
#define CONIC_API __attribute__((visibility("default")))
#endif

// ---------------------------------------------------------------------------
// Result codes
// ---------------------------------------------------------------------------

enum {
    CONIC_NEXUS_OK                     = 0,
    CONIC_NEXUS_ERR_INVALID_HANDLE     = -1,
    CONIC_NEXUS_ERR_INVALID_ARGUMENT   = -2,
    CONIC_NEXUS_ERR_BAD_STATE          = -3,
    CONIC_NEXUS_ERR_INVALID_ROOM_CODE  = -4,
    CONIC_NEXUS_ERR_ALREADY_ACTIVE     = -5,
    CONIC_NEXUS_ERR_INTERNAL           = -6,
    CONIC_NEXUS_ERR_OUT_OF_MEMORY      = -7,
    CONIC_NEXUS_ERR_NO_EVENT           = -8,
    CONIC_NEXUS_ERR_SHUTTING_DOWN      = -9,
};

// ---------------------------------------------------------------------------
// State and event enums
// ---------------------------------------------------------------------------

/// Session states (payload of the `STATE_CHANGED` event and the `state` field
/// of `ConicNexusState`).
enum ConicNexusState {
    CONIC_NEXUS_STATE_WAITING = 0,
    CONIC_NEXUS_STATE_HOST_SCANNING = 1,
    CONIC_NEXUS_STATE_HOST_STARTING = 2,
    CONIC_NEXUS_STATE_HOST_OK = 3,
    CONIC_NEXUS_STATE_GUEST_CONNECTING = 4,
    CONIC_NEXUS_STATE_GUEST_STARTING = 5,
    CONIC_NEXUS_STATE_GUEST_OK = 6,
    CONIC_NEXUS_STATE_EXCEPTION = 7,
};

/// Event `type` values (the `type` field of `ConicNexusEvent`).
enum ConicNexusEventType {
    CONIC_NEXUS_EVENT_STATE_CHANGED = 0,
    CONIC_NEXUS_EVENT_PLAYER_JOINED = 1,
    CONIC_NEXUS_EVENT_PLAYER_LEFT = 2,
    CONIC_NEXUS_EVENT_HOST_READY = 3,
    CONIC_NEXUS_EVENT_GUEST_READY = 4,
    CONIC_NEXUS_EVENT_FAULT = 5,
};

// ---------------------------------------------------------------------------
// Data structures
// ---------------------------------------------------------------------------

/// A UTF-8 byte span owned by the library. Strings are reference-counted by
/// the caller through `conic_nexus_free_string` (or the `free` helper for the
/// aggregate types).
typedef struct ConicNexusString {
    const char *data;
    uint32_t len;
} ConicNexusString;

/// One notice from the queue, polled with `conic_nexus_poll_event`.
typedef struct ConicNexusEvent {
    uint64_t sequence;
    int32_t type;
    ConicNexusString payload;
} ConicNexusEvent;

/// Current session snapshot, filled by `conic_nexus_get_state`.
typedef struct ConicNexusState {
    uint64_t version;
    int32_t state;
    ConicNexusString room_code;
    ConicNexusString detail;
} ConicNexusState;

/// Startup configuration. Any field may be zeroed to use the default.
typedef struct ConicNexusConfig {
    const ConicNexusString *public_nodes;
    uint32_t public_nodes_count;
    ConicNexusString data_dir;
    ConicNexusString motd;
} ConicNexusConfig;

/// One mesh peer returned by `conic_nexus_query_peers`.
/// `nat` uses the EasyTier NAT codes:
///   0 Unknown, 1 OpenInternet, 2 NoPAT, 3 FullCone, 4 Restricted,
///   5 PortRestricted, 6 Symmetric, 7 SymUdpFirewall,
///   8 SymmetricEasyInc, 9 SymmetricEasyDec
typedef struct ConicNexusPeer {
    ConicNexusString hostname;
    ConicNexusString ipv4;
    int32_t is_local;
    int32_t nat;
} ConicNexusPeer;

/// Session fault codes reported as `error.code` in the Exception state detail:
///   0 cannot reach the host, 1 fingerprint mismatch,
///   2 host rejected the request, 3 invalid scaffolding response,
///   4 Minecraft server connection lost, 5 host EasyTier exited,
///   6 guest EasyTier exited, 7 failed to spawn EasyTier,
///   8 failed to install port forwards, 9 host scan timed out
#define CONIC_NEXUS_SESSION_ERR_HOST_UNREACHABLE 0
#define CONIC_NEXUS_SESSION_ERR_FINGERPRINT_MISMATCH 1
#define CONIC_NEXUS_SESSION_ERR_SCAFFOLDING_REJECTED 2
#define CONIC_NEXUS_SESSION_ERR_SCAFFOLDING_INVALID 3
#define CONIC_NEXUS_SESSION_ERR_SERVER_LOST 4
#define CONIC_NEXUS_SESSION_ERR_HOST_OVERLAY_EXIT 5
#define CONIC_NEXUS_SESSION_ERR_GUEST_OVERLAY_EXIT 6
#define CONIC_NEXUS_SESSION_ERR_OVERLAY_SPAWN_FAILED 7
#define CONIC_NEXUS_SESSION_ERR_PORT_FORWARD_FAILED 8
#define CONIC_NEXUS_SESSION_ERR_HOST_SCAN_TIMEOUT 9

/// Opaque session handle.
typedef struct ConicNexus ConicNexus;
typedef ConicNexus *conic_nexus_handle;

// ---------------------------------------------------------------------------
// Functions
// ---------------------------------------------------------------------------

/// Creates a session. Returns `NULL` on failure.
CONIC_API conic_nexus_handle conic_nexus_create(void);

/// Destroys a session. After this, the handle is permanently invalid.
CONIC_API void conic_nexus_destroy(conic_nexus_handle handle);

/// Applies a configuration. Must be called while the session is Waiting.
CONIC_API int32_t conic_nexus_configure(
    conic_nexus_handle handle,
    const ConicNexusConfig *config);

/// Starts hosting a room. `room_code` may be `NULL` to mint a new one;
/// `player_name` may be `NULL`.
CONIC_API int32_t conic_nexus_create_room(
    conic_nexus_handle handle,
    const char *player_name,
    const char *room_code);

/// Joins an existing room. `player_name` may be `NULL`.
CONIC_API int32_t conic_nexus_join_room(
    conic_nexus_handle handle,
    const char *room_code,
    const char *player_name);

/// Aborts the active session (host or guest) and returns to Waiting.
CONIC_API int32_t conic_nexus_reset_to_waiting(conic_nexus_handle handle);

/// Fills `out` with the current session state. Call `conic_nexus_free_state`
/// on the result when done.
CONIC_API int32_t conic_nexus_get_state(
    conic_nexus_handle handle,
    ConicNexusState *out);

/// Pops the next event into `out`, or returns `CONIC_NEXUS_ERR_NO_EVENT` when
/// the queue is empty. Call `conic_nexus_free_event` on the result when done.
CONIC_API int32_t conic_nexus_poll_event(
    conic_nexus_handle handle,
    ConicNexusEvent *out);

/// Reports whether `room_code` is a well-formed room code. A pure query; never
/// fails. `NULL` or invalid UTF-8 is treated as invalid.
CONIC_API bool conic_nexus_room_code_is_valid(const char *room_code);

/// Returns a static, NUL-terminated version string.
CONIC_API const char *conic_nexus_version(void);

/// Queries the active mesh node for its peers and their NAT types. Fills
/// `out`/`count` (empty on success when the mesh has no peers). Call
/// `conic_nexus_free_peers` on the result when done. Returns
/// `CONIC_NEXUS_ERR_BAD_STATE` when no node is running, or
/// `CONIC_NEXUS_ERR_INTERNAL` when the query failed.
CONIC_API int32_t conic_nexus_query_peers(
    conic_nexus_handle handle,
    ConicNexusPeer **out,
    uint32_t *count);

/// Frees a `ConicNexusPeer` array returned by `conic_nexus_query_peers`.
CONIC_API void conic_nexus_free_peers(
    ConicNexusPeer *peers,
    uint32_t count);

/// Fills `out` with the `limit` most recent log lines as a JSON array of
/// strings (most recent last), so callers can stream EasyTier status in real
/// time. Call `conic_nexus_free_string` on the result when done.
CONIC_API int32_t conic_nexus_recent_logs(
    uint32_t limit,
    ConicNexusString *out);

/// Frees the payload of a string previously returned by the library.
CONIC_API void conic_nexus_free_string(ConicNexusString *value);

/// Frees a `ConicNexusState` returned by `conic_nexus_get_state`.
CONIC_API void conic_nexus_free_state(ConicNexusState *value);

/// Frees a `ConicNexusEvent` returned by `conic_nexus_poll_event`.
CONIC_API void conic_nexus_free_event(ConicNexusEvent *value);

#ifdef __cplusplus
}
#endif

#endif // CONIC_NEXUS_H
