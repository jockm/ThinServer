pub const THINS_PROTO_VER: u8 = 1;
pub const THINS_WORD_BYTES: usize = 2;
pub const THINS_HEADER_BYTES: usize = 12;
pub const THINS_ELEM_FIXED_BYTES: usize = 18;

// MTU-safe and 16-bit client guardrails
pub const THINS_MAX_PAYLOAD_BYTES: usize = 1024;
pub const THINS_MAX_TITLE_BYTES: usize = 64;
pub const THINS_MAX_TEXT_BYTES: usize = 128;
pub const THINS_MAX_PATH_BYTES: usize = 256;
pub const THINS_MAX_NAME_BYTES: usize = 255;
pub const THINS_MAX_HOST_BYTES: usize = 255;
pub const THINS_MAX_SERVER_NAME_BYTES: usize = 64;
pub const THINS_MAX_ELEMS_PER_MSG: usize = 32;
pub const THINS_MAX_LIST_ENTRIES_PER_MSG: usize = 24;
pub const THINS_LIST_ENTRY_NAME_BYTES: usize = 32;
pub const THINS_LIST_ENTRY_BYTES: usize = 40;
pub const THINS_LOG_HARD_MAX_BYTES: usize = 32768;

// Header flags (u16)
pub const THINS_FLAG_ACK_REQ: u16 = 1 << 0;
pub const THINS_FLAG_IS_REPLY: u16 = 1 << 1;
pub const THINS_FLAG_MORE: u16 = 1 << 2;
pub const THINS_FLAG_EOF: u16 = 1 << 3;

// Discovery & non-session messages (0x00..0x0F)
pub const THINS_MSG_SERVER_HELLO: u8 = 0x01;
pub const THINS_MSG_SERVER_HELLO_RESP: u8 = 0x02;

// Session & tab message types (0x10..0x1F)
pub const THINS_MSG_SESSION_OPEN: u8 = 0x10;
pub const THINS_MSG_SESSION_OPEN_RESP: u8 = 0x11;
pub const THINS_MSG_SESSION_CLOSE: u8 = 0x12;
pub const THINS_MSG_SESSION_PING: u8 = 0x13;
pub const THINS_MSG_SESSION_PONG: u8 = 0x14;
pub const THINS_MSG_ACK: u8 = 0x15;
pub const THINS_MSG_ERROR: u8 = 0x16;
pub const THINS_MSG_TAB_SET: u8 = 0x18;
pub const THINS_MSG_TAB_SELECT: u8 = 0x19;
pub const THINS_MSG_TAB_CLOSE: u8 = 0x1A;

// UI display list, element & event message types (0x20..0x3F)
pub const THINS_MSG_DISPLAY_SET: u8 = 0x20;
pub const THINS_MSG_ELEM_UPDATE: u8 = 0x21;
pub const THINS_MSG_ELEM_DELETE: u8 = 0x22;
pub const THINS_MSG_DISPLAY_CLEAR: u8 = 0x23;
pub const THINS_MSG_ELEM_UPSERT: u8 = 0x24;
pub const THINS_MSG_UI_EVT: u8 = 0x30;

// File message types (0x40..0x4F)
pub const THINS_MSG_FILE_OPEN: u8 = 0x40;
pub const THINS_MSG_FILE_OPEN_RESP: u8 = 0x41;
pub const THINS_MSG_FILE_CLOSE: u8 = 0x42;
pub const THINS_MSG_FILE_STAT: u8 = 0x43;
pub const THINS_MSG_FILE_STAT_RESP: u8 = 0x44;
pub const THINS_MSG_FILE_READ: u8 = 0x45;
pub const THINS_MSG_FILE_READ_RESP: u8 = 0x46;
pub const THINS_MSG_FILE_WRITE: u8 = 0x47;
pub const THINS_MSG_FILE_WRITE_RESP: u8 = 0x48;
pub const THINS_MSG_FILE_LIST: u8 = 0x49;
pub const THINS_MSG_FILE_LIST_RESP: u8 = 0x4A;
pub const THINS_MSG_FILE_DELETE: u8 = 0x4B;
pub const THINS_MSG_FILE_RENAME: u8 = 0x4C;
pub const THINS_MSG_DIR_CREATE: u8 = 0x4D;
pub const THINS_MSG_FILE_SETMETA: u8 = 0x4E;

