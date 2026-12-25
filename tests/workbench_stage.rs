//! The stage's tab bar and status line, through the whole app at a tablet window with the
//! workbench on and the mock terminal attached: what each bar shows of the terminal, what its
//! controls record, and how the frame meets the bottom inset.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, Role};
use frust::{AnyView, Component, GetUntracked, PopResult, Set, Update};
use frust_core::{
    PaintScene, PointerButton, PointerEvent, PointerPhase, RenderRoot, WindowEdgeInsets,
    WindowInsets, WindowMetrics,
};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::{BezPath, Point, Rect, Shape, Size};
use muxr::features::terminal::presentation::controller::TerminalController;
use muxr::ui::feedback::{recorded_feedback_for_tests, use_recording_feedback_for_tests};

use muxr::agents::AgentStatus;
use muxr::connection::{CAP_PANE_STREAMS, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::sessions::di::expect_mock_sessions_repository;
use muxr::features::settings::domain::entities::{
    PANE_GAP_MAX_PX, PANE_INSET_MAX_PX, WorkbenchPrefs,
};
use muxr::features::terminal::data::feeds::demo_feed::DemoFeed;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::di::{
    TerminalCommand, mock_pane_stream_feed_for_tests, run_terminal_command,
};
use muxr::features::terminal::domain::entities::{AgentMark, PaneEntry};
use muxr::features::terminal::domain::feed::{LinkStatus, Reconnect, TerminalFeed};
use muxr::features::terminal::domain::pane_feed::{
    self, CellRect, CellSize, PaneLayout, PaneStreamEvent,
};
use muxr::features::terminal::presentation::pages::{
    debug_controller, debug_live_probe, debug_page_metrics,
};
use muxr::features::terminal::presentation::pane_marks::{PaneGap, pane_marks};
use muxr::features::terminal::presentation::term::geometry::CellGeometry;
use muxr::features::terminal::presentation::term::widget::debug_mirror_shapes;
use muxr::features::terminal::presentation::workbench_keybar::EXIT_IMMERSIVE_KEY;
use muxr::routes::{SESSIONS_ROUTE, SETTINGS_ROUTE, app_nav};
use muxr::ui::palette::{Palette, active_theme};
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::workbench::shell::{SIDEBAR_LABEL, WorkbenchUi};
use muxr::workbench::sidebar::view::live_model;
use muxr::{AppState, MuxrApp};
use peniko::{Brush, Color};

mod support;
use support::{
    HELD_MS, RecScene, frame_at_sized, frame_sized, ime_bottom_inset, long_press, ms,
    node_centers_by_label, node_labels, node_values, pointer, pump_frames, reprovide_metrics,
    serial, set_workbench, settle_sized, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
/// The Full band whose stage, beside the expanded navigator, is under the phone's 600 line.
const PHONE_SIZED_STAGE: Size = Size::new(844.0, 834.0);
/// Portrait and narrow: the rail is hidden and the stage is 700 wide, under the compact line.
const NARROW: Size = Size::new(700.0, 834.0);
const DEADLINE: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_millis(1_200);
const SESSION: &str = "zellij:dev";
const SERVER: &str = "mock.example";
const CANCEL: &str = "Cancel";
const CREATE: &str = "Create";
const HOME_BOTTOM_INSET: f64 = 20.0;
const TRAILING_INSET: f64 = 12.0;

fn mock_target() -> ConnectTarget {
    ConnectTarget {
        host: SERVER.to_string(),
        port: 7777,
        trust_mode: TrustMode::System,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: zeroize::Zeroizing::new(String::new()),
        remember: false,
        fingerprint: None,
    }
}

fn spend_cold_start() {
    static SPENT: OnceLock<()> = OnceLock::new();
    SPENT.get_or_init(|| {
        let mut throwaway = MuxrApp.init();
        let _ = MuxrApp.build(&mut throwaway);
    });
}

fn metrics(size: Size, insets: WindowInsets) -> WindowMetrics {
    WindowMetrics::new(size, 1.0, insets)
}

fn modifiers() -> Modifiers {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    Modifiers {
        ctrl: !apple,
        meta: apple,
        ..Modifiers::default()
    }
}

fn chord(key: &str) -> InputEvent {
    InputEvent::Key(KeyEvent {
        key: Key::Character(key.to_string()),
        modifiers: modifiers(),
        repeat: false,
    })
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    size: Size,
}

impl Harness {
    fn attached(size: Size, insets: WindowInsets) -> Self {
        Self::attached_to(SESSION, size, insets)
    }

    fn attached_to(session: &str, size: Size, insets: WindowInsets) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics(size, insets));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        root.set_insets(insets);
        let state = MuxrApp.init();
        reprovide_metrics(metrics(size, insets));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
            size,
        };
        set_workbench(true);
        h.frame();
        expect_connection_controller().connect(mock_target());
        app_nav().push(&format!("/terminal?session={session}"));
        h.settle();
        h.pump_until("the seeded workspace", |h| h.shown("4 devbox"));
        // The agents arrive on their own poll, after the tabs.
        h.pump_until("the tab bar", |h| h.shown("Go to session, tab or pane"));
        clear_verb_log_for_tests();
        h
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        )
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
        )
    }

    fn pump(&mut self) {
        pump_frames(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            1,
        );
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {:?}",
                node_labels(&self.root)
            );
            self.pump();
        }
    }

    fn pump_for(&mut self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            self.pump();
        }
    }

    /// A hold framed at the harness's own size: at any other the stage would lay out again.
    fn long_press_at_size(&mut self, at: Point) {
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Down, at));
        for held in [0.0, HELD_MS] {
            frame_at_sized(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
                self.size,
                ms(held),
            );
        }
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Up, at));
    }

    fn shown(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|l| l == label)
    }

    /// The chips of the tab bar: `(label, centre)` of every `Tab` node.
    fn tab_nodes(&self) -> Vec<(String, Point)> {
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Tab)
            .filter_map(|(_, node)| {
                let bounds = node.bounds()?;
                Some((
                    node.label()?.to_string(),
                    Point::new((bounds.x0 + bounds.x1) / 2.0, (bounds.y0 + bounds.y1) / 2.0),
                ))
            })
            .collect()
    }

    /// A menu row reads as its label, then `, ` and the shortcut when it has one.
    fn menu_row(&self, label: &str) -> Option<Point> {
        let with_chord = format!("{label}, ");
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.label()
                    .is_some_and(|l| l == label || l.starts_with(&with_chord))
            })
            .find_map(|(_, node)| {
                let b = node.bounds()?;
                Some(Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
            })
    }

    /// Chooses the menu's row at `index`, as the framework's own menu does on a selection: a
    /// headless tap on the row would only reach the scrim.
    fn choose_menu_row(&mut self, index: usize) {
        self.state.overlays.pop_with_result(PopResult::of(index));
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }

    fn tap_label(&mut self, label: &str) {
        let at = *node_centers_by_label(&self.root, label)
            .first()
            .unwrap_or_else(|| panic!("nothing labelled {label}: {:?}", node_labels(&self.root)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
    }

    fn logged(&self, verb: &str) -> bool {
        verb_log_for_tests()
            .iter()
            .any(|entry| entry.starts_with(verb))
    }

    fn expect_verb(&mut self, verb: &str) {
        self.pump_until(verb, |h| h.logged(verb));
        self.pump_for(SETTLE);
    }

    fn quiet(&mut self) {
        self.pump_for(Duration::from_millis(400));
    }
}

fn plain() -> WindowInsets {
    WindowInsets::default()
}

fn chips() -> Vec<muxr::features::terminal::di::TabChip> {
    debug_controller()
        .expect("a terminal is mounted")
        .tab_chips()
}

#[test]
fn the_chips_carry_their_index_name_and_status_and_a_tap_goes_to_the_tab() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.pump_until("the agents", |_| {
        chips().iter().any(|chip| chip.worst_agent_status.is_some())
    });
    h.settle();
    let expected = chips();
    assert_eq!(expected.len(), 4, "the mock session has four tabs");
    let named: Vec<String> = expected
        .iter()
        .map(|chip| format!("{} {}", chip.index, chip.name))
        .collect();
    let nodes: Vec<_> = h
        .tab_nodes()
        .into_iter()
        .filter(|(label, _)| named.contains(label))
        .collect();
    assert_eq!(
        nodes
            .iter()
            .map(|(label, _)| label.clone())
            .collect::<Vec<_>>(),
        named,
        "one chip per tab, with its index and name"
    );
    let statuses: Vec<_> = expected
        .iter()
        .filter_map(|chip| chip.worst_agent_status)
        .map(|status| status.label())
        .collect();
    assert!(!statuses.is_empty(), "the mock tabs carry agents");
    for status in statuses {
        assert!(h.shown(status), "a chip's status label {status}");
    }

    let third = debug_controller().expect("mounted").tabs.get_untracked()[2].tab_id;
    let at = nodes[2].1;
    let current = expected
        .iter()
        .position(|chip| chip.active)
        .expect("active");
    assert_ne!(current, 2);
    use_recording_feedback_for_tests();
    tap(&mut h.root, &mut h.state, nodes[current].1);
    assert_eq!(recorded_feedback_for_tests(), [], "already the current tab");
    tap(&mut h.root, &mut h.state, at);
    assert_eq!(
        recorded_feedback_for_tests(),
        [frust::HapticFeedback::Selection]
    );
    h.expect_verb(&format!("go_to_tab:{third}"));
}

#[test]
fn plus_opens_the_new_tab_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.tap_label("New tab");
    h.pump_until("the dialog", |h| h.shown(CREATE));
}

const SEARCH: &str = "Go to session, tab or pane";
const ACTIONS: &str = "Session and pane actions";
const SIDEBAR_SHOWN_STAGE_X: f64 = 248.0;
const SIDEBAR_HIDDEN_STAGE_X: f64 = 0.0;
const PANE_ROWS: [&str; 6] = [
    "Split right",
    "Split down",
    "Zoom",
    "Float",
    "Next pane",
    "Close pane",
];

impl Harness {
    /// The top bar's buttons, left to right; the tab chips are `Tab` nodes and are not listed.
    fn bar_buttons(&self, stage_x: f64) -> Vec<String> {
        let mut found: Vec<(f64, String)> = self
            .root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Button)
            .filter_map(|(_, node)| {
                let b = node.bounds()?;
                (b.x0 >= stage_x - 0.5 && b.y1 <= 44.5)
                    .then(|| (b.x0, node.label().unwrap_or_default().to_string()))
            })
            .collect();
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().map(|(_, label)| label).collect()
    }

    /// The open menu's headers and rows in order, each row without its shortcut.
    fn menu(&self) -> Vec<(Role, String)> {
        let tree = self.root.semantics();
        let Some((_, menu)) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Menu)
        else {
            return Vec::new();
        };
        menu.children()
            .iter()
            .filter_map(|id| tree.nodes.iter().find(|(node_id, _)| node_id == id))
            .filter_map(|(_, node)| {
                let label = node.label()?;
                let label = label.split(", ").next().unwrap_or(label);
                Some((node.role(), label.to_string()))
            })
            .collect()
    }

    fn open_actions(&mut self) {
        self.tap_label(ACTIONS);
        self.pump_until("the menu", |h| h.menu_row("Immersive").is_some());
    }

    /// Opens the bar's menu and chooses `label`. The separator, which has no node, sits ahead
    /// of the tab section and counts as a row of the menu.
    fn choose_action(&mut self, label: &str) {
        self.open_actions();
        let rows = self.menu();
        let at = |wanted: &str| rows.iter().position(|(_, l)| l == wanted);
        let index = at(label).unwrap_or_else(|| panic!("no {label} in {rows:?}"));
        let tabs = at("Rename tab")
            .or_else(|| at("Immersive"))
            .expect("the tail");
        self.choose_menu_row(index + usize::from(index >= tabs));
    }

    fn hide_sidebar(&mut self) {
        self.root.event(&mut self.state, &chord("\\"));
        self.settle();
    }
}

