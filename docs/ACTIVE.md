# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–29)
**Current Phase:** Phase TS-3 — Docking & Shell Limits (`THINS_CAP_DOCK` bit 9, `egui_dock`)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md}`

## Active Step
- **Phases TS-0 (Steps 28, 11–14), TS-1 (Steps 15–19), and TS-2 (Steps 20–21) complete, tested, and pushed.**
- **Phase TS-3 in progress:** Step **22** done (`DockLayout`, `LAYOUT_SET`/`LAYOUT_EVT`, `THINS_CAP_DOCK` bit 9, `CLOSABLE`/`MODIFIED` tab flags, `THINS_EVT_TAB_CLOSE`, multi-stack `UiHost` rendering); next up Step **27** (fill window, 64 tabs, title limit, console button) and Step **23** (`egui_dock` interactive drag/drop Level 2).
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for Phase TS-3, no reserved message-type conflicts.

## Next Phases (Queued)
- **Phase TS-1:** Window Layout & Element Semantics (`THINS_CAP_UI_LAYOUT` bit 7) — Steps **15–19**.
- **Phase TS-2:** Code Editor Element (`THINS_CAP_CODE` bit 8) — Steps **20** (core sync/edit/check, largest item) and **21** (styles/marks/view/state).
- **Phase TS-3:** Docking & Shell Limits (`THINS_CAP_DOCK` bit 9) — Steps **22** (Level 1), **27** (fill window, 64 tabs, limits), **23** (Level 2, post-MVP goal).
- **Phase TS-4:** Lists, Context Menus & Shortcuts (`THINS_CAP_ITEMS` bit 10) — Steps **25**, **24**, **26**.
- **Phase TS-5:** Host-Side Git Operations (`THINS_CAP_GIT` bit 11, ParticleMan later) — Step **29**.
