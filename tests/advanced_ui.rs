use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;

use thinsrv::config::ServerConfig;
use thinsrv::core::router::{ConsoleSessionState, PacketRouter};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{
    encode_adv_element_record, encode_element_record, AdvElementRecord, Cursor, ElementRecord,
    Header, Writer,
};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::code_editor::CodeBuffer;
use thinsrv::ui::items::{encode_menu_set, ListTree, MenuEntry, MenuSetMsg};
use thinsrv::ui::types::{LayoutHint, TabLayoutMode, UiEvent};
use thinsrv::ui::ui_host::{UiBackend, UiHost};

fn make_router<'a>(
    policy: &'a mut PolicyGuard,
    sessions: &'a mut SessionStore,
    fs: &'a mut ClientFsManager,
    consoles: &'a mut HashMap<u16, ConsoleSessionState>,
) -> PacketRouter<'a> {
    PacketRouter::new(policy, sessions, fs, consoles)
}

fn make_setup() -> (
    PolicyGuard,
    SessionStore,
    ClientFsManager,
    HashMap<u16, ConsoleSessionState>,
    SocketAddrV4,
) {
    let ip = Ipv4Addr::new(127, 0, 0, 1);
    let src = SocketAddrV4::new(ip, 40000);
    let policy = PolicyGuard::new(PolicyConfig {
        enforce_allowlist: false,
        ..Default::default()
    });
    let sessions = SessionStore::new();
    let fs = ClientFsManager::from_config(&ServerConfig {
        default_root_dir: PathBuf::from("."),
        default_read_only: false,
        ..Default::default()
    })
    .expect("fs manager");
    let consoles = HashMap::new();
    (policy, sessions, fs, consoles, src)
}

fn send(
    router: &mut PacketRouter<'_>,
    src: SocketAddrV4,
    session_id: u16,
    seq: u16,
    msg_type: u8,
    flags: u16,
    payload: &[u8],
) -> Vec<(Header, Vec<u8>)> {
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags,
        session_id,
        seq,
        payload_len: payload.len() as u16,
        status: 0,
    };
    let raw = hdr.encode(payload).expect("encode header");
    router
        .handle_datagram(src, &raw, 1000)
        .into_iter()
        .map(|p| (p.header, p.payload))
        .collect()
}

fn open_session(
    router: &mut PacketRouter<'_>,
    src: SocketAddrV4,
    session_id: u16,
    flags: u16,
) -> u16 {
    let mut w = Writer::new(16);
    w.write_u16(flags);
    w.write_u16(800);
    w.write_u16(600);
    let title = b"AdvTest";
    w.write_u16(title.len() as u16);
    w.write_padded_bytes(title);
    let replies = send(
        router,
        src,
        session_id,
        1,
        THINS_MSG_SESSION_OPEN,
        THINS_FLAG_ACK_REQ,
        &w.into_bytes(),
    );
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].0.msg_type, THINS_MSG_SESSION_OPEN_RESP);
    let mut c = Cursor::new(&replies[0].1);
    let _max_tabs = c.read_u16().unwrap();
    let _max_elems = c.read_u16().unwrap();
    let _default_tab = c.read_u16().unwrap();
    c.read_u16().unwrap()
}

fn encode_adv_update(
    tab_id: u16,
    elem_id: u16,
    mask: u16,
    val: u32,
    min_v: u32,
    max_v: u32,
    step: u32,
    aux0: u16,
    aux1: u16,
    elem_flags: u16,
    text_offset: u16,
    text_total: u16,
    text: &[u8],
) -> Vec<u8> {
    let mut w = Writer::new(40 + text.len());
    w.write_u16(tab_id);
    w.write_u16(elem_id);
    w.write_u16(mask);
    w.write_u32_words(val);
    w.write_u32_words(min_v);
    w.write_u32_words(max_v);
    w.write_u32_words(step);
    w.write_u16(aux0);
    w.write_u16(aux1);
    w.write_u16(elem_flags);
    w.write_u16(text_offset);
    w.write_u16(text_total);
    w.write_u16(text.len() as u16);
    w.write_padded_bytes(text);
    w.into_bytes()
}