#[test]
fn the_bar_carries_its_controls_with_the_sidebar_shown_and_hidden() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert_eq!(
        h.bar_buttons(SIDEBAR_SHOWN_STAGE_X),
        ["Hide sidebar", "New tab", SEARCH, ACTIONS]
    );

    h.hide_sidebar();
    let waiting = h
        .bar_buttons(SIDEBAR_HIDDEN_STAGE_X)
        .into_iter()
        .find(|label| label.contains("need"))
        .expect("the seeded agents wait");
    let switcher = format!("Session dev on {SERVER}. Switch session");
    assert_eq!(
        h.bar_buttons(SIDEBAR_HIDDEN_STAGE_X),
        [
            "Show sidebar",
            switcher.as_str(),
            "New tab",
            waiting.as_str(),
            SEARCH,
            ACTIONS
        ]
    );

    h.tap_label("Show sidebar");
    assert!(h.shown(SIDEBAR_LABEL) && h.shown("Hide sidebar"));
    h.tap_label(SEARCH);
    assert!(WorkbenchUi::ensure().palette_open.get_untracked());
}

#[test]
fn the_menu_lists_both_sections_and_every_row_runs_its_command() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    go_live(&mut h);
    let ui = WorkbenchUi::ensure();
    // The attached view, which names the pane, is published a tick after the terminal's build.
    h.pump_for(SETTLE);

    h.open_actions();
    let rows = h.menu();
    let headers: Vec<&str> = rows
        .iter()
        .filter(|(role, _)| *role == Role::Heading)
        .map(|(_, label)| label.as_str())
        .collect();
    assert_eq!(headers[0], "SESSION \u{b7} dev");
    assert!(headers[1].starts_with("PANE \u{b7} "), "{headers:?}");
    let labels: Vec<&str> = rows
        .iter()
        .filter(|(role, _)| *role == Role::Button)
        .map(|(_, label)| label.as_str())
        .collect();
    let mut expected = vec!["Clients", "Rename", "Detach", "Kill session"];
    expected.extend(PANE_ROWS);
    expected.extend(["Rename tab", "Immersive"]);
    assert_eq!(labels, expected);
    h.choose_menu_row(0);

    h.choose_action("Clients");
    assert!(ui.inspector_open.get_untracked());
    ui.inspector_open.set(false);
    h.settle();

    for (row, dialog) in [
        ("Rename", "Rename session"),
        ("Kill session", "Kill session?"),
        ("Rename tab", "Rename tab"),
    ] {
        h.choose_action(row);
        h.pump_until(dialog, |h| h.shown(CANCEL));
        assert!(
            text_shown(&h, dialog),
            "{dialog}: {:?}",
            node_labels(&h.root)
        );
        h.tap_label(CANCEL);
        h.pump_until("the dialog gone", |h| !h.shown(CANCEL));
    }

    for (row, verb) in [
        ("Split right", "split_pane:right"),
        ("Split down", "split_pane:down"),
        ("Zoom", "toggle_pane_fullscreen"),
        ("Float", "toggle_pane_floating"),
        ("Next pane", "focus_pane"),
        ("Close pane", "close_pane"),
    ] {
        clear_verb_log_for_tests();
        h.choose_action(row);
        h.expect_verb(verb);
    }

    h.choose_action("Immersive");
    assert!(!h.shown(ACTIONS), "immersive hides the bar");
    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.settle();

    h.choose_action("Detach");
    h.pump_until("the detach", |h| h.shown("detached"));
}

#[test]
fn the_menu_and_the_plus_are_the_same_on_a_narrow_stage() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(NARROW, plain());
    for gone in ["Split right", "Split down", "Zoom pane"] {
        assert!(!h.shown(gone), "{gone}");
    }
    assert!(h.shown(SEARCH) && h.shown("New tab"));
    h.choose_action("Split right");
    h.expect_verb("split_pane:right");
}

#[test]
fn a_read_only_credential_gets_a_bar_and_menu_without_the_mutating_entries() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert!(h.shown("New tab") && h.shown("RW"));

    expect_connection_controller().is_read_only.set(true);
    h.pump_until("the status", |h| h.shown("VIEW ONLY"));
    assert_eq!(
        h.bar_buttons(SIDEBAR_SHOWN_STAGE_X),
        ["Hide sidebar", SEARCH, ACTIONS],
        "no plus and no badge"
    );

    h.open_actions();
    let labels: Vec<String> = h
        .menu()
        .into_iter()
        .filter(|(role, _)| *role == Role::Button)
        .map(|(_, label)| label)
        .collect();
    assert_eq!(labels, ["Clients", "Detach", "Next pane", "Immersive"]);
}

#[test]
fn a_backend_with_spaces_switches_creates_and_renames_them_from_the_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached_to(HERDR, TABLET, plain());
    let switcher = |name: &str| format!("Space {name}. Switch space");
    assert!(h.shown(&switcher("forgekit")), "{:?}", node_labels(&h.root));
    h.open_actions();
    assert!(
        h.menu_row("Kill session").is_none(),
        "the backend refuses a kill"
    );
    h.choose_menu_row(0);

    h.tap_label(&switcher("forgekit"));
    h.pump_until("the spaces", |h| h.shown("Rename space"));
    for wanted in ["quill", "zelli_mobile", "New space"] {
        assert!(h.shown(wanted), "{wanted}: {:?}", node_labels(&h.root));
    }
    h.tap_label("quill");
    h.expect_verb("switch_space:quill");
    h.pump_until("the switch", |h| h.shown(&switcher("quill")));

    for (row, title) in [("New space", "New space"), ("Rename space", "Rename space")] {
        h.tap_label(&switcher("quill"));
        h.pump_until("the spaces", |h| h.shown("Rename space"));
        h.tap_label(row);
        h.pump_until(title, |h| h.shown(CANCEL));
        assert!(text_shown(&h, title), "{title}: {:?}", node_labels(&h.root));
        h.tap_label(CANCEL);
        h.pump_until("the dialog gone", |h| !h.shown(CANCEL));
    }
}

#[test]
fn the_session_switcher_lists_the_sidebars_sessions_and_a_row_attaches() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.hide_sidebar();
    h.tap_label(&format!("Session dev on {SERVER}. Switch session"));

    let source = NavigatorSource::current().expect("the frame owns a source");
    let entries = live_model(&source).expect("a model").sessions;
    assert!(entries.len() > 2, "{entries:?}");
    h.pump_until("the rows", |h| h.shown(&entries[0].name));
    let tops: Vec<f64> = entries
        .iter()
        .map(|entry| {
            node_centers_by_label(&h.root, &entry.name)
                .last()
                .unwrap_or_else(|| panic!("{}: {:?}", entry.name, node_labels(&h.root)))
                .y
        })
        .collect();
    assert!(tops.windows(2).all(|pair| pair[0] < pair[1]), "{tops:?}");

    let (at, other) = entries
        .iter()
        .enumerate()
        .find(|(_, entry)| !entry.selected && !entry.saved)
        .expect("another running session");
    let row = *node_centers_by_label(&h.root, &other.name)
        .last()
        .expect("its row");
    assert_eq!(row.y, tops[at]);
    tap(&mut h.root, &mut h.state, row);
    h.settle();
    let wanted = other.id.clone();
    h.pump_until("the attach", |_| {
        debug_controller().and_then(|c| c.session_id()).as_deref() == Some(wanted.as_str())
    });
}

#[test]
fn the_pill_shows_only_with_the_sidebar_hidden_and_opens_the_waiting_agents() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let pill = |h: &Harness, stage_x: f64| {
        h.bar_buttons(stage_x)
            .into_iter()
            .find(|label| label.contains("need"))
    };
    assert_eq!(pill(&h, SIDEBAR_SHOWN_STAGE_X), None, "the sidebar shows");

    h.hide_sidebar();
    let label = pill(&h, SIDEBAR_HIDDEN_STAGE_X).expect("the seeded agents wait");
    let hint = "keys go straight to the pane";
    assert!(!text_shown(&h, hint));
    h.tap_label(&label);
    h.pump_until("the popover", |h| text_shown(h, hint));
}

#[test]
fn no_pill_shows_while_nothing_waits() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.hide_sidebar();
    let repository = expect_mock_sessions_repository();
    let source = NavigatorSource::current().expect("the frame owns a source");
    let sessions = source.sessions().controller;
    for session in sessions.sessions.get_untracked() {
        repository.seed_agents_for_tests(&session.id, None);
    }
    sessions.refresh_in_place();
    h.pump_until("no pill", |h| {
        !h.bar_buttons(SIDEBAR_HIDDEN_STAGE_X)
            .iter()
            .any(|label| label.contains("need"))
    });
}

#[test]
fn the_status_lines_server_button_opens_the_server_menu() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert!(!text_shown(&h, "THIS SERVER"));
    let button = node_labels(&h.root)
        .into_iter()
        .find(|label| label.ends_with("ms"))
        .expect("the latency segment");
    let at = node_centers_by_label(&h.root, &button)[0];
    tap(&mut h.root, &mut h.state, at);
    h.settle();
    h.pump_until("the menu", |h| {
        h.shown("THIS SERVER") || text_shown(h, "THIS SERVER")
    });
    assert!(h.shown("Add server") || text_shown(&h, "Add server"));
    let row = node_centers_by_label(&h.root, "Add server")[0];
    assert!(
        row.x > SIDEBAR_SHOWN_STAGE_X,
        "anchored at the button: {row:?}"
    );
}

#[test]
fn the_status_line_reads_live_and_reconnecting_and_the_pages_grid_size() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert!(h.shown("RW") && h.shown(SERVER));
    let controller = debug_controller().expect("mounted");
    assert!(
        node_labels(&h.root)
            .iter()
            .any(|l| l.contains("\u{203a}") && l.contains("pane 1")),
        "the path: {:?}",
        node_labels(&h.root)
    );

    controller.enter_live();
    h.settle();
    h.settle();
    let probe = debug_live_probe().expect("a live pane");
    let (cols, rows) = probe.emulator.borrow().size();
    h.pump_until("the published size", |h| {
        h.shown(&format!("{cols}\u{d7}{rows}"))
    });
    assert_eq!(controller.grid_size(), Some((cols, rows)));

    controller.link.set(Some(LinkStatus::Reconnecting));
    h.pump_until("reconnecting", |h| h.shown("reconnecting\u{2026}"));
    controller.link.set(Some(LinkStatus::Connected));
    h.pump_until("live", |h| {
        node_labels(&h.root).iter().any(|l| l.ends_with("ms"))
    });
}

#[test]
fn the_shortcut_hint_waits_for_a_chord() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let hint = "hold \u{2318} for shortcuts";
    assert!(!h.shown(hint));
    assert!(!WorkbenchUi::ensure().chord_fired.get_untracked());
    h.root.event(&mut h.state, &chord("p"));
    h.settle();
    h.pump_until("the hint", |h| h.shown(hint));
}

#[test]
fn the_key_bar_toggle_flips_the_key_bar() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = debug_controller().expect("mounted");
    assert!(controller.key_bar_visible.get_untracked());
    h.tap_label("Hide key bar");
    assert!(!controller.key_bar_visible.get_untracked());
    assert!(h.shown("Show key bar"));
    h.tap_label("Show key bar");
    assert!(controller.key_bar_visible.get_untracked());
}

/// Every colour painted by a box or mark no larger than the key-bar toggle, around one point.
struct TogglePaint {
    at: Point,
    fills: Vec<Color>,
    inks: Vec<Color>,
}

impl TogglePaint {
    fn covers(&self, bounds: Rect) -> bool {
        bounds.contains(self.at) && bounds.width() <= 40.0 && bounds.height() <= 40.0
    }

    fn ink(&mut self, origin: Point, path: &BezPath, brush: &Brush) {
        if let Brush::Solid(color) = brush
            && self.covers(path.bounding_box() + origin.to_vec2())
        {
            self.inks.push(*color);
        }
    }
}

impl PaintScene for TogglePaint {
    fn fill_rect(&mut self, origin: Point, size: Size, color: Color) {
        self.fill_rounded_rect(origin, size, 0.0, color);
    }
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn fill_rounded_rect(&mut self, origin: Point, size: Size, _radius: f64, color: Color) {
        if self.covers(Rect::from_origin_size(origin, size)) {
            self.fills.push(color);
        }
    }
    fn fill_path(&mut self, origin: Point, path: &BezPath, brush: &Brush) {
        self.ink(origin, path, brush);
    }
    fn stroke_path(&mut self, origin: Point, path: &BezPath, _width: f64, brush: &Brush) {
        self.ink(origin, path, brush);
    }
}

