//! A scripted hour of typing in the code editor, over a network that loses datagrams.
//!
//! The person (keys and pastes through ThinServer's window) and the client both edit
//! a file the size of ParticleMan's kernel.act, at the same time. One datagram in five
//! is lost in each direction, some arrive twice, and they arrive in any order. At the
//! end, both copies of the text must be the same. Needs no screen.
//!
//! `cargo test` does five minutes. The whole hour (use --release, or it takes long):
//!
//!     PB_MINUTES=60 cargo test --release --test particlebuilder_typing -- --nocapture
use eframe::egui;
use egui::{Event, Key, Modifiers, Pos2, Rect};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use thinsrv::config::ServerConfig;
use thinsrv::core::server::ServerCore;
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::udp::{InboundDatagram, UdpBridge};
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::Header;
use thinsrv::proto::constants::*;
use thinsrv::state::session::{SessionState, SessionStore};
use thinsrv::ui::{code_editor::*, egui_app::render_session_in_ui, types::*};

const STEP_MS: u64 = 10;
const LOST_ONE_IN: usize = 5;

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

/// A place in `text` at or before a random one, that isn't inside a letter.
fn place(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The client's side: its own copy of the text, and at most one edit on its way.
struct Client {
    text: String,
    server_no: u32, // the last of ThinServer's edits in `text`
    own_no: u32,    // the last of its own
    seq: u16,
    pending: Option<(CodeEditMsg, u16, Option<u64>)>, // edit, sequence number, last sent
    group_left: usize,
    accepted: usize,
    refused: usize,
    checked: Option<(u32, u32, usize, u32)>, // edit numbers, length, CRC
}

impl Client {
    fn next_seq(&mut self) -> u16 {
        self.seq = self.seq % 65535 + 1;
        self.seq
    }
    fn apply(&mut self, e: &CodeEditMsg) {
        let range = e.at as usize..(e.at + e.removed) as usize;
        self.text
            .replace_range(range, std::str::from_utf8(&e.data).unwrap());
    }
    fn accept(&mut self) {
        let (e, _, _) = self.pending.take().unwrap();
        self.apply(&e);
        self.own_no = e.edit_no;
        self.accepted += 1;
    }
    /// A new edit of its own, now and then in a group.
    fn edit(&mut self, r: &mut Random) {
        if self.group_left == 0 {
            self.group_left = 1 + r.below(3);
        }
        self.group_left -= 1;
        let at = place(&self.text, r.below(self.text.len()));
        let end = place(&self.text, at + r.below(6)).max(at);
        let edit = CodeEditMsg {
            tab_id: 1,
            elem_id: 1,
            generation: 1,
            edit_no: self.own_no + 1,
            base: self.server_no,
            at: at as u32,
            removed: (end - at) as u32,
            data: format!("<{}>", self.own_no).into_bytes(),
            more: self.group_left > 0,
        };
        let seq = self.next_seq();
        self.pending = Some((edit, seq, None));
    }
    fn packet(&self, msg_type: u8, flags: u16, seq: u16, payload: &[u8]) -> Vec<u8> {
        let payload_len = payload.len() as u16;
        Header {
            version: THINS_PROTO_VER,
            msg_type,
            flags,
            session_id: 1,
            seq,
            payload_len,
            status: 0,
        }
        .encode(payload)
        .unwrap()
    }
    /// Its edit, when it is due.
    fn due(&mut self, now: u64) -> Option<Vec<u8>> {
        let (e, seq, sent) = self.pending.as_mut()?;
        if sent.is_some_and(|t| now - t < 150) {
            return None;
        }
        *sent = Some(now);
        let flags = THINS_FLAG_ACK_REQ | if e.more { THINS_FLAG_MORE } else { 0 };
        let (payload, seq) = (encode_code_edit(e).unwrap(), *seq);
        Some(self.packet(THINS_MSG_CODE_EDIT, flags, seq, &payload))
    }
    /// A datagram from ThinServer. Gives the answer to it, if it needs one.
    fn receive(&mut self, raw: &[u8]) -> Option<Vec<u8>> {
        let (h, p) = Header::decode(raw).unwrap();
        let answers_ours = self.pending.as_ref().is_some_and(|x| x.1 == h.seq);
        match h.msg_type {
            THINS_MSG_CODE_EVT => {
                let e = decode_code_edit(p, h.flags).unwrap();
                if e.edit_no == self.server_no + 1 {
                    if e.base > self.own_no {
                        self.accept(); // the ACK for it was lost, or is late
                    }
                    self.apply(&e);
                    self.server_no = e.edit_no;
                }
                let mut ack: Vec<u8> = [1u16, 1, 1, 0]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect();
                ack.extend(self.server_no.to_le_bytes());
                let seq = self.next_seq();
                return Some(self.packet(THINS_MSG_CODE_ACK, 0, seq, &ack));
            }
            THINS_MSG_ACK if answers_ours => self.accept(),
            THINS_MSG_ERROR if answers_ours => {
                assert_eq!(
                    h.status, THINS_ERR_CONFLICT,
                    "the client's edit was refused for another reason"
                );
                self.pending = None;
                self.group_left = 0;
                self.refused += 1;
            }
            THINS_MSG_CODE_CHECK_RESP => {
                let v = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
                self.checked = Some((v(8), v(12), v(16) as usize, v(20)));
            }
            _ => {}
        }
        None
    }
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |mut c, &b| {
        c ^= b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
        c
    })
}