// Time message types (0x50..0x5F)
pub const THINS_MSG_TIME_GET: u8 = 0x50;
pub const THINS_MSG_TIME_GET_RESP: u8 = 0x51;

// Framebuffer / VNC-like layer message types (0x60..0x6F, THINS_CAP_FB)
pub const THINS_MSG_FB_OPEN: u8 = 0x60;
pub const THINS_MSG_FB_OPEN_RESP: u8 = 0x61;
pub const THINS_MSG_FB_CLOSE: u8 = 0x62;
pub const THINS_MSG_FB_RECT: u8 = 0x63;
pub const THINS_MSG_FB_FILL: u8 = 0x64;
pub const THINS_MSG_FB_PALETTE: u8 = 0x65;
pub const THINS_MSG_FB_FLIP: u8 = 0x66;
pub const THINS_MSG_FB_INPUT: u8 = 0x67;

// Framebuffer pixel formats (u16)
pub const THINS_FB_FMT_RGB565: u16 = 1;
pub const THINS_FB_FMT_RGBA8888: u16 = 2;
pub const THINS_FB_FMT_INDEXED8: u16 = 3;

// Framebuffer rect encodings (u16)
pub const THINS_FB_ENC_RAW: u16 = 0;
pub const THINS_FB_ENC_RLE: u16 = 1;

// Framebuffer open flags (u16)
pub const THINS_FB_FLAG_CLEAR: u16 = 1 << 0;
pub const THINS_FB_FLAG_SHOW: u16 = 1 << 1;

// Framebuffer input event kinds (u16)
pub const THINS_FB_EVT_KEY_DOWN: u16 = 1;
pub const THINS_FB_EVT_KEY_UP: u16 = 2;
pub const THINS_FB_EVT_PTR_MOVE: u16 = 3;
pub const THINS_FB_EVT_PTR_DOWN: u16 = 4;
pub const THINS_FB_EVT_PTR_UP: u16 = 5;
pub const THINS_FB_EVT_SCROLL: u16 = 6;
pub const THINS_FB_EVT_CLOSE: u16 = 7;

// Framebuffer limits & MTU-safe chunk sizing
pub const THINS_FB_MAX_WIDTH: u16 = 1280;
pub const THINS_FB_MAX_HEIGHT: u16 = 1024;
pub const THINS_FB_MAX_BYTES: usize = 1280 * 1024 * 4; // 5 MiB RGBA backing store
pub const THINS_FB_MAX_DATA_BYTES: usize = 1000; // 16-byte header + 1000 = 1016 <= 1024
pub const THINS_FB_MAX_PALETTE_PER_MSG: usize = 255;

// Network proxy message types (0x70..0x7F)
pub const THINS_MSG_NET_OPEN: u8 = 0x70;
pub const THINS_MSG_NET_OPEN_RESP: u8 = 0x71;
pub const THINS_MSG_NET_CLOSE: u8 = 0x72;
pub const THINS_MSG_NET_READ: u8 = 0x73;
pub const THINS_MSG_NET_READ_RESP: u8 = 0x74;
pub const THINS_MSG_NET_WRITE: u8 = 0x75;
pub const THINS_MSG_NET_WRITE_RESP: u8 = 0x76;

// Network proxy protocol selectors (u16)
pub const THINS_NET_PROTO_TCP: u16 = 1;
pub const THINS_NET_PROTO_UDP: u16 = 2;
pub const THINS_NET_IO_HDR_BYTES: usize = 4;

