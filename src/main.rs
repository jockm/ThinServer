use std::collections::{HashMap, HashSet};
use std::net::SocketAddrV4;
use std::sync::{Arc, Mutex};

use eframe::egui;
use thinsrv::config::ServerConfig;
use thinsrv::core::router::PacketRouter;
use thinsrv::core::server::{lock_core, spawn_network_thread, NetworkThread, ServerCore};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::udp::UdpBridge;
use thinsrv::ninep::{EndpointRegistry, NinePServer};
use thinsrv::policy::guard::PolicyGuard;
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::serial_console::SerialConsoleWindow;
use thinsrv::ui::types::{LayoutHint, TabLayoutMode, UiEvent};
use thinsrv::ui::ui_host::{UiBackend, UiHost};

struct EguiBackendAdapter<'a> {
    ui: &'a mut egui::Ui,
    active_hint: LayoutHint,
    last_rect: Option<egui::Rect>,
    readonly: bool,
    highlight: bool,
}

impl<'a> EguiBackendAdapter<'a> {
    fn new(ui: &'a mut egui::Ui) -> Self {
        Self {
            ui,
            active_hint: LayoutHint::Auto,
            last_rect: None,
            readonly: false,
            highlight: false,
        }
    }

    fn styled_text(&self, text: &str) -> egui::RichText {
        let rt = egui::RichText::new(text);
        if self.highlight {
            rt.strong().color(self.ui.visuals().hyperlink_color)
        } else {
            rt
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
        let resp = self.ui.selectable_label(is_active, title);
        self.last_rect = Some(resp.rect);
        resp.clicked()
    }

    fn tab_close_button(&mut self, _tab_id: u16) -> bool {
        let resp = self.ui.small_button("×");
        self.last_rect = Some(resp.rect);
        resp.clicked()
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
        let resp = self
            .ui
            .add_enabled(!disabled, egui::Label::new(self.styled_text(text)));
        self.last_rect = Some(resp.rect);
    }

    fn draw_button(&mut self, _elem_id: u16, text: &str, disabled: bool) -> bool {
        let resp = self
            .ui
            .add_enabled(!disabled, egui::Button::new(self.styled_text(text)));
        self.last_rect = Some(resp.rect);
        resp.clicked()
    }

    fn draw_toggle(
        &mut self,
        _elem_id: u16,
        text: &str,
        active: bool,
        disabled: bool,
    ) -> Option<bool> {
        let mut val = active;
        let resp = self.ui.add_enabled(
            !disabled,
            egui::Checkbox::new(&mut val, self.styled_text(text)),
        );
        self.last_rect = Some(resp.rect);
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
        let resp = self.ui.add_enabled(
            !disabled,
            egui::RadioButton::new(selected, self.styled_text(text)),
        );
        self.last_rect = Some(resp.rect);
        if resp.clicked() {
            Some(true)
        } else {
            None
        }
    }

    fn draw_gauge(&mut self, text: &str, val: u32, min_v: u32, max_v: u32) {
        let span = max_v.saturating_sub(min_v).max(1) as f32;
        let frac = (val.saturating_sub(min_v) as f32 / span).clamp(0.0, 1.0);
        let resp = self.ui.add(egui::ProgressBar::new(frac).text(text));
        self.last_rect = Some(resp.rect);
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
        self.last_rect = Some(resp.rect);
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
        let edit = egui::TextEdit::singleline(text).interactive(!self.readonly);
        let resp = self.ui.add_enabled(!disabled, edit);
        self.last_rect = Some(resp.rect);
        if text.len() > max_len as usize {
            text.truncate(max_len as usize);
        }
        (
            resp.changed(),
            resp.lost_focus() && self.ui.input(|i| i.key_pressed(egui::Key::Enter)),
        )
    }

    fn draw_log(&mut self, elem_id: u16, text: &str, max_height: u16, min_height: u16) {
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
        let out = area.show(self.ui, |sui| {
            if min_height > 0 {
                sui.set_min_height(min_height as f32);
            }
            sui.add(egui::TextEdit::multiline(&mut text.to_string()).interactive(false));
        });
        self.last_rect = Some(out.inner_rect);
    }

    fn draw_divider(&mut self) {
        let resp = self.ui.separator();
        self.last_rect = Some(resp.rect);
    }

    fn draw_group_begin(&mut self, title: &str, _cols_or_arg: u16) {
        let resp = self.ui.group(|ui| {
            if !title.is_empty() {
                ui.strong(title);
            }
        });
        self.last_rect = Some(resp.response.rect);
    }

    fn draw_group_end(&mut self) {}

    fn apply_accessibility(&mut self, tooltip: &str, alt_text: &str) {
        let Some(rect) = self.last_rect else {
            return;
        };
        let hover = if !tooltip.is_empty() {
            tooltip
        } else {
            alt_text
        };
        if !hover.is_empty() {
            let resp = self
                .ui
                .interact(rect, self.ui.next_auto_id(), egui::Sense::hover());
            let _ = resp.on_hover_text(hover);
        }
    }

    fn set_element_style(&mut self, readonly: bool, highlight: bool) {
        self.readonly = readonly;
        self.highlight = highlight;
    }

    fn draw_code(
        &mut self,
        buf: &mut thinsrv::ui::code_editor::CodeBuffer,
        disabled: bool,
        readonly: bool,
    ) {
        let line_count = buf.line_count();
        let row_height = self.ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
        let gutter_width = ((line_count.max(1).ilog10() + 1) as f32 * 8.0 + 14.0).max(40.0);
        let avail_h = self.ui.available_height().max(180.0);
        let effective_readonly = disabled || readonly || !buf.loaded;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        // Basic interactive editing when focused and editable (no local undo stack).
        if !effective_readonly {
            let max_elem = THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM;
            let events = self.ui.input(|i| i.events.clone());
            for ev in events {
                match ev {
                    egui::Event::Text(t) => {
                        let cur = (buf.cursor as usize).min(buf.text.len());
                        if let Ok(emitted) =
                            buf.apply_user_edit(cur as u32, 0, t.as_bytes(), now_ms, max_elem)
                        {
                            buf.cursor = (cur + t.len()) as u32;
                            buf.anchor = buf.cursor;
                            buf.pending_code_events.extend(emitted);
                        }
                    }
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        ..
                    } => {
                        let cur = (buf.cursor as usize).min(buf.text.len());
                        if let Ok(emitted) =
                            buf.apply_user_edit(cur as u32, 0, b"\n", now_ms, max_elem)
                        {
                            buf.cursor = (cur + 1) as u32;
                            buf.anchor = buf.cursor;
                            buf.pending_code_events.extend(emitted);
                        }
                    }
                    egui::Event::Key {
                        key: egui::Key::Tab,
                        pressed: true,
                        ..
                    } => {
                        let cur = (buf.cursor as usize).min(buf.text.len());
                        if let Ok(emitted) =
                            buf.apply_user_edit(cur as u32, 0, b"\t", now_ms, max_elem)
                        {
                            buf.cursor = (cur + 1) as u32;
                            buf.anchor = buf.cursor;
                            buf.pending_code_events.extend(emitted);
                        }
                    }
                    egui::Event::Key {
                        key: egui::Key::Backspace,
                        pressed: true,
                        ..
                    } if buf.cursor > 0 => {
                        let cur = (buf.cursor as usize).min(buf.text.len());
                        let mut prev = cur.saturating_sub(1);
                        while prev > 0 && !buf.text.is_char_boundary(prev) {
                            prev -= 1;
                        }
                        if let Ok(emitted) = buf.apply_user_edit(
                            prev as u32,
                            (cur - prev) as u32,
                            b"",
                            now_ms,
                            max_elem,
                        ) {
                            buf.cursor = prev as u32;
                            buf.anchor = buf.cursor;
                            buf.pending_code_events.extend(emitted);
                        }
                    }
                    _ => {}
                }
            }
        }

        let scroll = egui::ScrollArea::both()
            .id_salt(("code_editor", buf.tab_id, buf.elem_id))
            .max_height(avail_h)
            .auto_shrink([false, false]);

        let out = scroll.show_rows(self.ui, row_height, line_count, |ui, row_range| {
            let first = row_range.start;
            buf.top_line = first as u32;
            let count = row_range.end.saturating_sub(first);
            let lines: Vec<String> = buf
                .visible_lines(first, count)
                .into_iter()
                .map(str::to_owned)
                .collect();
            let stopped = buf.marks.get(&5);
            let breakpoints = buf.marks.get(&1);
            let errors = buf.marks.get(&3);
            let warnings = buf.marks.get(&4);
            let changed = buf.marks.get(&6);
            let font = egui::FontId::monospace(13.0);
            for (offset, line_text) in lines.iter().enumerate() {
                let line_idx = first + offset;
                let line_no = (line_idx + 1) as u32;
                let is_stopped = stopped.is_some_and(|v| v.contains(&line_no));
                let has_bp = breakpoints.is_some_and(|v| v.contains(&line_no));
                let has_err = errors.is_some_and(|v| v.contains(&line_no));
                let has_warn = warnings.is_some_and(|v| v.contains(&line_no));
                let has_chg = changed.is_some_and(|v| v.contains(&line_no));
                let marker = if has_bp {
                    "●"
                } else if has_err {
                    "!"
                } else if has_warn {
                    "▲"
                } else if has_chg {
                    "│"
                } else {
                    " "
                };
                let marker_color = if has_bp || has_err {
                    egui::Color32::from_rgb(220, 80, 80)
                } else if has_warn {
                    egui::Color32::from_rgb(230, 180, 60)
                } else if has_chg {
                    egui::Color32::from_rgb(80, 170, 230)
                } else {
                    ui.visuals().weak_text_color()
                };
                let base_color = if effective_readonly {
                    ui.visuals().text_color()
                } else {
                    ui.visuals().strong_text_color()
                };
                let mut job = egui::text::LayoutJob::default();
                if let Some(runs) = buf.style_lines.get(line_idx).filter(|r| !r.is_empty()) {
                    let mut pos = 0usize;
                    let bytes = line_text.as_bytes();
                    for r in runs {
                        let rs = (r.start as usize).min(bytes.len());
                        let re = rs.saturating_add(r.len as usize).min(bytes.len());
                        if rs > pos && line_text.is_char_boundary(pos) && line_text.is_char_boundary(rs) {
                            job.append(
                                &line_text[pos..rs],
                                0.0,
                                egui::TextFormat {
                                    font_id: font.clone(),
                                    color: base_color,
                                    ..Default::default()
                                },
                            );
                        }
                        if re > rs && line_text.is_char_boundary(rs) && line_text.is_char_boundary(re) {
                            job.append(
                                &line_text[rs..re],
                                0.0,
                                egui::TextFormat {
                                    font_id: font.clone(),
                                    color: code_style_color(r.style, base_color),
                                    ..Default::default()
                                },
                            );
                        }
                        pos = re;
                    }
                    if pos < bytes.len() && line_text.is_char_boundary(pos) {
                        job.append(
                            &line_text[pos..],
                            0.0,
                            egui::TextFormat {
                                font_id: font.clone(),
                                color: base_color,
                                ..Default::default()
                            },
                        );
                    }
                } else {
                    job.append(
                        line_text.as_str(),
                        0.0,
                        egui::TextFormat {
                            font_id: font.clone(),
                            color: base_color,
                            ..Default::default()
                        },
                    );
                }

                let row_resp = ui.horizontal(|ui| {
                    let g_resp = ui.add_sized(
                        [gutter_width, row_height],
                        egui::Label::new(
                            egui::RichText::new(format!("{marker}{line_no:>4}"))
                                .monospace()
                                .color(marker_color),
                        )
                        .sense(egui::Sense::click()),
                    );
                    if g_resp.clicked() {
                        buf.pending_margin_clicks.push(line_no);
                    }
                    ui.label(job);
                });
                if is_stopped {
                    ui.painter().rect_filled(
                        row_resp.response.rect,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(240, 200, 60, 48),
                    );
                }
            }
        });
        self.last_rect = Some(out.inner_rect);
    }