#[test]
fn the_key_bar_toggle_shows_its_on_state_in_the_neutral_selection() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    h.settle();
    let mut paint = TogglePaint {
        at: node_centers_by_label(&h.root, "Hide key bar")[0],
        fills: Vec::new(),
        inks: Vec::new(),
    };
    h.root.paint(&mut paint, ms(0.0));

    let colors = Palette::from_theme(&frust_glyph::baseline());
    assert!(paint.fills.contains(&colors.selected), "{:?}", paint.fills);
    assert!(paint.inks.contains(&colors.on_selected), "{:?}", paint.inks);
    let accent = |color: &Color| color.components[..3] == colors.amber.components[..3];
    assert!(!paint.fills.iter().chain(&paint.inks).any(accent));
}

#[test]
fn immersive_hides_both_bars_and_the_rail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    assert!(h.shown("Go to session, tab or pane") && h.shown("RW") && h.shown(SIDEBAR_LABEL));
    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.settle();
    assert!(
        !h.shown("Go to session, tab or pane") && !h.shown("RW"),
        "no bars"
    );
    assert!(!h.shown(SIDEBAR_LABEL), "no rail");

    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.settle();
    assert!(h.shown("Go to session, tab or pane") && h.shown("RW") && h.shown(SIDEBAR_LABEL));
}

#[test]
fn the_columns_paint_through_the_insets_while_their_content_stays_inside_them() {
    let _g = serial();
    let _ambient = setup();
    let insets = WindowInsets::new(
        WindowEdgeInsets::new(0.0, 0.0, TRAILING_INSET, HOME_BOTTOM_INSET),
        WindowEdgeInsets::ZERO,
    );
    let mut h = Harness::attached(TABLET, insets);
    let scene = h.settle();
    let colors = Palette::from_theme(&active_theme());
    let reaching = |color, left: f64, right_edge: f64| {
        scene.fills.iter().any(|(origin, size, fill)| {
            *fill == color
                && (origin.x - left).abs() < 0.5
                && (origin.x + size.width - right_edge).abs() < 0.5
                && (origin.y + size.height - TABLET.height).abs() < 0.5
        })
    };
    assert!(reaching(colors.surface, 0.0, 248.0), "the sidebar column");
    assert!(
        reaching(colors.well, 248.0, TABLET.width),
        "the stage, through the bottom and trailing insets"
    );

    let status = node_centers_by_label(&h.root, "RW");
    let low = status.iter().map(|p| p.y).fold(0.0_f64, f64::max);
    assert!(
        low > 0.0 && low < TABLET.height - HOME_BOTTOM_INSET,
        "the status line sits above the inset: {low}"
    );
    let go_to = node_centers_by_label(&h.root, "Go to session, tab or pane");
    assert!(
        go_to.iter().all(|p| p.x < TABLET.width - TRAILING_INSET),
        "the tab bar stops short of the trailing inset"
    );
}

fn on_route(route: &str) -> bool {
    app_nav()
        .inner_stack_for_tests()
        .last()
        .is_some_and(|top| top.split('?').next() == Some(route))
}

fn label_containing(h: &Harness, ch: char) -> bool {
    node_labels(&h.root).iter().any(|l| l.contains(ch))
}

fn label_starting(h: &Harness, prefix: &str) -> bool {
    node_labels(&h.root).iter().any(|l| l.starts_with(prefix))
}

fn text_shown(h: &Harness, text: &str) -> bool {
    node_labels(&h.root).iter().any(|l| l == text)
        || node_values(&h.root).iter().any(|v| v == text)
        || h.root
            .semantics()
            .nodes
            .iter()
            .any(|(_, node)| node.description() == Some(text))
}

/// Mounts the live demo grid and answers its controller.
fn go_live(h: &mut Harness) -> std::sync::Arc<TerminalController> {
    let controller = debug_controller().expect("mounted");
    controller.enter_live();
    h.settle();
    h.pump_until("the live grid", |_| debug_live_probe().is_some());
    h.settle();
    controller
}

fn grid_origin(h: &Harness) -> Point {
    let semantics = h.root.semantics();
    let (_, node) = semantics
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Terminal)
        .expect("the grid's node");
    let bounds = node.bounds().expect("bounds");
    Point::new(bounds.x0, bounds.y0)
}

fn geometry() -> CellGeometry {
    debug_live_probe()
        .expect("live")
        .selection
        .metrics()
        .expect("the grid has laid out")
}

/// Three tiled panes that fill the live grid, the first focused.
fn seed_three(controller: &TerminalController, focused: usize, agents: [Option<AgentMark>; 3]) {
    let geo = geometry();
    let (cols, rows) = (u32::from(geo.cols), u32::from(geo.rows));
    let mut tabs = controller.tabs.get_untracked();
    let tab = tabs.iter_mut().find(|tab| tab.active).expect("a tab");
    let base: PaneEntry = tab.panes[1].clone();
    let left = cols / 2;
    let top = rows / 2;
    let rects = [
        (0, 0, rows, left),
        (left, 0, top, cols - left),
        (left, top, rows - top, cols - left),
    ];
    tab.panes = rects
        .iter()
        .zip(agents)
        .enumerate()
        .map(|(at, (&(x, y, rows, cols), agent))| PaneEntry {
            id: 40 + at as u32,
            x,
            y,
            rows,
            cols,
            focused: at == focused,
            floating: false,
            agent,
            ..base.clone()
        })
        .collect();
    controller.tabs.set(tabs);
}

fn agent(status: AgentStatus, since: Option<u64>) -> Option<AgentMark> {
    Some(AgentMark {
        kind: "claude".to_string(),
        name: None,
        status,
        state_since_unix_s: since,
    })
}

fn now_s() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch")
        .as_secs()
}

#[test]
fn the_session_stage_draws_no_rail_mini_rail_or_kebab() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    go_live(&mut h);
    h.settle();
    let labels = node_labels(&h.root);
    for gone in [
        "Fullscreen",
        "Exit fullscreen",
        "Panes & tabs",
        "detach",
        "AI AGENTS",
        "Terminal menu",
    ] {
        assert!(!labels.iter().any(|l| l == gone), "{gone}: {labels:?}");
    }
    assert!(
        !node_values(&h.root)
            .iter()
            .any(|v| v.starts_with("hold a row to rename")),
        "no docked rail tip"
    );
    assert!(
        h.shown("Go to session, tab or pane") && h.shown("RW"),
        "the stage bars stay"
    );
}

#[test]
fn the_page_is_laid_out_for_the_stage_between_the_bars() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let seen = debug_page_metrics().expect("the page built");
    assert_eq!(seen.size.width, TABLET.width - 248.0);
    assert_eq!(
        seen.size.height,
        TABLET.height - 44.0 - 28.0,
        "the tab bar and the status line come off the stage height"
    );

    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.settle();
    let immersive = debug_page_metrics().expect("the page built");
    assert_eq!(
        immersive.size.height, TABLET.height,
        "immersive has no bars"
    );
}

#[test]
fn marks_sit_at_the_models_rects_and_follow_a_resize() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    let frame_matches = |h: &mut Harness, controller: &TerminalController, focused: usize| {
        let scene = h.settle();
        let geo = geometry();
        let tab = controller.effective_tab_entry().expect("a tab");
        let marks = pane_marks(&tab.panes, geo, false, false, false, inset());
        let mark = &marks[focused];
        let origin = grid_origin(h);
        let (x, y) = (origin.x + mark.frame.x, origin.y + mark.frame.y);
        let (w, hgt) = (mark.frame.width - 1.0, mark.frame.height - 1.0);
        scene.strokes.iter().any(|(at, size)| {
            (at.x - x).abs() < 0.6
                && (at.y - y).abs() < 0.6
                && (size.width - w).abs() < 0.6
                && (size.height - hgt).abs() < 0.6
        })
    };
    for focused in 0..3 {
        seed_three(&controller, focused, [None, None, None]);
        assert!(
            frame_matches(&mut h, &controller, focused),
            "the frame of pane {focused} sits on its rect grown by the inset"
        );
    }

    let before = geometry();
    h.size = Size::new(1000.0, 700.0);
    reprovide_metrics(metrics(h.size, plain()));
    h.settle();
    h.settle();
    let after = geometry();
    assert_ne!(before.grid_size(), after.grid_size(), "the grid was refit");
    seed_three(&controller, 1, [None, None, None]);
    assert!(
        frame_matches(&mut h, &controller, 1),
        "the frame moved with the resize"
    );
}

/// The padding preference as the inset of every frame.
fn inset() -> PaneGap {
    let controller = debug_controller().expect("mounted");
    PaneGap::of(controller.pane_inset_px.get_untracked())
}

/// A padding preference and the (side, top, bottom) pixels it leaves inside a frame.
const PADDINGS: [(u32, (f64, f64, f64)); 3] = [
    (6, (6.0, 10.0, 4.0)),
    (12, (12.0, 12.0, 8.0)),
    (0, (0.0, 10.0, 0.0)),
];

/// The frame stroked around `grid`: its content sits the inset in from the top left corner.
fn frame_around(scene: &RecScene, grid: Rect) -> Rect {
    frame_at(
        scene,
        Point::new(grid.x0 - inset().side, grid.y0 - inset().top),
    )
}

fn frame_at(scene: &RecScene, corner: Point) -> Rect {
    let (at, size) = scene
        .strokes
        .iter()
        .find(|(at, _)| (at.x - corner.x).abs() < 0.01 && (at.y - corner.y).abs() < 0.01)
        .unwrap_or_else(|| panic!("no frame at {corner:?}: {:?}", scene.strokes));
    // The stroke's path is a pixel short of the frame it draws, half of one at each side.
    Rect::from_origin_size(*at, Size::new(size.width + 1.0, size.height + 1.0))
}

#[test]
fn the_inset_holds_the_single_grid_inside_its_frame_and_the_spacing_never_moves_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    assert_eq!(controller.pane_gap_px.get_untracked(), 12);
    seed_three(&controller, 0, [None, None, None]);
    let feed = debug_live_probe().expect("live").feed.expect("a replay");
    at_size(&mut h, || controller.grid_size().is_some());
    let cells = controller.grid_size();
    let (grid, resized) = (interactive_grid(&h), feed.borrow().last_resize());
    let frame = frame_around(&h.settle(), grid);
    let first = controller.effective_tab_entry().expect("a tab").panes[0].clone();
    // Whole at the grid's border on the left, half on the side it shares.
    let width = f64::from(first.cols) * geometry().width + inset().side * 1.5;
    assert!((frame.width() - width).abs() < 0.01, "{frame:?} {width}");
    let height = grid.height() + inset().top + inset().bottom;
    assert!((frame.height() - height).abs() < 0.01, "{frame:?} {height}");

    for px in [0, PANE_GAP_MAX_PX] {
        controller.pane_gap_px.set(px);
        at_size(&mut h, || true);
        assert_eq!(interactive_grid(&h), grid, "preference {px}");
        assert_eq!(frame_around(&h.settle(), grid), frame, "preference {px}");
        assert_eq!(controller.grid_size(), cells);
        assert_eq!(feed.borrow().last_resize(), resized);
    }
}

/// Each distinct size the replay is told of over a run of frames, starting at the one it holds.
fn resizes(h: &mut Harness) -> Vec<Option<(u16, u16)>> {
    let feed = debug_live_probe().expect("live").feed.expect("a replay");
    let runtime = ReactiveRuntime::get().expect("setup ran");
    let mut sent = vec![feed.borrow().last_resize()];
    for _ in 0..60 {
        runtime.pump_local();
        h.frame();
        sent.push(feed.borrow().last_resize());
    }
    sent.dedup();
    sent
}

/// Every padding in turn over a stage showing one grid: the frame stays at the stage's corner, its
/// content moves in, and the attach hears of its new cells once. `relaid` answers a resize as the
/// server does.
fn padding_moves_the_one_grid(
    h: &mut Harness,
    controller: &TerminalController,
    relaid: impl Fn(&TerminalController),
) {
    let near = |a: f64, b: f64| assert!((a - b).abs() < 0.01, "{a} != {b}");
    let mut corner = None;
    let mut seen = vec![controller.grid_size()];
    for (px, (side, top, bottom)) in PADDINGS {
        let before = controller.grid_size();
        controller.pane_inset_px.set(px);
        let sent = resizes(h);
        let cells = controller.grid_size();
        assert!(sent.len() <= 2, "padding {px}: {sent:?}");
        assert_eq!(sent.first(), Some(&before), "padding {px}");
        assert_eq!(sent.last(), Some(&cells), "padding {px}");
        seen.push(cells);
        relaid(controller);

        let grid = interactive_grid(h);
        let at = Point::new(grid.x0 - side, grid.y0 - top);
        let frame = frame_at(&h.settle(), at);
        near(frame.y1 - grid.y1, bottom);
        let first = *corner.get_or_insert(at);
        near(at.x, first.x);
        near(at.y, first.y);
    }
    seen.dedup();
    assert!(seen.len() >= 3, "the cells follow the padding: {seen:?}");
}

