# ThinServer Roadmap: Window Layout & ParticleBuilder IDE

This roadmap consolidates two proposals from the Particle project:

- `ThinServerWindowLayout.md` (proposed 2026-12-26) — Steps **11–19** (ParticleMan windowed UI programs)
- `ThinServerForParticleBuilder.md` (proposed 2026-12-28) — Steps **20–29** (ParticleBuilder IDE on macOS, Linux, Windows, and ParticleMan)
- `ThinServerFixesForParticleBuilder.md` (proposed 2026-12-28, against commit `7455e3d`) — Steps **35–47** (review findings & fixes required before ParticleBuilder can build on ThinServer 0.2.0)
- `ThinServerWindowForParticleBuilder.md` (proposed 2026-12-28, against commit `959a38a`) — Steps **48–53** (mouse hit-testing, list focus retention, scrolling, detached dock views, window-edge Move to, stale colour mapping & polish)
- `ThinServerSessionsForParticleBuilder.md` (proposed 2026-12-28, against commit `52bd0e6`) — Steps **54–55** (per-session widget/dock ID isolation, fill-session switcher, focus-tracked shortcut routing)
- `ThinServerSelectingForParticleBuilder.md` (proposed 2026-12-29, against commit `c0a04d1`) — Steps **56–57** (multi-line drag selection with edge scrolling, Enter/Space arrow focus retention)

**Target:** ThinServer (`https://github.com/jockm/ThinServer`), protocol version 1 (baseline commit `dc41184`, v0.2.0 at `7455e3d`).  
**Reference:** `docs/ARCHITECTURE_AND_PROTOCOL.md`

> **Fixed vs. flexible:** Rules under "Must" in the source proposals are contracts ParticleBuilder relies on. Message layouts are suggestions and may be adjusted during implementation.

---

## 1. Master Step Index & Recommended Order

Recommended implementation order from the proposals: **28** (small, urgent standalone fix), then **11–14** / **15–19**, then **20**, **22**, **25**, **24**, **26**, **27**, **21**, and finally **23** and **29**. Step **20** is the largest item and the main dependency for the IDE.