    fn draw_list(
        &mut self,
        tab_id: u16,
        elem_id: u16,
        tree: &mut thinsrv::ui::items::ListTree,
        disabled: bool,
    ) {
        let visible = tree.visible_rows();
        let row_height = self.ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        let mut emit: Vec<thinsrv::ui::items::ItemEvtMsg> = Vec::new();
        let mut toggle_expand: Option<(u32, bool)> = None;

        // Arrow-key navigation, Enter open, Left/Right collapse/expand.
        if !disabled && !visible.is_empty() {
            let cur_pos = tree
                .selected_row
                .and_then(|sel| visible.iter().position(|&(rid, _)| rid == sel));
            self.ui.input(|i| {
                if i.key_pressed(egui::Key::ArrowDown) {
                    let next = cur_pos.map_or(0, |p| (p + 1).min(visible.len() - 1));
                    let rid = visible[next].0;
                    if tree.selected_row != Some(rid) {
                        tree.selected_row = Some(rid);
                        emit.push(thinsrv::ui::items::ItemEvtMsg {
                            tab_id,
                            elem_id,
                            kind: THINS_ITEM_EVT_SELECT,
                            entry_id: 0,
                            item: rid,
                        });
                    }
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    let prev = cur_pos.map_or(0, |p| p.saturating_sub(1));
                    let rid = visible[prev].0;
                    if tree.selected_row != Some(rid) {
                        tree.selected_row = Some(rid);
                        emit.push(thinsrv::ui::items::ItemEvtMsg {
                            tab_id,
                            elem_id,
                            kind: THINS_ITEM_EVT_SELECT,
                            entry_id: 0,
                            item: rid,
                        });
                    }
                } else if let Some(sel) = tree.selected_row {
                    if i.key_pressed(egui::Key::Enter) {
                        emit.push(thinsrv::ui::items::ItemEvtMsg {
                            tab_id,
                            elem_id,
                            kind: THINS_ITEM_EVT_OPEN,
                            entry_id: 0,
                            item: sel,
                        });
                    } else if i.key_pressed(egui::Key::ArrowRight) {
                        if let Some(row) = tree.rows.get(&sel) {
                            if (row.flags & THINS_LIST_ROW_HAS_CHILDREN) != 0
                                && (row.flags & THINS_LIST_ROW_EXPANDED) == 0
                            {
                                toggle_expand = Some((sel, true));
                            }
                        }
                    } else if i.key_pressed(egui::Key::ArrowLeft) {
                        if let Some(row) = tree.rows.get(&sel) {
                            if (row.flags & THINS_LIST_ROW_EXPANDED) != 0 {
                                toggle_expand = Some((sel, false));
                            }
                        }
                    }
                }
            });
        }

        let out = egui::ScrollArea::vertical()
            .id_salt(("list_tree", tab_id, elem_id))
            .max_height(self.ui.available_height().max(160.0))
            .show_rows(self.ui, row_height, visible.len(), |ui, range| {
                for &(row_id, depth) in &visible[range] {
                    if let Some(row) = tree.rows.get(&row_id) {
                        let indent = depth as f32 * 14.0;
                        let has_kids = (row.flags & THINS_LIST_ROW_HAS_CHILDREN) != 0;
                        let expanded = (row.flags & THINS_LIST_ROW_EXPANDED) != 0;
                        let icon = match row.icon {
                            1 => "📄",
                            2 => "📁",
                            3 => "✖",
                            4 => "▲",
                            5 => "ℹ",
                            6 => "+",
                            7 => "~",
                            8 => "−",
                            _ => "",
                        };
                        let mut text = egui::RichText::new(if icon.is_empty() {
                            row.text.clone()
                        } else {
                            format!("{icon} {}", row.text)
                        });
                        if (row.flags & THINS_LIST_ROW_BOLD) != 0 {
                            text = text.strong();
                        }
                        if (row.flags & THINS_LIST_ROW_GREY) != 0 {
                            text = text.color(ui.visuals().weak_text_color());
                        }
                        let selected = tree.selected_row == Some(row_id);
                        ui.horizontal(|ui| {
                            if indent > 0.0 {
                                ui.add_space(indent);
                            }
                            if has_kids {
                                let tri = if expanded { "▾" } else { "▸" };
                                if ui.add_enabled(!disabled, egui::Button::new(tri).frame(false)).clicked() {
                                    toggle_expand = Some((row_id, !expanded));
                                }
                            } else {
                                ui.add_space(16.0);
                            }
                            let resp = ui.add_enabled(
                                !disabled,
                                egui::SelectableLabel::new(selected, text),
                            );
                            if resp.clicked() && !disabled {
                                tree.selected_row = Some(row_id);
                                emit.push(thinsrv::ui::items::ItemEvtMsg {
                                    tab_id,
                                    elem_id,
                                    kind: THINS_ITEM_EVT_SELECT,
                                    entry_id: 0,
                                    item: row_id,
                                });
                            }
                            if resp.double_clicked() && !disabled {
                                emit.push(thinsrv::ui::items::ItemEvtMsg {
                                    tab_id,
                                    elem_id,
                                    kind: THINS_ITEM_EVT_OPEN,
                                    entry_id: 0,
                                    item: row_id,
                                });
                            }
                        });
                    }
                }
            });

        if let Some((rid, expand)) = toggle_expand {
            if let Some(row) = tree.rows.get_mut(&rid) {
                if expand {
                    row.flags |= THINS_LIST_ROW_EXPANDED;
                } else {
                    row.flags &= !THINS_LIST_ROW_EXPANDED;
                }
            }
            emit.push(thinsrv::ui::items::ItemEvtMsg {
                tab_id,
                elem_id,
                kind: if expand {
                    THINS_ITEM_EVT_EXPAND
                } else {
                    THINS_ITEM_EVT_COLLAPSE
                },
                entry_id: 0,
                item: rid,
            });
        }
        tree.pending_events.extend(emit);
        self.last_rect = Some(out.inner_rect);
    }
}

