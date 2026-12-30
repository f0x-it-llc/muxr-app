//! The session-info popover, mounted through the whole app at tablet size:
//! each entry point opens it beside what asked, its pane map focuses or attaches, its rows run the
//! existing dialogs, and a window-class change hands it to the phone's info sheet.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers};
use frust::{AnyView, Component, GetUntracked, PopResult, Update};
use frust_core::{PointerButton, PointerPhase, RenderRoot, WindowInsets, WindowMetrics};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{
    CAP_SESSION_CLIENTS, ConnectTarget, TrustMode, expect_connection_controller,
};
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_TMUX_ID;
use muxr::features::sessions::di::expect_mock_sessions_repository;
use muxr::features::sessions::domain::entities::SessionClient;
use muxr::features::terminal::di::TerminalCommand;
use muxr::features::terminal::presentation::pages::{
    debug_controller, debug_live_probe, run_terminal_command,
};
use muxr::routes::app_nav;
use muxr::workbench::session_info::{
    CLIENTS_HEADING, KILL_LABEL, LAYOUT_HEADING, RENAME_LABEL, SESSION_INFO_LABEL,
};
use muxr::workbench::shell::WorkbenchUi;
use muxr::workbench::stage::tab_bar::{ACTIONS_LABEL, MENU_CLIENTS};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, SETTLE_MS, frame_at_sized, metrics_at, ms, node_centers_by_label, node_labels,
    node_values, pointer, reprovide_metrics, serial, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
/// A tablet whose width is under the full band.
const NARROW_TABLET: Size = Size::new(700.0, 900.0);
const PHONE: Size = Size::new(390.0, 844.0);
const DEADLINE: Duration = Duration::from_secs(5);
const TERMINAL_AT: &str = "/terminal?session=zellij:dev&tab=2&pane=31";
const OPS_ROW: &str = "ops";
const SIDEBAR_EDGE: f64 = 248.0;