| Step | Phase | Summary | Source | Cap Bit | Status |
|---|---|---|---|---|---|
| 28 | TS-0 | Block client access to `.git` (server + 9P2000) | ParticleBuilder §10 | — | Done |
| 11 | TS-0 | Send `ERROR` instead of `ACK` when `ACK_REQ` fails (or apply before ACK) | WindowLayout §8 | — | Done |
| 12 | TS-0 | Populate real host timezone in `TIME_GET` reply | WindowLayout §8 | — | Done |
| 13 | TS-0 | `NET_OPEN`: try all resolved addresses; distinguish unknown host vs. refused | WindowLayout §8 | — | Done |
| 14 | TS-0 | Perform DNS lookup and `NET_OPEN` connect off the network thread | WindowLayout §8 | — | Done |
| 15 | TS-1 | Draw elements in display-list order (not `BTreeMap` id order) | WindowLayout §3 | 7 | Done |
| 16 | TS-1 | Implement layout hints (`AUTO`, `NEW_ROW`, `FULL_WIDTH`, `COMPACT`) and modes | WindowLayout §4 | 7 | Done |
| 17 | TS-1 | Enclose elements inside `GROUP` containers with `aux0` columns (nested) | WindowLayout §5 | 7 | Done |
| 18 | TS-1 | Exclusive `CHOICE` selection across contiguous `CHOICE` elements | WindowLayout §6 | 7 | Done |
| 19 | TS-1 | Draw `READONLY` and `HIGHLIGHT`; decouple log height from `aux1` byte cap | WindowLayout §7 | — | Done |
| 20 | TS-2 | Code editor element (`THINS_TYPE_CODE`), sync/edit/check protocol | ParticleBuilder §3 | 8 | Done |
| 21 | TS-2 | Code colours (`CODE_STYLE`), margin marks (`CODE_MARK`), view/state sync | ParticleBuilder §4 | 8 | Done |
| 22 | TS-3 | Docking Level 1: edge views, stacks, split editor, tab drag | ParticleBuilder §5 | 9 | Done |
| 27 | TS-3 | Fill-window session flag, window size hints, 64 tabs, title limit, console btn | ParticleBuilder §9 | — | Done |
| 23 | TS-3 | Docking Level 2 (goal, post-MVP): drop any tab on any edge of any stack | ParticleBuilder §5 | 9 | Done |
| 25 | TS-4 | Tree/list element with levels (`THINS_TYPE_LIST`), 4,096 rows, lazy children | ParticleBuilder §7 | 10 | Done |
| 24 | TS-4 | Context menus (`MENU_SET`, `ITEM_EVT`) + built-in tab layout/reset menus | ParticleBuilder §6 | 10 | Done |
| 26 | TS-4 | Session keyboard shortcuts (`KEYS_SET`, `THINS_EVT_KEY`) | ParticleBuilder §8 | 10 | Done |
| 29 | TS-5 | Host-side git operations (ParticleMan, off by default, opt-in per client) | ParticleBuilder §11 | 11 | Done |
| 30 | TS-6 | Wire `GitJobManager` into `ServerCore`/`main.rs`; remove unused `egui_backend.rs` | Live Wiring | 11 | Done |
| 31 | TS-6 | Wire `KEYS_SET` shortcuts (`THINS_EVT_KEY`) and `MENU_SET` / tab context menus | Live Wiring | 10 | Done |
| 32 | TS-6 | Wire `draw_list` `ITEM_EVT` (kinds 2–5) and arrow-key expand/collapse/nav | Live Wiring | 10 | Done |
| 33 | TS-6 | Recursive `egui_dock` split tree build and outbound `LAYOUT_EVT` (`0x33`) | Live Wiring | 9 | Done |
| 34 | TS-6 | Interactive `draw_code` editing, `CODE_EVT` (`0x31`), `CODE_STATE` (`0x32`), margin click | Live Wiring | 8 | Done |
| 35 | TS-7 | Retransmit unacked code edits from `unacked_edits` until `CODE_ACK` | Fixes (Loses work) | 8 | Done |
| 36 | TS-7 | Fix `egui_dock` crash on nested splits and empty stacks | Fixes (Crash) | 9 | Done |
| 37 | TS-7 | Handle resent `CODE_LOAD` chunks, bad UTF-8, and huge `CODE_STYLE` `first_line` | Fixes (Crash) | 8 | Done |
| 38 | TS-7 | Unify typing-hold clock, queue keys during hold, drop stale held client edits | Fixes (Loses work) | 8 | Done |
| 39 | TS-7 | Lock git to `<project>/.git` (`GIT_DIR`/`GIT_WORK_TREE`), literal pathspecs, kill children | Fixes (Security) | 11 | Done |
| 40 | TS-7 | Full code editor interaction: cursor, selection, movement, mouse, clipboard, scroll | Fixes (Not usable) | 8 | Done |
| 41 | TS-7 | Focus-gated keyboard input and shortcuts per editor/list/session | Fixes (Not usable) | 8, 10 | Done |
| 42 | TS-7 | Keep dock layout in sync (new/closed files, shares, flags, shown tab, reset, `LAYOUT_EVT`) | Fixes (Not usable) | 9 | Done |
| 43 | TS-7 | Tab move/split context menus and element right-click menus (`MENU_SET` / `ITEM_EVT`) | Fixes (Missing) | 9, 10 | Done |
| 44 | TS-7 | 0-based line indices in messages, moving styles/marks, disabled BP, `CODE_STATE` throttling | Fixes (Smaller) | 8 | Done |
| 45 | TS-7 | Align git ops (`LOG`, `SHOW`, stderr, `GIT_WRITE` offset, idempotent `GIT_RUN`, limit state) | Fixes (Smaller) | 11 | Done |
| 46 | TS-7 | Complete protocol payload specs in `ARCHITECTURE_AND_PROTOCOL.md` & `thinsrv.example.toml` | Fixes (Document) | — | Done |
| 47 | TS-7 | Render rows, columns, and nested `GROUP` boxes properly in the window backend | Fixes (Missing) | 7 | Done |
| 48 | TS-8 | Fix editor mouse hit-testing (background interact before rows) & `menu_at` | Window Fixes | 8, 10 | Done |
| 49 | TS-8 | Keep keyboard focus on clicked list (`list_id` interact + arrow focus filter) | Window Fixes | 10 | Done |
| 50 | TS-8 | Fix editor scroll-to-cursor (`row_height + item_spacing.y`, only when offscreen) | Window Fixes | 8 | Done |
| 51 | TS-8 | Disallow detached floating dock windows (`allowed_in_windows = false`) | Window Fixes | 9 | Done |
| 52 | TS-8 | Make "Move to" edge split the whole window (`move_tab_to_window_edge`) | Window Fixes | 9 | Done |
| 53 | TS-8 | Map stale `CODE_STYLE` across line edits, strip CR on paste, 1-session shortcuts, 4-in-flight pastes | Window Fixes | 8, 10 | Done |
| 54 | TS-9 | Scope all widget/dock IDs per session & show switcher row for multiple fill sessions | Multi-Session | 8, 9, 10 | Done |
| 55 | TS-9 | Route shortcuts to the session that last gained keyboard focus (fallback: shown/first) | Multi-Session | 10 | Done |
| 56 | TS-10 | Multi-line mouse drag selection & edge auto-scroll (`CodeBuffer::text_drag`) | Selecting Fixes | 8 | Done |
| 57 | TS-10 | Avoid re-requesting focus when already focused so arrows after Enter/Space stay in editor/list | Selecting Fixes | 8, 10 | Done |

**TS-7 recommended order:** move window drawing code out of `src/main.rs` into the library first (for headless `egui::Context::run` tests), then **39** (if git is enabled for anyone), **36** and **37**, **35**, **38**, **41**, **40**, **42**, **43**, **47**, then **44**, **45**, and **46**.

