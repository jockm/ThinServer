# Universal Thin Server (`thinsrv`) — Architecture, Intent & Wire Protocol Specification

## 1. Intent & Design Philosophy

The **Universal Thin Server (`thinsrv`)** is designed for systems that have Ethernet connectivity but are constrained on general-purpose I/O pins, local storage, or compute/logic resources—such as soft-CPU cores running on FPGA boards (e.g., Pano G2 and Colorlight boards) where LUTs and bidirectional pins must be conserved—as well as ordinary host processes written in Python, Rust, C, or other languages.

Rather than embedding local display controllers, font rasterizers, or mass-storage controllers into every small core, `thinsrv` acts as a network-attached **I/O, File, and UI Server** over **UDP**.

### Key Architectural Principles

1. **Display PostScript with Enforced Policy (Not Policy-Free X11):**
   * Clients do not draw raw pixels or manipulate host window internals directly.
   * Instead, clients send declarative **display lists** containing toolkit-agnostic UI elements and high-level **layout rules/hints**.
   * The server acts as the policy broker: it owns window creation, layout enforcement, resource quotas, sandboxing, and user-input routing.
   * **Future Layer Extensibility:** When a heavier core requires direct screen and state ownership, a separate **framebuffer / VNC-like layer** can be added alongside the display-list layer under the exact same IP allowlist, session isolation, and policy model.

2. **Toolkit-Agnostic Protocol & Neutral Vocabulary:**
   * Although **Nuklear** is the primary target UI toolkit for the host server due to its lightweight footprint and portability, the wire protocol never exposes Nuklear-specific types or names.
   * Neutral element types (`LABEL`, `BUTTON`, `TOGGLE`, `CHOICE`, `GAUGE`, `SLIDER`, `INPUT`, `DIVIDER`, `GROUP`) and layout hints (`AUTO`, `NEW_ROW`, `FULL_WIDTH`, `COMPACT`) are mapped onto Nuklear on the host, allowing future backend swaps without breaking clients.

3. **Session-Based Isolation (`session_id`):**
   * Systems may run isolated cores communicating through FIFOs to a UDP bridge without a central OS or multitasking monitor, or they may be independent host processes.
   * Every request carries an unsigned 16-bit `session_id` (an arbitrary isolation key—often a core ID, though not assumed to be an OS PID).
   * Each `session_id` receives:
     * **One dedicated UI Window**, which can contain **multiple Tabs (`tab_id`)**, each holding its own independent display list and element namespace.
     * **Scoped File Handles (`handle`)**, isolated so one session cannot read, write, or close another session's open files.

4. **16-Bit Unsigned Word & Constant-Driven Wire Design:**
   * A primary target consumer is a **16-bit processor with 16-bit unsigned words**, where signed arithmetic is more expensive and strings are packed byte arrays.
   * All protocol fields are **unsigned** (`u8`, `u16`, and `lo`/`hi` `u16` pairs representing `u32` offsets/values), little-endian, and **aligned/padded to 16-bit (`2`-byte) boundaries**.
   * All sizes, offsets, type codes, flags, and quotas are defined via **named constants** so the protocol can evolve cleanly.

5. **Cross-Platform Host Implementation in Rust:**
   * Written in **Rust** for memory safety, strict slice bounds checking on untrusted datagrams, and clean cross-platform support—targeting **macOS first**, with straightforward portability to **Linux** and **Windows**.
   * Any FFI/unsafe bindings required for Nuklear and OS windowing/rendering are confined to the `ui::nuklear_host` edge adapter, leaving protocol decoding, policy enforcement, state management, and filesystem sandboxing in 100% safe Rust.

---

## 2. Transport, Reliability & Security Policy

* **Transport:** IPv4 UDP (default server port `9000`).
* **IP Allowlist:** The server maintains an explicit allowlist of approved IPv4 addresses (`PolicyConfig::allowed_ips`). Datagrams from unapproved IPs are rejected (`THINS_ERR_UNAPPROVED_IP`) before touching session or filesystem state.
* **MTU-Safe Datagrams:** Payloads are capped at `THINS_MAX_PAYLOAD_BYTES` (`1024` bytes) to avoid IP fragmentation and reassembly buffers on constrained UDP stacks.
* **Reliability & Idempotency:**
  * Every packet includes a `seq: u16` sequence number and `flags: u16`.
  * Messages flagged with `THINS_FLAG_ACK_REQ` (such as critical state updates or user-generated `UI_EVT` packets) trigger `THINS_MSG_ACK` responses and timed retransmissions (`UdpBridge::tick_retries`).
  * Duplicate inbound sequence numbers per `(ip, session_id)` are suppressed.
  * File `READ` and `WRITE` operations carry explicit 32-bit byte offsets (`offset_lo`, `offset_hi`), making retries idempotent over UDP.
