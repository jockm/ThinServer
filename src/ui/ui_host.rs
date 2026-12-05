use crate::proto::constants::*;
use crate::state::session::SessionState;
use crate::ui::types::{ElementKind, LayoutHint, TabLayoutMode, UiElement, UiEvent};

pub trait UiBackend {
    fn begin_window(
        &mut self,
        session_id: u16,
        title: &str,
        width_hint: u16,
        height_hint: u16,
    ) -> bool;
    fn end_window(&mut self);

    fn tab_button(&mut self, tab_id: u16, title: &str, is_active: bool) -> bool;

    fn begin_layout_row(&mut self, mode: TabLayoutMode, arg0: u16, hint: LayoutHint);
    fn end_layout_row(&mut self);

    fn draw_label(&mut self, text: &str, disabled: bool);
    fn draw_button(&mut self, elem_id: u16, text: &str, disabled: bool) -> bool;
    fn draw_toggle(&mut self, elem_id: u16, text: &str, active: bool, disabled: bool) -> Option<bool>;
    fn draw_choice(
        &mut self,
        elem_id: u16,
        text: &str,
        selected: bool,
        disabled: bool,
    ) -> Option<bool>;
    fn draw_gauge(&mut self, text: &str, val: u32, min_v: u32, max_v: u32);
    fn draw_slider(
        &mut self,
        elem_id: u16,
        text: &str,
        val: u16,
        min_v: u16,
        max_v: u16,
        disabled: bool,
    ) -> Option<u16>;
    fn draw_input(
        &mut self,
        elem_id: u16,
        text: &mut String,
        max_len: u16,
        disabled: bool,
    ) -> (bool, bool);
    fn draw_log(&mut self, elem_id: u16, text: &str, max_height: u16, min_height: u16);
    fn draw_divider(&mut self);
    fn draw_group_begin(&mut self, title: &str, cols_or_arg: u16);
    fn draw_group_end(&mut self);
    fn apply_accessibility(&mut self, tooltip: &str, alt_text: &str);
}

pub struct UiHost;