---

## 2. Protocol Conventions & New Identifiers

All new messages follow existing ThinServer v1 conventions: unsigned little-endian fields, 16-bit aligned, `u32` encoded as low word then high word, max payload 1,024 bytes, UTF-8 text padded to an even length. Clients that do not opt in see no change except step 28 (and element order in step 15 unless gated).

### Capability Bits

Advertised in `SESSION_OPEN_RESP` and `SERVER_HELLO_RESP`:

| Bit | Constant | Meaning |
|---|---|---|
| 7 | `THINS_CAP_UI_LAYOUT` | Supports steps 15–18 |
| 8 | `THINS_CAP_CODE` | Supports steps 20 and 21 |
| 9 | `THINS_CAP_DOCK` | Supports step 22 (step 23 reuses the same messages) |
| 10 | `THINS_CAP_ITEMS` | Supports steps 24, 25, and 26 |
| 11 | `THINS_CAP_GIT` | Supports step 29 and it is enabled for this client |

### New Message Types

| Type | Constant | Direction | Step |
|---|---|---|---|
| `0x1B` | `THINS_MSG_KEYS_SET` | Client → Server | 26 |
| `0x25` | `THINS_MSG_CODE_LOAD` | Client → Server | 20 |
| `0x26` | `THINS_MSG_CODE_EDIT` | Client → Server | 20 |
| `0x27` | `THINS_MSG_CODE_ACK` | Client → Server | 20 |
| `0x28` | `THINS_MSG_CODE_CHECK` | Client → Server | 20 |
| `0x29` | `THINS_MSG_CODE_STYLE` | Client → Server | 21 |
| `0x2A` | `THINS_MSG_CODE_MARK` | Client → Server | 21 |
| `0x2B` | `THINS_MSG_CODE_VIEW` | Client → Server | 21 |
| `0x2C` | `THINS_MSG_LAYOUT_SET` | Client → Server | 22 |
| `0x2D` | `THINS_MSG_MENU_SET` | Client → Server | 24 |
| `0x2E` | `THINS_MSG_LIST_ROWS` | Client → Server | 25 |
| `0x2F` | `THINS_MSG_LIST_REMOVE` | Client → Server | 25 |
| `0x31` | `THINS_MSG_CODE_EVT` | Server → Client | 20 |
| `0x32` | `THINS_MSG_CODE_STATE` | Server → Client | 21 |
| `0x33` | `THINS_MSG_LAYOUT_EVT` | Server → Client | 22 |
| `0x34` | `THINS_MSG_ITEM_EVT` | Server → Client | 24, 25 |
| `0x35` | `THINS_MSG_CODE_CHECK_RESP` | Server → Client | 20 |
| `0x90`–`0x96` | `THINS_MSG_GIT_*` | Both | 29 |

### Other New Constants

- **Element types:** `THINS_TYPE_CODE` (11), `THINS_TYPE_LIST` (12)
- **Error code:** `THINS_ERR_CONFLICT` (17)
- **Tab flags (`TAB_SET`):** `THINS_TAB_FLAG_CLOSABLE` (`1 << 2`), `THINS_TAB_FLAG_MODIFIED` (`1 << 3`)
- **Session flag (`SESSION_OPEN`):** `THINS_SESS_FLAG_FILL` (`1 << 1`)
- **UI event kinds (`UI_EVT`):** `THINS_EVT_TAB_CLOSE` (6), `THINS_EVT_KEY` (7)

---

## 3. Phase Breakdown

### Phase TS-0: Security & Foundation Fixes

#### Step 28 — Block Client Access to `.git` (Urgent, Standalone)
Git executes commands configured in `.git/config` and `.git/hooks`. A writable `.git` lets an untrusted client execute arbitrary programs on the host.

- **Must:** Refuse open-for-write, delete, rename (source or destination), create, and setattr on any path containing a `.git` component with `THINS_ERR_ACCESS_DENIED`. Covers `.git` files as well as directories.
- **Must:** Compare case-insensitively and match host filesystem semantics (e.g., Windows `GIT~1` and `.git.`).
- **Must:** Apply identically to the 9P2000 server.
- **Preferred:** Also refuse read/list (`.git/config` may contain URL credentials). Allow a per-client config key to disable only when git (step 29) is not enabled for that client.

#### Steps 11–14 — Earlier ParticleMan Fixes
- **Step 11:** On `ACK_REQ` failure, send `ERROR` instead of `ACK` (currently `ACK` precedes `ERROR`), or apply before acknowledging.
- **Step 12:** Report real host timezone in `TIME_GET` reply (`tz_west` and `tz_minutes` are currently always 0).
- **Step 13:** In `NET_OPEN`, try all resolved addresses (not just the first, e.g., `::1` before `127.0.0.1`), and distinguish unknown host from connection refused (both currently `IO_ERROR`).
- **Step 14:** Run DNS lookup and connect off the network thread so one slow `NET_OPEN` does not stall other boards.