fn mock_target() -> ConnectTarget {
    ConnectTarget {
        host: "mock.example".to_string(),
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

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    size: Size,
    clock: f64,
}

impl Harness {
    fn new(size: Size) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state: MuxrApp.init(),
            tcx: TextContext::new(),
            size,
            clock: 16.0,
        };
        reprovide_metrics(metrics_at(size.width, size.height));
        h.frame();
        expect_connection_controller().connect(mock_target());
        h.pump_until("the connection", |_| {
            expect_connection_controller()
                .server_info
                .get_untracked()
                .is_some()
        });
        h.push("/sessions");
        h.pump_for(Duration::from_millis(300));
        h
    }

    /// With the terminal live, as a stage showing a session.
    fn on_terminal(size: Size) -> Self {
        let mut h = Harness::new(size);
        h.push(TERMINAL_AT);
        h.pump_until("the terminal to load", |_| {
            debug_controller().is_some_and(|c| c.loaded.get_untracked())
        });
        debug_controller().expect("a terminal").enter_live();
        h.pump_until("the live session", |_| debug_live_probe().is_some());
        h.pump_for(Duration::from_millis(300));
        h
    }

    fn frame(&mut self) -> RecScene {
        self.clock += 16.0;
        self.frame_now()
    }

    fn frame_now(&mut self) -> RecScene {
        frame_at_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.size,
            ms(self.clock),
        )
    }

    fn settle(&mut self) {
        for _ in 0..3 {
            self.clock += SETTLE_MS;
            self.frame_now();
        }
        self.frame_now();
    }

    fn push(&mut self, location: &str) {
        app_nav().push(location);
        self.settle();
    }

    fn pump(&mut self) {
        let runtime = ReactiveRuntime::get().expect("setup() initialises the runtime");
        runtime.pump_local();
        std::thread::sleep(Duration::from_millis(1));
        self.frame();
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump();
        }
    }

    fn pump_for(&mut self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            self.pump();
        }
    }

    fn shown(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|l| l == label)
    }

    /// The figure of a stat tile, which reads as one value: its name, then its figure.
    fn stat(&self, stat: &str) -> Option<String> {
        let lead = format!("{stat}, ");
        node_values(&self.root)
            .iter()
            .find_map(|v| v.strip_prefix(&lead).map(str::to_owned))
    }

    fn count(&self, label: &str) -> usize {
        node_labels(&self.root)
            .iter()
            .filter(|l| *l == label)
            .count()
    }

    fn wait_for(&mut self, label: &str) {
        self.pump_until(label, |h| h.shown(label));
    }

    fn tap_label(&mut self, label: &str) {
        let at = *node_centers_by_label(&self.root, label)
            .first()
            .unwrap_or_else(|| panic!("nothing labelled {label:?}: {:?}", node_labels(&self.root)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }

    fn center(&self, label: &str) -> Point {
        *node_centers_by_label(&self.root, label)
            .first()
            .unwrap_or_else(|| panic!("nothing labelled {label:?}: {:?}", node_labels(&self.root)))
    }

    fn reads(&self, text: &str) -> bool {
        self.shown(text) || node_values(&self.root).iter().any(|v| v == text)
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

    /// The popover leaves over a few painted frames.
    fn wait_gone(&mut self) {
        self.pump_until("the popover to leave", |h| !h.shown(SESSION_INFO_LABEL));
    }

    fn resize(&mut self, size: Size) {
        self.size = size;
        reprovide_metrics(WindowMetrics::new(size, 1.0, WindowInsets::default()));
        self.settle();
        self.pump_for(Duration::from_millis(150));
    }

    /// Cmd+I (Ctrl+I off Apple platforms).
    fn chord_info(&mut self) {
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        self.root.event(
            &mut self.state,
            &InputEvent::Key(KeyEvent {
                key: Key::Character("i".to_string()),
                modifiers: Modifiers {
                    ctrl: !apple,
                    meta: apple,
                    ..Modifiers::default()
                },
                repeat: false,
            }),
        );
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }

    /// A secondary click on a sidebar session row, which opens that session's info.
    fn info_on(&mut self, row: &str) {
        let at = *node_centers_by_label(&self.root, row)
            .first()
            .unwrap_or_else(|| panic!("no row {row:?}: {:?}", node_labels(&self.root)));
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            let mut event = pointer(phase, at);
            if let InputEvent::Pointer(click) = &mut event {
                click.button = PointerButton::Secondary;
            }
            self.root.event(&mut self.state, &event);
        }
        self.settle();
        self.pump_for(Duration::from_millis(100));
        self.wait_for(SESSION_INFO_LABEL);
    }

    /// Frames on a running clock, the last resize the terminal's feed saw after each.
    fn resizes_over(&mut self, frames: usize) -> Vec<Option<(u16, u16)>> {
        let mut seen = Vec::new();
        for _ in 0..frames {
            self.pump();
            let feed = debug_live_probe().and_then(|probe| probe.feed);
            seen.push(feed.and_then(|feed| feed.borrow().last_resize()));
        }
        seen
    }
}

fn open() -> bool {
    WorkbenchUi::ensure().session_info.get_untracked().is_some()
}

fn allow_client_lists() {
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.capabilities.insert(CAP_SESSION_CLIENTS.to_string());
        }
    });
}

fn client(is_caller: bool, read_only: bool, attached: u64) -> SessionClient {
    SessionClient {
        cols: 120,
        rows: 40,
        read_only,
        is_caller,
        attached_unix_s: attached,
    }
}

#[test]
fn cmd_i_opens_the_popover_over_the_stage_and_the_terminal_is_never_resized() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    let before = h.resizes_over(5).pop().flatten().expect("a first resize");
    assert!(!h.shown(SESSION_INFO_LABEL));

    h.chord_info();
    assert!(open());
    h.wait_for(SESSION_INFO_LABEL);
    assert!(h.reads(LAYOUT_HEADING), "{:?}", node_labels(&h.root));
    assert!(h.shown("Pane btop"), "{:?}", node_labels(&h.root));
    for seen in h.resizes_over(40) {
        assert_eq!(
            seen,
            Some(before),
            "the grid kept its size under the popover"
        );
    }
    let at = h.center(SESSION_INFO_LABEL);
    assert!(
        at.x > TABLET.width / 2.0,
        "under the bar's trailing end: {at:?}"
    );

    h.chord_info();
    assert!(!open(), "the chord closes it again");
    h.wait_gone();
    for seen in h.resizes_over(40) {
        assert_eq!(seen, Some(before), "and closing it gave nothing back");
    }
}

