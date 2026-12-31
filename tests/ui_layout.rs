use std::net::Ipv4Addr;

use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::ElementRecord;
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionState;
use thinsrv::ui::types::{ElementKind, LayoutHint, TabLayoutMode, UiElement};
use thinsrv::ui::ui_host::{effective_layout_hint, plan_layout_rows, UiBackend, UiHost};

fn make_rec(id: u16, kind: u16, text: &str) -> ElementRecord {
    ElementRecord {
        elem_id: id,
        elem_type: kind,
        elem_flags: 0,
        layout_hint: THINS_HINT_AUTO,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: text.to_string(),
    }
}

#[derive(Default)]
struct RecordingBackend {
    labels: Vec<String>,
    ops: Vec<String>,
    click_choice_id: Option<u16>,
    log_heights: Vec<u16>,
    styles: Vec<(bool, bool)>,
    force_edit: bool,
}

impl UiBackend for RecordingBackend {
    fn begin_window(&mut self, _sid: u16, _title: &str, _w: u16, _h: u16) -> bool {
        true
    }
    fn end_window(&mut self) {}
    fn tab_button(&mut self, _tid: u16, _title: &str, _active: bool) -> bool {
        false
    }
    fn begin_layout_row(&mut self, mode: TabLayoutMode, arg0: u16, _hint: LayoutHint) {
        self.ops.push(format!("row({mode:?},{arg0})"));
    }
    fn end_layout_row(&mut self) {}
    fn draw_label(&mut self, text: &str, _disabled: bool) {
        self.labels.push(text.to_string());
        self.ops.push(format!("label({text})"));
    }
    fn draw_button(&mut self, _eid: u16, _text: &str, _disabled: bool) -> bool {
        false
    }
    fn draw_toggle(&mut self, _eid: u16, _text: &str, active: bool, _disabled: bool) -> Option<bool> {
        if self.force_edit {
            Some(!active)
        } else {
            None
        }
    }
    fn draw_choice(
        &mut self,
        eid: u16,
        _text: &str,
        _selected: bool,
        _disabled: bool,
    ) -> Option<bool> {
        if self.click_choice_id == Some(eid) {
            Some(true)
        } else {
            None
        }
    }
    fn draw_gauge(&mut self, _text: &str, _val: u32, _min_v: u32, _max_v: u32) {}
    fn draw_slider(
        &mut self,
        _eid: u16,
        _text: &str,
        _val: u16,
        _min_v: u16,
        _max_v: u16,
        _disabled: bool,
    ) -> Option<u16> {
        None
    }
    fn draw_input(
        &mut self,
        _eid: u16,
        text: &mut String,
        _max_len: u16,
        _disabled: bool,
    ) -> (bool, bool) {
        if self.force_edit {
            text.push('!');
            (true, true)
        } else {
            (false, false)
        }
    }
    fn draw_log(&mut self, _eid: u16, _text: &str, max_h: u16, _min_h: u16) {
        self.log_heights.push(max_h);
    }
    fn draw_divider(&mut self) {}
    fn draw_group_begin(&mut self, title: &str, cols: u16) {
        self.ops.push(format!("group_begin({title},{cols})"));
    }
    fn draw_group_end(&mut self) {
        self.ops.push("group_end".to_string());
    }
    fn apply_accessibility(&mut self, _tooltip: &str, _alt_text: &str) {}
    fn set_element_style(&mut self, readonly: bool, highlight: bool) {
        if readonly || highlight {
            self.styles.push((readonly, highlight));
        }
    }
}