// Serial console message types (0x80..0x8F)
pub const THINS_MSG_CONSOLE_ATTACH: u8 = 0x80;
pub const THINS_MSG_CONSOLE_DETACH: u8 = 0x81;
pub const THINS_MSG_CONSOLE_TX: u8 = 0x82;
pub const THINS_MSG_CONSOLE_RX: u8 = 0x83;

// Host-side git messages (0x90..=0x96, THINS_CAP_GIT)
pub const THINS_MSG_GIT_OPEN: u8 = 0x90;
pub const THINS_MSG_GIT_OPEN_RESP: u8 = 0x91;
pub const THINS_MSG_GIT_WRITE: u8 = 0x92;
pub const THINS_MSG_GIT_RUN: u8 = 0x93;
pub const THINS_MSG_GIT_READ: u8 = 0x94;
pub const THINS_MSG_GIT_READ_RESP: u8 = 0x95;
pub const THINS_MSG_GIT_CLOSE: u8 = 0x96;

pub const THINS_GIT_OP_STATUS: u16 = 1;
pub const THINS_GIT_OP_DIFF: u16 = 2;
pub const THINS_GIT_OP_LOG: u16 = 3;
pub const THINS_GIT_OP_SHOW: u16 = 4;
pub const THINS_GIT_OP_BRANCHES: u16 = 5;
pub const THINS_GIT_OP_STAGE: u16 = 6;
pub const THINS_GIT_OP_UNSTAGE: u16 = 7;
pub const THINS_GIT_OP_COMMIT: u16 = 8;
pub const THINS_GIT_OP_SWITCH: u16 = 9;
pub const THINS_GIT_OP_DISCARD: u16 = 10;
pub const THINS_GIT_OP_PULL: u16 = 11;
pub const THINS_GIT_OP_PUSH: u16 = 12;

pub const THINS_GIT_FLAG_STAGED: u16 = 1 << 0;
pub const THINS_GIT_FLAG_CREATE: u16 = 1 << 0;

pub const THINS_GIT_STATE_RUNNING: u16 = 1;
pub const THINS_GIT_STATE_ENDED: u16 = 2;
pub const THINS_GIT_STATE_LIMIT: u16 = 3;

pub const THINS_GIT_MAX_JOBS_PER_SESSION: usize = 4;
pub const THINS_GIT_TIMEOUT_MS: u64 = 120_000;
pub const THINS_GIT_MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
pub const THINS_GIT_MAX_READ_BYTES: usize = 960;
pub const THINS_CAP_FILE_OPS: u16 = 1 << 0;
pub const THINS_CAP_TIME: u16 = 1 << 1;
pub const THINS_CAP_LONG_NAMES: u16 = 1 << 2;
pub const THINS_CAP_META: u16 = 1 << 3;
pub const THINS_CAP_HELLO: u16 = 1 << 4;
pub const THINS_CAP_NET_PROXY: u16 = 1 << 5;
pub const THINS_CAP_CONSOLE: u16 = 1 << 6;
pub const THINS_CAP_UI_LAYOUT: u16 = 1 << 7;
pub const THINS_CAP_CODE: u16 = 1 << 8;
pub const THINS_CAP_DOCK: u16 = 1 << 9;
pub const THINS_CAP_ITEMS: u16 = 1 << 10;
pub const THINS_CAP_GIT: u16 = 1 << 11;
pub const THINS_CAP_FB: u16 = 1 << 12;
pub const THINS_CAP_UI_ADVANCED: u16 = 1 << 13;

// Advanced UI message types (0x36..=0x39, THINS_CAP_UI_ADVANCED)
pub const THINS_MSG_ADV_DISPLAY_SET: u8 = 0x36;
pub const THINS_MSG_ADV_ELEM_UPSERT: u8 = 0x37;
pub const THINS_MSG_ADV_ELEM_UPDATE: u8 = 0x38;
pub const THINS_MSG_UI_EVT_EXT: u8 = 0x39;

