# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–57)
**Current Phase:** Complete — All Roadmap Steps (11–57) Done (`thinsrv` v0.2.1, `87/87` tests passing, 19/19 macOS window test passed at `4877aac`)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md,ThinServerFixesForParticleBuilder.md,ThinServerWindowForParticleBuilder.md,ThinServerSessionsForParticleBuilder.md,ThinServerSelectingForParticleBuilder.md}`

## Active Step
- **All phases TS-0 through TS-10 (Steps 11–57) complete and verified (`87/87` tests passing, 0 warnings):**
  - **TS-10 (Steps 56–57, from `ThinServerSelectingForParticleBuilder.md` & `particlebuilder_selecting.patch`):**
    - **56** — Added `CodeBuffer::text_drag` so mouse drag selection spans across lines (up/down) starting from `press_origin()`, auto-scrolling when the pointer moves above or below the editor clip rect.
    - **57** — Guarded background `request_focus` with `!has_focus` in both `draw_code` and `draw_list` so Enter/Space (which egui reports as clicks on focused widgets) do not drop the arrow-key focus filter on the next frame.
    - Added 3 window tests in `tests/particlebuilder_window.rs` (`13/13` passing) and the 5-minute / 1-hour typing soak test in `tests/particlebuilder_typing.rs` (`1/1` passing, `PB_MINUTES=60` for full hour).
  - **Verified:** macOS `window_test.py` passed 19/19 steps at `4877aac`. ParticleBuilder needs nothing more from ThinServer for now.
- **Previously completed (TS-0 through TS-6, Steps 11–34, 55/55 tests passing at `7455e3d`):**
  - **TS-0:** Steps 28, 11–14
  - **TS-1:** Steps 15–19 (`THINS_CAP_UI_LAYOUT` bit 7)
  - **TS-2:** Steps 20–21 (`THINS_CAP_CODE` bit 8)
  - **TS-3:** Steps 22, 27, 23 (`THINS_CAP_DOCK` bit 9, `egui_dock` 0.14)
  - **TS-4:** Steps 25, 24, 26 (`THINS_CAP_ITEMS` bit 10)
  - **TS-5:** Step 29 (`THINS_CAP_GIT` bit 11, opt-in per client)
  - **TS-6:** Steps 30–34 (live `GitJobManager`, `KEYS_SET`/`MENU_SET`, `draw_list` `ITEM_EVT`, recursive `egui_dock` + `LAYOUT_EVT`, interactive `draw_code` + `CODE_EVT`/`CODE_STATE`/margin clicks)
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for docking, no reserved message-type conflicts, 0-based line indices in all protocol messages (Step 44).
