//! The new-session dialog's multiplexer choice and the view-only attach, through the whole app at
//! tablet size over the mocks: the map header and server menu offer the choice, a group row keeps
//! its backend, and `attach view only` reaches the terminal as a watcher.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::authoring::Role;
use frust::{AnyView, Component, GetUntracked, PopResult, Set, Update};
use frust_core::RenderRoot;
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{
    CAP_ATTACH_VIEW_ONLY, ConnectTarget, ServerBackend, TrustMode, expect_connection_controller,
};
use muxr::features::connect::di::{expect_saved_servers, mock_credentials};
use muxr::features::connect::domain::entities::{SavedServer, epoch_millis};
use muxr::features::sessions::di::expect_mock_sessions_repository;
use muxr::features::sessions::domain::entities::SessionBackend;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::presentation::pages::{debug_controller, debug_live_probe};
use muxr::routes::app_nav;
use muxr::workbench::inspector::VIEW_ONLY_LABEL;
use muxr::workbench::shell::WorkbenchUi;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, SETTLE_MS, char_key, frame_at_sized, metrics_at, ms, node_center_by_role,
    node_centers_by_label, node_labels, node_values, reprovide_metrics, reveal_navigator, serial,
    set_workbench, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
const DEADLINE: Duration = Duration::from_secs(5);
const MAP_NEW: &str = "new session";
const MENU_NEW: &str = "New session\u{2026}";
const SERVER_MENU: &str = "mock.example server menu";
const PICK_SUBMIT: &str = "Create & attach";
const FIXED_NEW: &str = "New zellij session";
const OPS_ACTIONS: &str = "ops actions";
const BAR_ACTIONS: &str = "Session and pane actions";
/// The session header and its four rows, then the pane header, come first.
const SPLIT_RIGHT_ROW: usize = 6;
const MENU_VIEW_ONLY: &str = "Attach view only";
const BACKENDS: [&str; 4] = ["zellij", "herdr", "tmux", "rex"];

fn mock_target() -> ConnectTarget {
    ConnectTarget {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::System,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: zeroize::Zeroizing::new("t0ken".to_string()),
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
        let saved = expect_saved_servers();
        for seeded in saved.list().expect("mock store") {
            saved.remove(&seeded.endpoint()).expect("mock store");
        }
        saved
            .save(SavedServer {
                host: "mock.example".to_string(),
                port: 7777,
                trust_mode: TrustMode::System,
                label: "mock.example".to_string(),
                last_used_ms: epoch_millis(),
                read_only: false,
                has_credential: true,
                token_name: None,
                fingerprint: None,
            })
            .expect("mock store");
        mock_credentials()
            .expect("mock credentials")
            .seed_vault(&[("mock.example:7777", "t0ken")]);
        expect_connection_controller().connect(mock_target());
        h.pump_until("the connection", |_| {
            expect_connection_controller()
                .server_info
                .get_untracked()
                .is_some()
        });
        h.push("/sessions");
        h.pump_for(Duration::from_millis(300));
        h.reveal_navigator();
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

    /// The map shows the strip alone: the navigator comes out on the reveal request.
    fn reveal_navigator(&mut self) {
        reveal_navigator();
        self.pump_until("the navigator revealed", |_| {
            WorkbenchUi::ensure().rail_revealed.get_untracked()
        });
        self.settle();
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
            || node_values(&self.root).iter().any(|v| v == label)
    }

    fn wait_for(&mut self, label: &str) {
        self.pump_until(label, |h| h.shown(label));
    }

    fn tap_at(&mut self, at: Point) {
        tap(&mut self.root, &mut self.state, at);
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }

    fn tap_label(&mut self, label: &str) {
        let at = *node_centers_by_label(&self.root, label)
            .first()
            .unwrap_or_else(|| panic!("nothing labelled {label:?}: {:?}", node_labels(&self.root)));
        self.tap_at(at);
    }

    fn counts(&self) -> Vec<usize> {
        BACKENDS
            .iter()
            .map(|label| node_centers_by_label(&self.root, label).len())
            .collect()
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.root.event(&mut self.state, &char_key(&c.to_string()));
        }
        self.settle();
    }

    fn type_name(&mut self, name: &str) {
        let field = node_center_by_role(&self.root, Role::TextInput).expect("the name field");
        self.tap_at(field);
        self.type_text(name);
    }

    fn lands_on(&mut self, session: &str) {
        let session = session.to_string();
        self.pump_until("the terminal", move |_| {
            debug_controller().is_some_and(|c| c.session_id().as_deref() == Some(session.as_str()))
        });
        self.pump_for(Duration::from_millis(300));
    }

    fn serve_all_backends(&mut self) {
        expect_connection_controller().server_info.update(|info| {
            if let Some(info) = info {
                info.available_backends = vec![
                    ServerBackend::Zellij,
                    ServerBackend::Herdr,
                    ServerBackend::Tmux,
                    ServerBackend::Rex,
                ];
            }
        });
        self.settle();
    }

    fn allow_view_only(&mut self) {
        expect_connection_controller().server_info.update(|info| {
            if let Some(info) = info {
                info.capabilities.insert(CAP_ATTACH_VIEW_ONLY.to_string());
            }
        });
        self.settle();
    }

    fn make_read_only(&mut self) {
        expect_connection_controller().server_info.update(|info| {
            if let Some(info) = info {
                info.is_read_only = true;
            }
        });
        self.settle();
    }

    /// A menu item has no bounds of its own to tap, so its choice is made as its page pops.
    fn choose(&mut self, index: usize) {
        self.state.overlays.pop_with_result(PopResult::of(index));
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }

    /// Opens the pick dialog; the modal hides the page behind it.
    fn open_pick(&mut self, how: impl FnOnce(&mut Harness)) {
        how(self);
        self.wait_for(PICK_SUBMIT);
    }
}

