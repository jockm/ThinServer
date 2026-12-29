//! Docking layout tree and `LAYOUT_SET` (`0x2C`) / `LAYOUT_EVT` (`0x33`) codec.
//!
//! Sessions without a `LAYOUT_SET` render unchanged as a single tab bar.

use std::collections::BTreeSet;

use crate::proto::codec::{Cursor, Writer};
use crate::proto::constants::*;

/// A single node in a preorder dock layout tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockNode {
    Split {
        horizontal: bool,
        share: u16,
        child_count: u16,
    },
    Stack {
        share: u16,
        shown_tab: u16,
        flags: u16,
        tab_ids: Vec<u16>,
    },
}

impl DockNode {
    pub fn is_main(&self) -> bool {
        matches!(self, DockNode::Stack { flags, .. } if (flags & THINS_DOCK_STACK_MAIN) != 0)
    }

    pub fn keep_empty(&self) -> bool {
        matches!(self, DockNode::Stack { flags, .. } if (flags & THINS_DOCK_STACK_KEEP_EMPTY) != 0)
    }
}

/// Drop target edge for Level 2 docking (drop any tab on any edge of any stack).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockDropEdge {
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

/// Complete dock layout message payload stored in preorder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockLayout {
    pub layout_no: u16,
    pub nodes: Vec<DockNode>,
}

