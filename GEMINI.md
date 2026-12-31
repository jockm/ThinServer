# ThinServer Project Context

## Overview
`thinsrv` is a Rust UDP server and `eframe`/`egui` UI host for pin-constrained, 16-bit unsigned systems and host test clients.

## Protocol & Architecture Conventions
- Wire format is 16-bit unsigned and 16-bit aligned (`u32` split into `lo`/`hi` `u16` words, `align2` padded strings/paths, 12-byte header).
- Keep UI rendering decoupled via `UiHost`, `UiBackend`, and `EguiBackendAdapter`.
- Uses `eframe`/`egui 0.38` (`App::ui`, `Panel`, `ctx.run_ui`, `Event::ModifiersChanged`, `Id::unique`, `textures_delta.clear()` in headless tests) and `egui_dock 0.23`.
- Enforce per-IP allowlisting, session quotas, and root-jailed filesystem sandboxing (including unconditional `.git` blocking) in `FsSandbox` / `ClientFsManager`.
- Framebuffer layer (`THINS_CAP_FB`) uses `0x60..=0x67` (`FB_OPEN`, `FB_OPEN_RESP`, `FB_CLOSE`, `FB_RECT`, `FB_FILL`, `FB_PALETTE`, `FB_FLIP`, `FB_INPUT`).
- Advanced UI (`THINS_CAP_UI_ADVANCED = 1 << 13`, opt-in via `THINS_SESS_FLAG_UI_ADVANCED = 1 << 2`) uses `0x36..=0x39` (`ADV_DISPLAY_SET`, `ADV_ELEM_UPSERT`, `ADV_ELEM_UPDATE`, `UI_EVT_EXT`), keeping the legacy 18-byte `ElementRecord` and v1/0.2.0 limits untouched.
- Serial console message notes start at `CONSOLE_ATTACH` (`0x80`), `CONSOLE_DETACH` (`0x81`), `CONSOLE_TX` (`0x82`), and `CONSOLE_RX` (`0x83`).
- Direct serial consoles (`[[serial_consoles]]`) and protocol-over-serial links (`[[serial_links]]`) live in `src/serial/` using `serialport = "4"`, `8N1` no flow control, auto-reconnect, SLIP + CRC-16/CCITT-FALSE framing, synthetic IPs `127.127.0.1..=254`, and cross-list duplicate-device validation in `ServerConfig::validate_serial()`.

## Workflow & Verification
- Read existing files on disk before proposing edits.
- Run `cargo test` after code changes and verify there are no compiler or test regressions.
- Keep `README.md`, `docs/ACTIVE.md`, `docs/ARCHITECTURE_AND_PROTOCOL.md`, `docs/ROADMAP.md`, and `GEMINI.md` updated whenever protocol, architecture, dependencies, or verification status change.