#[test]
fn test_display_list_element_order() {
    let policy = PolicyGuard::new(PolicyConfig::default());
    let mut session = SessionState::new(
        1,
        Ipv4Addr::LOCALHOST,
        5000,
        "OrderTest".to_string(),
        640,
        480,
        0,
    );
    session
        .upsert_tab(&policy, 1, "Main".to_string(), 0, TabLayoutMode::Auto, 0)
        .unwrap();

    // DISPLAY_SET [30, 10, 20, 10(dup)] keeps last record for 10 in slot 1.
    session
        .set_display_list(
            &policy,
            1,
            TabLayoutMode::Auto,
            0,
            vec![
                make_rec(30, THINS_TYPE_LABEL, "thirty"),
                make_rec(10, THINS_TYPE_LABEL, "ten-old"),
                make_rec(20, THINS_TYPE_LABEL, "twenty"),
                make_rec(10, THINS_TYPE_LABEL, "ten-new"),
            ],
        )
        .unwrap();

    let mut b = RecordingBackend::default();
    UiHost::render_session(&mut b, &mut session);
    assert_eq!(b.labels, vec!["thirty", "ten-new", "twenty"]);

    // ELEM_UPSERT on existing id preserves slot.
    session
        .upsert_element(&policy, 1, make_rec(10, THINS_TYPE_LABEL, "ten-upserted"))
        .unwrap();
    // ELEM_UPSERT on new id appends.
    session
        .upsert_element(&policy, 1, make_rec(40, THINS_TYPE_LABEL, "forty"))
        .unwrap();
    // ELEM_UPDATE never moves.
    session
        .update_element(
            1,
            30,
            THINS_ELEM_UPD_TEXT,
            0,
            0,
            0,
            0,
            Some("thirty-upd".to_string()),
        )
        .unwrap();

    let mut b2 = RecordingBackend::default();
    UiHost::render_session(&mut b2, &mut session);
    assert_eq!(
        b2.labels,
        vec!["thirty-upd", "ten-upserted", "twenty", "forty"]
    );

    // ELEM_DELETE removes from order.
    session.delete_elements(1, &[10]).unwrap();
    let mut b3 = RecordingBackend::default();
    UiHost::render_session(&mut b3, &mut session);
    assert_eq!(b3.labels, vec!["thirty-upd", "twenty", "forty"]);
}

fn make_elem(id: u16, kind: ElementKind, hint: LayoutHint) -> UiElement {
    UiElement {
        elem_id: id,
        kind,
        flags: 0,
        layout_hint: hint,
        val: 0,
        min_v: 0,
        max_v: 0,
        step: 1,
        has_ext_range: false,
        aux0: 0,
        aux1: 0,
        text: format!("e{id}"),
        tooltip: String::new(),
        alt_text: String::new(),
    }
}

#[test]
fn test_layout_hints_and_modes() {
    assert_eq!(
        effective_layout_hint(ElementKind::Gauge, LayoutHint::Auto),
        LayoutHint::FullWidth
    );
    assert_eq!(
        effective_layout_hint(ElementKind::Divider, LayoutHint::Auto),
        LayoutHint::FullWidth
    );
    assert_eq!(
        effective_layout_hint(ElementKind::Log, LayoutHint::Auto),
        LayoutHint::FullWidth
    );
    assert_eq!(
        effective_layout_hint(ElementKind::Button, LayoutHint::Auto),
        LayoutHint::Auto
    );

    // AUTO: NEW_ROW, AUTO, AUTO share a row; FULL_WIDTH breaks to next row; Gauge breaks too.
    let elems = vec![
        make_elem(1, ElementKind::Button, LayoutHint::NewRow),
        make_elem(2, ElementKind::Button, LayoutHint::Auto),
        make_elem(3, ElementKind::Button, LayoutHint::Compact),
        make_elem(4, ElementKind::Button, LayoutHint::FullWidth),
        make_elem(5, ElementKind::Gauge, LayoutHint::Auto),
    ];
    let rows = plan_layout_rows(TabLayoutMode::Auto, 0, &elems);
    assert_eq!(
        rows,
        vec![
            (LayoutHint::NewRow, vec![0, 1, 2]),
            (LayoutHint::FullWidth, vec![3]),
            (LayoutHint::FullWidth, vec![4]),
        ]
    );

    // COLS=2: 5 items -> 3 rows.
    let col_elems: Vec<UiElement> = (0..5)
        .map(|i| make_elem(i + 1, ElementKind::Label, LayoutHint::Auto))
        .collect();
    let col_rows = plan_layout_rows(TabLayoutMode::Cols, 2, &col_elems);
    assert_eq!(
        col_rows,
        vec![
            (LayoutHint::Auto, vec![0, 1]),
            (LayoutHint::Auto, vec![2, 3]),
            (LayoutHint::Auto, vec![4]),
        ]
    );

    // ROWS: one element per row.
    let row_mode = plan_layout_rows(TabLayoutMode::Rows, 0, &col_elems[..3]);
    assert_eq!(
        row_mode,
        vec![
            (LayoutHint::FullWidth, vec![0]),
            (LayoutHint::FullWidth, vec![1]),
            (LayoutHint::FullWidth, vec![2]),
        ]
    );
}

