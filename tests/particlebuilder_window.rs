//! ThinServer's window, driven with real clicks and keys, as ParticleBuilder uses it
//! (steps 48 to 53). Needs no screen.
use eframe::egui;
use egui::{pos2, vec2, Event, Key, Modifiers, PointerButton, Pos2};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use thinsrv::ui::{code_editor::*, dock::*, egui_app::*, items::*, types::*};
use thinsrv::{proto::constants::*, state::session::*};
fn key(k: Key) -> Event {
    keym(k, Modifiers::NONE)
}
fn keym(k: Key, m: Modifiers) -> Event {
    Event::Key {
        key: k,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: m,
    }
}
fn el(id: u16, k: ElementKind) -> UiElement {
    UiElement {
        elem_id: id,
        kind: k,
        flags: 0,
        layout_hint: LayoutHint::FullWidth,
        val: 0,
        min_v: 0,
        max_v: 0,
        step: 1,
        has_ext_range: false,
        aux0: 0,
        aux1: 0,
        text: String::new(),
        tooltip: String::new(),
        alt_text: String::new(),
    }
}
struct W {
    ctx: egui::Context,
    s: SessionState,
    d: HashMap<u16, SessionDockState>,
    t: u64,
    clock: f64,
    out: Option<egui::FullOutput>,
}
impl W {
    fn new(tabs: &[(u16, &str, ElementKind)]) -> W {
        let mut s = SessionState::new(
            1,
            Ipv4Addr::LOCALHOST,
            9,
            "t".into(),
            THINS_SESS_FLAG_FILL,
            0,
            0,
        );
        s.tabs.clear();
        for (t, n, k) in tabs {
            let mut u = UiTab::new(
                *t,
                n.to_string(),
                THINS_TAB_FLAG_CLOSABLE,
                TabLayoutMode::Rows,
                0,
            );
            u.elements.insert(1, el(1, *k));
            u.element_order = vec![1];
            s.tabs.insert(*t, u);
        }
        s.active_tab_id = Some(tabs[0].0);
        W {
            ctx: egui::Context::default(),
            s,
            d: HashMap::new(),
            t: 1000,
            clock: 0.,
            out: None,
        }
    }
    #[allow(dead_code)]
    fn add(&mut self, t: u16, n: &str, k: ElementKind) {
        let mut u = UiTab::new(t, n.into(), THINS_TAB_FLAG_CLOSABLE, TabLayoutMode::Rows, 0);
        u.elements.insert(1, el(1, k));
        u.element_order = vec![1];
        self.s.tabs.insert(t, u);
    }
    fn text(&mut self, t: u16, x: &str) {
        self.s
            .code_buffers
            .get_or_create(t, 1)
            .apply_load_chunk(
                &CodeLoadMsg {
                    tab_id: t,
                    elem_id: 1,
                    generation: 1,
                    total: x.len() as u32,
                    offset: 0,
                    data: x.as_bytes().to_vec(),
                },
                1 << 20,
            )
            .unwrap();
    }
    fn f(&mut self, ev: Vec<Event>) {
        self.t += 50;
        self.clock += 0.05;
        let mut o = false;
        let _m = ev
            .iter()
            .rev()
            .find_map(|e| {
                if let Event::Key { modifiers, .. } = e {
                    Some(*modifiers)
                } else {
                    None
                }
            })
            .unwrap_or_default();
        let i = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
            time: Some(self.clock),
            events: ev,
            ..Default::default()
        };
        let (s, d, t) = (&mut self.s, &mut self.d, self.t);
        let mut out = self.ctx.run_ui(i, |root_ui| {
            egui::CentralPanel::default().show(root_ui, |ui| {
                render_session_in_ui(ui, s, d, false, &mut o, t, true)
            });
        });
        out.textures_delta.clear();
        self.out = Some(out);
    }
    fn click(&mut self, p: Pos2, b: PointerButton) {
        self.f(vec![Event::PointerMoved(p)]);
        self.f(vec![Event::PointerButton {
            pos: p,
            button: b,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        self.f(vec![Event::PointerButton {
            pos: p,
            button: b,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
    }
    fn at(&self, n: &str) -> Option<egui::Rect> {
        fn go(s: &egui::Shape, n: &str) -> Option<egui::Rect> {
            match s {
                egui::Shape::Text(t) if t.galley.text().contains(n) => {
                    Some(t.visual_bounding_rect())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|x| go(x, n)),
                _ => None,
            }
        }
        self.out
            .as_ref()
            .unwrap()
            .shapes
            .iter()
            .find_map(|c| go(&c.shape, n))
    }
    fn b(&mut self, t: u16) -> &mut CodeBuffer {
        self.s.code_buffers.get_mut(t, 1).unwrap()
    }
    fn wait(&mut self) {
        self.clock += 2.;
        self.f(vec![]);
    }
    fn lay(&mut self, n: Vec<DockNode>) {
        self.s.set_dock_layout(DockLayout {
            layout_no: 1,
            nodes: n,
        });
    }
    fn nodes(&self) -> Vec<DockNode> {
        self.d[&1].to_layout().nodes
    }
}
fn st(share: u16, flags: u16, t: &[u16]) -> DockNode {
    DockNode::Stack {
        share,
        shown_tab: t.first().copied().unwrap_or(0),
        flags,
        tab_ids: t.to_vec(),
    }
}
fn sp(h: bool, share: u16, n: u16) -> DockNode {
    DockNode::Split {
        horizontal: h,
        share,
        child_count: n,
    }
}
fn view(w: &mut W, at: usize) {
    let v = CodeViewMsg {
        tab_id: 2,
        elem_id: 1,
        generation: 1,
        flags: 1,
        edit_no: 0,
        cursor: at as u32,
        anchor: at as u32,
    };
    w.b(2).apply_view(&v).unwrap();
    for _ in 0..4 {
        w.f(vec![]);
    }
}
fn menu(w: &mut W, on: &str, path: &[&str]) {
    let r = w.at(on).unwrap();
    w.click(r.center(), PointerButton::Secondary);
    w.f(vec![]);
    for p in path {
        let r = w.last(p).unwrap_or_else(|| panic!("no menu entry {p}"));
        w.click(r.center(), PointerButton::Primary);
        w.f(vec![]);
        w.f(vec![]);
    }
}
impl W {
    fn last(&self, n: &str) -> Option<egui::Rect> {
        fn g(s: &egui::Shape, n: &str) -> Option<egui::Rect> {
            match s {
                egui::Shape::Text(t) if t.galley.text() == n => Some(t.visual_bounding_rect()),
                egui::Shape::Vec(v) => v.iter().rev().find_map(|x| g(x, n)),
                _ => None,
            }
        }
        self.out
            .as_ref()
            .unwrap()
            .shapes
            .iter()
            .rev()
            .find_map(|c| g(&c.shape, n))
    }
}
#[test]
fn step48_a_click_puts_the_cursor() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    w.text(2, "alpha beta\nsecond line here\nthird\n");
    w.f(vec![]);
    w.f(vec![]);
    let r = w.at("second line").unwrap();
    w.click(
        pos2(r.left() + r.width() * 0.5, r.center().y),
        PointerButton::Primary,
    );
    let c = w.b(2).cursor;
    assert!((18..=20).contains(&c), "cursor at {c}");
    w.f(vec![Event::Text("Z".into())]);
    assert!(w.b(2).text.contains('Z') && !w.b(2).text.starts_with('Z'));
}
#[test]
fn step48_double_click_and_drag_select() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    w.text(2, "alpha beta\n");
    w.f(vec![]);
    w.f(vec![]);
    let r = w.at("alpha").unwrap();
    let p = pos2(r.left() + 10., r.center().y);
    w.click(p, PointerButton::Primary);
    w.click(p, PointerButton::Primary);
    assert_eq!(({ w.b(2).anchor }, { w.b(2).cursor }), (0, 5));
    w.wait();
    let (a, c) = (
        pos2(r.left() + 1., r.center().y),
        pos2(r.left() + 40., r.center().y),
    );
    w.f(vec![Event::PointerMoved(a)]);
    w.f(vec![Event::PointerButton {
        pos: a,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    for k in 1..=5 {
        w.f(vec![Event::PointerMoved(a + (c - a) * (k as f32 / 5.))]);
    }
    w.f(vec![Event::PointerButton {
        pos: c,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(w.b(2).cursor > w.b(2).anchor);
}
#[test]
fn step48_margin_click_and_menus() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    w.text(2, "alpha beta\nsecond line here\nthird\n");
    for (n, e, t) in [(1, 5, "GoToDef"), (2, 6, "SetBreak")] {
        w.s.menus.set(MenuSetMsg {
            tab_id: 2,
            elem_id: 1,
            menu_no: n,
            entries: vec![MenuEntry {
                entry_id: e,
                flags: 0,
                text: t.into(),
            }],
        });
    }
    w.f(vec![]);
    w.f(vec![]);
    let g = w.at("   2").unwrap();
    w.click(g.center(), PointerButton::Primary);
    let e = w.s.pending_item_events.pop_front().unwrap();
    assert_eq!((e.kind, e.item), (THINS_ITEM_EVT_MARGIN_CLICK, 1));
    w.wait();
    menu(&mut w, "third", &["GoToDef"]);
    let e = w.s.pending_item_events.pop_front().unwrap();
    assert_eq!((e.kind, e.entry_id), (THINS_ITEM_EVT_MENU, 5));
    assert!(
        (28..=33).contains(&e.item),
        "menu opened on the third line, place {}",
        e.item
    );
    w.wait();
    menu(&mut w, "   3", &["SetBreak"]);
    let e = w.s.pending_item_events.pop_front().unwrap();
    assert_eq!((e.entry_id, e.item), (6, 2));
}
#[test]
fn step49_a_clicked_list_keeps_the_keyboard() {
    let mut w = W::new(&[(1, "files", ElementKind::List)]);
    let row = |i: u32| ListRow {
        row_id: i,
        parent: 0,
        after: i - 1,
        flags: 0,
        icon: 0,
        menu_no: 1,
        text: format!("file{i}"),
    };
    w.s.lists
        .get_or_create(1, 1)
        .apply_rows(&ListRowsMsg {
            tab_id: 1,
            elem_id: 1,
            flags: 1,
            rows: (1..=5).map(row).collect(),
        })
        .unwrap();
    w.f(vec![]);
    w.f(vec![]);
    let r = w.at("file1").unwrap();
    w.click(r.center(), PointerButton::Primary);
    for _ in 0..3 {
        w.f(vec![]);
    }
    for _ in 0..3 {
        w.f(vec![key(Key::ArrowDown)]);
        w.f(vec![]);
    }
    assert_eq!(w.s.lists.get(1, 1).unwrap().selected_row, Some(4));
    w.s.pending_item_events.clear();
    w.f(vec![key(Key::Enter)]);
    assert_eq!(w.s.pending_item_events[0].kind, THINS_ITEM_EVT_OPEN);
}
#[test]
fn step50_go_to_a_line_shows_it() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    let t: String = (0..6567).map(|i| format!("line {i}\n")).collect();
    w.text(2, &t);
    w.f(vec![]);
    for l in [100usize, 800, 3000, 6500] {
        let o = t.match_indices('\n').nth(l - 1).unwrap().0 + 1;
        view(&mut w, o);
        assert!(
            w.at(&format!("line {l}")).is_some(),
            "line {l} isn't shown, the top is {}",
            w.b(2).top_line
        );
    }
}
#[test]
fn step50_typing_on_a_shown_line_does_not_scroll() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    let t: String = (0..2000).map(|i| format!("line {i}\n")).collect();
    w.text(2, &t);
    w.b(2).focus_requested = true;
    w.f(vec![]);
    w.f(vec![]);
    let o = t.match_indices('\n').nth(19).unwrap().0 + 1;
    w.b(2).cursor = o as u32;
    w.b(2).anchor = o as u32;
    w.f(vec![Event::Text("a".into())]);
    w.f(vec![]);
    assert_eq!(w.b(2).top_line, 0);
}
#[test]
fn step51_a_view_is_in_the_dock_once() {
    let mut w = W::new(&[
        (1, "files", ElementKind::List),
        (2, "main.act", ElementKind::Code),
    ]);
    w.lay(vec![sp(true, 1000, 2), st(300, 0, &[1]), st(700, 1, &[2])]);
    w.f(vec![]);
    w.f(vec![]);
    let r = w.at("files").unwrap().center();
    w.f(vec![Event::PointerMoved(r)]);
    w.f(vec![Event::PointerButton {
        pos: r,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    for x in [pos2(300., 300.), pos2(700., 430.), pos2(560., 330.)] {
        for _ in 0..3 {
            w.f(vec![Event::PointerMoved(x)]);
        }
    }
    w.f(vec![Event::PointerButton {
        pos: pos2(560., 330.),
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    for _ in 0..3 {
        w.f(vec![]);
    }
    let mut all: Vec<u16> = w.d[&1].state.iter_all_tabs().map(|(_, t)| *t).collect();
    all.sort();
    assert_eq!(all, [1, 2]);
}
#[test]
fn step52_move_to_the_left_edge() {
    let k = ElementKind::List;
    let mut w = W::new(&[
        (1, "files", k),
        (2, "main.act", k),
        (3, "output", k),
        (4, "debug", k),
    ]);
    w.lay(vec![
        sp(true, 1000, 3),
        st(200, 0, &[1]),
        sp(false, 600, 2),
        st(700, 3, &[2]),
        st(300, 0, &[3]),
        st(200, 0, &[4]),
    ]);
    w.f(vec![]);
    w.f(vec![]);
    menu(&mut w, "debug", &["Move to", "Left Edge"]);
    let first = w
        .nodes()
        .into_iter()
        .find_map(|n| {
            if let DockNode::Stack { tab_ids, .. } = n {
                Some(tab_ids)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(first, [4]);
    assert!(w.s.pending_layout_event.is_some());
}
#[test]
fn step53_colours_follow_their_lines() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    w.text(2, "aa\nbb\ncc\n");
    let b = w.b(2);
    b.apply_user_edit(0, 0, b"NEW\n", 0, 1 << 20).unwrap();
    let r = |s| {
        vec![StyleRun {
            start: 0,
            len: 2,
            style: s,
        }]
    };
    b.apply_style(&CodeStyleMsg {
        tab_id: 2,
        elem_id: 1,
        generation: 1,
        edit_no: 0,
        first_line: 0,
        lines: vec![r(1), r(2), r(3)],
    })
    .unwrap();
    let got: Vec<_> = b
        .style_lines
        .iter()
        .take(4)
        .map(|r| r.first().map(|x| x.style))
        .collect();
    assert_eq!(got, [None, Some(1), Some(2), Some(3)]);
}
#[test]
fn step53_paste_has_no_cr() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    w.text(2, "q");
    w.b(2).focus_requested = true;
    w.f(vec![]);
    w.f(vec![Event::Paste("x\r\ny".into())]);
    assert!(!w.b(2).text.contains('\r'));
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("line {i:03}\n")).collect()
}

#[test]
fn step56_a_drag_selects_over_several_lines() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    w.text(2, &lines(100));
    w.f(vec![]);
    w.f(vec![]);
    let (a, b) = (w.at("line 003").unwrap(), w.at("line 006").unwrap());
    // Down, and then up again past the start
    for (from, to) in [(a, b), (b, a)] {
        let (from, to) = (from.left_center(), to.left_center());
        w.f(vec![Event::PointerMoved(from)]);
        w.f(vec![button(from, true)]);
        for i in 1..=10 {
            w.f(vec![Event::PointerMoved(from + (to - from) * (i as f32 / 10.0))]);
        }
        let (anchor, cursor) = (w.b(2).anchor, w.b(2).cursor);
        assert_eq!((anchor as i32 - cursor as i32).abs(), 27, "three lines of nine bytes");
        assert_eq!(anchor.min(cursor), 27, "from the start of line 003");
        w.f(vec![button(to, false)]);
        w.wait();
        let end = (w.b(2).anchor, w.b(2).cursor);
        assert_eq!(end, (anchor, cursor), "still selected after the button is let go");
    }
}

#[test]
fn step56_a_drag_below_the_editor_scrolls() {
    let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
    w.text(2, &lines(300));
    w.f(vec![]);
    w.f(vec![]);
    let from = w.at("line 003").unwrap().left_center();
    w.f(vec![Event::PointerMoved(from)]);
    w.f(vec![button(from, true)]);
    w.f(vec![Event::PointerMoved(from + vec2(0., 50.))]);
    for _ in 0..60 {
        w.f(vec![Event::PointerMoved(pos2(from.x, 799.))]);
    }
    assert!(w.b(2).top_line > 20, "top line {}", w.b(2).top_line);
    assert_eq!(w.b(2).anchor, 27);
    let top = w.b(2).top_line;
    assert!(w.b(2).cursor > (top + 20) * 9, "selected down to the last line in view");
}

#[test]
fn step57_an_arrow_after_enter_stays_in_the_editor() {
    for first in [Key::Enter, Key::Space] {
        for arrow in [Key::ArrowUp, Key::ArrowDown, Key::ArrowLeft, Key::ArrowRight] {
            let mut w = W::new(&[(2, "ed", ElementKind::Code)]);
            w.text(2, &lines(100));
            w.f(vec![]);
            let p = w.at("line 003").unwrap().center();
            w.click(p, PointerButton::Primary);
            w.wait();
            w.f(vec![key(first)]);
            w.f(vec![key(arrow)]);
            w.f(vec![]);
            w.f(vec![Event::Text("Z".into())]);
            assert!(w.b(2).text.contains('Z'), "a letter after {first:?} and {arrow:?}");
        }
    }
}
