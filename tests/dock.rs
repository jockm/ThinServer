use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::core::router::{advertised_capabilities, ConsoleSessionState, PacketRouter};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{ElementRecord, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::{SessionState, SessionStore};
use thinsrv::ui::dock::{DockDropEdge, DockLayout, DockNode};
use thinsrv::ui::types::{LayoutHint, TabLayoutMode};
use thinsrv::ui::ui_host::{UiBackend, UiHost};

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_dock_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Default)]
struct DockRecordingBackend {
    tab_titles: Vec<String>,
    labels: Vec<String>,
    close_tab_id: Option<u16>,
}

impl UiBackend for DockRecordingBackend {
    fn begin_window(&mut self, _sid: u16, _title: &str, _w: u16, _h: u16) -> bool {
        true
    }
    fn end_window(&mut self) {}
    fn tab_button(&mut self, _tid: u16, title: &str, _active: bool) -> bool {
        self.tab_titles.push(title.to_string());
        false
    }
    fn tab_close_button(&mut self, tid: u16) -> bool {
        self.close_tab_id == Some(tid)
    }
    fn begin_layout_row(&mut self, _mode: TabLayoutMode, _arg0: u16, _hint: LayoutHint) {}
    fn end_layout_row(&mut self) {}
    fn draw_label(&mut self, text: &str, _disabled: bool) {
        self.labels.push(text.to_string());
    }
    fn draw_button(&mut self, _eid: u16, _text: &str, _disabled: bool) -> bool {
        false
    }
    fn draw_toggle(&mut self, _eid: u16, _text: &str, _active: bool, _disabled: bool) -> Option<bool> {
        None
    }
    fn draw_choice(
        &mut self,
        _eid: u16,
        _text: &str,
        _selected: bool,
        _disabled: bool,
    ) -> Option<bool> {
        None
    }
    fn draw_gauge(&mut self, _text: &str, _val: u32, _min_v: u32, _max_v: u32) {}
    fn draw_slider(
        &mut self,
        _eid: u16,
        _text: &str,
        _val: u16,
        _min_v: u16,
        _max_v: u16,
        _disabled: bool,
    ) -> Option<u16> {
        None
    }
    fn draw_input(
        &mut self,
        _eid: u16,
        _text: &mut String,
        _max_len: u16,
        _disabled: bool,
    ) -> (bool, bool) {
        (false, false)
    }
    fn draw_log(&mut self, _eid: u16, _text: &str, _max_h: u16, _min_h: u16) {}
    fn draw_divider(&mut self) {}
    fn draw_group_begin(&mut self, _title: &str, _cols: u16) {}
    fn draw_group_end(&mut self) {}
    fn apply_accessibility(&mut self, _tooltip: &str, _alt_text: &str) {}
}

#[test]
fn test_dock_layout_roundtrip_and_resolve() {
    let layout = DockLayout {
        layout_no: 1,
        nodes: vec![
            DockNode::Split {
                horizontal: true,
                share: 1000,
                child_count: 2,
            },
            DockNode::Stack {
                share: 250,
                shown_tab: 10,
                flags: THINS_DOCK_STACK_KEEP_EMPTY,
                tab_ids: vec![10, 999], // 999 does not exist
            },
            DockNode::Stack {
                share: 750,
                shown_tab: 0, // focused tab
                flags: THINS_DOCK_STACK_MAIN,
                tab_ids: vec![0],
            },
        ],
    };

    let bytes = layout.encode().unwrap();
    let decoded = DockLayout::decode(&bytes).unwrap();
    assert_eq!(decoded, layout);

    // Existing tabs: 10 (left), 20 (focused -> main), 30 (unnamed -> main).
    let resolved = decoded.resolve(&[10, 20, 30], Some(20));
    assert_eq!(resolved.shown_tabs(), vec![10, 20]);
    if let DockNode::Stack { tab_ids, .. } = &resolved.nodes[1] {
        assert_eq!(tab_ids, &vec![10]); // missing 999 omitted
    }
    if let DockNode::Stack { tab_ids, .. } = &resolved.nodes[2] {
        assert_eq!(tab_ids, &vec![20, 30]); // 0 -> 20, unnamed 30 appended
    }

    // Move tab 10 into the main stack.
    let mut moved = resolved.clone();
    assert!(moved.move_tab(10, 2));
    assert_eq!(moved.shown_tabs(), vec![10]);
}

