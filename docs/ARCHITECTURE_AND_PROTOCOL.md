# Universal Thin Server (`thinsrv` v0.2.0) — Architecture, Intent & Wire Protocol Specification

## 1. Intent & Design Philosophy

The **Universal Thin Server (`thinsrv`)** is designed for systems that have Ethernet connectivity but are constrained on general-purpose I/O pins, local storage, or compute/logic resources—such as soft-CPU cores running on FPGA boards (e.g., Pano G2 and Colorlight boards) where LUTs and bidirectional pins must be conserved—as well as ordinary host processes written in Python, Rust, C, or other languages.

Rather than embedding local display controllers, font rasterizers, or mass-storage controllers into every small core, `thinsrv` acts as a network-attached **I/O, File, Time, Discovery, and UI Server** over **UDP**.

### Key Architectural Principles

1. **Display PostScript with Enforced Policy (Not Policy-Free X11):**
   * Clients do not draw raw pixels or manipulate host window internals directly.
   * Instead, clients send declarative **display lists** containing toolkit-agnostic UI elements and high-level **layout rules/hints**.
   * The server acts as the policy broker: it owns window creation, layout enforcement, resource quotas, sandboxing, and user-input routing.
   * **Future Layer Extensibility:** When a heavier core requires direct screen and state ownership, a separate **framebuffer / VNC-like layer** (`0x60..`) can be added alongside the display-list layer under the exact same IP allowlist, session isolation, and policy model.

2. **Toolkit-Agnostic Protocol & Neutral Vocabulary:**
   * Neutral element types (`LABEL`, `BUTTON`, `TOGGLE`, `CHOICE`, `GAUGE`, `SLIDER`, `INPUT`, `DIVIDER`, `GROUP`, `LOG`, `CODE`, `LIST`) and layout hints (`AUTO`, `NEW_ROW`, `FULL_WIDTH`, `COMPACT`) are mapped onto the host UI backend via `UiHost` and `UiBackend`, allowing future backend swaps without breaking clients.

3. **Session-Based Isolation (`session_id`):**
   * Systems may run isolated cores communicating through FIFOs to a UDP bridge without a central OS or multitasking monitor, or they may be independent host processes.
   * Every session request carries an unsigned 16-bit `session_id` (an arbitrary isolation key—often a core ID, though not assumed to be an OS PID).
   * Each `session_id` receives:
     * **One dedicated UI Window**, which can contain **multiple Tabs (`tab_id`)**, each holding its own independent display list and element namespace.
     * **Scoped File Handles (`handle`)**, isolated so one session cannot read, write, or close another session's open files.

4. **16-Bit Unsigned Word & Constant-Driven Wire Design:**
   * A primary target consumer is a **16-bit processor with 16-bit unsigned words**, where signed arithmetic is more expensive and strings are packed byte arrays.
   * All protocol fields are **unsigned** (`u8`, `u16`, and `lo`/`hi` `u16` pairs representing `u32` offsets/values), little-endian, and **aligned/padded to 16-bit (`2`-byte) boundaries**.
   * All sizes, offsets, type codes, flags, and quotas are defined via **named constants** so the protocol can evolve cleanly.
   * **Forward-Compatible Trailing Bytes:** Clients accept reply payloads longer than the fields they know, allowing additive fields (such as modification times in `FILE_STAT_RESP`) without breaking older clients.

5. **Cross-Platform Host Implementation in Rust:**
   * Written in **Rust** for memory safety, strict slice bounds checking on untrusted datagrams, and clean cross-platform support—targeting **macOS first**, with straightforward portability to **Linux** and **Windows**.

---

## 2. Transport, Reliability & Security Policy