* **Quotas & Lease Timeouts:**
  * The server enforces caps on concurrent sessions (`max_sessions`), tabs per window (`max_tabs_per_session`), elements per tab (`max_elems_per_tab`), open files per session (`max_open_files_per_session`), and string/path lengths.
  * Inactive sessions expire after `session_idle_timeout_ms`, automatically releasing UI resources and closing open file handles.

---

## 3. Wire Protocol Specification

All multi-byte integers are **unsigned** and **little-endian**. `u32` quantities are transmitted as two consecutive `u16` words (`lo` word first, `hi` word second) to preserve 16-bit alignment. Variable-length byte/text tails are padded with `0x00` to an even byte boundary (`align2(len)`).

### 3.1 Common Packet Header (12 Bytes / 6 Words)

| Byte Offset | Word Index | Field | Type | Description |
| :--- | :--- | :--- | :--- | :--- |
| `0x00` | `0` (low) | `version` | `u8` | Protocol version (`THINS_PROTO_VER = 1`) |
| `0x01` | `0` (high) | `msg_type` | `u8` | Message opcode (`THINS_MSG_*`) |
| `0x02` | `1` | `flags` | `u16` | Bitmask (`ACK_REQ`, `IS_REPLY`, `MORE`, `EOF`) |
| `0x04` | `2` | `session_id` | `u16` | Non-zero session isolation identifier |
| `0x06` | `3` | `seq` | `u16` | Unsigned sequence number |
| `0x08` | `4` | `payload_len` | `u16` | Payload byte length (`0..=1024`) |
| `0x0A` | `5` | `status` | `u16` | `0` on requests; `THINS_OK` (`0`) or `THINS_ERR_*` on replies |

### 3.2 Header Flags (`u16`)

* `THINS_FLAG_ACK_REQ` (`1 << 0`): Receiver must emit `THINS_MSG_ACK` echoing `session_id` and `seq`.
* `THINS_FLAG_IS_REPLY` (`1 << 1`): Packet is a server response or error reply.
* `THINS_FLAG_MORE` (`1 << 2`): Additional chunks/pages follow.
* `THINS_FLAG_EOF` (`1 << 3`): End-of-file reached on `FILE_READ_RESP`.

### 3.3 Session & Tab Messages (`0x10..0x1F`)

* **`THINS_MSG_SESSION_OPEN` (`0x10`)**
  * Payload: `session_flags (u16)`, `win_w_hint (u16)`, `win_h_hint (u16)`, `title_len (u16)`, `title[align2(title_len)]`.
  * Claims `session_id` and creates its window (with default tab `1` titled `"Main"`).
* **`THINS_MSG_SESSION_OPEN_RESP` (`0x11`)**
  * Payload: `max_tabs (u16)`, `max_elems_per_tab (u16)`, `default_tab_id (u16)`, `reserved (u16)`.
* **`THINS_MSG_SESSION_CLOSE` (`0x12`)** — Empty payload. Closes the session, destroys its window/tabs, and closes all open files for `session_id`.
* **`THINS_MSG_SESSION_PING` (`0x13`) / `THINS_MSG_SESSION_PONG` (`0x14`)** — Empty payload. Refreshes the session idle lease.
* **`THINS_MSG_ACK` (`0x15`) / `THINS_MSG_ERROR` (`0x16`)** — Empty payload; `status` holds `THINS_OK` or `THINS_ERR_*`.
* **`THINS_MSG_TAB_SET` (`0x18`)**
  * Payload: `tab_id (u16)`, `tab_flags (u16)`, `layout_mode (u16)`, `layout_arg0 (u16)`, `title_len (u16)`, `title[align2(title_len)]`.
  * Flags: `THINS_TAB_FLAG_SELECT_NOW` (`1 << 0`), `THINS_TAB_FLAG_CLEAR_EXISTING` (`1 << 1`).