/// Taps along the multiplexer choice until `label`'s segment reads selected: its nodes share the
/// control's bounds, and its segments fit their labels from the left.
fn select_segment(h: &mut Harness, label: &str) {
    let bounds = support::node_by_label(&h.root, label)
        .and_then(|node| node.bounds())
        .expect("the choice");
    let y = (bounds.y0 + bounds.y1) / 2.0;
    let mut x = bounds.x0 + 8.0;
    while x < bounds.x1 {
        h.tap_at(Point::new(x, y));
        let picked =
            support::node_by_label(&h.root, label).is_some_and(|n| n.is_selected() == Some(true));
        if picked {
            return;
        }
        x += 12.0;
    }
    panic!("no segment of the choice reads {label:?} selected");
}

fn open_from_map(h: &mut Harness) {
    h.tap_label(MAP_NEW);
}

fn open_from_server_menu(h: &mut Harness) {
    h.tap_label(SERVER_MENU);
    h.wait_for(MENU_NEW);
    h.tap_label(MENU_NEW);
}

fn assert_choice_offers_creatable(h: &Harness) {
    assert_eq!(
        h.counts(),
        [1, 0, 1, 1],
        "zellij, tmux and rex are offered, herdr is not: {:?}",
        node_labels(&h.root)
    );
}

#[test]
fn the_map_header_opens_the_dialog_with_a_choice_that_leaves_out_herdr() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.serve_all_backends();
    assert!(h.shown(MAP_NEW), "{:?}", node_labels(&h.root));

    h.open_pick(open_from_map);
    assert_choice_offers_creatable(&h);
}

#[test]
fn the_server_menu_opens_the_same_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.serve_all_backends();

    h.open_pick(open_from_server_menu);
    assert_choice_offers_creatable(&h);
}

#[test]
fn choosing_tmux_creates_a_tmux_session_and_lands_on_its_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.serve_all_backends();

    h.open_pick(open_from_map);
    select_segment(&mut h, "tmux");
    h.type_name("staging");
    h.tap_label(PICK_SUBMIT);

    h.pump_until("the created session", |_| {
        expect_mock_sessions_repository()
            .snapshot()
            .iter()
            .any(|session| session.name == "staging")
    });
    h.lands_on("tmux:staging");
    let made = expect_mock_sessions_repository()
        .snapshot()
        .into_iter()
        .find(|session| session.name == "staging")
        .expect("the session was created");
    assert_eq!(made.backend, SessionBackend::Tmux);
    assert!(!app_nav().on_sessions(), "the terminal is up");
}

#[test]
fn a_group_plus_keeps_its_fixed_backend_with_no_choice() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.serve_all_backends();

    h.tap_label(FIXED_NEW);
    h.wait_for("Create");

    assert!(!h.shown(PICK_SUBMIT));
    assert_eq!(h.counts(), [0, 0, 0, 0], "no backend segments");
}

#[test]
fn read_only_shows_neither_entry() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.serve_all_backends();
    h.make_read_only();

    assert!(!h.shown(MAP_NEW));
    assert!(!h.shown(FIXED_NEW));
    h.tap_label(SERVER_MENU);
    h.wait_for("Lock keyring");
    assert!(!h.shown(MENU_NEW));
}