#[test]
fn the_stats_count_tabs_panes_clients_and_agents() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);

    h.info_on("herdr");

    for stat in ["tabs", "panes", "clients", "agents"] {
        assert!(h.stat(stat).is_some(), "{stat}: {:?}", node_values(&h.root));
    }
    assert_eq!(
        h.stat("agents").as_deref(),
        Some("4"),
        "herdr reports four agents"
    );
    assert!(h.stat("panes").is_some_and(|d| d.parse::<u32>().is_ok()));
    assert!(!h.shown(RENAME_LABEL), "herdr cannot be renamed");
    assert!(!h.shown(KILL_LABEL), "and refuses a kill");
}

#[test]
fn the_popover_draws_the_focused_tabs_grid_and_no_tab_or_pane_rows() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    let titles = [
        "main",
        "build",
        "edit",
        "logs",
        "hx",
        "journalctl",
        "btop",
        "ed@workbench:~",
    ];
    let before: Vec<usize> = titles.iter().map(|title| h.count(title)).collect();

    h.chord_info();
    h.wait_for(SESSION_INFO_LABEL);

    let after: Vec<usize> = titles.iter().map(|title| h.count(title)).collect();
    assert_eq!(after, before, "no tab rows and no pane rows");
    for tile in ["Pane btop", "Pane ed@workbench:~"] {
        assert_eq!(h.count(tile), 1, "{tile}: {:?}", node_labels(&h.root));
    }
    assert!(!h.shown("Pane hx"), "only the focused tab is drawn");
}

#[test]
fn a_grid_cell_focuses_its_pane_in_the_attached_terminal_and_closes() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    let controller = debug_controller().expect("a terminal");
    let shown_tab = || {
        let active = controller.active_tab.get_untracked();
        let tabs = controller.tabs.get_untracked();
        tabs.iter()
            .find(|tab| tab.key == active)
            .map(|tab| tab.index)
    };
    assert_eq!(shown_tab(), Some(3), "attached at the third tab");
    h.chord_info();
    h.wait_for(SESSION_INFO_LABEL);

    h.tap_label("Pane ed@workbench:~");

    assert_eq!(shown_tab(), Some(1), "the pane's tab came to the front");
    assert_eq!(
        app_nav().param("pane").as_deref(),
        Some("31"),
        "no new attach"
    );
    assert!(!open());
    h.wait_gone();
}

#[test]
fn a_grid_cell_of_another_session_attaches_at_that_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ROW);

    h.tap_label("Pane ed@ops:~");

    assert_eq!(app_nav().param("session").as_deref(), Some(SEEDED_TMUX_ID));
    assert_eq!(app_nav().param("tab").as_deref(), Some("0"));
    assert_eq!(app_nav().param("pane").as_deref(), Some("1"));
    assert!(!open());
}

#[test]
fn the_focused_panes_cell_leaves_the_attach_as_it_is() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.chord_info();
    h.wait_for(SESSION_INFO_LABEL);

    h.tap_label("Pane btop");

    assert_eq!(app_nav().param("session").as_deref(), Some("zellij:dev"));
    assert_eq!(app_nav().param("pane").as_deref(), Some("31"));
    h.wait_gone();
}

#[test]
fn a_sidebar_rows_info_opens_beside_the_row_on_that_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    assert!(!h.shown("Pane htop"), "ops's grid is not shown yet");
    let row = h.center(OPS_ROW);

    h.info_on(OPS_ROW);

    assert!(h.shown("Pane htop"), "ops's own grid");
    assert!(!h.shown("monitor"), "with no tab rows");
    let at = h.center(SESSION_INFO_LABEL);
    assert!(at.x > SIDEBAR_EDGE && at.x < TABLET.width / 2.0, "{at:?}");
    assert!(at.y >= row.y - 30.0, "{at:?} against the row at {row:?}");
}