#[derive(Default)]
struct RecordingBackend {
    ops: Vec<String>,
    password_active: bool,
    readonly_active: bool,
    highlight_active: bool,
    trigger_dropdown: Option<(u16, u32)>,
    trigger_table_click: Option<(u16, usize)>,
    trigger_table_activate: Option<(u16, usize)>,
    trigger_stepper: Option<(u16, u32)>,
    trigger_checkbox: Option<(u16, bool)>,
    trigger_textarea: Option<(u16, String, bool)>,
    trigger_slider_u32: Option<(u16, u32)>,
    trigger_input: Option<(u16, String)>,
    trigger_menu_entry: Option<(u16, u16)>,
}

impl UiBackend for RecordingBackend {
    fn begin_window(&mut self, _sid: u16, _title: &str, _w: u16, _h: u16) -> bool {
        true
    }
    fn end_window(&mut self) {}
    fn tab_button(&mut self, _tid: u16, _title: &str, _active: bool) -> bool {
        false
    }
    fn begin_layout_row(&mut self, _mode: TabLayoutMode, _arg0: u16, _hint: LayoutHint) {}
    fn end_layout_row(&mut self) {}
    fn draw_label(&mut self, text: &str, _disabled: bool) {
        self.ops.push(format!("label:{text}:hl={}", self.highlight_active));
    }
    fn draw_button(&mut self, elem_id: u16, text: &str, _disabled: bool) -> bool {
        self.ops.push(format!("button:{elem_id}:{text}"));
        false
    }
    fn draw_toggle(&mut self, elem_id: u16, text: &str, active: bool, _disabled: bool) -> Option<bool> {
        self.ops.push(format!("toggle:{elem_id}:{text}:{active}"));
        None
    }
    fn draw_choice(&mut self, elem_id: u16, text: &str, selected: bool, _disabled: bool) -> Option<bool> {
        self.ops.push(format!("choice:{elem_id}:{text}:{selected}"));
        None
    }
    fn draw_gauge(&mut self, text: &str, val: u32, min_v: u32, max_v: u32) {
        self.ops.push(format!("gauge:{text}:{val}:{min_v}..{max_v}"));
    }
    fn draw_slider(
        &mut self,
        elem_id: u16,
        text: &str,
        val: u16,
        min_v: u16,
        max_v: u16,
        _disabled: bool,
    ) -> Option<u16> {
        self.ops.push(format!("slider16:{elem_id}:{text}:{val}:{min_v}..{max_v}"));
        None
    }
    fn draw_slider_u32(
        &mut self,
        elem_id: u16,
        text: &str,
        val: u32,
        min_v: u32,
        max_v: u32,
        signed: bool,
        _disabled: bool,
    ) -> Option<u32> {
        self.ops.push(format!(
            "slider32:{elem_id}:{text}:s={signed}:{val}:{min_v}..{max_v}"
        ));
        self.trigger_slider_u32
            .filter(|(id, _)| *id == elem_id)
            .map(|(_, v)| v)
    }
    fn draw_input(
        &mut self,
        elem_id: u16,
        text: &mut String,
        _max_len: u16,
        _disabled: bool,
    ) -> (bool, bool) {
        self.ops.push(format!(
            "input:{elem_id}:pw={}:ro={}:{}",
            self.password_active, self.readonly_active, text
        ));
        if let Some((id, next)) = &self.trigger_input {
            if *id == elem_id {
                *text = next.clone();
                return (true, false);
            }
        }
        (false, false)
    }
    fn draw_log(&mut self, elem_id: u16, text: &str, _max_h: u16, _min_h: u16) {
        self.ops.push(format!("log:{elem_id}:{text}"));
    }
    fn draw_divider(&mut self) {
        self.ops.push("divider".to_string());
    }
    fn draw_group_begin(&mut self, title: &str, cols: u16) {
        self.ops.push(format!("group_begin:{title}:{cols}"));
    }
    fn draw_group_end(&mut self) {
        self.ops.push("group_end".to_string());
    }
    fn apply_accessibility(&mut self, tooltip: &str, _alt: &str) {
        self.ops.push(format!("a11y:{tooltip}"));
    }
    fn set_element_style(&mut self, readonly: bool, highlight: bool) {
        self.readonly_active = readonly;
        self.highlight_active = highlight;
    }
    fn set_element_password(&mut self, password: bool) {
        self.password_active = password;
    }
    fn draw_textarea(
        &mut self,
        elem_id: u16,
        text: &mut String,
        rows: u16,
        _max_len: u16,
        _disabled: bool,
    ) -> (bool, bool) {
        self.ops.push(format!("textarea:{elem_id}:rows={rows}:{}", text.len()));
        if let Some((id, next, sub)) = &self.trigger_textarea {
            if *id == elem_id {
                *text = next.clone();
                return (true, *sub);
            }
        }
        (false, false)
    }
    fn draw_dropdown(
        &mut self,
        elem_id: u16,
        options: &[&str],
        selected: u32,
        _disabled: bool,
    ) -> Option<u32> {
        self.ops
            .push(format!("dropdown:{elem_id}:sel={selected}:n={}", options.len()));
        self.trigger_dropdown
            .filter(|(id, _)| *id == elem_id)
            .map(|(_, idx)| idx)
    }
    fn draw_table(
        &mut self,
        elem_id: u16,
        headers: &[&str],
        rows: &[Vec<&str>],
        selected_row: Option<usize>,
        _disabled: bool,
    ) -> (Option<usize>, Option<usize>) {
        self.ops.push(format!(
            "table:{elem_id}:h={}:r={}:sel={selected_row:?}",
            headers.len(),
            rows.len()
        ));
        (
            self.trigger_table_click
                .filter(|(id, _)| *id == elem_id)
                .map(|(_, r)| r),
            self.trigger_table_activate
                .filter(|(id, _)| *id == elem_id)
                .map(|(_, r)| r),
        )
    }
    fn draw_stepper(
        &mut self,
        elem_id: u16,
        text: &str,
        val: u32,
        min_v: u32,
        max_v: u32,
        step: u32,
        signed: bool,
        _disabled: bool,
    ) -> Option<u32> {
        self.ops.push(format!(
            "stepper:{elem_id}:{text}:s={signed}:{val}:{min_v}..{max_v}:+{step}"
        ));
        self.trigger_stepper
            .filter(|(id, _)| *id == elem_id)
            .map(|(_, v)| v)
    }
    fn draw_checkbox(
        &mut self,
        elem_id: u16,
        text: &str,
        checked: bool,
        _disabled: bool,
    ) -> Option<bool> {
        self.ops.push(format!("checkbox:{elem_id}:{text}:{checked}"));
        self.trigger_checkbox
            .filter(|(id, _)| *id == elem_id)
            .map(|(_, v)| v)
    }
    fn draw_spacer(&mut self, px: u16) {
        self.ops.push(format!("spacer:{px}"));
    }
    fn draw_scroll_begin(&mut self, elem_id: u16, max_height_px: u16) {
        self.ops.push(format!("scroll_begin:{elem_id}:{max_height_px}"));
    }
    fn draw_scroll_end(&mut self) {
        self.ops.push("scroll_end".to_string());
    }
    fn draw_tooltip(&mut self, text: &str) {
        self.ops.push(format!("tooltip:{text}"));
    }
    fn apply_elem_context_menu(
        &mut self,
        _tab_id: u16,
        elem_id: u16,
        entries: &[MenuEntry],
    ) -> Option<u16> {
        self.ops
            .push(format!("ctx_menu:{elem_id}:n={}", entries.len()));
        self.trigger_menu_entry
            .filter(|(id, _)| *id == elem_id)
            .map(|(_, e)| e)
    }
    fn draw_code(&mut self, _buf: &mut CodeBuffer, _disabled: bool, _readonly: bool) {}
    fn draw_list(&mut self, _tab_id: u16, _elem_id: u16, _tree: &mut ListTree, _disabled: bool) {}
}

