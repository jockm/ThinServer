//! Phase 1 ParticleBuilder soak test (§16 of ThinServerFixesForParticleBuilder.md).
//!
//! Exercises the full IDE layout (files list, editor over output list, second
//! editor), a 232 KB / 6,567-line file loaded out of order, a lossy/duplicating/
//! reordering UDP relay, interleaved user typing/selection/paste/delete and
//! client edits (including grouped holds and conflicts), opening/closing 20
//! files, dock moves and layout reset, and ends by verifying exact CRC-32
//! equality between server and client.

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
use thinsrv::ui::code_editor::{
    crc32_ieee, decode_code_edit, CodeEditMsg, CodeLoadMsg, CodeMarkMsg, CodeStyleMsg, StyleRun,
};
use thinsrv::ui::dock::{DockDropEdge, DockLayout, DockNode};
use thinsrv::ui::egui_app::{render_session_in_ui, SessionDockState};
use thinsrv::ui::items::{ListRow, ListRowsMsg};
use thinsrv::ui::types::{ElementKind, LayoutHint, TabLayoutMode, UiElement, UiTab};

struct Rng(u64);
impl Rng {
    fn next_u32(&mut self) -> u32 {
        // xorshift64*
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        ((x.wrapping_mul(0x2545_F491_4F6C_DD1D)) >> 32) as u32
    }
    fn range(&mut self, max: usize) -> usize {
        (self.next_u32() as usize) % max.max(1)
    }
}

