# Conic Nexus — Host Example

A minimal host embedding of the Conic Nexus C ABI: opens a room, prints the
room code, and streams session events until you press Ctrl-C.

## Prerequisites

- The library must be built first. From the crate root (`conic-connect/`):

  ```sh
  cargo build
  ```

- A real **LAN Minecraft server listening on port 25565**. The host mirrors
  this server for remote guests. Without one, the example exits after the
  60-second LAN scan deadline with a `HOST_SCAN_TIMEOUT` session error.

## Run

```sh
cd examples/host
cargo run [player_name]
```

- `player_name` is optional (default `Example Host`).
- The room code is minted by the library and printed after `HostReady`.
  Share it with a guest (`examples/guest`).

## What it demonstrates

- `conic_nexus_create` / `conic_nexus_configure` / `conic_nexus_create_room`
- the recommended `poll_event` + `get_state` loop (100 ms cadence)
- `HostReady` (prints the room code), `PlayerJoined`, `PlayerLeft`, `Fault`
- the `HOST_SCANNING → HOST_STARTING → HOST_OK` state flow

The example drives the library through `include/conic_nexus.h` at runtime via
libloader — exactly the integration model Conic Launcher uses.

## Environment

| variable | purpose |
| --- | --- |
| `CONIC_NEXUS_LIB` | path to `libconic_nexus.dylib` (default `../../target/debug/libconic_nexus.dylib`) |
| `CONIC_NEXUS_MESH_PEERS` | whitespace/comma-separated EasyTier peer URLs handed to the library as `public_nodes` |

Exit: press Ctrl-C (the example stops the session and destroys the handle).