---

### Phase TS-1: Window Layout & Element Semantics (`THINS_CAP_UI_LAYOUT`)

No message format changes are required for steps 15–19.

- **Step 15 — Element ordering:** Draw elements in display-list order instead of `BTreeMap` id order.
  - `DISPLAY_SET` defines order; duplicate ids keep the last record in the first record's slot.
  - `ELEM_UPSERT` preserves position for existing ids, appends new ids.
  - `ELEM_UPDATE` never moves; `ELEM_DELETE` removes from order.
- **Step 16 — Layout hints & modes:**
  - Under `THINS_LAYOUT_AUTO`: `AUTO` (same line if fits, else wrap), `NEW_ROW` (start new line), `FULL_WIDTH` (own full-width line), `COMPACT` (like `AUTO` with tighter spacing). Gauge, divider, and log behave as `FULL_WIDTH` when hinted `AUTO`.
  - `THINS_LAYOUT_COLS`: `layout_arg0` equal-width columns left-to-right; `NEW_ROW` starts a new row; `FULL_WIDTH` spans the row.
  - `THINS_LAYOUT_ROWS`: one element per line (matches current behavior).
- **Step 17 — Groups:** `GROUP` (value != 0) opens a box enclosing its title and following elements until matching close record (`value == 0`) or end of list, with `aux0` columns inside (0 or 1 inherits tab). Must support nesting.
- **Step 18 — Choices:** Clicking a `CHOICE` option updates `val` on all contiguous `CHOICE` elements in display-list order. Any non-`CHOICE` element separates distinct choice groups. Emits one `CHANGE` event with option id and index.
- **Step 19 — Flags & log height:**
  - `THINS_ELEM_FLAG_READONLY`: input displays text without editing; toggle/choice/slider cannot change (not greyed like `DISABLED`).
  - `THINS_ELEM_FLAG_HIGHLIGHT`: visually emphasize element (accent/bold).
  - Log height: `aux1` specifies max retained bytes only; pixel height uses ThinServer's own default (220 px).

---

### Phase TS-2: Code Editor Element (`THINS_CAP_CODE`)

#### Step 20 — `THINS_TYPE_CODE` Editor & Synchronization
ThinServer owns rendering, cursor, selection, and immediate typing echo; both sides keep a copy of the buffer (ThinServer's is displayed, client's is saved). `UI_EVT` cannot carry edits (150 ms retry, drops after 5 tries, possible reordering).

- **Must:**
  - Smoothly hold, edit, and scroll at least the 6,567-line / 232 KB test file.
  - Never lose or reorder an edit; typing is never refused or delayed (client edits lose races).
  - Detect and recover from divergence via `CODE_CHECK` / `CODE_CHECK_RESP` (CRC-32, zlib).
  - Standard editing: cursor, Shift/mouse selection, cut/copy/paste, word/line navigation, 2-way scroll, line numbers, monospace font; Enter and Tab insert text.
  - No local undo stack (client owns undo/redo, routed via step 26 shortcuts).
  - Respect `THINS_ELEM_FLAG_READONLY` (selectable/copyable, not editable).
- **Messages:**
  - `CODE_LOAD` (`0x25`): `tab_id, elem_id, generation (u16), len (u16), total (u32), offset (u32), data[align2(len)]`. Chunks may arrive out of order; read-only until `total` received. LF-only line endings.
  - `CODE_EVT` (`0x31`): `tab_id, elem_id, generation (u16), reserved (u16), edit_no (u32), base (u32), at (u32), removed (u32), len (u16), reserved (u16), data[align2(len)]`. User edits numbered `1, 2, ...`; `base` = last applied client edit; large pastes split with `THINS_FLAG_MORE`. Server retains unacked edits indefinitely while session is open (up to 4 in flight).
  - `CODE_ACK` (`0x27`): `tab_id, elem_id, generation (u16), reserved (u16), edit_no (u32)`.
  - `CODE_EDIT` (`0x26`): same layout as `CODE_EVT` (reversed). Reject stale `base` with `THINS_ERR_CONFLICT` without mutating. Grouped edits use `THINS_FLAG_MORE` (locks typing for max 2 s). Client mutates its copy only after accept. Out-of-order client edits wait; refused numbers are reused.
  - `CODE_CHECK` (`0x28`): `tab_id, elem_id` → `CODE_CHECK_RESP` (`0x35`): `tab_id, elem_id, generation (u16), reserved (u16), edit_no (u32), client_edit_no (u32), length (u32), crc (u32)`.
- **Implementation hints:**
  - Store text outside `UiElement` (`UiHost::render_session` clones all tab elements every frame).
  - Viewport-only line layout (`TextEdit::multiline` lays out the entire buffer).
  - Suggested config limits: `max_code_bytes` = 1 MiB per element, 8 MiB per session (`THINS_ERR_QUOTA_EXCEEDED`).

