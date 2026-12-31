# `thinsrv` — Universal Thin Server

A lightweight, policy-enforced **UDP File and Display-List UI Server** written in **Rust**, designed for pin-constrained FPGA soft-CPUs (such as Pano G2 and Colorlight boards), 16-bit unsigned processors, and standard host processes (Python, Rust, C, etc.).

## Overview

- **UDP-First & LUT-Friendly:** Uses a compact 12-byte header and 16-bit unsigned, 16-bit-aligned binary records capped within a single MTU (`1024` bytes) so small hardware/soft-CPU UDP stacks require minimal logic and RAM.
- **Display PostScript with Enforced Policy:** Clients send declarative **display lists** and **layout hints** rather than raw pixels. The server enforces IP allowlists, per-session quotas, window/tab isolation, and filesystem sandboxing.
- **Session → Window → Tabs → Display Lists:** Each `session_id` owns one window containing multiple tabs (`tab_id`), each with its own display list and element IDs (`elem_id`).
- **Toolkit-Agnostic UI Layer:** Uses neutral UI element and layout abstractions mapped onto **egui** via the `UiBackend` trait, keeping the wire protocol portable across toolkits and platforms (**macOS first**, plus **Linux** and **Windows**).
- **Sandboxed File Serving:** Root-jailed `OPEN`, `CLOSE`, `STAT`, offset-addressed `READ`/`WRITE`, and **paginated `FILE_LIST`** so large directories never overwhelm small clients. Client access to `.git` paths is unconditionally blocked in both `FsSandbox` and the 9P2000 server.
- **IDE, Layout & Framebuffer Capabilities (`v0.3.0`, `eframe`/`egui 0.38.1`, `egui_dock 0.23.0`):** Display-list element ordering, layout hints/modes (`AUTO`, `COLS`, `ROWS`), nested `GROUP` boxes, contiguous `CHOICE` groups, `READONLY`/`HIGHLIGHT` flags, viewport-only `THINS_TYPE_CODE` editor with CRC-32 sync/styles/marks, `egui_dock` docking (`LAYOUT_SET`/`LAYOUT_EVT`), `THINS_TYPE_LIST` tree views (4,096 rows), context menus, keyboard shortcuts, opt-in host-side git (`[[clients.git]]`), and the `0x60..=0x67` framebuffer / VNC-like layer (`THINS_CAP_FB`, `RGB565`/`RGBA8888`/`INDEXED8`, `RAW`/`RLE`, pointer/keyboard input).

## Repository Layout

- `docs/ARCHITECTURE_AND_PROTOCOL.md` — Full design intent, policy model, wire protocol tables, and repository architecture.
- `docs/UI.md` — Host UI guide: display-list elements, layouts, docking, code editor, serial console (selection, context menu, scrollback, clear), and framebuffer window.
- `docs/ROADMAP.md` & `docs/ACTIVE.md` — Completed roadmap (Steps 11–47, including Phase TS-7 fixes) and current status.
- `src/proto/` — Protocol constants (`constants.rs`) and safe 16-bit-aligned binary codec (`codec.rs`).
- `src/policy/` — IPv4 allowlist, session leases/takeover rules, and resource quotas (`guard.rs`).
- `src/state/` — Retained `Session -> Window -> Tab -> Element` state store (`session.rs`).
- `src/fs/` — Root-jailed file I/O, `.git` blocking, and paginated directory listing (`sandbox.rs`).
- `src/git/` — Opt-in, hardened host-side git job runner (`mod.rs`).
- `src/net/` — UDP socket bridge, duplicate suppression with cached replies, `ACK`/retry queue, async network proxy (`proxy.rs`), and the receiver used by the network thread (`udp.rs`).
- `src/serial/` — Low-overhead SLIP + CRC-16/CCITT framing (`framing.rs`), standalone auto-reconnecting direct serial consoles (`console.rs`), and protocol-over-serial links mapped to synthetic internal IPs (`link.rs`).
- `src/ui/` — Toolkit-agnostic UI types (`types.rs`), renderer bridge (`ui_host.rs`), code editor buffer/sync (`code_editor.rs`), dock layout tree (`dock.rs`), list/menu/shortcut state (`items.rs`), serial console (`serial_console.rs`), and framebuffer layer (`framebuffer.rs`).
- `src/core/` — Packet router and `UI_EVT` serializer (`router.rs`); the shared server state and the network thread that serves datagrams as they arrive (`server.rs`).
- `src/main.rs` — Server entry point and window (`egui` + `egui_dock`): starts the network thread, draws sessions, and sends their UI events.
- `tests/` — Integration tests for wire/policy, `.git` blocking, host-side git, net proxy, network thread, 9P2000, UI layout, code editor, docking, lists/menus/shortcuts, serial console, and framebuffer (`tests/framebuffer.rs`).
- `examples/` — Test and demo clients including `examples/test_framebuffer.rs` (`cargo run --example test_framebuffer -- 127.0.0.1:9000`).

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

By default, `thinsrv` binds to `0.0.0.0:9000`, allows `127.0.0.1`, and serves files from `./thinsrv_root`. Use `--config <path.toml>` to configure clients, quotas, and optional 9P2000 serving, and `--minimized` to start with the window minimized.

## Security & Threat Model

`thinsrv` is designed for **trusted LANs and private VPNs** (such as Tailscale or WireGuard). It is **not** intended to be exposed directly to the public internet without a VPN or TLS terminator in front of TCP ports.

- **No built-in transport encryption:** Pin-constrained and 16-bit UDP clients cannot comfortably run TLS/DTLS, so traffic relies on network-layer security (LAN isolation, WireGuard/Tailscale, or SSH tunneling).
- **IP allowlisting & sandboxing:** Both the UDP server and the optional 9P2000 TCP server enforce `enforce_allowlist = true` by default, root-jail all file operations (clamping `..` and rejecting symlink escapes), and support `read_only` mode.
- **Safe 9P2000 defaults:** The optional 9P2000 server is disabled by default (`enabled = false`) and binds to `127.0.0.1:5640`. Command endpoints execute directly without a shell, enforce execution timeouts and output caps, and should be restricted with per-endpoint ACLs (`allowed_ips` and/or `read_only = true`) whenever binding beyond loopback.
- **Startup warning:** If 9P2000 is bound to a non-loopback address with `enforce_allowlist = false` and any `command` endpoint lacks `allowed_ips`, `thinsrv` logs a warning to stderr.

## License

BSD 2-Clause (see [LICENSE](LICENSE))