#[test]
fn capability_bit_and_legacy_isolation() {
    let (mut policy, mut sessions, mut fs, mut consoles, src) = make_setup();
    let mut router = make_router(&mut policy, &mut sessions, &mut fs, &mut consoles);

    let caps = open_session(&mut router, src, 1, 0);
    assert_ne!(caps & THINS_CAP_UI_ADVANCED, 0);
    assert_eq!(THINS_CAP_UI_ADVANCED, 1 << 13);

    // Non-advanced session rejects THINS_MSG_ADV_ELEM_UPSERT.
    let mut w = Writer::new(64);
    w.write_u16(1);
    encode_adv_element_record(
        &mut w,
        &AdvElementRecord {
            elem_id: 1,
            elem_type: THINS_TYPE_LABEL,
            elem_flags: 0,
            layout_hint: 0,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "hi".into(),
        },
    )
    .unwrap();
    let replies = send(
        &mut router,
        src,
        1,
        2,
        THINS_MSG_ADV_ELEM_UPSERT,
        THINS_FLAG_ACK_REQ,
        &w.into_bytes(),
    );
    assert_eq!(replies[0].0.msg_type, THINS_MSG_ERROR);
    assert_eq!(replies[0].0.status, THINS_ERR_UNSUPPORTED_MSG);
}

