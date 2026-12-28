//! Tree/list (`THINS_TYPE_LIST`), context menu (`MENU_SET`/`ITEM_EVT`), and
//! keyboard shortcut (`KEYS_SET`/`THINS_EVT_KEY`) models and codecs.

use std::collections::{BTreeMap, HashMap};

use crate::proto::codec::{Cursor, Writer};
use crate::proto::constants::*;

// ---------------------------------------------------------------------------
// Step 25: Tree / List (`LIST_ROWS`, `LIST_REMOVE`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRow {
    pub row_id: u32,
    pub parent: u32,
    pub after: u32,
    pub flags: u16,
    pub icon: u16,
    pub menu_no: u16,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRowsMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub flags: u16,
    pub rows: Vec<ListRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRemoveMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub row_ids: Vec<u32>,
}

pub fn encode_list_rows(msg: &ListRowsMsg) -> Result<Vec<u8>, u16> {
    let count = u16::try_from(msg.rows.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(8 + msg.rows.len() * 32);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.flags);
    w.write_u16(count);
    for row in &msg.rows {
        let raw = row.text.as_bytes();
        if raw.len() > THINS_LIST_MAX_ROW_TEXT_BYTES {
            return Err(THINS_ERR_BAD_PACKET);
        }
        w.write_u32_words(row.row_id);
        w.write_u32_words(row.parent);
        w.write_u32_words(row.after);
        w.write_u16(row.flags);
        w.write_u16(row.icon);
        w.write_u16(row.menu_no);
        w.write_u16(raw.len() as u16);
        w.write_padded_bytes(raw);
    }
    Ok(w.into_bytes())
}

pub fn decode_list_rows(payload: &[u8]) -> Result<ListRowsMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let flags = c.read_u16()?;
    let count = c.read_u16()? as usize;
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        let row_id = c.read_u32_words()?;
        let parent = c.read_u32_words()?;
        let after = c.read_u32_words()?;
        let rflags = c.read_u16()?;
        let icon = c.read_u16()?;
        let menu_no = c.read_u16()?;
        let text_len = c.read_u16()? as usize;
        let text = c.read_padded_string(text_len, THINS_LIST_MAX_ROW_TEXT_BYTES)?;
        rows.push(ListRow {
            row_id,
            parent,
            after,
            flags: rflags,
            icon,
            menu_no,
            text,
        });
    }
    Ok(ListRowsMsg {
        tab_id,
        elem_id,
        flags,
        rows,
    })
}

pub fn encode_list_remove(msg: &ListRemoveMsg) -> Result<Vec<u8>, u16> {
    let count = u16::try_from(msg.row_ids.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(8 + msg.row_ids.len() * 4);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(count);
    w.write_u16(0);
    for &rid in &msg.row_ids {
        w.write_u32_words(rid);
    }
    Ok(w.into_bytes())
}

pub fn decode_list_remove(payload: &[u8]) -> Result<ListRemoveMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let count = c.read_u16()? as usize;
    let _reserved = c.read_u16()?;
    let mut row_ids = Vec::with_capacity(count);
    for _ in 0..count {
        row_ids.push(c.read_u32_words()?);
    }
    Ok(ListRemoveMsg {
        tab_id,
        elem_id,
        row_ids,
    })
}

/// Tree-structured list state supporting up to 4,096 rows while preserving
/// selection and scroll offset across row updates.
#[derive(Debug, Default, Clone)]
pub struct ListTree {
    pub rows: HashMap<u32, ListRow>,
    pub children: HashMap<u32, Vec<u32>>,
    pub selected_row: Option<u32>,
    pub scroll_offset_px: f32,
    pub pending_events: Vec<ItemEvtMsg>,
}