* **`THINS_MSG_TAB_SELECT` (`0x19`)** — Payload: `tab_id (u16)`.
* **`THINS_MSG_TAB_CLOSE` (`0x1A`)** — Payload: `tab_id (u16)`.

### 3.4 UI Display-List, Element & Event Messages (`0x20..0x3F`)

#### Fixed Element Record (18 Bytes / 9 Words + Padded Text)

| Byte Offset | Word Index | Field | Type | Description |
| :--- | :--- | :--- | :--- | :--- |
| `0x00` | `0` | `elem_id` | `u16` | Non-zero element ID unique within the tab |
| `0x02` | `1` | `elem_type` | `u16` | `LABEL=1`, `BUTTON=2`, `TOGGLE=3`, `CHOICE=4`, `GAUGE=5`, `SLIDER=6`, `INPUT=7`, `DIVIDER=8`, `GROUP=9` |
| `0x04` | `2` | `elem_flags` | `u16` | `DISABLED (1<<0)`, `HIDDEN (1<<1)`, `READONLY (1<<2)` |
| `0x06` | `3` | `layout_hint` | `u16` | `AUTO=0`, `NEW_ROW=1`, `FULL_WIDTH=2`, `COMPACT=3` |
| `0x08` | `4` | `val_lo` | `u16` | Low 16 bits of unsigned `u32` value |
| `0x0A` | `5` | `val_hi` | `u16` | High 16 bits of unsigned `u32` value |
| `0x0C` | `6` | `aux0` | `u16` | Type-specific parameter (e.g., min value, group ID) |
| `0x0E` | `7` | `aux1` | `u16` | Type-specific parameter (e.g., max value, choice index, max input length) |
| `0x10` | `8` | `text_len` | `u16` | Packed UTF-8/ASCII byte length (`0..=128`) |
| `0x12` | `9..` | `text` | `u8[]` | Packed characters, zero-padded to a 2-byte boundary |

#### UI Opcodes

* **`THINS_MSG_DISPLAY_SET` (`0x20`)**: Replaces a tab's display list atomically.
  * Payload: `tab_id (u16)`, `layout_mode (u16)`, `layout_arg0 (u16)`, `elem_count (u16)`, followed by `elem_count` Element Records.
* **`THINS_MSG_ELEM_UPDATE` (`0x21`)**: Incremental update of an existing element.
  * Payload: `tab_id (u16)`, `elem_id (u16)`, `update_mask (u16)`, `val_lo (u16)`, `val_hi (u16)`, `aux0 (u16)`, `aux1 (u16)`, `elem_flags (u16)`, `text_len (u16)`, `text[align2(text_len)]`.
  * `update_mask` bits: `TEXT (1<<0)`, `VAL (1<<1)`, `FLAGS (1<<2)`, `AUX (1<<3)`.
* **`THINS_MSG_ELEM_DELETE` (`0x22`)**: Payload: `tab_id (u16)`, `count (u16)`, `elem_ids[count] (u16[])`.
* **`THINS_MSG_DISPLAY_CLEAR` (`0x23`)**: Payload: `tab_id (u16)`.
* **`THINS_MSG_ELEM_UPSERT` (`0x24`)**: Payload: `tab_id (u16)`, followed by 1 Element Record.
* **`THINS_MSG_UI_EVT` (`0x30`)** *(Server → Session Owner)*:
  * Payload: `tab_id (u16)`, `elem_id (u16)`, `evt_type (u16)`, `val_lo (u16)`, `val_hi (u16)`, `text_len (u16)`, `text[align2(text_len)]`.
  * Event types: `CLICK=1`, `CHANGE=2`, `SUBMIT=3`, `TAB_SELECT=4`.

### 3.5 File Operations (`0x40..0x4F`)

All paths are relative to the server's canonicalized sandbox root; absolute paths and `..` traversal components are rejected with `THINS_ERR_ACCESS_DENIED`.