#[test]
fn the_padding_moves_the_single_grid_inside_its_frame_in_one_resize() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    assert_eq!(controller.pane_inset_px.get_untracked(), 6);
    seed_three(&controller, 0, [None, None, None]);
    at_size(&mut h, || controller.grid_size().is_some());
    padding_moves_the_one_grid(&mut h, &controller, |controller| {
        seed_three(controller, 0, [None, None, None]);
    });
}

#[test]
fn a_blocked_agents_chip_reads_its_status_and_time_in_state() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    seed_three(
        &controller,
        0,
        [None, agent(AgentStatus::Blocked, Some(now_s() - 125)), None],
    );
    h.settle();
    h.pump_until("the chip", |h| {
        text_shown(h, "\u{25c6} needs you \u{b7} 2m")
    });
    seed_three(
        &controller,
        0,
        [None, agent(AgentStatus::Working, None), None],
    );
    h.settle();
    h.pump_until("a chip with no duration", |h| {
        text_shown(h, "\u{25cf} working")
    });
}

#[test]
fn a_tap_inside_a_pane_under_its_chip_still_focuses_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    seed_three(
        &controller,
        0,
        [None, agent(AgentStatus::Blocked, Some(now_s() - 30)), None],
    );
    h.settle();
    h.pump_until("the chip", |h| {
        label_starting(h, "\u{25c6} needs you \u{b7} ")
    });
    let geo = geometry();
    let tab = controller.effective_tab_entry().expect("a tab");
    let marks = pane_marks(&tab.panes, geo, false, false, false, inset());
    let anchor = marks[1].chip_anchor.expect("room for a chip");
    let origin = grid_origin(&h);
    clear_verb_log_for_tests();
    tap(
        &mut h.root,
        &mut h.state,
        // Three px into the first row, which starts the inset under the chip's centre.
        Point::new(
            origin.x + anchor.x - 24.0,
            origin.y + anchor.y + inset().top + 3.0,
        ),
    );
    h.settle();
    h.expect_verb("focus_pane:41");
}

#[test]
fn reconnecting_shows_the_schedule_dims_the_grid_and_offers_no_button() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    controller.reconnect.set(Some(Reconnect {
        attempt: 3,
        next_in: Some(Duration::from_secs(4)),
        last_frame_unix_s: Some(45_672),
    }));
    controller.link.set(Some(LinkStatus::Reconnecting));
    h.pump_until("the band", |h| text_shown(h, "reconnecting\u{2026}"));
    assert!(text_shown(
        &h,
        "attempt 3 \u{b7} next in 4s \u{b7} the last frame stays readable \u{b7} last frame 12:41:12"
    ));
    assert!(!h.shown("Retry") && !h.shown("Back to sessions"));
    let scene = h.settle();
    let grid = geometry().grid_size();
    assert!(
        scene.fills.iter().any(|(_, size, color)| {
            (support::alpha_of(*color) - 0.5).abs() < 0.01
                && (size.width - grid.width).abs() < 0.5
                && (size.height - grid.height).abs() < 0.5
        }),
        "the grid sits under a half-strength veil"
    );

    controller.link.set(Some(LinkStatus::Connected));
    h.pump_until("the band to go", |h| !text_shown(h, "reconnecting\u{2026}"));
    let scene = h.settle();
    assert!(
        !scene.fills.iter().any(|(_, size, color)| {
            (support::alpha_of(*color) - 0.5).abs() < 0.01 && (size.width - grid.width).abs() < 0.5
        }),
        "no veil on a healthy link"
    );
}

#[test]
fn retry_appears_only_when_disconnected_and_reaches_the_session_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    for link in [
        LinkStatus::Connected,
        LinkStatus::Reconnecting,
        LinkStatus::Closed,
    ] {
        controller.link.set(Some(link));
        h.settle();
        assert!(!h.shown("Retry"), "{link:?}");
    }
    controller.link.set(Some(LinkStatus::Disconnected));
    h.pump_until("the retry", |h| h.shown("Retry"));
    let probe = debug_live_probe().expect("live");
    assert_eq!(probe.retries.get(), 0);
    h.tap_label("Retry");
    assert_eq!(probe.retries.get(), 1, "one press, one retry");
}

#[test]
fn an_ended_session_offers_the_way_back_to_the_map() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    controller.link.set(Some(LinkStatus::Closed));
    h.pump_until("the band", |h| text_shown(h, "session ended"));
    h.tap_label("Back to sessions");
    h.pump_until("the map", |_| on_route(SESSIONS_ROUTE));
}

#[test]
fn a_read_only_session_says_so_under_the_tab_bar_and_links_to_server_settings() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    go_live(&mut h);
    let banner = "Read-only session \u{2014} reconnect with a read-write token to change this";
    assert!(!text_shown(&h, banner));
    expect_connection_controller().is_read_only.set(true);
    h.pump_until("the banner", |h| text_shown(h, banner));
    assert!(h.shown("server settings"));
    h.tap_label("server settings");
    h.pump_until("settings", |_| on_route(SETTINGS_ROUTE));
}

#[test]
fn a_gone_pane_shows_the_empty_state_and_asks_the_navigator_to_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    let ui = WorkbenchUi::ensure();
    let before = ui.reveal_navigator_requests.get_untracked();
    controller.link.set(Some(LinkStatus::PaneGone));
    h.pump_until("the empty state", |h| text_shown(h, "No pane open"));
    assert!(!text_shown(&h, "Panes & tabs"));
    assert!(text_shown(&h, "Pick a pane to continue."));
    h.pump_for(Duration::from_millis(200));
    assert_eq!(ui.reveal_navigator_requests.get_untracked(), before + 1);
    h.pump_for(Duration::from_millis(200));
    assert_eq!(
        ui.reveal_navigator_requests.get_untracked(),
        before + 1,
        "one request per loss"
    );
}

#[test]
fn a_gone_pane_on_a_stage_as_narrow_as_a_phone_offers_no_panes_button() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(PHONE_SIZED_STAGE, plain());
    assert!(h.shown(SIDEBAR_LABEL));
    let page = debug_page_metrics().expect("a page").size;
    assert!(page.width < 600.0, "the stage reads as a phone: {page:?}");
    let controller = go_live(&mut h);
    controller.link.set(Some(LinkStatus::PaneGone));
    h.pump_until("the empty state", |h| text_shown(h, "No pane open"));
    assert!(!text_shown(&h, "Panes & tabs"));
}

#[test]
fn the_status_line_keeps_grid_and_latency_whole_and_drops_the_hint_first() {
    let _g = serial();
    let _ambient = setup();
    let width_of = |h: &Harness, wanted: &dyn Fn(&str) -> bool| -> Option<f64> {
        h.root.semantics().nodes.iter().find_map(|(_, node)| {
            let label = node.label()?;
            if !wanted(label) {
                return None;
            }
            let b = node.bounds()?;
            if b.y0 < 400.0 {
                return None;
            }
            // Width per character, 20 px of padding aside: labels of different lengths compare.
            Some((b.x1 - b.x0 - 20.0) / label.chars().count() as f64)
        })
    };
    let hint = "hold \u{2318} for shortcuts";
    let mut wide = Harness::attached(Size::new(1628.0, 834.0), plain());
    go_live(&mut wide);
    wide.root.event(&mut wide.state, &chord("p"));
    wide.settle();
    wide.pump_until("the hint", |h| h.shown(hint));
    wide.pump_until("the grid size", |h| label_containing(h, '\u{d7}'));
    let full = width_of(&wide, &|l| l.starts_with("dev \u{203a}")).expect("the path");
    assert!(
        wide.shown("RW") && wide.shown("mock.example"),
        "nothing else gives way at a 1300 px stage"
    );
    let grid = width_of(&wide, &|l| l.contains('\u{d7}')).expect("the grid size");
    let latency = width_of(&wide, &|l| l == "36ms").expect("the latency");
    drop(wide);

    let mut narrow = Harness::attached(NARROW, plain());
    go_live(&mut narrow);
    narrow.root.event(&mut narrow.state, &chord("p"));
    narrow.settle();
    narrow.pump_until("the grid size", |h| label_containing(h, '\u{d7}'));
    assert!(
        !narrow.shown(hint),
        "the hint drops first at a 700 px stage"
    );
    assert!(
        (width_of(&narrow, &|l| l.contains('\u{d7}')).expect("grid") - grid).abs() < 0.8
            && (width_of(&narrow, &|l| l == "36ms").expect("latency") - latency).abs() < 0.8,
        "grid and latency never truncate"
    );
    let controller = debug_controller().expect("mounted");
    controller
        .session_name
        .set(Some(format!("a-very-long-{}", "session-".repeat(9))));
    narrow.settle();
    narrow.settle();
    let path = width_of(&narrow, &|l| l.contains("a-very-long")).expect("the path");
    assert!(
        path < full * 0.8,
        "the path shortens: {path} per char vs {full}"
    );
    assert!(
        (width_of(&narrow, &|l| l.contains('\u{d7}')).expect("grid") - grid).abs() < 0.8
            && (width_of(&narrow, &|l| l == "36ms").expect("latency") - latency).abs() < 0.8,
        "grid and latency stay whole while the path gives way"
    );
}

/// The window point at the middle of a grid cell.
fn cell_centre(h: &Harness, col: u16, row: u16) -> Point {
    let (origin, geo) = (grid_origin(h), geometry());
    Point::new(
        origin.x + (f64::from(col) + 0.5) * geo.width,
        origin.y + (f64::from(row) + 0.5) * geo.height,
    )
}

/// The first cell of the rectangle whose text is (or is not) blank.
fn find_cell(cols: std::ops::Range<u16>, rows: std::ops::Range<u16>, blank: bool) -> (u16, u16) {
    let probe = debug_live_probe().expect("live");
    let emulator = probe.emulator.borrow();
    let screen = emulator.screen();
    for row in rows {
        for col in cols.clone() {
            let text = screen
                .cell(row, col)
                .map(|cell| cell.contents().to_string());
            if text.is_some_and(|text| text.trim().is_empty() == blank) {
                return (col, row);
            }
        }
    }
    panic!(
        "no {} cell in the rectangle",
        if blank { "blank" } else { "written" }
    );
}

fn secondary_click(h: &mut Harness, at: Point) {
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        h.root.event(
            &mut h.state,
            &InputEvent::Pointer(PointerEvent {
                phase,
                position: at,
                button: PointerButton::Secondary,
            }),
        );
    }
    h.settle();
}

fn blank_long_press(h: &mut Harness, at: Point) {
    long_press(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, at);
    h.settle();
}

/// Three panes, the first focused; the second's blank cell.
fn seeded_blank_in_second_pane(h: &mut Harness) -> (std::sync::Arc<TerminalController>, Point) {
    let controller = go_live(h);
    seed_three(&controller, 0, [None, None, None]);
    h.settle();
    let geo = geometry();
    let (cols, rows) = (geo.cols, geo.rows);
    let (col, row) = find_cell(cols / 2 + 1..cols - 1, 0..rows / 2 - 1, true);
    (controller, cell_centre(h, col, row))
}

const ALL_PANE_ROWS: [&str; 9] = [
    "paste",
    "split right",
    "split down",
    "zoom pane",
    "float pane",
    "next pane",
    "rename pane\u{2026}",
    "new tab here",
    "close pane",
];
/// Header, then paste through new tab here (eight rows), then the separator.
const CLOSE_PANE_ROW: usize = 10;