#### Step 21 — Styling, Margin Marks, View & State
- `CODE_STYLE` (`0x29`): `tab_id, elem_id, generation (u16), line_count (u16), edit_no (u32), first_line (u32)`, then per line `run_count (u16)` + runs `start (u16), len (u16), style (u16)`. Styles: `0` Plain, `1` Keyword, `2` Type, `3` Number, `4` String, `5` Comment, `6` Function, `7` Constant, `8` Operator, `9` Label/register, `10` Directive, `11` Heading. Stale `edit_no` must not overwrite lines edited since; colors track text movement.
- `CODE_MARK` (`0x2A`): `tab_id, elem_id, generation (u16), kind (u16), edit_no (u32), count (u16), reserved (u16), lines[count] (u32[])`. Replaces all marks of `kind`: `1` breakpoint, `2` disabled breakpoint, `3` error, `4` warning, `5` stopped line (full-line highlight), `6` changed since commit. Marks move with lines; margin click emits `ITEM_EVT` kind 6.
- `CODE_VIEW` (`0x2B`): `tab_id, elem_id, generation (u16), flags (u16), edit_no (u32), cursor (u32), anchor (u32)` (flag bit 0 focuses editor).
- `CODE_STATE` (`0x32`, unacked, ≤10 Hz): `tab_id, elem_id, generation (u16), line_count (u16), edit_no (u32), top_line (u32), cursor (u32), anchor (u32)`.

---

### Phase TS-3: Docking & Shell Limits (`THINS_CAP_DOCK`)

#### Step 22 (Level 1) & Step 23 (Level 2, Goal)
- **Level 1 (step 22):** Move views to left/right/bottom, stack views, split center right/down, drag tabs between stacks, drag split borders.
- **Level 2 (step 23, post-MVP):** Drop any tab on any edge of any stack (split) or middle (add to stack).
- Drag preview and layout changes occur locally until drop; tab context menu mirrors drag actions. Sessions without `LAYOUT_SET` render unchanged. Detaching tabs to OS windows is out of scope.
- **`LAYOUT_SET` (`0x2C`) / `LAYOUT_EVT` (`0x33`, `ACK_REQ`, coalesced):** `layout_no (u16), node_count (u16)`, preorder nodes:
  - Split: `kind (u16)` (`1` H, `2` V), `share (u16)` (thousandths), `child_count (u16)`.
  - Stack: `kind (u16)` (`3`), `share (u16)`, `tab_count (u16)`, `shown_tab (u16)`, `flags (u16)` (bit 0 main place, bit 1 keep when empty), `tab_ids[tab_count]`.
  - Missing tabs are omitted; unnamed tabs go to main place; `tab_id == 0` means focused tab.
- **Tabs:** `THINS_TAB_FLAG_CLOSABLE` (`1 << 2`) shows close button emitting `UI_EVT` `THINS_EVT_TAB_CLOSE` (6) without closing locally; `THINS_TAB_FLAG_MODIFIED` (`1 << 3`) shows unsaved indicator.
- **Implementation hints:** Check `egui_dock` or `egui_tiles` compatibility with ThinServer's `egui 0.29.1` (may deliver both levels). Update `UiHost::render_session` to render the shown tab of every stack.

#### Step 27 — Window Fill & Limits
- Add `THINS_SESS_FLAG_FILL` (`1 << 1`) to `SESSION_OPEN`: fill ThinServer's window (if multiple request fill, top tabs switch between them).
- Honor `win_w_hint` / `win_h_hint` as initial size for non-fill sessions.
- Raise `max_tabs_per_session` from 16 to 64.
- Reconcile `THINS_MAX_TITLE_BYTES` (header says 64, router checks 128); 64 is sufficient.
- On fill sessions, show the "80x25 Console" button only when a terminal is attached.

---

### Phase TS-4: Lists, Context Menus & Shortcuts (`THINS_CAP_ITEMS`)

#### Step 25 — Tree/List Element (`THINS_TYPE_LIST`)
- **`LIST_ROWS` (`0x2E`):** `tab_id, elem_id, flags (u16)` (bit 0 clear first), `row_count (u16)`, per row: `row_id (u32), parent (u32), after (u32), flags (u16), icon (u16), menu_no (u16), text_len (u16), text[align2(text_len)]`.
  - `parent == 0` is root; `after == 0` is first. Unknown `parent`/`after` → `THINS_ERR_BAD_ID`.
  - Row flags: bit 0 has children, bit 1 expanded, bit 2 bold, bit 3 grey, bit 4 selected.
  - Icons: `0` none, `1` file, `2` folder, `3` error, `4` warning, `5` info, `6` added, `7` changed, `8` deleted.
  - Supports lazy loading on expand event.
- **`LIST_REMOVE` (`0x2F`):** `tab_id, elem_id, count (u16), reserved (u16), row_ids[count] (u32[])` (removes subtree).
- **Must:** 4,096 rows, up to 255-byte row text, arrow-key navigation/expand/collapse, preserve scroll position and selection across row updates.