#[test]
fn test_nested_groups_and_auto_close() {
    let policy = PolicyGuard::new(PolicyConfig::default());
    let mut session = SessionState::new(
        1,
        Ipv4Addr::LOCALHOST,
        5000,
        "GroupTest".to_string(),
        640,
        480,
        0,
    );
    session
        .upsert_tab(&policy, 1, "Main".to_string(), 0, TabLayoutMode::Auto, 0)
        .unwrap();

    let group_open = |id: u16, title: &str, cols: u16| ElementRecord {
        elem_id: id,
        elem_type: THINS_TYPE_GROUP,
        elem_flags: 0,
        layout_hint: THINS_HINT_AUTO,
        val: 1,
        aux0: cols,
        aux1: 0,
        text: title.to_string(),
    };
    let group_close = |id: u16| ElementRecord {
        elem_id: id,
        elem_type: THINS_TYPE_GROUP,
        elem_flags: 0,
        layout_hint: THINS_HINT_AUTO,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: String::new(),
    };

    session
        .set_display_list(
            &policy,
            1,
            TabLayoutMode::Auto,
            0,
            vec![
                group_open(1, "Outer", 2),
                make_rec(2, THINS_TYPE_LABEL, "a"),
                group_open(3, "Inner", 0), // 0 inherits Outer's 2 cols
                make_rec(4, THINS_TYPE_LABEL, "b"),
                group_close(5),
                make_rec(6, THINS_TYPE_LABEL, "c"),
                // Intentionally leave Outer unclosed to verify auto-close.
            ],
        )
        .unwrap();

    let mut b = RecordingBackend::default();
    UiHost::render_session(&mut b, &mut session);
    assert_eq!(
        b.ops,
        vec![
            "row(Auto,0)", // tab bar row
            "group_begin(Outer,2)",
            "row(Cols,2)",
            "label(a)",
            "group_begin(Inner,0)",
            "row(Cols,2)",
            "label(b)",
            "group_end",
            "row(Cols,2)",
            "label(c)",
            "group_end",
        ]
    );
}

#[test]
fn test_contiguous_choice_selection() {
    let policy = PolicyGuard::new(PolicyConfig::default());
    let mut session = SessionState::new(
        1,
        Ipv4Addr::LOCALHOST,
        5000,
        "ChoiceTest".to_string(),
        640,
        480,
        0,
    );
    session
        .upsert_tab(&policy, 1, "Main".to_string(), 0, TabLayoutMode::Auto, 0)
        .unwrap();

    let choice = |id: u16, idx: u16, cur: u32, text: &str| ElementRecord {
        elem_id: id,
        elem_type: THINS_TYPE_CHOICE,
        elem_flags: 0,
        layout_hint: THINS_HINT_AUTO,
        val: cur,
        aux0: 0,
        aux1: idx,
        text: text.to_string(),
    };

    session
        .set_display_list(
            &policy,
            1,
            TabLayoutMode::Auto,
            0,
            vec![
                choice(1, 0, 0, "A"),
                choice(2, 1, 0, "B"),
                choice(3, 2, 0, "C"),
                make_rec(4, THINS_TYPE_LABEL, "separator"),
                choice(5, 0, 0, "X"),
                choice(6, 1, 0, "Y"),
            ],
        )
        .unwrap();

    // Clicking the 3rd option (id 3, idx 2) updates val on all 3 in group 1,
    // emits 1 CHANGE event, and leaves group 2 (ids 5, 6) untouched.
    let mut b = RecordingBackend {
        click_choice_id: Some(3),
        ..Default::default()
    };
    UiHost::render_session(&mut b, &mut session);

    let tab = session.tabs.get(&1).unwrap();
    assert_eq!(tab.elements[&1].val, 2);
    assert_eq!(tab.elements[&2].val, 2);
    assert_eq!(tab.elements[&3].val, 2);
    assert_eq!(tab.elements[&5].val, 0);
    assert_eq!(tab.elements[&6].val, 0);

    let evt = session.pop_event().expect("expected one CHANGE event");
    assert_eq!(evt.evt_type, THINS_EVT_CHANGE);
    assert_eq!(evt.elem_id, 3);
    assert_eq!(evt.val, 2);
    assert!(session.pop_event().is_none());

    // THINS_CAP_UI_LAYOUT (bit 7) is advertised.
    assert_ne!(
        thinsrv::core::router::advertised_capabilities() & THINS_CAP_UI_LAYOUT,
        0
    );
}

