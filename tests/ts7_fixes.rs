use std::collections::HashMap;
use std::net::{Ipv4Addr, UdpSocket};
use std::time::Duration;

use eframe::egui;

use thinsrv::config::ServerConfig;
use thinsrv::core::server::ServerCore;
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::udp::UdpBridge;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::Header;
use thinsrv::proto::constants::*;
use thinsrv::state::session::{SessionState, SessionStore};
use thinsrv::ui::code_editor::{decode_code_edit, CodeBuffer, CodeEditMsg, CodeLoadMsg, CodeStyleMsg};
use thinsrv::ui::dock::{DockLayout, DockNode};
use thinsrv::ui::egui_app::{render_session_in_ui, SessionDockState};
use thinsrv::ui::items::{ListRow, ListRowsMsg};
use thinsrv::ui::types::{ElementKind, LayoutHint, TabLayoutMode, UiElement, UiTab};

fn run_frames(
    ctx: &egui::Context,
    sess: &mut SessionState,
    dock_states: &mut HashMap<u16, SessionDockState>,
    server_now_ms: u64,
    frames: usize,
    mut make_input: impl FnMut(usize) -> egui::RawInput,
) {
    for i in 0..frames {
        let mut input = make_input(i);
        input.screen_rect = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1024.0, 768.0),
        ));
        let mut open = false;
        let mut out = ctx.run_ui(input, |root_ui| {
            egui::CentralPanel::default().show(root_ui, |ui| {
                render_session_in_ui(ui, sess, dock_states, false, &mut open, server_now_ms, true);
            });
        });
        out.textures_delta.clear();
    }
}

fn make_fill_session(tabs: &[(u16, &str)]) -> SessionState {
    let mut sess = SessionState::new(
        1,
        Ipv4Addr::new(127, 0, 0, 1),
        5000,
        "IDE".to_string(),
        THINS_SESS_FLAG_FILL,
        1024,
        768,
    );
    sess.tabs.clear();
    for &(tid, title) in tabs {
        sess.tabs.insert(
            tid,
            UiTab::new(
                tid,
                title.to_string(),
                THINS_TAB_FLAG_CLOSABLE,
                TabLayoutMode::Rows,
                0,
            ),
        );
    }
    sess.active_tab_id = tabs.first().map(|&(t, _)| t);
    sess
}

// ---------- Step 35 ----------

#[test]
fn test_step35_code_edit_retransmitted_until_ack() {
    let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    client_sock
        .set_read_timeout(Some(Duration::from_millis(50)))
        .unwrap();
    let client_port = client_sock.local_addr().unwrap().port();

    let cfg = ServerConfig::default();
    let mut pcfg = PolicyConfig::default();
    pcfg.enforce_allowlist = false;
    let policy = PolicyGuard::new(pcfg);
    let mut sessions = SessionStore::new();
    let mut sess = SessionState::new(
        1,
        Ipv4Addr::new(127, 0, 0, 1),
        client_port,
        "Test".to_string(),
        0,
        800,
        600,
    );
    let buf = sess.code_buffers.get_or_create(1, 10);
    buf.apply_load_chunk(
        &CodeLoadMsg {
            tab_id: 1,
            elem_id: 10,
            generation: 1,
            total: 5,
            offset: 0,
            data: b"hello".to_vec(),
        },
        THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
    )
    .unwrap();
    // Queue 6 user edits (only first 4 should be in flight at once).
    for ch in b"abcdef" {
        buf.apply_user_edit(
            buf.text.len() as u32,
            0,
            &[*ch],
            100,
            THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
        )
        .unwrap();
    }
    sessions.sessions.insert(1, sess);

    let fs = ClientFsManager::from_config(&cfg).unwrap();
    let udp = UdpBridge::bind("127.0.0.1:0").unwrap();
    let mut core = ServerCore::new(policy, sessions, fs, udp, "Srv".to_string(), 9000);

    // First tick at t=1000 sends edits 1..=4.
    core.tick_code_edits(1000);
    let recv_all = || -> Vec<CodeEditMsg> {
        let mut got = Vec::new();
        let mut raw = [0u8; 2048];
        while let Ok((n, _)) = client_sock.recv_from(&mut raw) {
            let (hdr, payload) = Header::decode(&raw[..n]).unwrap();
            assert_eq!(hdr.msg_type, THINS_MSG_CODE_EVT);
            got.push(decode_code_edit(payload, hdr.flags).unwrap());
        }
        got
    };
    let batch1 = recv_all();
    assert_eq!(
        batch1.iter().map(|e| e.edit_no).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );

    // Before 150 ms elapses, nothing is resent.
    core.tick_code_edits(1100);
    assert!(recv_all().is_empty());

    // After 150 ms (simulating dropped datagrams), edits 1..=4 are resent again.
    core.tick_code_edits(1160);
    let batch2 = recv_all();
    assert_eq!(
        batch2.iter().map(|e| e.edit_no).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );

    // Even after 10 seconds of silence, edits are STILL retried (no retry limit).
    core.tick_code_edits(11_200);
    let batch3 = recv_all();
    assert_eq!(
        batch3.iter().map(|e| e.edit_no).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );

    // Acknowledge edits 1..=4 -> edits 5..=6 immediately become eligible.
    core.sessions
        .sessions
        .get_mut(&1)
        .unwrap()
        .code_buffers
        .get_mut(1, 10)
        .unwrap()
        .ack_edit(1, 4);
    core.tick_code_edits(11_210);
    let batch4 = recv_all();
    assert_eq!(
        batch4.iter().map(|e| e.edit_no).collect::<Vec<_>>(),
        vec![5, 6]
    );

    // Acknowledge 5..=6 -> nothing more sent.
    core.sessions
        .sessions
        .get_mut(&1)
        .unwrap()
        .code_buffers
        .get_mut(1, 10)
        .unwrap()
        .ack_edit(1, 6);
    core.tick_code_edits(20_000);
    assert!(recv_all().is_empty());
}