#### Step 24 — Context Menus
- Built-in tab menu (when session has layout): move left/right/bottom/other stack, split left/right/up/down, close (if closable), close others, reset layout (to first `LAYOUT_SET` or latest with `layout_no == 0`).
- **`MENU_SET` (`0x2D`):** `tab_id, elem_id, menu_no (u16), entry_count (u16)`, entries: `entry_id (u16), flags (u16)` (bit 0 grey, bit 1 ticked, bit 2 separator above), `text_len (u16), text[align2(text_len)]`. `elem_id == 0` prepends to tab menu; code text uses `menu_no` 1, margin uses 2; `entry_count == 0` clears menu.
- **`ITEM_EVT` (`0x34`, `ACK_REQ`):** `tab_id, elem_id, kind (u16), entry_id (u16), item (u32)`. Kinds: `1` menu chosen, `2` row selected, `3` row opened (double-click/Enter), `4`/`5` row expanded/collapsed, `6` editor margin click.

#### Step 26 — Keyboard Shortcuts
- **`KEYS_SET` (`0x1B`):** `count (u16), reserved (u16)`, entries: `key_id (u16), modifiers (u16), key (u16)` (replaces session list).
  - Modifiers: bit 0 primary (Cmd/Ctrl), bit 1 Shift, bit 2 Alt, bit 3 Ctrl everywhere.
  - `key`: ASCII uppercase/digit/sign, or `257`–`268` (F1–F12), `269` Escape, `270` Enter, `271` Tab.
  - Emits `UI_EVT` `THINS_EVT_KEY` (7) with `key_id`; consumes key so nothing else sees it.
  - Cut, copy, paste, and select-all remain owned by ThinServer and cannot be overridden.

---

### Phase TS-5: Host-Side Git Operations (`THINS_CAP_GIT`, ParticleMan / Later)

Runs git on ThinServer's host using the user's settings/keys without exposing them to ParticleMan clients.

- **Security / Must:**
  1. Off by default; enabled per client/project in TOML (`[[clients.git]]` with `project` inside `root_dir` and `allow = ["read", "commit", "remote"]`).
  2. Fixed op list only (no arbitrary git args/options).
  3. Step 28 is mandatory and cannot be disabled when git is enabled.
  4. Spawn git directly (no shell); paths/branches/messages passed as data after `--` or via stdin; reject branch names starting with `-`.
  5. Explicit repo path (no discovery); disable hooks, `core.fsmonitor`, external/textconv diff, and submodule recursion.
  6. Non-interactive (no password prompts or editor; fail instead).
  7. Off network thread, serialized per project; 120 s timeout and 4 MiB output limit.
- **Operations (`op` 1–12):**
  - `read`: `1` `STATUS` (`--porcelain=v2 --branch -z`), `2` `DIFF` (flag bit 0 staged), `3` `LOG`, `4` `SHOW`, `5` `BRANCHES`.
  - `commit`: `6` `STAGE`, `7` `UNSTAGE`, `8` `COMMIT`, `9` `SWITCH` (flag bit 0 create), `10` `DISCARD`.
  - `remote`: `11` `PULL` (fast-forward/no-merge only), `12` `PUSH` (never force).
- **Messages (`0x90`–`0x96`):** `GIT_OPEN` (`0x90`), `GIT_OPEN_RESP` (`0x91`), `GIT_WRITE` (`0x92`), `GIT_RUN` (`0x93`), `GIT_READ` (`0x94`, non-blocking, offset-idempotent), `GIT_READ_RESP` (`0x95`, states 1 running / 2 ended / 3 limit, `THINS_FLAG_EOF`), `GIT_CLOSE` (`0x96`, cancels). Up to 4 concurrent jobs per session.

### Phase TS-7: ParticleBuilder Fixes (`ThinServerFixesForParticleBuilder.md`, commit `7455e3d`)

Most gaps are in the window code (`src/main.rs`), which the existing 55 library tests do not exercise. **Prerequisite:** move the window drawing code out of `src/main.rs` into the library crate so `tests/` can drive it headlessly with `egui::Context::run` and `RawInput`.

**Verified right in `7455e3d`:** 55/55 tests pass on Linux; `.git` is blocked in all file ops and 9P2000 (step 28 complete); errors replace ACKs instead of following them; limits, cap bits, and opcodes match; out-of-order load, CRC, and stale `base` refusal work; first-child splits and 2-place layouts build correctly (apart from flags/shown tab).