fn code_style_color(style: u16, plain: egui::Color32) -> egui::Color32 {
    match style {
        1 => egui::Color32::from_rgb(198, 120, 221), // Keyword
        2 => egui::Color32::from_rgb(229, 192, 123), // Type
        3 => egui::Color32::from_rgb(209, 154, 102), // Number
        4 => egui::Color32::from_rgb(152, 195, 121), // String
        5 => egui::Color32::from_rgb(127, 132, 142), // Comment
        6 => egui::Color32::from_rgb(97, 175, 239),  // Function
        7 => egui::Color32::from_rgb(86, 182, 194),  // Constant
        8 => egui::Color32::from_rgb(171, 178, 191), // Operator
        9 => egui::Color32::from_rgb(224, 108, 117), // Label/register
        10 => egui::Color32::from_rgb(198, 160, 246), // Directive
        11 => egui::Color32::from_rgb(138, 173, 244), // Heading
        _ => plain,
    }
}

struct ThinDockViewer<'a> {
    session: &'a mut thinsrv::state::session::SessionState,
}

impl<'a> egui_dock::TabViewer for ThinDockViewer<'a> {
    type Tab = u16;

    fn title(&mut self, tab_id: &mut Self::Tab) -> egui::WidgetText {
        match self.session.tabs.get(tab_id) {
            Some(tab) if tab.is_modified() => format!("{} *", tab.title).into(),
            Some(tab) => tab.title.clone().into(),
            None => format!("Tab {}", *tab_id).into(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab_id: &mut Self::Tab) {
        let sid = self.session.session_id;
        let mut adapter = EguiBackendAdapter::new(ui);
        UiHost::render_tab(&mut adapter, self.session, sid, *tab_id);
    }

    fn closeable(&mut self, tab_id: &mut Self::Tab) -> bool {
        self.session
            .tabs
            .get(tab_id)
            .is_some_and(|t| t.is_closable())
    }

    fn on_close(&mut self, tab_id: &mut Self::Tab) -> bool {
        self.session.push_event(UiEvent {
            session_id: self.session.session_id,
            tab_id: *tab_id,
            elem_id: 0,
            evt_type: THINS_EVT_TAB_CLOSE,
            val: *tab_id as u32,
            text: String::new(),
        });
        // Never close locally; wait for client to delete/close tab.
        false
    }

    fn context_menu(
        &mut self,
        ui: &mut egui::Ui,
        tab_id: &mut Self::Tab,
        _surface: egui_dock::SurfaceIndex,
        _node: egui_dock::NodeIndex,
    ) {
        if let Some(entries) = self.session.menus.get(*tab_id, 0, 0).map(|s| s.to_vec()) {
            for e in entries {
                if (e.flags & (1 << 2)) != 0 {
                    ui.separator();
                }
                let enabled = (e.flags & (1 << 0)) == 0;
                let label = if (e.flags & (1 << 1)) != 0 {
                    format!("✓ {}", e.text)
                } else {
                    e.text.clone()
                };
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    self.session
                        .pending_item_events
                        .push_back(thinsrv::ui::items::ItemEvtMsg {
                            tab_id: *tab_id,
                            elem_id: 0,
                            kind: THINS_ITEM_EVT_MENU,
                            entry_id: e.entry_id,
                            item: 0,
                        });
                    ui.close_menu();
                }
            }
            ui.separator();
        }
        if self.session.tabs.get(tab_id).is_some_and(|t| t.is_closable()) && ui.button("Close").clicked() {
            self.session.push_event(UiEvent {
                session_id: self.session.session_id,
                tab_id: *tab_id,
                elem_id: 0,
                evt_type: THINS_EVT_TAB_CLOSE,
                val: *tab_id as u32,
                text: String::new(),
            });
            ui.close_menu();
        }
        if self.session.initial_dock_layout.is_some() && ui.button("Reset Layout").clicked() {
            if self.session.reset_dock_layout() {
                self.session.pending_layout_event = self.session.dock_layout.clone();
            }
            ui.close_menu();
        }
    }
}

fn wire_key_to_egui(code: u16) -> Option<egui::Key> {
    match code {
        65..=90 => Some(match code as u8 {
            b'A' => egui::Key::A,
            b'B' => egui::Key::B,
            b'C' => egui::Key::C,
            b'D' => egui::Key::D,
            b'E' => egui::Key::E,
            b'F' => egui::Key::F,
            b'G' => egui::Key::G,
            b'H' => egui::Key::H,
            b'I' => egui::Key::I,
            b'J' => egui::Key::J,
            b'K' => egui::Key::K,
            b'L' => egui::Key::L,
            b'M' => egui::Key::M,
            b'N' => egui::Key::N,
            b'O' => egui::Key::O,
            b'P' => egui::Key::P,
            b'Q' => egui::Key::Q,
            b'R' => egui::Key::R,
            b'S' => egui::Key::S,
            b'T' => egui::Key::T,
            b'U' => egui::Key::U,
            b'V' => egui::Key::V,
            b'W' => egui::Key::W,
            b'X' => egui::Key::X,
            b'Y' => egui::Key::Y,
            _ => egui::Key::Z,
        }),
        257 => Some(egui::Key::F1),
        258 => Some(egui::Key::F2),
        259 => Some(egui::Key::F3),
        260 => Some(egui::Key::F4),
        261 => Some(egui::Key::F5),
        262 => Some(egui::Key::F6),
        263 => Some(egui::Key::F7),
        264 => Some(egui::Key::F8),
        265 => Some(egui::Key::F9),
        266 => Some(egui::Key::F10),
        267 => Some(egui::Key::F11),
        268 => Some(egui::Key::F12),
        269 => Some(egui::Key::Escape),
        270 => Some(egui::Key::Enter),
        271 => Some(egui::Key::Tab),
        _ => None,
    }
}

fn match_session_shortcuts(ctx: &egui::Context, sess: &mut thinsrv::state::session::SessionState) {
    if sess.shortcuts.is_empty() {
        return;
    }
    let active_tab = sess.active_tab_id.unwrap_or(0);
    let mut fired = Vec::new();
    ctx.input_mut(|i| {
        for sc in &sess.shortcuts {
            if let Some(key) = wire_key_to_egui(sc.key) {
                let mods = egui::Modifiers {
                    alt: (sc.modifiers & (1 << 2)) != 0,
                    ctrl: (sc.modifiers & (1 << 3)) != 0,
                    shift: (sc.modifiers & (1 << 1)) != 0,
                    mac_cmd: false,
                    command: (sc.modifiers & (1 << 0)) != 0,
                };
                if i.consume_key(mods, key) {
                    fired.push(sc.key_id);
                }
            }
        }
    });
    for key_id in fired {
        sess.push_event(UiEvent {
            session_id: sess.session_id,
            tab_id: active_tab,
            elem_id: 0,
            evt_type: THINS_EVT_KEY,
            val: key_id as u32,
            text: String::new(),
        });
    }
}

fn build_dock_state(
    layout: &thinsrv::ui::dock::DockLayout,
    tab_ids: &[u16],
    focused: Option<u16>,
) -> egui_dock::DockState<u16> {
    let resolved = layout.resolve(tab_ids, focused);
    let mut cursor = 0usize;
    let mut state = egui_dock::DockState::new(Vec::new());
    let root = egui_dock::NodeIndex::root();
    populate_dock_node(&mut state, root, &resolved.nodes, &mut cursor);
    if state.main_surface().is_empty() && !tab_ids.is_empty() {
        return egui_dock::DockState::new(tab_ids.to_vec());
    }
    state
}

fn populate_dock_node(
    state: &mut egui_dock::DockState<u16>,
    target: egui_dock::NodeIndex,
    nodes: &[thinsrv::ui::dock::DockNode],
    cursor: &mut usize,
) {
    let Some(node) = nodes.get(*cursor) else {
        return;
    };
    *cursor += 1;
    match node {
        thinsrv::ui::dock::DockNode::Stack { tab_ids, .. } => {
            for &tid in tab_ids {
                state.main_surface_mut().push_to_focused_leaf(tid);
                let _ = target;
            }
        }
        thinsrv::ui::dock::DockNode::Split {
            horizontal,
            child_count,
            ..
        } => {
            let count = (*child_count).max(1) as usize;
            let mut cur_target = target;
            for i in 0..count {
                let Some(child) = nodes.get(*cursor).cloned() else {
                    break;
                };
                if i == 0 {
                    if let thinsrv::ui::dock::DockNode::Stack { tab_ids, .. } = child {
                        *cursor += 1;
                        if let egui_dock::Node::Leaf { tabs, .. } =
                            &mut state.main_surface_mut()[cur_target]
                        {
                            tabs.extend(tab_ids);
                        } else {
                            let _ = state.main_surface_mut().split_left(cur_target, 0.5, tab_ids);
                        }
                    } else {
                        populate_dock_node(state, cur_target, nodes, cursor);
                    }
                } else {
                    let (share, child_tabs) = match child {
                        thinsrv::ui::dock::DockNode::Stack {
                            share, tab_ids, ..
                        } => {
                            *cursor += 1;
                            (share, tab_ids)
                        }
                        thinsrv::ui::dock::DockNode::Split { share, .. } => (share, Vec::new()),
                    };
                    let frac = (1.0 - (share as f32 / 1000.0)).clamp(0.15, 0.85);
                    let [left, right] = if *horizontal {
                        state.main_surface_mut().split_right(cur_target, frac, child_tabs)
                    } else {
                        state.main_surface_mut().split_below(cur_target, frac, child_tabs)
                    };
                    let _ = left;
                    if matches!(nodes.get(*cursor), Some(thinsrv::ui::dock::DockNode::Split { .. }))
                        && !matches!(
                            nodes.get(cursor.saturating_sub(1)),
                            Some(thinsrv::ui::dock::DockNode::Stack { .. })
                        )
                    {
                        populate_dock_node(state, right, nodes, cursor);
                    }
                    cur_target = right;
                }
            }
        }
    }
}

fn dock_state_to_layout(state: &egui_dock::DockState<u16>, layout_no: u16) -> thinsrv::ui::dock::DockLayout {
    let mut nodes = Vec::new();
    let tree = state.main_surface();
    collect_dock_node(tree, egui_dock::NodeIndex::root(), 1000, &mut nodes);
    thinsrv::ui::dock::DockLayout { layout_no, nodes }
}

fn collect_dock_node(
    tree: &egui_dock::Tree<u16>,
    idx: egui_dock::NodeIndex,
    share: u16,
    out: &mut Vec<thinsrv::ui::dock::DockNode>,
) {
    let Some(node) = tree.iter().nth(idx.0) else {
        return;
    };
    match node {
        egui_dock::Node::Horizontal { fraction, .. } => {
            let left_share = (*fraction * 1000.0).round().clamp(1.0, 999.0) as u16;
            let right_share = 1000u16.saturating_sub(left_share);
            out.push(thinsrv::ui::dock::DockNode::Split {
                horizontal: true,
                share,
                child_count: 2,
            });
            collect_dock_node(tree, idx.left(), left_share, out);
            collect_dock_node(tree, idx.right(), right_share, out);
        }
        egui_dock::Node::Vertical { fraction, .. } => {
            let top_share = (*fraction * 1000.0).round().clamp(1.0, 999.0) as u16;
            let bot_share = 1000u16.saturating_sub(top_share);
            out.push(thinsrv::ui::dock::DockNode::Split {
                horizontal: false,
                share,
                child_count: 2,
            });
            collect_dock_node(tree, idx.left(), top_share, out);
            collect_dock_node(tree, idx.right(), bot_share, out);
        }
        egui_dock::Node::Leaf { tabs, active, .. } => {
            let shown_tab = tabs
                .get(active.0)
                .copied()
                .or_else(|| tabs.first().copied())
                .unwrap_or(0);
            out.push(thinsrv::ui::dock::DockNode::Stack {
                share,
                shown_tab,
                flags: 0,
                tab_ids: tabs.clone(),
            });
        }
        egui_dock::Node::Empty => {}
    }
}

struct ThinServerApp {
    core: Arc<Mutex<ServerCore>>,
    // Stops and joins the network thread when the window closes.
    _net: NetworkThread,
    _choice_groups: HashMap<u16, u32>,
    consoles: HashMap<u16, SerialConsoleWindow>,
    console_open: HashMap<u16, bool>,
    dock_states: HashMap<u16, (u16, egui_dock::DockState<u16>)>,
    start_minimized_pending: bool,
}

impl ThinServerApp {
    fn sync_console(
        &mut self,
        sid: u16,
        title: &str,
        attached: bool,
        reset_requested: bool,
        rx_chunks: Vec<Vec<u8>>,
    ) {
        let console = self.consoles.entry(sid).or_insert_with(|| {
            SerialConsoleWindow::new(format!("{title} — Console (Session {sid})"), sid)
        });
        console.title = format!("{title} — Console (Session {sid})");

        if attached && (!console.attached || reset_requested) {
            console.on_console_attach(reset_requested);
        } else if !attached && console.attached {
            console.on_console_detach(None);
        }

        for chunk in rx_chunks {
            if !chunk.is_empty() {
                console.on_console_rx(&chunk);
            }
        }
    }
}

impl eframe::App for ThinServerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.start_minimized_pending {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            self.start_minimized_pending = false;
        }
        let mut events_to_send = Vec::new();
        let mut console_rx_updates = Vec::new();
        let mut session_endpoints: HashMap<u16, SocketAddrV4> = HashMap::new();
        let session_ids: Vec<u16>;