impl ListTree {
    pub fn apply_rows(&mut self, msg: &ListRowsMsg) -> Result<(), u16> {
        if (msg.flags & THINS_LIST_FLAG_CLEAR_FIRST) != 0 {
            self.rows.clear();
            self.children.clear();
        }
        for row in &msg.rows {
            if row.row_id == 0 {
                return Err(THINS_ERR_BAD_ID);
            }
            if row.parent != 0 && !self.rows.contains_key(&row.parent) {
                return Err(THINS_ERR_BAD_ID);
            }
            if row.after != 0 && !self.rows.contains_key(&row.after) {
                return Err(THINS_ERR_BAD_ID);
            }

            let exists = self.rows.contains_key(&row.row_id);
            if !exists && self.rows.len() >= THINS_LIST_MAX_ROWS {
                return Err(THINS_ERR_QUOTA_EXCEEDED);
            }

            // If updating an existing row, remove from its previous parent's child list.
            if let Some(prev) = self.rows.get(&row.row_id) {
                let prev_parent = prev.parent;
                if let Some(list) = self.children.get_mut(&prev_parent) {
                    list.retain(|&id| id != row.row_id);
                }
            }

            let siblings = self.children.entry(row.parent).or_default();
            if row.after == 0 {
                siblings.insert(0, row.row_id);
            } else if let Some(pos) = siblings.iter().position(|&id| id == row.after) {
                siblings.insert(pos + 1, row.row_id);
            } else {
                return Err(THINS_ERR_BAD_ID);
            }

            if (row.flags & THINS_LIST_ROW_SELECTED) != 0 {
                self.selected_row = Some(row.row_id);
            }

            self.rows.insert(row.row_id, row.clone());
        }
        Ok(())
    }

    /// Removes each row id and its entire subtree.
    pub fn remove_subtrees(&mut self, row_ids: &[u32]) {
        let mut stack: Vec<u32> = row_ids.to_vec();
        while let Some(rid) = stack.pop() {
            if let Some(kids) = self.children.remove(&rid) {
                stack.extend(kids);
            }
            if let Some(removed) = self.rows.remove(&rid) {
                if let Some(sibs) = self.children.get_mut(&removed.parent) {
                    sibs.retain(|&id| id != rid);
                }
                if self.selected_row == Some(rid) {
                    self.selected_row = None;
                }
            }
        }
    }

    /// Returns flattened `(row_id, depth)` pairs respecting expanded state.
    pub fn visible_rows(&self) -> Vec<(u32, usize)> {
        let mut out = Vec::with_capacity(self.rows.len());
        self.collect_visible(0, 0, &mut out);
        out
    }

    fn collect_visible(&self, parent: u32, depth: usize, out: &mut Vec<(u32, usize)>) {
        if let Some(kids) = self.children.get(&parent) {
            for &rid in kids {
                if let Some(row) = self.rows.get(&rid) {
                    out.push((rid, depth));
                    if (row.flags & THINS_LIST_ROW_EXPANDED) != 0 {
                        self.collect_visible(rid, depth + 1, out);
                    }
                }
            }
        }
    }
}

/// Manages all `THINS_TYPE_LIST` elements for a session outside `UiElement`.
#[derive(Debug, Default, Clone)]
pub struct ListStore {
    trees: HashMap<(u16, u16), ListTree>,
}

impl ListStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, tab_id: u16, elem_id: u16) -> Option<&ListTree> {
        self.trees.get(&(tab_id, elem_id))
    }

    pub fn get_mut(&mut self, tab_id: u16, elem_id: u16) -> Option<&mut ListTree> {
        self.trees.get_mut(&(tab_id, elem_id))
    }

    pub fn get_or_create(&mut self, tab_id: u16, elem_id: u16) -> &mut ListTree {
        self.trees.entry((tab_id, elem_id)).or_default()
    }

    pub fn remove_tab(&mut self, tab_id: u16) {
        self.trees.retain(|(tid, _), _| *tid != tab_id);
    }

    pub fn remove_elem(&mut self, tab_id: u16, elem_id: u16) {
        self.trees.remove(&(tab_id, elem_id));
    }
}

// ---------------------------------------------------------------------------
// Step 24: Context menus (`MENU_SET`, `ITEM_EVT`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuEntry {
    pub entry_id: u16,
    pub flags: u16,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuSetMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub menu_no: u16,
    pub entries: Vec<MenuEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemEvtMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub kind: u16,
    pub entry_id: u16,
    pub item: u32,
}

