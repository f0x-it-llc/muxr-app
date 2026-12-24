//! The session inspector, mounted through the whole app at tablet size with the workbench on: Cmd+I
//! docks it over the stage without touching a live terminal's grid, its layout grid focuses panes,
//! its footer reuses the existing dialogs, and it folds into the phone's info sheet.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers};
use frust::{AnyView, Component, GetUntracked, PopResult, Set, Update};
use frust_core::{RenderRoot, WindowInsets, WindowMetrics};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::Size;

use muxr::connection::{
    CAP_SESSION_CLIENTS, ConnectTarget, TrustMode, expect_connection_controller,
};
use muxr::features::sessions::data::repositories::mock_sessions_repository::{
    SEEDED_HERDR_ID, SEEDED_TMUX_ID,
};
use muxr::features::sessions::di::expect_mock_sessions_repository;
use muxr::features::sessions::domain::entities::SessionClient;
use muxr::features::terminal::di::TerminalCommand;
use muxr::features::terminal::presentation::pages::{
    debug_controller, debug_live_probe, run_terminal_command,
};
use muxr::routes::app_nav;
use muxr::workbench::inspector::{
    CLOSE_LABEL, DETACH_LABEL, INSPECTOR_LABEL, KILL_LABEL, RENAME_LABEL,
};
use muxr::workbench::shell::WorkbenchUi;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, SETTLE_MS, frame_at_sized, metrics_at, ms, node_centers_by_label, node_labels,
    node_values, reprovide_metrics, serial, set_workbench, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
/// A tablet whose width is under the full band: the rail and the inspector collapse.
const NARROW_TABLET: Size = Size::new(700.0, 900.0);
const PHONE: Size = Size::new(390.0, 844.0);
const DEADLINE: Duration = Duration::from_secs(5);
const TERMINAL_AT: &str = "/terminal?session=zellij:dev&tab=2&pane=31";
const OPS_ACTIONS: &str = "ops actions";
const INFO: &str = "Info";
const PHONE_SHEET_ONLY: &str = "LAYOUT";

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
        set_workbench(true);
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

    fn resize(&mut self, size: Size) {
        self.size = size;
        reprovide_metrics(WindowMetrics::new(size, 1.0, WindowInsets::default()));
        self.settle();
        self.pump_for(Duration::from_millis(150));
    }

    /// Cmd+I (Ctrl+I off Apple platforms).
    fn chord_inspector(&mut self) {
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

    /// The navigator's Info on a session row.
    fn info_on(&mut self, actions: &str) {
        self.tap_label(actions);
        self.wait_for(INFO);
        // A menu item has no bounds of its own to tap, so its choice is made as its page pops.
        self.state.overlays.pop_with_result(PopResult::of(0usize));
        self.pump_until("the inspector", |_| open());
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
    WorkbenchUi::ensure().inspector_open.get_untracked()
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
fn cmd_i_docks_the_panel_over_the_stage_and_the_terminal_is_never_resized() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    let before = h.resizes_over(5).pop().flatten().expect("a first resize");
    assert!(!h.shown(INSPECTOR_LABEL));

    h.chord_inspector();
    assert!(open());
    assert!(h.shown(INSPECTOR_LABEL), "{:?}", node_labels(&h.root));
    assert!(h.shown("layout \u{b7} 4 tabs, 9 panes"));
    assert!(h.shown("Pane btop"), "{:?}", node_labels(&h.root));
    for seen in h.resizes_over(40) {
        assert_eq!(seen, Some(before), "the grid kept its size under the panel");
    }

    h.chord_inspector();
    assert!(!open());
    assert!(!h.shown(INSPECTOR_LABEL));
    for seen in h.resizes_over(40) {
        assert_eq!(seen, Some(before), "and closing it gave nothing back");
    }
}

#[test]
fn the_panel_adds_the_focused_tabs_grid_and_no_tab_or_pane_rows() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    // A row would add a node titled after its tab or pane; a tile adds only its "Pane ..." one.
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

    h.chord_inspector();

    let after: Vec<usize> = titles.iter().map(|title| h.count(title)).collect();
    assert_eq!(after, before, "no tab rows and no pane rows");
    for tile in ["Pane btop", "Pane ed@workbench:~"] {
        assert_eq!(h.count(tile), 1, "{tile}: {:?}", node_labels(&h.root));
    }
    assert!(!h.shown("Pane hx"), "only the focused tab is drawn");
}

#[test]
fn a_grid_cell_focuses_its_pane_in_the_attached_terminal() {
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
    h.chord_inspector();

    h.tap_label("Pane ed@workbench:~");

    assert_eq!(shown_tab(), Some(1), "the pane's tab came to the front");
    assert_eq!(
        app_nav().param("pane").as_deref(),
        Some("31"),
        "no new attach"
    );
    assert!(open(), "the panel stays");
}

