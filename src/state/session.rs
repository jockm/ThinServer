use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;

use crate::policy::guard::PolicyGuard;
use crate::proto::codec::ElementRecord;
use crate::proto::constants::*;
use crate::ui::code_editor::{CodeBufferStore, CodeEditMsg, CodeStateMsg};
use crate::ui::dock::DockLayout;
use crate::ui::items::{ItemEvtMsg, KeyShortcut, ListStore, MenuStore};
use crate::ui::types::{TabLayoutMode, UiElement, UiEvent, UiTab, UiWindow};

pub const THINS_TAB_FLAG_SELECT_NOW: u16 = 1 << 0;
pub const THINS_TAB_FLAG_CLEAR_EXISTING: u16 = 1 << 1;

pub const THINS_ELEM_UPD_TEXT: u16 = 1 << 0;
pub const THINS_ELEM_UPD_VAL: u16 = 1 << 1;
pub const THINS_ELEM_UPD_FLAGS: u16 = 1 << 2;
pub const THINS_ELEM_UPD_AUX: u16 = 1 << 3;

fn effective_log_cap(aux1: u16) -> usize {
    if aux1 == 0 {
        THINS_LOG_HARD_MAX_BYTES
    } else {
        (aux1 as usize).min(THINS_LOG_HARD_MAX_BYTES)
    }
}

fn trim_to_cap(buf: &mut String, cap: usize) {
    if buf.len() > cap {
        let drop_len = buf.len() - cap;
        let mut cut = drop_len;
        while cut < buf.len() && !buf.is_char_boundary(cut) {
            cut += 1;
        }
        buf.drain(..cut);
    }
}

#[derive(Debug, Clone)]
pub struct SessionState {
    pub session_id: u16,
    pub owner_ip: Ipv4Addr,
    pub reply_port: u16,
    pub window: UiWindow,
    pub tabs: BTreeMap<u16, UiTab>,
    pub active_tab_id: Option<u16>,
    pub pending_events: VecDeque<UiEvent>,
    pub code_buffers: CodeBufferStore,
    pub dock_layout: Option<DockLayout>,
    pub initial_dock_layout: Option<DockLayout>,
    pub dock_revision: u64,
    pub lists: ListStore,
    pub menus: MenuStore,
    pub shortcuts: Vec<KeyShortcut>,
    pub pending_item_events: VecDeque<ItemEvtMsg>,
    pub pending_layout_event: Option<DockLayout>,
    pub pending_code_events: VecDeque<CodeEditMsg>,
    pub pending_code_states: VecDeque<CodeStateMsg>,
}

impl SessionState {
    pub fn new(
        session_id: u16,
        owner_ip: Ipv4Addr,
        reply_port: u16,
        title: String,
        flags: u16,
        width_hint: u16,
        height_hint: u16,
    ) -> Self {
        let mut tabs = BTreeMap::new();
        let default_tab_id = 1u16;
        tabs.insert(
            default_tab_id,
            UiTab::new(
                default_tab_id,
                "Main".to_string(),
                0,
                TabLayoutMode::Auto,
                0,
            ),
        );

        Self {
            session_id,
            owner_ip,
            reply_port,
            window: UiWindow {
                title,
                flags,
                width_hint,
                height_hint,
            },
            tabs,
            active_tab_id: Some(default_tab_id),
            pending_events: VecDeque::new(),
            code_buffers: CodeBufferStore::new(),
            dock_layout: None,
            initial_dock_layout: None,
            dock_revision: 0,
            lists: ListStore::new(),
            menus: MenuStore::default(),
            shortcuts: Vec::new(),
            pending_item_events: VecDeque::new(),
            pending_layout_event: None,
            pending_code_events: VecDeque::new(),
            pending_code_states: VecDeque::new(),
        }
    }

    pub fn upsert_tab(
        &mut self,
        policy: &PolicyGuard,
        tab_id: u16,
        title: String,
        flags: u16,
        layout_mode: TabLayoutMode,
        layout_arg0: u16,
    ) -> Result<(), u16> {
        if tab_id == 0 {
            return Err(THINS_ERR_BAD_ID);
        }

        if let Some(existing) = self.tabs.get_mut(&tab_id) {
            if !title.is_empty() {
                existing.title = title;
            }
            existing.flags = flags;
            existing.layout_mode = layout_mode;
            existing.layout_arg0 = layout_arg0;
            if (flags & THINS_TAB_FLAG_CLEAR_EXISTING) != 0 {
                existing.elements.clear();
            }
        } else {
            policy.check_tab_count(self.tabs.len())?;
            let mut tab = UiTab::new(tab_id, title, flags, layout_mode, layout_arg0);
            if (flags & THINS_TAB_FLAG_CLEAR_EXISTING) != 0 {
                tab.elements.clear();
            }
            self.tabs.insert(tab_id, tab);
        }

        if (flags & THINS_TAB_FLAG_SELECT_NOW) != 0 || self.active_tab_id.is_none() {
            self.active_tab_id = Some(tab_id);
        }

        Ok(())
    }

