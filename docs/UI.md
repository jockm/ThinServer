# `thinsrv` UI Guide & Architecture

This document describes how the `thinsrv` host UI works from both a user and contributor perspective. For wire-level record formats and opcodes, see [ARCHITECTURE_AND_PROTOCOL.md](ARCHITECTURE_AND_PROTOCOL.md).

## 1. Architecture Overview

`thinsrv` decouples the wire protocol and session state from the concrete GUI toolkit (`eframe`/`egui 0.38.1` + `egui_dock 0.23.0`) through a layered pipeline:

```text
SessionState (src/state/session.rs)
   └─ UiHost::render_session (src/ui/ui_host.rs)
        └─ UiBackend trait
             └─ EguiBackendAdapter (src/ui/egui_app.rs)
```

| Module | Responsibility |
| :--- | :--- |
| `src/ui/types.rs` | Toolkit-agnostic `ElementKind`, `LayoutHint`, `TabLayoutMode`, `UiElement`, `UiTab`, `UiWindow`, and `UiEvent`. |
| `src/ui/ui_host.rs` | `UiBackend` trait, `UiHost::render_session`, `effective_layout_hint`, and `plan_layout_rows`. |
| `src/ui/egui_app.rs` | `eframe::App` implementation (`ThinServerApp`), `EguiBackendAdapter`, docking host, window management, and event routing back to the network thread. |
| `src/ui/dock.rs` | Preorder `DockLayout` tree (`Split` / `Stack`), `LAYOUT_SET` (`0x2C`) / `LAYOUT_EVT` (`0x33`) codec, resolution, and Level 2 edge-drop docking. |
| `src/ui/code_editor.rs` | Out-of-element `CodeBuffer` storage, IEEE CRC-32 checks, `CODE_LOAD`/`CODE_EDIT`/`CODE_ACK`/`CODE_STYLE`/`CODE_MARK`/`CODE_VIEW`/`CODE_STATE` codecs and viewport sync. |
| `src/ui/items.rs` | `ListTree` (up to 4,096 rows), context menu (`MENU_SET`/`ITEM_EVT`), and keyboard shortcut (`KEYS_SET`/`THINS_EVT_KEY`) models and codecs. |
| `src/ui/serial_console.rs` | 80×25 ANSI terminal emulator (`SerialConsoleWindow`) for both session consoles (`0x80..=0x83`) and standalone direct serial consoles (`[[serial_consoles]]`). |
| `src/ui/framebuffer.rs` | Framebuffer / VNC-like window (`FramebufferWindow`, `0x60..=0x67`, `THINS_CAP_FB`) with `RGB565`/`RGBA8888`/`INDEXED8`, `RAW`/`RLE`, and pointer/keyboard capture. |

Each `session_id` owns one window containing one or more tabs (`tab_id`), each with an ordered display list of elements (`elem_id`).

---

## 2. Display-List Elements & Layout

### Supported Elements

`UiElement` supports 12 active element kinds:

- `Label` — Static text (respects disabled styling).
- `Button` — Clickable action button emitting events.
- `Toggle` — Stateful boolean switch.
- `Choice` — Contiguous radio/choice selection group.
- `Gauge` — Read-only progress/value bar (`val`, `min_v`, `max_v`).
- `Slider` — Interactive `u16` range slider.
- `Input` — Editable single-line text field with `max_len`.
- `Divider` — Horizontal visual separator.
- `Group` — Nested container box with title and optional column layout argument.
- `Log` — Scrollable text log (`THINS_DEFAULT_LOG_HEIGHT_PX = 220`; `aux1` specifies max retained bytes, not pixel height).
- `Code` — Viewport-only code editor backed by `CodeBuffer` (stored outside `UiElement` so large files are not cloned each frame).
- `List` — Tree-structured list view (`ListTree`) supporting up to 4,096 rows while preserving selection and scroll offset across updates.

### Element Flags

- `HIDDEN` — Skipped during row planning and rendering.
- `DISABLED` — Rendered non-interactive.
- `READONLY` — Passed via `set_element_style` / `draw_code` to prevent edits while allowing inspection.
- `HIGHLIGHT` — Passed via `set_element_style` for visual emphasis.

### Layout Modes & Hints

`plan_layout_rows(mode, arg0, elems)` groups visible elements in declaration order:

- **Tab layout modes:**
  - `AUTO` — Flows elements horizontally on a row unless a hint breaks the row.
  - `COLS` — Wraps rows at `arg0.max(1)` elements per row.
  - `ROWS` — Places each element on its own full-width row.
