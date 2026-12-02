use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Instant;

use thinsrv::core::router::PacketRouter;
use thinsrv::fs::sandbox::FsSandbox;
use thinsrv::net::udp::UdpBridge;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::nuklear_host::{NuklearBackend, NuklearHost};
use thinsrv::ui::types::{LayoutHint, TabLayoutMode};

/// Stub/placeholder backend until you plug in your macOS/SDL/GL or Metal Nuklear bindings.
struct HeadlessNuklearBackend;

impl NuklearBackend for HeadlessNuklearBackend {
    fn begin_window(
        &mut self,
        _session_id: u16,
        _title: &str,
        _width_hint: u16,
        _height_hint: u16,
    ) -> bool {
        true
    }
    fn end_window(&mut self) {}
    fn tab_button(&mut self, _tab_id: u16, _title: &str, _is_active: bool) -> bool {
        false
    }
    fn begin_layout_row(&mut self, _mode: TabLayoutMode, _arg0: u16, _hint: LayoutHint) {}
    fn end_layout_row(&mut self) {}
    fn draw_label(&mut self, _text: &str, _disabled: bool) {}
    fn draw_button(&mut self, _elem_id: u16, _text: &str, _disabled: bool) -> bool {
        false
    }
    fn draw_toggle(
        &mut self,
        _elem_id: u16,
        _text: &str,
        _active: bool,
        _disabled: bool,
    ) -> Option<bool> {
        None
    }
    fn draw_choice(
        &mut self,
        _elem_id: u16,
        _text: &str,
        _selected: bool,
        _disabled: bool,
    ) -> Option<bool> {
        None
    }
    fn draw_gauge(&mut self, _text: &str, _val: u32, _min_v: u32, _max_v: u32) {}
    fn draw_slider(
        &mut self,
        _elem_id: u16,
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
        _elem_id: u16,
        _text: &mut String,
        _max_len: u16,
        _disabled: bool,
    ) -> (bool, bool) {
        (false, false)
    }
    fn draw_divider(&mut self) {}
    fn draw_group_begin(&mut self, _title: &str, _cols_or_arg: u16) {}
    fn draw_group_end(&mut self) {}
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start_instant = Instant::now();
    let bind_addr = "0.0.0.0:9000";

    let mut policy_cfg = PolicyConfig::default();
    policy_cfg.enforce_allowlist = true;
    policy_cfg.allowed_ips.insert(Ipv4Addr::new(127, 0, 0, 1));
    // Add your Pano G2 / Colorlight / host IPv4 addresses here as needed

    let mut policy = PolicyGuard::new(policy_cfg);
    let mut sessions = SessionStore::new();
    let mut fs = FsSandbox::new("./thinsrv_root", false).map_err(|e| format!("fs init err {e}"))?;
    let mut udp = UdpBridge::bind(bind_addr)?;
    let mut backend = HeadlessNuklearBackend;

    println!("Universal Thin Server listening on {bind_addr}");

    loop {
        let now_ms = start_instant.elapsed().as_millis() as u64;

        // 1. Prune idle sessions & close their file handles
        {
            let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs);
            router.prune_expired_sessions(now_ms);
        }

        // 2. Poll incoming UDP datagrams and dispatch
        let incoming = udp.poll_incoming()?;
        for dgram in incoming {
            if let Ok((hdr, _)) = thinsrv::proto::codec::Header::decode(&dgram.raw) {
                if hdr.msg_type == THINS_MSG_ACK {
                    udp.handle_ack(hdr.session_id, hdr.seq);
                    continue;
                }
                if !udp.record_and_check_fresh(dgram.src, &hdr) {
                    continue;
                }
            }

            let outbound = {
                let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs);
                router.handle_datagram(dgram.src, &dgram.raw, now_ms)
            };

            for pkt in outbound {
                let _ = udp.send_datagram(pkt.dest, &pkt.header, &pkt.payload, now_ms);
            }
        }

        // 3. Render active session windows/tabs/elements via Nuklear on main thread
        let mut events_to_send = Vec::new();
        for sess in sessions.sessions.values_mut() {
            NuklearHost::render_session(&mut backend, sess);
            while let Some(evt) = sess.pop_event() {
                events_to_send.push((sess.owner_ip, sess.reply_port, evt));
            }
        }

        // 4. Send queued UI events & service reliable ACK retries
        for (owner_ip, reply_port, evt) in events_to_send {
            let seq = udp.alloc_seq(evt.session_id);
            if let Ok((hdr, payload)) = PacketRouter::encode_ui_event(seq, &evt) {
                let dest = SocketAddrV4::new(owner_ip, reply_port);
                let _ = udp.send_datagram(dest, &hdr, &payload, now_ms);
            }
        }

        udp.tick_retries(now_ms);

        // ~60 Hz frame pacing (replace with platform window/vsync wait when hooked to SDL/GL)
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}