#[test]
fn large_batched_display_set_and_overlimit_rejection() {
    let (mut policy, mut sessions, mut fs, mut consoles, src) = make_setup();
    let mut router = make_router(&mut policy, &mut sessions, &mut fs, &mut consoles);
    open_session(&mut router, src, 2, THINS_SESS_FLAG_UI_ADVANCED);

    // Send 120 elements across 12 batches of 10 (> 4 KiB total, each <= 1024 B).
    let mut seq = 10u16;
    for batch in 0..12u16 {
        let mut w = Writer::new(1024);
        w.write_u16(1); // tab_id
        w.write_u16(THINS_LAYOUT_ROWS);
        w.write_u16(0);
        w.write_u16(10);
        for i in 0..10u16 {
            let eid = batch * 10 + i + 1;
            let text = format!("Item #{eid:03} — padding-0123456789abcdef");
            encode_element_record(
                &mut w,
                &ElementRecord {
                    elem_id: eid,
                    elem_type: THINS_TYPE_LABEL,
                    elem_flags: 0,
                    layout_hint: THINS_HINT_AUTO,
                    val: eid as u32,
                    aux0: 0,
                    aux1: 0,
                    text,
                },
            )
            .unwrap();
        }
        let payload = w.into_bytes();
        assert!(payload.len() <= THINS_MAX_PAYLOAD_BYTES);
        let flags = if batch < 11 {
            THINS_FLAG_MORE | THINS_FLAG_ACK_REQ
        } else {
            THINS_FLAG_ACK_REQ
        };
        let replies = send(
            &mut router,
            src,
            2,
            seq,
            THINS_MSG_DISPLAY_SET,
            flags,
            &payload,
        );
        seq += 1;
        assert_eq!(replies[0].0.msg_type, THINS_MSG_ACK);
    }

    let order = &router.sessions.sessions[&2].tabs[&1].element_order;
    assert_eq!(order.len(), 120);
    assert_eq!(order[0], 1);
    assert_eq!(order[119], 120);

    // Now exceed 256 elements (9 batches of 30 = 270) -> QUOTA_EXCEEDED and tab stays at 120.
    let mut got_err = false;
    for batch in 0..9u16 {
        let mut w = Writer::new(1024);
        w.write_u16(1);
        w.write_u16(THINS_LAYOUT_ROWS);
        w.write_u16(0);
        w.write_u16(30);
        for i in 0..30u16 {
            let eid = batch * 30 + i + 1;
            encode_element_record(
                &mut w,
                &ElementRecord {
                    elem_id: eid,
                    elem_type: THINS_TYPE_LABEL,
                    elem_flags: 0,
                    layout_hint: THINS_HINT_AUTO,
                    val: 0,
                    aux0: 0,
                    aux1: 0,
                    text: "x".into(),
                },
            )
            .unwrap();
        }
        let flags = if batch < 8 {
            THINS_FLAG_MORE | THINS_FLAG_ACK_REQ
        } else {
            THINS_FLAG_ACK_REQ
        };
        let replies = send(
            &mut router,
            src,
            2,
            seq,
            THINS_MSG_DISPLAY_SET,
            flags,
            &w.into_bytes(),
        );
        seq += 1;
        if replies[0].0.msg_type == THINS_MSG_ERROR {
            assert_eq!(replies[0].0.status, THINS_ERR_QUOTA_EXCEEDED);
            got_err = true;
            break;
        }
    }
    assert!(got_err);
    assert_eq!(router.sessions.sessions[&2].tabs[&1].element_order.len(), 120);
}