impl DockLayout {
    /// Encodes `LAYOUT_SET` / `LAYOUT_EVT` into preorder wire bytes.
    pub fn encode(&self) -> Result<Vec<u8>, u16> {
        let node_count = u16::try_from(self.nodes.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
        let mut w = Writer::new(4 + self.nodes.len() * 12);
        w.write_u16(self.layout_no);
        w.write_u16(node_count);
        for node in &self.nodes {
            match node {
                DockNode::Split {
                    horizontal,
                    share,
                    child_count,
                } => {
                    let kind = if *horizontal {
                        THINS_DOCK_KIND_SPLIT_H
                    } else {
                        THINS_DOCK_KIND_SPLIT_V
                    };
                    w.write_u16(kind);
                    w.write_u16(*share);
                    w.write_u16(*child_count);
                }
                DockNode::Stack {
                    share,
                    shown_tab,
                    flags,
                    tab_ids,
                } => {
                    let tab_count = u16::try_from(tab_ids.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
                    w.write_u16(THINS_DOCK_KIND_STACK);
                    w.write_u16(*share);
                    w.write_u16(tab_count);
                    w.write_u16(*shown_tab);
                    w.write_u16(*flags);
                    for &tid in tab_ids {
                        w.write_u16(tid);
                    }
                }
            }
        }
        Ok(w.into_bytes())
    }

    /// Decodes `LAYOUT_SET` / `LAYOUT_EVT` from preorder wire bytes.
    pub fn decode(payload: &[u8]) -> Result<Self, u16> {
        let mut c = Cursor::new(payload);
        let layout_no = c.read_u16()?;
        let node_count = c.read_u16()? as usize;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let kind = c.read_u16()?;
            let share = c.read_u16()?;
            match kind {
                THINS_DOCK_KIND_SPLIT_H | THINS_DOCK_KIND_SPLIT_V => {
                    let child_count = c.read_u16()?;
                    nodes.push(DockNode::Split {
                        horizontal: kind == THINS_DOCK_KIND_SPLIT_H,
                        share,
                        child_count,
                    });
                }
                THINS_DOCK_KIND_STACK => {
                    let tab_count = c.read_u16()? as usize;
                    let shown_tab = c.read_u16()?;
                    let flags = c.read_u16()?;
                    let mut tab_ids = Vec::with_capacity(tab_count);
                    for _ in 0..tab_count {
                        tab_ids.push(c.read_u16()?);
                    }
                    nodes.push(DockNode::Stack {
                        share,
                        shown_tab,
                        flags,
                        tab_ids,
                    });
                }
                _ => return Err(THINS_ERR_BAD_PACKET),
            }
        }
        Ok(Self { layout_no, nodes })
    }

    /// Returns a copy with missing tabs omitted, `tab_id == 0` resolved to
    /// `focused_tab`, and any unnamed existing tabs placed in the main stack.
    pub fn resolve(&self, existing_tabs: &[u16], focused_tab: Option<u16>) -> Self {
        let valid: BTreeSet<u16> = existing_tabs.iter().copied().collect();
        let mut seen: BTreeSet<u16> = BTreeSet::new();
        let mut out_nodes = Vec::with_capacity(self.nodes.len());
        let mut main_idx: Option<usize> = None;

        for node in &self.nodes {
            match node {
                DockNode::Split { .. } => out_nodes.push(node.clone()),
                DockNode::Stack {
                    share,
                    shown_tab,
                    flags,
                    tab_ids,
                } => {
                    let mut filtered = Vec::with_capacity(tab_ids.len());
                    for &raw_tid in tab_ids {
                        let tid = if raw_tid == 0 {
                            match focused_tab {
                                Some(f) => f,
                                None => continue,
                            }
                        } else {
                            raw_tid
                        };
                        if valid.contains(&tid) && seen.insert(tid) {
                            filtered.push(tid);
                        }
                    }
                    let resolved_shown = if *shown_tab == 0 {
                        focused_tab
                            .filter(|t| filtered.contains(t))
                            .or_else(|| filtered.first().copied())
                            .unwrap_or(0)
                    } else if filtered.contains(shown_tab) {
                        *shown_tab
                    } else {
                        filtered.first().copied().unwrap_or(0)
                    };
                    if (*flags & THINS_DOCK_STACK_MAIN) != 0 && main_idx.is_none() {
                        main_idx = Some(out_nodes.len());
                    }
                    out_nodes.push(DockNode::Stack {
                        share: *share,
                        shown_tab: resolved_shown,
                        flags: *flags,
                        tab_ids: filtered,
                    });
                }
            }
        }

        // Put any existing tabs not named in the layout into the main stack (or first stack).
        let target_idx = main_idx.or_else(|| {
            out_nodes
                .iter()
                .position(|n| matches!(n, DockNode::Stack { .. }))
        });
        if let Some(idx) = target_idx {
            if let DockNode::Stack {
                tab_ids, shown_tab, ..
            } = &mut out_nodes[idx]
            {
                for &tid in existing_tabs {
                    if !seen.contains(&tid) {
                        tab_ids.push(tid);
                        seen.insert(tid);
                    }
                }
                if *shown_tab == 0 {
                    *shown_tab = tab_ids.first().copied().unwrap_or(0);
                }
            }
        }

        Self {
            layout_no: self.layout_no,
            nodes: out_nodes,
        }
    }

    /// Returns the `shown_tab` id of every stack that currently holds at least one tab.
    pub fn shown_tabs(&self) -> Vec<u16> {
        let mut out = Vec::new();
        for node in &self.nodes {
            if let DockNode::Stack {
                shown_tab, tab_ids, ..
            } = node
            {
                if *shown_tab != 0 && tab_ids.contains(shown_tab) {
                    out.push(*shown_tab);
                } else if let Some(&first) = tab_ids.first() {
                    out.push(first);
                }
            }
        }
        out
    }

    /// Moves `tab_id` from any stack into stack node `target_node_idx` and shows it.
    pub fn move_tab(&mut self, tab_id: u16, target_node_idx: usize) -> bool {
        if !matches!(self.nodes.get(target_node_idx), Some(DockNode::Stack { .. })) {
            return false;
        }
        let mut found = false;
        for node in &mut self.nodes {
            if let DockNode::Stack {
                tab_ids, shown_tab, ..
            } = node
            {
                if let Some(pos) = tab_ids.iter().position(|&t| t == tab_id) {
                    tab_ids.remove(pos);
                    if *shown_tab == tab_id {
                        *shown_tab = tab_ids.first().copied().unwrap_or(0);
                    }
                    found = true;
                }
            }
        }
        if !found {
            return false;
        }
        if let DockNode::Stack {
            tab_ids, shown_tab, ..
        } = &mut self.nodes[target_node_idx]
        {
            tab_ids.push(tab_id);
            *shown_tab = tab_id;
        }
        true
    }

    /// Moves `tab_id` to a new stack along the whole left, right, top or bottom of the window.
    pub fn move_tab_to_window_edge(&mut self, tab_id: u16, edge: DockDropEdge) -> bool {
        let total: usize = self.nodes.iter().map(|n| match n { DockNode::Stack { tab_ids, .. } => tab_ids.len(), _ => 0 }).sum();
        if matches!(edge, DockDropEdge::Center) || total < 2 {
            return false;
        }
        let mut found = false;
        for n in &mut self.nodes {
            if let DockNode::Stack { tab_ids, shown_tab, .. } = n {
                if let Some(p) = tab_ids.iter().position(|&t| t == tab_id) {
                    tab_ids.remove(p);
                    if *shown_tab == tab_id {
                        *shown_tab = tab_ids.first().copied().unwrap_or(0);
                    }
                    found = true;
                }
            }
        }
        if !found {
            return false;
        }
        if let Some(DockNode::Split { share, .. } | DockNode::Stack { share, .. }) = self.nodes.first_mut() {
            *share = 750;
        }
        let stack = DockNode::Stack { share: 250, shown_tab: tab_id, flags: 0, tab_ids: vec![tab_id] };
        let horizontal = matches!(edge, DockDropEdge::Left | DockDropEdge::Right);
        self.nodes.insert(0, DockNode::Split { horizontal, share: 1000, child_count: 2 });
        if matches!(edge, DockDropEdge::Left | DockDropEdge::Top) {
            self.nodes.insert(1, stack);
        } else {
            self.nodes.push(stack);
        }
        true
    }

    /// Level 2 docking: drops `tab_id` onto `edge` of stack node `target_node_idx`.
    /// `Center` adds it to that stack; `Left`/`Right`/`Top`/`Bottom` replaces that
    /// stack with a 2-child split containing the original stack and a new stack
    /// holding `tab_id`.
    pub fn drop_tab(
        &mut self,
        tab_id: u16,
        target_node_idx: usize,
        edge: DockDropEdge,
    ) -> bool {
        if matches!(edge, DockDropEdge::Center) {
            return self.move_tab(tab_id, target_node_idx);
        }
        if !matches!(self.nodes.get(target_node_idx), Some(DockNode::Stack { .. })) {
            return false;
        }

        // Remove `tab_id` from its previous stack (if any).
        let mut removed_from: Option<usize> = None;
        for (i, node) in self.nodes.iter_mut().enumerate() {
            if let DockNode::Stack {
                tab_ids, shown_tab, ..
            } = node
            {
                if let Some(pos) = tab_ids.iter().position(|&t| t == tab_id) {
                    tab_ids.remove(pos);
                    if *shown_tab == tab_id {
                        *shown_tab = tab_ids.first().copied().unwrap_or(0);
                    }
                    removed_from = Some(i);
                    break;
                }
            }
        }
        if removed_from.is_none() {
            return false;
        }

        let horizontal = matches!(edge, DockDropEdge::Left | DockDropEdge::Right);
        let new_first = matches!(edge, DockDropEdge::Left | DockDropEdge::Top);

        let orig = self.nodes[target_node_idx].clone();
        let orig_share = match orig {
            DockNode::Stack { share, .. } => share,
            _ => 1000,
        };
        let split = DockNode::Split {
            horizontal,
            share: orig_share,
            child_count: 2,
        };
        let new_stack = DockNode::Stack {
            share: 500,
            shown_tab: tab_id,
            flags: 0,
            tab_ids: vec![tab_id],
        };
        let orig_resized = match orig {
            DockNode::Stack {
                shown_tab,
                flags,
                tab_ids,
                ..
            } => DockNode::Stack {
                share: 500,
                shown_tab,
                flags,
                tab_ids,
            },
            other => other,
        };

        let replacement = if new_first {
            vec![split, new_stack, orig_resized]
        } else {
            vec![split, orig_resized, new_stack]
        };
        self.nodes
            .splice(target_node_idx..=target_node_idx, replacement);
        true
    }
}