/// One session with one editor, that has the keyboard.
fn session(port: u16, text: &str) -> SessionState {
    let mut s = SessionState::new(
        1,
        Ipv4Addr::LOCALHOST,
        port,
        "typing".into(),
        THINS_SESS_FLAG_FILL,
        0,
        0,
    );
    s.tabs.clear();
    let mut tab = UiTab::new(1, "kernel.act".into(), 0, TabLayoutMode::Rows, 0);
    let editor = UiElement {
        elem_id: 1,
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
    };
    tab.elements.insert(1, editor);
    tab.element_order = vec![1];
    s.tabs.insert(1, tab);
    s.active_tab_id = Some(1);
    let load = CodeLoadMsg {
        tab_id: 1,
        elem_id: 1,
        generation: 1,
        total: text.len() as u32,
        offset: 0,
        data: text.into(),
    };
    let buf = s.code_buffers.get_or_create(1, 1);
    buf.apply_load_chunk(&load, 1 << 20).unwrap();
    buf.focus_requested = true;
    s
}

fn some_keys(r: &mut Random) -> (Vec<Event>, Modifiers, usize) {
    let press = |key, modifiers| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let plain = Modifiers::NONE;
    match r.below(9) {
        0..=2 => (
            vec![Event::Text(["a", "\u{e9}", "\u{4e2d}"][r.below(3)].into())],
            plain,
            1,
        ),
        3 => (vec![press(Key::Enter, plain)], plain, 1),
        4 => (vec![press(Key::Backspace, plain)], plain, 1),
        5 => {
            let m = if r.one_in(2) { Modifiers::SHIFT } else { plain };
            let key = [
                Key::ArrowUp,
                Key::ArrowDown,
                Key::ArrowLeft,
                Key::ArrowRight,
            ][r.below(4)];
            (vec![press(key, m)], m, 0)
        }
        6 if r.one_in(200) => (
            vec![Event::Paste("pasted \u{4e2d}\r\n".repeat(200))],
            plain,
            1,
        ),
        _ => (vec![], plain, 0),
    }
}