    pub fn select_tab(&mut self, tab_id: u16) -> Result<(), u16> {
        if self.tabs.contains_key(&tab_id) {
            self.active_tab_id = Some(tab_id);
            Ok(())
        } else {
            Err(THINS_ERR_BAD_ID)
        }
    }

    pub fn close_tab(&mut self, tab_id: u16) -> Result<(), u16> {
        if self.tabs.remove(&tab_id).is_none() {
            return Err(THINS_ERR_BAD_ID);
        }
        self.code_buffers.remove_tab(tab_id);
        self.lists.remove_tab(tab_id);
        self.menus.remove_tab(tab_id);
        if self.active_tab_id == Some(tab_id) {
            self.active_tab_id = self.tabs.keys().next().copied();
        }
        Ok(())
    }

    fn tab_mut(&mut self, tab_id: u16) -> Result<&mut UiTab, u16> {
        let target_id = if tab_id == 0 {
            self.active_tab_id.ok_or(THINS_ERR_BAD_ID)?
        } else {
            tab_id
        };
        self.tabs.get_mut(&target_id).ok_or(THINS_ERR_BAD_ID)
    }

    pub fn set_display_list(
        &mut self,
        policy: &PolicyGuard,
        tab_id: u16,
        layout_mode: TabLayoutMode,
        layout_arg0: u16,
        records: Vec<ElementRecord>,
    ) -> Result<(), u16> {
        policy.check_elem_count(0, records.len())?;

        let mut parsed = Vec::with_capacity(records.len());
        for rec in records {
            parsed.push((rec.elem_id, UiElement::from_record(rec)?));
        }

        let tab = self.tab_mut(tab_id)?;
        tab.layout_mode = layout_mode;
        tab.layout_arg0 = layout_arg0;
        tab.elements.clear();
        tab.element_order.clear();
        for (eid, elem) in parsed {
            if !tab.elements.contains_key(&eid) {
                tab.element_order.push(eid);
            }
            tab.elements.insert(eid, elem);
        }
        Ok(())
    }

    pub fn clear_display_list(&mut self, tab_id: u16) -> Result<(), u16> {
        let tab = self.tab_mut(tab_id)?;
        tab.elements.clear();
        tab.element_order.clear();
        self.code_buffers.remove_tab(tab_id);
        self.lists.remove_tab(tab_id);
        self.menus.remove_tab(tab_id);
        Ok(())
    }