#[test]
fn test_readonly_highlight_and_log_height() {
    let policy = PolicyGuard::new(PolicyConfig::default());
    let mut session = SessionState::new(
        1,
        Ipv4Addr::LOCALHOST,
        5000,
        "FlagsTest".to_string(),
        640,
        480,
        0,
    );
    session
        .upsert_tab(&policy, 1, "Main".to_string(), 0, TabLayoutMode::Auto, 0)
        .unwrap();

    session
        .set_display_list(
            &policy,
            1,
            TabLayoutMode::Auto,
            0,
            vec![
                ElementRecord {
                    elem_id: 1,
                    elem_type: THINS_TYPE_INPUT,
                    elem_flags: THINS_ELEM_FLAG_READONLY,
                    layout_hint: THINS_HINT_AUTO,
                    val: 0,
                    aux0: 0,
                    aux1: 0,
                    text: "locked".to_string(),
                },
                ElementRecord {
                    elem_id: 2,
                    elem_type: THINS_TYPE_TOGGLE,
                    elem_flags: THINS_ELEM_FLAG_READONLY | THINS_ELEM_FLAG_HIGHLIGHT,
                    layout_hint: THINS_HINT_AUTO,
                    val: 1,
                    aux0: 0,
                    aux1: 0,
                    text: "flag".to_string(),
                },
                ElementRecord {
                    elem_id: 3,
                    elem_type: THINS_TYPE_LOG,
                    elem_flags: 0,
                    layout_hint: THINS_HINT_AUTO,
                    val: 0,
                    aux0: 0,
                    aux1: 0,
                    text: "log0".to_string(),
                },
                ElementRecord {
                    elem_id: 4,
                    elem_type: THINS_TYPE_LOG,
                    elem_flags: 0,
                    layout_hint: THINS_HINT_AUTO,
                    val: 0,
                    aux0: 0,
                    aux1: 2048,
                    text: "log2048".to_string(),
                },
            ],
        )
        .unwrap();

    let mut b = RecordingBackend {
        force_edit: true,
        ..Default::default()
    };
    UiHost::render_session(&mut b, &mut session);

    // READONLY elements must not mutate or emit events.
    let tab = session.tabs.get(&1).unwrap();
    assert_eq!(tab.elements[&1].text, "locked");
    assert_eq!(tab.elements[&2].val, 1);
    assert!(session.pop_event().is_none());

    // Style flags forwarded to backend.
    assert_eq!(b.styles, vec![(true, false), (true, true)]);

    // Log height is decoupled from aux1 byte cap.
    assert_eq!(
        b.log_heights,
        vec![
            thinsrv::ui::ui_host::THINS_DEFAULT_LOG_HEIGHT_PX,
            thinsrv::ui::ui_host::THINS_DEFAULT_LOG_HEIGHT_PX
        ]
    );
}