        {
            let mut core = lock_core(&self.core);
            session_ids = core.sessions.sessions.keys().copied().collect();

            for &sid in &session_ids {
                if let Some(sess) = core.sessions.sessions.get(&sid) {
                    session_endpoints.insert(sid, SocketAddrV4::new(sess.owner_ip, sess.reply_port));
                }
            }

            {
                let server_name = core.server_name.clone();
                let advertise_port = core.advertise_port;
                let ServerCore {
                    policy,
                    sessions,
                    fs,
                    consoles,
                    ..
                } = &mut *core;
                let mut router = PacketRouter::with_server_info(
                    policy,
                    sessions,
                    fs,
                    &server_name,
                    advertise_port,
                    consoles,
                );
                for &sid in &session_ids {
                    let title = router
                        .sessions
                        .sessions
                        .get(&sid)
                        .map(|s| s.window.title.clone())
                        .unwrap_or_else(|| format!("Session {sid}"));
                    let (attached, reset_requested, chunks) = router.take_console_rx_for_ui(sid);
                    console_rx_updates.push((sid, title, attached, reset_requested, chunks));
                }
            }

            let mut extra_packets: Vec<(std::net::Ipv4Addr, u16, u16, u8, u16, Vec<u8>)> =
                Vec::new();
            egui::CentralPanel::default().show(ctx, |ui| {
                if session_ids.is_empty() {
                    ui.heading("Universal Thin Server");
                    ui.label("Waiting for UDP session OPEN...");
                    return;
                }

                for &sid in &session_ids {
                    let is_console_open = self.console_open.entry(sid).or_insert(false);
                    let console_attached = core
                        .consoles
                        .get(&sid)
                        .is_some_and(|c| c.attached);
                    if let Some(sess) = core.sessions.sessions.get_mut(&sid) {
                        match_session_shortcuts(ui.ctx(), sess);
                        let title = sess.window.title.clone();
                        let active_tab = sess.active_tab_id.unwrap_or(0);
                        let is_fill = (sess.window.flags & THINS_SESS_FLAG_FILL) != 0;
                        let w_hint = sess.window.width_hint;
                        let h_hint = sess.window.height_hint;

                        if is_fill {
                            if console_attached {
                                ui.horizontal(|top_ui| {
                                    if top_ui.button("80x25 Console").clicked() {
                                        *is_console_open = !*is_console_open;
                                    }
                                });
                                ui.separator();
                            }
                            if let Some(layout) = sess.dock_layout.clone() {
                                let tab_ids: Vec<u16> = sess.tabs.keys().copied().collect();
                                let entry = self
                                    .dock_states
                                    .entry(sid)
                                    .or_insert_with(|| {
                                        (
                                            layout.layout_no,
                                            build_dock_state(&layout, &tab_ids, sess.active_tab_id),
                                        )
                                    });
                                if entry.0 != layout.layout_no {
                                    *entry = (
                                        layout.layout_no,
                                        build_dock_state(&layout, &tab_ids, sess.active_tab_id),
                                    );
                                }
                                let mut viewer = ThinDockViewer { session: sess };
                                egui_dock::DockArea::new(&mut entry.1)
                                    .show_inside(ui, &mut viewer);
                                let updated = dock_state_to_layout(&entry.1, layout.layout_no);
                                if !updated.nodes.is_empty() && updated.nodes != layout.nodes {
                                    sess.dock_layout = Some(updated.clone());
                                    sess.pending_layout_event = Some(updated);
                                }
                            } else {
                                let mut adapter = EguiBackendAdapter::new(ui);
                                UiHost::render_session(&mut adapter, sess);
                            }
                        } else {
                            let mut is_open = true;
                            let mut win = egui::Window::new(format!("{title} (Session {sid})"))
                                .open(&mut is_open);
                            if w_hint > 0 && h_hint > 0 {
                                win = win.default_size([w_hint as f32, h_hint as f32]);
                            }
                            win.show(ui.ctx(), |wui| {
                                wui.horizontal(|top_ui| {
                                    if top_ui.button("80x25 Console").clicked() {
                                        *is_console_open = !*is_console_open;
                                    }
                                });
                                wui.separator();
                                let mut adapter = EguiBackendAdapter::new(wui);
                                UiHost::render_session(&mut adapter, sess);
                            });
                            if !is_open {
                                sess.push_event(UiEvent {
                                    session_id: sid,
                                    tab_id: active_tab,
                                    elem_id: 0,
                                    evt_type: THINS_EVT_WINDOW_CLOSE,
                                    val: 0,
                                    text: String::new(),
                                });
                            }
                        }
                        while let Some(evt) = sess.pop_event() {
                            events_to_send.push((sess.owner_ip, sess.reply_port, evt));
                        }
                        while let Some(ievt) = sess.pending_item_events.pop_front() {
                            extra_packets.push((
                                sess.owner_ip,
                                sess.reply_port,
                                sid,
                                THINS_MSG_ITEM_EVT,
                                THINS_FLAG_ACK_REQ,
                                thinsrv::ui::items::encode_item_evt(&ievt),
                            ));
                        }
                        if let Some(layout) = sess.pending_layout_event.take() {
                            if let Ok(p) = layout.encode() {
                                extra_packets.push((
                                    sess.owner_ip,
                                    sess.reply_port,
                                    sid,
                                    THINS_MSG_LAYOUT_EVT,
                                    THINS_FLAG_ACK_REQ,
                                    p,
                                ));
                            }
                        }
                        while let Some(ce) = sess.pending_code_events.pop_front() {
                            let flags = if ce.more {
                                THINS_FLAG_MORE
                            } else {
                                0
                            };
                            if let Ok(p) = thinsrv::ui::code_editor::encode_code_edit(&ce) {
                                extra_packets.push((
                                    sess.owner_ip,
                                    sess.reply_port,
                                    sid,
                                    THINS_MSG_CODE_EVT,
                                    flags,
                                    p,
                                ));
                            }
                        }
                        while let Some(cs) = sess.pending_code_states.pop_front() {
                            extra_packets.push((
                                sess.owner_ip,
                                sess.reply_port,
                                sid,
                                THINS_MSG_CODE_STATE,
                                0,
                                thinsrv::ui::code_editor::encode_code_state(&cs),
                            ));
                        }
                    }
                }
            });

            core.send_ui_events(events_to_send);
            for (ip, port, sid, msg_type, flags, payload) in extra_packets {
                core.send_session_msg(ip, port, sid, msg_type, flags, &payload);
            }
        }

