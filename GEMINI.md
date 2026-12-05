# ThinServer Project Context

## Overview
`thinsrv` is a Rust UDP server and `eframe`/`egui` UI host for pin-constrained, 16-bit unsigned systems and host test clients.

## Protocol & Architecture Conventions
- Wire format is 16-bit unsigned and 16-bit aligned (`u32` split into `lo`/`hi` `u16` words, `align2` padded strings/paths, 12-byte header).
- Keep UI rendering decoupled via `UiHost`, `UiBackend`, and `EguiBackendAdapter`.
- Enforce per-IP allowlisting, session quotas, and root-jailed filesystem sandboxing in `FsSandbox` / `ClientFsManager`.
- Serial console message notes start at `CONSOLE_ATTACH` (`0x80`), `CONSOLE_DETACH` (`0x81`), `CONSOLE_TX` (`0x82`), and `CONSOLE_RX` (`0x83`).

## Workflow & Verification
- Read existing files on disk before proposing edits.
- Run `cargo test` after code changes and verify there are no compiler or test regressions.