// Advanced UI limits (active only when THINS_SESS_FLAG_UI_ADVANCED is set)
pub const THINS_ADV_MAX_ELEMS_PER_TAB: usize = 256;
pub const THINS_ADV_MAX_DISPLAY_BYTES: usize = 16 * 1024;
pub const THINS_ADV_MAX_TEXT_BYTES: usize = 1024;
pub const THINS_ADV_MAX_EVENT_QUEUE: usize = 32;
pub const THINS_ADV_ELEM_FIXED_BYTES: usize = 30;
pub const THINS_LEGACY_MAX_EVENT_QUEUE: usize = 4;
pub const THINS_LEGACY_MAX_DISPLAY_BYTES: usize = 1024;

// Code editor messages (0x25..=0x28 C->S, 0x31/0x35 S->C)
pub const THINS_MSG_CODE_LOAD: u8 = 0x25;
pub const THINS_MSG_CODE_EDIT: u8 = 0x26;
pub const THINS_MSG_CODE_ACK: u8 = 0x27;
pub const THINS_MSG_CODE_CHECK: u8 = 0x28;
pub const THINS_MSG_CODE_STYLE: u8 = 0x29;
pub const THINS_MSG_CODE_MARK: u8 = 0x2A;
pub const THINS_MSG_CODE_VIEW: u8 = 0x2B;
pub const THINS_MSG_LAYOUT_SET: u8 = 0x2C;
pub const THINS_MSG_MENU_SET: u8 = 0x2D;
pub const THINS_MSG_LIST_ROWS: u8 = 0x2E;
pub const THINS_MSG_LIST_REMOVE: u8 = 0x2F;
pub const THINS_MSG_KEYS_SET: u8 = 0x1B;
pub const THINS_MSG_CODE_EVT: u8 = 0x31;
pub const THINS_MSG_CODE_STATE: u8 = 0x32;
pub const THINS_MSG_LAYOUT_EVT: u8 = 0x33;
pub const THINS_MSG_ITEM_EVT: u8 = 0x34;
pub const THINS_MSG_CODE_CHECK_RESP: u8 = 0x35;

pub const THINS_LIST_FLAG_CLEAR_FIRST: u16 = 1 << 0;
pub const THINS_LIST_ROW_HAS_CHILDREN: u16 = 1 << 0;
pub const THINS_LIST_ROW_EXPANDED: u16 = 1 << 1;
pub const THINS_LIST_ROW_BOLD: u16 = 1 << 2;
pub const THINS_LIST_ROW_GREY: u16 = 1 << 3;
pub const THINS_LIST_ROW_SELECTED: u16 = 1 << 4;
pub const THINS_LIST_MAX_ROWS: usize = 4096;
pub const THINS_LIST_MAX_ROW_TEXT_BYTES: usize = 255;

pub const THINS_ITEM_EVT_MENU: u16 = 1;
pub const THINS_ITEM_EVT_SELECT: u16 = 2;
pub const THINS_ITEM_EVT_OPEN: u16 = 3;
pub const THINS_ITEM_EVT_EXPAND: u16 = 4;
pub const THINS_ITEM_EVT_COLLAPSE: u16 = 5;
pub const THINS_ITEM_EVT_MARGIN_CLICK: u16 = 6;

pub const THINS_CODE_VIEW_FLAG_FOCUS: u16 = 1 << 0;
pub const THINS_CODE_STATE_MIN_INTERVAL_MS: u64 = 100; // <= 10 Hz

// Code buffer limits
pub const THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM: usize = 1024 * 1024; // 1 MiB
pub const THINS_DEFAULT_MAX_CODE_BYTES_PER_SESSION: usize = 8 * 1024 * 1024; // 8 MiB
pub const THINS_CODE_MAX_EDIT_DATA_BYTES: usize = 960;
pub const THINS_CODE_MAX_IN_FLIGHT: usize = 4;
pub const THINS_CODE_GROUP_LOCK_MS: u64 = 2000;