// ---------- Step 36 ----------

#[test]
fn test_step36_dock_nested_splits_and_empty_stacks_do_not_panic() {
    let layouts = vec![
        // Single stack
        (
            "single_stack",
            vec![(1, "A")],
            DockLayout {
                layout_no: 1,
                nodes: vec![DockNode::Stack {
                    share: 1000,
                    shown_tab: 1,
                    flags: THINS_DOCK_STACK_MAIN,
                    tab_ids: vec![1],
                }],
            },
        ),
        // Two stacks side by side
        (
            "two_stacks",
            vec![(1, "A"), (2, "B")],
            DockLayout {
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
            },
        ),
        // ParticleBuilder layout: files | (editor / output) | debugger (split as middle child!)
        (
            "particle_builder",
            vec![(1, "Files"), (2, "Editor"), (3, "Output"), (4, "Debug")],
            DockLayout {
                layout_no: 1,
                nodes: vec![
                    DockNode::Split {
                        horizontal: true,
                        share: 1000,
                        child_count: 3,
                    },
                    DockNode::Stack {
                        share: 200,
                        shown_tab: 1,
                        flags: 0,
                        tab_ids: vec![1],
                    },
                    DockNode::Split {
                        horizontal: false,
                        share: 600,
                        child_count: 2,
                    },
                    DockNode::Stack {
                        share: 700,
                        shown_tab: 2,
                        flags: THINS_DOCK_STACK_MAIN,
                        tab_ids: vec![2],
                    },
                    DockNode::Stack {
                        share: 300,
                        shown_tab: 3,
                        flags: 0,
                        tab_ids: vec![3],
                    },
                    DockNode::Stack {
                        share: 200,
                        shown_tab: 4,
                        flags: 0,
                        tab_ids: vec![4],
                    },
                ],
            },
        ),
        // Split as last child: files | (editor / output)
        (
            "split_last_child",
            vec![(1, "Files"), (2, "Editor"), (3, "Output")],
            DockLayout {
                layout_no: 1,
                nodes: vec![
                    DockNode::Split {
                        horizontal: true,
                        share: 1000,
                        child_count: 2,
                    },
                    DockNode::Stack {
                        share: 250,
                        shown_tab: 1,
                        flags: 0,
                        tab_ids: vec![1],
                    },
                    DockNode::Split {
                        horizontal: false,
                        share: 750,
                        child_count: 2,
                    },
                    DockNode::Stack {
                        share: 700,
                        shown_tab: 2,
                        flags: THINS_DOCK_STACK_MAIN,
                        tab_ids: vec![2],
                    },
                    DockNode::Stack {
                        share: 300,
                        shown_tab: 3,
                        flags: 0,
                        tab_ids: vec![3],
                    },
                ],
            },
        ),
        // Empty main place last with KEEP_EMPTY
        (
            "empty_main_last_keep",
            vec![(1, "Files")],
            DockLayout {
                layout_no: 1,
                nodes: vec![
                    DockNode::Split {
                        horizontal: true,
                        share: 1000,
                        child_count: 2,
                    },
                    DockNode::Stack {
                        share: 250,
                        shown_tab: 1,
                        flags: 0,
                        tab_ids: vec![1],
                    },
                    DockNode::Stack {
                        share: 750,
                        shown_tab: 0,
                        flags: THINS_DOCK_STACK_MAIN | THINS_DOCK_STACK_KEEP_EMPTY,
                        tab_ids: vec![],
                    },
                ],
            },
        ),
        // Empty main place first without KEEP_EMPTY (should be omitted cleanly)
        (
            "empty_main_first_drop",
            vec![(2, "Output")],
            DockLayout {
                layout_no: 1,
                nodes: vec![
                    DockNode::Split {
                        horizontal: true,
                        share: 1000,
                        child_count: 2,
                    },
                    DockNode::Stack {
                        share: 750,
                        shown_tab: 0,
                        flags: THINS_DOCK_STACK_MAIN,
                        tab_ids: vec![],
                    },
                    DockNode::Stack {
                        share: 250,
                        shown_tab: 2,
                        flags: 0,
                        tab_ids: vec![2],
                    },
                ],
            },
        ),
    ];

    for (name, tabs, layout) in layouts {
        let ctx = egui::Context::default();
        let mut sess = make_fill_session(&tabs);
        sess.set_dock_layout(layout);
        let mut dock_states = HashMap::new();
        run_frames(&ctx, &mut sess, &mut dock_states, 0, 3, |_| egui::RawInput::default());
        assert!(
            sess.pending_layout_event.is_none(),
            "layout {name} must not emit spurious LAYOUT_EVT on unchanged frames"
        );
    }
}