#[test]
fn test_multi_stack_render_tab_flags_and_router() {
    assert_ne!(advertised_capabilities() & THINS_CAP_DOCK, 0);

    let policy = PolicyGuard::new(PolicyConfig::default());
    let mut session = SessionState::new(
        1,
        Ipv4Addr::LOCALHOST,
        5000,
        "DockTest".to_string(),
        800,
        600,
        0,
    );
    session
        .upsert_tab(
            &policy,
            1,
            "Files".to_string(),
            0,
            TabLayoutMode::Auto,
            0,
        )
        .unwrap();
    session
        .upsert_tab(
            &policy,
            2,
            "main.rs".to_string(),
            THINS_TAB_FLAG_CLOSABLE | THINS_TAB_FLAG_MODIFIED,
            TabLayoutMode::Auto,
            0,
        )
        .unwrap();
    session
        .set_display_list(
            &policy,
            1,
            TabLayoutMode::Auto,
            0,
            vec![ElementRecord {
                elem_id: 1,
                elem_type: THINS_TYPE_LABEL,
                elem_flags: 0,
                layout_hint: THINS_HINT_AUTO,
                val: 0,
                aux0: 0,
                aux1: 0,
                text: "stack-1".to_string(),
            }],
        )
        .unwrap();
    session
        .set_display_list(
            &policy,
            2,
            TabLayoutMode::Auto,
            0,
            vec![ElementRecord {
                elem_id: 2,
                elem_type: THINS_TYPE_LABEL,
                elem_flags: 0,
                layout_hint: THINS_HINT_AUTO,
                val: 0,
                aux0: 0,
                aux1: 0,
                text: "stack-2".to_string(),
            }],
        )
        .unwrap();

    let layout = DockLayout {
        layout_no: 1,
        nodes: vec![
            DockNode::Split {
                horizontal: true,
                share: 1000,
                child_count: 2,
            },
            DockNode::Stack {
                share: 300,
                shown_tab: 1,
                flags: 0,
                tab_ids: vec![1],
            },
            DockNode::Stack {
                share: 700,
                shown_tab: 2,
                flags: THINS_DOCK_STACK_MAIN,
                tab_ids: vec![2],
            },
        ],
    };
    session.set_dock_layout(layout.clone());

    let mut b = DockRecordingBackend {
        close_tab_id: Some(2),
        ..Default::default()
    };
    UiHost::render_session(&mut b, &mut session);

    // Both stacks rendered, modified indicator shown, close emits event without closing locally.
    assert_eq!(b.tab_titles, vec!["Files", "main.rs *"]);
    assert_eq!(b.labels, vec!["stack-1", "stack-2"]);
    assert!(session.tabs.contains_key(&2));
    let evt = session.pop_event().expect("expected TAB_CLOSE event");
    assert_eq!(evt.evt_type, THINS_EVT_TAB_CLOSE);
    assert_eq!(evt.tab_id, 2);

    // Router handles THINS_MSG_LAYOUT_SET.
    let root = unique_temp_dir("router");
    let allowed = Ipv4Addr::new(127, 0, 0, 1);
    let mut pcfg = PolicyConfig::default();
    pcfg.enforce_allowlist = true;
    pcfg.allowed_ips.insert(allowed);
    let mut pol = PolicyGuard::new(pcfg);
    let mut sessions = SessionStore::new();
    let mut scfg = ServerConfig::default();
    scfg.default_root_dir = root.clone();
    scfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&scfg).unwrap();
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut pol, &mut sessions, &mut fs_mgr, &mut consoles);
    let src = SocketAddrV4::new(allowed, 5000);

    let mut open = Writer::new(16);
    open.write_u16(0);
    open.write_u16(640);
    open.write_u16(480);
    open.write_u16(3);
    open.write_padded_bytes(b"IDE");
    let oh = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_SESSION_OPEN,
        flags: 0,
        session_id: 1,
        seq: 1,
        payload_len: 0,
        status: 0,
    };
    let _ = router.handle_datagram(src, &oh.encode(&open.into_bytes()).unwrap(), 10);

    let lp = layout.encode().unwrap();
    let lh = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_LAYOUT_SET,
        flags: 0,
        session_id: 1,
        seq: 2,
        payload_len: 0,
        status: 0,
    };
    let out = router.handle_datagram(src, &lh.encode(&lp).unwrap(), 20);
    assert_eq!(out[0].header.msg_type, THINS_MSG_ACK);
    assert_eq!(sessions.sessions[&1].dock_layout, Some(layout));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_fill_flag_64_tabs_and_title_limit() {
    let cfg = ServerConfig::default();
    assert_eq!(cfg.max_tabs_per_session, 64);
    assert_eq!(PolicyConfig::default().max_tabs_per_session, 64);
    assert_eq!(THINS_SESS_FLAG_FILL, 1 << 1);
    assert_eq!(THINS_MAX_TITLE_BYTES, 64);

    // 64 tabs allowed in one session.
    let policy = PolicyGuard::new(PolicyConfig::default());
    let mut session = SessionState::new(
        1,
        Ipv4Addr::LOCALHOST,
        5000,
        "Tabs64".to_string(),
        THINS_SESS_FLAG_FILL,
        1280,
        800,
    );
    for tid in 2..=64u16 {
        session
            .upsert_tab(
                &policy,
                tid,
                format!("T{tid}"),
                0,
                TabLayoutMode::Auto,
                0,
            )
            .unwrap();
    }
    assert_eq!(session.tabs.len(), 64);
    // 65th tab rejected.
    assert_eq!(
        session.upsert_tab(
            &policy,
            65,
            "Overflow".to_string(),
            0,
            TabLayoutMode::Auto,
            0
        ),
        Err(THINS_ERR_QUOTA_EXCEEDED)
    );
}