        for (sid, title, attached, reset_requested, chunks) in console_rx_updates {
            self.sync_console(sid, &title, attached, reset_requested, chunks);
        }

        let active_set: HashSet<u16> = session_ids.iter().copied().collect();
        self.consoles.retain(|sid, _| active_set.contains(sid));
        self.console_open.retain(|sid, _| active_set.contains(sid));
        self.dock_states.retain(|sid, _| active_set.contains(sid));

        let mut outbound_console_tx: Vec<(u16, SocketAddrV4, Vec<u8>)> = Vec::new();
        for sid in session_ids {
            let mut open = self.console_open.get(&sid).copied().unwrap_or(false);
            if open {
                if let Some(console) = self.consoles.get_mut(&sid) {
                    console.show_window(ctx, &mut open);
                }
                self.console_open.insert(sid, open);
            }
            if let Some(console) = self.consoles.get_mut(&sid) {
                if let Some(&dest) = session_endpoints.get(&sid) {
                    for chunk in console.drain_tx() {
                        outbound_console_tx.push((sid, dest, chunk));
                    }
                }
            }
        }

        if !outbound_console_tx.is_empty() {
            let mut core = lock_core(&self.core);
            let now_ms = core.now_ms();
            for (sid, dest, chunk) in outbound_console_tx {
                let seq = core.udp.alloc_seq(sid);
                if let Ok((hdr, payload)) = PacketRouter::encode_console_rx(sid, seq, &chunk) {
                    let _ = core.udp.send_datagram(dest, &hdr, &payload, now_ms);
                }
            }
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = ServerConfig::from_cli_args().unwrap_or_else(|msg| {
        eprintln!("{msg}");
        std::process::exit(1);
    });

    let bind_addr = cfg.bind_addr.clone();
    let server_name = cfg.server_name.clone();
    let advertise_port = cfg.advertise_port();
    let policy = PolicyGuard::new(cfg.to_policy_config());
    let sessions = SessionStore::new();
    let fs = ClientFsManager::from_config(&cfg).map_err(|e| format!("fs init err {e}"))?;
    let udp = UdpBridge::bind(&bind_addr)?;
    let mut server_core = ServerCore::new(
        policy,
        sessions,
        fs,
        udp,
        server_name,
        advertise_port,
    );
    server_core.git = thinsrv::git::GitJobManager::from_config(&cfg);
    let core = Arc::new(Mutex::new(server_core));

    let _ninep_server = if cfg.ninep.enabled {
        let mut registry = EndpointRegistry::new();
        registry
            .register_from_config(&cfg.ninep.endpoints)
            .map_err(|e| format!("9P2000 endpoint init error: {e}"))?;
        let srv = NinePServer::start(
            &cfg.ninep,
            &cfg,
            Arc::new(registry),
            Some(Arc::clone(&core)),
        )
        .map_err(|e| format!("9P2000 server init error: {e}"))?;
        eprintln!("9P2000 server listening on {}", srv.local_addr());
        Some(srv)
    } else {
        None
    };

    let start_minimized = cfg.start_minimized;
    let native_options = eframe::NativeOptions::default();
    eframe::run_native(
        "Universal Thin Server",
        native_options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let net =
                spawn_network_thread(Arc::clone(&core), Box::new(move || ctx.request_repaint()))?;
            Ok(Box::new(ThinServerApp {
                core,
                _net: net,
                _choice_groups: HashMap::new(),
                consoles: HashMap::new(),
                console_open: HashMap::new(),
                dock_states: HashMap::new(),
                start_minimized_pending: start_minimized,
            }))
        }),
    )
    .map_err(|e| format!("eframe error: {e}"))?;

    Ok(())
}