use crate::proto::constants::*;
use crate::state::session::SessionState;
use crate::ui::code_editor::CodeBuffer;
use crate::ui::items::ListTree;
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
    fn tab_close_button(&mut self, _tab_id: u16) -> bool {
        false
    }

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
    fn set_element_style(&mut self, _readonly: bool, _highlight: bool) {}
    fn set_element_password(&mut self, _password: bool) {}
    fn draw_slider_u32(
        &mut self,
        elem_id: u16,
        text: &str,
        val: u32,
        min_v: u32,
        max_v: u32,
        _signed: bool,
        disabled: bool,
    ) -> Option<u32> {
        self.draw_slider(
            elem_id,
            text,
            (val & 0xFFFF) as u16,
            (min_v & 0xFFFF) as u16,
            (max_v & 0xFFFF) as u16,
            disabled,
        )
        .map(|v| v as u32)
    }
    fn draw_textarea(
        &mut self,
        elem_id: u16,
        text: &mut String,
        rows: u16,
        max_len: u16,
        disabled: bool,
    ) -> (bool, bool) {
        let _ = rows;
        self.draw_input(elem_id, text, max_len, disabled)
    }
    fn draw_dropdown(
        &mut self,
        _elem_id: u16,
        _options: &[&str],
        _selected: u32,
        _disabled: bool,
    ) -> Option<u32> {
        None
    }
    fn draw_table(
        &mut self,
        _elem_id: u16,
        _headers: &[&str],
        _rows: &[Vec<&str>],
        _selected_row: Option<usize>,
        _disabled: bool,
    ) -> (Option<usize>, Option<usize>) {
        (None, None)
    }
    fn draw_stepper(
        &mut self,
        _elem_id: u16,
        _text: &str,
        _val: u32,
        _min_v: u32,
        _max_v: u32,
        _step: u32,
        _signed: bool,
        _disabled: bool,
    ) -> Option<u32> {
        None
    }
    fn draw_checkbox(
        &mut self,
        elem_id: u16,
        text: &str,
        checked: bool,
        disabled: bool,
    ) -> Option<bool> {
        self.draw_toggle(elem_id, text, checked, disabled)
    }
    fn draw_spacer(&mut self, _px: u16) {}
    fn draw_scroll_begin(&mut self, _elem_id: u16, _max_height_px: u16) {}
    fn draw_scroll_end(&mut self) {}
    fn draw_tooltip(&mut self, text: &str) {
        self.apply_accessibility(text, text);
    }
    fn apply_elem_context_menu(
        &mut self,
        _tab_id: u16,
        _elem_id: u16,
        _entries: &[crate::ui::items::MenuEntry],
    ) -> Option<u16> {
        None
    }
    fn draw_code(&mut self, _buf: &mut CodeBuffer, _disabled: bool, _readonly: bool) {}
    fn draw_list(&mut self, _tab_id: u16, _elem_id: u16, _tree: &mut ListTree, _disabled: bool) {}
    fn now_ms(&self) -> u64 {
        0
    }
    fn last_code_visible_lines(&self) -> u16 {
        0
    }
}

/// Default visible pixel height for `THINS_TYPE_LOG` elements.
/// `elem.aux1` specifies max retained bytes, not pixel height.
pub const THINS_DEFAULT_LOG_HEIGHT_PX: u16 = 220;

pub struct UiHost;

/// Returns the effective layout hint for an element. Under `AUTO`, gauges,
/// dividers, and logs default to `FULL_WIDTH`.
pub fn effective_layout_hint(kind: ElementKind, hint: LayoutHint) -> LayoutHint {
    if hint == LayoutHint::Auto
        && matches!(
            kind,
            ElementKind::Gauge
                | ElementKind::Divider
                | ElementKind::Log
                | ElementKind::Code
                | ElementKind::List
                | ElementKind::TextArea
                | ElementKind::Table
                | ElementKind::Scroll
        )
    {
        LayoutHint::FullWidth
    } else {
        hint
    }
}