pub fn encode_menu_set(msg: &MenuSetMsg) -> Result<Vec<u8>, u16> {
    let count = u16::try_from(msg.entries.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(8 + msg.entries.len() * 16);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.menu_no);
    w.write_u16(count);
    for e in &msg.entries {
        let raw = e.text.as_bytes();
        if raw.len() > THINS_MAX_TEXT_BYTES {
            return Err(THINS_ERR_BAD_PACKET);
        }
        w.write_u16(e.entry_id);
        w.write_u16(e.flags);
        w.write_u16(raw.len() as u16);
        w.write_padded_bytes(raw);
    }
    Ok(w.into_bytes())
}

pub fn decode_menu_set(payload: &[u8]) -> Result<MenuSetMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let menu_no = c.read_u16()?;
    let count = c.read_u16()? as usize;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let entry_id = c.read_u16()?;
        let flags = c.read_u16()?;
        let text_len = c.read_u16()? as usize;
        let text = c.read_padded_string(text_len, THINS_MAX_TEXT_BYTES)?;
        entries.push(MenuEntry {
            entry_id,
            flags,
            text,
        });
    }
    Ok(MenuSetMsg {
        tab_id,
        elem_id,
        menu_no,
        entries,
    })
}

pub fn encode_item_evt(msg: &ItemEvtMsg) -> Vec<u8> {
    let mut w = Writer::new(12);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.kind);
    w.write_u16(msg.entry_id);
    w.write_u32_words(msg.item);
    w.into_bytes()
}

pub fn decode_item_evt(payload: &[u8]) -> Result<ItemEvtMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let kind = c.read_u16()?;
    let entry_id = c.read_u16()?;
    let item = c.read_u32_words()?;
    Ok(ItemEvtMsg {
        tab_id,
        elem_id,
        kind,
        entry_id,
        item,
    })
}

/// Stores context menus keyed by `(tab_id, elem_id, menu_no)`.
#[derive(Debug, Default, Clone)]
pub struct MenuStore {
    menus: BTreeMap<(u16, u16, u16), Vec<MenuEntry>>,
}

impl MenuStore {
    pub fn set(&mut self, msg: MenuSetMsg) {
        let key = (msg.tab_id, msg.elem_id, msg.menu_no);
        if msg.entries.is_empty() {
            self.menus.remove(&key);
        } else {
            self.menus.insert(key, msg.entries);
        }
    }

    pub fn get(&self, tab_id: u16, elem_id: u16, menu_no: u16) -> Option<&[MenuEntry]> {
        self.menus
            .get(&(tab_id, elem_id, menu_no))
            .map(Vec::as_slice)
    }

    pub fn remove_tab(&mut self, tab_id: u16) {
        self.menus.retain(|(tid, _, _), _| *tid != tab_id);
    }
}

// ---------------------------------------------------------------------------
// Step 26: Session keyboard shortcuts (`KEYS_SET`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyShortcut {
    pub key_id: u16,
    pub modifiers: u16,
    pub key: u16,
}

/// Modifiers: bit 0 primary (Cmd/Ctrl), bit 1 Shift, bit 2 Alt, bit 3 Ctrl.
/// Cut (X), copy (C), paste (V), and select-all (A) with primary modifier
/// alone cannot be overridden.
pub fn is_reserved_shortcut(sc: &KeyShortcut) -> bool {
    let primary_only = sc.modifiers == 1;
    primary_only && matches!(sc.key as u8, b'X' | b'C' | b'V' | b'A')
}

pub fn encode_keys_set(shortcuts: &[KeyShortcut]) -> Result<Vec<u8>, u16> {
    let count = u16::try_from(shortcuts.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(4 + shortcuts.len() * 6);
    w.write_u16(count);
    w.write_u16(0);
    for sc in shortcuts {
        w.write_u16(sc.key_id);
        w.write_u16(sc.modifiers);
        w.write_u16(sc.key);
    }
    Ok(w.into_bytes())
}

pub fn decode_keys_set(payload: &[u8]) -> Result<Vec<KeyShortcut>, u16> {
    let mut c = Cursor::new(payload);
    let count = c.read_u16()? as usize;
    let _reserved = c.read_u16()?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let key_id = c.read_u16()?;
        let modifiers = c.read_u16()?;
        let key = c.read_u16()?;
        out.push(KeyShortcut {
            key_id,
            modifiers,
            key,
        });
    }
    Ok(out)
}