// ---------- Step 37 ----------

#[test]
fn test_step37_resent_load_chunk_invalid_utf8_and_huge_style_first_line() {
    let mut buf = CodeBuffer::new(1, 1);

    // Load valid text in generation 1.
    let done = buf
        .apply_load_chunk(
            &CodeLoadMsg {
                tab_id: 1,
                elem_id: 1,
                generation: 1,
                total: 5,
                offset: 0,
                data: b"hello".to_vec(),
            },
            1024,
        )
        .unwrap();
    assert!(done);
    assert_eq!(buf.text, "hello");

    // Resend same chunk after load completed: must NOT panic and must return Ok(true).
    let resent = buf
        .apply_load_chunk(
            &CodeLoadMsg {
                tab_id: 1,
                elem_id: 1,
                generation: 1,
                total: 5,
                offset: 0,
                data: b"hello".to_vec(),
            },
            1024,
        )
        .unwrap();
    assert!(resent);
    assert_eq!(buf.text, "hello");

    // Invalid UTF-8 in generation 2 returns BAD_PACKET and resets load_total so retry works.
    let err = buf.apply_load_chunk(
        &CodeLoadMsg {
            tab_id: 1,
            elem_id: 1,
            generation: 2,
            total: 2,
            offset: 0,
            data: vec![0xFF, 0xFE],
        },
        1024,
    );
    assert_eq!(err, Err(THINS_ERR_BAD_PACKET));
    assert!(!buf.loaded);

    let retry = buf
        .apply_load_chunk(
            &CodeLoadMsg {
                tab_id: 1,
                elem_id: 1,
                generation: 2,
                total: 2,
                offset: 0,
                data: b"ok".to_vec(),
            },
            1024,
        )
        .unwrap();
    assert!(retry);
    assert_eq!(buf.text, "ok");

    // Huge first_line in CODE_STYLE allocates NO memory and updates 0 lines.
    let updated = buf
        .apply_style(&CodeStyleMsg {
            tab_id: 1,
            elem_id: 1,
            generation: 2,
            edit_no: 0,
            first_line: 4_000_000_000,
            lines: vec![vec![]],
        })
        .unwrap();
    assert_eq!(updated, 0);
    assert!(buf.style_lines.is_empty());
}

// ---------- Step 38 ----------

