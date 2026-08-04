# Conic Nexus — Guest Example

A minimal guest embedding of the Conic Nexus C ABI: validates a room code,
joins the room, and prints the local address to connect Minecraft to. Session
events stream until you press Ctrl-C.

## Prerequisites

- The library must be built first. From the crate root (`conic-connect/`):

  ```sh
  cargo build
  ```

- A host that already opened a room (`examples/host`).

## Run

```sh
cd examples/guest
cargo run -- <room_code> [player_name]
```

- `<room_code>` is required — a code like `U/XXXX-XXXX-XXXX-XXXX` (use the one
  printed by the host).
- `player_name` is optional (default `Example Guest`).
- After `GuestReady`, connect Minecraft to the printed `127.0.0.1[:port]`
  address.

## What it demonstrates

- `conic_nexus_room_code_is_valid` (validates input before joining)
- `conic_nexus_create` / `conic_nexus_configure` / `conic_nexus_join_room`
- the recommended `poll_event` + `get_state` loop (100 ms cadence)
- `GuestReady` (parses the `url` from its JSON payload), `PlayerJoined`,
  `PlayerLeft`, `Fault`
- the `GUEST_CONNECTING → GUEST_STARTING → GUEST_OK` state flow

The example drives the library through `include/conic_nexus.h` at runtime via
libloader — exactly the integration model Conic Launcher uses.

## Environment

| variable | purpose |
| --- | --- |
| `CONIC_NEXUS_LIB` | path to `libconic_nexus.dylib` (default `../../target/debug/libconic_nexus.dylib`) |
| `CONIC_NEXUS_MESH_PEERS` | whitespace/comma-separated EasyTier peer URLs handed to the library as `public_nodes` |

Exit: press Ctrl-C (the example stops the session and destroys the handle).