// Toolkit-agnostic UI element types (u16)
pub const THINS_TYPE_NONE: u16 = 0;
pub const THINS_TYPE_LABEL: u16 = 1;
pub const THINS_TYPE_BUTTON: u16 = 2;
pub const THINS_TYPE_TOGGLE: u16 = 3;
pub const THINS_TYPE_CHOICE: u16 = 4;
pub const THINS_TYPE_GAUGE: u16 = 5;
pub const THINS_TYPE_SLIDER: u16 = 6;
pub const THINS_TYPE_INPUT: u16 = 7;
pub const THINS_TYPE_DIVIDER: u16 = 8;
pub const THINS_TYPE_GROUP: u16 = 9;
pub const THINS_TYPE_LOG: u16 = 10;
pub const THINS_TYPE_CODE: u16 = 11;
pub const THINS_TYPE_LIST: u16 = 12;
pub const THINS_TYPE_TEXTAREA: u16 = 13;
pub const THINS_TYPE_DROPDOWN: u16 = 14;
pub const THINS_TYPE_TABLE: u16 = 15;
pub const THINS_TYPE_STEPPER: u16 = 16;
pub const THINS_TYPE_CHECKBOX: u16 = 17;
pub const THINS_TYPE_SPACER: u16 = 18;
pub const THINS_TYPE_SCROLL: u16 = 19;
pub const THINS_TYPE_TOOLTIP: u16 = 20;

// Log operations (aux0 on THINS_TYPE_LOG)
pub const THINS_LOG_SET: u16 = 0;
pub const THINS_LOG_APPEND: u16 = 1;
pub const THINS_LOG_CLEAR: u16 = 2;

// UI element flags (u16)
pub const THINS_ELEM_FLAG_DISABLED: u16 = 1 << 0;
pub const THINS_ELEM_FLAG_HIDDEN: u16 = 1 << 1;
pub const THINS_ELEM_FLAG_READONLY: u16 = 1 << 2;
pub const THINS_ELEM_FLAG_HIGHLIGHT: u16 = 1 << 3;
pub const THINS_ELEM_FLAG_PASSWORD: u16 = 1 << 4;
pub const THINS_ELEM_FLAG_SIGNED: u16 = 1 << 5;

// UI element update mask bits
pub const THINS_ELEM_UPD_TEXT: u16 = 1 << 0;
pub const THINS_ELEM_UPD_VAL: u16 = 1 << 1;
pub const THINS_ELEM_UPD_FLAGS: u16 = 1 << 2;
pub const THINS_ELEM_UPD_AUX: u16 = 1 << 3;
pub const THINS_ELEM_UPD_TOOLTIP: u16 = 1 << 4;
pub const THINS_ELEM_UPD_ALT_TEXT: u16 = 1 << 5;
pub const THINS_ELEM_UPD_RANGE: u16 = 1 << 6;

// Toolkit-agnostic layout hints (u16)
pub const THINS_HINT_AUTO: u16 = 0;
pub const THINS_HINT_NEW_ROW: u16 = 1;
pub const THINS_HINT_FULL_WIDTH: u16 = 2;
pub const THINS_HINT_COMPACT: u16 = 3;

// Tab layout modes (u16)
pub const THINS_LAYOUT_AUTO: u16 = 0;
pub const THINS_LAYOUT_COLS: u16 = 1;
pub const THINS_LAYOUT_ROWS: u16 = 2;

// Session & tab flags
pub const THINS_SESS_FLAG_ALLOW_TAKEOVER: u16 = 1 << 0;
pub const THINS_SESS_FLAG_FILL: u16 = 1 << 1;
pub const THINS_SESS_FLAG_UI_ADVANCED: u16 = 1 << 2;
pub const THINS_TAB_FLAG_SELECT_NOW: u16 = 1 << 0;
pub const THINS_TAB_FLAG_CLEAR_EXISTING: u16 = 1 << 1;

// Tab flags (TAB_SET)
pub const THINS_TAB_FLAG_CLOSABLE: u16 = 1 << 2;
pub const THINS_TAB_FLAG_MODIFIED: u16 = 1 << 3;