#[test]
fn a_grid_cell_of_another_session_attaches_at_that_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ACTIONS);

    h.tap_label("Pane ed@ops:~");

    assert_eq!(app_nav().param("session").as_deref(), Some(SEEDED_TMUX_ID));
    assert_eq!(app_nav().param("tab").as_deref(), Some("0"));
    assert_eq!(app_nav().param("pane").as_deref(), Some("1"));
}

#[test]
fn the_focused_panes_cell_leaves_the_attach_as_it_is() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.chord_inspector();

    h.tap_label("Pane btop");

    assert_eq!(app_nav().param("session").as_deref(), Some("zellij:dev"));
    assert_eq!(app_nav().param("pane").as_deref(), Some("31"));
    assert!(open());
    assert!(h.shown("Pane btop"));
}

#[test]
fn the_navigator_rows_info_opens_the_inspector_on_that_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    assert!(!h.shown("Pane htop"), "ops's grid is not shown yet");

    h.info_on(OPS_ACTIONS);

    assert!(open());
    assert!(h.shown(INSPECTOR_LABEL));
    assert!(h.shown("layout \u{b7} 2 tabs, 3 panes"));
    assert!(h.shown("Pane htop"), "ops's own grid");
    assert!(!h.shown("monitor"), "with no tab rows");
    assert!(!h.shown(DETACH_LABEL), "ops is not the attached session");
}

#[test]
fn agent_rows_show_by_label_for_a_session_that_reports_them() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);

    // The herdr row's trailing agent pills push its menu button to the column's clipped edge, so
    // the choice Info makes is made directly; the menu itself is covered by the ops rows.
    let ui = WorkbenchUi::ensure();
    ui.inspected.set(Some(SEEDED_HERDR_ID.to_string()));
    ui.inspector_open.set(true);
    h.pump_for(Duration::from_millis(200));

    h.wait_for("agents \u{b7} 4");
    h.wait_for("reviewer");
    for agent in ["reviewer", "planner", "scout", "notes"] {
        assert!(h.shown(agent), "{agent}: {:?}", node_labels(&h.root));
    }
    assert!(!h.shown(RENAME_LABEL), "herdr cannot be renamed");
    assert!(!h.shown(KILL_LABEL), "or killed");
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

    h.info_on(OPS_ACTIONS);
    assert!(h.shown("clients \u{b7} 1"), "the count the poll carries");
    h.pump_for(Duration::from_millis(300));
    assert!(!h.shown("this device"), "no rows without the capability");

    allow_client_lists();
    h.pump_until("the client rows", |h| h.shown("this device"));
    assert!(h.shown("client 2"), "the later attach is the second client");
}

#[test]
fn kill_opens_the_confirm_and_confirming_kills_the_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ACTIONS);
    assert!(h.shown(RENAME_LABEL));

    h.tap_label(KILL_LABEL);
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
fn read_only_hides_rename_and_kill() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.info_on(OPS_ACTIONS);
    assert!(h.shown(KILL_LABEL));

    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    h.settle();
    h.pump_for(Duration::from_millis(100));

    assert!(h.shown(INSPECTOR_LABEL));
    assert!(!h.shown(RENAME_LABEL));
    assert!(!h.shown(KILL_LABEL));
}

#[test]
fn detach_shows_for_the_attached_session_only() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);

    h.chord_inspector();
    assert!(h.shown(DETACH_LABEL), "the attached session");

    h.info_on(OPS_ACTIONS);
    assert!(!h.shown(DETACH_LABEL), "another session");
}

#[test]
fn immersive_closes_the_panel() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.chord_inspector();
    assert!(h.shown(INSPECTOR_LABEL));

    run_terminal_command(TerminalCommand::ToggleImmersive);
    h.settle();
    h.pump_for(Duration::from_millis(200));

    assert!(!h.shown(INSPECTOR_LABEL));
    assert!(!open(), "and it stays closed on the way out");
}

#[test]
fn the_collapsed_band_opens_the_panel_as_a_side_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(NARROW_TABLET);

    h.chord_inspector();

    h.wait_for(INSPECTOR_LABEL);
    assert!(h.shown("Pane btop"), "the sheet carries the same grid");
    assert!(
        !h.shown(CLOSE_LABEL),
        "not the docked panel's own close button"
    );
}

#[test]
fn shrinking_to_a_phone_with_the_panel_open_opens_the_info_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_terminal(TABLET);
    h.chord_inspector();
    assert!(open());

    h.resize(PHONE);

    assert!(!open());
    h.pump_until(PHONE_SHEET_ONLY, |h| {
        node_values(&h.root).iter().any(|v| v == PHONE_SHEET_ONLY)
    });
}
