# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–53)
**Current Phase:** Complete — All Roadmap Steps (11–53) Done (`thinsrv` v0.2.0, `79/79` tests passing)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md,ThinServerFixesForParticleBuilder.md,ThinServerWindowForParticleBuilder.md}`

## Active Step
- **All phases TS-0 through TS-8 (Steps 11–53) complete and verified (`79/79` tests passing, 0 warnings):**
  - **TS-8 (Steps 48–53, from `ThinServerWindowForParticleBuilder.md` & `particlebuilder_window.patch`):**
    - **48** — Moved editor background `ui.interact(..., editor_id, ...)` behind rows so clicks, double-clicks, drags, margin clicks, and right-click menus reach text/margin; recorded clicked byte offset in `CodeBuffer::menu_at` for text context menu.
    - **49** — Added `ui.interact(..., list_id, ...)` behind list rows and `set_focus_lock_filter` for arrows so clicked lists keep keyboard focus.
    - **50** — Fixed scroll-to-cursor math to include `ui.spacing().item_spacing.y` and scroll only when the cursor line is outside the viewport.
    - **51** — Disabled detached floating windows via `ThinDockViewer::allowed_in_windows -> false` so tabs stay in the layout once.
    - **52** — Added `DockLayout::move_tab_to_window_edge` for "Move to" Left/Right/Bottom Edge (25% full-window edge split).
    - **53** — Recorded `(edit_no, first_shifted_line, delta)` in `CodeBuffer::line_edits` so stale `CODE_STYLE` maps onto moved lines (no wrong colours); stripped `\r\n`/`\r` on paste; gated multi-session shortcuts to at most one session per frame; routed live editor sends strictly through `core.tick_code_edits` to honor the 4-in-flight cap on large pastes.
    - Added all 10 real-mouse/drag/menu/scroll tests in `tests/particlebuilder_window.rs` (`10/10` passing); updated `test_style_mark_view_state_sync` in `tests/code_editor.rs`.
  - **Remaining manual check:** Visual check on macOS/Windows real window + dragging a tab onto each edge with the mouse.
- **Previously completed (TS-0 through TS-6, Steps 11–34, 55/55 tests passing at `7455e3d`):**
  - **TS-0:** Steps 28, 11–14
  - **TS-1:** Steps 15–19 (`THINS_CAP_UI_LAYOUT` bit 7)
  - **TS-2:** Steps 20–21 (`THINS_CAP_CODE` bit 8)
  - **TS-3:** Steps 22, 27, 23 (`THINS_CAP_DOCK` bit 9, `egui_dock` 0.14)
  - **TS-4:** Steps 25, 24, 26 (`THINS_CAP_ITEMS` bit 10)
  - **TS-5:** Step 29 (`THINS_CAP_GIT` bit 11, opt-in per client)
  - **TS-6:** Steps 30–34 (live `GitJobManager`, `KEYS_SET`/`MENU_SET`, `draw_list` `ITEM_EVT`, recursive `egui_dock` + `LAYOUT_EVT`, interactive `draw_code` + `CODE_EVT`/`CODE_STATE`/margin clicks)
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for docking, no reserved message-type conflicts, 0-based line indices in all protocol messages (Step 44).
