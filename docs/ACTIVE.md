# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–29)
**Current Phase:** Phase TS-0 — Security & Foundation Fixes
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md}`

## Active Step
- **Resolve ThinServer team questions & begin Phase TS-0**
  - Answer open design questions in `docs/ROADMAP.md` §5 (`THINS_TYPE_CODE` ownership, step split, `egui_dock`/`egui_tiles` vs. `egui 0.29.1`, `.git` blocking default, element ordering / choice grouping).
  - Completed: **Step 28** (`.git` blocking), **Step 11** (`ERROR` instead of `ACK` on `ACK_REQ` failure), **Step 12** (real host timezone in `TIME_GET`), **Step 13** (`NET_OPEN` multi-address & unknown-host vs. refused).
  - Next implementation target: TS-0 fix — **Step 14** (async DNS/connect off network thread).

## Next Phases (Queued)
- **Phase TS-1:** Window Layout & Element Semantics (`THINS_CAP_UI_LAYOUT` bit 7) — Steps **15–19**.
- **Phase TS-2:** Code Editor Element (`THINS_CAP_CODE` bit 8) — Steps **20** (core sync/edit/check, largest item) and **21** (styles/marks/view/state).
- **Phase TS-3:** Docking & Shell Limits (`THINS_CAP_DOCK` bit 9) — Steps **22** (Level 1), **27** (fill window, 64 tabs, limits), **23** (Level 2, post-MVP goal).
- **Phase TS-4:** Lists, Context Menus & Shortcuts (`THINS_CAP_ITEMS` bit 10) — Steps **25**, **24**, **26**.
- **Phase TS-5:** Host-Side Git Operations (`THINS_CAP_GIT` bit 11, ParticleMan later) — Step **29**.