#[test]
fn chunked_1024_byte_text_and_explicit_errors() {
    let (mut policy, mut sessions, mut fs, mut consoles, src) = make_setup();
    let mut router = make_router(&mut policy, &mut sessions, &mut fs, &mut consoles);
    open_session(&mut router, src, 3, THINS_SESS_FLAG_UI_ADVANCED);

    // Upsert a textarea.
    let mut w = Writer::new(64);
    w.write_u16(1);
    encode_adv_element_record(
        &mut w,
        &AdvElementRecord {
            elem_id: 10,
            elem_type: THINS_TYPE_TEXTAREA,
            elem_flags: 0,
            layout_hint: THINS_HINT_FULL_WIDTH,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 6,
            aux1: 1024,
            text: "init".into(),
        },
    )
    .unwrap();
    let replies = send(
        &mut router,
        src,
        3,
        2,
        THINS_MSG_ADV_ELEM_UPSERT,
        THINS_FLAG_ACK_REQ,
        &w.into_bytes(),
    );
    assert_eq!(replies[0].0.msg_type, THINS_MSG_ACK);

    // Update with 1024 bytes in 2 chunks (512 + 512).
    let long_text: String = (0..1024)
        .map(|i| (b'a' + (i % 26) as u8) as char)
        .collect();
    let bytes = long_text.as_bytes();
    let p1 = encode_adv_update(
        1,
        10,
        THINS_ELEM_UPD_TEXT,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        0,
        1024,
        &bytes[..512],
    );
    let p2 = encode_adv_update(
        1,
        10,
        THINS_ELEM_UPD_TEXT,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        512,
        1024,
        &bytes[512..],
    );
    assert_eq!(
        send(
            &mut router,
            src,
            3,
            3,
            THINS_MSG_ADV_ELEM_UPDATE,
            THINS_FLAG_MORE | THINS_FLAG_ACK_REQ,
            &p1
        )[0]
            .0
            .msg_type,
        THINS_MSG_ACK
    );
    assert_eq!(
        send(
            &mut router,
            src,
            3,
            4,
            THINS_MSG_ADV_ELEM_UPDATE,
            THINS_FLAG_ACK_REQ,
            &p2
        )[0]
            .0
            .msg_type,
        THINS_MSG_ACK
    );
    assert_eq!(
        router.sessions.sessions[&3].tabs[&1].elements[&10].text,
        long_text
    );

    // Explicit error: unknown elem ID.
    let bad_elem = encode_adv_update(1, 999, THINS_ELEM_UPD_VAL, 1, 0, 0, 1, 0, 0, 0, 0, 0, &[]);
    let r = send(
        &mut router,
        src,
        3,
        5,
        THINS_MSG_ADV_ELEM_UPDATE,
        THINS_FLAG_ACK_REQ,
        &bad_elem,
    );
    assert_eq!(r[0].0.msg_type, THINS_MSG_ERROR);
    assert_eq!(r[0].0.status, THINS_ERR_UNKNOWN_ELEM);

    // Explicit error: wrong tab.
    let bad_tab = encode_adv_update(77, 10, THINS_ELEM_UPD_VAL, 1, 0, 0, 1, 0, 0, 0, 0, 0, &[]);
    let r = send(
        &mut router,
        src,
        3,
        6,
        THINS_MSG_ADV_ELEM_UPDATE,
        THINS_FLAG_ACK_REQ,
        &bad_tab,
    );
    assert_eq!(r[0].0.msg_type, THINS_MSG_ERROR);
    assert_eq!(r[0].0.status, THINS_ERR_BAD_TAB);

    // Explicit error: unknown element type.
    let mut w = Writer::new(64);
    w.write_u16(1);
    encode_adv_element_record(
        &mut w,
        &AdvElementRecord {
            elem_id: 11,
            elem_type: 99,
            elem_flags: 0,
            layout_hint: 0,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "".into(),
        },
    )
    .unwrap();
    let r = send(
        &mut router,
        src,
        3,
        7,
        THINS_MSG_ADV_ELEM_UPSERT,
        THINS_FLAG_ACK_REQ,
        &w.into_bytes(),
    );
    assert_eq!(r[0].0.msg_type, THINS_MSG_ERROR);
    assert_eq!(r[0].0.status, THINS_ERR_UNKNOWN_TYPE);

    // Explicit error: PASSWORD flag on non-input.
    let mut w = Writer::new(64);
    w.write_u16(1);
    encode_adv_element_record(
        &mut w,
        &AdvElementRecord {
            elem_id: 12,
            elem_type: THINS_TYPE_BUTTON,
            elem_flags: THINS_ELEM_FLAG_PASSWORD,
            layout_hint: 0,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "Nope".into(),
        },
    )
    .unwrap();
    let r = send(
        &mut router,
        src,
        3,
        8,
        THINS_MSG_ADV_ELEM_UPSERT,
        THINS_FLAG_ACK_REQ,
        &w.into_bytes(),
    );
    assert_eq!(r[0].0.msg_type, THINS_MSG_ERROR);
    assert_eq!(r[0].0.status, THINS_ERR_INVALID_FLAGS);
}