- **Element layout hints:**
  - `AUTO` — Follows the tab mode. Under `AUTO`, `Gauge`, `Divider`, `Log`, `Code`, and `List` default to `FULL_WIDTH`.
  - `NEW_ROW` — Starts a new row before this element.
  - `FULL_WIDTH` — Occupies its own row.
  - `COMPACT` — Flows inline with adjacent compact/auto elements.
  - `Group` elements always occupy a full-width row.

---

## 3. Docking, Tabs, Menus & Shortcuts

### Docking (`egui_dock`)

Sessions without a `LAYOUT_SET` (`0x2C`) render as a single tab bar. When a client sends `LAYOUT_SET`, `DockLayout` organizes tabs into a preorder tree of:

- `Split` nodes (`horizontal`, `share`, `child_count`).
- `Stack` nodes (`share`, `shown_tab`, `flags`, `tab_ids`), with optional flags:
  - `THINS_DOCK_STACK_MAIN` — Receives any existing tabs not explicitly named in the layout.
  - `THINS_DOCK_STACK_KEEP_EMPTY` — Retains an empty stack.

Users can drag tabs onto the center or any edge (`Left`, `Right`, `Top`, `Bottom`) of a stack (Level 2 docking), or to a window edge. Layout changes are serialized back to the client via `LAYOUT_EVT` (`0x33`).

### Tab Flags

- `THINS_TAB_FLAG_CLOSABLE` — Shows a close button on the tab.
- `THINS_TAB_FLAG_MODIFIED` — Indicates unsaved/modified state.

### Context Menus & Shortcuts

- `LIST_ROWS` / `LIST_REMOVE` update `ListTree` rows hierarchically (`row_id`, `parent`, `after`, `icon`, `menu_no`).
- `MENU_SET` defines context menus attached to elements/rows; selections emit `ITEM_EVT`.
- `KEYS_SET` registers keyboard shortcuts; presses emit `THINS_EVT_KEY`.

---

## 4. Code Editor (`THINS_TYPE_CODE`)

`CodeBuffer` lives outside `UiElement` for efficiency on large source files (capped at 1 MiB/element and 8 MiB/session):

- **Chunked loading:** `CODE_LOAD` (`0x25`) supports out-of-order offset-addressed chunks.
- **Edit synchronization:** Bidirectional `CODE_EDIT` (`0x26`) / `CODE_EVT` (`0x31`) with `edit_no` / `base` tracking and `CODE_ACK` (`0x27`).
- **Integrity checks:** `CODE_CHECK` (`0x28`) / `CODE_CHECK_RESP` (`0x35`) compare length and IEEE CRC-32 (`crc32_ieee`).
- **Styling & markers:** `CODE_STYLE` (`0x29`) applies syntax-highlight runs per line; `CODE_MARK` (`0x2A`) attaches line markers.
- **Viewport & cursor sync:** `CODE_VIEW` (`0x2B`) moves cursor/anchor; `CODE_STATE` (`0x32`) reports visible line count, `top_line`, cursor, and anchor.

---

## 5. Serial Console (`SerialConsoleWindow`)

`SerialConsoleWindow` (`src/ui/serial_console.rs`) provides an **80×25 ANSI/VT terminal emulator** used for both:

- Protocol-attached session consoles (`CONSOLE_ATTACH` `0x80`, `CONSOLE_DETACH` `0x81`, `CONSOLE_TX` `0x82`, `CONSOLE_RX` `0x83`).
- Standalone direct serial consoles configured via `[[serial_consoles]]` (8N1, no flow control, auto-reconnect).

### Title Bar Controls

- Connection badge (`● ATTACHED` / `○ DETACHED`), title, and dimensions (`80x25`).
- **`CR` checkbox:** Converts Enter/newline (`\n` / `\r\n`) to `\r` on transmit.
- **`Reset` button:** Resets terminal font size to the default (`14pt`).
- **Theme selector:** `Light`, `Dark`, or `Ocean` (each defines default foreground, background, and selection highlight colors).
- **Zoom controls (`+` / `-`):** Adjusts monospace font size between `8pt` and `36pt` in `2pt` steps.

### Text Selection, Clipboard & Context Menu

- **Click** the terminal grid to focus it (and clear any active selection).
- **Click and drag** to select text across both the scrollback buffer and the active 80×25 screen. Selection highlights adapt to the active theme.
- **Right-click** anywhere in the terminal grid to open the context menu with:
  - **Copy** (when text is selected) or **Copy Screen** (when nothing is selected).
  - **Paste** (enabled when attached and the clipboard is non-empty).
