use std::collections::HashMap;

use thinsrv::ui::nuklear_host::NuklearBackend;
use thinsrv::ui::types::{LayoutHint, TabLayoutMode};

pub struct EguiNuklearAdapter<'a> {
    pub ui: &'a mut egui::Ui,
    pub active_mode: TabLayoutMode,
    pub active_arg0: u16,
    pub active_hint: LayoutHint,
    pub choice_groups: HashMap<u16, u32>,
}

impl<'a> EguiNuklearAdapter<'a> {
    pub fn new(ui: &'a mut egui::Ui) -> Self {
        Self {
            ui,
            active_mode: TabLayoutMode::Auto,
            active_arg0: 0,
            active_hint: LayoutHint::Auto,
            choice_groups: HashMap::new(),
        }
    }
}

impl<'a> NuklearBackend for EguiNuklearAdapter<'a> {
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

    fn begin_layout_row(&mut self, mode: TabLayoutMode, arg0: u16, hint: LayoutHint) {
        self.active_mode = mode;
        self.active_arg0 = arg0;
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
        let resp = self.ui.add_enabled(!disabled, egui::Checkbox::new(&mut val, text));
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
        (resp.changed(), resp.lost_focus() && self.ui.input(|i| i.key_pressed(egui::Key::Enter)))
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
}