#[test]
fn test_step38_held_client_edits_dropped_on_conflict_and_user_edit() {
    let mut buf = CodeBuffer::new(1, 1);
    buf.apply_load_chunk(
        &CodeLoadMsg {
            tab_id: 1,
            elem_id: 1,
            generation: 1,
            total: 5,
            offset: 0,
            data: b"hello".to_vec(),
        },
        1024,
    )
    .unwrap();

    // Edit 2 arrives early (held in pending_client_edits).
    let early = buf
        .apply_client_edit(
            &CodeEditMsg {
                tab_id: 1,
                elem_id: 1,
                generation: 1,
                edit_no: 2,
                base: 0,
                at: 5,
                removed: 0,
                data: b"!".to_vec(),
                more: false,
            },
            100,
            1024,
        )
        .unwrap();
    assert_eq!(early, 0);
    assert_eq!(buf.pending_client_edits.len(), 1);

    // Edit 1 arrives with stale base -> CONFLICT AND drops held edit 2!
    let conflict = buf.apply_client_edit(
        &CodeEditMsg {
            tab_id: 1,
            elem_id: 1,
            generation: 1,
            edit_no: 1,
            base: 99,
            at: 0,
            removed: 0,
            data: b"x".to_vec(),
            more: false,
        },
        110,
        1024,
    );
    assert_eq!(conflict, Err(THINS_ERR_CONFLICT));
    assert!(buf.pending_client_edits.is_empty());

    // Now resend edit 1 with right base -> succeeds cleanly without stale edit 2 interfering.
    let ok = buf
        .apply_client_edit(
            &CodeEditMsg {
                tab_id: 1,
                elem_id: 1,
                generation: 1,
                edit_no: 1,
                base: 0,
                at: 5,
                removed: 0,
                data: b" world".to_vec(),
                more: false,
            },
            120,
            1024,
        )
        .unwrap();
    assert_eq!(ok, 1);
    assert_eq!(buf.text, "hello world");

    // User typing also drops any held out-of-order client edit.
    buf.apply_client_edit(
        &CodeEditMsg {
            tab_id: 1,
            elem_id: 1,
            generation: 1,
            edit_no: 3,
            base: 0,
            at: 0,
            removed: 0,
            data: b"z".to_vec(),
            more: false,
        },
        130,
        1024,
    )
    .unwrap();
    assert_eq!(buf.pending_client_edits.len(), 1);
    buf.apply_user_edit(0, 0, b">", 140, 1024).unwrap();
    assert!(buf.pending_client_edits.is_empty());
}

// ---------- Step 41 ----------

#[test]
fn test_step41_unfocused_editors_and_lists_ignore_keys() {
    let ctx = egui::Context::default();
    let mut sess = make_fill_session(&[(1, "Workspace")]);
    let tab = sess.tabs.get_mut(&1).unwrap();
    let make_elem = |elem_id: u16, kind: ElementKind| UiElement {
        elem_id,
        kind,
        flags: 0,
        layout_hint: LayoutHint::NewRow,
        val: 0,
        min_v: 0,
        max_v: 0,
        step: 1,
        has_ext_range: false,
        aux0: 0,
        aux1: 0,
        text: String::new(),
        tooltip: String::new(),
        alt_text: String::new(),
    };
    tab.elements.insert(10, make_elem(10, ElementKind::Code));
    tab.elements.insert(11, make_elem(11, ElementKind::Code));
    tab.elements.insert(12, make_elem(12, ElementKind::List));
    tab.element_order = vec![10, 11, 12];

    for eid in [10, 11] {
        let buf = sess.code_buffers.get_or_create(1, eid);
        buf.apply_load_chunk(
            &CodeLoadMsg {
                tab_id: 1,
                elem_id: eid,
                generation: 1,
                total: 3,
                offset: 0,
                data: b"abc".to_vec(),
            },
            1024,
        )
        .unwrap();
    }
    let tree = sess.lists.get_or_create(1, 12);
    tree.apply_rows(&ListRowsMsg {
        tab_id: 1,
        elem_id: 12,
        flags: 1,
        rows: vec![ListRow {
            row_id: 1,
            parent: 0,
            after: 0,
            flags: THINS_LIST_ROW_SELECTED,
            icon: 0,
            menu_no: 0,
            text: "Item 1".to_string(),
        }],
    })
    .unwrap();

    let mut dock_states = HashMap::new();
    // Initial frame with no focus.
    run_frames(&ctx, &mut sess, &mut dock_states, 0, 1, |_| egui::RawInput::default());

    // Type 'x' and press Enter with NOTHING focused -> neither editor nor list reacts.
    run_frames(&ctx, &mut sess, &mut dock_states, 10, 1, |_| {
        let mut inp = egui::RawInput::default();
        inp.events.push(egui::Event::Text("x".to_string()));
        inp.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        inp
    });
    assert_eq!(sess.code_buffers.get(1, 10).unwrap().text, "abc");
    assert_eq!(sess.code_buffers.get(1, 11).unwrap().text, "abc");
    assert!(sess.pending_item_events.is_empty());

    // Focus ONLY editor 10 via focus_requested, type 'Z' + Enter -> only editor 10 gets it.
    sess.code_buffers.get_mut(1, 10).unwrap().focus_requested = true;
    run_frames(&ctx, &mut sess, &mut dock_states, 20, 1, |_| egui::RawInput::default());
    run_frames(&ctx, &mut sess, &mut dock_states, 30, 1, |_| {
        let mut inp = egui::RawInput::default();
        inp.events.push(egui::Event::Text("Z".to_string()));
        inp.events.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        inp
    });
    assert_eq!(sess.code_buffers.get(1, 10).unwrap().text, "Z\nabc");
    assert_eq!(sess.code_buffers.get(1, 11).unwrap().text, "abc");
    assert!(sess.pending_item_events.is_empty());
}

