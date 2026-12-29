# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–57) + Framebuffer Layer (`0x60..=0x67`) + `egui 0.38.1` / `egui_dock 0.23.0` Upgrade
**Current Phase:** Complete — All Roadmap Steps (11–57), Framebuffer Layer, and UI Stack Upgrade Done (`thinsrv` v0.3.0, `92/92` tests passing, 60-minute release soak passed, 0 warnings)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md,ThinServerFixesForParticleBuilder.md,ThinServerWindowForParticleBuilder.md,ThinServerSessionsForParticleBuilder.md,ThinServerSelectingForParticleBuilder.md}`

## Recent Completed Work
- **UI Stack Upgrade (`eframe`/`egui 0.38.1`, `egui_dock 0.23.0`):**
  - Migrated `ThinServerApp` and `demo_serial_console_80x25` to `eframe::App::ui` / `egui::Panel`.
  - Updated `egui_dock` usage (`LeafNode`, `SplitNode`, `TabViewer::id`, `is_closeable`, `OnCloseResponse`, `NodePath`).
  - Updated headless UI tests to `ctx.run_ui`, `textures_delta.clear()`, and `Event::ModifiersChanged`.
  - Verified `92/92` tests and all examples build/pass with 0 warnings.
- **Framebuffer / VNC-like Layer (`0x60..=0x67`, `THINS_CAP_FB` bit 12):**
  - Added `src/ui/framebuffer.rs` (`FramebufferState`, `FramebufferWindow`, codecs) supporting `RGB565`, `RGBA8888`, and `INDEXED8` (256-entry palette), `RAW`/`RLE` offset-addressed rects (`<= 1000` B payload data), solid fills, `FB_FLIP`, and bidirectional `FB_INPUT` events.
  - Wired into `PacketRouter`, `ServerCore`, `ThinServerApp`, and `src/main.rs` with quick-toggle bottom bar and `1x–8x` integer zoom.
  - Added `tests/framebuffer.rs` (5 tests) and `examples/test_framebuffer.rs` interactive demo client.
- **60-Minute Release Soak Test:**
  - `PB_MINUTES=60 cargo test --release --test particlebuilder_typing -- --nocapture` passed in 11.25s (`23725 keys, 23787 edits from the window, 2058 from the client, 4596 refused, 352098 bytes`).
- **Open Questions Resolved (`docs/ROADMAP.md` §5):**
  - Display-list element ordering (Step 15) is the default precedent.
  - Contiguous `CHOICE` grouping (Step 18) confirmed.
  - Unconditional `.git` blocking (Step 28) remains on by default.
  - `egui` / `egui_dock` upgraded to `0.38.1` / `0.23.0`.
- **Previously completed (TS-0 through TS-10, Steps 11–57, `87/87` tests passing at `v0.2.1`):**
  - **TS-0:** Steps 28, 11–14
  - **TS-1:** Steps 15–19 (`THINS_CAP_UI_LAYOUT` bit 7)
  - **TS-2:** Steps 20–21 (`THINS_CAP_CODE` bit 8)
  - **TS-3:** Steps 22, 27, 23 (`THINS_CAP_DOCK` bit 9, `egui_dock`)
  - **TS-4:** Steps 25, 24, 26 (`THINS_CAP_ITEMS` bit 10)
  - **TS-5:** Step 29 (`THINS_CAP_GIT` bit 11, opt-in per client)
  - **TS-6–TS-10:** Steps 30–57 (live wiring, TS-7 fixes, window/multi-session/selection polish)
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for docking, no reserved message-type conflicts, 0-based line indices in all protocol messages (Step 44).