impl UiHost {
    pub fn render_session<B: UiBackend>(backend: &mut B, session: &mut SessionState) {
        let sid = session.session_id;
        let win_title = session.window.title.clone();
        let w_hint = session.window.width_hint;
        let h_hint = session.window.height_hint;

        if !backend.begin_window(sid, &win_title, w_hint, h_hint) {
            backend.end_window();
            return;
        }

        let tab_ids: Vec<u16> = session.tabs.keys().copied().collect();
        let current_active = session.active_tab_id;
        let mut clicked_tab: Option<u16> = None;

        backend.begin_layout_row(TabLayoutMode::Auto, 0, LayoutHint::NewRow);
        for tid in &tab_ids {
            if let Some(tab) = session.tabs.get(tid) {
                let is_active = Some(*tid) == current_active;
                if backend.tab_button(*tid, &tab.title, is_active) && !is_active {
                    clicked_tab = Some(*tid);
                }
            }
        }
        backend.end_layout_row();

        if let Some(new_tid) = clicked_tab {
            session.active_tab_id = Some(new_tid);
            session.push_event(UiEvent {
                session_id: sid,
                tab_id: new_tid,
                elem_id: 0,
                evt_type: THINS_EVT_TAB_SELECT,
                val: new_tid as u32,
                text: String::new(),
            });
        }

        let active_id = match session.active_tab_id {
            Some(id) => id,
            None => {
                backend.end_window();
                return;
            }
        };

        let (tab_mode, tab_arg0, mut elems): (TabLayoutMode, u16, Vec<UiElement>) =
            match session.tabs.get(&active_id) {
                Some(tab) => (
                    tab.layout_mode,
                    tab.layout_arg0,
                    tab.elements.values().cloned().collect(),
                ),
                None => {
                    backend.end_window();
                    return;
                }
            };

        let mut emitted: Vec<UiEvent> = Vec::new();
        let mut updated_elems: Vec<UiElement> = Vec::new();

        for elem in &mut elems {
            if elem.is_hidden() {
                updated_elems.push(elem.clone());
                continue;
            }

            let disabled = elem.is_disabled();
            backend.begin_layout_row(tab_mode, tab_arg0, elem.layout_hint);

            match elem.kind {
                ElementKind::None => {}
                ElementKind::Label => {
                    let shown = if elem.text.is_empty() && !elem.alt_text.is_empty() {
                        elem.alt_text.as_str()
                    } else {
                        elem.text.as_str()
                    };
                    backend.draw_label(shown, disabled);
                }
                ElementKind::Button => {
                    let shown = if elem.text.is_empty() && !elem.alt_text.is_empty() {
                        elem.alt_text.as_str()
                    } else {
                        elem.text.as_str()
                    };
                    if backend.draw_button(elem.elem_id, shown, disabled) && !disabled {
                        emitted.push(UiEvent {
                            session_id: sid,
                            tab_id: active_id,
                            elem_id: elem.elem_id,
                            evt_type: THINS_EVT_CLICK,
                            val: elem.val,
                            text: String::new(),
                        });
                    }
                }
                ElementKind::Toggle => {
                    let cur = elem.val != 0;
                    if let Some(next_val) =
                        backend.draw_toggle(elem.elem_id, &elem.text, cur, disabled)
                    {
                        if !disabled {
                            let v = if next_val { 1u32 } else { 0u32 };
                            elem.val = v;
                            emitted.push(UiEvent {
                                session_id: sid,
                                tab_id: active_id,
                                elem_id: elem.elem_id,
                                evt_type: THINS_EVT_CHANGE,
                                val: v,
                                text: String::new(),
                            });
                        }
                    }
                }
                ElementKind::Choice => {
                    let selected = (elem.aux1 as u32) == elem.val;
                    if let Some(true) =
                        backend.draw_choice(elem.elem_id, &elem.text, selected, disabled)
                    {
                        if !disabled {
                            let choice_idx = elem.aux1 as u32;
                            elem.val = choice_idx;
                            emitted.push(UiEvent {
                                session_id: sid,
                                tab_id: active_id,
                                elem_id: elem.elem_id,
                                evt_type: THINS_EVT_CHANGE,
                                val: choice_idx,
                                text: String::new(),
                            });
                        }
                    }
                }
                ElementKind::Gauge => {
                    let min_v = elem.aux0 as u32;
                    let max_v = elem.aux1 as u32;
                    backend.draw_gauge(&elem.text, elem.val, min_v, max_v);
                }
                ElementKind::Slider => {
                    let cur_v = (elem.val & 0xFFFF) as u16;
                    let min_v = elem.aux0;
                    let max_v = elem.aux1;
                    if let Some(next_v) = backend.draw_slider(
                        elem.elem_id,
                        &elem.text,
                        cur_v,
                        min_v,
                        max_v,
                        disabled,
                    ) {
                        if !disabled && next_v != cur_v {
                            elem.val = next_v as u32;
                            emitted.push(UiEvent {
                                session_id: sid,
                                tab_id: active_id,
                                elem_id: elem.elem_id,
                                evt_type: THINS_EVT_CHANGE,
                                val: next_v as u32,
                                text: String::new(),
                            });
                        }
                    }
                }
                ElementKind::Input => {
                    let max_len = if elem.aux1 == 0 {
                        THINS_MAX_TEXT_BYTES as u16
                    } else {
                        elem.aux1
                    };
                    let (changed, submitted) =
                        backend.draw_input(elem.elem_id, &mut elem.text, max_len, disabled);
                    if !disabled {
                        if changed {
                            emitted.push(UiEvent {
                                session_id: sid,
                                tab_id: active_id,
                                elem_id: elem.elem_id,
                                evt_type: THINS_EVT_CHANGE,
                                val: 0,
                                text: elem.text.clone(),
                            });
                        }
                        if submitted {
                            emitted.push(UiEvent {
                                session_id: sid,
                                tab_id: active_id,
                                elem_id: elem.elem_id,
                                evt_type: THINS_EVT_SUBMIT,
                                val: 0,
                                text: elem.text.clone(),
                            });
                        }
                    }
                }
                ElementKind::Log => {
                    let min_h = (elem.val & 0xFFFF) as u16;
                    let max_h = if elem.aux1 == 0 { 220 } else { elem.aux1 };
                    backend.draw_log(elem.elem_id, &elem.text, max_h, min_h);
                }
                ElementKind::Divider => {
                    backend.draw_divider();
                }
                ElementKind::Group => {
                    if elem.val != 0 {
                        backend.draw_group_begin(&elem.text, elem.aux0);
                    } else {
                        backend.draw_group_end();
                    }
                }
            }

            if !elem.tooltip.is_empty() || !elem.alt_text.is_empty() {
                backend.apply_accessibility(&elem.tooltip, &elem.alt_text);
            }

            backend.end_layout_row();
            updated_elems.push(elem.clone());
        }

        backend.end_window();

        if let Some(tab) = session.tabs.get_mut(&active_id) {
            for e in updated_elems {
                tab.elements.insert(e.elem_id, e);
            }
        }
        for evt in emitted {
            session.push_event(evt);
        }
    }
}