#[test]
fn the_menus_clients_entry_opens_below_the_menu_button_for_the_attached_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    let button = h.center(ACTIONS_LABEL);

    h.tap_label(ACTIONS_LABEL);
    h.pump_until("the menu", |h| h.menu_row(MENU_CLIENTS).is_some());
    // The menu answers with the row's position: its header, then Clients.
    h.state.overlays.pop_with_result(PopResult::of(1usize));
    h.settle();
    h.pump_for(Duration::from_millis(100));
    h.wait_for(SESSION_INFO_LABEL);

    assert!(h.shown("Pane btop"), "the attached session");
    let at = h.center(SESSION_INFO_LABEL);
    assert!(at.y > button.y && at.x > TABLET.width / 2.0, "{at:?}");
}

#[test]
fn an_outside_tap_closes_the_popover() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ROW);

    tap(&mut h.root, &mut h.state, Point::new(900.0, 700.0));
    h.settle();

    h.wait_gone();
    assert!(!open());
}

#[test]
fn clients_list_with_the_capability_and_count_alone_without() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    expect_mock_sessions_repository().seed_clients_for_tests(
        SEEDED_TMUX_ID,
        vec![client(false, true, 200), client(true, false, 100)],
    );

    h.info_on(OPS_ROW);
    assert!(h.stat("clients").is_some(), "the count the poll carries");
    h.pump_for(Duration::from_millis(300));
    assert!(!h.reads(CLIENTS_HEADING), "no list without the capability");
    assert!(!h.shown("this device"));

    allow_client_lists();
    h.pump_until("the client rows", |h| h.shown("this device"));
    assert!(h.reads(CLIENTS_HEADING));
    assert!(h.shown("client 2"), "the later attach is the second client");
}

#[test]
fn kill_closes_the_popover_opens_one_confirm_and_confirming_kills() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ROW);
    assert!(h.shown(RENAME_LABEL));
    let at = h.center(KILL_LABEL);

    let rest = h.state.overlays.depth();
    tap(&mut h.root, &mut h.state, at);
    tap(&mut h.root, &mut h.state, at);
    h.settle();
    h.wait_gone();

    assert_eq!(h.state.overlays.depth(), rest + 1, "one confirm");
    assert!(h.shown("Kill session?"), "{:?}", node_labels(&h.root));
    h.tap_label("Kill");
    h.pump_until("the session to go", |_| {
        !expect_mock_sessions_repository()
            .snapshot()
            .iter()
            .any(|session| session.id == SEEDED_TMUX_ID)
    });
}

#[test]
fn rename_closes_the_popover_and_opens_the_rename_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ROW);
    let rest = h.state.overlays.depth();

    h.tap_label(RENAME_LABEL);
    h.wait_gone();

    assert_eq!(h.state.overlays.depth(), rest + 1);
    assert!(
        node_labels(&h.root).iter().any(|l| l.starts_with("Rename")),
        "{:?}",
        node_labels(&h.root)
    );
}

#[test]
fn read_only_hides_rename_and_kill() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ROW);
    assert!(h.shown(KILL_LABEL));

    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    h.settle();
    h.pump_for(Duration::from_millis(100));

    assert!(h.shown(SESSION_INFO_LABEL));
    assert!(!h.shown(RENAME_LABEL));
    assert!(!h.shown(KILL_LABEL));
}

#[test]
fn immersive_closes_the_popover() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.chord_info();
    h.wait_for(SESSION_INFO_LABEL);

    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.pump_for(Duration::from_millis(200));

    h.wait_gone();
    assert!(!open(), "and it stays closed on the way out");
}

#[test]
fn a_narrow_tablet_gets_the_same_popover() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(NARROW_TABLET);

    h.chord_info();

    h.wait_for(SESSION_INFO_LABEL);
    assert!(h.shown("Pane btop"));
}

#[test]
fn shrinking_to_a_phone_with_the_popover_open_opens_that_sessions_info_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    app_nav().go("/sessions");
    h.settle();
    h.info_on(OPS_ROW);

    h.resize(PHONE);

    assert!(!open());
    h.pump_until("the sheet", |h| h.reads("LAYOUT"));
    let values = node_values(&h.root);
    assert!(
        values.iter().any(|v| v == OPS_ROW) && values.iter().any(|v| v == "ed@ops:~"),
        "{values:?}"
    );
}