#[test]
fn event_coalescing_and_dropped_counter_in_evt_ext() {
    let (mut policy, mut sessions, mut fs, mut consoles, src) = make_setup();
    let mut router = make_router(&mut policy, &mut sessions, &mut fs, &mut consoles);
    open_session(&mut router, src, 4, THINS_SESS_FLAG_UI_ADVANCED);

    let sess = router.sessions.sessions.get_mut(&4).unwrap();
    // 50 rapid slider CHANGE events followed by a button CLICK.
    for v in 1..=50u32 {
        sess.push_event(UiEvent {
            session_id: 4,
            tab_id: 1,
            elem_id: 20,
            evt_type: THINS_EVT_CHANGE,
            val: v,
            text: String::new(),
        });
    }
    sess.push_event(UiEvent {
        session_id: 4,
        tab_id: 1,
        elem_id: 21,
        evt_type: THINS_EVT_CLICK,
        val: 0,
        text: String::new(),
    });
    assert_eq!(sess.pending_events.len(), 2);
    let e1 = sess.pop_event().unwrap();
    assert_eq!(e1.evt_type, THINS_EVT_CHANGE);
    assert_eq!(e1.val, 50);
    let e2 = sess.pop_event().unwrap();
    assert_eq!(e2.evt_type, THINS_EVT_CLICK);
    assert_eq!(sess.dropped_events, 0);

    // Overflow queue with 40 discrete events -> cap 32, dropped = 8.
    for i in 0..40u16 {
        sess.push_event(UiEvent {
            session_id: 4,
            tab_id: 1,
            elem_id: i,
            evt_type: THINS_EVT_CLICK,
            val: i as u32,
            text: String::new(),
        });
    }
    assert_eq!(sess.pending_events.len(), THINS_ADV_MAX_EVENT_QUEUE);
    assert_eq!(sess.dropped_events, 8);

    let last = sess.pop_event().unwrap();
    let (hdr, payload) = PacketRouter::encode_ui_event_ext(1, &last, sess.dropped_events).unwrap();
    assert_eq!(hdr.msg_type, THINS_MSG_UI_EVT_EXT);
    let mut c = Cursor::new(&payload);
    let _tid = c.read_u16().unwrap();
    let _eid = c.read_u16().unwrap();
    let _et = c.read_u16().unwrap();
    let _val = c.read_u32_words().unwrap();
    let dropped = c.read_u32_words().unwrap();
    assert_eq!(dropped, 8);
}