// Dock node kinds and stack flags
pub const THINS_DOCK_KIND_SPLIT_H: u16 = 1;
pub const THINS_DOCK_KIND_SPLIT_V: u16 = 2;
pub const THINS_DOCK_KIND_STACK: u16 = 3;
pub const THINS_DOCK_STACK_MAIN: u16 = 1 << 0;
pub const THINS_DOCK_STACK_KEEP_EMPTY: u16 = 1 << 1;

// UI event kinds (additional)
pub const THINS_EVT_TAB_CLOSE: u16 = 6;
pub const THINS_EVT_KEY: u16 = 7;
pub const THINS_EVT_CLICK: u16 = 1;
pub const THINS_EVT_CHANGE: u16 = 2;
pub const THINS_EVT_SUBMIT: u16 = 3;
pub const THINS_EVT_TAB_SELECT: u16 = 4;
pub const THINS_EVT_WINDOW_CLOSE: u16 = 5;

// File open, entry, attribute, listing & mutation flags
pub const THINS_OPEN_READ: u16 = 1 << 0;
pub const THINS_OPEN_WRITE: u16 = 1 << 1;
pub const THINS_OPEN_CREATE: u16 = 1 << 2;
pub const THINS_OPEN_TRUNC: u16 = 1 << 3;

pub const THINS_ENTRY_FILE: u16 = 1;
pub const THINS_ENTRY_DIR: u16 = 2;

pub const THINS_ATTR_READONLY: u16 = 1 << 0;

pub const THINS_LIST_FLAG_DIRS_ONLY: u16 = 1 << 0;
pub const THINS_LIST_FLAG_FILES_ONLY: u16 = 1 << 1;
pub const THINS_LIST_FLAG_LONG_NAMES: u16 = 1 << 2;
pub const THINS_LIST_RESP_HAS_MORE: u16 = 1 << 0;

pub const THINS_DELETE_DIR: u16 = 1 << 0;
pub const THINS_RENAME_REPLACE: u16 = 1 << 0;
pub const THINS_DIR_PARENTS: u16 = 1 << 0;
pub const THINS_META_ATTR: u16 = 1 << 0;
pub const THINS_META_MTIME: u16 = 1 << 1;

// Policy & protocol status/error codes (u16; 0 = OK)
pub const THINS_OK: u16 = 0;
pub const THINS_ERR_BAD_PACKET: u16 = 1;
pub const THINS_ERR_UNSUPPORTED_VER: u16 = 2;
pub const THINS_ERR_UNSUPPORTED_MSG: u16 = 3;
pub const THINS_ERR_UNAPPROVED_IP: u16 = 4;
pub const THINS_ERR_NO_SESSION: u16 = 5;
pub const THINS_ERR_SESSION_BUSY: u16 = 6;
pub const THINS_ERR_QUOTA_EXCEEDED: u16 = 7;
pub const THINS_ERR_BAD_ID: u16 = 8;
pub const THINS_ERR_BAD_HANDLE: u16 = 9;
pub const THINS_ERR_ACCESS_DENIED: u16 = 10;
pub const THINS_ERR_NOT_FOUND: u16 = 11;
pub const THINS_ERR_IO_ERROR: u16 = 12;
pub const THINS_ERR_EXISTS: u16 = 13;
pub const THINS_ERR_NOT_EMPTY: u16 = 14;
pub const THINS_ERR_IN_USE: u16 = 15;
pub const THINS_ERR_WRONG_TYPE: u16 = 16;
pub const THINS_ERR_CONFLICT: u16 = 17;
pub const THINS_ERR_UNKNOWN_ELEM: u16 = 18;
pub const THINS_ERR_BAD_TAB: u16 = 19;
pub const THINS_ERR_UNKNOWN_TYPE: u16 = 20;
pub const THINS_ERR_INVALID_FLAGS: u16 = 21;