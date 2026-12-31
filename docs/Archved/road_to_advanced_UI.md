# Road to Advanced UI

This roadmap specifies an **opt-in Advanced UI mode** for ThinServer (`THINS_CAP_UI_ADVANCED`). It adds richer controls, relaxes current hard limits, completes missing input states and error reporting, and improves window ergonomics **without changing anything for 16-bit MicroRISC4 or existing v1/0.2.0 clients**.

> **Scope note:** ThinServer's framebuffer layer (`0x60..=0x6F`, `THINS_CAP_FB`, up to `1280x1024` RGBA) is untouched. ParticleMan's next UI phase is a separate immediate-mode (egui-style) Action graphics/UI library targeting ThinServer's framebuffer (dirty rects) and local FPGA displays. This document covers only ThinServer's declarative display-list UI layer.

---

## 1. Two Masters & Compatibility Constraint

ThinServer serves two targets:

1. **16-bit MicroRISC4** — resource-constrained, small UDP datagrams, 16-bit aligned unsigned fields, 16-bit numeric ranges.
2. **32-bit Particle / ParticleMan** (and future Parcore systems) — more memory, richer interactive tools, multiuser login screens.

**Hard requirement:** A client that does not opt into `THINS_CAP_UI_ADVANCED` must see **zero behavioral or wire-format changes**:
- Same message layouts, field widths, opcodes, and event payloads.
- Same v1/0.2.0 limits (32 elements / 1,024-byte display list, 128-byte text, 4 queued events, 16-bit slider/gauge values).
- Every individual UDP datagram stays within `1,024` bytes of payload, little-endian and 16-bit aligned.

---

## 2. Capability Negotiation

Advertise a new capability bit in `SERVER_HELLO_RESP` and `SESSION_OPEN_RESP`:

| Constant | Bit | Meaning |
|---|---|---|
| `THINS_CAP_UI_ADVANCED` | Next free bit after `THINS_CAP_FB` (`1 << 12`) | Server supports Sections 3–6 below |

*(Coordinate bit assignment with any planned `THINS_CAP_AUTH` bit in the `1 << 13` slot.)*

Clients check `THINS_CAP_UI_ADVANCED` at session open and fall back to `THINS_CAP_UI_LAYOUT` (0.2.0) limits and controls when connected to an older server.

---

## 3. Current Baseline (Already in ThinServer 0.2.0)

Do not re-implement these — build on them:

- `THINS_CAP_UI_LAYOUT` (`1 << 7`): display-list order preserved, layout hints (`AUTO`, `NEW_ROW`, `FULL_WIDTH`, `COMPACT`), `GROUP` nesting with `aux0` columns, contiguous `CHOICE` exclusivity, `READONLY`/`HIGHLIGHT` flags, and log pixel height decoupled from `aux1`.
- `THINS_CAP_ITEMS` (`1 << 10`): `THINS_MSG_KEYS_SET` (`0x1B`) custom keyboard shortcuts and `KEY` (`7`) event.
- `THINS_MSG_UI_EVT` (`0x30`): `CLICK=1`, `CHANGE=2`, `SUBMIT=3`, `TAB_SELECT=4`, `WINDOW_CLOSE=5`, `TAB_CLOSE=6`, `KEY=7`.
- `THINS_ERR_*` (`1..=17`, including `THINS_ERR_CONFLICT = 17`).

---

## 4. Step A — Relaxed Limits (Gated on `THINS_CAP_UI_ADVANCED`)

| Limit | Today (v1 / 0.2.0) | Target with `THINS_CAP_UI_ADVANCED` | Notes |
|---|---|---|---|
| Elements per tab | 32 elements / 1,024 bytes | At least **256 elements / 16 KiB** | Keep UDP payloads <= 1,024 bytes via multi-part `DISPLAY_SET` or streamed `ELEM_UPSERT` + explicit commit |
| Text length per element | 128 bytes | At least **1,024 bytes** | Allow chunked text updates for multiline text areas and long labels |
| Queued UI events | 4 (oldest dropped) | At least **32 events** | Coalesce consecutive `CHANGE` events per `elem_id` (slider drag, typing) so discrete events (`CLICK`, `SUBMIT`, `WINDOW_CLOSE`, `TAB_CLOSE`) are not dropped |
| Numeric range (slider, gauge, progress) | `0..=65535` (16-bit) | Full **32-bit** (`i32` / `u32` min, max, value) | Keep legacy 16-bit records unchanged; use extended record/message when `THINS_CAP_UI_ADVANCED` is active |

---

## 5. Step B — Missing Flags, Visual Polish & Explicit Errors

1. **`THINS_ELEM_FLAG_PASSWORD`:**
   - Masks input text (no echo, no copy/reveal by default).
   - Required for ParticleMan multiuser login screens.
2. **Confirm `READONLY` / `HIGHLIGHT` and `GROUP` boxes:**
   - `READONLY` renders non-greyed and ignores user edits.
   - `HIGHLIGHT` stands out visually (accent color or bold).
   - `GROUP` draws a clear enclosing border with title and honors `aux0` column count, including nested groups.
3. **Explicit error replies (`THINS_MSG_ERROR`):**
   - When `ACK_REQ` is set and a UI message cannot be applied, reply with `ERROR` (never `ACK` followed by silent failure) using specific codes for:
     - Unknown element ID
     - Missing or wrong active tab
     - Element count or byte limit exceeded
     - Unknown element type or invalid flag combination
     - Truncated or malformed payload

*(Assign any new `THINS_ERR_*` codes above `THINS_ERR_CONFLICT = 17`.)*

---

## 6. Step C — Additional Controls

Add new neutral `THINS_TYPE_*` codes (assigned from free slots) that obey `THINS_CAP_UI_LAYOUT` ordering and layout hints uniformly:

| Control | Key properties | Events |
|---|---|---|
| **Multiline text area** | Text buffer, optional read-only, visible rows hint | `CHANGE` (coalesced), optional `SUBMIT` |
| **Dropdown / combo box** | List of option strings, selected index | `CHANGE` with selected index |
| **List / table** | Optional column headers, rows of cell strings, selected row | `CHANGE` / select on row click; optional activate/double-click |
| **Numeric stepper / spin box** | 32-bit value, min, max, step | `CHANGE` with new 32-bit value |
| **Checkbox** (distinct from toggle) | Boolean checked state, label | `CHANGE` with `0`/`1` |
| **Spacer / scroll container** | Flexible gap or scrollable region wrapping child elements | None |
| **Tooltip / status hint** | Short helper text attached to an element or tab | None |

---

## 7. Step D (Optional) — Window & Layout Ergonomics

- **Window size hints:** Optional initial/minimum width and height on session/window open.
- **Resize event:** Optional `UI_EVT` reporting new width/height when the user resizes the window (opt-in flag so existing clients get no extra traffic).
- **Default / cancel button hints:** Optional flags marking buttons triggered by `Enter` or `Escape` (complementing `THINS_MSG_KEYS_SET`).

---

## 8. Testing Criteria

Run headless tests with ThinServer's recording `UiBackend` (no display required) plus loopback UDP integration tests.

### 8.1 Capability & Regression
- `SERVER_HELLO_RESP` and `SESSION_OPEN_RESP` advertise `THINS_CAP_UI_ADVANCED` only when enabled.
- Existing v1 / 0.2.0 tests (32-element tabs, 16-bit sliders, `THINS_CAP_UI_LAYOUT` ordering/hints/groups/choices, `THINS_CAP_ITEMS` shortcuts, `THINS_CAP_FB`) pass unchanged.
- Clients that do not negotiate `THINS_CAP_UI_ADVANCED` continue to see original limits and receive no new event types.

### 8.2 Relaxed Limits
- **Large display list:** Populate a tab with **100+ elements** and **> 4 KiB** total via batched `DISPLAY_SET` or streamed `ELEM_UPSERT`; every element renders in exact order with no truncation or drop.
- **Over-limit rejection:** Exceeding the configured advanced cap (e.g., 257 elements or > 16 KiB) returns `THINS_MSG_ERROR` and leaves existing tab state intact.
- **Long text:** **512-byte** and **1,024-byte** strings round-trip intact on label, input, and multiline text area.
- **32-bit ranges:** Slider, gauge, and stepper with `min = -100_000`, `max = 100_000`, `value = 75_000` (and `0..=1_000_000`) store, render, and emit exact 32-bit values without wrapping at `65_535`.
- **Event queue & coalescing:** Emit 50 rapid slider `CHANGE` events followed by a button `CLICK`; the client receives the final slider value **and** the `CLICK` without losing the click.

### 8.3 Flags, Groups & Errors
- `READONLY` element renders non-greyed and ignores user edits.
- `HIGHLIGHT` element emits the highlight style in the backend call.
- `PASSWORD` input masks characters in rendering and prevents copy/reveal.
- Nested `GROUP` elements emit enclosing box calls with title and column count.
- `ELEM_UPDATE` on a non-existent element ID with `ACK_REQ` returns `THINS_MSG_ERROR` (not `ACK`).
- Updating an element on a missing/wrong active tab returns `THINS_MSG_ERROR`.
- Unknown `THINS_TYPE_*` or malformed/truncated payloads return `THINS_MSG_ERROR` and leave the session healthy.

### 8.4 New Controls
- For each control added in Step C (multiline text area, dropdown, list/table, numeric stepper, checkbox, spacer/scroll container, tooltip):
  - Create via `DISPLAY_SET` and `ELEM_UPSERT`.
  - Update via `ELEM_UPDATE` without changing display-list order.
  - Simulate user interaction and verify the emitted `UI_EVT` payload matches the control's value or selected index.
  - Delete via `ELEM_DELETE` and confirm removal.

### 8.5 Optional Window Ergonomics (if Step D is implemented)
- Window size hint is forwarded to the backend on open.
- Resize events are emitted only for sessions that opted in.
- Default/cancel button flags fire on simulated `Enter` / `Escape`.

---

## 9. Decisions & Status (Implemented)

1. **`THINS_CAP_UI_ADVANCED`:** `1 << 13` (next free bit after `THINS_CAP_FB = 1 << 12`; leaves `1 << 14` for `THINS_CAP_AUTH` and `1 << 15` spare). Opt-in per session via `THINS_SESS_FLAG_UI_ADVANCED = 1 << 2`.
2. **Large display-list transport:** Multi-part `DISPLAY_SET` / `ADV_DISPLAY_SET` using `THINS_FLAG_MORE`, staging chunks and committing atomically on the final packet (<= 256 elements / 16 KiB).
3. **32-bit numeric encoding:** Separate extended message/record types (`0x36..=0x39`: `ADV_DISPLAY_SET`, `ADV_ELEM_UPSERT`, `ADV_ELEM_UPDATE`, `UI_EVT_EXT`), leaving the legacy 18-byte `ElementRecord` untouched.
4. **Event coalescing:** Coalesce consecutive `CHANGE` events per `(tab_id, elem_id)` in a 32-event queue (preferring to evict `CHANGE` before discrete events), and expose `dropped_events: u32` in `THINS_MSG_UI_EVT_EXT` (`0x39`).
5. **Scope shipped:** Steps A, B, and C implemented together (including context menus via `THINS_MSG_MENU_SET` / `THINS_MSG_ITEM_EVT` on elements). Step D remains optional for a later iteration.