    pub fn upsert_element(
        &mut self,
        policy: &PolicyGuard,
        tab_id: u16,
        record: ElementRecord,
    ) -> Result<(), u16> {
        let elem = UiElement::from_record(record)?;
        let tab = self.tab_mut(tab_id)?;
        let exists = tab.elements.contains_key(&elem.elem_id);
        if !exists {
            policy.check_elem_count(tab.elements.len(), 1)?;
            tab.element_order.push(elem.elem_id);
        }
        let mut elem = elem;
        if elem.kind == crate::ui::types::ElementKind::Log {
            let cap = effective_log_cap(elem.aux1);
            trim_to_cap(&mut elem.text, cap);
        }
        tab.elements.insert(elem.elem_id, elem);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_element(
        &mut self,
        tab_id: u16,
        elem_id: u16,
        update_mask: u16,
        val: u32,
        aux0: u16,
        aux1: u16,
        elem_flags: u16,
        text: Option<String>,
    ) -> Result<(), u16> {
        let tab = self.tab_mut(tab_id)?;
        let elem = tab.elements.get_mut(&elem_id).ok_or(THINS_ERR_BAD_ID)?;

        if (update_mask & THINS_ELEM_UPD_VAL) != 0 {
            elem.val = val;
        }
        if (update_mask & THINS_ELEM_UPD_AUX) != 0 {
            elem.aux0 = aux0;
            elem.aux1 = aux1;
        }
        if (update_mask & THINS_ELEM_UPD_FLAGS) != 0 {
            elem.flags = elem_flags;
        }
        let is_log = elem.kind == crate::ui::types::ElementKind::Log;
        let log_op = if (update_mask & THINS_ELEM_UPD_AUX) != 0 {
            aux0
        } else {
            elem.aux0
        };
        if is_log && (update_mask & THINS_ELEM_UPD_AUX) != 0 && aux1 != 0 {
            elem.aux1 = aux1.min(THINS_LOG_HARD_MAX_BYTES as u16);
        }
        let log_cap = if is_log {
            effective_log_cap(elem.aux1)
        } else {
            usize::MAX
        };

        if (update_mask & THINS_ELEM_UPD_TEXT) != 0 {
            if let Some(t) = text {
                if is_log && log_op == THINS_LOG_APPEND {
                    if !elem.text.is_empty() && !elem.text.ends_with('\n') {
                        elem.text.push('\n');
                    }
                    elem.text.push_str(&t);
                    trim_to_cap(&mut elem.text, log_cap);
                } else {
                    elem.text = t;
                    if is_log {
                        trim_to_cap(&mut elem.text, log_cap);
                    }
                }
            }
        }
        if is_log && log_op == THINS_LOG_CLEAR {
            elem.text.clear();
        }
        Ok(())
    }

    pub fn delete_elements(&mut self, tab_id: u16, elem_ids: &[u16]) -> Result<(), u16> {
        let tab = self.tab_mut(tab_id)?;
        for &eid in elem_ids {
            tab.elements.remove(&eid);
        }
        tab.element_order.retain(|id| !elem_ids.contains(id));
        for &eid in elem_ids {
            self.code_buffers.remove_elem(tab_id, eid);
            self.lists.remove_elem(tab_id, eid);
        }
        Ok(())
    }

    pub fn push_event(&mut self, event: UiEvent) {
        self.pending_events.push_back(event);
    }

    pub fn set_dock_layout(&mut self, layout: DockLayout) {
        if self.initial_dock_layout.is_none() || layout.layout_no == 0 {
            self.initial_dock_layout = Some(layout.clone());
        }
        self.dock_layout = Some(layout);
        self.dock_revision = self.dock_revision.wrapping_add(1);
    }

    pub fn reset_dock_layout(&mut self) -> bool {
        if let Some(init) = self.initial_dock_layout.clone() {
            self.dock_layout = Some(init);
            self.dock_revision = self.dock_revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    pub fn pop_event(&mut self) -> Option<UiEvent> {
        self.pending_events.pop_front()
    }
}

pub struct SessionStore {
    pub sessions: BTreeMap<u16, SessionState>,
}

impl SessionStore {
    pub fn new() -> Self {
        Self {
            sessions: BTreeMap::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_session(
        &mut self,
        policy: &mut PolicyGuard,
        ip: Ipv4Addr,
        reply_port: u16,
        session_id: u16,
        session_flags: u16,
        width_hint: u16,
        height_hint: u16,
        title: String,
        now_ms: u64,
    ) -> Result<(), u16> {
        policy.open_or_claim_session(ip, reply_port, session_id, session_flags, now_ms)?;
        let state = SessionState::new(
            session_id,
            ip,
            reply_port,
            title,
            session_flags,
            width_hint,
            height_hint,
        );
        self.sessions.insert(session_id, state);
        Ok(())
    }

    pub fn close_session(
        &mut self,
        policy: &mut PolicyGuard,
        ip: Ipv4Addr,
        reply_port: u16,
        session_id: u16,
        now_ms: u64,
    ) -> Result<(), u16> {
        policy.close_session(ip, reply_port, session_id, now_ms)?;
        self.sessions.remove(&session_id);
        Ok(())
    }

    pub fn get_active_mut(
        &mut self,
        policy: &mut PolicyGuard,
        ip: Ipv4Addr,
        reply_port: u16,
        session_id: u16,
        now_ms: u64,
    ) -> Result<&mut SessionState, u16> {
        policy.touch_and_verify_session(ip, reply_port, session_id, now_ms)?;
        let sess = self.sessions.get_mut(&session_id).ok_or(THINS_ERR_NO_SESSION)?;
        if reply_port != 0 {
            sess.reply_port = reply_port;
        }
        Ok(sess)
    }

    pub fn remove_sessions(&mut self, ids: &[u16]) {
        for sid in ids {
            self.sessions.remove(sid);
        }
    }
}
