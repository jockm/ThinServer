# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–55)
**Current Phase:** Complete — All Roadmap Steps (11–55) Done (`thinsrv` v0.2.0, `83/83` tests passing)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md,ThinServerFixesForParticleBuilder.md,ThinServerWindowForParticleBuilder.md,ThinServerSessionsForParticleBuilder.md}`

## Active Step
- **All phases TS-0 through TS-9 (Steps 11–55) complete and verified (`83/83` tests passing, 0 warnings):**
  - **TS-9 (Steps 54–55, from `ThinServerSessionsForParticleBuilder.md` & `particlebuilder_sessions.patch`):**
    - **54** — Wrapped `render_session_in_ui` in `ui.push_id(("session", sid), ...)` and gave each `egui_dock::DockArea` its own `("session_dock", sid)` ID so two sessions with identical tab/element numbers never share keyboard focus. Added `SessionSwitch` to draw one fill session at a time with a top switcher row when multiple fill sessions are open (newly opened fill session is shown automatically).
    - **55** — `SessionSwitch` tracks `ctx.memory(|m| m.focused())` before/after each session renders and routes shortcuts to the session where the person last clicked/typed (falling back to the shown fill session, then the first open session).
    - Added 4 multi-session regression tests in `tests/particlebuilder_sessions.rs` (`4/4` passing).
  - **Remaining manual check:** Visual check on macOS/Windows real window.
- **Previously completed (TS-0 through TS-6, Steps 11–34, 55/55 tests passing at `7455e3d`):**
  - **TS-0:** Steps 28, 11–14
  - **TS-1:** Steps 15–19 (`THINS_CAP_UI_LAYOUT` bit 7)
  - **TS-2:** Steps 20–21 (`THINS_CAP_CODE` bit 8)
  - **TS-3:** Steps 22, 27, 23 (`THINS_CAP_DOCK` bit 9, `egui_dock` 0.14)
  - **TS-4:** Steps 25, 24, 26 (`THINS_CAP_ITEMS` bit 10)
  - **TS-5:** Step 29 (`THINS_CAP_GIT` bit 11, opt-in per client)
  - **TS-6:** Steps 30–34 (live `GitJobManager`, `KEYS_SET`/`MENU_SET`, `draw_list` `ITEM_EVT`, recursive `egui_dock` + `LAYOUT_EVT`, interactive `draw_code` + `CODE_EVT`/`CODE_STATE`/margin clicks)
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for docking, no reserved message-type conflicts, 0-based line indices in all protocol messages (Step 44).
