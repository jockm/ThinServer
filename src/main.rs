use std::collections::HashMap;
use std::net::SocketAddrV4;
use std::time::Instant;

use eframe::egui;
use thinsrv::config::ServerConfig;
use thinsrv::core::router::PacketRouter;
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::udp::UdpBridge;
use thinsrv::policy::guard::PolicyGuard;
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::ui_host::{UiBackend, UiHost};
use thinsrv::ui::types::{LayoutHint, TabLayoutMode};

struct EguiBackendAdapter<'a> {
    ui: &'a mut egui::Ui,
    active_hint: LayoutHint,
}

impl<'a> EguiBackendAdapter<'a> {
    fn new(ui: &'a mut egui::Ui) -> Self {
        Self {
            ui,
            active_hint: LayoutHint::Auto,
        }
    }
}

impl<'a> UiBackend for EguiBackendAdapter<'a> {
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

    fn tab_button(&mut self, _tab_id: u16, title: &str, is_active: bool) -> bool {
        self.ui.selectable_label(is_active, title).clicked()
    }

    fn begin_layout_row(&mut self, _mode: TabLayoutMode, _arg0: u16, hint: LayoutHint) {
        self.active_hint = hint;
        if matches!(hint, LayoutHint::NewRow) {
            self.ui.end_row();
        }
    }

    fn end_layout_row(&mut self) {
        if matches!(self.active_hint, LayoutHint::NewRow) {
            self.ui.end_row();
        }
    }

    fn draw_label(&mut self, text: &str, disabled: bool) {
        self.ui.add_enabled(!disabled, egui::Label::new(text));
    }

    fn draw_button(&mut self, _elem_id: u16, text: &str, disabled: bool) -> bool {
        self.ui
            .add_enabled(!disabled, egui::Button::new(text))
            .clicked()
    }

    fn draw_toggle(
        &mut self,
        _elem_id: u16,
        text: &str,
        active: bool,
        disabled: bool,
    ) -> Option<bool> {
        let mut val = active;
        let resp = self
            .ui
            .add_enabled(!disabled, egui::Checkbox::new(&mut val, text));
        if resp.changed() {
            Some(val)
        } else {
            None
        }
    }

    fn draw_choice(
        &mut self,
        _elem_id: u16,
        text: &str,
        selected: bool,
        disabled: bool,
    ) -> Option<bool> {
        let resp = self
            .ui
            .add_enabled(!disabled, egui::RadioButton::new(selected, text));
        if resp.clicked() {
            Some(true)
        } else {
            None
        }
    }

    fn draw_gauge(&mut self, text: &str, val: u32, min_v: u32, max_v: u32) {
        let span = max_v.saturating_sub(min_v).max(1) as f32;
        let frac = (val.saturating_sub(min_v) as f32 / span).clamp(0.0, 1.0);
        self.ui.add(egui::ProgressBar::new(frac).text(text));
    }

    fn draw_slider(
        &mut self,
        _elem_id: u16,
        text: &str,
        val: u16,
        min_v: u16,
        max_v: u16,
        disabled: bool,
    ) -> Option<u16> {
        let lo = min_v.min(max_v);
        let hi = min_v.max(max_v);
        let mut v = val.clamp(lo, hi);
        let resp = self
            .ui
            .add_enabled(!disabled, egui::Slider::new(&mut v, lo..=hi).text(text));
        if resp.changed() {
            Some(v)
        } else {
            None
        }
    }

    fn draw_input(
        &mut self,
        _elem_id: u16,
        text: &mut String,
        max_len: u16,
        disabled: bool,
    ) -> (bool, bool) {
        let resp = self
            .ui
            .add_enabled(!disabled, egui::TextEdit::singleline(text));
        if text.len() > max_len as usize {
            text.truncate(max_len as usize);
        }
        (
            resp.changed(),
            resp.lost_focus() && self.ui.input(|i| i.key_pressed(egui::Key::Enter)),
        )
    }

    fn draw_divider(&mut self) {
        self.ui.separator();
    }

    fn draw_group_begin(&mut self, title: &str, _cols_or_arg: u16) {
        self.ui.group(|ui| {
            if !title.is_empty() {
                ui.strong(title);
            }
        });
    }

    fn draw_group_end(&mut self) {}