* **Transport:** IPv4 UDP (default server port `9000`).
* **IP Allowlist:** The server maintains an explicit allowlist of approved IPv4 addresses (`PolicyConfig::allowed_ips`). Datagrams from unapproved IPs are rejected (`THINS_ERR_UNAPPROVED_IP`)—or silently dropped on broadcast discovery (`SERVER_HELLO`)—before touching session or filesystem state.
* **MTU-Safe Datagrams:** Payloads are capped at `THINS_MAX_PAYLOAD_BYTES` (`1024` bytes) to avoid IP fragmentation and reassembly buffers on constrained UDP stacks.
* **Reliability & Idempotency:**
  * Every packet includes a `seq: u16` sequence number and `flags: u16`.
  * Messages flagged with `THINS_FLAG_ACK_REQ` are dispatched before acknowledging: on failure, only `THINS_MSG_ERROR` is sent (never `THINS_MSG_ACK` followed by `ERROR`); on success, `THINS_MSG_ACK` is sent (unless the reply is already an `ACK`).
  * Duplicate inbound sequence numbers per `(ip, session_id)` are suppressed: the server remembers the last `THINS_RECENT_SEQ_CAP` (`32`) requests of each and the replies it sent for them. A retransmitted request is not handled again; its original replies are sent again, so a client whose reply was lost gets it on retry.
  * `SESSION_OPEN` starts a new sequence space for its `(ip, session_id)`, so a client that resets and starts again from `seq = 1` is not mistaken for a retransmit. Reopening is idempotent, so a retried `SESSION_OPEN` is safe.
  * Sessionless requests (`session_id = 0`: `SERVER_HELLO`, `TIME_GET`) are never suppressed: they change nothing, and are simply answered again.
  * File `READ` and `WRITE` operations carry explicit 32-bit byte offsets (`offset_lo`, `offset_hi`), making retries idempotent over UDP.
* **Quotas, Read-Only Mode & Lease Timeouts:**
  * Enforces caps on concurrent sessions (`max_sessions = 32`), tabs per window (`max_tabs_per_session = 64`), elements per tab (`max_elems_per_tab = 128`), open files per session (`max_open_files_per_session = 16`), open proxy sockets per session (`max_open_sockets_per_session = 16`), title length (`THINS_MAX_TITLE_BYTES = 64`), and code buffers (`1 MiB`/element, `8 MiB`/session).
  * Client access to any path containing a `.git` component (case-insensitive, trailing dots/spaces, Windows 8.3 `GIT~<n>`, and symlinks resolving into `.git`) is blocked with `THINS_ERR_ACCESS_DENIED` in both `FsSandbox` and the 9P2000 server, and `.git` entries are omitted from directory listings.
  * A read-only server or sandbox (`read_only`) rejects mutating file/directory operations with `THINS_ERR_ACCESS_DENIED`.
  * Inactive sessions expire after `session_idle_timeout_ms`, automatically releasing UI resources and closing open file handles and proxy sockets.

---

## 3. Wire Protocol Specification

All multi-byte integers are **unsigned** and **little-endian**. `u32` quantities are transmitted as two consecutive `u16` words (`lo` word first, `hi` word second) to preserve 16-bit alignment. Variable-length byte/text tails are padded with `0x00` to an even byte boundary (`align2(len)`).

### 3.1 Common Packet Header (12 Bytes / 6 Words)

| Byte Offset | Word Index | Field | Type | Description |
| :--- | :--- | :--- | :--- | :--- |
| `0x00` | `0` (low) | `version` | `u8` | Protocol version (`THINS_PROTO_VER = 1`) |
| `0x01` | `0` (high) | `msg_type` | `u8` | Message opcode (`THINS_MSG_*`) |
| `0x02` | `1` | `flags` | `u16` | Bitmask (`ACK_REQ`, `IS_REPLY`, `MORE`, `EOF`) |
| `0x04` | `2` | `session_id` | `u16` | Session isolation identifier (`0` allowed for sessionless `TIME_GET` / `SERVER_HELLO`) |
| `0x06` | `3` | `seq` | `u16` | Unsigned sequence number |
| `0x08` | `4` | `payload_len` | `u16` | Payload byte length (`0..=1024`) |
| `0x0A` | `5` | `status` | `u16` | `0` on requests; `THINS_OK` (`0`) or `THINS_ERR_*` on replies |

### 3.2 Header Flags (`u16`)

