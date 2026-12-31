//! Headless-testable `egui` + `egui_dock` UI host for `thinsrv`.
//!
//! All window rendering, code editor interaction, dock tree conversion,
//! context menus, and keyboard shortcut routing live here in the library crate
//! so integration tests can drive them directly with `egui::Context::run`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::SocketAddrV4;
use std::sync::{Arc, Mutex};

use eframe::egui;

use crate::core::router::PacketRouter;
use crate::core::server::{lock_core, NetworkThread, ServerCore};
use crate::proto::constants::*;
use crate::serial::console::{DirectSerialWorker, SerialConsoleEvent};
use crate::state::session::SessionState;
use crate::ui::code_editor::{CodeBuffer, QueuedUserAction};
use crate::ui::dock::{DockDropEdge, DockLayout, DockNode};
use crate::ui::framebuffer::{FbInputEvent, FramebufferWindow};
use crate::ui::items::{ItemEvtMsg, ListTree};
use crate::ui::serial_console::{format_baud_rate, ConsoleTheme, SerialConsoleWindow};
use crate::ui::types::{LayoutHint, TabLayoutMode, UiEvent};
use crate::ui::ui_host::{UiBackend, UiHost};

/// Per-session `egui_dock` state plus sidecar metadata that `egui_dock` does
/// not store itself (stack flags, placeholder tabs for empty `KEEP_EMPTY`
/// stacks, last emitted layout, and drag-end coalescing).
pub struct SessionDockState {
    pub revision: u64,
    pub layout_no: u16,
    pub state: egui_dock::DockState<u16>,
    /// Placeholders invented for empty `THINS_DOCK_STACK_KEEP_EMPTY` stacks.
    /// Never sent to clients.
    pub placeholders: HashSet<u16>,
    /// Preserved stack flags (`THINS_DOCK_STACK_MAIN`, `KEEP_EMPTY`), tracked
    /// per leaf by the tab ids in that stack.
    pub stack_flags: Vec<(BTreeSet<u16>, u16)>,
    /// Snapshot of the last layout read back / emitted so unchanged frames do
    /// not emit spurious `LAYOUT_EVT` messages.
    pub baseline_layout: DockLayout,
    pub drag_dirty: bool,
}

impl SessionDockState {
    pub fn from_layout(layout: &DockLayout, tab_ids: &[u16], focused: Option<u16>) -> Self {
        let (state, placeholders, stack_flags) = build_dock_state(layout, tab_ids, focused);
        let baseline_layout =
            collect_layout_with_meta(&state, layout.layout_no, &placeholders, &stack_flags);
        Self {
            revision: 0,
            layout_no: layout.layout_no,
            state,
            placeholders,
            stack_flags,
            baseline_layout,
            drag_dirty: false,
        }
    }

    pub fn is_placeholder(&self, tab_id: u16) -> bool {
        self.placeholders.contains(&tab_id)
    }

    pub fn to_layout(&self) -> DockLayout {
        collect_layout_with_meta(
            &self.state,
            self.layout_no,
            &self.placeholders,
            &self.stack_flags,
        )
    }

    /// Reconciles tabs present in `session_tabs` against the live dock tree:
    /// removes closed tabs and appends newly opened tabs to the main stack.
    pub fn reconcile_tabs(&mut self, session_tabs: &[u16]) {
        let live_set: BTreeSet<u16> = session_tabs.iter().copied().collect();

        // 1. Collect all real tabs currently in the dock and remove gone ones.
        let mut present: BTreeSet<u16> = BTreeSet::new();
        let mut to_remove: Vec<(egui_dock::NodeIndex, usize, u16)> = Vec::new();
        {
            let tree = self.state.main_surface();
            for idx in 0..tree.len() {
                let ni = egui_dock::NodeIndex(idx);
                if let egui_dock::Node::Leaf(leaf) = &tree[ni] {
                    for (ti, &tid) in leaf.tabs.iter().enumerate() {
                        if self.placeholders.contains(&tid) {
                            continue;
                        }
                        if live_set.contains(&tid) {
                            present.insert(tid);
                        } else {
                            to_remove.push((ni, ti, tid));
                        }
                    }
                }
            }
        }
        // Remove in reverse index order per node so tab indices stay valid.
        to_remove.reverse();
        for (n, ti, tid) in to_remove {
            let flags = flags_for_tab(&self.stack_flags, tid);
            let tree = self.state.main_surface_mut();
            if n.0 < tree.len() {
                if let egui_dock::Node::Leaf(egui_dock::LeafNode { tabs, active, .. }) = &mut tree[n] {
                    if ti < tabs.len() {
                        tabs.remove(ti);
                    }
                    if tabs.is_empty() && (flags & THINS_DOCK_STACK_KEEP_EMPTY) != 0 {
                        let ph = alloc_placeholder(&live_set, &mut self.placeholders);
                        tabs.push(ph);
                        *active = egui_dock::TabIndex(0);
                        set_flags_for_group(&mut self.stack_flags, ph, flags);
                    } else if !tabs.is_empty() && active.0 >= tabs.len() {
                        *active = egui_dock::TabIndex(tabs.len() - 1);
                    }
                }
            }
            remove_tab_from_flags(&mut self.stack_flags, tid);
        }
        // Drop leaves that became completely empty (non-KEEP_EMPTY).
        let tree = self.state.main_surface_mut();
        let mut empty_leaves = Vec::new();
        for idx in 0..tree.len() {
            let ni = egui_dock::NodeIndex(idx);
            if let egui_dock::Node::Leaf(egui_dock::LeafNode { tabs, .. }) = &tree[ni] {
                if tabs.is_empty() {
                    empty_leaves.push(ni);
                }
            }
        }
        for ni in empty_leaves {
            if tree.num_tabs() > 0 && ni.0 < tree.len() {
                tree.remove_leaf(ni);
            }
        }

        // 2. Add any new tabs to the main stack (or first leaf).
        let new_tabs: Vec<u16> = session_tabs
            .iter()
            .copied()
            .filter(|tid| !present.contains(tid))
            .collect();
        if !new_tabs.is_empty() {
            let target = find_main_leaf(&self.state, &self.stack_flags);
            if let Some(leaf_idx) = target {
                let tree = self.state.main_surface_mut();
                if leaf_idx.0 < tree.len() {
                    if let egui_dock::Node::Leaf(egui_dock::LeafNode { tabs, active, .. }) = &mut tree[leaf_idx] {
                        // Replace placeholder if this was an empty KEEP_EMPTY stack.
                        let mut leaf_flags = 0u16;
                        tabs.retain(|t| {
                            if self.placeholders.remove(t) {
                                leaf_flags |= flags_for_tab(&self.stack_flags, *t);
                                remove_tab_from_flags(&mut self.stack_flags, *t);
                                false
                            } else {
                                true
                            }
                        });
                        if let Some(&first_existing) = tabs.first() {
                            leaf_flags |= flags_for_tab(&self.stack_flags, first_existing);
                        }
                        for tid in new_tabs {
                            tabs.push(tid);
                            *active = egui_dock::TabIndex(tabs.len() - 1);
                            add_tab_to_flags(&mut self.stack_flags, tid, leaf_flags);
                        }
                    }
                }
            } else {
                // Dock was completely empty; rebuild with the new tabs.
                let mut tree = egui_dock::Tree::new(new_tabs.clone());
                let _ = &mut tree;
                self.state = egui_dock::DockState::new(new_tabs);
            }
        }
    }
}

fn alloc_placeholder(used: &BTreeSet<u16>, placeholders: &mut HashSet<u16>) -> u16 {
    let mut candidate = u16::MAX;
    while used.contains(&candidate) || placeholders.contains(&candidate) {
        candidate = candidate.wrapping_sub(1);
    }
    placeholders.insert(candidate);
    candidate
}

fn flags_for_tab(stack_flags: &[(BTreeSet<u16>, u16)], tid: u16) -> u16 {
    for (tabs, flags) in stack_flags {
        if tabs.contains(&tid) {
            return *flags;
        }
    }
    0
}

fn flags_for_leaf(stack_flags: &[(BTreeSet<u16>, u16)], leaf_tabs: &[u16]) -> u16 {
    let mut merged = 0u16;
    for tid in leaf_tabs {
        merged |= flags_for_tab(stack_flags, *tid);
    }
    merged
}

fn set_flags_for_group(stack_flags: &mut Vec<(BTreeSet<u16>, u16)>, tid: u16, flags: u16) {
    let mut s = BTreeSet::new();
    s.insert(tid);
    stack_flags.push((s, flags));
}

fn add_tab_to_flags(stack_flags: &mut Vec<(BTreeSet<u16>, u16)>, tid: u16, flags: u16) {
    if flags == 0 {
        return;
    }
    for (tabs, f) in stack_flags.iter_mut() {
        if *f == flags {
            tabs.insert(tid);
            return;
        }
    }
    set_flags_for_group(stack_flags, tid, flags);
}

fn remove_tab_from_flags(stack_flags: &mut Vec<(BTreeSet<u16>, u16)>, tid: u16) {
    for (tabs, _) in stack_flags.iter_mut() {
        tabs.remove(&tid);
    }
    stack_flags.retain(|(tabs, _)| !tabs.is_empty());
}

fn find_main_leaf(
    state: &egui_dock::DockState<u16>,
    stack_flags: &[(BTreeSet<u16>, u16)],
) -> Option<egui_dock::NodeIndex> {
    let tree = state.main_surface();
    let mut first_leaf = None;
    for idx in 0..tree.len() {
        let ni = egui_dock::NodeIndex(idx);
        if let egui_dock::Node::Leaf(egui_dock::LeafNode { tabs, .. }) = &tree[ni] {
            if !tabs.is_empty() {
                if first_leaf.is_none() {
                    first_leaf = Some(ni);
                }
                if (flags_for_leaf(stack_flags, tabs) & THINS_DOCK_STACK_MAIN) != 0 {
                    return Some(ni);
                }
            }
        }
    }
    first_leaf
}

/// Internal recursive tree representation built from preorder `DockNode`s.
#[derive(Debug, Clone)]
enum TreeSpec {
    Stack {
        share: u16,
        shown_tab: u16,
        flags: u16,
        tabs: Vec<u16>,
    },
    Split {
        horizontal: bool,
        share: u16,
        children: Vec<TreeSpec>,
    },
}

impl TreeSpec {
    fn share(&self) -> u16 {
        match self {
            TreeSpec::Stack { share, .. } | TreeSpec::Split { share, .. } => *share,
        }
    }

    fn first_tab(&self) -> Option<u16> {
        match self {
            TreeSpec::Stack { tabs, .. } => tabs.first().copied(),
            TreeSpec::Split { children, .. } => children.iter().find_map(Self::first_tab),
        }
    }
}

fn parse_spec(nodes: &[DockNode], cursor: &mut usize) -> Option<TreeSpec> {
    let node = nodes.get(*cursor)?;
    *cursor += 1;
    match node {
        DockNode::Stack {
            share,
            shown_tab,
            flags,
            tab_ids,
        } => Some(TreeSpec::Stack {
            share: (*share).max(1),
            shown_tab: *shown_tab,
            flags: *flags,
            tabs: tab_ids.clone(),
        }),
        DockNode::Split {
            horizontal,
            share,
            child_count,
        } => {
            let mut children = Vec::with_capacity(*child_count as usize);
            for _ in 0..*child_count {
                if let Some(child) = parse_spec(nodes, cursor) {
                    children.push(child);
                }
            }
            Some(TreeSpec::Split {
                horizontal: *horizontal,
                share: (*share).max(1),
                children,
            })
        }
    }
}