#[test]
fn view_only_attach_needs_the_capability() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);

    h.tap_label(OPS_ACTIONS);
    h.wait_for("Info");
    assert!(!h.shown(MENU_VIEW_ONLY));
    h.state.overlays.pop();
    h.settle();

    WorkbenchUi::ensure()
        .inspected
        .set(Some("tmux:ops".to_string()));
    WorkbenchUi::ensure().inspector_open.set(true);
    h.settle();
    assert!(!h.shown(VIEW_ONLY_LABEL));
}

#[test]
fn the_row_menu_attaches_view_only_and_the_status_line_says_so() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.allow_view_only();

    h.tap_label(OPS_ACTIONS);
    h.wait_for(MENU_VIEW_ONLY);
    h.choose(1);

    h.lands_on("tmux:ops");
    let controller = debug_controller().expect("a terminal");
    assert!(controller.is_view_only(), "the attach asks for a watcher");
    h.wait_for("VIEW ONLY");
    assert!(!h.shown("RW"));
}

#[test]
fn the_inspector_attaches_view_only() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.allow_view_only();
    WorkbenchUi::ensure()
        .inspected
        .set(Some("tmux:ops".to_string()));
    WorkbenchUi::ensure().inspector_open.set(true);
    h.settle();
    h.wait_for(VIEW_ONLY_LABEL);

    h.tap_label(VIEW_ONLY_LABEL);

    h.lands_on("tmux:ops");
    assert!(debug_controller().is_some_and(|c| c.is_view_only()));
    h.wait_for("VIEW ONLY");
}

#[test]
fn a_normal_attach_stays_read_write() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.allow_view_only();

    h.push("/terminal?session=zellij:dev");
    h.lands_on("zellij:dev");

    assert!(debug_controller().is_some_and(|c| !c.is_view_only()));
    h.wait_for("RW");
    assert!(!h.shown("VIEW ONLY"));
}

/// A tap on the stage's grid, with the mutating tools tried, then what the attach did about it.
fn tap_grid_and_try_tools(h: &mut Harness) -> bool {
    debug_controller().expect("a terminal").enter_live();
    h.settle();
    h.pump_until("the live grid", |_| debug_live_probe().is_some());
    h.settle();
    let grid = node_center_by_role(&h.root, Role::Terminal).expect("the grid");
    clear_verb_log_for_tests();
    h.tap_at(grid);
    // The grid's middle can sit in a pane that is not the focused one, depending on the frame
    // spacing: that first tap only moves focus there, and the next one reaches the focused pane.
    if verb_log_for_tests()
        .iter()
        .any(|verb| verb.starts_with("focus_pane:"))
    {
        h.settle();
        h.tap_at(grid);
    }
    let keyboard = h.root.ime_state().is_some_and(|ime| ime.active);
    h.tap_label(BAR_ACTIONS);
    let split = node_labels(&h.root)
        .iter()
        .any(|label| label.starts_with("Split right"));
    // With the split row absent, the first header's row only closes the menu.
    h.choose(if split { SPLIT_RIGHT_ROW } else { 0 });
    h.pump_for(Duration::from_millis(300));
    if h.shown("New tab") {
        h.tap_label("New tab");
    }
    keyboard
}

#[test]
fn a_view_only_attach_sends_no_input_and_leaves_the_mutating_tools_dead() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.allow_view_only();

    h.push("/terminal?session=tmux:ops&view=only");
    h.lands_on("tmux:ops");
    h.wait_for("VIEW ONLY");
    assert!(
        !h.shown("New tab"),
        "no plus, as for a read-only credential"
    );

    let keyboard = tap_grid_and_try_tools(&mut h);

    assert!(!keyboard, "a tap on a watcher's grid raises no keyboard");
    assert!(
        verb_log_for_tests()
            .iter()
            .all(|verb| !verb.contains("split")
                && !verb.contains("tab")
                && !verb.contains("input")),
        "no mutating verb reaches the server: {:?}",
        verb_log_for_tests()
    );
}

#[test]
fn a_normal_attach_raises_the_keyboard_and_keeps_the_tools_live() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::new(TABLET);
    h.allow_view_only();

    h.push("/terminal?session=tmux:ops");
    h.lands_on("tmux:ops");
    h.wait_for("RW");
    assert!(h.shown("New tab"));

    let keyboard = tap_grid_and_try_tools(&mut h);

    assert!(keyboard, "a tap on the grid raises the keyboard");
    assert!(
        verb_log_for_tests()
            .iter()
            .any(|verb| verb.starts_with("split_pane:")),
        "the split tool acts: {:?}",
        verb_log_for_tests()
    );
}