#[test]
fn new_controls_32bit_ranges_password_readonly_and_context_menu() {
    let (mut policy, mut sessions, mut fs, mut consoles, src) = make_setup();
    let mut router = make_router(&mut policy, &mut sessions, &mut fs, &mut consoles);
    open_session(&mut router, src, 5, THINS_SESS_FLAG_UI_ADVANCED);

    let records = vec![
        AdvElementRecord {
            elem_id: 1,
            elem_type: THINS_TYPE_INPUT,
            elem_flags: THINS_ELEM_FLAG_PASSWORD,
            layout_hint: THINS_HINT_AUTO,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 64,
            text: "secret".into(),
        },
        AdvElementRecord {
            elem_id: 2,
            elem_type: THINS_TYPE_INPUT,
            elem_flags: THINS_ELEM_FLAG_READONLY,
            layout_hint: THINS_HINT_AUTO,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 64,
            text: "locked".into(),
        },
        AdvElementRecord {
            elem_id: 3,
            elem_type: THINS_TYPE_SLIDER,
            elem_flags: THINS_ELEM_FLAG_SIGNED,
            layout_hint: THINS_HINT_AUTO,
            val: 75_000i32 as u32,
            min_v: (-100_000i32) as u32,
            max_v: 100_000i32 as u32,
            step: 100,
            aux0: 0,
            aux1: 0,
            text: "Signed".into(),
        },
        AdvElementRecord {
            elem_id: 4,
            elem_type: THINS_TYPE_TEXTAREA,
            elem_flags: 0,
            layout_hint: THINS_HINT_FULL_WIDTH,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 5,
            aux1: 1024,
            text: "line1\nline2".into(),
        },
        AdvElementRecord {
            elem_id: 5,
            elem_type: THINS_TYPE_DROPDOWN,
            elem_flags: 0,
            layout_hint: THINS_HINT_AUTO,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "Alpha\nBeta\nGamma".into(),
        },
        AdvElementRecord {
            elem_id: 6,
            elem_type: THINS_TYPE_TABLE,
            elem_flags: 0,
            layout_hint: THINS_HINT_FULL_WIDTH,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 1,
            aux1: 0,
            text: "Name\tVal\nA\t1\nB\t2".into(),
        },
        AdvElementRecord {
            elem_id: 7,
            elem_type: THINS_TYPE_STEPPER,
            elem_flags: 0,
            layout_hint: THINS_HINT_AUTO,
            val: 100_000,
            min_v: 0,
            max_v: 1_000_000,
            step: 1_000,
            aux0: 0,
            aux1: 0,
            text: "Rate".into(),
        },
        AdvElementRecord {
            elem_id: 8,
            elem_type: THINS_TYPE_CHECKBOX,
            elem_flags: 0,
            layout_hint: THINS_HINT_AUTO,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "Agree".into(),
        },
        AdvElementRecord {
            elem_id: 9,
            elem_type: THINS_TYPE_SPACER,
            elem_flags: 0,
            layout_hint: THINS_HINT_AUTO,
            val: 12,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "".into(),
        },
        AdvElementRecord {
            elem_id: 10,
            elem_type: THINS_TYPE_SCROLL,
            elem_flags: 0,
            layout_hint: THINS_HINT_FULL_WIDTH,
            val: 1,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 180,
            aux1: 0,
            text: "".into(),
        },
        AdvElementRecord {
            elem_id: 11,
            elem_type: THINS_TYPE_TOOLTIP,
            elem_flags: THINS_ELEM_FLAG_HIGHLIGHT,
            layout_hint: THINS_HINT_AUTO,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "Helpful tip".into(),
        },
        AdvElementRecord {
            elem_id: 12,
            elem_type: THINS_TYPE_SCROLL,
            elem_flags: 0,
            layout_hint: THINS_HINT_FULL_WIDTH,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            aux0: 0,
            aux1: 0,
            text: "".into(),
        },
    ];

    for (idx, rec) in records.into_iter().enumerate() {
        let mut w = Writer::new(128);
        w.write_u16(1);
        encode_adv_element_record(&mut w, &rec).unwrap();
        let r = send(
            &mut router,
            src,
            5,
            (idx + 2) as u16,
            THINS_MSG_ADV_ELEM_UPSERT,
            THINS_FLAG_ACK_REQ,
            &w.into_bytes(),
        );
        assert_eq!(r[0].0.msg_type, THINS_MSG_ACK);
    }

    // Register a context menu on element 6 (table).
    let menu_payload = encode_menu_set(&MenuSetMsg {
        tab_id: 1,
        elem_id: 6,
        menu_no: 0,
        entries: vec![
            MenuEntry {
                entry_id: 1,
                flags: 0,
                text: "Inspect".into(),
            },
            MenuEntry {
                entry_id: 2,
                flags: 4,
                text: "Delete".into(),
            },
        ],
    })
    .unwrap();
    let r = send(
        &mut router,
        src,
        5,
        30,
        THINS_MSG_MENU_SET,
        THINS_FLAG_ACK_REQ,
        &menu_payload,
    );
    assert_eq!(r[0].0.msg_type, THINS_MSG_ACK);

    let mut backend = RecordingBackend {
        trigger_input: Some((2, "hacked".into())), // readonly -> ignored!
        trigger_slider_u32: Some((3, (-50_000i32) as u32)),
        trigger_dropdown: Some((5, 2)),
        trigger_table_click: Some((6, 1)),
        trigger_stepper: Some((7, 250_000)),
        trigger_checkbox: Some((8, true)),
        trigger_textarea: Some((4, "updated".into(), true)),
        trigger_menu_entry: Some((6, 2)),
        ..Default::default()
    };

    let sess = router.sessions.sessions.get_mut(&5).unwrap();
    UiHost::render_session(&mut backend, sess);

    assert!(backend.ops.iter().any(|o| o.contains("input:1:pw=true")));
    assert!(backend.ops.iter().any(|o| o.contains("input:2:pw=false:ro=true")));
    assert!(backend.ops.iter().any(|o| o.contains("scroll_begin:10:180")));
    assert!(backend.ops.iter().any(|o| o == "scroll_end"));
    assert!(backend.ops.iter().any(|o| o == "tooltip:Helpful tip"));
    assert!(backend.ops.iter().any(|o| o == "ctx_menu:6:n=2"));

    // Readonly edit must be ignored.
    assert_eq!(sess.tabs[&1].elements[&2].text, "locked");
    // 32-bit values preserved exactly.
    assert_eq!(sess.tabs[&1].elements[&3].val as i32, -50_000);
    assert_eq!(sess.tabs[&1].elements[&7].val, 250_000);
    // Dropdown, table, checkbox updated.
    assert_eq!(sess.tabs[&1].elements[&5].val, 2);
    assert_eq!(sess.tabs[&1].elements[&6].val, 1);
    assert_eq!(sess.tabs[&1].elements[&8].val, 1);
    // Context menu event queued.
    let ievt = sess.pending_item_events.pop_front().unwrap();
    assert_eq!(ievt.elem_id, 6);
    assert_eq!(ievt.kind, THINS_ITEM_EVT_MENU);
    assert_eq!(ievt.entry_id, 2);
}