#[test]
fn a_long_press_on_a_blank_part_of_a_pane_opens_its_menu_and_close_pane_records_the_verb() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let (controller, at) = seeded_blank_in_second_pane(&mut h);
    let title = controller.effective_tab_entry().expect("a tab").panes[1]
        .title
        .clone();

    blank_long_press(&mut h, at);
    h.pump_until("the pane menu", |h| h.menu_row("close pane").is_some());
    let header = format!("pane 2 \u{b7} {title}");
    assert!(
        text_shown(&h, &header),
        "{header}: {:?}",
        node_labels(&h.root)
    );
    for wanted in ALL_PANE_ROWS {
        assert!(h.menu_row(wanted).is_some(), "{wanted}");
    }
    assert!(h.menu_row("copy").is_none(), "no selection to copy");
    assert!(
        h.menu_row("split right").is_some(),
        "and its shortcut rides the row"
    );

    clear_verb_log_for_tests();
    h.choose_menu_row(CLOSE_PANE_ROW);
    h.expect_verb("close_pane:41");
}

#[test]
fn a_long_press_on_a_word_still_selects_it_and_opens_no_menu() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let controller = go_live(&mut h);
    seed_three(&controller, 0, [None, None, None]);
    h.settle();
    debug_live_probe()
        .expect("live")
        .emulator
        .borrow_mut()
        .feed(b"\x1b[1;1Hhello world");
    let geo = geometry();
    let (col, row) = find_cell(0..geo.cols / 2 - 1, 0..1, false);
    let at = cell_centre(&h, col, row);

    // Checked before any further frame: the demo feed keeps writing and a new generation clears.
    long_press(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, at);
    let probe = debug_live_probe().expect("live");
    assert!(probe.selection.range().is_some(), "the word is selected");
    h.settle();
    assert!(h.menu_row("close pane").is_none(), "no menu over a word");
}

#[test]
fn a_secondary_click_opens_the_same_menu() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let (_, at) = seeded_blank_in_second_pane(&mut h);

    secondary_click(&mut h, at);
    h.pump_until("the pane menu", |h| h.menu_row("close pane").is_some());
    for wanted in ALL_PANE_ROWS {
        assert!(h.menu_row(wanted).is_some(), "{wanted}");
    }
}

#[test]
fn a_pane_attached_backend_has_no_zoom_or_float_in_the_menu() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached_to("rex:dev", TABLET, plain());
    go_live(&mut h);
    let at = cell_centre(&h, 4, 4);

    secondary_click(&mut h, at);
    h.pump_until("the pane menu", |h| h.menu_row("close pane").is_some());
    for refused in ["zoom pane", "float pane"] {
        assert!(h.menu_row(refused).is_none(), "{refused}");
    }
    for kept in [
        "split right",
        "split down",
        "next pane",
        "rename pane\u{2026}",
    ] {
        assert!(h.menu_row(kept).is_some(), "{kept}");
    }
}

#[test]
fn a_read_only_credential_gets_a_menu_without_the_mutating_rows() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    go_live(&mut h);
    expect_connection_controller().is_read_only.set(true);
    h.pump_until("the tag", |h| h.shown("VIEW ONLY"));
    let at = cell_centre(&h, 4, 4);

    secondary_click(&mut h, at);
    h.pump_until("the pane menu", |h| h.menu_row("next pane").is_some());
    for refused in ALL_PANE_ROWS.iter().filter(|label| **label != "next pane") {
        assert!(h.menu_row(refused).is_none(), "{refused}");
    }
}

#[test]
fn the_key_bar_docks_on_the_keyboards_top_edge() {
    let _g = serial();
    let _ambient = setup();
    let inset = 300.0;
    frust::provide_context(ime_bottom_inset(inset));
    let mut h = Harness::attached(TABLET, plain());
    go_live(&mut h);
    h.settle();
    let key = node_centers_by_label(&h.root, "Escape");
    let y = key.first().expect("the bar is up with the keyboard").y;
    let top = TABLET.height
        - inset
        - muxr::features::terminal::presentation::workbench_keybar::BAR_HEIGHT;
    assert!(
        y > top && y < TABLET.height - inset,
        "the bar meets the keyboard's top edge: {y} in {top}..{}",
        TABLET.height - inset
    );
}

#[test]
fn the_key_bar_carries_an_exit_key_only_while_immersive() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, WindowInsets::default());
    go_live(&mut h);
    h.pump_until("the key bar", |h| h.shown("Escape"));
    assert!(!h.shown(EXIT_IMMERSIVE_KEY), "not immersive");

    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.pump_until("the exit key", |h| h.shown(EXIT_IMMERSIVE_KEY));
    assert!(
        !h.shown("Go to session, tab or pane"),
        "immersive hides the tab bar"
    );

    h.tap_label(EXIT_IMMERSIVE_KEY);
    h.pump_until("the bars", |h| h.shown("Go to session, tab or pane"));
    assert!(!h.shown(EXIT_IMMERSIVE_KEY));
}

#[test]
fn muxr_dark_paints_the_designs_stage_tab_bar_and_navigator_fills() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(TABLET, plain());
    let scene = h.settle();
    let bytes = |color: frust::authoring::Color| {
        [0, 1, 2].map(|i| (color.components[i] * 255.0).round() as u8)
    };
    let painted = |color: [u8; 3], height: Option<f64>| {
        scene.fills.iter().any(|(_, size, fill)| {
            bytes(*fill) == color && height.is_none_or(|h| (size.height - h).abs() < 0.5)
        })
    };
    let hex = |r, g, b| [r, g, b];
    let bar_painted = scene.rounded_fills.iter().any(|(_, size, _, fill)| {
        bytes(*fill) == hex(0x0d, 0x10, 0x16) && (size.height - 44.0).abs() < 0.5
    });
    assert!(painted(hex(0x0c, 0x0f, 0x15), None), "the pane well");
    assert!(bar_painted, "the tab bar");
    assert!(painted(hex(0x16, 0x1a, 0x23), None), "the sidebar");
    let palette = Palette::from_theme(&active_theme());
    assert_eq!(bytes(palette.well), hex(0x0c, 0x0f, 0x15));
    assert_eq!(bytes(palette.bar), hex(0x0d, 0x10, 0x16));
}

const HERDR: &str = "herdr:alpha";
/// The tab's area the watch reports, and its three panes: one column left, two stacked right.
const AREA: (u32, u32) = (100, 40);
const LEFT: (u32, u32, u32, u32) = (0, 0, 50, 40);
const UPPER: (u32, u32, u32, u32) = (50, 0, 50, 20);
const LOWER: (u32, u32, u32, u32) = (50, 20, 50, 20);
const IDS: [u32; 3] = [40, 41, 42];
const TITLES: [&str; 3] = ["mirror-a", "mirror-b", "mirror-c"];

fn layout_event(revision: u64, focused: u32, unmirrored: &[u32]) -> PaneStreamEvent {
    let panes = [LEFT, UPPER, LOWER]
        .iter()
        .zip(IDS)
        .zip(TITLES)
        .map(
            |((&(x, y, cols, rows), pane_id), title)| pane_feed::PaneEntry {
                pane_id,
                rect: CellRect { x, y, cols, rows },
                title: title.to_string(),
                focused: pane_id == focused,
            },
        )
        .collect();
    PaneStreamEvent::Layout(PaneLayout {
        tab_id: 1,
        area: CellSize {
            cols: AREA.0,
            rows: AREA.1,
        },
        panes,
        focused: Some(focused),
        revision,
        unmirrored: unmirrored.to_vec(),
    })
}

fn reset_event(pane_id: u32, (cols, rows): (u32, u32)) -> PaneStreamEvent {
    PaneStreamEvent::Render {
        pane_id,
        bytes: format!("seed {pane_id}").into_bytes(),
        reset: true,
        revision: 1,
        seed: Some(CellSize { cols, rows }),
    }
}

/// A herdr stage with its watch open and nothing laid out yet.
fn watching() -> (Harness, std::sync::Arc<TerminalController>) {
    watching_on(HERDR)
}

fn watching_on(session: &str) -> (Harness, std::sync::Arc<TerminalController>) {
    let mut h = Harness::attached_to(session, TABLET, plain());
    // A demo replay claims no attach of its own, and a watch needs one.
    debug_controller().expect("mounted").attach_live();
    let controller = go_live(&mut h);
    seed_three(&controller, 0, [None, None, None]);
    tick_mirrors(&mut h, &controller);
    (h, controller)
}

/// One pump wake of the mirrors, which a demo replay has nothing to drive.
fn tick_mirrors(h: &mut Harness, controller: &TerminalController) {
    let probe = debug_live_probe().expect("live");
    controller.tick_mirrors(
        &mut probe.mirrors.borrow_mut(),
        LinkStatus::Connected,
        "conn-1",
        true,
        Instant::now(),
    );
    at_size(h, || true);
}

/// Pumps tasks between frames at the harness's own size, which [`Harness::pump`] does not keep,
/// until `done` and the frames after it have settled.
fn at_size(h: &mut Harness, done: impl Fn() -> bool) {
    let runtime = ReactiveRuntime::get().expect("setup ran");
    let deadline = Instant::now() + DEADLINE;
    let mut after = 0;
    while after < 20 {
        assert!(Instant::now() < deadline, "timed out: {:?}", grids(h));
        runtime.pump_local();
        std::thread::sleep(Duration::from_millis(1));
        h.frame();
        if done() {
            after += 1;
        }
    }
}

fn push(h: &mut Harness, controller: &TerminalController, events: Vec<PaneStreamEvent>) {
    let feed = mock_pane_stream_feed_for_tests();
    for event in events {
        feed.push(event);
    }
    tick_mirrors(h, controller);
}

/// Pane 40 attached, 41 and 42 mirrored and seeded at their own sizes.
fn mirrored() -> (Harness, std::sync::Arc<TerminalController>) {
    let (mut h, controller) = watching();
    push(
        &mut h,
        &controller,
        vec![
            layout_event(1, IDS[0], &[]),
            reset_event(IDS[1], (50, 20)),
            reset_event(IDS[2], (50, 20)),
        ],
    );
    (h, controller)
}

/// Every terminal grid's `(read-only, label, window bounds)`.
fn grids(h: &Harness) -> Vec<(bool, String, Rect)> {
    h.root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Terminal)
        .map(|(_, node)| {
            let b = node.bounds().expect("bounds");
            (
                node.is_read_only(),
                node.label().unwrap_or_default().to_string(),
                Rect::new(b.x0, b.y0, b.x1, b.y1),
            )
        })
        .collect()
}

fn mirror_grid(h: &Harness, title: &str) -> Rect {
    grids(h)
        .into_iter()
        .find(|(_, label, _)| label == title)
        .unwrap_or_else(|| panic!("no grid {title}: {:?}", grids(h)))
        .2
}

/// A point in the lower half of `grid`.
fn low_in(grid: Rect) -> Point {
    Point::new(grid.center().x, grid.y1 - grid.height() / 4.0)
}

fn interactive_grid(h: &Harness) -> Rect {
    let found: Vec<_> = grids(h).into_iter().filter(|g| !g.0).collect();
    assert_eq!(found.len(), 1, "one grid takes input: {:?}", grids(h));
    found[0].2
}

/// The preference: the pixels between neighbouring frames.
fn separation() -> f64 {
    let controller = debug_controller().expect("mounted");
    f64::from(controller.pane_gap_px.get_untracked())
}

/// Half the stage each way, read off [`mirrored`]'s frames: the panes start half the separation
/// past half way across it and half way down.
fn half_stage(h: &Harness) -> (f64, f64) {
    let attached = interactive_grid(h);
    let across = mirror_grid(h, TITLES[1]).x0 - attached.x0;
    let down = mirror_grid(h, TITLES[2]).y0 - attached.y0;
    (across - separation() / 2.0, down - separation() / 2.0)
}

/// The cells the content box of a `(width, height)` frame holds.
fn box_cells((width, height): (f64, f64)) -> (u16, u16) {
    let cell = geometry();
    let cols = (width - 2.0 * inset().side + 0.01) / cell.width;
    let rows = (height - inset().top - inset().bottom + 0.01) / cell.height;
    (cols.floor() as u16, rows.floor() as u16)
}

/// The cells of [`mirrored`]'s left pane, which has a neighbour on one side only.
fn left_cells(half: (f64, f64)) -> (u16, u16) {
    box_cells((half.0 - separation() / 2.0, 2.0 * half.1))
}

/// The cells of its upper right pane, with neighbours to the left and below.
fn upper_cells(half: (f64, f64)) -> (u16, u16) {
    box_cells((half.0 - separation() / 2.0, half.1 - separation() / 2.0))
}

fn focus_verbs() -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|entry| entry.starts_with("focus_pane"))
        .collect()
}

