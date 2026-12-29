# Active Work

**Active Roadmap:** `docs/ROADMAP.md` (ThinServer Window Layout & ParticleBuilder IDE — Steps 11–47)
**Current Phase:** Complete — All Roadmap Steps (11–47) Done (`thinsrv` v0.2.0, `68/68` tests passing)
**Source Proposals:** Particle `Documentation/Proposals/InProgress/{ThinServerWindowLayout.md,ThinServerForParticleBuilder.md,ThinServerFixesForParticleBuilder.md}`

## Active Step
- **All phases TS-0 through TS-7 (Steps 11–47) complete and verified (`68/68` tests passing):**
  - **TS-7 (Steps 35–47):**
    - Extracted window rendering into `thinsrv::ui::egui_app` (`src/ui/egui_app.rs`); `src/main.rs` is now a thin wrapper.
    - **39** — Git locked to `<project>/.git` (`GIT_DIR`/`GIT_WORK_TREE`), `GIT_LITERAL_PATHSPECS=1`, `GIT_SSH_COMMAND="ssh -o BatchMode=yes"`, `.git` required in `from_config` & `open`, process-group kill on cancel/timeout.
    - **37** — Resent `CODE_LOAD` chunks ACK cleanly, bad UTF-8 resets `load_total`, huge `CODE_STYLE` `first_line` ignored without allocation, panic guard on `thinsrv-net`.
    - **35** — `ServerCore::tick_code_edits` retries up to 4 in-flight edits from `unacked_edits` every `150 ms` with no retry limit until `CODE_ACK`.
    - **38** — Window uses `core.now_ms()`, queues user keystrokes during grouped edit hold, clears `pending_client_edits` on `CONFLICT`/user edit/failing held edit.
    - **36** — `egui_dock` tree builder seeds nested splits with real tabs and handles empty stacks with/without `THINS_DOCK_STACK_KEEP_EMPTY`.
    - **41** — Focus-gated editor/list input with `EventFilter` and `Sense::click_and_drag`.
    - **42** — `SessionDockState` reconciles live tabs, rebuilds on every `LAYOUT_SET`/Reset via `dock_revision`, preserves binary shares/flags/`shown_tab`, and emits `LAYOUT_EVT` only on user change at drag end.
    - **40** — Full code editor: blinking cursor, selection highlight, arrows/word/Home/End/PageUp/PageDown/doc start/end + Shift-select, Delete/Backspace, typing replaces selection, cut/copy/paste/select-all, mouse click/drag/double-click word via `Galley`, `CODE_VIEW` scroll to cursor, cursor preserved across client edits.
    - **43** — Tab Move/Split/Close/Close Others/Reset menus (passing node index to `drop_tab`), list row right-click menus, and editor text (`menu_no = 1`) / margin (`menu_no = 2`) right-click menus preserving selection.
    - **44** — 0-based line indices in all messages (display number starts at `1`), disabled breakpoint (`kind = 2`) rendered as `○`, single-line typing preserves and shifts syntax runs, `CODE_STATE` emitted only on change with server clock and real `visible_line_count`.
    - **45** — `LOG` NUL-separated (`-z`, `%H\0%an\0%at\0%s`), `SHOW` `commit\0path`, stderr separated and appended only when `exit != 0`, `GIT_WRITE` offset (`write_at`), idempotent `GIT_RUN`, timeout reports `THINS_GIT_STATE_LIMIT` (`3`).
    - **46** — Complete field-by-field payload specifications in `docs/ARCHITECTURE_AND_PROTOCOL.md`; `thinsrv.example.toml` updated (`max_tabs_per_session = 64` + `[[clients.git]]`).
    - **47** — `EguiBackendAdapter` uses `egui::Frame::group().begin()`/`end()` stack for nested groups and child `Ui` row frames for `AUTO`/`NEW_ROW`/`COLS` horizontal layout (verified by rendered `(x, y)` coordinates in `test_step47_rows_cols_and_group_positions`).
  - **Next:** ParticleBuilder Phase 1 integration soak test (232 KB `kernel.act` over lossy relay) on the Particle side.
- **Previously completed (TS-0 through TS-6, Steps 11–34, 55/55 tests passing at `7455e3d`):**
  - **TS-0:** Steps 28, 11–14
  - **TS-1:** Steps 15–19 (`THINS_CAP_UI_LAYOUT` bit 7)
  - **TS-2:** Steps 20–21 (`THINS_CAP_CODE` bit 8)
  - **TS-3:** Steps 22, 27, 23 (`THINS_CAP_DOCK` bit 9, `egui_dock` 0.14)
  - **TS-4:** Steps 25, 24, 26 (`THINS_CAP_ITEMS` bit 10)
  - **TS-5:** Step 29 (`THINS_CAP_GIT` bit 11, opt-in per client)
  - **TS-6:** Steps 30–34 (live `GitJobManager`, `KEYS_SET`/`MENU_SET`, `draw_list` `ITEM_EVT`, recursive `egui_dock` + `LAYOUT_EVT`, interactive `draw_code` + `CODE_EVT`/`CODE_STATE`/margin clicks)
- **Decisions locked in:** `THINS_TYPE_CODE` approved, `egui_dock` chosen for docking, no reserved message-type conflicts, 0-based line indices in all protocol messages (Step 44).