- **Footer buttons:** **Clear** (clears screen, scrollback, and selection; tooltip: `Clear screen and scrollback (⌘K)`), **Copy**, and **Paste** appear in that order in the footer. Trailing whitespace is trimmed per line when copying a selection.
- Direct serial console titles and status text abbreviate baud rates via `format_baud_rate` (e.g. `1000000` → `1M`, `115200` → `115.2K`, `9600` → `9.6K`).
- **Keyboard shortcuts (when focused):**
  - `⌘C` — Copy selection (or visible screen if no selection).
  - `⌘K` — Clear screen and scrollback (`clear_all()`).
  - `⌘V` — Handled as a `Paste` event (not sent as raw text).
  - `Ctrl+A`..`Ctrl+Z` — Sent as control bytes `0x01`..`0x1A`.
  - Arrow keys, `Home`, `End`, `Delete`, `Backspace`, `Tab`, `Escape`, `Enter` — Translated to standard VT/ANSI sequences.
- On macOS, clipboard state is synchronized from `pbpaste` when input events occur so the **Paste** button and context menu stay up to date.

### Scrollback Buffer & Scrolling

- Lines scrolling off the top of the 80×25 screen are stored in a `VecDeque<Vec<TerminalCell>>` ring buffer capped at `DEFAULT_SCROLLBACK_LIMIT` (**5,000 lines**, configurable via `SerialConsoleWindow::scrollback_limit`).
- **Scroll wheel / trackpad:** Scrolls up and down when hovering over the grid, with smooth pixel accumulation.
- **Scrollbar:** Appears on the right edge whenever scrollback contains lines; drag the thumb or click the track to jump.
- **Pinned reading position:** When scrolled up (`scroll_offset > 0`), new incoming RX output keeps your view anchored on the lines you are reading (adjusting if the oldest lines are evicted at capacity).
- **Live snap-back:** Typing or pasting (`on_console_tx`) automatically snaps `scroll_offset` back to `0` (live bottom).
- **Footer indicator:** Shows `↑ <offset>/<total>` whenever scrolled up into history.
- The cursor is drawn only when it falls inside the visible viewport.
- `CSI 3J` from the remote target clears both the active screen and scrollback history.

### Supported ANSI/VT Sequences

- Control characters: `BEL` (`0x07`), `BS` (`0x08`), `HT` (`0x09`), `LF`/`VT`/`FF` (`0x0A`–`0x0C`), `CR` (`0x0D`), UTF-8 decoding with replacement (`U+FFFD`) on invalid sequences.
- Escape sequences: `ESC 7` / `ESC 8` (save/restore cursor), `ESC c` (reset/clear screen).
- CSI sequences: `CUU`/`CUD`/`CUF`/`CUB` (`A`/`B`/`C`/`D`), `CUP` (`H`/`f`), `ED` (`J`, including `3J` scrollback clear), `EL` (`K`), `s`/`u` (save/restore cursor), `SGR` (`m`: reset, bold, underline, inverse, 16-color foreground/background), and private modes `?25h`/`?25l` (cursor visibility) and `?7h`/`?7l` (autowrap).

---

## 6. Framebuffer Window (`FramebufferWindow`)

For clients needing direct pixel output alongside or instead of display lists, `FramebufferWindow` (`src/ui/framebuffer.rs`, capability `THINS_CAP_FB`) implements opcodes `0x60..=0x67`:

- **Formats:** `RGB565` (2 Bpp), `RGBA8888` (4 Bpp), and `INDEXED8` (1 Bpp with 256-entry palette).
- **Encodings:** `RAW` and `RLE` rectangle uploads with explicit byte offsets (idempotent over UDP).
- **Operations:** `FB_OPEN` / `FB_OPEN_RESP`, `FB_CLOSE`, `FB_RECT`, `FB_FILL`, `FB_PALETTE`, `FB_FLIP` (commits updates to the displayed texture), and `FB_INPUT` (forwards pointer and keyboard events back to the client).

---

## 7. Headless UI Testing (`egui 0.38`)

When writing headless UI tests against `eframe`/`egui 0.38`:

- Use `ctx.run_ui(egui::RawInput::default(), |ui| { ... })`.
- Call `out.textures_delta.clear()` on the returned output.
- Use `ui.scope_id()` (not the deprecated `ui.id()`) when deriving widget IDs.
- See `tests/serial_console.rs` and `tests/framebuffer.rs` for examples.