// ---------- Step 42 ----------

#[test]
fn test_step42_dock_shares_flags_shown_tab_reconcile_and_reset() {
    let ctx = egui::Context::default();
    let mut sess = make_fill_session(&[(1, "Files"), (2, "Ed1"), (3, "Ed2"), (4, "Debug")]);
    let layout = DockLayout {
        layout_no: 1,
        nodes: vec![
            DockNode::Split {
                horizontal: true,
                share: 1000,
                child_count: 3,
            },
            DockNode::Stack {
                share: 200,
                shown_tab: 1,
                flags: 0,
                tab_ids: vec![1],
            },
            DockNode::Stack {
                share: 600,
                shown_tab: 2,
                flags: THINS_DOCK_STACK_MAIN,
                tab_ids: vec![2, 3],
            },
            DockNode::Stack {
                share: 200,
                shown_tab: 4,
                flags: 0,
                tab_ids: vec![4],
            },
        ],
    };
    sess.set_dock_layout(layout);
    let mut dock_states = HashMap::new();

    // Draw 10 unchanged frames -> 0 LAYOUT_EVT.
    run_frames(&ctx, &mut sess, &mut dock_states, 0, 10, |_| egui::RawInput::default());
    assert!(sess.pending_layout_event.is_none());

    // Read back shares, flags, shown_tab.
    let rb = dock_states.get(&1).unwrap().to_layout();
    let mut stacks: Vec<(u16, u16, u16, Vec<u16>)> = Vec::new();
    for n in &rb.nodes {
        if let DockNode::Stack {
            share,
            shown_tab,
            flags,
            tab_ids,
        } = n
        {
            stacks.push((*share, *shown_tab, *flags, tab_ids.clone()));
        }
    }
    assert_eq!(stacks.len(), 3);
    assert_eq!(stacks[0].0, 200);
    assert_eq!(stacks[1].0, 600);
    assert_eq!(stacks[1].1, 2); // shown_tab preserved (not last tab 3!)
    assert_eq!(stacks[1].2, THINS_DOCK_STACK_MAIN); // flags preserved!
    assert_eq!(stacks[2].0, 200);

    // Open a new tab 5 -> lands in main stack; remove tab 3 -> gone from dock.
    sess.tabs.insert(
        5,
        UiTab::new(5, "NewFile".to_string(), 0, TabLayoutMode::Rows, 0),
    );
    sess.tabs.remove(&3);
    run_frames(&ctx, &mut sess, &mut dock_states, 10, 1, |_| egui::RawInput::default());
    let rb2 = dock_states.get(&1).unwrap().to_layout();
    let all_tabs: Vec<u16> = rb2
        .nodes
        .iter()
        .filter_map(|n| match n {
            DockNode::Stack { tab_ids, .. } => Some(tab_ids.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(all_tabs.contains(&5), "new tab 5 must appear in dock");
    assert!(!all_tabs.contains(&3), "closed tab 3 must be removed from dock");

    // Reset Layout rebuilds the dock (even though layout_no is still 1) and
    // preserves live tabs (3 closed, 5 open -> [2, 5] in main stack).
    assert!(sess.reset_dock_layout());
    run_frames(&ctx, &mut sess, &mut dock_states, 20, 1, |_| egui::RawInput::default());
    let rb3 = dock_states.get(&1).unwrap().to_layout();
    let rb3_stacks: Vec<(u16, u16, u16, Vec<u16>)> = rb3
        .nodes
        .iter()
        .filter_map(|n| match n {
            DockNode::Stack {
                share,
                shown_tab,
                flags,
                tab_ids,
            } => Some((*share, *shown_tab, *flags, tab_ids.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        rb3_stacks,
        vec![
            (200, 1, 0, vec![1]),
            (600, 2, THINS_DOCK_STACK_MAIN, vec![2, 5]),
            (200, 4, 0, vec![4]),
        ]
    );
}

// ---------- Step 40 ----------

#[test]
fn test_step40_editor_movement_selection_delete_utf8_and_client_edit_cursor() {
    let ctx = egui::Context::default();
    let mut sess = make_fill_session(&[(1, "Ed")]);
    let tab = sess.tabs.get_mut(&1).unwrap();
    tab.elements.insert(
        10,
        UiElement {
            elem_id: 10,
            kind: ElementKind::Code,
            flags: 0,
            layout_hint: LayoutHint::FullWidth,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            has_ext_range: false,
            aux0: 0,
            aux1: 0,
            text: String::new(),
            tooltip: String::new(),
            alt_text: String::new(),
        },
    );
    tab.element_order = vec![10];

    let initial = "alpha é\n\nbeta gamma";
    {
        let buf = sess.code_buffers.get_or_create(1, 10);
        buf.apply_load_chunk(
            &CodeLoadMsg {
                tab_id: 1,
                elem_id: 10,
                generation: 1,
                total: initial.len() as u32,
                offset: 0,
                data: initial.as_bytes().to_vec(),
            },
            1024,
        )
        .unwrap();
        buf.focus_requested = true;
    }

    let mut dock_states = HashMap::new();
    let key = |k: egui::Key, modifiers: egui::Modifiers| egui::Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };

    // Focus frame.
    run_frames(&ctx, &mut sess, &mut dock_states, 0, 1, |_| egui::RawInput::default());

    // Ctrl+Text must NOT type.
    run_frames(&ctx, &mut sess, &mut dock_states, 10, 1, |_| {
        let mut inp = egui::RawInput::default();
        inp.events
            .push(egui::Event::ModifiersChanged(egui::Modifiers::CTRL));
        inp.events.push(egui::Event::Text("s".to_string()));
        inp
    });
    assert_eq!(sess.code_buffers.get(1, 10).unwrap().text, initial);

    // Move Right past "alpha é" with Shift+End to select line 0, then type "hi".
    run_frames(&ctx, &mut sess, &mut dock_states, 20, 1, |_| {
        let mut inp = egui::RawInput::default();
        inp.events
            .push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        inp.events.push(key(egui::Key::End, egui::Modifiers::SHIFT));
        inp
    });
    {
        let buf = sess.code_buffers.get(1, 10).unwrap();
        assert_eq!(buf.anchor, 0);
        assert_eq!(buf.cursor as usize, "alpha é".len());
    }
    run_frames(&ctx, &mut sess, &mut dock_states, 30, 1, |_| {
        let mut inp = egui::RawInput::default();
        inp.events.push(egui::Event::Text("hi".to_string()));
        inp
    });
    assert_eq!(sess.code_buffers.get(1, 10).unwrap().text, "hi\n\nbeta gamma");
    assert_eq!(sess.code_buffers.get(1, 10).unwrap().cursor, 2);

    // Delete forward removes '\n'.
    run_frames(&ctx, &mut sess, &mut dock_states, 40, 1, |_| {
        let mut inp = egui::RawInput::default();
        inp.events.push(key(egui::Key::Delete, egui::Modifiers::NONE));
        inp
    });
    assert_eq!(sess.code_buffers.get(1, 10).unwrap().text, "hi\nbeta gamma");

    // Client edit ABOVE cursor preserves cursor on the same character.
    {
        let buf = sess.code_buffers.get_mut(1, 10).unwrap();
        buf.cursor = buf.text.len() as u32;
        buf.anchor = buf.cursor;
        let base = buf.server_edit_no;
        buf.apply_client_edit(
            &CodeEditMsg {
                tab_id: 1,
                elem_id: 10,
                generation: 1,
                edit_no: 1,
                base,
                at: 0,
                removed: 0,
                data: b"PRE:".to_vec(),
                more: false,
            },
            50,
            1024,
        )
        .unwrap();
        assert_eq!(buf.cursor as usize, buf.text.len());
    }
}

// ---------- Step 44 ----------

#[test]
fn test_step44_style_preserved_on_single_line_edit_and_code_state_throttled() {
    let mut buf = CodeBuffer::new(1, 1);
    buf.apply_load_chunk(
        &CodeLoadMsg {
            tab_id: 1,
            elem_id: 1,
            generation: 1,
            total: 10,
            offset: 0,
            data: b"let x = 1;".to_vec(),
        },
        1024,
    )
    .unwrap();
    buf.apply_style(&CodeStyleMsg {
        tab_id: 1,
        elem_id: 1,
        generation: 1,
        edit_no: 0,
        first_line: 0,
        lines: vec![vec![
            thinsrv::ui::code_editor::StyleRun {
                start: 0,
                len: 3,
                style: 1,
            },
            thinsrv::ui::code_editor::StyleRun {
                start: 8,
                len: 1,
                style: 3,
            },
        ]],
    })
    .unwrap();

    // Typing inside "let" keeps style run instead of wiping line styles.
    buf.apply_user_edit(4, 0, b"a", 10, 1024).unwrap();
    assert_eq!(buf.style_lines[0].len(), 2);
    assert_eq!(buf.style_lines[0][0].start, 0);
    assert_eq!(buf.style_lines[0][1].start, 9); // shifted right by 1!

    // CODE_STATE emits once initially, then 0 times when untouched across 100 checks.
    assert!(buf.take_state_if_due(0, 20).is_some());
    let mut extra = 0;
    for t in 1..=100 {
        if buf.take_state_if_due(t * 200, 20).is_some() {
            extra += 1;
        }
    }
    assert_eq!(extra, 0);
}

// ---------- Step 47 ----------

fn collect_text_positions(out: &egui::FullOutput, needles: &[&str]) -> Vec<(String, egui::Rect)> {
    let mut found = Vec::new();
    for clipped in &out.shapes {
        if let egui::epaint::Shape::Text(ts) = &clipped.shape {
            let s = ts.galley.text();
            for &n in needles {
                if s == n {
                    let glyph_x = ts.pos.x
                        + ts.galley
                            .pos_from_cursor(egui::text::CCursor::new(0))
                            .left();
                    let rect = egui::Rect::from_min_max(
                        egui::pos2(glyph_x, ts.pos.y),
                        egui::pos2(ts.pos.x + ts.galley.size().x, ts.pos.y + ts.galley.size().y),
                    );
                    found.push((n.to_string(), rect));
                }
            }
        }
    }
    found
}

#[test]
fn test_step47_rows_cols_and_group_positions() {
    // 1. NEW_ROW, AUTO, AUTO share the same y and have strictly increasing x.
    let ctx = egui::Context::default();
    let mut sess = make_fill_session(&[(1, "T")]);
    {
        let tab = sess.tabs.get_mut(&1).unwrap();
        tab.layout_mode = TabLayoutMode::Auto;
        let lbl = |id: u16, hint: LayoutHint, text: &str| UiElement {
            elem_id: id,
            kind: ElementKind::Label,
            flags: 0,
            layout_hint: hint,
            val: 0,
            min_v: 0,
            max_v: 0,
            step: 1,
            has_ext_range: false,
            aux0: 0,
            aux1: 0,
            text: text.to_string(),
            tooltip: String::new(),
            alt_text: String::new(),
        };
        tab.elements.insert(1, lbl(1, LayoutHint::NewRow, "R1"));
        tab.elements.insert(2, lbl(2, LayoutHint::Auto, "R2"));
        tab.elements.insert(3, lbl(3, LayoutHint::Auto, "R3"));
        tab.element_order = vec![1, 2, 3];
    }
    let mut dock_states = HashMap::new();
    let mut open = false;
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        },
        |root_ui| {
            egui::CentralPanel::default().show(root_ui, |ui| {
                render_session_in_ui(ui, &mut sess, &mut dock_states, false, &mut open, 0, false);
            });
        },
    );
    out.textures_delta.clear();
    let pos = collect_text_positions(&out, &["R1", "R2", "R3"]);
    assert_eq!(pos.len(), 3, "expected R1, R2, R3 painted: {pos:?}");
    assert!((pos[0].1.top() - pos[1].1.top()).abs() < 2.0, "R1/R2 y mismatch: {pos:?}");
    assert!((pos[1].1.top() - pos[2].1.top()).abs() < 2.0, "R2/R3 y mismatch: {pos:?}");
    assert!(pos[0].1.left() < pos[1].1.left() && pos[1].1.left() < pos[2].1.left(), "x not growing: {pos:?}");

    // 2. COLS=2 with 4 labels -> 2 distinct x values and 2 distinct y values.
    let ctx2 = egui::Context::default();
    let mut sess2 = make_fill_session(&[(1, "C")]);
    {
        let tab = sess2.tabs.get_mut(&1).unwrap();
        tab.layout_mode = TabLayoutMode::Cols;
        tab.layout_arg0 = 2;
        for (i, name) in ["C1", "C2", "C3", "C4"].iter().enumerate() {
            let id = (i + 1) as u16;
            tab.elements.insert(
                id,
                UiElement {
                    elem_id: id,
                    kind: ElementKind::Label,
                    flags: 0,
                    layout_hint: LayoutHint::Auto,
                    val: 0,
                    min_v: 0,
                    max_v: 0,
                    step: 1,
                    has_ext_range: false,
                    aux0: 0,
                    aux1: 0,
                    text: name.to_string(),
                    tooltip: String::new(),
                    alt_text: String::new(),
                },
            );
            tab.element_order.push(id);
        }
    }
    let mut out2 = ctx2.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        },
        |root_ui| {
            egui::CentralPanel::default().show(root_ui, |ui| {
                render_session_in_ui(ui, &mut sess2, &mut dock_states, false, &mut open, 0, false);
            });
        },
    );
    out2.textures_delta.clear();
    let cpos = collect_text_positions(&out2, &["C1", "C2", "C3", "C4"]);
    assert_eq!(cpos.len(), 4, "expected C1..C4 painted: {cpos:?}");
    assert!((cpos[0].1.left() - cpos[2].1.left()).abs() < 2.0, "col 0 x mismatch: {cpos:?}");
    assert!((cpos[1].1.left() - cpos[3].1.left()).abs() < 2.0, "col 1 x mismatch: {cpos:?}");
    assert!(cpos[0].1.left() < cpos[1].1.left(), "col 0 should be left of col 1: {cpos:?}");
    assert!(cpos[0].1.top() < cpos[2].1.top(), "row 0 should be above row 1: {cpos:?}");
}

// ---------- Step 45 ----------

#[test]
fn test_step45_git_write_offset_idempotent_run_log_and_show() {
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};
    use thinsrv::git::{ClientGitGrant, GitJobManager};

    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("thinsrv_step45_{nanos}"));
    let repo = root.join("proj");
    std::fs::create_dir_all(&repo).unwrap();
    let git_cmd = |args: &[&str]| {
        let ok = Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap().success();
        assert!(ok);
    };
    git_cmd(&["init"]);
    git_cmd(&["config", "user.email", "t@t.local"]);
    git_cmd(&["config", "user.name", "Tester"]);
    std::fs::write(repo.join("a.txt"), b"hello-file\n").unwrap();
    git_cmd(&["add", "a.txt"]);
    git_cmd(&["commit", "-m", "first commit"]);

    let ip = Ipv4Addr::new(127, 0, 0, 1);
    let mut mgr = GitJobManager::new();
    mgr.register_grant(
        ip,
        "proj".to_string(),
        ClientGitGrant {
            project_dir: repo.clone(),
            allow_read: true,
            allow_commit: true,
            allow_remote: false,
        },
    );

    // Out-of-order GIT_WRITE via write_at for SHOW: "HEAD\0a.txt"
    let show_id = mgr.open(ip, 1, "proj", THINS_GIT_OP_SHOW, 0).unwrap();
    mgr.write_at(1, show_id, 5, b"a.txt").unwrap();
    mgr.write_at(1, show_id, 0, b"HEAD\0").unwrap();
    // Repeated GIT_RUN is idempotent (Ok, not CONFLICT).
    mgr.run(1, show_id).unwrap();
    mgr.run(1, show_id).unwrap();

    let mut out = None;
    for _ in 0..400 {
        let r = mgr.read(1, show_id, 0, 960).unwrap();
        if r.state != THINS_GIT_STATE_RUNNING {
            out = Some(r);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let show_res = out.unwrap();
    assert_eq!(show_res.exit_code, 0);
    assert_eq!(show_res.data, b"hello-file\n");
    mgr.close(1, show_id).unwrap();

    // LOG returns NUL-separated hash\0author\0time\0subject\0.
    let log_id = mgr.open(ip, 1, "proj", THINS_GIT_OP_LOG, 0).unwrap();
    mgr.write_at(1, log_id, 0, b"1").unwrap();
    mgr.run(1, log_id).unwrap();
    let mut log_out = None;
    for _ in 0..400 {
        let r = mgr.read(1, log_id, 0, 960).unwrap();
        if r.state != THINS_GIT_STATE_RUNNING {
            log_out = Some(r);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let log_res = log_out.unwrap();
    assert_eq!(log_res.exit_code, 0);
    let fields: Vec<&[u8]> = log_res.data.split(|&b| b == 0).filter(|s| !s.is_empty()).collect();
    assert_eq!(fields.len(), 4, "expected 4 NUL-separated fields, got {:?}", fields);
    assert_eq!(fields[1], b"Tester");
    assert_eq!(fields[3], b"first commit");
    mgr.close(1, log_id).unwrap();

    let _ = std::fs::remove_dir_all(&root);
}