#[test]
fn three_mirrored_panes_take_their_share_of_the_stage_and_one_takes_input() {
    let _g = serial();
    let _ambient = setup();
    let (h, _controller) = mirrored();
    assert_eq!(grids(&h).len(), 3);
    let attached = interactive_grid(&h);
    let upper = mirror_grid(&h, TITLES[1]);
    let lower = mirror_grid(&h, TITLES[2]);

    let half = half_stage(&h);
    let cell = geometry();
    assert!((upper.y0 - attached.y0).abs() < 0.5);
    assert!((lower.x0 - upper.x0).abs() < 0.5);
    // Each grid stays inside its share: the left column whole, the right one split in two.
    let (cols, rows) = left_cells(half);
    assert!((attached.width() - f64::from(cols) * cell.width).abs() < 0.5);
    assert!((attached.height() - f64::from(rows) * cell.height).abs() < 0.5);
    assert!(upper.x1 - upper.x0 <= half.0 && upper.y1 <= lower.y0);
    assert!(
        (upper.height() - lower.height()).abs() < 0.5,
        "one type size"
    );
    assert!(
        grids(&h).iter().all(|(_, _, b)| b.width() > 100.0),
        "{:?}",
        grids(&h)
    );
}

/// [`mirrored`] with mirrors larger than any box, so each is cropped to its own.
fn cropped_mirrors() -> (Harness, std::sync::Arc<TerminalController>) {
    let (mut h, controller) = mirrored();
    let seeds = [IDS[1], IDS[2]].map(|id| reset_event(id, (300, 120)));
    push(&mut h, &controller, seeds.into());
    (h, controller)
}

#[test]
fn the_spacing_is_the_distance_between_frames_whatever_the_padding_inside_them() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = cropped_mirrors();
    let near = |a: f64, b: f64| assert!((a - b).abs() < 0.01, "{a} != {b}");
    let mut stage = None;
    let spacings = [0, 12, PANE_GAP_MAX_PX];
    let pairs = PADDINGS.map(|padding| spacings.map(|px| (px, padding)));
    for (px, (padding, (side, top, bottom))) in pairs.into_iter().flatten() {
        controller.pane_gap_px.set(px);
        controller.pane_inset_px.set(padding);
        at_size(&mut h, || true);
        let scene = h.settle();
        let grids = [
            interactive_grid(&h),
            mirror_grid(&h, TITLES[1]),
            mirror_grid(&h, TITLES[2]),
        ];
        // Found by the inset at the top left; the cropped mirrors show the other two sides.
        let [left, upper, lower] =
            grids.map(|grid| frame_at(&scene, Point::new(grid.x0 - side, grid.y0 - top)));
        for (grid, frame) in [(grids[1], upper), (grids[2], lower)] {
            near(frame.x1 - grid.x1, side);
            near(frame.y1 - grid.y1, bottom);
        }
        let cells = box_cells((left.width(), left.height()));
        at_size(&mut h, || controller.grid_size() == Some(cells));

        let px = f64::from(px);
        near(upper.x0 - left.x1, px);
        near(lower.x0 - left.x1, px);
        near(lower.y0 - upper.y1, px);
        near(upper.x1, lower.x1);
        near(left.y0, upper.y0);
        near(left.y1, lower.y1);
        let outer = Rect::new(left.x0, left.y0, upper.x1, left.y1);
        let whole = *stage.get_or_insert(outer);
        near(outer.x0, whole.x0);
        near(outer.y0, whole.y0);
        near(outer.x1, whole.x1);
        near(outer.y1, whole.y1);
    }
}

#[test]
fn a_wider_separation_shrinks_the_attachs_cells_in_one_resize() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let feed = debug_live_probe().expect("live").feed.expect("a replay");
    let half = half_stage(&h);
    let before = left_cells(half);
    at_size(&mut h, || controller.grid_size() == Some(before));
    assert_eq!(feed.borrow().last_resize(), Some(before));

    controller.pane_gap_px.set(PANE_GAP_MAX_PX);
    let after = left_cells(half);
    assert!(after.0 < before.0 && after.1 == before.1, "{after:?}");
    assert_eq!(resizes(&mut h), [Some(before), Some(after)]);
    assert_eq!(controller.grid_size(), Some(after));
}

#[test]
fn a_wider_padding_shrinks_the_attachs_cells_in_one_resize() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let half = half_stage(&h);
    let before = left_cells(half);
    at_size(&mut h, || controller.grid_size() == Some(before));

    controller.pane_inset_px.set(PANE_INSET_MAX_PX);
    let after = left_cells(half);
    assert!(after.0 < before.0 && after.1 < before.1, "{after:?}");
    assert_eq!(resizes(&mut h), [Some(before), Some(after)]);
    assert_eq!(controller.grid_size(), Some(after));
}

#[test]
fn a_mirrors_tap_target_is_its_frame_and_not_the_space_beside_it() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    controller.pane_gap_px.set(PANE_GAP_MAX_PX);
    at_size(&mut h, || true);
    let grid = mirror_grid(&h, TITLES[1]);
    let frame = frame_around(&h.settle(), grid);
    clear_verb_log_for_tests();

    let beside = Point::new(frame.x0 - 3.0, grid.center().y);
    tap(&mut h.root, &mut h.state, beside);
    at_size(&mut h, || true);
    assert!(focus_verbs().is_empty(), "{:?}", focus_verbs());

    let inside = Point::new(frame.x0 + 3.0, grid.center().y);
    tap(&mut h.root, &mut h.state, inside);
    h.expect_verb("focus_pane");
    assert!(focus_verbs()[0].ends_with(&IDS[1].to_string()));
}

#[test]
fn the_attached_grid_takes_its_shares_cells_once_per_layout() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let probe = debug_live_probe().expect("live");
    let feed = probe.feed.clone().expect("a demo replay");
    let half = half_stage(&h);
    let left = left_cells(half);
    at_size(&mut h, || controller.grid_size() == Some(left));
    assert_eq!(probe.emulator.borrow().size(), left);
    assert_eq!(feed.borrow().last_resize(), Some(left));
    assert_eq!(probe.emulator.borrow_mut().take_pending_resize(), None);

    let target = mirror_grid(&h, TITLES[1]);
    tap(&mut h.root, &mut h.state, low_in(target));
    h.expect_verb("focus_pane");
    push(&mut h, &controller, vec![layout_event(2, IDS[0], &[])]);
    let upper = upper_cells(half);
    at_size(&mut h, || controller.grid_size() == Some(upper));
    assert_eq!(feed.borrow().last_resize(), Some(upper));
    assert_eq!(probe.emulator.borrow_mut().take_pending_resize(), None);
}

#[test]
fn a_mirror_paints_at_its_seed_size_and_its_emulator_keeps_it() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let full = mirror_grid(&h, TITLES[1]);
    push(&mut h, &controller, vec![reset_event(IDS[1], (20, 5))]);
    h.settle();

    let small = mirror_grid(&h, TITLES[1]);
    assert!((small.x0 - full.x0).abs() < 0.5 && (small.y0 - full.y0).abs() < 0.5);
    assert!(small.width() < full.width() * 0.5, "{small:?} in {full:?}");
    assert!(small.height() < full.height() * 0.5);

    push(&mut h, &controller, vec![reset_event(IDS[1], (200, 90))]);
    h.settle();
    let large = mirror_grid(&h, TITLES[1]);
    assert!(
        large.x1 <= TABLET.width && large.height() < full.height() * 1.2,
        "cropped to its box: {large:?} against {full:?}"
    );
    let probe = debug_live_probe().expect("live");
    let emulator = probe
        .mirrors
        .borrow()
        .emulator(IDS[1])
        .expect("a mirror emulator");
    assert_eq!(emulator.borrow().size(), (200, 90), "layout never resizes");
}

/// Pane 40 over the upper left quarter, 41 beside it and 42 along the bottom, as rex states them:
/// shares of an area that is twice the attach's own `cols` x `rows`.
fn echoed_event(revision: u64, (cols, rows): (u16, u16)) -> PaneStreamEvent {
    let (cols, rows) = (u32::from(cols), u32::from(rows));
    let PaneStreamEvent::Layout(mut layout) = layout_event(revision, IDS[0], &[]) else {
        unreachable!("a layout");
    };
    layout.area = CellSize {
        cols: cols * 2,
        rows: rows * 2,
    };
    let rects = [
        (0, 0, cols, rows),
        (cols, 0, cols, rows),
        (0, rows, cols * 2, rows),
    ];
    for (pane, (x, y, cols, rows)) in layout.panes.iter_mut().zip(rects) {
        pane.rect = CellRect { x, y, cols, rows };
    }
    PaneStreamEvent::Layout(layout)
}

#[test]
fn an_attach_sized_to_the_stage_shrinks_to_its_share_and_an_echo_changes_nothing() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = watching_on("rex:dev");
    let probe = debug_live_probe().expect("live");
    let feed = probe.feed.clone().expect("a demo replay");
    let whole = controller.grid_size().expect("the single grid's size");
    let seeds = [(200, 90), (20, 5)];

    push(
        &mut h,
        &controller,
        vec![
            echoed_event(1, whole),
            reset_event(IDS[1], seeds[0]),
            reset_event(IDS[2], seeds[1]),
        ],
    );
    at_size(&mut h, || controller.grid_size() != Some(whole));

    let shown = grids(&h);
    assert_eq!(shown.len(), 3, "{shown:?}");
    let cell = geometry();
    let (attached, right, below) = (
        interactive_grid(&h),
        mirror_grid(&h, TITLES[1]),
        mirror_grid(&h, TITLES[2]),
    );
    let frame = (
        right.x0 - attached.x0 - separation(),
        below.y0 - attached.y0 - separation(),
    );
    let (cols, rows) = box_cells(frame);
    assert_eq!(controller.grid_size(), Some((cols, rows)));
    assert_eq!(feed.borrow().last_resize(), Some((cols, rows)));
    assert!(
        cols < whole.0 / 2 + 1 && cols + 5 > whole.0 / 2,
        "{cols} of {whole:?}"
    );
    assert!(
        rows < whole.1 / 2 + 1 && rows + 3 > whole.1 / 2,
        "{rows} of {whole:?}"
    );

    assert_eq!(
        cell.font_size,
        controller.font_size.get_untracked(),
        "the chosen type"
    );
    assert!(
        (right.width() - (frame.0 - 2.0 * inset().side)).abs() < 1.0,
        "cropped to its frame: {right:?}"
    );
    assert!((below.width() - 20.0 * cell.width).abs() < 0.5, "{below:?}");
    assert!(
        (below.height() - 5.0 * cell.height).abs() < 0.5,
        "{below:?}"
    );

    push(&mut h, &controller, vec![echoed_event(2, (cols, rows))]);
    assert_eq!(grids(&h), shown);
    assert_eq!(feed.borrow().last_resize(), Some((cols, rows)));
    assert_eq!(probe.emulator.borrow_mut().take_pending_resize(), None);
    for (pane_id, (cols, rows)) in IDS[1..].iter().zip(seeds) {
        let emulator = probe.mirrors.borrow().emulator(*pane_id).expect("a mirror");
        let size = emulator.borrow().size();
        assert_eq!((u32::from(size.0), u32::from(size.1)), (cols, rows));
    }
}