* **`THINS_MSG_FILE_OPEN` (`0x40`)**: `open_flags (u16)` (`READ=1`, `WRITE=2`, `CREATE=4`, `TRUNC=8`), `path_len (u16)`, `path[align2(path_len)]`.
* **`THINS_MSG_FILE_OPEN_RESP` (`0x41`)**: `handle (u16)`, `reserved (u16)`, `file_size_lo (u16)`, `file_size_hi (u16)`.
* **`THINS_MSG_FILE_CLOSE` (`0x42`)**: `handle (u16)`.
* **`THINS_MSG_FILE_STAT` (`0x43`)**: `path_len (u16)`, `path[align2(path_len)]`.
* **`THINS_MSG_FILE_STAT_RESP` (`0x44`)**: `entry_type (u16)` (`FILE=1`, `DIR=2`), `attr_flags (u16)`, `size_lo (u16)`, `size_hi (u16)`.
* **`THINS_MSG_FILE_READ` (`0x45`)**: `handle (u16)`, `req_len (u16)`, `offset_lo (u16)`, `offset_hi (u16)`.
* **`THINS_MSG_FILE_READ_RESP` (`0x46`)**: `handle (u16)`, `data_len (u16)`, `offset_lo (u16)`, `offset_hi (u16)`, `data[align2(data_len)]` (sets `THINS_FLAG_EOF` in header at EOF).
* **`THINS_MSG_FILE_WRITE` (`0x47`)**: `handle (u16)`, `data_len (u16)`, `offset_lo (u16)`, `offset_hi (u16)`, `data[align2(data_len)]`.
* **`THINS_MSG_FILE_WRITE_RESP` (`0x48`)**: `handle (u16)`, `written_len (u16)`, `offset_lo (u16)`, `offset_hi (u16)`.
* **`THINS_MSG_FILE_LIST` (`0x49`)**: Paginated directory listing so small clients never overflow RAM or MTU.
  * Payload: `start_idx (u16)`, `max_entries (u16)`, `list_flags (u16)` (`DIRS_ONLY=1`, `FILES_ONLY=2`), `path_len (u16)`, `path[align2(path_len)]`.
* **`THINS_MSG_FILE_LIST_RESP` (`0x4A`)**:
  * Payload: `next_idx (u16)`, `entry_count (u16)`, `list_status (u16)` (`HAS_MORE = 1 << 0`), followed by `entry_count` fixed 40-byte entries (`entry_type: u16`, `attr_flags: u16`, `size_lo: u16`, `size_hi: u16`, `name[32]: [u8; 32]`).

---

## 4. Repository Module Architecture

```text
thinsrv/
├── Cargo.toml
├── README.md
├── docs/
│   └── ARCHITECTURE_AND_PROTOCOL.md
├── src/
│   ├── lib.rs                 # Library exports for integration testing & embedding
│   ├── main.rs                # Event loop, monotonic clock, UDP pump & UI render loop
│   ├── proto/
│   │   ├── constants.rs       # Named u8/u16 protocol constants, opcodes & error codes
│   │   └── codec.rs           # Safe 16-bit-aligned Cursor/Writer, Header & ElementRecord
│   ├── policy/
│   │   └── guard.rs           # IPv4 allowlist, session leases, takeover rules & quotas
│   ├── state/
│   │   └── session.rs         # Session -> Window -> Tabs -> Display-list state store
│   ├── fs/
│   │   └── sandbox.rs         # Root-jailed file I/O, u32 offsets & paginated directory list
│   ├── net/
│   │   └── udp.rs             # Non-blocking UdpSocket bridge, seq dedup & ACK retries
│   ├── ui/
│   │   ├── types.rs           # Toolkit-agnostic UI window, tab, layout & element types
│   │   └── nuklear_host.rs    # NuklearBackend trait & display-list-to-Nuklear mapper
│   └── core/
│       └── router.rs          # Packet dispatcher & outbound UI_EVT serializer
└── tests/
    └── wire_and_policy.rs     # Codec roundtrip, allowlist/session & file sandbox tests
```

---

## 5. Next Steps for Repository Evolution

1. **Concrete Nuklear Platform Backend:** Implement `NuklearBackend` in `src/ui/` backed by Nuklear FFI + an SDL2/GLFW/winit window & renderer on macOS (then Linux/Windows).
2. **Client Reference Libraries:** Add lightweight client libraries for 16-bit C (soft-CPU / FIFO-to-UDP bridge), Python, and Rust using the constants in `src/proto/constants.rs`.
3. **Configuration File / CLI Flags:** Load `PolicyConfig` (allowlisted IPs, listen port, sandbox root path, read-only mode, quotas) from CLI flags or TOML config.
4. **Optional Framebuffer / VNC Layer (`0x60..`):** Add dirty-rect framebuffer blitting and raw pointer/key forwarding for advanced cores that manage their own screen state.