fn prune_and_fill_spec(
    spec: TreeSpec,
    used_tabs: &BTreeSet<u16>,
    placeholders: &mut HashSet<u16>,
) -> Option<TreeSpec> {
    match spec {
        TreeSpec::Stack {
            share,
            shown_tab,
            flags,
            mut tabs,
        } => {
            if tabs.is_empty() {
                if (flags & THINS_DOCK_STACK_KEEP_EMPTY) != 0 {
                    let ph = alloc_placeholder(used_tabs, placeholders);
                    tabs.push(ph);
                } else {
                    return None;
                }
            }
            Some(TreeSpec::Stack {
                share,
                shown_tab,
                flags,
                tabs,
            })
        }
        TreeSpec::Split {
            horizontal,
            share,
            children,
        } => {
            let mut kept = Vec::new();
            for ch in children {
                if let Some(p) = prune_and_fill_spec(ch, used_tabs, placeholders) {
                    kept.push(p);
                }
            }
            match kept.len() {
                0 => None,
                1 => {
                    let mut only = kept.pop().unwrap();
                    match &mut only {
                        TreeSpec::Stack { share: s, .. } | TreeSpec::Split { share: s, .. } => {
                            *s = share;
                        }
                    }
                    Some(only)
                }
                _ => Some(TreeSpec::Split {
                    horizontal,
                    share,
                    children: kept,
                }),
            }
        }
    }
}

fn populate_spec(
    state: &mut egui_dock::DockState<u16>,
    target: egui_dock::NodeIndex,
    spec: &TreeSpec,
    stack_flags: &mut Vec<(BTreeSet<u16>, u16)>,
) {
    match spec {
        TreeSpec::Stack {
            shown_tab,
            flags,
            tabs,
            ..
        } => {
            let tree = state.main_surface_mut();
            if target.0 < tree.len() {
                if let egui_dock::Node::Leaf(egui_dock::LeafNode {
                    tabs: leaf_tabs,
                    active,
                    ..
                }) = &mut tree[target]
                {
                    *leaf_tabs = tabs.clone();
                    let act = tabs.iter().position(|&t| t == *shown_tab).unwrap_or(0);
                    *active = egui_dock::TabIndex(act);
                }
            }
            if *flags != 0 {
                stack_flags.push((tabs.iter().copied().collect(), *flags));
            }
        }
        TreeSpec::Split {
            horizontal,
            children,
            ..
        } => {
            let mut rem_total: f32 = children.iter().map(|c| c.share() as f32).sum();
            let mut cur_target = target;
            for i in 0..children.len() {
                if i + 1 < children.len() {
                    let child_share = children[i].share() as f32;
                    let frac = if rem_total > 0.0 {
                        (child_share / rem_total).clamp(0.05, 0.95)
                    } else {
                        0.5
                    };
                    rem_total = (rem_total - child_share).max(0.0);
                    let seed = children[i + 1].first_tab().expect("pruned child has tab");
                    let [left, right] = if *horizontal {
                        state
                            .main_surface_mut()
                            .split_right(cur_target, frac, vec![seed])
                    } else {
                        state
                            .main_surface_mut()
                            .split_below(cur_target, frac, vec![seed])
                    };
                    populate_spec(state, left, &children[i], stack_flags);
                    cur_target = right;
                } else {
                    populate_spec(state, cur_target, &children[i], stack_flags);
                }
            }
        }
    }
}

/// Builds an `egui_dock::DockState<u16>` from a `DockLayout`, safely handling
/// nested splits at any child position, empty stacks (with/without
/// `THINS_DOCK_STACK_KEEP_EMPTY`), binary split ratios, active `shown_tab`, and
/// preserved stack flags.
pub fn build_dock_state(
    layout: &DockLayout,
    tab_ids: &[u16],
    focused: Option<u16>,
) -> (egui_dock::DockState<u16>, HashSet<u16>, Vec<(BTreeSet<u16>, u16)>) {
    let resolved = layout.resolve(tab_ids, focused);
    let used_tabs: BTreeSet<u16> = tab_ids.iter().copied().collect();
    let mut placeholders = HashSet::new();
    let mut stack_flags = Vec::new();

    let mut cursor = 0usize;
    let parsed = parse_spec(&resolved.nodes, &mut cursor);
    let pruned = parsed.and_then(|s| prune_and_fill_spec(s, &used_tabs, &mut placeholders));

    let Some(spec) = pruned else {
        let fallback = if tab_ids.is_empty() {
            Vec::new()
        } else {
            tab_ids.to_vec()
        };
        return (egui_dock::DockState::new(fallback), placeholders, stack_flags);
    };

    let seed = spec.first_tab().expect("root spec has tab");
    let mut state = egui_dock::DockState::new(vec![seed]);
    populate_spec(&mut state, egui_dock::NodeIndex::root(), &spec, &mut stack_flags);
    (state, placeholders, stack_flags)
}

/// Reads back an `egui_dock::DockState<u16>` into a `DockLayout`.
pub fn dock_state_to_layout(state: &egui_dock::DockState<u16>, layout_no: u16) -> DockLayout {
    let empty_ph = HashSet::new();
    let empty_flags = Vec::new();
    collect_layout_with_meta(state, layout_no, &empty_ph, &empty_flags)
}

fn collect_layout_with_meta(
    state: &egui_dock::DockState<u16>,
    layout_no: u16,
    placeholders: &HashSet<u16>,
    stack_flags: &[(BTreeSet<u16>, u16)],
) -> DockLayout {
    let mut nodes = Vec::new();
    let tree = state.main_surface();
    collect_dock_node(
        tree,
        egui_dock::NodeIndex::root(),
        1000,
        placeholders,
        stack_flags,
        &mut nodes,
    );
    DockLayout { layout_no, nodes }
}

fn collect_dock_node(
    tree: &egui_dock::Tree<u16>,
    idx: egui_dock::NodeIndex,
    share: u16,
    placeholders: &HashSet<u16>,
    stack_flags: &[(BTreeSet<u16>, u16)],
    out: &mut Vec<DockNode>,
) {
    if idx.0 >= tree.len() {
        return;
    }
    match &tree[idx] {
        egui_dock::Node::Horizontal(egui_dock::SplitNode { fraction, .. }) => {
            let left_share = ((*fraction * share as f32).round() as u16).clamp(1, share.saturating_sub(1).max(1));
            let right_share = share.saturating_sub(left_share).max(1);
            out.push(DockNode::Split {
                horizontal: true,
                share,
                child_count: 2,
            });
            collect_dock_node(tree, idx.left(), left_share, placeholders, stack_flags, out);
            collect_dock_node(tree, idx.right(), right_share, placeholders, stack_flags, out);
        }
        egui_dock::Node::Vertical(egui_dock::SplitNode { fraction, .. }) => {
            let top_share = ((*fraction * share as f32).round() as u16).clamp(1, share.saturating_sub(1).max(1));
            let bot_share = share.saturating_sub(top_share).max(1);
            out.push(DockNode::Split {
                horizontal: false,
                share,
                child_count: 2,
            });
            collect_dock_node(tree, idx.left(), top_share, placeholders, stack_flags, out);
            collect_dock_node(tree, idx.right(), bot_share, placeholders, stack_flags, out);
        }
        egui_dock::Node::Leaf(egui_dock::LeafNode { tabs, active, .. }) => {
            let flags = flags_for_leaf(stack_flags, tabs);
            let real_tabs: Vec<u16> = tabs
                .iter()
                .copied()
                .filter(|t| !placeholders.contains(t))
                .collect();
            let active_tid = tabs
                .get(active.0)
                .copied()
                .filter(|t| !placeholders.contains(t));
            let shown_tab = active_tid
                .or_else(|| real_tabs.first().copied())
                .unwrap_or(0);
            out.push(DockNode::Stack {
                share,
                shown_tab,
                flags,
                tab_ids: real_tabs,
            });
        }
        egui_dock::Node::Empty => {}
    }
}

struct RowFrame {
    ui: egui::Ui,
    cols: Option<u16>,
    col_width: f32,
    col_idx: usize,
    row_top: f32,
    row_origin_x: f32,
    max_bottom: f32,
}

pub struct EguiBackendAdapter<'a> {
    root_ui: &'a mut egui::Ui,
    group_stack: Vec<egui::frame::Prepared>,
    row_stack: Vec<RowFrame>,
    active_hint: LayoutHint,
    last_rect: Option<egui::Rect>,
    readonly: bool,
    highlight: bool,
    password: bool,
    server_now_ms: u64,
    last_code_vis_lines: u16,
    menus: Option<&'a crate::ui::items::MenuStore>,
    pending_item_events: &'a mut Vec<ItemEvtMsg>,
}

impl<'a> EguiBackendAdapter<'a> {
    pub fn with_context(
        ui: &'a mut egui::Ui,
        server_now_ms: u64,
        menus: Option<&'a crate::ui::items::MenuStore>,
        pending_item_events: &'a mut Vec<ItemEvtMsg>,
    ) -> Self {
        Self {
            root_ui: ui,
            group_stack: Vec::new(),
            row_stack: Vec::new(),
            active_hint: LayoutHint::Auto,
            last_rect: None,
            readonly: false,
            highlight: false,
            password: false,
            server_now_ms,
            last_code_vis_lines: 0,
            menus,
            pending_item_events,
        }
    }

    fn current_ui(&mut self) -> &mut egui::Ui {
        if let Some(rf) = self.row_stack.last_mut() {
            &mut rf.ui
        } else if let Some(gf) = self.group_stack.last_mut() {
            &mut gf.content_ui
        } else {
            self.root_ui
        }
    }

