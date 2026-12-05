# `thinsrv` — Universal Thin Server

A lightweight, policy-enforced **UDP File and Display-List UI Server** written in **Rust**, designed for pin-constrained FPGA soft-CPUs (such as Pano G2 and Colorlight boards), 16-bit unsigned processors, and standard host processes (Python, Rust, C, etc.).

## Overview

- **UDP-First & LUT-Friendly:** Uses a compact 12-byte header and 16-bit unsigned, 16-bit-aligned binary records capped within a single MTU (`1024` bytes) so small hardware/soft-CPU UDP stacks require minimal logic and RAM.
- **Display PostScript with Enforced Policy:** Clients send declarative **display lists** and **layout hints** rather than raw pixels. The server enforces IP allowlists, per-session quotas, window/tab isolation, and filesystem sandboxing.
- **Session → Window → Tabs → Display Lists:** Each `session_id` owns one window containing multiple tabs (`tab_id`), each with its own display list and element IDs (`elem_id`).
- **Toolkit-Agnostic UI Layer:** Uses neutral UI element and layout abstractions mapped onto **egui** via the `UiBackend` trait, keeping the wire protocol portable across toolkits and platforms (**macOS first**, plus **Linux** and **Windows**).
- **Sandboxed File Serving:** Root-jailed `OPEN`, `CLOSE`, `STAT`, offset-addressed `READ`/`WRITE`, and **paginated `FILE_LIST`** so large directories never overwhelm small clients.

## Repository Layout

- `docs/ARCHITECTURE_AND_PROTOCOL.md` — Full design intent, policy model, wire protocol tables, and repository architecture.
- `src/proto/` — Protocol constants (`constants.rs`) and safe 16-bit-aligned binary codec (`codec.rs`).
- `src/policy/` — IPv4 allowlist, session leases/takeover rules, and resource quotas (`guard.rs`).
- `src/state/` — Retained `Session -> Window -> Tab -> Element` state store (`session.rs`).
- `src/fs/` — Root-jailed file I/O and paginated directory listing (`sandbox.rs`).
- `src/net/` — UDP socket bridge, duplicate suppression with cached replies, `ACK`/retry queue, and the receiver used by the network thread (`udp.rs`).
- `src/ui/` — Toolkit-agnostic UI types (`types.rs`) and egui renderer bridge (`ui_host.rs`).
- `src/core/` — Packet router and `UI_EVT` serializer (`router.rs`); the shared server state and the network thread that serves datagrams as they arrive (`server.rs`).
- `src/main.rs` — Server entry point and window: it starts the network thread and only draws sessions and sends their UI events.
- `tests/wire_and_policy.rs` — Unit and integration tests for wire encoding, policy enforcement, and file sandboxing.

## Getting Started

### Prerequisites

- Rust toolchain (`rustc` & `cargo`, edition 2021+)
- Git
- Python (for the python example program only)

### Build & Run Tests

```bash
cargo test
```

### Install the git-hooks

```bash
cargo run --example install_hooks
```


### Run the Server

```bash
cargo run
```

By default, `thinsrv` binds to `0.0.0.0:9000`, allows `127.0.0.1`, and serves files from `./thinsrv_root`. Update `PolicyConfig` in `src/main.rs` to add your FPGA board or LAN client IPv4 addresses.

## License

BSD 2-Clause (see [LICENSE](LICENSE))