- **Step 35 — Reliable `CODE_EVT` retransmission (Loses work):** Send from `unacked_edits` (via `edits_in_flight()`, max 4) in `ServerCore::tick`, retrying every `150 ms` with no retry limit until `CODE_ACK` covers them (or session/element goes). Send newly typed edits immediately and remove `pending_code_events`.
- **Step 36 — Dock crashes on nested splits & empty stacks (Crash):** Split using the first tab found inside a child subtree instead of an empty tab list (`egui_dock` 0.14 `assert_ne!`). Omit empty stacks without `KEEP_EMPTY`; give empty `KEEP_EMPTY` stacks a ThinServer-only placeholder tab id never sent to the client.
- **Step 37 — Resent `CODE_LOAD` chunks & `CODE_STYLE` bounds (Crash):** Answer chunks for an already-loaded generation with success and no-op. Reset `load_total = None` on invalid UTF-8 so loading can be retried. Ignore `CODE_STYLE` lines past the end of the text (prevent huge allocations on large `first_line`). Consider catching panics in the network thread loop so one bad message cannot stop serving all boards.
- **Step 38 — Client edit groups & held edits (Loses work):** Use the server's monotonic clock (not Unix epoch) for typing hold and `CODE_STATE`. Queue user keystrokes while typing is held and apply them when the group ends. Drop all held `pending_client_edits` on `CONFLICT` or user edit, and prevent a failing held edit from overwriting the reply of the edit that was applied.
- **Step 39 — Lock git to `<project>/.git` (Security):** Set `GIT_DIR=<project>/.git` and `GIT_WORK_TREE=<project>` (do not rely on `GIT_CEILING_DIRECTORIES`). Refuse projects without `.git` in both `from_config` and `open` and log it. Also set `GIT_LITERAL_PATHSPECS=1`, `GIT_SSH_COMMAND="ssh -o BatchMode=yes"`, and kill child processes started by git when stopping a job.
- **Step 40 — Complete code editor interaction (Not usable):** Draw blinking cursor and selection; support arrows, Home/End, Page Up/Down, word nav, doc start/end (with Shift selection); mouse click, drag-select, double-click word; Delete/Backspace (including selection) and typing replacing selection; cut/copy/paste/select-all (paste as one group); scroll to cursor on `CODE_VIEW` and movement; honor `focus_requested`; preserve cursor across client/above-cursor edits; ignore `Event::Text` with Ctrl/Cmd. Use `egui`'s `Galley` for per-row layout/hit-testing.
- **Step 41 — Focus-gated input & shortcuts (Not usable):** Give each editor and list an egui id with `Sense::click_and_drag`, request focus on click, and only handle keys when `has_focus` (with `EventFilter` keeping Tab/arrows/Escape in the editor). Route shortcuts only to the session that has keyboard focus.
- **Step 42 — Keep dock layout in sync (Not usable):** Reconcile session tabs vs. dock each frame (add new tabs to main place, remove closed tabs). Rebuild dock on Reset Layout and on every `LAYOUT_SET` (even same `layout_no`). Compute binary split ratios as share of remaining space (e.g. `200/1000`, then `600/800`). Set `shown_tab` active after building. Preserve stack flags beside the dock. Send `LAYOUT_EVT` only on user change, at drag end (not every frame).
- **Step 43 — Context menus on tabs & elements (Missing):** Add built-in tab menu items: Move to (left/right/bottom edge, each other stack by shown tab), Split (left/right/up/down), Close, Close Others, Reset Layout (rebuilding dock after `drop_tab`/`move_tab`). Show element `MENU_SET` menus on right-click: list row selects row then opens `menu_no`; editor opens menu 1 in text and menu 2 in margin while keeping selection; emit `ITEM_EVT` kind 1.
- **Step 44 — Line indexing, styles, marks & `CODE_STATE` (Smaller):** Use **0-based line indices** everywhere in messages (`CODE_STYLE`, `top_line`, `CODE_MARK`, margin click `ITEM_EVT` kind 6); only the displayed margin number starts at 1. Move stale `CODE_STYLE` colors with lines; keep/shift colors while typing in a line instead of flashing. Draw disabled breakpoints (kind 2). Send `CODE_STATE` only when cursor/selection/view changes, with populated `line_count`.
- **Step 45 — Git operation alignment (Smaller):** Support count/offset and NUL-separated `hash\0author\0time\0subject` for `LOG`; make `SHOW` take commit+path and return file contents; keep stderr out of stdout unless `exit != 0`; add `offset` to `GIT_WRITE`; make repeated `GIT_RUN` idempotent (ACK only); report timeout/limit stops as state `3`.
- **Step 46 — Protocol document & example config (Document):** Add full field-by-field payloads in `docs/ARCHITECTURE_AND_PROTOCOL.md` for `KEYS_SET`, `CODE_*`, `LAYOUT_SET`/`LAYOUT_EVT`, `MENU_SET`, `LIST_ROWS`/`LIST_REMOVE`, `ITEM_EVT`, and `GIT_*`, plus rules for `edit_no`/`base`/`CONFLICT`/groups/`CODE_ACK`, 0-based lines, `THINS_SESS_FLAG_FILL` gating for layouts, and `GIT_READ_RESP` (`u32` `exit`, `offset`). Update `thinsrv.example.toml` (`max_tabs_per_session = 64` and `[[clients.git]]` example — done in docs update).
- **Step 47 — Window rows, columns & groups (Missing):** Keep a stack of child `Ui`s in `EguiBackendAdapter` (or closure-based `UiBackend` API) so `begin_layout_row`/`end_layout_row` lay out `AUTO`/`NEW_ROW`/`COLS` horizontally and `draw_group_begin`/`draw_group_end` actually enclose their child elements inside the box (including nested groups).