    /// For `COLS` rows, places the next widget into its fixed-width column slot.
    fn add_widget<R>(&mut self, f: impl FnOnce(&mut egui::Ui) -> (R, egui::Rect)) -> R {
        if let Some(rf) = self.row_stack.last_mut() {
            if let Some(cols) = rf.cols {
                let cols_usize = cols.max(1) as usize;
                let col = rf.col_idx % cols_usize;
                if col == 0 && rf.col_idx > 0 {
                    rf.row_top = rf.max_bottom + rf.ui.spacing().item_spacing.y;
                }
                let x = rf.row_origin_x + col as f32 * rf.col_width;
                let max_rect = egui::Rect::from_min_size(
                    egui::pos2(x, rf.row_top),
                    egui::vec2(rf.col_width, rf.ui.available_height().max(24.0)),
                );
                let mut cell_ui = rf.ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(max_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                let (ret, rect) = f(&mut cell_ui);
                rf.max_bottom = rf.max_bottom.max(rect.bottom()).max(cell_ui.min_rect().bottom());
                rf.col_idx += 1;
                self.last_rect = Some(rect);
                return ret;
            }
        }
        let ui = self.current_ui();
        let (ret, rect) = f(ui);
        self.last_rect = Some(rect);
        ret
    }

    fn styled_text(&self, text: &str) -> egui::RichText {
        let rt = egui::RichText::new(text);
        if self.highlight {
            rt.strong().color(self.root_ui.visuals().hyperlink_color)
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
        let title = title.to_owned();
        self.add_widget(|ui| {
            let resp = ui.selectable_label(is_active, title);
            (resp.clicked(), resp.rect)
        })
    }

    fn tab_close_button(&mut self, _tab_id: u16) -> bool {
        self.add_widget(|ui| {
            let resp = ui.small_button("×");
            (resp.clicked(), resp.rect)
        })
    }

    fn begin_layout_row(&mut self, mode: TabLayoutMode, arg0: u16, hint: LayoutHint) {
        self.active_hint = hint;
        let parent = self.current_ui();
        let avail = parent.available_rect_before_wrap();
        let (layout, cols, col_width) = match (mode, hint) {
            (_, LayoutHint::FullWidth) | (TabLayoutMode::Rows, _) => {
                (egui::Layout::top_down(egui::Align::Min), None, 0.0)
            }
            (TabLayoutMode::Cols, _) => {
                let c = arg0.max(1);
                let cw = (avail.width().max(1.0)) / c as f32;
                (egui::Layout::top_down(egui::Align::Min), Some(c), cw)
            }
            (TabLayoutMode::Auto, _) => {
                (egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true), None, 0.0)
            }
        };
        let child = parent.new_child(egui::UiBuilder::new().max_rect(avail).layout(layout));
        let top = avail.top();
        let origin_x = avail.left();
        self.row_stack.push(RowFrame {
            ui: child,
            cols,
            col_width,
            col_idx: 0,
            row_top: top,
            row_origin_x: origin_x,
            max_bottom: top,
        });
    }

    fn end_layout_row(&mut self) {
        let Some(rf) = self.row_stack.pop() else {
            return;
        };
        let mut rect = rf.ui.min_rect();
        if rf.cols.is_some() {
            rect.max.y = rect.max.y.max(rf.max_bottom);
            rect.max.x = rect.max.x.max(rf.row_origin_x + rf.col_width * rf.cols.unwrap_or(1) as f32);
        }
        if rect.height() > 0.0 || rect.width() > 0.0 {
            let parent = self.current_ui();
            parent.allocate_rect(rect, egui::Sense::hover());
        }
    }

    fn draw_label(&mut self, text: &str, disabled: bool) {
        let rt = self.styled_text(text);
        self.add_widget(|ui| {
            let resp = ui.add_enabled(!disabled, egui::Label::new(rt));
            ((), resp.rect)
        });
    }

    fn draw_button(&mut self, _elem_id: u16, text: &str, disabled: bool) -> bool {
        let rt = self.styled_text(text);
        self.add_widget(|ui| {
            let resp = ui.add_enabled(!disabled, egui::Button::new(rt));
            (resp.clicked(), resp.rect)
        })
    }

    fn draw_toggle(
        &mut self,
        _elem_id: u16,
        text: &str,
        active: bool,
        disabled: bool,
    ) -> Option<bool> {
        let rt = self.styled_text(text);
        self.add_widget(|ui| {
            let mut val = active;
            let resp = ui.add_enabled(!disabled, egui::Checkbox::new(&mut val, rt));
            (if resp.changed() { Some(val) } else { None }, resp.rect)
        })
    }

    fn draw_choice(
        &mut self,
        _elem_id: u16,
        text: &str,
        selected: bool,
        disabled: bool,
    ) -> Option<bool> {
        let rt = self.styled_text(text);
        self.add_widget(|ui| {
            let resp = ui.add_enabled(!disabled, egui::RadioButton::new(selected, rt));
            (if resp.clicked() { Some(true) } else { None }, resp.rect)
        })
    }

    fn draw_gauge(&mut self, text: &str, val: u32, min_v: u32, max_v: u32) {
        let span = max_v.saturating_sub(min_v).max(1) as f32;
        let frac = (val.saturating_sub(min_v) as f32 / span).clamp(0.0, 1.0);
        let text = text.to_owned();
        self.add_widget(|ui| {
            let resp = ui.add(egui::ProgressBar::new(frac).text(text));
            ((), resp.rect)
        });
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
        let text = text.to_owned();
        self.add_widget(|ui| {
            let mut v = val.clamp(lo, hi);
            let resp = ui.add_enabled(!disabled, egui::Slider::new(&mut v, lo..=hi).text(text));
            (if resp.changed() { Some(v) } else { None }, resp.rect)
        })
    }

    fn draw_input(
        &mut self,
        _elem_id: u16,
        text: &mut String,
        max_len: u16,
        disabled: bool,
    ) -> (bool, bool) {
        let ro = self.readonly;
        let pw = self.password;
        self.add_widget(|ui| {
            let edit = egui::TextEdit::singleline(text)
                .interactive(!ro)
                .password(pw);
            let resp = ui.add_enabled(!disabled, edit);
            if text.len() > max_len as usize {
                text.truncate(max_len as usize);
            }
            let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ((resp.changed(), submitted), resp.rect)
        })
    }

    fn draw_log(&mut self, elem_id: u16, text: &str, max_height: u16, min_height: u16) {
        let effective_max = if max_height < min_height && max_height > 0 {
            min_height
        } else {
            max_height
        };
        let text = text.to_owned();
        self.add_widget(|ui| {
            let mut area = egui::ScrollArea::vertical()
                .id_salt(elem_id)
                .max_height(effective_max as f32)
                .stick_to_bottom(true);
            if min_height > 0 {
                area = area.min_scrolled_height(min_height as f32);
            }
            let out = area.show(ui, |sui| {
                if min_height > 0 {
                    sui.set_min_height(min_height as f32);
                }
                sui.add(egui::TextEdit::multiline(&mut text.clone()).interactive(false));
            });
            ((), out.inner_rect)
        });
    }

    fn draw_divider(&mut self) {
        self.add_widget(|ui| {
            let resp = ui.separator();
            ((), resp.rect)
        });
    }

    fn draw_group_begin(&mut self, title: &str, _cols_or_arg: u16) {
        let parent = self.current_ui();
        let mut prepared = egui::Frame::group(parent.style()).begin(parent);
        if !title.is_empty() {
            prepared.content_ui.strong(title);
        }
        self.group_stack.push(prepared);
    }

    fn draw_group_end(&mut self) {
        if let Some(prepared) = self.group_stack.pop() {
            let parent = self.current_ui();
            let resp = prepared.end(parent);
            self.last_rect = Some(resp.rect);
        }
    }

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
            let ui = self.current_ui();
            let resp = ui.interact(rect, ui.next_auto_id(), egui::Sense::hover());
            let _ = resp.on_hover_text(hover);
        }
    }

    fn set_element_style(&mut self, readonly: bool, highlight: bool) {
        self.readonly = readonly;
        self.highlight = highlight;
    }

    fn set_element_password(&mut self, password: bool) {
        self.password = password;
    }

    fn draw_slider_u32(
        &mut self,
        _elem_id: u16,
        text: &str,
        val: u32,
        min_v: u32,
        max_v: u32,
        signed: bool,
        disabled: bool,
    ) -> Option<u32> {
        let text = text.to_owned();
        self.add_widget(|ui| {
            if signed {
                let lo = (min_v as i32).min(max_v as i32);
                let hi = (min_v as i32).max(max_v as i32);
                let mut v = (val as i32).clamp(lo, hi);
                let resp = ui.add_enabled(!disabled, egui::Slider::new(&mut v, lo..=hi).text(text));
                (if resp.changed() { Some(v as u32) } else { None }, resp.rect)
            } else {
                let lo = min_v.min(max_v);
                let hi = min_v.max(max_v);
                let mut v = val.clamp(lo, hi);
                let resp = ui.add_enabled(!disabled, egui::Slider::new(&mut v, lo..=hi).text(text));
                (if resp.changed() { Some(v) } else { None }, resp.rect)
            }
        })
    }

    fn draw_textarea(
        &mut self,
        _elem_id: u16,
        text: &mut String,
        rows: u16,
        max_len: u16,
        disabled: bool,
    ) -> (bool, bool) {
        let ro = self.readonly;
        let pw = self.password;
        self.add_widget(|ui| {
            let edit = egui::TextEdit::multiline(text)
                .desired_rows(rows.max(2) as usize)
                .interactive(!ro)
                .password(pw);
            let resp = ui.add_enabled(!disabled, edit);
            if text.len() > max_len as usize {
                text.truncate(max_len as usize);
            }
            let submitted = resp.has_focus()
                && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
            ((resp.changed(), submitted), resp.rect)
        })
    }

    fn draw_dropdown(
        &mut self,
        elem_id: u16,
        options: &[&str],
        selected: u32,
        disabled: bool,
    ) -> Option<u32> {
        let selected_text = options
            .get(selected as usize)
            .copied()
            .unwrap_or("")
            .to_owned();
        let owned_opts: Vec<String> = options.iter().map(|s| (*s).to_owned()).collect();
        self.add_widget(|ui| {
            let mut next = None;
            let resp = ui
                .add_enabled_ui(!disabled, |ui| {
                    egui::ComboBox::from_id_salt(("adv_dropdown", elem_id))
                        .selected_text(selected_text)
                        .show_ui(ui, |ui| {
                            for (i, opt) in owned_opts.iter().enumerate() {
                                let is_sel = i as u32 == selected;
                                if ui.selectable_label(is_sel, opt).clicked() && !is_sel {
                                    next = Some(i as u32);
                                }
                            }
                        })
                        .response
                })
                .inner;
            (next, resp.rect)
        })
    }

    fn draw_table(
        &mut self,
        elem_id: u16,
        headers: &[&str],
        rows: &[Vec<&str>],
        selected_row: Option<usize>,
        disabled: bool,
    ) -> (Option<usize>, Option<usize>) {
        let owned_headers: Vec<String> = headers.iter().map(|s| (*s).to_owned()).collect();
        let owned_rows: Vec<Vec<String>> = rows
            .iter()
            .map(|r| r.iter().map(|c| (*c).to_owned()).collect())
            .collect();
        self.add_widget(|ui| {
            let mut clicked = None;
            let mut activated = None;
            let out = egui::ScrollArea::vertical()
                .id_salt(("adv_table", elem_id))
                .max_height(240.0)
                .show(ui, |ui| {
                    egui::Grid::new(("adv_table_grid", elem_id))
                        .striped(true)
                        .show(ui, |ui| {
                            if !owned_headers.is_empty() {
                                for h in &owned_headers {
                                    ui.strong(h);
                                }
                                ui.end_row();
                            }
                            for (r_idx, row) in owned_rows.iter().enumerate() {
                                let is_sel = selected_row == Some(r_idx);
                                for (c_idx, cell) in row.iter().enumerate() {
                                    let resp = ui.add_enabled(
                                        !disabled,
                                        egui::Button::selectable(is_sel, cell),
                                    );
                                    if c_idx == 0 || resp.clicked() || resp.double_clicked() {
                                        if resp.clicked() {
                                            clicked = Some(r_idx);
                                        }
                                        if resp.double_clicked() {
                                            activated = Some(r_idx);
                                        }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
            ((clicked, activated), out.inner_rect)
        })
    }

    fn draw_stepper(
        &mut self,
        _elem_id: u16,
        text: &str,
        val: u32,
        min_v: u32,
        max_v: u32,
        step: u32,
        signed: bool,
        disabled: bool,
    ) -> Option<u32> {
        let label = text.to_owned();
        let step_u = step.max(1);
        self.add_widget(|ui| {
            let mut next = None;
            let resp = ui
                .horizontal(|ui| {
                    if !label.is_empty() {
                        ui.label(&label);
                    }
                    if signed {
                        let lo = (min_v as i32).min(max_v as i32);
                        let hi = (min_v as i32).max(max_v as i32);
                        let mut v = (val as i32).clamp(lo, hi);
                        if ui.add_enabled(!disabled, egui::Button::new("-")).clicked() {
                            v = v.saturating_sub(step_u as i32).clamp(lo, hi);
                            next = Some(v as u32);
                        }
                        if ui
                            .add_enabled(
                                !disabled,
                                egui::DragValue::new(&mut v)
                                    .range(lo..=hi)
                                    .speed(step_u as f64),
                            )
                            .changed()
                        {
                            next = Some(v as u32);
                        }
                        if ui.add_enabled(!disabled, egui::Button::new("+")).clicked() {
                            v = v.saturating_add(step_u as i32).clamp(lo, hi);
                            next = Some(v as u32);
                        }
                    } else {
                        let lo = min_v.min(max_v);
                        let hi = min_v.max(max_v);
                        let mut v = val.clamp(lo, hi);
                        if ui.add_enabled(!disabled, egui::Button::new("-")).clicked() {
                            v = v.saturating_sub(step_u).clamp(lo, hi);
                            next = Some(v);
                        }
                        if ui
                            .add_enabled(
                                !disabled,
                                egui::DragValue::new(&mut v)
                                    .range(lo..=hi)
                                    .speed(step_u as f64),
                            )
                            .changed()
                        {
                            next = Some(v);
                        }
                        if ui.add_enabled(!disabled, egui::Button::new("+")).clicked() {
                            v = v.saturating_add(step_u).clamp(lo, hi);
                            next = Some(v);
                        }
                    }
                })
                .response;
            (next, resp.rect)
        })
    }

    fn draw_checkbox(
        &mut self,
        _elem_id: u16,
        text: &str,
        checked: bool,
        disabled: bool,
    ) -> Option<bool> {
        let rt = self.styled_text(text);
        self.add_widget(|ui| {
            let mut val = checked;
            let resp = ui.add_enabled(!disabled, egui::Checkbox::new(&mut val, rt));
            (if resp.changed() { Some(val) } else { None }, resp.rect)
        })
    }

    fn draw_spacer(&mut self, px: u16) {
        let space = if px == 0 { 8.0 } else { px as f32 };
        self.add_widget(|ui| {
            ui.add_space(space);
            ((), ui.min_rect())
        });
    }

    fn draw_tooltip(&mut self, text: &str) {
        let rt = self.styled_text(text);
        let tip = text.to_owned();
        self.add_widget(|ui| {
            let resp = ui.label(rt);
            let rect = resp.rect;
            let _ = resp.on_hover_text(tip);
            ((), rect)
        });
    }

    fn apply_elem_context_menu(
        &mut self,
        tab_id: u16,
        elem_id: u16,
        entries: &[crate::ui::items::MenuEntry],
    ) -> Option<u16> {
        let rect = self.last_rect?;
        let mut chosen = None;
        let ui = self.current_ui();
        let resp = ui.interact(
            rect,
            ui.make_persistent_id(("adv_ctx_menu", tab_id, elem_id)),
            egui::Sense::click(),
        );
        resp.context_menu(|ui| {
            for e in entries {
                if (e.flags & 4) != 0 {
                    ui.separator();
                }
                let grey = (e.flags & 1) != 0;
                let ticked = (e.flags & 2) != 0;
                let label = if ticked {
                    format!("✓ {}", e.text)
                } else {
                    e.text.clone()
                };
                if ui.add_enabled(!grey, egui::Button::new(label)).clicked() {
                    chosen = Some(e.entry_id);
                    ui.close();
                }
            }
        });
        chosen
    }

    fn now_ms(&self) -> u64 {
        self.server_now_ms
    }

    fn last_code_visible_lines(&self) -> u16 {
        self.last_code_vis_lines
    }

    fn draw_code(
        &mut self,
        buf: &mut CodeBuffer,
        disabled: bool,
        readonly: bool,
    ) {
        let now_ms = self.server_now_ms;
        let menus = self.menus;
        let mut menu_events: Vec<ItemEvtMsg> = Vec::new();
        let mut vis_lines_out: u16 = 0;

        let ui = self.current_ui();
        let editor_id = ui.make_persistent_id(("code_editor_widget", buf.tab_id, buf.elem_id));
        let line_count = buf.line_count();
        let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
        let gutter_width = ((line_count.max(1).ilog10() + 1) as f32 * 8.0 + 14.0).max(40.0);
        let avail_h = ui.available_height().max(180.0);
        let page_lines = ((avail_h / row_height).floor() as usize).max(1);
        let effective_readonly = disabled || readonly || !buf.loaded;

        if buf.focus_requested {
            ui.memory_mut(|m| m.request_focus(editor_id));
            buf.focus_requested = false;
        }
        let has_focus = ui.memory(|m| m.has_focus(editor_id));
        if has_focus {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    editor_id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
        }

        let bg = egui::Rect::from_min_size(ui.available_rect_before_wrap().min, egui::vec2(ui.available_width(), avail_h));
        let bg_resp = ui.interact(bg, editor_id, egui::Sense::click_and_drag());
        // Enter and Space count as a click too. Asking again would drop the filter above,
        // and an arrow key in the next frame would take the keyboard away.
        if !has_focus && (bg_resp.clicked() || bg_resp.drag_started()) {
            ui.memory_mut(|m| m.request_focus(editor_id));
        }
        // Flush any queued user edits once a grouped client edit hold expires.
        if !effective_readonly && !buf.is_typing_locked(now_ms) && !buf.queued_user_actions.is_empty() {
            let queued = std::mem::take(&mut buf.queued_user_actions);
            let max_elem = THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM;
            for act in queued {
                match act {
                    QueuedUserAction::Insert(t) => {
                        code_replace_selection(buf, t.as_bytes(), now_ms, max_elem);
                    }
                    QueuedUserAction::Backspace => {
                        code_delete_selection_or_char(buf, false, now_ms, max_elem);
                    }
                    QueuedUserAction::Delete => {
                        code_delete_selection_or_char(buf, true, now_ms, max_elem);
                    }
                }
            }
        }

        // Only handle keyboard events when this editor has keyboard focus (Step 41).
        let mut cursor_moved = false;
        if has_focus && buf.loaded {
            let max_elem = THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM;
            let locked = buf.is_typing_locked(now_ms);
            let (events, modifiers) = ui.input(|i| (i.events.clone(), i.modifiers));
            let mut copy_text: Option<String> = None;

            for ev in events {
                match ev {
                    egui::Event::Copy => {
                        let (lo, hi) = code_sel_range(buf);
                        if hi > lo && buf.text.is_char_boundary(lo) && buf.text.is_char_boundary(hi) {
                            copy_text = Some(buf.text[lo..hi].to_string());
                        }
                    }
                    egui::Event::Cut => {
                        let (lo, hi) = code_sel_range(buf);
                        if hi > lo && buf.text.is_char_boundary(lo) && buf.text.is_char_boundary(hi) {
                            copy_text = Some(buf.text[lo..hi].to_string());
                            if !effective_readonly && !locked {
                                code_replace_selection(buf, b"", now_ms, max_elem);
                                cursor_moved = true;
                            }
                        }
                    }
                    egui::Event::Paste(t) => {
                        let t = t.replace("\r\n", "\n").replace('\r', "\n");
                        if !effective_readonly && !t.is_empty() {
                            if locked {
                                buf.queued_user_actions.push(QueuedUserAction::Insert(t));
                            } else {
                                code_replace_selection(buf, t.as_bytes(), now_ms, max_elem);
                                cursor_moved = true;
                            }
                        }
                    }
                    egui::Event::Text(t) => {
                        if modifiers.ctrl || modifiers.command || modifiers.mac_cmd {
                            continue;
                        }
                        if !effective_readonly {
                            if locked {
                                buf.queued_user_actions.push(QueuedUserAction::Insert(t));
                            } else {
                                code_replace_selection(buf, t.as_bytes(), now_ms, max_elem);
                                cursor_moved = true;
                            }
                        }
                    }
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers: kmod,
                        ..
                    } => {
                        let primary = kmod.command || kmod.ctrl || kmod.mac_cmd;
                        let shift = kmod.shift;
                        match key {
                            egui::Key::A if primary => {
                                buf.anchor = 0;
                                buf.cursor = buf.text.len() as u32;
                            }
                            egui::Key::C if primary => {
                                let (lo, hi) = code_sel_range(buf);
                                if hi > lo && buf.text.is_char_boundary(lo) && buf.text.is_char_boundary(hi) {
                                    copy_text = Some(buf.text[lo..hi].to_string());
                                }
                            }
                            egui::Key::X if primary && !effective_readonly => {
                                let (lo, hi) = code_sel_range(buf);
                                if hi > lo && buf.text.is_char_boundary(lo) && buf.text.is_char_boundary(hi) {
                                    copy_text = Some(buf.text[lo..hi].to_string());
                                    if !locked {
                                        code_replace_selection(buf, b"", now_ms, max_elem);
                                        cursor_moved = true;
                                    }
                                }
                            }
                            egui::Key::ArrowLeft => {
                                let cur = (buf.cursor as usize).min(buf.text.len());
                                let next = if primary || kmod.alt {
                                    code_word_left(&buf.text, cur)
                                } else {
                                    code_prev_char(&buf.text, cur)
                                };
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::ArrowRight => {
                                let cur = (buf.cursor as usize).min(buf.text.len());
                                let next = if primary || kmod.alt {
                                    code_word_right(&buf.text, cur)
                                } else {
                                    code_next_char(&buf.text, cur)
                                };
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::ArrowUp => {
                                let next = code_move_vertical(buf, -1);
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::ArrowDown => {
                                let next = code_move_vertical(buf, 1);
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::PageUp => {
                                let next = code_move_vertical(buf, -(page_lines as isize));
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::PageDown => {
                                let next = code_move_vertical(buf, page_lines as isize);
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::Home => {
                                let next = if primary {
                                    0
                                } else {
                                    code_line_start(&buf.text, buf.cursor as usize)
                                };
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::End => {
                                let next = if primary {
                                    buf.text.len()
                                } else {
                                    code_line_end(&buf.text, buf.cursor as usize)
                                };
                                code_set_cursor(buf, next, shift);
                                cursor_moved = true;
                            }
                            egui::Key::Enter if !effective_readonly => {
                                if locked {
                                    buf.queued_user_actions
                                        .push(QueuedUserAction::Insert("\n".to_string()));
                                } else {
                                    code_replace_selection(buf, b"\n", now_ms, max_elem);
                                    cursor_moved = true;
                                }
                            }
                            egui::Key::Tab if !effective_readonly => {
                                if locked {
                                    buf.queued_user_actions
                                        .push(QueuedUserAction::Insert("\t".to_string()));
                                } else {
                                    code_replace_selection(buf, b"\t", now_ms, max_elem);
                                    cursor_moved = true;
                                }
                            }
                            egui::Key::Backspace if !effective_readonly => {
                                if locked {
                                    buf.queued_user_actions.push(QueuedUserAction::Backspace);
                                } else {
                                    code_delete_selection_or_char(buf, false, now_ms, max_elem);
                                    cursor_moved = true;
                                }
                            }
                            egui::Key::Delete if !effective_readonly => {
                                if locked {
                                    buf.queued_user_actions.push(QueuedUserAction::Delete);
                                } else {
                                    code_delete_selection_or_char(buf, true, now_ms, max_elem);
                                    cursor_moved = true;
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            if let Some(txt) = copy_text {
                ui.ctx().copy_text(txt);
            }
        }

        if cursor_moved {
            buf.scroll_to_cursor = true;
        }

        let mut scroll = egui::ScrollArea::both()
            .id_salt(("code_editor", buf.tab_id, buf.elem_id))
            .max_height(avail_h)
            .auto_shrink([false, false]);

        if buf.scroll_to_cursor {
            let cur_line = code_byte_to_line(buf, buf.cursor as usize);
            let rh = row_height + ui.spacing().item_spacing.y;
            let vis = (avail_h / rh) as usize;
            let top = buf.top_line as usize;
            if cur_line < top + 1 || cur_line + 2 > top + vis {
                let target_y = (cur_line as f32 * rh - avail_h * 0.3).max(0.0);
                scroll = scroll.vertical_scroll_offset(target_y);
            }
            buf.scroll_to_cursor = false;
        }

        let (sel_lo, sel_hi) = code_sel_range(buf);
        let cursor_off = (buf.cursor as usize).min(buf.text.len());
        let blink_on = !has_focus || ((now_ms / 500) % 2 == 0);
        let tab_id = buf.tab_id;
        let elem_id = buf.elem_id;

        let out = scroll.show_rows(ui, row_height, line_count, |ui, row_range| {
            let first = row_range.start;
            buf.top_line = first as u32;
            let count = row_range.end.saturating_sub(first);
            vis_lines_out = count.min(u16::MAX as usize) as u16;
            let starts = buf.line_starts().to_vec();
            let lines: Vec<(usize, String)> = buf
                .visible_lines(first, count)
                .into_iter()
                .enumerate()
                .map(|(off, s)| (starts[first + off], s.to_owned()))
                .collect();
            let stopped = buf.marks.get(&5).cloned();
            let breakpoints = buf.marks.get(&1).cloned();
            let disabled_bps = buf.marks.get(&2).cloned();
            let errors = buf.marks.get(&3).cloned();
            let warnings = buf.marks.get(&4).cloned();
            let changed = buf.marks.get(&6).cloned();
            let font = egui::FontId::monospace(13.0);

            if !ui.input(|i| i.pointer.primary_down()) {
                buf.text_drag = false;
            }
            let drag_at = ui.input(|i| i.pointer.interact_pos()).filter(|_| buf.text_drag).map(|p| {
                // Above or below the editor: scroll, and select up to the edge.
                let clip = ui.clip_rect();
                let rh = row_height + ui.spacing().item_spacing.y;
                if p.y < clip.top() {
                    ui.scroll_with_delta(egui::vec2(0.0, rh));
                    ui.ctx().request_repaint();
                } else if p.y > clip.bottom() {
                    ui.scroll_with_delta(egui::vec2(0.0, -rh));
                    ui.ctx().request_repaint();
                }
                egui::pos2(p.x, p.y.clamp(clip.top() + 1.0, clip.bottom() - 1.0))
            });

            for (offset, (line_byte_start, line_text)) in lines.iter().enumerate() {
                let line_idx = first + offset;
                let line_idx_u32 = line_idx as u32;
                let display_line_no = line_idx + 1;
                // All mark lookups use 0-based line indices (Step 44).
                let is_stopped = stopped.as_ref().is_some_and(|v| v.contains(&line_idx_u32));
                let has_bp = breakpoints.as_ref().is_some_and(|v| v.contains(&line_idx_u32));
                let has_dis_bp = disabled_bps.as_ref().is_some_and(|v| v.contains(&line_idx_u32));
                let has_err = errors.as_ref().is_some_and(|v| v.contains(&line_idx_u32));
                let has_warn = warnings.as_ref().is_some_and(|v| v.contains(&line_idx_u32));
                let has_chg = changed.as_ref().is_some_and(|v| v.contains(&line_idx_u32));
                let (marker, marker_color) = if has_bp {
                    ("●", egui::Color32::from_rgb(220, 80, 80))
                } else if has_dis_bp {
                    ("○", ui.visuals().weak_text_color())
                } else if has_err {
                    ("!", egui::Color32::from_rgb(220, 80, 80))
                } else if has_warn {
                    ("▲", egui::Color32::from_rgb(230, 180, 60))
                } else if has_chg {
                    ("│", egui::Color32::from_rgb(80, 170, 230))
                } else {
                    (" ", ui.visuals().weak_text_color())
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
                        if rs > pos
                            && line_text.is_char_boundary(pos)
                            && line_text.is_char_boundary(rs)
                        {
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
                        if re > rs
                            && line_text.is_char_boundary(rs)
                            && line_text.is_char_boundary(re)
                        {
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

                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let row_resp = ui.horizontal(|ui| {
                    let g_resp = ui.add_sized(
                        [gutter_width, row_height],
                        egui::Label::new(
                            egui::RichText::new(format!("{marker}{display_line_no:>4}"))
                                .monospace()
                                .color(marker_color),
                        )
                        .sense(egui::Sense::click()),
                    );
                    if g_resp.clicked() {
                        // Margin click reports 0-based line index (Step 44).
                        buf.pending_margin_clicks.push(line_idx_u32);
                    }
                    if let Some(mstore) = menus {
                        if let Some(entries) = mstore.get(tab_id, elem_id, 2) {
                            g_resp.context_menu(|cui| {
                                for e in entries {
                                    if (e.flags & (1 << 2)) != 0 {
                                        cui.separator();
                                    }
                                    let enabled = (e.flags & (1 << 0)) == 0;
                                    let label = if (e.flags & (1 << 1)) != 0 {
                                        format!("✓ {}", e.text)
                                    } else {
                                        e.text.clone()
                                    };
                                    if cui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                                        menu_events.push(ItemEvtMsg {
                                            tab_id,
                                            elem_id,
                                            kind: THINS_ITEM_EVT_MENU,
                                            entry_id: e.entry_id,
                                            item: line_idx_u32,
                                        });
                                        cui.close();
                                    }
                                }
                            });
                        }
                    }

                    let text_w = galley.size().x.max(ui.available_width()).max(40.0);
                    let (text_rect, text_resp) = ui.allocate_exact_size(
                        egui::vec2(text_w, row_height),
                        egui::Sense::click_and_drag(),
                    );
                    let text_pos = egui::pos2(text_rect.left(), text_rect.top());

                    // Paint selection highlight intersecting this line.
                    let line_byte_end = line_byte_start + line_text.len();
                    if sel_hi > sel_lo && sel_lo <= line_byte_end && sel_hi >= *line_byte_start {
                        let s0 = sel_lo.max(*line_byte_start) - *line_byte_start;
                        let s1 = sel_hi.min(line_byte_end) - *line_byte_start;
                        let c0 = line_text[..s0.min(line_text.len())].chars().count();
                        let c1 = line_text[..s1.min(line_text.len())].chars().count();
                        let x0 = galley.pos_from_cursor(egui::text::CCursor::new(c0)).left() + text_pos.x;
                        let mut x1 = galley.pos_from_cursor(egui::text::CCursor::new(c1)).left() + text_pos.x;
                        if sel_hi > line_byte_end {
                            x1 += 6.0;
                        }
                        if x1 > x0 {
                            ui.painter().rect_filled(
                                egui::Rect::from_min_max(
                                    egui::pos2(x0, text_rect.top()),
                                    egui::pos2(x1, text_rect.bottom()),
                                ),
                                0.0,
                                ui.visuals().selection.bg_fill,
                            );
                        }
                    }

                    ui.painter().galley(text_pos, galley.clone(), base_color);

                    // Paint blinking cursor on the cursor's line.
                    if has_focus && blink_on && cursor_off >= *line_byte_start && cursor_off <= line_byte_end {
                        let c_idx = line_text[..(cursor_off - *line_byte_start).min(line_text.len())]
                            .chars()
                            .count();
                        let cx = galley.pos_from_cursor(egui::text::CCursor::new(c_idx)).left() + text_pos.x;
                        ui.painter().line_segment(
                            [egui::pos2(cx, text_rect.top() + 1.0), egui::pos2(cx, text_rect.bottom() - 1.0)],
                            egui::Stroke::new(1.5_f32, ui.visuals().strong_text_color()),
                        );
                    }

                    // Pointer click, drag-select, and double-click word selection via Galley.
                    if let Some(pointer_pos) = text_resp.interact_pointer_pos() {
                        let local = pointer_pos - text_pos;
                        let cc: usize = galley.cursor_from_pos(local).index.into();
                        let byte_in_line = line_text
                            .char_indices()
                            .nth(cc)
                            .map(|(b, _)| b)
                            .unwrap_or(line_text.len());
                        let target_off = *line_byte_start + byte_in_line;
                        if text_resp.double_clicked() {
                            ui.memory_mut(|m| m.request_focus(editor_id));
                            let (ws, we) = code_word_bounds(&buf.text, target_off);
                            buf.anchor = ws as u32;
                            buf.cursor = we as u32;
                        } else if text_resp.clicked() {
                            ui.memory_mut(|m| m.request_focus(editor_id));
                            let shift = ui.input(|i| i.modifiers.shift);
                            code_set_cursor(buf, target_off, shift);
                        } else if text_resp.drag_started_by(egui::PointerButton::Primary) {
                            ui.memory_mut(|m| m.request_focus(editor_id));
                            // From where the button went down, not where the drag was noticed.
                            let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(pointer_pos);
                            let cc: usize = galley.cursor_from_pos(from - text_pos).index.into();
                            let b = line_text.char_indices().nth(cc).map_or(line_text.len(), |(b, _)| b);
                            buf.anchor = (*line_byte_start + b) as u32;
                            buf.cursor = buf.anchor;
                            buf.text_drag = true;
                        }
                    }
                    // A drag can go over any line, so each line looks if the pointer is on it.
                    if let Some(p) = drag_at {
                        let next = text_rect.top() + row_height + ui.spacing().item_spacing.y;
                        if p.y >= next && line_idx + 1 == line_count {
                            buf.cursor = buf.text.len() as u32;
                        } else if (p.y >= text_rect.top() || offset == 0) && (p.y < next || offset + 1 == lines.len()) {
                            let x = egui::vec2(p.x - text_pos.x, row_height * 0.5);
                            let cc: usize = galley.cursor_from_pos(x).index.into();
                            let b = line_text.char_indices().nth(cc).map_or(line_text.len(), |(b, _)| b);
                            buf.cursor = (*line_byte_start + b) as u32;
                        }
                    }

                    if text_resp.secondary_clicked() {
                        if let Some(p) = text_resp.interact_pointer_pos() {
                            let cc: usize = galley.cursor_from_pos(p - text_pos).index.into();
                            let b = line_text.char_indices().nth(cc).map_or(line_text.len(), |(b, _)| b);
                            buf.menu_at = (*line_byte_start + b) as u32;
                        }
                    }
                    // Right-click menu on editor text (menu_no = 1), preserving selection (Step 43).
                    if let Some(mstore) = menus {
                        if let Some(entries) = mstore.get(tab_id, elem_id, 1) {
                            text_resp.context_menu(|cui| {
                                for e in entries {
                                    if (e.flags & (1 << 2)) != 0 {
                                        cui.separator();
                                    }
                                    let enabled = (e.flags & (1 << 0)) == 0;
                                    let label = if (e.flags & (1 << 1)) != 0 {
                                        format!("✓ {}", e.text)
                                    } else {
                                        e.text.clone()
                                    };
                                    if cui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                                        menu_events.push(ItemEvtMsg {
                                            tab_id,
                                            elem_id,
                                            kind: THINS_ITEM_EVT_MENU,
                                            entry_id: e.entry_id,
                                            item: buf.menu_at,
                                        });
                                        cui.close();
                                    }
                                }
                            });
                        }
                    }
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
        self.pending_item_events.extend(menu_events);
        self.last_code_vis_lines = vis_lines_out;
        self.last_rect = Some(out.inner_rect);
    }

    fn draw_list(
        &mut self,
        tab_id: u16,
        elem_id: u16,
        tree: &mut ListTree,
        disabled: bool,
    ) {
        let menus = self.menus;
        let mut menu_events: Vec<ItemEvtMsg> = Vec::new();
        let ui = self.current_ui();
        let list_id = ui.make_persistent_id(("list_tree_widget", tab_id, elem_id));
        let bg = egui::Rect::from_min_size(ui.available_rect_before_wrap().min, egui::vec2(ui.available_width(), ui.available_height().max(160.0)));
        if ui.interact(bg, list_id, egui::Sense::click()).clicked() && !ui.memory(|m| m.has_focus(list_id)) {
            ui.memory_mut(|m| m.request_focus(list_id));
        }
        let has_focus = ui.memory(|m| m.has_focus(list_id));
        if has_focus {
            ui.memory_mut(|m| m.set_focus_lock_filter(list_id, egui::EventFilter { tab: false, horizontal_arrows: true, vertical_arrows: true, escape: false }));
        }
        let visible = tree.visible_rows();
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        let mut emit: Vec<ItemEvtMsg> = Vec::new();
        let mut toggle_expand: Option<(u32, bool)> = None;

        // Only handle keyboard navigation when this list has focus (Step 41).
        if has_focus && !disabled && !visible.is_empty() {
            let cur_pos = tree
                .selected_row
                .and_then(|sel| visible.iter().position(|&(rid, _)| rid == sel));
            ui.input(|i| {
                if i.key_pressed(egui::Key::ArrowDown) {
                    let next = cur_pos.map_or(0, |p| (p + 1).min(visible.len() - 1));
                    let rid = visible[next].0;
                    if tree.selected_row != Some(rid) {
                        tree.selected_row = Some(rid);
                        emit.push(ItemEvtMsg {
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
                        emit.push(ItemEvtMsg {
                            tab_id,
                            elem_id,
                            kind: THINS_ITEM_EVT_SELECT,
                            entry_id: 0,
                            item: rid,
                        });
                    }
                } else if let Some(sel) = tree.selected_row {
                    if i.key_pressed(egui::Key::Enter) {
                        emit.push(ItemEvtMsg {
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
            .max_height(ui.available_height().max(160.0))
            .show_rows(ui, row_height, visible.len(), |ui, range| {
                for &(row_id, depth) in &visible[range] {
                    if let Some(row) = tree.rows.get(&row_id) {
                        let indent = depth as f32 * 14.0;
                        let has_kids = (row.flags & THINS_LIST_ROW_HAS_CHILDREN) != 0;
                        let expanded = (row.flags & THINS_LIST_ROW_EXPANDED) != 0;
                        let menu_no = row.menu_no;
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
                                if ui
                                    .add_enabled(!disabled, egui::Button::new(tri).frame(false))
                                    .clicked()
                                {
                                    toggle_expand = Some((row_id, !expanded));
                                }
                            } else {
                                ui.add_space(16.0);
                            }
                            let resp = ui.add_enabled(
                                !disabled,
                                egui::Button::selectable(selected, text),
                            );
                            if resp.clicked() && !disabled {
                                ui.memory_mut(|m| m.request_focus(list_id));
                                tree.selected_row = Some(row_id);
                                emit.push(ItemEvtMsg {
                                    tab_id,
                                    elem_id,
                                    kind: THINS_ITEM_EVT_SELECT,
                                    entry_id: 0,
                                    item: row_id,
                                });
                            }
                            if resp.secondary_clicked() && !disabled {
                                ui.memory_mut(|m| m.request_focus(list_id));
                                tree.selected_row = Some(row_id);
                            }
                            if resp.double_clicked() && !disabled {
                                emit.push(ItemEvtMsg {
                                    tab_id,
                                    elem_id,
                                    kind: THINS_ITEM_EVT_OPEN,
                                    entry_id: 0,
                                    item: row_id,
                                });
                            }
                            if let Some(mstore) = menus {
                                if let Some(entries) = mstore.get(tab_id, elem_id, menu_no) {
                                    resp.context_menu(|cui| {
                                        for e in entries {
                                            if (e.flags & (1 << 2)) != 0 {
                                                cui.separator();
                                            }
                                            let enabled = (e.flags & (1 << 0)) == 0;
                                            let label = if (e.flags & (1 << 1)) != 0 {
                                                format!("✓ {}", e.text)
                                            } else {
                                                e.text.clone()
                                            };
                                            if cui
                                                .add_enabled(enabled, egui::Button::new(label))
                                                .clicked()
                                            {
                                                menu_events.push(ItemEvtMsg {
                                                    tab_id,
                                                    elem_id,
                                                    kind: THINS_ITEM_EVT_MENU,
                                                    entry_id: e.entry_id,
                                                    item: row_id,
                                                });
                                                cui.close();
                                            }
                                        }
                                    });
                                }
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
            emit.push(ItemEvtMsg {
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
        self.pending_item_events.extend(menu_events);
        self.last_rect = Some(out.inner_rect);
    }
}

fn code_sel_range(buf: &CodeBuffer) -> (usize, usize) {
    let a = (buf.anchor as usize).min(buf.text.len());
    let b = (buf.cursor as usize).min(buf.text.len());
    (a.min(b), a.max(b))
}

fn code_set_cursor(buf: &mut CodeBuffer, off: usize, extend_selection: bool) {
    let clamped = off.min(buf.text.len()) as u32;
    buf.cursor = clamped;
    if !extend_selection {
        buf.anchor = clamped;
    }
}

fn code_prev_char(text: &str, off: usize) -> usize {
    let mut i = off.min(text.len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn code_next_char(text: &str, off: usize) -> usize {
    let mut i = off.min(text.len());
    if i >= text.len() {
        return text.len();
    }
    i += 1;
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn code_word_left(text: &str, off: usize) -> usize {
    let mut i = off.min(text.len());
    while i > 0 {
        let p = code_prev_char(text, i);
        let ch = text[p..i].chars().next().unwrap_or(' ');
        if is_word_char(ch) {
            break;
        }
        i = p;
    }
    while i > 0 {
        let p = code_prev_char(text, i);
        let ch = text[p..i].chars().next().unwrap_or(' ');
        if !is_word_char(ch) {
            break;
        }
        i = p;
    }
    i
}

fn code_word_right(text: &str, off: usize) -> usize {
    let mut i = off.min(text.len());
    while i < text.len() {
        let n = code_next_char(text, i);
        let ch = text[i..n].chars().next().unwrap_or(' ');
        if !is_word_char(ch) {
            break;
        }
        i = n;
    }
    while i < text.len() {
        let n = code_next_char(text, i);
        let ch = text[i..n].chars().next().unwrap_or(' ');
        if is_word_char(ch) {
            break;
        }
        i = n;
    }
    i
}

fn code_word_bounds(text: &str, off: usize) -> (usize, usize) {
    let mut s = off.min(text.len());
    let mut e = s;
    while s > 0 {
        let p = code_prev_char(text, s);
        let ch = text[p..s].chars().next().unwrap_or(' ');
        if !is_word_char(ch) {
            break;
        }
        s = p;
    }
    while e < text.len() {
        let n = code_next_char(text, e);
        let ch = text[e..n].chars().next().unwrap_or(' ');
        if !is_word_char(ch) {
            break;
        }
        e = n;
    }
    (s, e)
}

fn code_line_start(text: &str, off: usize) -> usize {
    let end = off.min(text.len());
    match text.as_bytes()[..end].iter().rposition(|&b| b == b'\n') {
        Some(pos) => pos + 1,
        None => 0,
    }
}

fn code_line_end(text: &str, off: usize) -> usize {
    let start = off.min(text.len());
    match text.as_bytes()[start..].iter().position(|&b| b == b'\n') {
        Some(rel) => start + rel,
        None => text.len(),
    }
}

fn code_byte_to_line(buf: &mut CodeBuffer, off: usize) -> usize {
    let clamped = off.min(buf.text.len());
    let starts = buf.line_starts();
    match starts.binary_search(&clamped) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
}

fn code_move_vertical(buf: &mut CodeBuffer, delta_lines: isize) -> usize {
    let cur = (buf.cursor as usize).min(buf.text.len());
    let line = code_byte_to_line(buf, cur);
    let starts = buf.line_starts().to_vec();
    let col_chars = buf.text[starts[line]..cur].chars().count();
    let target_line = (line as isize + delta_lines).clamp(0, starts.len().saturating_sub(1) as isize) as usize;
    let ls = starts[target_line];
    let le = if target_line + 1 < starts.len() {
        starts[target_line + 1].saturating_sub(1)
    } else {
        buf.text.len()
    };
    let slice = &buf.text[ls..le];
    let byte_in_line = slice
        .char_indices()
        .nth(col_chars)
        .map(|(b, _)| b)
        .unwrap_or(slice.len());
    ls + byte_in_line
}

fn code_replace_selection(buf: &mut CodeBuffer, data: &[u8], now_ms: u64, max_elem: usize) {
    let (lo, hi) = code_sel_range(buf);
    if let Ok(emitted) = buf.apply_user_edit(lo as u32, (hi - lo) as u32, data, now_ms, max_elem) {
        buf.cursor = (lo + data.len()) as u32;
        buf.anchor = buf.cursor;
        buf.pending_code_events.extend(emitted);
    }
}

fn code_delete_selection_or_char(
    buf: &mut CodeBuffer,
    forward: bool,
    now_ms: u64,
    max_elem: usize,
) {
    let (lo, hi) = code_sel_range(buf);
    if hi > lo {
        code_replace_selection(buf, b"", now_ms, max_elem);
    } else if forward {
        let cur = (buf.cursor as usize).min(buf.text.len());
        let next = code_next_char(&buf.text, cur);
        if next > cur {
            if let Ok(emitted) =
                buf.apply_user_edit(cur as u32, (next - cur) as u32, b"", now_ms, max_elem)
            {
                buf.anchor = buf.cursor;
                buf.pending_code_events.extend(emitted);
            }
        }
    } else {
        let cur = (buf.cursor as usize).min(buf.text.len());
        let prev = code_prev_char(&buf.text, cur);
        if cur > prev {
            if let Ok(emitted) =
                buf.apply_user_edit(prev as u32, (cur - prev) as u32, b"", now_ms, max_elem)
            {
                buf.cursor = prev as u32;
                buf.anchor = buf.cursor;
                buf.pending_code_events.extend(emitted);
            }
        }
    }
}

pub fn code_style_color(style: u16, plain: egui::Color32) -> egui::Color32 {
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

pub struct ThinDockViewer<'a> {
    pub session: &'a mut SessionState,
    pub placeholders: &'a HashSet<u16>,
    pub server_now_ms: u64,
    pub dock_action: Option<TabDockAction>,
}

/// Deferred layout action requested from a tab context menu.
#[derive(Debug, Clone)]
pub enum TabDockAction {
    SplitEdge { tab_id: u16, edge: DockDropEdge },
    WindowEdge { tab_id: u16, edge: DockDropEdge },
    MoveToTab { tab_id: u16, target_tab: u16 },
    CloseOthers { keep_tab: u16 },
}

impl<'a> egui_dock::TabViewer for ThinDockViewer<'a> {
    type Tab = u16;

    fn id(&mut self, tab_id: &mut Self::Tab) -> egui::Id {
        egui::Id::unique(("dock_tab", self.session.session_id, *tab_id))
    }

    fn title(&mut self, tab_id: &mut Self::Tab) -> egui::WidgetText {
        if self.placeholders.contains(tab_id) {
            return "".into();
        }
        match self.session.tabs.get(tab_id) {
            Some(tab) if tab.is_modified() => format!("{} *", tab.title).into(),
            Some(tab) => tab.title.clone().into(),
            None => format!("Tab {}", *tab_id).into(),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab_id: &mut Self::Tab) {
        if self.placeholders.contains(tab_id) {
            return;
        }
        let sid = self.session.session_id;
        let menus_clone = self.session.menus.clone();
        let mut menu_events = Vec::new();
        let mut adapter = EguiBackendAdapter::with_context(
            ui,
            self.server_now_ms,
            Some(&menus_clone),
            &mut menu_events,
        );
        UiHost::render_tab(&mut adapter, self.session, sid, *tab_id);
        self.session.pending_item_events.extend(menu_events);
    }

    fn is_closeable(&self, tab_id: &Self::Tab) -> bool {
        if self.placeholders.contains(tab_id) {
            return false;
        }
        self.session
            .tabs
            .get(tab_id)
            .is_some_and(|t| t.is_closable())
    }

    fn allowed_in_windows(&self, _tab_id: &mut Self::Tab) -> bool {
        // A view in a window of its own isn't part of the layout message.
        false
    }

    fn on_close(&mut self, tab_id: &mut Self::Tab) -> egui_dock::tab_viewer::OnCloseResponse {
        if self.placeholders.contains(tab_id) {
            return egui_dock::tab_viewer::OnCloseResponse::Ignore;
        }
        self.session.push_event(UiEvent {
            session_id: self.session.session_id,
            tab_id: *tab_id,
            elem_id: 0,
            evt_type: THINS_EVT_TAB_CLOSE,
            val: *tab_id as u32,
            text: String::new(),
        });
        // Never close locally; wait for client to delete/close tab.
        egui_dock::tab_viewer::OnCloseResponse::Ignore
    }

    fn context_menu(
        &mut self,
        ui: &mut egui::Ui,
        tab_id: &mut Self::Tab,
        _path: egui_dock::NodePath,
    ) {
        if self.placeholders.contains(tab_id) {
            return;
        }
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
                    self.session.pending_item_events.push_back(ItemEvtMsg {
                        tab_id: *tab_id,
                        elem_id: 0,
                        kind: THINS_ITEM_EVT_MENU,
                        entry_id: e.entry_id,
                        item: 0,
                    });
                    ui.close();
                }
            }
            ui.separator();
        }
        ui.menu_button("Move to", |mui| {
            if mui.button("Left Edge").clicked() {
                self.dock_action = Some(TabDockAction::WindowEdge {
                    tab_id: *tab_id,
                    edge: DockDropEdge::Left,
                });
                mui.close();
            }
            if mui.button("Right Edge").clicked() {
                self.dock_action = Some(TabDockAction::WindowEdge {
                    tab_id: *tab_id,
                    edge: DockDropEdge::Right,
                });
                mui.close();
            }
            if mui.button("Bottom Edge").clicked() {
                self.dock_action = Some(TabDockAction::WindowEdge {
                    tab_id: *tab_id,
                    edge: DockDropEdge::Bottom,
                });
                mui.close();
            }
            if let Some(layout) = &self.session.dock_layout {
                let mut others = Vec::new();
                for node in &layout.nodes {
                    if let DockNode::Stack {
                        shown_tab, tab_ids, ..
                    } = node
                    {
                        if !tab_ids.contains(tab_id) {
                            let target = if *shown_tab != 0 {
                                *shown_tab
                            } else {
                                tab_ids.first().copied().unwrap_or(0)
                            };
                            if target != 0 {
                                let name = self
                                    .session
                                    .tabs
                                    .get(&target)
                                    .map(|t| t.title.clone())
                                    .unwrap_or_else(|| format!("Tab {target}"));
                                others.push((target, name));
                            }
                        }
                    }
                }
                if !others.is_empty() {
                    mui.separator();
                    for (target, name) in others {
                        if mui.button(name).clicked() {
                            self.dock_action = Some(TabDockAction::MoveToTab {
                                tab_id: *tab_id,
                                target_tab: target,
                            });
                            mui.close();
                        }
                    }
                }
            }
        });
        ui.menu_button("Split", |sui| {
            for (label, edge) in [
                ("Left", DockDropEdge::Left),
                ("Right", DockDropEdge::Right),
                ("Up", DockDropEdge::Top),
                ("Down", DockDropEdge::Bottom),
            ] {
                if sui.button(label).clicked() {
                    self.dock_action = Some(TabDockAction::SplitEdge {
                        tab_id: *tab_id,
                        edge,
                    });
                    sui.close();
                }
            }
        });
        if self.session.tabs.get(tab_id).is_some_and(|t| t.is_closable())
            && ui.button("Close").clicked()
        {
            self.session.push_event(UiEvent {
                session_id: self.session.session_id,
                tab_id: *tab_id,
                elem_id: 0,
                evt_type: THINS_EVT_TAB_CLOSE,
                val: *tab_id as u32,
                text: String::new(),
            });
            ui.close();
        }
        if ui.button("Close Others").clicked() {
            self.dock_action = Some(TabDockAction::CloseOthers { keep_tab: *tab_id });
            ui.close();
        }
        if self.session.initial_dock_layout.is_some() && ui.button("Reset Layout").clicked() {
            if self.session.reset_dock_layout() {
                self.session.pending_layout_event = self.session.dock_layout.clone();
            }
            ui.close();
        }
    }
}

pub fn wire_key_to_egui(code: u16) -> Option<egui::Key> {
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

pub fn match_session_shortcuts(ctx: &egui::Context, sess: &mut SessionState) {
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

/// Which sessions are drawn, and which one gets the shortcuts, when several are open.
#[derive(Default)]
pub struct SessionSwitch {
    known: Vec<u16>,
    shown: Option<u16>,
    keyboard: Option<u16>,
    focus_before: Option<egui::Id>,
}

impl SessionSwitch {
    /// Call once per frame, before the sessions, with `(session, title, fills the window)`.
    /// Only one session can fill the window, so with several there is a row to choose from.
    pub fn begin(&mut self, ui: &mut egui::Ui, sessions: &[(u16, String, bool)]) {
        let open = |sid: Option<u16>| sid.filter(|s| sessions.iter().any(|(o, _, _)| o == s));
        self.keyboard = open(self.keyboard);
        self.shown = open(self.shown);
        let filling: Vec<_> = sessions.iter().filter(|(_, _, fill)| *fill).collect();
        let mut chosen = filling.iter().find(|(s, _, _)| !self.known.contains(s)).map(|(s, _, _)| *s);
        self.known = sessions.iter().map(|(s, _, _)| *s).collect();
        if filling.len() > 1 {
            ui.horizontal_wrapped(|row| {
                for (sid, title, _) in &filling {
                    if row.selectable_label(self.shown == Some(*sid), format!("{title} (Session {sid})")).clicked() {
                        chosen = Some(*sid);
                    }
                }
            });
            ui.separator();
        }
        if chosen.is_some() {
            self.shown = chosen;
            self.keyboard = chosen;
        }
        if self.shown.is_none() {
            self.shown = filling.first().map(|(s, _, _)| *s);
        }
    }

    pub fn is_drawn(&self, sid: u16, fills: bool) -> bool {
        !fills || self.shown == Some(sid)
    }

    /// The session the person last clicked or typed in gets the shortcuts.
    pub fn gets_shortcuts(&self, sid: u16) -> bool {
        self.keyboard.or(self.shown).or(self.known.first().copied()) == Some(sid)
    }

    pub fn before_session(&mut self, ctx: &egui::Context) {
        self.focus_before = ctx.memory(|m| m.focused());
    }

    pub fn after_session(&mut self, ctx: &egui::Context, sid: u16) {
        let now = ctx.memory(|m| m.focused());
        if now.is_some() && now != self.focus_before {
            self.keyboard = Some(sid);
        }
    }
}

/// Renders a single session into `ui` (used by both `ThinServerApp` and headless tests).
/// Every widget id is made inside the session's own, as two clients can use the same tab numbers.
pub fn render_session_in_ui(
    ui: &mut egui::Ui,
    sess: &mut SessionState,
    dock_states: &mut HashMap<u16, SessionDockState>,
    console_attached: bool,
    is_console_open: &mut bool,
    server_now_ms: u64,
    emit_shortcuts: bool,
) {
    ui.push_id(("session", sess.session_id), |ui| {
        render_session_contents(ui, sess, dock_states, console_attached, is_console_open, server_now_ms, emit_shortcuts);
    });
}

fn render_session_contents(
    ui: &mut egui::Ui,
    sess: &mut SessionState,
    dock_states: &mut HashMap<u16, SessionDockState>,
    console_attached: bool,
    is_console_open: &mut bool,
    server_now_ms: u64,
    emit_shortcuts: bool,
) {
    let sid = sess.session_id;
    if emit_shortcuts {
        match_session_shortcuts(ui.ctx(), sess);
    }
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
            let entry = dock_states.entry(sid).or_insert_with(|| {
                let mut sd = SessionDockState::from_layout(&layout, &tab_ids, sess.active_tab_id);
                sd.revision = sess.dock_revision;
                sd
            });
            if entry.revision != sess.dock_revision {
                let mut sd = SessionDockState::from_layout(&layout, &tab_ids, sess.active_tab_id);
                sd.revision = sess.dock_revision;
                *entry = sd;
            }
            entry.reconcile_tabs(&tab_ids);

            let mut viewer = ThinDockViewer {
                session: sess,
                placeholders: &entry.placeholders,
                server_now_ms,
                dock_action: None,
            };
            egui_dock::DockArea::new(&mut entry.state).id(egui::Id::unique(("session_dock", sid))).show_inside(ui, &mut viewer);
            let deferred_action = viewer.dock_action.take();

            if let Some(action) = deferred_action {
                match action {
                    TabDockAction::SplitEdge { tab_id, edge } => {
                        if let Some(cur) = &mut sess.dock_layout {
                            let target_idx = cur.nodes.iter().position(|n| {
                                matches!(n, DockNode::Stack { tab_ids, .. } if tab_ids.contains(&tab_id))
                            });
                            if let Some(idx) = target_idx {
                                if cur.drop_tab(tab_id, idx, edge) {
                                    sess.dock_revision = sess.dock_revision.wrapping_add(1);
                                    sess.pending_layout_event = Some(cur.clone());
                                }
                            }
                        }
                    }
                    TabDockAction::WindowEdge { tab_id, edge } => {
                        if let Some(cur) = &mut sess.dock_layout {
                            if cur.move_tab_to_window_edge(tab_id, edge) {
                                sess.dock_revision = sess.dock_revision.wrapping_add(1);
                                sess.pending_layout_event = Some(cur.clone());
                            }
                        }
                    }
                    TabDockAction::MoveToTab { tab_id, target_tab } => {
                        if let Some(cur) = &mut sess.dock_layout {
                            let target_idx = cur.nodes.iter().position(|n| {
                                matches!(n, DockNode::Stack { tab_ids, .. } if tab_ids.contains(&target_tab))
                            });
                            if let Some(idx) = target_idx {
                                if cur.drop_tab(tab_id, idx, DockDropEdge::Center) {
                                    sess.dock_revision = sess.dock_revision.wrapping_add(1);
                                    sess.pending_layout_event = Some(cur.clone());
                                }
                            }
                        }
                    }
                    TabDockAction::CloseOthers { keep_tab } => {
                        let closable: Vec<u16> = sess
                            .tabs
                            .iter()
                            .filter(|(&tid, tab)| tid != keep_tab && tab.is_closable())
                            .map(|(&tid, _)| tid)
                            .collect();
                        for tid in closable {
                            sess.push_event(UiEvent {
                                session_id: sid,
                                tab_id: tid,
                                elem_id: 0,
                                evt_type: THINS_EVT_TAB_CLOSE,
                                val: tid as u32,
                                text: String::new(),
                            });
                        }
                    }
                }
            } else if entry.revision == sess.dock_revision {
                let updated = entry.to_layout();
                let pointer_down = ui.ctx().input(|i| i.pointer.any_down());
                if !updated.nodes.is_empty() && updated.nodes != entry.baseline_layout.nodes {
                    if pointer_down {
                        entry.drag_dirty = true;
                    } else {
                        entry.baseline_layout = updated.clone();
                        entry.drag_dirty = false;
                        sess.dock_layout = Some(updated.clone());
                        sess.pending_layout_event = Some(updated);
                    }
                } else if !pointer_down && entry.drag_dirty {
                    entry.baseline_layout = updated.clone();
                    entry.drag_dirty = false;
                    sess.dock_layout = Some(updated.clone());
                    sess.pending_layout_event = Some(updated);
                }
            }
        } else {
            let menus_clone = sess.menus.clone();
            let mut menu_events = Vec::new();
            let mut adapter = EguiBackendAdapter::with_context(
                ui,
                server_now_ms,
                Some(&menus_clone),
                &mut menu_events,
            );
            UiHost::render_session(&mut adapter, sess);
            sess.pending_item_events.extend(menu_events);
        }
    } else {
        let mut is_open = true;
        let mut win = egui::Window::new(format!("{title} (Session {sid})")).open(&mut is_open);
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
            let menus_clone = sess.menus.clone();
            let mut menu_events = Vec::new();
            let mut adapter = EguiBackendAdapter::with_context(
                wui,
                server_now_ms,
                Some(&menus_clone),
                &mut menu_events,
            );
            UiHost::render_session(&mut adapter, sess);
            sess.pending_item_events.extend(menu_events);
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
}

/// A standalone direct serial console (not tied to any UDP session).
pub struct DirectConsoleEntry {
    pub worker: DirectSerialWorker,
    pub window: SerialConsoleWindow,
    pub open: bool,
}

impl DirectConsoleEntry {
    pub fn new(
        cfg: &crate::config::SerialConsoleConfig,
        on_change: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let worker = DirectSerialWorker::spawn(cfg, on_change);
        let baud_label = format_baud_rate(cfg.baud_rate);
        let mut window = SerialConsoleWindow::new(
            format!("{} ({} @ {baud_label})", cfg.name, cfg.device),
            0,
        );
        window.cr_on_enter = cfg.cr_on_enter;
        window.theme = match cfg.theme.trim().to_ascii_lowercase().as_str() {
            "light" => ConsoleTheme::Light,
            "ocean" => ConsoleTheme::Ocean,
            _ => ConsoleTheme::Dark,
        };
        window.last_status = format!("Connecting to {} @ {baud_label}...", cfg.device);
        Self {
            worker,
            window,
            open: cfg.open_on_start,
        }
    }

    pub fn sync_and_show(&mut self, ctx: &egui::Context) {
        for evt in self.worker.drain_events() {
            match evt {
                SerialConsoleEvent::Connected => {
                    self.window.on_console_attach(false);
                    self.window.last_status = format!(
                        "Connected: {} @ {} (8N1)",
                        self.worker.device,
                        format_baud_rate(self.worker.baud_rate)
                    );
                }
                SerialConsoleEvent::Disconnected(reason) => {
                    self.window.on_console_detach(Some(&format!(
                        "{} (retrying...) [{reason}]",
                        self.worker.device
                    )));
                }
                SerialConsoleEvent::Rx(bytes) => {
                    self.window.on_console_rx(&bytes);
                }
            }
        }
        if self.open {
            self.window.show_window(ctx, &mut self.open);
        }
        for chunk in self.window.drain_tx() {
            self.worker.send(chunk);
        }
    }
}

pub struct ThinServerApp {
    pub core: Arc<Mutex<ServerCore>>,
    // Stops and joins the network thread when the window closes.
    pub _net: NetworkThread,
    pub _choice_groups: HashMap<u16, u32>,
    pub consoles: HashMap<u16, SerialConsoleWindow>,
    pub console_open: HashMap<u16, bool>,
    pub direct_consoles: Vec<DirectConsoleEntry>,
    pub framebuffers: HashMap<u16, FramebufferWindow>,
    pub fb_open: HashMap<u16, bool>,
    pub dock_states: HashMap<u16, SessionDockState>,
    pub start_minimized_pending: bool,
    pub session_switch: SessionSwitch,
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
    fn ui(&mut self, root_ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root_ui.ctx().clone();
        let ctx = &ctx;
        if self.start_minimized_pending {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            self.start_minimized_pending = false;
        }
        let mut events_to_send = Vec::new();
        let mut console_rx_updates = Vec::new();
        let mut fb_present: Vec<(u16, String, bool)> = Vec::new();
        let mut session_endpoints: HashMap<u16, SocketAddrV4> = HashMap::new();
        let session_ids: Vec<u16>;

        {
            let mut core = lock_core(&self.core);
            let now_ms = core.now_ms();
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

            // Sync framebuffer textures while holding the core lock.
            for &sid in &session_ids {
                if !core.framebuffers.contains_key(&sid) {
                    continue;
                }
                let title = core
                    .sessions
                    .sessions
                    .get(&sid)
                    .map(|s| s.window.title.clone())
                    .unwrap_or_else(|| format!("Session {sid}"));
                if let Some(fb_state) = core.framebuffers.get_mut(&sid) {
                    let fb_win = self.framebuffers.entry(sid).or_insert_with(|| {
                        FramebufferWindow::new(format!("{title} — Framebuffer (Session {sid})"), sid)
                    });
                    fb_win.title = format!("{title} — Framebuffer (Session {sid})");
                    fb_win.sync_from_state(ctx, fb_state);
                    let auto_show = fb_state.pending_show;
                    fb_state.pending_show = false;
                    if auto_show {
                        self.fb_open.insert(sid, true);
                    }
                    fb_present.push((sid, title, auto_show));
                }
            }

            let mut extra_packets: Vec<(std::net::Ipv4Addr, u16, u16, u8, u16, Vec<u8>)> =
                Vec::new();
            let listed: Vec<(u16, String, bool)> = session_ids
                .iter()
                .filter_map(|sid| core.sessions.sessions.get(sid))
                .map(|s| (s.session_id, s.window.title.clone(), s.window.flags & THINS_SESS_FLAG_FILL != 0))
                .collect();
            egui::CentralPanel::default().show(root_ui, |ui| {
                if session_ids.is_empty() {
                    ui.heading("Universal Thin Server");
                    ui.label("Waiting for UDP session OPEN...");
                    return;
                }

                self.session_switch.begin(ui, &listed);
                for &sid in &session_ids {
                    let is_console_open = self.console_open.entry(sid).or_insert(false);
                    let console_attached = core.consoles.get(&sid).is_some_and(|c| c.attached);
                    if let Some(sess) = core.sessions.sessions.get_mut(&sid) {
                        if self.session_switch.is_drawn(sid, sess.window.flags & THINS_SESS_FLAG_FILL != 0) {
                            self.session_switch.before_session(ui.ctx());
                            render_session_in_ui(
                                ui,
                                sess,
                                &mut self.dock_states,
                                console_attached,
                                is_console_open,
                                now_ms,
                                self.session_switch.gets_shortcuts(sid),
                            );
                            self.session_switch.after_session(ui.ctx(), sid);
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
                                crate::ui::items::encode_item_evt(&ievt),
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
                        // Step 35 & 53: edits are sent solely via `core.tick_code_edits`
                        // so newly typed edits go out immediately while honoring the
                        // `THINS_CODE_MAX_IN_FLIGHT` (4) window even on large pastes.
                        sess.pending_code_events.clear();
                        while let Some(cs) = sess.pending_code_states.pop_front() {
                            extra_packets.push((
                                sess.owner_ip,
                                sess.reply_port,
                                sid,
                                THINS_MSG_CODE_STATE,
                                0,
                                crate::ui::code_editor::encode_code_state(&cs),
                            ));
                        }
                    }
                }
            });

            core.send_ui_events(events_to_send);
            core.tick_code_edits(now_ms);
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
        self.framebuffers.retain(|sid, _| fb_present.iter().any(|(id, _, _)| id == sid));
        self.fb_open.retain(|sid, _| fb_present.iter().any(|(id, _, _)| id == sid));
        self.dock_states.retain(|sid, _| active_set.contains(sid));

        if !fb_present.is_empty() || !self.direct_consoles.is_empty() {
            egui::Panel::bottom("fb_quick_bar").show(root_ui, |ui| {
                ui.horizontal(|ui| {
                    if !self.direct_consoles.is_empty() {
                        ui.label("Serial:");
                        for entry in &mut self.direct_consoles {
                            let state = if entry.worker.connected { "●" } else { "○" };
                            let label = format!(
                                "{state} {} ({})",
                                entry.worker.name, entry.worker.device
                            );
                            if ui.selectable_label(entry.open, label).clicked() {
                                entry.open = !entry.open;
                            }
                        }
                        if !fb_present.is_empty() {
                            ui.separator();
                        }
                    }
                    if !fb_present.is_empty() {
                        ui.label("Framebuffers:");
                        for (sid, title, _) in &fb_present {
                            let open = self.fb_open.entry(*sid).or_insert(false);
                            let label = format!("{title} (#{sid})");
                            if ui.selectable_label(*open, label).clicked() {
                                *open = !*open;
                            }
                        }
                    }
                });
            });
        }

        for entry in &mut self.direct_consoles {
            entry.sync_and_show(ctx);
        }

        let mut outbound_fb_input: Vec<(u16, SocketAddrV4, FbInputEvent)> = Vec::new();
        for (sid, _, _) in &fb_present {
            let mut open = self.fb_open.get(sid).copied().unwrap_or(false);
            if open {
                if let Some(fb_win) = self.framebuffers.get_mut(sid) {
                    fb_win.show_window(ctx, &mut open);
                }
                self.fb_open.insert(*sid, open);
            }
            if let Some(fb_win) = self.framebuffers.get_mut(sid) {
                if let Some(&dest) = session_endpoints.get(sid) {
                    for evt in fb_win.drain_input() {
                        outbound_fb_input.push((*sid, dest, evt));
                    }
                }
            }
        }

        if !outbound_fb_input.is_empty() {
            let mut core = lock_core(&self.core);
            let now_ms = core.now_ms();
            for (sid, dest, evt) in outbound_fb_input {
                let seq = core.udp.alloc_seq(sid);
                let (hdr, payload) = PacketRouter::encode_fb_input(sid, seq, &evt);
                let _ = core.send_datagram(dest, &hdr, &payload, now_ms);
            }
        }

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
                    let _ = core.send_datagram(dest, &hdr, &payload, now_ms);
                }
            }
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}
