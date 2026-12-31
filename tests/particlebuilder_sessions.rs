//! Several sessions open in ThinServer's window at once (steps 54 and 55). Needs no screen.
use eframe::egui;
use egui::{vec2, Event, Key, Modifiers, PointerButton, Pos2, Rect};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use thinsrv::ui::{code_editor::*, dock::*, egui_app::*, items::*, types::*};
use thinsrv::{proto::constants::*, state::session::*};

struct Screen {
    ctx: egui::Context,
    sessions: Vec<SessionState>,
    docks: HashMap<u16, SessionDockState>,
    switch: SessionSwitch,
    clock: f64,
    out: egui::FullOutput,
}

/// A session with one code editor. Every one of them uses tab 2, element 1.
fn session(sid: u16, title: &str, fills: bool, text: &str) -> SessionState {
    let flags = if fills { THINS_SESS_FLAG_FILL } else { 0 };
    let mut s = SessionState::new(sid, Ipv4Addr::LOCALHOST, 9, title.into(), flags, 0, 0);
    s.tabs.clear();
    let mut tab = UiTab::new(2, "editor".into(), 0, TabLayoutMode::Rows, 0);
    tab.elements.insert(
        1,
        UiElement {
            elem_id: 1,
            kind: ElementKind::Code,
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
        },
    );
    tab.element_order = vec![1];
    s.tabs.insert(2, tab);
    s.active_tab_id = Some(2);
    if fills {
        s.set_dock_layout(DockLayout {
            layout_no: 1,
            nodes: vec![DockNode::Stack {
                share: 1000,
                shown_tab: 2,
                flags: 0,
                tab_ids: vec![2],
            }],
        });
    }
    let load = CodeLoadMsg {
        tab_id: 2,
        elem_id: 1,
        generation: 1,
        total: text.len() as u32,
        offset: 0,
        data: text.into(),
    };
    s.code_buffers
        .get_or_create(2, 1)
        .apply_load_chunk(&load, 1 << 20)
        .unwrap();
    // Cmd/Ctrl+S
    s.shortcuts = vec![KeyShortcut {
        key_id: 7,
        modifiers: 1,
        key: 83,
    }];
    s
}

impl Screen {
    fn new(sessions: Vec<SessionState>) -> Screen {
        let mut s = Screen {
            ctx: egui::Context::default(),
            sessions,
            docks: HashMap::new(),
            switch: SessionSwitch::default(),
            clock: 0.0,
            out: Default::default(),
        };
        s.settle();
        s
    }
    /// One frame, in the same order as `ThinServerApp::update`.
    fn frame(&mut self, events: Vec<Event>, _modifiers: Modifiers) {
        self.clock += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 800.))),
            time: Some(self.clock),
            events,
            ..Default::default()
        };
        let (sessions, docks, switch) = (&mut self.sessions, &mut self.docks, &mut self.switch);
        let fills = |s: &SessionState| s.window.flags & THINS_SESS_FLAG_FILL != 0;
        self.out.textures_delta.clear();
        self.out = self.ctx.run_ui(input, |root_ui| {
            egui::CentralPanel::default().show(root_ui, |ui| {
                let listed: Vec<_> = sessions
                    .iter()
                    .map(|s| (s.session_id, s.window.title.clone(), fills(s)))
                    .collect();
                switch.begin(ui, &listed);
                for s in sessions.iter_mut() {
                    let sid = s.session_id;
                    if switch.is_drawn(sid, fills(s)) {
                        switch.before_session(ui.ctx());
                        render_session_in_ui(
                            ui,
                            s,
                            docks,
                            false,
                            &mut false,
                            1000,
                            switch.gets_shortcuts(sid),
                        );
                        switch.after_session(ui.ctx(), sid);
                    }
                }
            });
        });
        self.out.textures_delta.clear();
    }
    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(vec![], Modifiers::NONE);
        }
    }
    /// The middle of a text that can be seen.
    fn find(&self, text: &str) -> Option<Pos2> {
        self.out.shapes.iter().rev().find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text().contains(text) => {
                let r = t.visual_bounding_rect().intersect(c.clip_rect);
                (r.is_positive() && r.max.y < 800.0).then(|| r.center())
            }
            _ => None,
        })
    }
    fn click(&mut self, text: &str) {
        let pos = self
            .find(text)
            .unwrap_or_else(|| panic!("{text:?} is not on the screen"));
        self.frame(vec![Event::PointerMoved(pos)], Modifiers::NONE);
        for pressed in [true, false] {
            let e = Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![e], Modifiers::NONE);
        }
        self.settle();
    }
    fn save_key(&mut self) {
        let e = Event::Key {
            key: Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        self.frame(vec![e], Modifiers::COMMAND);
        self.settle();
    }
    /// How many shortcuts each session got since the last call.
    fn shortcuts(&mut self) -> Vec<usize> {
        let count = |s: &mut SessionState| {
            std::iter::from_fn(|| s.pop_event())
                .filter(|e| e.evt_type == THINS_EVT_KEY)
                .count()
        };
        self.sessions.iter_mut().map(count).collect()
    }
    fn changed(&mut self) -> Vec<bool> {
        self.sessions
            .iter_mut()
            .map(|s| s.code_buffers.get_mut(2, 1).unwrap().text.contains('Z'))
            .collect()
    }
}

#[test]
fn step54_typing_changes_one_program_only() {
    let mut s = Screen::new(vec![
        session(1, "First", true, "PROC One()"),
        session(2, "Second", true, "PROC Two()"),
    ]);
    s.click("Second");
    s.click("PROC Two");
    s.frame(vec![Event::Text("Z".into())], Modifiers::NONE);
    assert_eq!(s.changed(), [false, true]);
}

#[test]
fn step54_each_filling_program_can_be_shown() {
    let mut s = Screen::new(vec![session(1, "First", true, "PROC One()")]);
    assert!(s.find("First").is_none(), "no row for one program");
    s.sessions.push(session(2, "Second", true, "PROC Two()"));
    s.settle();
    assert!(
        s.find("PROC Two").is_some() && s.find("PROC One").is_none(),
        "the new one is shown"
    );
    s.click("First");
    assert!(s.find("PROC One").is_some() && s.find("PROC Two").is_none());
    s.sessions.remove(0);
    s.settle();
    assert!(
        s.find("PROC Two").is_some(),
        "the one that is left is shown"
    );
}

#[test]
fn step55_shortcuts_go_where_the_person_works() {
    // The small window covers the first lines of the builder.
    let main = format!("{}PROC Main()", "\n".repeat(28));
    let mut s = Screen::new(vec![
        session(1, "Log", false, "PROC Log()"),
        session(0x4000, "Builder", true, &main),
    ]);
    s.click("PROC Main");
    s.save_key();
    assert_eq!(s.shortcuts(), [0, 1], "after a click in the builder");
    s.click("PROC Log");
    s.save_key();
    assert_eq!(s.shortcuts(), [1, 0], "after a click in the other window");
    s.sessions.remove(0);
    s.settle();
    s.save_key();
    assert_eq!(s.shortcuts(), [1], "after the other program ended");
}

#[test]
fn step55_shortcuts_follow_the_shown_program() {
    let mut s = Screen::new(vec![
        session(1, "First", true, "PROC One()"),
        session(2, "Second", true, "PROC Two()"),
    ]);
    for (name, want) in [("First", [1, 0]), ("Second", [0, 1])] {
        s.click(name);
        s.save_key();
        assert_eq!(s.shortcuts(), want, "{name} is shown");
    }
}