#[test]
fn both_copies_are_the_same_after_typing_with_lost_messages() {
    let minutes: u64 = std::env::var("PB_MINUTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    let mut r = Random(0x9E37_79B9_7F4A_7C15);
    let text: String = (0..6600)
        .map(|i| format!("    u32 value{i} = {i}; // line {i} \u{e9}\n"))
        .collect();

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.set_nonblocking(true).unwrap();
    let SocketAddr::V4(me) = socket.local_addr().unwrap() else {
        unreachable!()
    };
    let policy = PolicyConfig {
        enforce_allowlist: false,
        ..Default::default()
    };
    let mut core = ServerCore::new(
        PolicyGuard::new(policy),
        SessionStore::new(),
        ClientFsManager::from_config(&ServerConfig::default()).unwrap(),
        UdpBridge::bind("127.0.0.1:0").unwrap(),
        "typing".into(),
        9,
    );
    core.policy
        .open_or_claim_session(Ipv4Addr::LOCALHOST, me.port(), 1, 0, 0)
        .unwrap();
    core.sessions.sessions.insert(1, session(me.port(), &text));
    let mut client = Client {
        text,
        server_no: 0,
        own_no: 0,
        seq: 0,
        pending: None,
        group_left: 0,
        accepted: 0,
        refused: 0,
        checked: None,
    };

    let ctx = egui::Context::default();
    let mut docks = HashMap::new();
    let mut on_the_way: Vec<(u64, bool, Vec<u8>)> = Vec::new(); // when, to the client, what
    let mut keys = 0;
    let mut thinking = false;
    let end = 1000 + minutes * 60_000;
    let mut now = 1000;
    loop {
        now += STEP_MS;
        let typing = now < end;
        assert!(now < end + 120_000, "it never comes to rest");

        // A frame of the window, 20 times a second
        if now % 50 == 0 {
            // A person types for a few seconds, and then thinks for a few
            if r.one_in(if thinking { 60 } else { 100 }) {
                thinking = !thinking;
            }
            // The first frames give the editor the keyboard
            let (events, _modifiers, n) = if typing && !thinking && now > 1200 {
                some_keys(&mut r)
            } else {
                (vec![], Modifiers::NONE, 0)
            };
            keys += n;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1200., 800.))),
                time: Some(now as f64 / 1000.0),
                events,
                ..Default::default()
            };
            let s = core.sessions.sessions.get_mut(&1).unwrap();
            let mut out = ctx.run_ui(input, |root_ui| {
                egui::CentralPanel::default().show(root_ui, |ui| {
                    render_session_in_ui(ui, s, &mut docks, false, &mut false, now, true);
                });
            });
            out.textures_delta.clear();
            s.pending_code_events.clear();
            s.pending_code_states.clear();
        }
        core.tick_code_edits(now);

        // The network: lost, twice, late
        let mut send = |to_client: bool, raw: Vec<u8>, r: &mut Random| {
            let copies = if r.one_in(LOST_ONE_IN) {
                0
            } else if r.one_in(10) {
                2
            } else {
                1
            };
            for _ in 0..copies {
                on_the_way.push((now + r.below(6) as u64 * 20, to_client, raw.clone()));
            }
        };
        let mut raw = [0u8; 2048];
        while let Ok((n, _)) = socket.recv_from(&mut raw) {
            send(true, raw[..n].to_vec(), &mut r);
        }
        if client.pending.is_none() && (client.group_left > 0 || typing && r.one_in(40)) {
            client.edit(&mut r);
        }
        if let Some(raw) = client.due(now) {
            send(false, raw, &mut r);
        }
        let (due, later): (Vec<_>, Vec<_>) = on_the_way.into_iter().partition(|x| x.0 <= now);
        on_the_way = later;
        for (_, to_client, raw) in due {
            if !to_client {
                core.handle_inbound(&InboundDatagram {
                    src: SocketAddrV4::new(Ipv4Addr::LOCALHOST, me.port()),
                    raw,
                });
            } else if let Some(answer) = client.receive(&raw) {
                if !r.one_in(LOST_ONE_IN) {
                    on_the_way.push((now + 10, false, answer));
                }
            }
        }

        if !typing && client.pending.is_none() && on_the_way.is_empty() {
            let buf = core
                .sessions
                .sessions
                .get_mut(&1)
                .unwrap()
                .code_buffers
                .get_mut(1, 1)
                .unwrap();
            if buf.unacked_edits.is_empty() {
                break;
            }
        }
    }

    // The same text, and ThinServer's own checksum says so too
    let server = core
        .sessions
        .sessions
        .get_mut(&1)
        .unwrap()
        .code_buffers
        .get_mut(1, 1)
        .unwrap()
        .text
        .clone();
    let seq = client.next_seq();
    let ask = client.packet(THINS_MSG_CODE_CHECK, 0, seq, &[1, 0, 1, 0]);
    core.handle_inbound(&InboundDatagram { src: me, raw: ask });
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut raw = [0u8; 2048];
    while let Ok((n, _)) = socket.recv_from(&mut raw) {
        client.receive(&raw[..n]);
    }
    println!(
        "{minutes} minutes: {keys} keys, {} edits from the window, {} from the client, {} refused, {} bytes",
        client.server_no, client.accepted, client.refused, server.len()
    );
    assert!(server == client.text, "the two copies are different");
    let want = (
        client.server_no,
        client.own_no,
        client.text.len(),
        crc32(client.text.as_bytes()),
    );
    assert_eq!(client.checked, Some(want), "CODE_CHECK");
    // A Backspace at the start of the text does nothing, so allow for a few
    assert!(
        client.server_no as usize + keys / 100 >= keys,
        "keys were lost on the way to the text"
    );
    assert!(
        client.accepted > 20 && client.refused > 0,
        "too little happened"
    );
}