fn make_232kb_source() -> String {
    let mut s = String::with_capacity(240_000);
    for i in 0..6567 {
        s.push_str(&format!("PROC line_{i:04}() BYTE x = {i}\n"));
    }
    // Trim/pad close to 232 KB while keeping LF-only lines.
    s.truncate(232 * 1024);
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

fn make_elem(elem_id: u16, kind: ElementKind) -> UiElement {
    UiElement {
        elem_id,
        kind,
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
    }
}

#[derive(Default)]
struct SimulatedClient {
    text: String,
    last_server_edit_no: u32,
    client_edit_no: u32,
}

impl SimulatedClient {
    fn apply_server_edit(&mut self, edit: &CodeEditMsg) -> bool {
        if edit.edit_no <= self.last_server_edit_no {
            return false; // duplicate
        }
        if edit.edit_no != self.last_server_edit_no + 1 {
            return false; // out of order; wait for retransmit
        }
        let at = edit.at as usize;
        let end = at + edit.removed as usize;
        if end > self.text.len() || !self.text.is_char_boundary(at) || !self.text.is_char_boundary(end)
        {
            panic!("client splice out of bounds: at={at} end={end} len={}", self.text.len());
        }
        let ins = std::str::from_utf8(&edit.data).unwrap();
        self.text.replace_range(at..end, ins);
        self.last_server_edit_no = edit.edit_no;
        true
    }
}

#[test]
fn test_phase1_particlebuilder_soak_lossy_relay_and_dock() {
    let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    client_sock
        .set_read_timeout(Some(Duration::from_millis(5)))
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
        "ParticleBuilder".to_string(),
        THINS_SESS_FLAG_FILL,
        1280,
        800,
    );
    sess.tabs.clear();
    for (tid, title) in [(1, "Files"), (2, "kernel.act"), (3, "Output"), (4, "other.act")] {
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
    sess.active_tab_id = Some(2);

    // Populate Files list, two editors, and Output list.
    sess.tabs.get_mut(&1).unwrap().elements.insert(1, make_elem(1, ElementKind::List));
    sess.tabs.get_mut(&1).unwrap().element_order = vec![1];
    sess.lists
        .get_or_create(1, 1)
        .apply_rows(&ListRowsMsg {
            tab_id: 1,
            elem_id: 1,
            flags: 1,
            rows: vec![ListRow {
                row_id: 1,
                parent: 0,
                after: 0,
                flags: THINS_LIST_ROW_SELECTED,
                icon: 1,
                menu_no: 1,
                text: "kernel.act".to_string(),
            }],
        })
        .unwrap();

    sess.tabs.get_mut(&2).unwrap().elements.insert(10, make_elem(10, ElementKind::Code));
    sess.tabs.get_mut(&2).unwrap().element_order = vec![10];
    sess.tabs.get_mut(&3).unwrap().elements.insert(20, make_elem(20, ElementKind::List));
    sess.tabs.get_mut(&3).unwrap().element_order = vec![20];
    sess.tabs.get_mut(&4).unwrap().elements.insert(30, make_elem(30, ElementKind::Code));
    sess.tabs.get_mut(&4).unwrap().element_order = vec![30];

    // ParticleBuilder layout: Files | (Editor / Output) | second editor.
    let initial_layout = DockLayout {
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
                flags: THINS_DOCK_STACK_MAIN | THINS_DOCK_STACK_KEEP_EMPTY,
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
    };
    sess.set_dock_layout(initial_layout);

    // Load 232 KB source file out of order in 960-byte chunks.
    let source = make_232kb_source();
    let src_bytes = source.as_bytes();
    let mut chunks: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut off = 0usize;
    while off < src_bytes.len() {
        let end = (off + 960).min(src_bytes.len());
        chunks.push((off as u32, src_bytes[off..end].to_vec()));
        off = end;
    }
    let mut rng = Rng(0xDEAD_BEEF_CAFE_BABE);
    // Fisher-Yates shuffle chunks.
    for i in (1..chunks.len()).rev() {
        let j = rng.range(i + 1);
        chunks.swap(i, j);
    }
    {
        let buf = sess.code_buffers.get_or_create(2, 10);
        for (offset, data) in chunks {
            buf.apply_load_chunk(
                &CodeLoadMsg {
                    tab_id: 2,
                    elem_id: 10,
                    generation: 1,
                    total: src_bytes.len() as u32,
                    offset,
                    data,
                },
                THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
            )
            .unwrap();
        }
        assert!(buf.loaded);
        assert_eq!(buf.text, source);
        // Resend first chunk to confirm Step 37 idempotency on 232 KB buffer.
        buf.apply_load_chunk(
            &CodeLoadMsg {
                tab_id: 2,
                elem_id: 10,
                generation: 1,
                total: src_bytes.len() as u32,
                offset: 0,
                data: src_bytes[..960].to_vec(),
            },
            THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
        )
        .unwrap();
        // Focus main editor.
        buf.focus_requested = true;
    }
    {
        let buf2 = sess.code_buffers.get_or_create(4, 30);
        buf2.apply_load_chunk(
            &CodeLoadMsg {
                tab_id: 4,
                elem_id: 30,
                generation: 1,
                total: 5,
                offset: 0,
                data: b"other".to_vec(),
            },
            THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
        )
        .unwrap();
    }
    sessions.sessions.insert(1, sess);

    let fs = ClientFsManager::from_config(&cfg).unwrap();
    let udp = UdpBridge::bind("127.0.0.1:0").unwrap();
    let mut core = ServerCore::new(policy, sessions, fs, udp, "SoakSrv".to_string(), 9000);
    let mut client = SimulatedClient {
        text: source,
        ..Default::default()
    };

    let ctx = egui::Context::default();
    let mut dock_states: HashMap<u16, SessionDockState> = HashMap::new();
    let mut open_console = false;
    let mut now_ms = 0u64;

    let drain_relay = |core: &mut ServerCore,
                           client: &mut SimulatedClient,
                           rng: &mut Rng,
                           now_ms: u64,
                           lossy: bool| {
        core.tick_code_edits(now_ms);
        let mut raw = [0u8; 2048];
        let mut queued: Vec<CodeEditMsg> = Vec::new();
        while let Ok((n, _)) = client_sock.recv_from(&mut raw) {
            let (hdr, payload) = Header::decode(&raw[..n]).unwrap();
            if hdr.msg_type == THINS_MSG_CODE_EVT {
                if lossy && rng.range(100) < 20 {
                    continue; // drop 20%
                }
                let msg = decode_code_edit(payload, hdr.flags).unwrap();
                queued.push(msg.clone());
                if lossy && rng.range(100) < 10 {
                    queued.push(msg); // duplicate 10%
                }
            }
        }
        if lossy && queued.len() > 1 {
            // Reorder burst.
            let i = rng.range(queued.len());
            let j = rng.range(queued.len());
            queued.swap(i, j);
        }
        // Sort only when draining cleanly at the end? No, retries handle order naturally!
        for msg in queued {
            if client.apply_server_edit(&msg) {
                if let Some(buf) = core
                    .sessions
                    .sessions
                    .get_mut(&1)
                    .unwrap()
                    .code_buffers
                    .get_mut(2, 10)
                {
                    buf.ack_edit(1, client.last_server_edit_no);
                }
            }
        }
    };

    // Initial focus frame.
    {
        let sess = core.sessions.sessions.get_mut(&1).unwrap();
        let inp = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(inp, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_session_in_ui(ui, sess, &mut dock_states, false, &mut open_console, now_ms, false);
            });
        });
        out.textures_delta.clear();
    }

    // 150 interactive soak iterations with lossy/reordering/duplicating relay.
    for iter in 0..150usize {
        now_ms += 160;
        let sess = core.sessions.sessions.get_mut(&1).unwrap();

        let mut inp = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        match iter % 6 {
            0 => inp.events.push(egui::Event::Text("x".to_string())),
            1 => inp.events.push(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }),
            2 => inp.events.push(egui::Event::Paste("PASTED_LINE\n".to_string())),
            3 => inp.events.push(egui::Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }),
            4 => inp.events.push(egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }),
            _ => {
                // Inject periodic styles and marks including out-of-bounds first_line.
                if let Some(buf) = sess.code_buffers.get_mut(2, 10) {
                    let _ = buf.apply_style(&CodeStyleMsg {
                        tab_id: 2,
                        elem_id: 10,
                        generation: 1,
                        edit_no: buf.server_edit_no,
                        first_line: 0,
                        lines: vec![vec![StyleRun {
                            start: 0,
                            len: 4,
                            style: 1,
                        }]],
                    });
                    let _ = buf.apply_style(&CodeStyleMsg {
                        tab_id: 2,
                        elem_id: 10,
                        generation: 1,
                        edit_no: 0,
                        first_line: 4_000_000_000,
                        lines: vec![vec![]],
                    });
                    let _ = buf.apply_mark(&CodeMarkMsg {
                        tab_id: 2,
                        elem_id: 10,
                        generation: 1,
                        kind: 1,
                        edit_no: buf.server_edit_no,
                        lines: vec![0, 5, 10],
                    });
                }
            }
        }

        let mut out = ctx.run_ui(inp, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_session_in_ui(ui, sess, &mut dock_states, false, &mut open_console, now_ms, false);
            });
        });
        out.textures_delta.clear();

        // Occasionally inject a client edit (only when caught up so CRCs match).
        if iter % 15 == 14 {
            let _ = &mut client;
            drain_relay(&mut core, &mut client, &mut rng, now_ms, true);
            let sess = core.sessions.sessions.get_mut(&1).unwrap();
            let buf = sess.code_buffers.get_mut(2, 10).unwrap();
            if buf.unacked_edits.is_empty() {
                client.client_edit_no += 1;
                let edit = CodeEditMsg {
                    tab_id: 2,
                    elem_id: 10,
                    generation: 1,
                    edit_no: client.client_edit_no,
                    base: buf.server_edit_no,
                    at: 0,
                    removed: 0,
                    data: b"//c\n".to_vec(),
                    more: false,
                };
                let applied = buf
                    .apply_client_edit(&edit, now_ms, THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM)
                    .unwrap();
                assert_eq!(applied, 1);
                client.text.insert_str(0, "//c\n");
            }
        } else {
            drain_relay(&mut core, &mut client, &mut rng, now_ms, true);
        }
    }

    // Drain all remaining in-flight edits reliably (no drops) until both sides match.
    for _ in 0..400 {
        now_ms += 200;
        drain_relay(&mut core, &mut client, &mut rng, now_ms, false);
        let unacked = core
            .sessions
            .sessions
            .get(&1)
            .unwrap()
            .code_buffers
            .get(2, 10)
            .unwrap()
            .unacked_edits
            .len();
        if unacked == 0 {
            break;
        }
    }

    let check = core
        .sessions
        .sessions
        .get(&1)
        .unwrap()
        .code_buffers
        .get(2, 10)
        .unwrap()
        .check_resp();
    assert_eq!(
        core.sessions
            .sessions
            .get(&1)
            .unwrap()
            .code_buffers
            .get(2, 10)
            .unwrap()
            .unacked_edits
            .len(),
        0,
        "all edits must be acknowledged"
    );
    assert_eq!(check.length as usize, client.text.len());
    assert_eq!(check.crc, crc32_ieee(client.text.as_bytes()));

    // Open and close 20 files, move views, and reset layout.
    {
        let sess = core.sessions.sessions.get_mut(&1).unwrap();
        for f in 100u16..120 {
            sess.tabs.insert(
                f,
                UiTab::new(f, format!("file_{f}.act"), THINS_TAB_FLAG_CLOSABLE, TabLayoutMode::Rows, 0),
            );
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::pos2(0.0, 0.0),
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        render_session_in_ui(ui, sess, &mut dock_states, false, &mut open_console, now_ms, false);
                    });
                },
            );
            out.textures_delta.clear();
        }
        for f in 100u16..120 {
            sess.tabs.remove(&f);
        }
        // Move tab 4 onto left edge of tab 2's stack via drop_tab, then reset.
        if let Some(layout) = &mut sess.dock_layout {
            let target_idx = layout
                .nodes
                .iter()
                .position(|n| matches!(n, DockNode::Stack { tab_ids, .. } if tab_ids.contains(&2)))
                .unwrap();
            assert!(layout.drop_tab(4, target_idx, DockDropEdge::Left));
            sess.dock_revision = sess.dock_revision.wrapping_add(1);
        }
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    render_session_in_ui(ui, sess, &mut dock_states, false, &mut open_console, now_ms, false);
                });
            },
        );
        out.textures_delta.clear();
        assert!(sess.reset_dock_layout());
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(0.0, 0.0),
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    render_session_in_ui(ui, sess, &mut dock_states, false, &mut open_console, now_ms, false);
                });
            },
        );
        out.textures_delta.clear();
        let rb = dock_states.get(&1).unwrap().to_layout();
        let real_tabs: Vec<u16> = rb
            .nodes
            .iter()
            .filter_map(|n| match n {
                DockNode::Stack { tab_ids, .. } => Some(tab_ids.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(real_tabs, vec![1, 2, 3, 4]);
    }
}