#[test]
fn test_dock_level2_drop_tab_on_any_edge() {
    let base = DockLayout {
        layout_no: 1,
        nodes: vec![
            DockNode::Split {
                horizontal: true,
                share: 1000,
                child_count: 2,
            },
            DockNode::Stack {
                share: 500,
                shown_tab: 1,
                flags: 0,
                tab_ids: vec![1, 2],
            },
            DockNode::Stack {
                share: 500,
                shown_tab: 3,
                flags: THINS_DOCK_STACK_MAIN,
                tab_ids: vec![3],
            },
        ],
    };

    // Drop tab 2 onto Bottom edge of stack index 2 (main): replaces index 2 with V-split.
    let mut bottom = base.clone();
    assert!(bottom.drop_tab(2, 2, DockDropEdge::Bottom));
    assert_eq!(bottom.nodes.len(), 5);
    assert!(matches!(
        bottom.nodes[2],
        DockNode::Split {
            horizontal: false,
            child_count: 2,
            ..
        }
    ));
    assert_eq!(bottom.shown_tabs(), vec![1, 3, 2]);
    // Wire round-trip succeeds on the new nested layout.
    let rt = DockLayout::decode(&bottom.encode().unwrap()).unwrap();
    assert_eq!(rt, bottom);

    // Drop tab 2 onto Left edge of stack index 2: new stack precedes original.
    let mut left = base.clone();
    assert!(left.drop_tab(2, 2, DockDropEdge::Left));
    assert!(matches!(
        left.nodes[2],
        DockNode::Split {
            horizontal: true,
            child_count: 2,
            ..
        }
    ));
    assert_eq!(left.shown_tabs(), vec![1, 2, 3]);

    // Drop tab 2 onto Center of stack index 2: stacks without adding a split.
    let mut center = base;
    assert!(center.drop_tab(2, 2, DockDropEdge::Center));
    assert_eq!(center.nodes.len(), 3);
    assert_eq!(center.shown_tabs(), vec![1, 2]);
}
