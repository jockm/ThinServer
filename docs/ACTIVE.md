# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–29)
**Current Phase:** Phase TS-6 — Live Server & Interactive UI Wiring (Steps 30–34)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md}`

## Active Step
- **Phases TS-0 through TS-5 (Steps 11–29) complete (`thinsrv v0.2.0`, 55/55 tests passing).**
- **Phase TS-6 queued/in progress:**
  - **Step 30:** Wire `GitJobManager` into `ServerCore` / `main.rs` and remove unused `src/ui/egui_backend.rs`.
  - **Step 31:** Wire `KEYS_SET` shortcut matching (`THINS_EVT_KEY`) and `MENU_SET` / built-in tab context menus (`ITEM_EVT` kind 1).
  - **Step 32:** Wire `draw_list` `ITEM_EVT` (kinds 2–5) and arrow-key navigation.
  - **Step 33:** Recursive `egui_dock::DockState` split reconstruction and outbound `LAYOUT_EVT` (`0x33`).
  - **Step 34:** Interactive `draw_code` editing, outbound `CODE_EVT` (`0x31`), ≤10 Hz `CODE_STATE` (`0x32`), and margin-click `ITEM_EVT` (kind 6).
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for docking, no reserved message-type conflicts.