/// Groups visible elements into rows according to `mode` and `arg0`.
/// Each entry contains `(row_hint, element_indices)`.
pub fn plan_layout_rows(
    mode: TabLayoutMode,
    arg0: u16,
    elems: &[UiElement],
) -> Vec<(LayoutHint, Vec<usize>)> {
    let mut rows: Vec<(LayoutHint, Vec<usize>)> = Vec::new();
    let max_cols = arg0.max(1) as usize;

    for (idx, elem) in elems.iter().enumerate() {
        if elem.is_hidden() {
            continue;
        }
        let hint = effective_layout_hint(elem.kind, elem.layout_hint);

        if elem.kind == ElementKind::Group || elem.kind == ElementKind::Scroll {
            rows.push((LayoutHint::FullWidth, vec![idx]));
            continue;
        }

        match mode {
            TabLayoutMode::Rows => {
                rows.push((LayoutHint::FullWidth, vec![idx]));
            }
            TabLayoutMode::Cols => match hint {
                LayoutHint::FullWidth => rows.push((LayoutHint::FullWidth, vec![idx])),
                LayoutHint::NewRow => rows.push((LayoutHint::NewRow, vec![idx])),
                LayoutHint::Auto | LayoutHint::Compact => {
                    let can_append = rows.last().is_some_and(|(row_hint, items)| {
                        *row_hint != LayoutHint::FullWidth
                            && items.len() < max_cols
                            && elems[items[0]].kind != ElementKind::Group
                    });
                    if can_append {
                        rows.last_mut().unwrap().1.push(idx);
                    } else {
                        rows.push((hint, vec![idx]));
                    }
                }
            },
            TabLayoutMode::Auto => match hint {
                LayoutHint::FullWidth => rows.push((LayoutHint::FullWidth, vec![idx])),
                LayoutHint::NewRow => rows.push((LayoutHint::NewRow, vec![idx])),
                LayoutHint::Auto | LayoutHint::Compact => {
                    let can_append = rows.last().is_some_and(|(row_hint, items)| {
                        *row_hint != LayoutHint::FullWidth
                            && elems[items[0]].kind != ElementKind::Group
                    });
                    if can_append {
                        rows.last_mut().unwrap().1.push(idx);
                    } else {
                        rows.push((hint, vec![idx]));
                    }
                }
            },
        }
    }

    rows
}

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
        let mut closed_tabs: Vec<u16> = Vec::new();

        backend.begin_layout_row(TabLayoutMode::Auto, 0, LayoutHint::NewRow);
        for tid in &tab_ids {
            if let Some(tab) = session.tabs.get(tid) {
                let is_active = Some(*tid) == current_active;
                let shown_title = if tab.is_modified() {
                    format!("{} *", tab.title)
                } else {
                    tab.title.clone()
                };
                if backend.tab_button(*tid, &shown_title, is_active) && !is_active {
                    clicked_tab = Some(*tid);
                }
                if tab.is_closable() && backend.tab_close_button(*tid) {
                    closed_tabs.push(*tid);
                }
            }
        }
        backend.end_layout_row();

        for tid in closed_tabs {
            session.push_event(UiEvent {
                session_id: sid,
                tab_id: tid,
                elem_id: 0,
                evt_type: THINS_EVT_TAB_CLOSE,
                val: tid as u32,
                text: String::new(),
            });
        }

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

        let tabs_to_render: Vec<u16> = match &session.dock_layout {
            Some(layout) => {
                let resolved = layout.resolve(&tab_ids, session.active_tab_id);
                let shown = resolved.shown_tabs();
                if shown.is_empty() {
                    match session.active_tab_id {
                        Some(id) => vec![id],
                        None => {
                            backend.end_window();
                            return;
                        }
                    }
                } else {
                    shown
                }
            }
            None => match session.active_tab_id {
                Some(id) => vec![id],
                None => {
                    backend.end_window();
                    return;
                }
            },
        };

        for active_id in tabs_to_render {
            Self::render_tab(backend, session, sid, active_id);
        }

        backend.end_window();
    }

    pub fn render_tab<B: UiBackend>(
        backend: &mut B,
        session: &mut SessionState,
        sid: u16,
        active_id: u16,
    ) {
        let (tab_mode, tab_arg0, mut elems): (TabLayoutMode, u16, Vec<UiElement>) =
            match session.tabs.get(&active_id) {
                Some(tab) => (tab.layout_mode, tab.layout_arg0, tab.ordered_elements()),
                None => return,
            };

        let mut emitted: Vec<UiEvent> = Vec::new();
        let mut choice_updates: Vec<(usize, u32)> = Vec::new();
        let mut group_stack: Vec<(TabLayoutMode, u16)> = Vec::new();
        let mut scroll_depth: usize = 0;

        // Partition the flat display list at GROUP/SCROLL open/close markers so each
        // contiguous range uses the enclosing group's layout mode/arg0.
        let mut cursor = 0usize;
        while cursor < elems.len() {
            if elems[cursor].is_hidden() {
                cursor += 1;
                continue;
            }
            if elems[cursor].kind == ElementKind::Scroll {
                let is_open = elems[cursor].val != 0;
                if is_open {
                    let max_h = if elems[cursor].aux0 == 0 {
                        240
                    } else {
                        elems[cursor].aux0
                    };
                    backend.draw_scroll_begin(elems[cursor].elem_id, max_h);
                    scroll_depth += 1;
                } else if scroll_depth > 0 {
                    backend.draw_scroll_end();
                    scroll_depth -= 1;
                }
                cursor += 1;
                continue;
            }
            if elems[cursor].kind == ElementKind::Group {
                let is_open = elems[cursor].val != 0;
                let title = elems[cursor].text.clone();
                let aux0 = elems[cursor].aux0;
                let has_a11y = !elems[cursor].tooltip.is_empty() || !elems[cursor].alt_text.is_empty();
                if is_open {
                    let (parent_mode, parent_arg0) = group_stack
                        .last()
                        .copied()
                        .unwrap_or((tab_mode, tab_arg0));
                    let (child_mode, child_arg0) = if aux0 >= 2 {
                        (TabLayoutMode::Cols, aux0)
                    } else {
                        (parent_mode, parent_arg0)
                    };
                    backend.draw_group_begin(&title, aux0);
                    if has_a11y {
                        backend.apply_accessibility(&elems[cursor].tooltip, &elems[cursor].alt_text);
                    }
                    group_stack.push((child_mode, child_arg0));
                } else if group_stack.pop().is_some() {
                    backend.draw_group_end();
                }
                cursor += 1;
                continue;
            }

            let start = cursor;
            while cursor < elems.len()
                && (elems[cursor].is_hidden()
                    || !matches!(elems[cursor].kind, ElementKind::Group | ElementKind::Scroll))
            {
                cursor += 1;
            }
            let (cur_mode, cur_arg0) = group_stack
                .last()
                .copied()
                .unwrap_or((tab_mode, tab_arg0));
            let rows = plan_layout_rows(cur_mode, cur_arg0, &elems[start..cursor]);

            for (row_hint, rel_indices) in rows {
                backend.begin_layout_row(cur_mode, cur_arg0, row_hint);
                for rel_idx in rel_indices {
                    let idx = start + rel_idx;
                    let elem = &mut elems[idx];
                    let disabled = elem.is_disabled();
                    let readonly = elem.is_readonly();
                    let highlight = elem.is_highlight();
                    let password = elem.is_password();
                    let signed = elem.is_signed();
                    let can_mutate = !disabled && !readonly;
                    backend.set_element_style(readonly, highlight);
                    backend.set_element_password(password);

                    match elem.kind {
                        ElementKind::None | ElementKind::Group | ElementKind::Scroll => {}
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
                                if can_mutate {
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
                                if can_mutate {
                                    let choice_idx = elem.aux1 as u32;
                                    choice_updates.push((idx, choice_idx));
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
                            let (min_v, max_v) = if elem.has_ext_range {
                                (elem.min_v, elem.max_v)
                            } else {
                                (elem.aux0 as u32, elem.aux1 as u32)
                            };
                            backend.draw_gauge(&elem.text, elem.val, min_v, max_v);
                        }
                        ElementKind::Slider => {
                            if elem.has_ext_range {
                                let cur_v = elem.val;
                                if let Some(next_v) = backend.draw_slider_u32(
                                    elem.elem_id,
                                    &elem.text,
                                    cur_v,
                                    elem.min_v,
                                    elem.max_v,
                                    signed,
                                    disabled,
                                ) {
                                    if can_mutate && next_v != cur_v {
                                        elem.val = next_v;
                                        emitted.push(UiEvent {
                                            session_id: sid,
                                            tab_id: active_id,
                                            elem_id: elem.elem_id,
                                            evt_type: THINS_EVT_CHANGE,
                                            val: next_v,
                                            text: String::new(),
                                        });
                                    }
                                }
                            } else {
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
                                    if can_mutate && next_v != cur_v {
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
                        }
                        ElementKind::Input => {
                            let max_len = if elem.aux1 == 0 {
                                if session.ui_advanced {
                                    THINS_ADV_MAX_TEXT_BYTES as u16
                                } else {
                                    THINS_MAX_TEXT_BYTES as u16
                                }
                            } else {
                                elem.aux1
                            };
                            let prev_text = if readonly {
                                Some(elem.text.clone())
                            } else {
                                None
                            };
                            let (changed, submitted) =
                                backend.draw_input(elem.elem_id, &mut elem.text, max_len, disabled);
                            if let Some(orig) = prev_text {
                                elem.text = orig;
                            }
                            if can_mutate {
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
                        ElementKind::TextArea => {
                            let max_len = if elem.aux1 == 0 {
                                THINS_ADV_MAX_TEXT_BYTES as u16
                            } else {
                                elem.aux1
                            };
                            let rows = elem.aux0.max(3);
                            let prev_text = if readonly {
                                Some(elem.text.clone())
                            } else {
                                None
                            };
                            let (changed, submitted) = backend.draw_textarea(
                                elem.elem_id,
                                &mut elem.text,
                                rows,
                                max_len,
                                disabled,
                            );
                            if let Some(orig) = prev_text {
                                elem.text = orig;
                            }
                            if can_mutate {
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
                        ElementKind::Dropdown => {
                            let options: Vec<&str> = elem.text.split('\n').collect();
                            if let Some(next_idx) = backend.draw_dropdown(
                                elem.elem_id,
                                &options,
                                elem.val,
                                disabled,
                            ) {
                                if can_mutate && next_idx != elem.val {
                                    elem.val = next_idx;
                                    emitted.push(UiEvent {
                                        session_id: sid,
                                        tab_id: active_id,
                                        elem_id: elem.elem_id,
                                        evt_type: THINS_EVT_CHANGE,
                                        val: next_idx,
                                        text: options
                                            .get(next_idx as usize)
                                            .copied()
                                            .unwrap_or("")
                                            .to_string(),
                                    });
                                }
                            }
                        }
                        ElementKind::Table => {
                            let lines: Vec<&str> = elem.text.split('\n').collect();
                            let has_header = (elem.aux0 & 1) != 0;
                            let (headers, data_lines): (Vec<&str>, &[&str]) =
                                if has_header && !lines.is_empty() {
                                    (lines[0].split('\t').collect(), &lines[1..])
                                } else {
                                    (Vec::new(), &lines[..])
                                };
                            let rows: Vec<Vec<&str>> = data_lines
                                .iter()
                                .filter(|l| !l.is_empty() || !headers.is_empty())
                                .map(|l| l.split('\t').collect())
                                .collect();
                            let sel = if (elem.val as usize) < rows.len() {
                                Some(elem.val as usize)
                            } else {
                                None
                            };
                            let (clicked_row, activated_row) = backend.draw_table(
                                elem.elem_id,
                                &headers,
                                &rows,
                                sel,
                                disabled,
                            );
                            if can_mutate {
                                if let Some(r) = clicked_row {
                                    elem.val = r as u32;
                                    emitted.push(UiEvent {
                                        session_id: sid,
                                        tab_id: active_id,
                                        elem_id: elem.elem_id,
                                        evt_type: THINS_EVT_CHANGE,
                                        val: r as u32,
                                        text: String::new(),
                                    });
                                }
                                if let Some(r) = activated_row {
                                    elem.val = r as u32;
                                    emitted.push(UiEvent {
                                        session_id: sid,
                                        tab_id: active_id,
                                        elem_id: elem.elem_id,
                                        evt_type: THINS_EVT_SUBMIT,
                                        val: r as u32,
                                        text: String::new(),
                                    });
                                }
                            }
                        }
                        ElementKind::Stepper => {
                            let (min_v, max_v, step) = if elem.has_ext_range {
                                (elem.min_v, elem.max_v, elem.step.max(1))
                            } else {
                                (elem.aux0 as u32, elem.aux1 as u32, 1)
                            };
                            if let Some(next_v) = backend.draw_stepper(
                                elem.elem_id,
                                &elem.text,
                                elem.val,
                                min_v,
                                max_v,
                                step,
                                signed,
                                disabled,
                            ) {
                                if can_mutate && next_v != elem.val {
                                    elem.val = next_v;
                                    emitted.push(UiEvent {
                                        session_id: sid,
                                        tab_id: active_id,
                                        elem_id: elem.elem_id,
                                        evt_type: THINS_EVT_CHANGE,
                                        val: next_v,
                                        text: String::new(),
                                    });
                                }
                            }
                        }
                        ElementKind::Checkbox => {
                            let cur = elem.val != 0;
                            if let Some(next_val) =
                                backend.draw_checkbox(elem.elem_id, &elem.text, cur, disabled)
                            {
                                if can_mutate {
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
                        ElementKind::Spacer => {
                            backend.draw_spacer((elem.val & 0xFFFF) as u16);
                        }
                        ElementKind::Tooltip => {
                            let tip = if !elem.tooltip.is_empty() {
                                elem.tooltip.as_str()
                            } else {
                                elem.text.as_str()
                            };
                            backend.draw_tooltip(tip);
                        }
                        ElementKind::Log => {
                            let min_h = (elem.val & 0xFFFF) as u16;
                            backend.draw_log(
                                elem.elem_id,
                                &elem.text,
                                THINS_DEFAULT_LOG_HEIGHT_PX,
                                min_h,
                            );
                        }
                        ElementKind::Divider => {
                            backend.draw_divider();
                        }
                        ElementKind::Code => {
                            let buf = session.code_buffers.get_or_create(active_id, elem.elem_id);
                            backend.draw_code(buf, disabled, readonly);
                            session
                                .pending_code_events
                                .extend(buf.pending_code_events.drain(..));
                            for line_no in buf.pending_margin_clicks.drain(..) {
                                session
                                    .pending_item_events
                                    .push_back(crate::ui::items::ItemEvtMsg {
                                        tab_id: active_id,
                                        elem_id: elem.elem_id,
                                        kind: THINS_ITEM_EVT_MARGIN_CLICK,
                                        entry_id: 0,
                                        item: line_no,
                                    });
                            }
                            let now_ms = backend.now_ms();
                            let vis_lines = backend.last_code_visible_lines();
                            if let Some(st) = buf.take_state_if_due(now_ms, vis_lines) {
                                session.pending_code_states.push_back(st);
                            }
                        }
                        ElementKind::List => {
                            let tree = session.lists.get_or_create(active_id, elem.elem_id);
                            backend.draw_list(active_id, elem.elem_id, tree, disabled);
                            session
                                .pending_item_events
                                .extend(tree.pending_events.drain(..));
                        }
                    }

                    if !elem.tooltip.is_empty() || !elem.alt_text.is_empty() {
                        backend.apply_accessibility(&elem.tooltip, &elem.alt_text);
                    }
                    if let Some(menu_entries) = session.menus.get(active_id, elem.elem_id, 0) {
                        if let Some(entry_id) =
                            backend.apply_elem_context_menu(active_id, elem.elem_id, menu_entries)
                        {
                            session
                                .pending_item_events
                                .push_back(crate::ui::items::ItemEvtMsg {
                                    tab_id: active_id,
                                    elem_id: elem.elem_id,
                                    kind: THINS_ITEM_EVT_MENU,
                                    entry_id,
                                    item: elem.elem_id as u32,
                                });
                        }
                    }
                    backend.set_element_password(false);
                    backend.set_element_style(false, false);
                }
                backend.end_layout_row();
            }
        }

        // Auto-close any groups or scroll containers left open at the end of the display list.
        while group_stack.pop().is_some() {
            backend.draw_group_end();
        }
        while scroll_depth > 0 {
            backend.draw_scroll_end();
            scroll_depth -= 1;
        }

        // Apply exclusive CHOICE selection across contiguous CHOICE elements.
        for (clicked_idx, choice_idx) in choice_updates {
            let mut j = clicked_idx;
            loop {
                if elems[j].kind != ElementKind::Choice {
                    break;
                }
                elems[j].val = choice_idx;
                if j == 0 {
                    break;
                }
                j -= 1;
            }
            let mut k = clicked_idx + 1;
            while k < elems.len() && elems[k].kind == ElementKind::Choice {
                elems[k].val = choice_idx;
                k += 1;
            }
        }

        if let Some(tab) = session.tabs.get_mut(&active_id) {
            for e in elems {
                tab.elements.insert(e.elem_id, e);
            }
        }
        for evt in emitted {
            session.push_event(evt);
        }
    }
}