/// herdr's area is its own terminal's size, whatever the stage's proportions are.
#[test]
fn a_herdr_area_of_other_proportions_tiles_the_whole_stage_and_sizes_the_attach_to_its_box() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = watching();
    let probe = debug_live_probe().expect("live");
    let feed = probe.feed.clone().expect("a demo replay");
    let whole = controller.grid_size().expect("the single grid's size");
    let corner = grid_origin(&h);

    let PaneStreamEvent::Layout(mut layout) = layout_event(1, IDS[0], &[]) else {
        unreachable!("a layout");
    };
    layout.area = CellSize {
        cols: 120,
        rows: 40,
    };
    let rects = [(0, 0, 40, 40), (40, 0, 80, 20), (40, 20, 80, 20)];
    for (pane, (x, y, cols, rows)) in layout.panes.iter_mut().zip(rects) {
        pane.rect = CellRect { x, y, cols, rows };
    }
    push(
        &mut h,
        &controller,
        vec![
            PaneStreamEvent::Layout(layout),
            reset_event(IDS[1], (200, 90)),
            reset_event(IDS[2], (200, 90)),
        ],
    );
    at_size(&mut h, || controller.grid_size() != Some(whole));

    assert_eq!(grids(&h).len(), 3, "{:?}", grids(&h));
    let page = debug_page_metrics().expect("built").size;
    let (attached, upper, lower) = (
        interactive_grid(&h),
        mirror_grid(&h, TITLES[1]),
        mirror_grid(&h, TITLES[2]),
    );
    let near = |a: f64, b: f64| assert!((a - b).abs() < 1.0, "{a} != {b}");
    near(attached.x0, corner.x);
    near(attached.y0, corner.y);
    // The stage, from its corner to the far edges of the mirrors that are cropped to their frames.
    let from = (corner.x - inset().side, corner.y - inset().top);
    let width = lower.x1 + inset().side - from.0;
    let height = lower.y1 + inset().bottom - from.1;
    assert!(
        width > page.width * 0.95 && height > page.height * 0.85,
        "the whole stage: {width}x{height} of {page:?}"
    );
    near(upper.x1, lower.x1);
    let past = separation() / 2.0;
    near(upper.x0, from.0 + width / 3.0 + past + inset().side);
    near(upper.y0, corner.y);
    near(lower.x0, upper.x0);
    near(lower.y0, from.1 + height / 2.0 + past + inset().top);

    let cells = box_cells((width / 3.0 - past, height));
    assert_eq!(controller.grid_size(), Some(cells));
    assert_eq!(feed.borrow().last_resize(), Some(cells));
}

/// A split tab losing all but the attached pane on `session`.
fn lone_pane_fills_the_stage(session: &str) {
    let (mut h, controller) = watching_on(session);
    let probe = debug_live_probe().expect("live");
    let feed = probe.feed.clone().expect("a demo replay");
    let whole = controller.grid_size().expect("the single grid's size");
    push(&mut h, &controller, vec![layout_event(1, IDS[0], &[])]);
    at_size(&mut h, || controller.grid_size() != Some(whole));

    let PaneStreamEvent::Layout(mut lone) = layout_event(2, IDS[0], &[]) else {
        unreachable!("a layout");
    };
    lone.panes.truncate(1);
    lone.panes[0].rect.cols = AREA.0;
    push(&mut h, &controller, vec![PaneStreamEvent::Layout(lone)]);
    at_size(&mut h, || controller.grid_size() == Some(whole));

    assert_eq!(feed.borrow().last_resize(), Some(whole));
    assert_eq!(grids(&h).len(), 1);

    let grid = interactive_grid(&h);
    let frame = frame_around(&h.settle(), grid);
    for px in [0, PANE_GAP_MAX_PX] {
        controller.pane_gap_px.set(px);
        at_size(&mut h, || true);
        assert_eq!(interactive_grid(&h), grid, "preference {px}");
        assert_eq!(frame_around(&h.settle(), grid), frame, "preference {px}");
        assert_eq!(feed.borrow().last_resize(), Some(whole));
    }
    padding_moves_the_one_grid(&mut h, &controller, |_| {});
}

#[test]
fn the_only_pane_of_a_herdr_tab_fills_the_stage() {
    let _g = serial();
    let _ambient = setup();
    lone_pane_fills_the_stage(HERDR);
}

#[test]
fn the_only_pane_of_a_rex_window_fills_the_stage() {
    let _g = serial();
    let _ambient = setup();
    lone_pane_fills_the_stage("rex:dev");
}

#[test]
fn an_unmirrored_pane_says_so_and_an_unseeded_one_is_an_empty_frame() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = watching();
    push(
        &mut h,
        &controller,
        vec![layout_event(1, IDS[0], &[IDS[2]])],
    );

    assert_eq!(grids(&h).len(), 1, "only the attached pane has a grid");
    let not_shown = node_labels(&h.root)
        .iter()
        .filter(|label| *label == "not shown")
        .count();
    assert_eq!(not_shown, 1);
}

#[test]
fn tapping_a_mirror_focuses_it_once_and_the_grid_follows_the_new_layout() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let before = interactive_grid(&h);
    let target = mirror_grid(&h, TITLES[1]);
    clear_verb_log_for_tests();

    tap(&mut h.root, &mut h.state, low_in(target));
    h.expect_verb("focus_pane");
    assert_eq!(focus_verbs().len(), 1, "{:?}", focus_verbs());
    assert!(
        focus_verbs()[0].ends_with(&IDS[1].to_string()),
        "{:?}",
        focus_verbs()
    );

    push(
        &mut h,
        &controller,
        vec![layout_event(2, IDS[0], &[]), reset_event(IDS[0], (50, 40))],
    );
    h.settle();
    let after = interactive_grid(&h);
    assert!((after.x0 - target.x0).abs() < 0.5 && (after.y0 - target.y0).abs() < 0.5);
    let old = mirror_grid(&h, TITLES[0]);
    assert!((old.x0 - before.x0).abs() < 0.5 && (old.y0 - before.y0).abs() < 0.5);
}

/// One background per pane, so what a frame paints says whose content it is.
const INKS: [(u8, u8, u8); 3] = [(201, 11, 12), (13, 202, 14), (15, 16, 203)];

fn inked_text(at: usize) -> Vec<u8> {
    let (r, g, b) = INKS[at];
    format!("\x1b[2J\x1b[H\x1b[48;2;{r};{g};{b}mtext {at}\x1b[0m").into_bytes()
}

/// [`mirrored`] with each pane showing its own text on its own ink, the panes under `ids`, and an
/// attach stream that sends nothing more.
fn inked(ids: [u32; 3]) -> (Harness, std::sync::Arc<TerminalController>) {
    let (mut h, controller) = mirrored();
    let probe = debug_live_probe().expect("live");
    let feed = probe.feed.expect("a demo replay");
    *feed.borrow_mut() = DemoFeed::manual();
    let PaneStreamEvent::Layout(mut layout) = layout_event(2, ids[0], &[]) else {
        unreachable!("a layout");
    };
    for (pane, id) in layout.panes.iter_mut().zip(ids) {
        pane.pane_id = id;
    }
    layout.focused = Some(ids[0]);
    let mut events = vec![PaneStreamEvent::Layout(layout)];
    events.extend([1, 2].map(|at| PaneStreamEvent::Render {
        pane_id: ids[at],
        bytes: inked_text(at),
        reset: true,
        revision: 2,
        seed: Some(CellSize { cols: 50, rows: 20 }),
    }));
    push(&mut h, &controller, events);
    // The replay's first chunk is due at once; the text goes in over it, through the pump.
    at_size(&mut h, || feed.borrow().fed_chunks() == 1);
    feed.borrow_mut().send_input(&inked_text(0));
    at_size(&mut h, || {
        probe.emulator.borrow().screen().contents() == "text 0"
    });
    (h, controller)
}

/// Which pane's ink `scene` paints inside `frame`.
fn inks_in(scene: &RecScene, frame: Rect) -> Vec<usize> {
    (0..INKS.len())
        .filter(|&at| {
            let (r, g, b) = INKS[at];
            let ink = frust::Color::from_rgb8(r, g, b);
            scene
                .fills
                .iter()
                .any(|(origin, _, color)| *color == ink && frame.contains(*origin))
        })
        .collect()
}

/// Taps the upper right mirror and paints frames until the focus verb has been answered. Answers
/// the attached pane and what the left and the tapped frame painted, one entry per change.
fn tap_and_paint(
    h: &mut Harness,
    controller: &TerminalController,
) -> Vec<(u32, Vec<usize>, Vec<usize>)> {
    let runtime = ReactiveRuntime::get().expect("setup ran");
    let left = interactive_grid(h);
    let tapped = mirror_grid(h, TITLES[1]);
    let mut seen = Vec::new();
    tap(&mut h.root, &mut h.state, low_in(tapped));
    for _ in 0..80 {
        let scene = h.frame();
        let snapshot = controller.pane_mirrors.get_untracked();
        let attached = snapshot.panes.iter().find(|pane| pane.attached);
        let id = attached.expect("an attached pane").pane_id;
        seen.push((id, inks_in(&scene, left), inks_in(&scene, tapped)));
        runtime.pump_local();
        std::thread::sleep(Duration::from_millis(1));
    }
    seen.dedup();
    seen
}

#[test]
fn a_tapped_mirror_keeps_its_text_as_it_becomes_the_interactive_grid() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = inked(IDS);
    let left = interactive_grid(&h);
    let tapped = mirror_grid(&h, TITLES[1]);
    clear_verb_log_for_tests();

    let seen = tap_and_paint(&mut h, &controller);

    assert_eq!(
        seen,
        [(IDS[0], vec![0], vec![1]), (IDS[1], vec![0], vec![1])],
        "each frame paints its own pane throughout, with no stream event"
    );
    assert_eq!(focus_verbs(), [format!("focus_pane:{}", IDS[1])]);
    let grid = interactive_grid(&h);
    assert!((grid.x0 - tapped.x0).abs() < 0.5 && (grid.y0 - tapped.y0).abs() < 0.5);
    let tile = mirror_grid(&h, TITLES[0]);
    assert!((tile.x0 - left.x0).abs() < 0.5 && (tile.y0 - left.y0).abs() < 0.5);
    let probe = debug_live_probe().expect("live");
    assert_eq!(probe.emulator.borrow().screen().contents(), "text 1");
}

#[test]
fn a_refused_tap_puts_both_panes_back_where_they_were() {
    let _g = serial();
    let _ambient = setup();
    // The mock has no such pane, so it fails the focus verb.
    let ids = [IDS[0], 9_999, IDS[2]];
    let (mut h, controller) = inked(ids);
    let before = grids(&h);

    let seen = tap_and_paint(&mut h, &controller);

    let own = |id: u32| (id, vec![0], vec![1]);
    assert_eq!(seen, [own(ids[0]), own(ids[1]), own(ids[0])]);
    assert_eq!(grids(&h), before);
    let probe = debug_live_probe().expect("live");
    assert_eq!(probe.emulator.borrow().screen().contents(), "text 0");
}

#[test]
fn the_grid_sits_on_the_attachs_pane_while_the_focus_stays_elsewhere() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let first = interactive_grid(&h);
    let upper = mirror_grid(&h, TITLES[1]);

    tap(&mut h.root, &mut h.state, low_in(upper));
    h.expect_verb("focus_pane");
    push(&mut h, &controller, vec![layout_event(2, IDS[0], &[])]);
    h.settle();

    let attached = interactive_grid(&h);
    assert!((attached.x0 - upper.x0).abs() < 0.5 && (attached.y0 - upper.y0).abs() < 0.5);
    let shown = node_labels(&h.root);
    assert!(!shown.iter().any(|label| label == "not shown"), "{shown:?}");
    let old = mirror_grid(&h, TITLES[0]);
    assert!(
        (old.x0 - first.x0).abs() < 0.5,
        "pane one keeps its picture"
    );

    push(&mut h, &controller, vec![reset_event(IDS[0], (50, 40))]);
    h.settle();
    let old = mirror_grid(&h, TITLES[0]);
    assert!((old.x0 - first.x0).abs() < 0.5 && (old.y0 - first.y0).abs() < 0.5);

    push(
        &mut h,
        &controller,
        vec![layout_event(3, IDS[0], &[IDS[2]])],
    );
    h.settle();
    let not_shown = node_labels(&h.root)
        .iter()
        .filter(|label| *label == "not shown")
        .count();
    assert_eq!(not_shown, 1, "only the capped pane");
}

