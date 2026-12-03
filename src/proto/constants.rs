pub const THINS_PROTO_VER: u8 = 1;
pub const THINS_WORD_BYTES: usize = 2;
pub const THINS_HEADER_BYTES: usize = 12; // Six u16 words
pub const THINS_ELEM_FIXED_BYTES: usize = 18; // Nine u16 words before packed text

// MTU-safe and 16-bit client guardrails (tune as needed)
pub const THINS_MAX_PAYLOAD_BYTES: usize = 1024;
pub const THINS_MAX_TEXT_BYTES: usize = 128;
pub const THINS_MAX_PATH_BYTES: usize = 256;
pub const THINS_MAX_ELEMS_PER_MSG: usize = 32;
pub const THINS_MAX_LIST_ENTRIES_PER_MSG: usize = 16;
pub const THINS_LIST_ENTRY_NAME_BYTES: usize = 32;
pub const THINS_LIST_ENTRY_BYTES: usize = 40; // 4 u16s + u32 size + 32-byte name

// Header flags (u16)
pub const THINS_FLAG_ACK_REQ: u16 = 1 << 0;
pub const THINS_FLAG_IS_REPLY: u16 = 1 << 1;
pub const THINS_FLAG_MORE: u16 = 1 << 2;
pub const THINS_FLAG_EOF: u16 = 1 << 3;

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

// Log view operations (encoded in aux0 on LOG element / update)
pub const THINS_LOG_SET: u16 = 0;
pub const THINS_LOG_APPEND: u16 = 1;
pub const THINS_LOG_CLEAR: u16 = 2;
pub const THINS_LOG_HARD_MAX_BYTES: usize = 32768;

// UI element flags (u16)
pub const THINS_ELEM_FLAG_DISABLED: u16 = 1 << 0;
pub const THINS_ELEM_FLAG_HIDDEN: u16 = 1 << 1;
pub const THINS_ELEM_FLAG_READONLY: u16 = 1 << 2;

// Toolkit-agnostic layout hints (u16)
pub const THINS_HINT_AUTO: u16 = 0;
pub const THINS_HINT_NEW_ROW: u16 = 1;
pub const THINS_HINT_FULL_WIDTH: u16 = 2;
pub const THINS_HINT_COMPACT: u16 = 3;

// Tab layout modes (u16)
pub const THINS_LAYOUT_AUTO: u16 = 0;
pub const THINS_LAYOUT_COLS: u16 = 1;
pub const THINS_LAYOUT_ROWS: u16 = 2;

// UI event types (u16)
pub const THINS_EVT_CLICK: u16 = 1;
pub const THINS_EVT_CHANGE: u16 = 2;
pub const THINS_EVT_SUBMIT: u16 = 3;
pub const THINS_EVT_TAB_SELECT: u16 = 4;
pub const THINS_EVT_WINDOW_CLOSE: u16 = 5;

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