    fn draw_log(&mut self, elem_id: u16, text: &str, min_height: u16, max_height: u16) {
        let effective_max = if max_height < min_height && max_height > 0 {
            min_height
        } else {
            max_height
        };
        let mut area = egui::ScrollArea::vertical()
            .id_salt(elem_id)
            .max_height(effective_max as f32)
            .stick_to_bottom(true);
        if min_height > 0 {
            area = area.min_scrolled_height(min_height as f32);
        }
        area.show(self.ui, |sui| {
            if min_height > 0 {
                sui.set_min_height(min_height as f32);
            }
            sui.add(egui::TextEdit::multiline(&mut text.to_string()).interactive(false));
        });
    }
}

struct ThinServerApp {
    start_instant: Instant,
    policy: PolicyGuard,
    sessions: SessionStore,
    fs: ClientFsManager,
    udp: UdpBridge,
    _choice_groups: HashMap<u16, u32>,
}

impl eframe::App for ThinServerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let now_ms = self.start_instant.elapsed().as_millis() as u64;

        {
            let mut router = PacketRouter::new(&mut self.policy, &mut self.sessions, &mut self.fs);
            router.prune_expired_sessions(now_ms);
        }

        if let Ok(incoming) = self.udp.poll_incoming() {
            for dgram in incoming {
                if let Ok((hdr, _)) = thinsrv::proto::codec::Header::decode(&dgram.raw) {
                    if hdr.msg_type == THINS_MSG_ACK {
                        self.udp.handle_ack(hdr.session_id, hdr.seq);
                        continue;
                    }
                    if !self.udp.record_and_check_fresh(dgram.src, &hdr) {
                        continue;
                    }
                }

                let outbound = {
                    let mut router =
                        PacketRouter::new(&mut self.policy, &mut self.sessions, &mut self.fs);
                    router.handle_datagram(dgram.src, &dgram.raw, now_ms)
                };

                for pkt in outbound {
                    let _ = self
                        .udp
                        .send_datagram(pkt.dest, &pkt.header, &pkt.payload, now_ms);
                }
            }
        }

        let mut events_to_send = Vec::new();
        let session_ids: Vec<u16> = self.sessions.sessions.keys().copied().collect();

        egui::CentralPanel::default().show(ctx, |ui| {
            if session_ids.is_empty() {
                ui.heading("Universal Thin Server");
                ui.label("Waiting for UDP session OPEN...");
                return;
            }

            for sid in session_ids {
                if let Some(sess) = self.sessions.sessions.get_mut(&sid) {
                    let title = sess.window.title.clone();
                    let mut is_open = true;
                    egui::Window::new(format!("{title} (Session {sid})"))
                        .open(&mut is_open)
                        .show(ui.ctx(), |wui| {
                            let mut adapter = EguiBackendAdapter::new(wui);
                            UiHost::render_session(&mut adapter, sess);
                        });
                    if !is_open {
                        sess.push_event(thinsrv::ui::types::UiEvent {
                            session_id: sid,
                            tab_id: 0,
                            elem_id: 0,
                            evt_type: THINS_EVT_WINDOW_CLOSE,
                            val: 0,
                            text: String::new(),
                        });
                    }
                    while let Some(evt) = sess.pop_event() {
                        events_to_send.push((sess.owner_ip, sess.reply_port, evt));
                    }
                }
            }
        });

        for (owner_ip, reply_port, evt) in events_to_send {
            let seq = self.udp.alloc_seq(evt.session_id);
            if let Ok((hdr, payload)) = PacketRouter::encode_ui_event(seq, &evt) {
                let dest = SocketAddrV4::new(owner_ip, reply_port);
                let _ = self.udp.send_datagram(dest, &hdr, &payload, now_ms);
            }
        }

        self.udp.tick_retries(now_ms);
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = ServerConfig::from_cli_args().unwrap_or_else(|msg| {
        eprintln!("{msg}");
        std::process::exit(1);
    });

    let start_instant = Instant::now();
    let bind_addr = cfg.bind_addr.clone();
    let policy = PolicyGuard::new(cfg.to_policy_config());
    let sessions = SessionStore::new();
    let fs = ClientFsManager::from_config(&cfg).map_err(|e| format!("fs init err {e}"))?;
    let udp = UdpBridge::bind(&bind_addr)?;

    let native_options = eframe::NativeOptions::default();
    eframe::run_native(
        "Universal Thin Server",
        native_options,
        Box::new(move |_cc| {
            Ok(Box::new(ThinServerApp {
                start_instant,
                policy,
                sessions,
                fs,
                udp,
                _choice_groups: HashMap::new(),
            }))
        }),
    )
    .map_err(|e| format!("eframe error: {e}"))?;

    Ok(())
}
