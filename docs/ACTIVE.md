# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–29)
**Current Phase:** Complete — All Roadmap Steps (11–34) Done (`thinsrv` v0.2.0)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md}`

## Active Step
- **All phases TS-0 through TS-6 (Steps 11–34) complete, tested (55/55 passing), committed, and pushed:**
  - **TS-0:** Steps 28, 11–14
  - **TS-1:** Steps 15–19 (`THINS_CAP_UI_LAYOUT` bit 7)
  - **TS-2:** Steps 20–21 (`THINS_CAP_CODE` bit 8)
  - **TS-3:** Steps 22, 27, 23 (`THINS_CAP_DOCK` bit 9, `egui_dock` 0.14)
  - **TS-4:** Steps 25, 24, 26 (`THINS_CAP_ITEMS` bit 10)
  - **TS-5:** Step 29 (`THINS_CAP_GIT` bit 11, opt-in per client)
  - **TS-6:** Steps 30–34 (live `GitJobManager`, `KEYS_SET`/`MENU_SET`, `draw_list` `ITEM_EVT`, recursive `egui_dock` + `LAYOUT_EVT`, interactive `draw_code` + `CODE_EVT`/`CODE_STATE`/margin clicks)
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for docking, no reserved message-type conflicts.