* `THINS_FLAG_ACK_REQ` (`1 << 0`): Receiver must emit `THINS_MSG_ACK` echoing `session_id` and `seq`.
* `THINS_FLAG_IS_REPLY` (`1 << 1`): Packet is a server response or error reply.
* `THINS_FLAG_MORE` (`1 << 2`): Additional chunks/pages follow.
* `THINS_FLAG_EOF` (`1 << 3`): End-of-file reached on `FILE_READ_RESP`.

### 3.3 Discovery Messages (`0x00..0x0F`)

* **`THINS_MSG_SERVER_HELLO` (`0x01`)** — Empty payload (`session_id = 0`). Sent to discover servers on the network; answered only if sender IP passes allowlist policy.
* **`THINS_MSG_SERVER_HELLO_RESP` (`0x02`)** — Payload: `proto_ver (u16)`, `capabilities (u16)`, `port (u16)`, `name_len (u16)`, `server_name[align2(name_len)]` (up to `64` bytes).

### 3.4 Session & Tab Messages (`0x10..0x1F`)

* **`THINS_MSG_SESSION_OPEN` (`0x10`)** — Payload: `session_flags (u16)`, `win_w_hint (u16)`, `win_h_hint (u16)`, `title_len (u16)` (`<= 64`), `title[align2(title_len)]`. Flags: `THINS_SESS_FLAG_ALLOW_TAKEOVER` (`1 << 0`), `THINS_SESS_FLAG_FILL` (`1 << 1`, fills ThinServer's window; console button shown only when attached).
* **`THINS_MSG_SESSION_OPEN_RESP` (`0x11`)** — Payload: `max_tabs (u16)`, `max_elems_per_tab (u16)`, `default_tab_id (u16)`, `capabilities (u16)`.
  Opening a `session_id` that is already open (a client that reset, or a takeover allowed by policy) starts it afresh: its window is replaced and any files left open by its previous owner are closed.
* **`THINS_MSG_SESSION_CLOSE` (`0x12`)** — Empty payload. Closes the session, destroys its window/tabs, and closes all open files for `session_id`.
* **`THINS_MSG_SESSION_PING` (`0x13`) / `THINS_MSG_SESSION_PONG` (`0x14`)** — Empty payload. Refreshes the session idle lease.
* **`THINS_MSG_ACK` (`0x15`) / `THINS_MSG_ERROR` (`0x16`)** — Empty payload; `status` holds `THINS_OK` (`0`) or `THINS_ERR_*` (`1..=17`, including `THINS_ERR_CONFLICT = 17`).
* **`THINS_MSG_TAB_SET` (`0x18`)** — Payload: `tab_id (u16)`, `tab_flags (u16)` (`THINS_TAB_FLAG_CLOSABLE = 1 << 2`, `THINS_TAB_FLAG_MODIFIED = 1 << 3`), `layout_mode (u16)`, `layout_arg0 (u16)`, `title_len (u16)`, `title[align2(title_len)]`.
* **`THINS_MSG_TAB_SELECT` (`0x19`)** — Payload: `tab_id (u16)`.
* **`THINS_MSG_TAB_CLOSE` (`0x1A`)** — Payload: `tab_id (u16)`.
* **`THINS_MSG_KEYS_SET` (`0x1B`, `THINS_CAP_ITEMS`)** — Replaces the session's custom keyboard shortcuts (`count`, `reserved`, entries `key_id`, `modifiers`, `key`). Primary-modifier Cut/Copy/Paste/Select-All (`X`/`C`/`V`/`A`) are reserved by ThinServer and filtered out.

### 3.5 UI Display-List, Element, Code, Docking, Item & Event Messages (`0x20..0x3F`)

Capabilities advertised in `SERVER_HELLO_RESP` and `SESSION_OPEN_RESP`:
`THINS_CAP_FILE_OPS` (`1 << 0`), `THINS_CAP_TIME` (`1 << 1`), `THINS_CAP_LONG_NAMES` (`1 << 2`), `THINS_CAP_META` (`1 << 3`), `THINS_CAP_HELLO` (`1 << 4`), `THINS_CAP_NET_PROXY` (`1 << 5`), `THINS_CAP_CONSOLE` (`1 << 6`), `THINS_CAP_UI_LAYOUT` (`1 << 7`), `THINS_CAP_CODE` (`1 << 8`), `THINS_CAP_DOCK` (`1 << 9`), `THINS_CAP_ITEMS` (`1 << 10`), and `THINS_CAP_GIT` (`1 << 11`, set per client IP only when `[[clients.git]]` grants are configured).

* **`THINS_MSG_DISPLAY_SET` (`0x20`)** — Replaces a tab's display list atomically in display-list order (`tab_id`, `layout_mode`, `layout_arg0`, `elem_count`, records). Duplicate ids keep the last record in the first slot; `GROUP` containers nest with `aux0` column counts; contiguous `CHOICE` elements form exclusive groups; `READONLY`/`HIGHLIGHT` flags are honored; log pixel height (`220` px default) is decoupled from `aux1`.
* **`THINS_MSG_ELEM_UPDATE` (`0x21`)** — Incremental update (`TEXT`, `VAL`, `FLAGS`, `AUX`, `TOOLTIP`, `ALT_TEXT`). Never reorders.
* **`THINS_MSG_ELEM_DELETE` (`0x22`)** — Payload: `tab_id (u16)`, `count (u16)`, `elem_ids[count] (u16[])`. Removes from display-list order and cleans up associated code/list buffers.
* **`THINS_MSG_DISPLAY_CLEAR` (`0x23`)** — Payload: `tab_id (u16)`.
* **`THINS_MSG_ELEM_UPSERT` (`0x24`)** — Payload: `tab_id (u16)`, followed by 1 Element Record. Preserves slot for existing id, appends new id.
* **`THINS_MSG_CODE_LOAD` (`0x25`), `CODE_EDIT` (`0x26`), `CODE_ACK` (`0x27`), `CODE_CHECK` (`0x28`), `CODE_STYLE` (`0x29`), `CODE_MARK` (`0x2A`), `CODE_VIEW` (`0x2B`)** — `THINS_TYPE_CODE` (`11`) out-of-element code editor buffer with out-of-order chunk load, sequenced edits, conflict rejection (`THINS_ERR_CONFLICT`), IEEE CRC-32 checks, syntax runs (styles `0..=11`), margin marks (kinds `1..=6`), and view/focus sync.
* **`THINS_MSG_LAYOUT_SET` (`0x2C`) / `THINS_MSG_LAYOUT_EVT` (`0x33`)** — Preorder split/stack docking tree (`THINS_CAP_DOCK`, rendered via `egui_dock` 0.14 with Level 2 edge drops). Sessions without `LAYOUT_SET` render unchanged.
* **`THINS_MSG_MENU_SET` (`0x2D`)** — Context menus keyed by `(tab_id, elem_id, menu_no)`; empty entry list clears.
* **`THINS_MSG_LIST_ROWS` (`0x2E`) / `THINS_MSG_LIST_REMOVE` (`0x2F`)** — `THINS_TYPE_LIST` (`12`) tree/list view up to `4,096` rows and `255`-byte row text, preserving selection and scroll position across updates.
* **`THINS_MSG_UI_EVT` (`0x30`)** — Server-to-owner UI event (`CLICK=1`, `CHANGE=2`, `SUBMIT=3`, `TAB_SELECT=4`, `WINDOW_CLOSE=5`, `TAB_CLOSE=6`, `KEY=7`).
* **`THINS_MSG_CODE_EVT` (`0x31`), `CODE_STATE` (`0x32`, ≤10 Hz), `ITEM_EVT` (`0x34`), `CODE_CHECK_RESP` (`0x35`)** — Server-to-client editor, list, menu, and CRC-check messages.

### 3.6 File & Time Operations (`0x40..0x5F`)

* **`THINS_MSG_FILE_OPEN` (`0x40`) / `THINS_MSG_FILE_OPEN_RESP` (`0x41`)**
* **`THINS_MSG_FILE_CLOSE` (`0x42`)**
* **`THINS_MSG_FILE_STAT` (`0x43`) / `THINS_MSG_FILE_STAT_RESP` (`0x44`)** — Returns `entry_type (u16)`, `attr_flags (u16)`, `size_lo (u16)`, `size_hi (u16)`, `mtime_lo (u16)`, `mtime_hi (u16)`.
* **`THINS_MSG_FILE_READ` (`0x45`) / `THINS_MSG_FILE_READ_RESP` (`0x46`)**
* **`THINS_MSG_FILE_WRITE` (`0x47`) / `THINS_MSG_FILE_WRITE_RESP` (`0x48`)**
* **`THINS_MSG_FILE_LIST` (`0x49`) / `THINS_MSG_FILE_LIST_RESP` (`0x4A`)** — Supports fixed 40-byte entries and variable-length entries when `THINS_LIST_FLAG_LONG_NAMES` (`1 << 2`) is set (names up to `255` bytes).
* **`THINS_MSG_FILE_DELETE` (`0x4B`)** — Deletes a file or empty directory (`THINS_DELETE_DIR`), replying with `ACK` or `ERROR` (`NOT_FOUND`, `NOT_EMPTY`, `IN_USE`, `WRONG_TYPE`, `ACCESS_DENIED`).
* **`THINS_MSG_FILE_RENAME` (`0x4C`)** — Renames/moves a file or directory (`THINS_RENAME_REPLACE`), replying with `ACK` or `ERROR`.
* **`THINS_MSG_DIR_CREATE` (`0x4D`)** — Creates a directory (`THINS_DIR_PARENTS`), replying with `ACK` or `ERROR`.
* **`THINS_MSG_FILE_SETMETA` (`0x4E`)** — Sets attributes (`THINS_META_ATTR`) and/or modification time (`THINS_META_MTIME`), replying with `ACK` or `ERROR`.
* **`THINS_MSG_TIME_GET` (`0x50`) / `THINS_MSG_TIME_GET_RESP` (`0x51`)** — Allowed without an open session; returns `secs_lo`, `secs_hi`, `millis`, real host `tz_west`, `tz_minutes`, and `dst`.

### 3.7 Network Proxy (`0x70..0x7F`, `THINS_CAP_NET_PROXY`)

Implemented via `NetProxyManager` (`src/net/proxy.rs`), wired into `ServerCore` and `PacketRouter`. Advertises `THINS_CAP_NET_PROXY` (`1 << 5`). All proxy sockets are non-blocking, scoped to the owning `session_id`, capped by `max_open_sockets_per_session` (default `16`), and automatically closed on `SESSION_CLOSE`, session reopen/takeover, or idle session expiry. Accessing another session's handle returns `THINS_ERR_BAD_HANDLE`.

* **`THINS_MSG_NET_OPEN` (`0x70`)** — Payload: `proto (u16)` (`THINS_NET_PROTO_TCP = 1` or `THINS_NET_PROTO_UDP = 2`), `remote_port (u16)` (`1..=65535`), `flags (u16)` (`0`), `host_len (u16)` (`1..=THINS_MAX_HOST_BYTES`), `host[align2(host_len)]`. Runs DNS lookup and connect off the network thread (via `ServerCore`), tries all resolved addresses, distinguishes unknown host (`THINS_ERR_NOT_FOUND`) from connection refused (`THINS_ERR_IO_ERROR`), uses a 2 s TCP connect timeout, and replies with `NET_OPEN_RESP`.
* **`THINS_MSG_NET_OPEN_RESP` (`0x71`)** — Payload: `handle (u16)`, `reserved (u16)` (`0`).
* **`THINS_MSG_NET_CLOSE` (`0x72`)** — Payload: `handle (u16)`. Closes the socket and replies with `THINS_MSG_ACK`.
* **`THINS_MSG_NET_READ` (`0x73`)** — Payload: `handle (u16)`, `max_bytes (u16)` (clamped to `THINS_NET_MAX_IO_BYTES = 1020`). Non-blocking: if no data is ready (`WouldBlock`), replies with `data_len = 0` and no `THINS_FLAG_EOF`.
* **`THINS_MSG_NET_READ_RESP` (`0x74`)** — Payload: `handle (u16)`, `data_len (u16)`, `data[align2(data_len)]`. Header `flags` sets `THINS_FLAG_EOF` when a TCP stream reaches EOF (`0` bytes read).
* **`THINS_MSG_NET_WRITE` (`0x75`)** — Payload: `handle (u16)`, `data_len (u16)` (`<= 1020`), `data[align2(data_len)]`. Writes to the socket without blocking (`0` bytes on `WouldBlock`) and replies with `NET_WRITE_RESP`.
* **`THINS_MSG_NET_WRITE_RESP` (`0x76`)** — Payload: `handle (u16)`, `written (u16)`.

### 3.8 Serial Console (`0x80..0x8F`, `THINS_CAP_CONSOLE`)

Implemented in `PacketRouter` (`ConsoleSessionState`) and `SerialConsoleWindow` (`src/ui/serial_console.rs`). Advertises `THINS_CAP_CONSOLE` (`1 << 6`) and provides one bidirectional terminal byte stream per session:

* **`THINS_MSG_CONSOLE_ATTACH` (`0x80`)** — Optional `flags (u16)` (bit `0` requests a terminal reset). Marks the session's console attached and replies with `THINS_MSG_ACK`.
* **`THINS_MSG_CONSOLE_DETACH` (`0x81`)** — Empty payload. Detaches the session's console and replies with `THINS_MSG_ACK`.
* **`THINS_MSG_CONSOLE_TX` (`0x82`)** — Client-to-UI stream (requires attached console, else `THINS_ERR_BAD_HANDLE`). Payload: `data_len (u16)` (`1..=1024`), `reserved (u16)`, `data[align2(data_len)]`. Queues bytes for the UI console window and replies with `THINS_MSG_ACK`.
* **`THINS_MSG_CONSOLE_RX` (`0x83`)** — UI-to-client stream (sent with `THINS_FLAG_ACK_REQ`). Payload: `data_len (u16)`, `reserved (u16)`, `data[align2(data_len)]`.

### 3.9 Host-Side Git Operations (`0x90..0x9F`, `THINS_CAP_GIT`)

Implemented in `src/git/mod.rs` (`GitJobManager`). Off by default; enabled per client IP and project via `[[clients.git]]` in TOML (`project` inside `root_dir`, `allow = ["read", "commit", "remote"]`). `THINS_CAP_GIT` (`1 << 11`) is advertised only to client IPs with configured grants.

* Spawns `git` directly (no shell) with explicit `-C <repo>`, `GIT_CEILING_DIRECTORIES=<repo>`, disabled hooks/fsmonitor/ext-diff/textconv/submodules, and non-interactive environment variables. Paths and branch names are passed after `--`; leading `-` branches are rejected.
* Runs off the network thread, serialized per project, with a `120 s` timeout, `4 MiB` output cap, and up to `4` concurrent jobs per session.
* Messages: **`GIT_OPEN` (`0x90`)**, **`GIT_OPEN_RESP` (`0x91`)**, **`GIT_WRITE` (`0x92`)**, **`GIT_RUN` (`0x93`)**, **`GIT_READ` (`0x94`, non-blocking & offset-idempotent)**, **`GIT_READ_RESP` (`0x95`, states `1` running / `2` ended / `3` limit, `THINS_FLAG_EOF`)**, **`GIT_CLOSE` (`0x96`, cancels)**. Fixed ops `1..=12`: `STATUS`, `DIFF`, `LOG`, `SHOW`, `BRANCHES` (`read`); `STAGE`, `UNSTAGE`, `COMMIT`, `SWITCH`, `DISCARD` (`commit`); `PULL` (`--ff-only --no-edit`), `PUSH` (never force) (`remote`).

### 3.10 Reserved Groups (Not Yet Implemented)

These opcodes are reserved, but the server does not handle them yet: it answers them with `THINS_ERR_UNSUPPORTED_MSG`, and does not set their capability bits. Their payloads will be specified when they are built.

* **Framebuffer (`0x60..0x6F`)** — Kept for the framebuffer / VNC-like layer (section 1).