/// herdr and rex menus carry no zoom row, so the menu verb is a split and the zoom tool follows.
#[test]
fn a_menu_verb_on_the_focused_mirror_moves_the_attach_there_before_the_zoom() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let upper = mirror_grid(&h, TITLES[1]);
    tap(&mut h.root, &mut h.state, low_in(upper));
    h.expect_verb("focus_pane");
    push(
        &mut h,
        &controller,
        vec![layout_event(2, IDS[0], &[]), reset_event(IDS[0], (50, 40))],
    );
    // The multiplexer's focus stayed on the first pane.
    seed_three(&controller, 0, [None, None, None]);
    at_size(&mut h, || true);
    h.settle();
    let at = mirror_grid(&h, TITLES[0]).center();
    clear_verb_log_for_tests();

    h.long_press_at_size(at);
    h.settle();
    h.pump_until("the menu", |h| h.menu_row("split right").is_some());
    assert!(h.menu_row("zoom pane").is_none());
    // The header, then split right.
    h.state.overlays.pop_with_result(PopResult::of(1_usize));
    h.settle();
    h.pump_until("the re-point", |h| h.logged("focus_pane"));
    // As the pump would, before the split's own answer lands.
    tick_mirrors(&mut h, &controller);
    h.expect_verb("split_pane");
    assert_eq!(focus_verbs().len(), 1, "{:?}", focus_verbs());
    assert!(
        focus_verbs()[0].ends_with(&IDS[0].to_string()),
        "{:?}",
        focus_verbs()
    );

    push(&mut h, &controller, vec![reset_event(IDS[1], (50, 20))]);
    with_pane_streams();
    h.settle();
    h.choose_action("Zoom");
    at_size(&mut h, || true);
    let shown = grids(&h);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(!shown[0].0, "{shown:?}");
    let attached: Vec<u32> = controller
        .pane_mirrors
        .get_untracked()
        .panes
        .iter()
        .filter(|pane| pane.attached)
        .map(|pane| pane.pane_id)
        .collect();
    assert_eq!(attached, [IDS[0]]);
}

#[test]
fn output_in_one_mirror_reshapes_that_tile_only() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let shapes = || [TITLES[1], TITLES[2]].map(debug_mirror_shapes);
    let [upper, lower] = shapes();
    assert!(upper > 0 && lower > 0);

    push(
        &mut h,
        &controller,
        vec![PaneStreamEvent::Render {
            pane_id: IDS[1],
            bytes: b" more".to_vec(),
            reset: false,
            revision: 1,
            seed: None,
        }],
    );
    h.settle();

    assert_eq!(shapes(), [upper + 1, lower]);
}

#[test]
fn a_long_press_on_a_mirror_opens_its_menu_without_paste() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _controller) = mirrored();
    let at = low_in(mirror_grid(&h, TITLES[1]));
    clear_verb_log_for_tests();

    h.long_press_at_size(at);
    h.settle();
    h.pump_until("the menu", |h| h.menu_row("close pane").is_some());
    assert!(h.menu_row("paste").is_none() && h.menu_row("copy").is_none());
    h.quiet();
    assert_eq!(focus_verbs(), Vec::<String>::new(), "a hold is not a tap");
}

#[test]
fn rotating_shares_the_new_stage_out_in_the_chosen_type() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let landscape = half_stage(&h);
    let cell = geometry();

    h.size = Size::new(TABLET.height, TABLET.width);
    reprovide_metrics(metrics(h.size, plain()));
    h.settle();
    at_size(&mut h, || true);

    assert_eq!(grids(&h).len(), 3);
    let portrait = half_stage(&h);
    assert!(
        portrait.0 < landscape.0 && portrait.1 > landscape.1,
        "{portrait:?} {landscape:?}"
    );
    let left = left_cells(portrait);
    at_size(&mut h, || controller.grid_size() == Some(left));
    assert_eq!(geometry().font_size, cell.font_size);
}

#[test]
fn with_the_preference_off_the_stage_keeps_its_single_grid() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let live = workbench_prefs_handle();
    live.publish(WorkbenchPrefs {
        show_all_panes: false,
        ..live.get_untracked()
    });
    tick_mirrors(&mut h, &controller);
    h.settle();

    assert_eq!(grids(&h).len(), 1);
    let probe = debug_live_probe().expect("live");
    assert!(
        probe.emulator.borrow().size().0 > 50,
        "the grid has the stage back"
    );
}

#[test]
fn mirrors_coming_back_resize_the_attached_grid_again() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let probe = debug_live_probe().expect("live");
    let feed = probe.feed.clone().expect("a demo replay");
    let half = half_stage(&h);
    let left = left_cells(half);
    at_size(&mut h, || controller.grid_size() == Some(left));

    let prefs = workbench_prefs_handle();
    for show_all_panes in [false, true] {
        prefs.publish(WorkbenchPrefs {
            show_all_panes,
            ..prefs.get_untracked()
        });
        tick_mirrors(&mut h, &controller);
    }
    push(&mut h, &controller, vec![layout_event(1, IDS[0], &[])]);

    at_size(&mut h, || controller.grid_size() == Some(left));
    assert_eq!(feed.borrow().last_resize(), Some(left));
}

fn with_pane_streams() {
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.capabilities.insert(CAP_PANE_STREAMS.to_string());
        }
    });
}

/// The attached pane two columns of the area wide: under ten cells of any tablet's stage.
fn sliver_event(revision: u64) -> PaneStreamEvent {
    let PaneStreamEvent::Layout(mut layout) = layout_event(revision, IDS[0], &[]) else {
        unreachable!("a layout");
    };
    let rects = [(0, 0, 2, 40), (2, 0, 98, 20), (2, 20, 98, 20)];
    for (pane, (x, y, cols, rows)) in layout.panes.iter_mut().zip(rects) {
        pane.rect = CellRect { x, y, cols, rows };
    }
    PaneStreamEvent::Layout(layout)
}

fn watches() -> (usize, usize) {
    let feed = mock_pane_stream_feed_for_tests();
    (feed.watches().len(), feed.open_streams())
}

fn set_fullscreen_pane(controller: &TerminalController, on: bool) {
    let mut tabs = controller.tabs.get_untracked();
    let tab = tabs.iter_mut().find(|tab| tab.active).expect("a tab");
    tab.fullscreen_active = on;
    controller.tabs.set(tabs);
}

#[test]
fn a_share_too_small_shows_the_attached_pane_over_the_whole_stage_and_returns_without_a_reattach() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let probe = debug_live_probe().expect("live");
    let feed = probe.feed.clone().expect("a demo replay");
    let attached = interactive_grid(&h);
    let half = half_stage(&h);
    let left = left_cells(half);
    at_size(&mut h, || controller.grid_size() == Some(left));
    let before = watches();

    push(&mut h, &controller, vec![sliver_event(2)]);
    at_size(&mut h, || {
        controller
            .grid_size()
            .is_some_and(|(cols, _)| cols > left.0)
    });
    assert_eq!(grids(&h).len(), 1, "{:?}", grids(&h));
    let alone = interactive_grid(&h);
    // The stage's own corner.
    assert!(alone.x0 <= attached.x0 + 0.5 && alone.y0 <= attached.y0 + 0.5);
    assert!(alone.width() > attached.width() * 1.5, "{alone:?}");
    assert_eq!(feed.borrow().last_resize(), controller.grid_size());

    push(&mut h, &controller, vec![layout_event(3, IDS[0], &[])]);
    at_size(&mut h, || controller.grid_size() == Some(left));
    assert_eq!(grids(&h).len(), 3);
    assert_eq!(watches(), before, "the watch ran on");
    let after = debug_live_probe().expect("live");
    assert!(std::rc::Rc::ptr_eq(&probe.emulator, &after.emulator));
    assert!(std::rc::Rc::ptr_eq(
        &feed,
        &after.feed.expect("a demo replay")
    ));
}

#[test]
fn the_soft_keyboard_refits_the_layout_and_never_covers_a_mirror() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let before = watches();
    let keyboard = |h: &mut Harness, inset: f64| {
        let insets = ime_bottom_inset(inset);
        h.root.set_insets(insets);
        reprovide_metrics(metrics(h.size, insets));
        frust::provide_context(insets);
        h.settle();
        at_size(h, || true);
    };
    let lower = mirror_grid(&h, TITLES[2]);
    let half = half_stage(&h);
    let left = left_cells(half);

    keyboard(&mut h, 120.0);
    assert_eq!(grids(&h).len(), 3, "{:?}", grids(&h));
    let refit = mirror_grid(&h, TITLES[2]);
    assert!(
        refit.y1 < lower.y1 && refit.y1 <= TABLET.height - 120.0,
        "{refit:?}"
    );

    keyboard(&mut h, 660.0);
    assert_eq!(
        grids(&h).len(),
        1,
        "no room for the layout: {:?}",
        grids(&h)
    );
    assert!(interactive_grid(&h).y1 <= TABLET.height - 660.0);

    keyboard(&mut h, 0.0);
    at_size(&mut h, || controller.grid_size() == Some(left));
    assert_eq!(grids(&h).len(), 3);
    assert_eq!(watches(), before);
}

#[test]
fn a_fullscreen_pane_shows_alone_while_the_watch_runs_on() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let before = watches();

    set_fullscreen_pane(&controller, true);
    h.settle();
    at_size(&mut h, || true);
    assert_eq!(grids(&h).len(), 1, "{:?}", grids(&h));
    assert_eq!(watches(), before);

    set_fullscreen_pane(&controller, false);
    h.settle();
    at_size(&mut h, || true);
    assert_eq!(grids(&h).len(), 3);
}

#[test]
fn the_zoom_tool_zooms_a_mirrored_tab_on_this_screen_only() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _controller) = mirrored();
    with_pane_streams();
    h.settle();
    let before = watches();
    clear_verb_log_for_tests();

    h.choose_action("Zoom");
    at_size(&mut h, || true);
    assert_eq!(grids(&h).len(), 1, "{:?}", grids(&h));

    h.choose_action("Zoom");
    at_size(&mut h, || true);
    assert_eq!(grids(&h).len(), 3, "{:?}", grids(&h));
    assert_eq!(watches(), before);
    assert_eq!(verb_log_for_tests(), Vec::<String>::new(), "nothing sent");
}

#[test]
fn immersive_keeps_the_mirrors() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _controller) = mirrored();
    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.settle();
    at_size(&mut h, || true);
    assert!(!h.shown("RW"), "immersive");
    assert_eq!(grids(&h).len(), 3);
    run_terminal_command(TerminalCommand::ToggleImmersive);
}

#[test]
fn the_status_line_counts_mirrored_panes_only_with_pane_streams() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _controller) = mirrored();
    let counted = |h: &Harness| text_shown(h, "3 panes");
    assert!(!counted(&h), "the server has no pane streams");

    with_pane_streams();
    h.settle();
    assert!(counted(&h), "{:?}", node_labels(&h.root));
}

#[test]
fn the_show_all_panes_command_stops_the_watch_and_starts_it_again() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, controller) = mirrored();
    let toggle = |h: &mut Harness, on: bool| {
        h.root.event(&mut h.state, &chord("k"));
        h.pump_until("the palette", |h| {
            WorkbenchUi::ensure().palette_open.get_untracked() && h.shown("actions")
        });
        h.settle();
        for c in "show all".chars() {
            h.root.event(&mut h.state, &typed(c));
            h.settle();
        }
        h.root.event(&mut h.state, &pressed(NamedKey::Enter));
        h.settle();
        h.pump_until("the preference", |_| {
            workbench_prefs_handle().get_untracked().show_all_panes == on
        });
    };

    toggle(&mut h, false);
    tick_mirrors(&mut h, &controller);
    assert_eq!(watches().1, 0, "the watch stopped");
    assert_eq!(grids(&h).len(), 1);

    toggle(&mut h, true);
    tick_mirrors(&mut h, &controller);
    assert_eq!(watches().1, 1);
}

fn typed(c: char) -> InputEvent {
    pressed_key(Key::Character(c.to_string()))
}

fn pressed(key: NamedKey) -> InputEvent {
    pressed_key(Key::Named(key))
}

fn pressed_key(key: Key) -> InputEvent {
    InputEvent::Key(KeyEvent {
        key,
        modifiers: Modifiers::default(),
        repeat: false,
    })
}

#[test]
fn a_tab_chip_switches_to_its_own_tab_when_tab_numbers_are_not_positions() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached_to("rex:dev", TABLET, plain());
    let controller = go_live(&mut h);
    // herdr numbers its tabs across spaces: the second tab shown may carry number 3.
    let mut tabs = controller.tabs.get_untracked();
    for (at, tab) in tabs.iter_mut().enumerate() {
        tab.index = at as u32 + 2;
    }
    let at = tabs
        .iter()
        .position(|tab| !tab.active)
        .expect("another tab");
    let target = tabs[at].clone();
    controller.tabs.set(tabs);
    h.settle();
    clear_verb_log_for_tests();

    h.tap_label(&format!("{} {}", at + 1, target.label));
    h.pump_until("the switch", |_| {
        controller.active_tab.get_untracked() == target.key
    });
    assert_eq!(
        verb_log_for_tests(),
        vec![format!("go_to_tab:{}", target.tab_id)],
        "the chip's own tab, not the one at its number's position"
    );
}