**Phase 1 Exit Criteria (for ParticleBuilder):** With a test client layout (files, editor over output list, second editor), open `kernel.act` (232 KB) over a lossy relay; run scripted typing, pasting, selection, cutting, and client edits for an hour; open/close 20 files, move views by menu and drag, and restart from saved layout. Verify equal CRCs, matching layout, and zero crashes.

---

## 4. Verification / Test Matrix

| Step | Key Test |
|---|---|
| 15 | Display list `[30, 10, 20]` renders in that order; upsert 10 keeps slot; upsert 40 appends; delete 10 leaves `[30, 20]` |
| 16 | `NEW_ROW, AUTO, AUTO` share a row; `FULL_WIDTH` breaks to next row; `COLS=2` puts 5 items in 3 rows |
| 17 | Elements between `GROUP` open/close render inside box (including nested group) |
| 18 | Clicking 3rd option updates `val` on all 3 with 1 event; separate choice after a label is unaffected |
| 19 | Log with `aux1=2048` matches height of `aux1=0` |
| 20 | 232 KB file through lossy/reordering/duplicating relay: 1 h scripted edits + client edits → matching CRCs, 0 refused keystrokes; stale `base` → `CONFLICT`; 10 s silent client receives all edits in order |
| 21 | Stale `CODE_STYLE` does not overwrite edited lines and updates moved unchanged lines |
| 22, 23 | Unchanged layout round-trips identically; drops split as expected; unknown tab ids omitted |
| 24 | Every move/split menu entry emits identical `LAYOUT_EVT` to dragging |
| 25 | 4,096 rows; updates above selection preserve selection and scroll offset |
| 26 | Shortcut fires from editor, list, and input without inserting text |
| 28 | Every file op on `.git`, `.GIT`, `a/.git/config`, and rename-to-`.git` returns `ACCESS_DENIED` |
| 29 | Client without git config or outside root → `ACCESS_DENIED`; repo hook does not execute; `--force` file can be staged; hanging push does not block other clients |
| 35 | Type 10 letters with client silent for 10 s, then answer: all 10 arrive in order; 232 KB file over lossy/reordering/duplicating relay ends with matching CRCs |
| 36 | Nested splits (first/middle/last, 3 deep), ParticleBuilder layout, and empty main place (first/last) build and draw without crashing |
| 37 | Resent `CODE_LOAD` chunk after load (new `seq`) ACKs safely; invalid UTF-8 errors and allows retry; `CODE_STYLE` `first_line = 4_000_000_000` allocates no memory |
| 38 | Typing during a client edit group applies after the group finishes; stale held edit 2 is dropped after edit 1 `CONFLICT`; typing resumes after 2 s timeout |
| 39 | Project without `.git` inside an outer repo is refused; fake `HEAD`/`config`/`objects`/`refs` is refused without running filter; `:/` stages nothing |
| 40 | Each key/mouse/clipboard/scroll/focus action on short, long, empty, and multi-byte lines matches expected text and cursor |
| 41 | With 1 list + 2 editors, typing goes only to focused widget; Enter in editor emits no `ITEM_EVT`; arrows move only focused list; input steals no keys |
| 42 | Unchanged layout produces 0 `LAYOUT_EVT` in 10 frames; new tab lands in main place; closed tab removed; drag + Reset restores initial layout with 1 `LAYOUT_EVT`; shares/flags/shown tab match |
| 43 | Move/split tab menu entries match `drop_tab` + 1 `LAYOUT_EVT`; right-click list row + choose menu emits 1 `ITEM_EVT` with row and entry |
| 44 | Stale `CODE_STYLE` follows moved lines; untouched editor sends 0 `CODE_STATE` in 100 frames; mark on line 5 draws at margin `6` and click returns `5` |
| 47 | `NEW_ROW, AUTO, AUTO` share `y` with growing `x`; `COLS=2` yields 2 `x` and 2 `y` values for 4 labels; group & nested-group children sit inside frame |

---

## 5. Open Questions & Decisions

From `ThinServerWindowLayout.md`:
1. **Element ordering (Step 15):** Decided — display-list order is the default precedent (programs emit elements in the order they want them shown).
2. **Contiguous `CHOICE` grouping (Step 18):** Decided — yes, contiguous `CHOICE` elements in display-list order is the rule, consistent with #1.

From `ThinServerForParticleBuilder.md`:
3. **Code editor element (`THINS_TYPE_CODE`):** Decided — approved and implemented.
4. **Implementation ownership:** Decided — implemented in ThinServer.
5. **`egui` / docking crate:** Decided — upgraded to `eframe`/`egui 0.38.1` and `egui_dock 0.23.0`.
6. **Reserved message types/constants:** Decided — no conflicts.
7. **`.git` blocking (Step 28):** Decided — keep unconditional `.git` blocking on by default unless a concrete need arises.
