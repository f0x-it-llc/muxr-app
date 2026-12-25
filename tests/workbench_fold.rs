//! A window crossing the size-class line with the app live: stack, selection and typed text
//! survive the swap between the workbench frame and the phone tree, and mode switches leave
//! exactly the stack the phone UI can build.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers};
use frust::{AnyView, Component, GetUntracked, Set, provide_context};
use frust_core::RenderRoot;
use frust_core::accesskit::Role;
use frust_reactive::{ReactiveRuntime, TrackedScope};
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{CAP_HOST_VITALS, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::connect::di::{expect_saved_servers, mock_credentials};
use muxr::features::connect::domain::entities::{SavedServer, epoch_millis};
use muxr::features::connect::presentation::controller::set_biometrics_available_for_tests;
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::sessions::data::repositories::mock_sessions_repository::MockSessionsRepository;
use muxr::features::sessions::di::{
    SessionsController, SharedSessionsRepository, enter_frame_sessions,
    expect_mock_sessions_repository, leave_frame_sessions, request_info_sheet_reopen,
    take_info_sheet_reopen,
};
use muxr::features::sessions::domain::entities::{
    CreateSessionParams, RenameRequest, Session, SessionAgent, SessionClient,
};
use muxr::features::sessions::domain::repositories::SessionsRepository;
use muxr::features::settings::di::{SharedPreferencesRepository, expect_preferences_repository};
use muxr::features::settings::domain::entities::{
    AppearancePrefs, PollPrefs, Preferences, RailMemory, RailState, WorkbenchPrefs,
};
use muxr::features::settings::domain::repositories::PreferencesRepository;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::di::{
    TerminalCommand, live_counts_for_tests, mock_pane_stream_feed_for_tests,
};
use muxr::features::terminal::domain::feed::LinkStatus;
use muxr::features::terminal::domain::pane_feed::{
    CellRect, CellSize, PaneEntry, PaneLayout, PaneStreamEvent,
};
use muxr::features::terminal::presentation::pages::{
    debug_controller, debug_live_probe, mounted_controllers_for_tests, run_terminal_command,
};
use muxr::routes::{
    APP_SETTINGS_ROUTE, BarTitle, MONITOR_ROUTE, SESSIONS_ROUTE, SETTINGS_ROUTE, TERMINAL_ROUTE,
    app_nav,
};
use muxr::ui::topbar::BACK_LABEL;
use muxr::workbench::agents::ALL_AGENTS_LABEL;
use muxr::workbench::mode::{self, StageMode};
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::workbench::session_info::{InfoAnchor, SESSION_INFO_LABEL};
use muxr::workbench::shell::{SIDEBAR_LABEL, WorkbenchUi};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, char_key, frame_sized, metrics_at, node_labels, node_values, pump_frames,
    reprovide_metrics, serial, set_workbench, settle_sized, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
const PHONE: Size = Size::new(390.0, 844.0);
const DEADLINE: Duration = Duration::from_secs(5);
const SESSION: &str = "zellij:dev";
/// The third tab (position 2) and its second pane.
const TERMINAL_AT: &str = "/terminal?session=zellij:dev&tab=2&pane=31";
const DISCONNECT_TITLE: &str = "Disconnect from server?";
const INFO_SHEET_MARK: &str = "LAYOUT";
const TYPED: &str = "devbox.example:7777";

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

/// Saves the preference through the repository the app loads from, without publishing it.
fn store_workbench_enabled() {
    let repository = expect_preferences_repository();
    let prefs = WorkbenchPrefs {
        enabled: true,
        ..WorkbenchPrefs::default()
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a current-thread runtime")
        .block_on(repository.save_workbench_prefs(prefs))
        .expect("the store accepts the preference");
}

fn spend_cold_start() {
    static SPENT: OnceLock<()> = OnceLock::new();
    SPENT.get_or_init(|| {
        let mut throwaway = MuxrApp.init();
        let _ = MuxrApp.build(&mut throwaway);
    });
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

/// Counts the list calls the mock answers, and polls once a second so a window sees several.
struct CountingSessions {
    inner: Arc<MockSessionsRepository>,
    lists: AtomicU32,
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for CountingSessions {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        self.inner.list_sessions().await
    }

    async fn create_session(&self, params: CreateSessionParams) -> Result<Session, AppFailure> {
        self.inner.create_session(params).await
    }

    async fn rename_session(&self, request: RenameRequest) -> Result<Session, AppFailure> {
        self.inner.rename_session(request).await
    }

    async fn kill_session(&self, id: String) -> Result<(), AppFailure> {
        self.inner.kill_session(id).await
    }

    async fn list_agents(&self, session_id: String) -> Result<Vec<SessionAgent>, AppFailure> {
        self.inner.list_agents(session_id).await
    }

    async fn list_clients(&self, session_id: String) -> Result<Vec<SessionClient>, AppFailure> {
        self.inner.list_clients(session_id).await
    }
}

struct FastPoll(SharedPreferencesRepository);

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl PreferencesRepository for FastPoll {
    async fn load_preferences(&self) -> Result<Preferences, AppFailure> {
        let mut prefs = self.0.load_preferences().await?;
        prefs.poll.layout_refresh_secs = 1;
        Ok(prefs)
    }

    async fn save_appearance(&self, prefs: AppearancePrefs) -> Result<AppearancePrefs, AppFailure> {
        self.0.save_appearance(prefs).await
    }

    async fn save_theme_id(&self, id: String) -> Result<String, AppFailure> {
        self.0.save_theme_id(id).await
    }

    async fn save_poll_prefs(&self, prefs: PollPrefs) -> Result<PollPrefs, AppFailure> {
        self.0.save_poll_prefs(prefs).await
    }

    async fn save_workbench_prefs(
        &self,
        prefs: WorkbenchPrefs,
    ) -> Result<WorkbenchPrefs, AppFailure> {
        self.0.save_workbench_prefs(prefs).await
    }
}

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    size: Size,
    lists: Option<Arc<CountingSessions>>,
    scope: Rc<TrackedScope>,
}

impl Harness {
    fn mount(size: Size, count_lists: bool) -> Self {
        Harness::mount_with(size, count_lists, true)
    }

    /// With `published` false the workbench preference is left in the store, as a launch finds it.
    fn mount_with(size: Size, count_lists: bool, published: bool) -> Self {
        Harness::mount_seeded(size, count_lists, published, || {})
    }

    /// `seed` runs over the installed mocks, before Connect reads them in the first frame.
    fn mount_seeded(size: Size, count_lists: bool, published: bool, seed: impl FnOnce()) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        let lists = count_lists.then(|| {
            let counting = Arc::new(CountingSessions {
                inner: expect_mock_sessions_repository(),
                lists: AtomicU32::new(0),
            });
            provide_context(Arc::clone(&counting) as SharedSessionsRepository);
            provide_context(
                Arc::new(FastPoll(expect_preferences_repository())) as SharedPreferencesRepository
            );
            counting
        });
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
            size,
            lists,
            scope: Rc::new(TrackedScope::new()),
        };
        if published {
            set_workbench(true);
        } else {
            store_workbench_enabled();
        }
        seed();
        h.frame();
        h
    }

    /// A launch whose stored preference is on and not yet read: `open` then connects and pushes.
    fn at_stored(size: Size, locations: &[&str]) -> Self {
        let mut h = Harness::mount_with(size, false, false);
        h.open(locations);
        h
    }

    /// The workbench on at `size`, connected, with each of `locations` pushed in turn.
    fn at(size: Size, locations: &[&str]) -> Self {
        let mut h = Harness::mount(size, false);
        h.open(locations);
        h
    }

    fn open(&mut self, locations: &[&str]) {
        expect_connection_controller().connect(mock_target());
        self.pump_until("the connection's server info", |_| {
            expect_connection_controller()
                .server_info
                .get_untracked()
                .is_some()
        });
        // The monitor page bounces a server without host vitals and a free install.
        let connection = expect_connection_controller();
        let mut info = connection.server_info.get_untracked().expect("connected");
        info.capabilities = BTreeSet::from([CAP_HOST_VITALS.to_string()]);
        connection.server_info.set(Some(info));
        mock_entitlement()
            .expect("the test seam publishes the scriptable store")
            .set_entitlement(Entitlement::Pro);
        expect_pro_controller().entitlement.set(Entitlement::Pro);
        for location in locations {
            app_nav().push(location);
            self.settle();
        }
        if locations.iter().any(|l| l.starts_with(TERMINAL_ROUTE)) {
            self.await_terminal();
        }
        self.pump_for(Duration::from_millis(300));
    }

    /// The connect screen at `size`, nothing connected.
    fn fresh(size: Size) -> Self {
        Harness::mount(size, false)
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

    /// One frame as a device shell runs it: the rebuild under the frame's tracked scope.
    fn device_frame(&mut self) {
        let scope = Rc::clone(&self.scope);
        scope.track(|| self.frame());
    }

    /// The device's frame gate: the local tasks first, then a frame only when a signal the last
    /// frame read has changed. A write nothing tracked reads never reaches the screen.
    fn gated_pump(&mut self) {
        let runtime = ReactiveRuntime::get().expect("the reactive runtime");
        runtime.pump_local();
        if runtime.take_signals_dirty() {
            self.device_frame();
        }
        std::thread::sleep(Duration::from_millis(1));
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

    /// The remounted terminal reaches `wanted` once its list loads and its attach target applies.
    fn await_selection(&mut self, wanted: &Selection) {
        self.pump_until("the terminal to reach its selection", |_| {
            selection().as_ref() == Some(wanted)
        });
    }

    fn await_terminal(&mut self) {
        self.pump_until("the terminal to load and attach", |_| {
            debug_controller().is_some_and(|c| c.loaded.get_untracked())
        });
    }

    /// Re-provides the window metrics and lays out the frames the change takes to show.
    fn resize(&mut self, size: Size) {
        reprovide_metrics(metrics_at(size.width, size.height));
        self.size = size;
        self.settle();
        self.pump_for(Duration::from_millis(100));
    }

    fn shown(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|l| l == label)
    }

    fn shows_value(&self, value: &str) -> bool {
        node_values(&self.root).iter().any(|v| v == value)
    }

    fn workbench_mounted(&self) -> bool {
        WorkbenchUi::ensure().workbench_mounted()
    }
}

/// Where the terminal's selection stands.
#[derive(Debug, PartialEq, Eq)]
struct Selection {
    session: Option<String>,
    tab: String,
    pane: Option<u32>,
}

fn selection() -> Option<Selection> {
    let c = debug_controller()?;
    Some(Selection {
        session: c.session_id(),
        tab: c.active_tab.get_untracked(),
        pane: c.pane_in_front().map(|p| p.id),
    })
}

fn stack() -> Vec<String> {
    app_nav().inner_stack_for_tests()
}

fn paths() -> Vec<String> {
    stack()
        .into_iter()
        .map(|l| l.split('?').next().unwrap_or_default().to_string())
        .collect()
}

fn title() -> Option<BarTitle> {
    app_nav().bar().meta.map(|meta| meta.title)
}

const MODES: [StageMode; 4] = [
    StageMode::Map,
    StageMode::Monitor,
    StageMode::Settings,
    StageMode::Session,
];

/// A page opens through `mode::go`; the terminal is reached by the page bar's Back where a page is
/// up, and by its location otherwise.
fn switch(h: &mut Harness, mode: StageMode) {
    match mode {
        StageMode::Session => match back_button(h) {
            Some(at) => tap(&mut h.root, &mut h.state, at),
            None => app_nav().switch_leaf(TERMINAL_AT),
        },
        other => mode::go(&app_nav(), other, true, None),
    }
    h.settle();
}

fn back_button(h: &Harness) -> Option<Point> {
    let label = node_labels(&h.root)
        .into_iter()
        .find(|label| label.starts_with("Back to "))?;
    node_center_labeled(h, &label)
}

fn leaf_of(mode: StageMode) -> Option<&'static str> {
    match mode {
        StageMode::Map => None,
        StageMode::Monitor => Some(MONITOR_ROUTE),
        StageMode::Settings => Some(SETTINGS_ROUTE),
        StageMode::Session => Some(TERMINAL_ROUTE),
    }
}

fn assert_canonical(last: StageMode, context: &str) {
    let mut expected = vec![SESSIONS_ROUTE.to_string()];
    expected.extend(leaf_of(last).map(str::to_string));
    assert_eq!(paths(), expected, "{context}");
}

#[test]
fn any_three_page_opens_and_backs_leave_sessions_plus_one_leaf_and_no_outer_op() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    let frame_source = NavigatorSource::current().expect("the frame owns a source");
    let outer = app_nav().outer_generation_for_tests();

    for a in MODES {
        for b in MODES {
            for c in MODES {
                for mode in [a, b, c] {
                    switch(&mut h, mode);
                }
                let context = format!("{a:?} -> {b:?} -> {c:?}");
                assert_canonical(c, &context);
                assert_eq!(
                    app_nav().outer_generation_for_tests(),
                    outer,
                    "no outer navigator op: {context}"
                );
                assert!(
                    NavigatorSource::current().is_some_and(|now| Rc::ptr_eq(&now, &frame_source)),
                    "the frame stayed mounted: {context}"
                );
                if leaf_of(c).is_some() {
                    app_nav().pop();
                    h.settle();
                    assert_eq!(
                        paths(),
                        [SESSIONS_ROUTE],
                        "back lands on /sessions: {context}"
                    );
                    assert!(app_nav().on_sessions(), "{context}");
                }
            }
        }
    }
}

#[test]
fn a_shell_placed_straight_onto_a_leaf_gets_sessions_as_its_root_without_an_outer_op() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &[TERMINAL_AT]);
    let frame_source = NavigatorSource::current().expect("the frame owns a source");
    assert_eq!(paths(), [TERMINAL_ROUTE], "the leaf is the root");
    let outer = app_nav().outer_generation_for_tests();

    switch(&mut h, StageMode::Monitor);
    assert_canonical(StageMode::Monitor, "from a leaf root");
    switch(&mut h, StageMode::Settings);
    assert_canonical(StageMode::Settings, "leaf to leaf");
    switch(&mut h, StageMode::Map);
    assert_canonical(StageMode::Map, "to the map");

    assert_eq!(app_nav().outer_generation_for_tests(), outer);
    assert!(
        NavigatorSource::current().is_some_and(|now| Rc::ptr_eq(&now, &frame_source)),
        "the frame stayed mounted"
    );
}

#[test]
fn a_terminal_folds_to_the_phone_tree_and_back_with_its_selection() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    assert!(h.workbench_mounted());
    let before = selection().expect("a terminal is mounted");
    assert_eq!(before.pane, Some(31), "tab 3, pane 2");
    let outer = app_nav().outer_generation_for_tests();
    let first = debug_controller().expect("a terminal");

    let folded = Instant::now();
    h.resize(PHONE);
    h.await_selection(&before);
    let reattach = folded.elapsed();
    let second = debug_controller().expect("a terminal");
    eprintln!(
        "fold: terminal remounted {}, ready {} ms after the resize",
        !Arc::ptr_eq(&first, &second),
        reattach.as_millis()
    );

    assert_eq!(selection().as_ref(), Some(&before));
    assert_eq!(paths(), [SESSIONS_ROUTE, TERMINAL_ROUTE]);
    assert_eq!(title(), Some(BarTitle::Fixed("terminal")));
    assert!(h.shown(BACK_LABEL), "the phone app bar is mounted");
    assert!(!h.workbench_mounted());
    assert_eq!(app_nav().outer_generation_for_tests(), outer, "no outer op");

    app_nav().pop();
    h.settle();
    assert!(app_nav().on_sessions(), "back goes to /sessions");
    frust::push_back_press();
    h.settle();
    h.pump_until("the disconnect confirmation", |h| {
        h.shows_value(DISCONNECT_TITLE) || h.shown(DISCONNECT_TITLE)
    });
}

#[test]
fn a_phone_terminal_unfolds_to_the_workbench_with_its_selection() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions", TERMINAL_AT]);
    assert!(!h.workbench_mounted());
    let before = selection().expect("a terminal is mounted");
    assert_eq!(before.pane, Some(31), "tab 3, pane 2");
    let outer = app_nav().outer_generation_for_tests();
    let first = debug_controller().expect("a terminal");

    let unfolded = Instant::now();
    h.resize(TABLET);
    h.await_selection(&before);
    let reattach = unfolded.elapsed();
    let second = debug_controller().expect("a terminal");
    eprintln!(
        "unfold: terminal remounted {}, ready {} ms after the resize",
        !Arc::ptr_eq(&first, &second),
        reattach.as_millis()
    );

    assert!(h.workbench_mounted(), "the frame mounted");
    assert_eq!(selection().as_ref(), Some(&before));
    assert_eq!(paths(), [SESSIONS_ROUTE, TERMINAL_ROUTE]);
    assert_eq!(app_nav().outer_generation_for_tests(), outer, "no outer op");
    assert!(
        NavigatorSource::current().is_some(),
        "the frame owns a source"
    );
}

#[test]
fn a_phone_launch_with_the_stored_preference_unfolds_to_the_workbench() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at_stored(PHONE, &["/sessions"]);
    assert!(!h.workbench_mounted());
    let outer = app_nav().outer_generation_for_tests();

    h.resize(TABLET);
    h.pump_until("the workbench frame", |h| h.workbench_mounted());

    assert_eq!(paths(), [SESSIONS_ROUTE]);
    assert_eq!(app_nav().outer_generation_for_tests(), outer, "no outer op");
}

#[test]
fn a_phone_launch_loads_the_stored_preference_before_any_unfold() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at_stored(PHONE, &["/sessions"]);
    h.pump_for(Duration::from_millis(100));
    assert!(!h.workbench_mounted());
    assert!(
        muxr::workbench::presentation::workbench_prefs_handle()
            .get_untracked()
            .enabled,
        "the phone launch read the store"
    );
}

#[test]
fn a_phone_launch_unfolds_when_only_signal_writes_wake_the_frame() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at_stored(PHONE, &["/sessions"]);
    assert!(!h.workbench_mounted());
    h.device_frame();
    ReactiveRuntime::get()
        .expect("runtime")
        .take_signals_dirty();

    reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
    h.size = TABLET;
    h.device_frame();
    let deadline = Instant::now() + DEADLINE;
    while !h.workbench_mounted() {
        assert!(Instant::now() < deadline, "the workbench never mounted");
        h.gated_pump();
    }
}

#[test]
fn a_phone_launch_with_a_terminal_unfolds_when_only_signal_writes_wake_the_frame() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at_stored(PHONE, &["/sessions", TERMINAL_AT]);
    let before = selection().expect("a terminal is mounted");
    h.device_frame();
    ReactiveRuntime::get()
        .expect("runtime")
        .take_signals_dirty();

    reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
    h.size = TABLET;
    h.device_frame();
    let deadline = Instant::now() + DEADLINE;
    while !(h.workbench_mounted() && selection().as_ref() == Some(&before)) {
        assert!(Instant::now() < deadline, "the workbench never mounted");
        h.gated_pump();
    }
}

#[test]
fn a_phone_launch_with_a_terminal_unfolds_to_the_workbench_with_its_selection() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at_stored(PHONE, &["/sessions", TERMINAL_AT]);
    assert!(!h.workbench_mounted());
    let before = selection().expect("a terminal is mounted");
    let outer = app_nav().outer_generation_for_tests();

    h.resize(TABLET);
    h.pump_until("the workbench frame", |h| h.workbench_mounted());
    h.await_selection(&before);

    assert_eq!(paths(), [SESSIONS_ROUTE, TERMINAL_ROUTE]);
    assert_eq!(app_nav().outer_generation_for_tests(), outer, "no outer op");
}

#[test]
fn monitor_and_app_settings_cross_the_line_both_ways() {
    let _g = serial();
    let _ambient = setup();
    for leaf in [MONITOR_ROUTE, APP_SETTINGS_ROUTE] {
        let mut h = Harness::at(TABLET, &["/sessions", leaf]);
        let outer = app_nav().outer_generation_for_tests();
        let top = title();
        assert!(top.is_some());

        h.resize(PHONE);
        assert_eq!(paths(), [SESSIONS_ROUTE, leaf], "folded on {leaf}");
        assert_eq!(title(), top, "{leaf}");
        assert!(
            h.shown(BACK_LABEL),
            "the phone app bar is mounted on {leaf}"
        );
        assert!(!h.workbench_mounted());
        app_nav().pop();
        h.settle();
        assert!(
            app_nav().on_sessions(),
            "back goes to /sessions from {leaf}"
        );
        app_nav().push(leaf);
        h.settle();

        h.resize(TABLET);
        assert_eq!(paths(), [SESSIONS_ROUTE, leaf], "unfolded on {leaf}");
        assert_eq!(title(), top, "{leaf}");
        assert!(h.workbench_mounted(), "the frame is mounted on {leaf}");
        assert_eq!(
            app_nav().outer_generation_for_tests(),
            outer,
            "no outer op on {leaf}"
        );
    }
}

#[test]
fn an_open_palette_closes_and_a_popover_becomes_the_info_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions"]);
    let ui = WorkbenchUi::ensure();
    let outer = app_nav().outer_generation_for_tests();

    ui.palette_open.set(true);
    h.settle();
    h.resize(PHONE);
    assert!(!ui.palette_open.get_untracked(), "the palette closed");
    assert!(app_nav().on_sessions(), "nothing navigated");
    assert_eq!(app_nav().outer_generation_for_tests(), outer);

    h.resize(TABLET);
    ui.open_session_info(SESSION.to_string(), InfoAnchor::Corner);
    h.settle();
    h.pump_until("the popover", |h| h.shown(SESSION_INFO_LABEL));
    assert!(!h.shown(INFO_SHEET_MARK) && !h.shows_value(INFO_SHEET_MARK));

    h.resize(PHONE);
    h.pump_until("the session info sheet", |h| {
        h.shown(INFO_SHEET_MARK) || h.shows_value(INFO_SHEET_MARK)
    });
    assert!(
        ui.session_info.get_untracked().is_none(),
        "the popover closed"
    );
    assert!(!take_info_sheet_reopen(), "taken once");
    h.pump_for(Duration::from_millis(500));
    let sheets = node_labels(&h.root)
        .iter()
        .chain(node_values(&h.root).iter())
        .filter(|text| text.as_str() == INFO_SHEET_MARK)
        .count();
    assert_eq!(sheets, 1, "the sheet opened once");
    assert!(app_nav().on_sessions(), "nothing navigated");
    assert_eq!(app_nav().outer_generation_for_tests(), outer);
}

#[test]
fn a_pending_sheet_becomes_the_popover_again_on_the_way_back() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions"]);
    let ui = WorkbenchUi::ensure();

    ui.open_session_info(SESSION.to_string(), InfoAnchor::Corner);
    h.settle();
    // Over a page that never opens it (the terminal's own sheet is not the info sheet).
    h.resize(PHONE);
    request_info_sheet_reopen();
    h.resize(TABLET);
    h.pump_until("the popover", |h| h.shown(SESSION_INFO_LABEL));
    let request = ui.session_info.get_untracked().expect("wanted again");
    assert_eq!(request.session, SESSION);
    assert!(!take_info_sheet_reopen());
}

#[test]
fn ten_alternating_changes_neither_grow_the_stack_nor_leak_a_list_poller() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount(TABLET, true);
    h.open(&["/sessions", SETTINGS_ROUTE]);
    let counting = h.lists.clone().expect("counting");
    let window = Duration::from_millis(3_100);
    let outer = app_nav().outer_generation_for_tests();
    let initial = stack();

    h.pump_for(Duration::from_millis(1_200));
    let started = counting.lists.load(Ordering::SeqCst);
    h.pump_for(window);
    let baseline = counting.lists.load(Ordering::SeqCst) - started;
    assert!(baseline >= 1, "the poll runs: {baseline}");

    for i in 0..10 {
        h.resize(if i % 2 == 0 { PHONE } else { TABLET });
        assert_eq!(paths().len(), 2, "change {i}: {:?}", stack());
    }
    assert!(h.workbench_mounted());
    assert_eq!(stack(), initial, "the stack is what it was");
    assert_eq!(app_nav().outer_generation_for_tests(), outer);

    h.pump_for(Duration::from_millis(1_200));
    let started = counting.lists.load(Ordering::SeqCst);
    h.pump_for(window);
    let after = counting.lists.load(Ordering::SeqCst) - started;
    eprintln!("list calls per {window:?}: {baseline} before, {after} after ten changes");
    assert!(
        after <= baseline + 1,
        "a second poller would double the calls: {baseline} -> {after}"
    );
}

#[test]
fn connect_text_typed_at_one_class_is_there_at_the_other() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::fresh(TABLET);
    h.settle();
    let field = node_center(&h, Role::TextInput).expect("the server URL field");
    tap(&mut h.root, &mut h.state, field);
    h.settle();
    for c in TYPED.chars() {
        h.root.event(&mut h.state, &char_key(&c.to_string()));
    }
    h.settle();
    assert!(fields(&h).contains(&TYPED.to_string()), "{:?}", fields(&h));

    h.resize(PHONE);
    assert!(
        fields(&h).contains(&TYPED.to_string()),
        "phone: {:?}",
        fields(&h)
    );
    h.resize(TABLET);
    assert!(
        fields(&h).contains(&TYPED.to_string()),
        "tablet: {:?}",
        fields(&h)
    );
}

fn fields(h: &Harness) -> Vec<String> {
    h.root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
        .filter_map(|(_, node)| node.value().map(str::to_string))
        .collect()
}

fn node_center(h: &Harness, role: Role) -> Option<Point> {
    h.root.semantics().nodes.iter().find_map(|(_, node)| {
        if node.role() != role {
            return None;
        }
        let bounds = node.bounds()?;
        Some(Point::new(
            (bounds.x0 + bounds.x1) / 2.0,
            (bounds.y0 + bounds.y1) / 2.0,
        ))
    })
}

fn node_center_labeled(h: &Harness, label: &str) -> Option<Point> {
    h.root.semantics().nodes.iter().find_map(|(_, node)| {
        if node.label() != Some(label) {
            return None;
        }
        let bounds = node.bounds()?;
        Some(Point::new(
            (bounds.x0 + bounds.x1) / 2.0,
            (bounds.y0 + bounds.y1) / 2.0,
        ))
    })
}

fn info_sheets(h: &Harness) -> usize {
    node_labels(&h.root)
        .iter()
        .chain(node_values(&h.root).iter())
        .filter(|text| text.as_str() == INFO_SHEET_MARK)
        .count()
}

/// Opens the info sheet from the phone sessions page through a row's manage sheet.
fn open_phone_info_sheet(h: &mut Harness) {
    open_phone_info_sheet_of(h, "dev");
}

fn open_phone_manage_sheet(h: &mut Harness, name: &str) {
    h.pump_until("the row", |h| node_center_labeled(h, name).is_some());
    let at = node_center_labeled(h, name).expect("the row");
    support::long_press(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, at);
    h.pump_until("the manage sheet", |h| h.shown("Session info"));
    h.settle();
}

fn open_phone_info_sheet_of(h: &mut Harness, name: &str) {
    open_phone_manage_sheet(h, name);
    let info = node_center_labeled(h, "Session info").expect("the info row");
    support::tap(&mut h.root, &mut h.state, info);
    h.settle();
    h.pump_until("the session info sheet", |h| info_sheets(h) > 0);
    h.pump_for(Duration::from_millis(300));
}

#[test]
fn an_info_sheet_open_at_compact_closes_into_the_popover_on_unfold() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions"]);
    let ui = WorkbenchUi::ensure();
    let outer = app_nav().outer_generation_for_tests();
    assert!(ui.session_info.get_untracked().is_none());

    open_phone_info_sheet(&mut h);
    assert_eq!(info_sheets(&h), 1, "the sheet is open");

    h.resize(TABLET);
    h.pump_for(Duration::from_millis(500));
    assert_eq!(info_sheets(&h), 0, "the sheet is gone");
    h.pump_until("the popover", |h| h.shown(SESSION_INFO_LABEL));
    let request = ui
        .session_info
        .get_untracked()
        .expect("the popover took over");
    assert_eq!(request.session, SESSION);
    assert!(app_nav().on_sessions(), "nothing navigated");
    assert_eq!(app_nav().outer_generation_for_tests(), outer);
}

const CREATE: &str = "Create & attach";
const MADE: &str = "staging";

/// The controller the mounted phone page polls through, read by a frame that comes and goes.
fn page_controller() -> Arc<SessionsController> {
    let sessions = enter_frame_sessions(|_| panic!("a page shares its controller"), |_| {});
    leave_frame_sessions(&sessions.controller);
    sessions.controller
}

fn assert_page_swapped(h: &Harness, page: &SessionsController) {
    assert!(h.workbench_mounted());
    assert!(page.core().is_disposed(), "the phone page left");
}

fn type_name(h: &mut Harness, name: &str) {
    let field = node_center(h, Role::TextInput).expect("a name field");
    tap(&mut h.root, &mut h.state, field);
    for c in name.chars() {
        h.root.event(&mut h.state, &char_key(&c.to_string()));
    }
    h.settle();
}

fn is_listed(name: &str) -> bool {
    let sessions = expect_mock_sessions_repository().snapshot();
    sessions.iter().any(|session| session.name == name)
}

#[test]
fn an_open_new_session_sheet_leaves_on_unfold() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions"]);
    let page = page_controller();
    let rest = h.state.overlays.depth();
    h.pump_until("the New session row", |h| h.shown("New session"));
    h.tap_label("New session");
    assert!(h.shown(CREATE));
    type_name(&mut h, MADE);

    h.resize(TABLET);
    h.pump_for(Duration::from_millis(500));
    assert_page_swapped(&h, &page);
    assert!(!h.shown(CREATE), "{:?}", h.texts());
    assert_eq!(h.state.overlays.depth(), rest);
    assert!(!is_listed(MADE));
}

#[test]
fn a_create_answered_after_an_unfold_makes_the_session_and_attaches_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions"]);
    let page = page_controller();
    h.pump_until("the New session row", |h| h.shown("New session"));
    h.tap_label("New session");
    type_name(&mut h, MADE);
    let release = expect_mock_sessions_repository().hold_next_create_for_tests();
    h.tap_label(CREATE);
    h.pump_until("the create to go out", |_| is_listed(MADE));

    h.resize(TABLET);
    assert_page_swapped(&h, &page);
    let before = stack();
    release.send(()).expect("the create is still out");
    h.pump_for(Duration::from_millis(500));
    assert_eq!(stack(), before);
}

#[test]
fn an_open_agents_list_leaves_on_unfold() {
    const HEADER: &str = "NEEDS YOU";
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions"]);
    let page = page_controller();
    let rest = h.state.overlays.depth();
    open_phone_info_sheet_of(&mut h, "herdr");
    h.tap_label("Show agents");
    h.pump_until("the agents list", |h| {
        h.reads("4 in herdr") && h.reads(HEADER)
    });

    h.resize(TABLET);
    h.pump_for(Duration::from_millis(500));
    assert_page_swapped(&h, &page);
    assert!(!h.reads("4 in herdr"), "{:?}", h.texts());
    assert_eq!(h.state.overlays.depth(), rest);
}

#[test]
fn a_rename_confirmed_after_an_unfold_touches_no_disposed_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions"]);
    let page = page_controller();
    let rest = h.state.overlays.depth();
    open_phone_manage_sheet(&mut h, "dev");
    h.tap_label("Rename");
    h.pump_until("the dialog", |h| node_center(h, Role::TextInput).is_some());

    h.resize(TABLET);
    assert!(page.core().is_disposed(), "the phone page left");
    assert_eq!(h.state.overlays.depth(), rest + 1, "the dialog stays");
    type_name(&mut h, MADE);
    let enter = support::named_key(frust::authoring::NamedKey::Enter);
    h.root.event(&mut h.state, &enter);
    h.settle();
    h.pump_for(Duration::from_millis(300));
    assert_eq!(h.state.overlays.depth(), rest);
    assert!(is_listed("dev"));
}

#[test]
fn a_tablet_popover_round_trip_opens_the_sheet_once_and_closes_it_again() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions"]);
    let ui = WorkbenchUi::ensure();
    let outer = app_nav().outer_generation_for_tests();

    ui.open_session_info(SESSION.to_string(), InfoAnchor::Corner);
    h.settle();
    h.pump_until("the popover", |h| h.shown(SESSION_INFO_LABEL));

    h.resize(PHONE);
    h.pump_until("the session info sheet", |h| info_sheets(h) > 0);
    h.pump_for(Duration::from_millis(500));
    assert_eq!(info_sheets(&h), 1, "the sheet opened once");
    assert!(ui.session_info.get_untracked().is_none());

    h.resize(TABLET);
    h.pump_for(Duration::from_millis(500));
    assert_eq!(info_sheets(&h), 0, "the sheet closed");
    h.pump_until("the popover", |h| h.shown(SESSION_INFO_LABEL));
    let request = ui.session_info.get_untracked().expect("wanted again");
    assert_eq!(request.session, SESSION);
    assert!(!take_info_sheet_reopen());
    assert!(app_nav().on_sessions(), "nothing navigated");
    assert_eq!(app_nav().outer_generation_for_tests(), outer);
}

#[test]
fn crossing_the_line_navigates_nowhere_while_the_workbench_is_off() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", SETTINGS_ROUTE]);
    set_workbench(false);
    h.settle();
    let outer = app_nav().outer_generation_for_tests();
    let before = stack();
    let drawn = |h: &Harness| h.texts().iter().any(|t| t == "Lock & disconnect");
    assert!(drawn(&h), "{:?}", h.texts());
    for size in [PHONE, TABLET] {
        h.resize(size);
        assert_eq!(stack(), before);
        assert!(drawn(&h), "{size:?}: {:?}", h.texts());
    }
    assert_eq!(app_nav().outer_generation_for_tests(), outer);
}

const PANE_KEYS_HINT: &str = "keys go straight to the pane";
const WORKING_ROW_SUFFIX: &str = "working, show all agents";

fn label_where(h: &Harness, wanted: impl Fn(&str) -> bool) -> Option<String> {
    node_labels(&h.root).into_iter().find(|label| wanted(label))
}

fn is_switcher(label: &str) -> bool {
    label.ends_with(". Switch session")
}

fn is_pill(label: &str) -> bool {
    label.starts_with(char::is_numeric)
        && (label.ends_with("needs you") || label.ends_with("need you"))
}

/// The workbench on a terminal with its sidebar folded, so the top bar has the switcher and pill.
fn folded_sidebar_terminal() -> Harness {
    let mut h = Harness::at(TABLET, &[TERMINAL_AT]);
    workbench_prefs_handle().publish(WorkbenchPrefs {
        enabled: true,
        rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
        ..WorkbenchPrefs::default()
    });
    h.settle();
    h.pump_until("the switcher", |h| label_where(h, is_switcher).is_some());
    h
}

fn tap_where(h: &mut Harness, what: &str, wanted: impl Fn(&str) -> bool + Copy) {
    h.pump_until(what, |h| label_where(h, wanted).is_some());
    let label = label_where(h, wanted).expect("just seen");
    h.tap_label(&label);
}

/// Each popover's opener, answering a text only its open body shows.
fn open_session_switcher(h: &mut Harness) -> &'static str {
    tap_where(h, "the switcher", is_switcher);
    h.pump_until("the session rows", |h| h.reads("herdr"));
    "herdr"
}

fn open_needs_you(h: &mut Harness) -> &'static str {
    tap_where(h, "the pill", is_pill);
    h.pump_until("the needs-you popover", |h| h.reads(PANE_KEYS_HINT));
    PANE_KEYS_HINT
}

fn open_every_agent(h: &mut Harness) -> &'static str {
    open_needs_you(h);
    tap_where(h, "the working row", |l| l.ends_with(WORKING_ROW_SUFFIX));
    h.pump_until("every agent", |h| {
        h.shown(ALL_AGENTS_LABEL) && !h.reads(PANE_KEYS_HINT)
    });
    h.settle();
    ALL_AGENTS_LABEL
}

/// Opens a popover, leaves the frame by `leave`, and comes back by `back`.
fn assert_popover_leaves_with_the_frame(
    open: fn(&mut Harness) -> &'static str,
    leave: fn(&mut Harness),
    back: fn(&mut Harness),
) {
    let mut h = folded_sidebar_terminal();
    let rest = h.state.overlays.depth();
    let mark = open(&mut h);
    assert_eq!(h.state.overlays.depth(), rest + 1, "{:?}", h.texts());

    leave(&mut h);
    h.pump_for(Duration::from_millis(500));
    assert!(!h.workbench_mounted(), "the phone page is up");
    assert!(!h.shown(SIDEBAR_LABEL));
    assert_eq!(h.state.overlays.depth(), rest, "{:?}", h.texts());
    assert_eq!(terminal_leaves(), 1);

    back(&mut h);
    h.pump_for(Duration::from_millis(300));
    assert!(h.workbench_mounted(), "the frame is back");
    assert!(NavigatorSource::current().is_some());
    assert_eq!(h.state.overlays.depth(), rest);
    assert_eq!(open(&mut h), mark);
    assert_eq!(h.state.overlays.depth(), rest + 1);
}

fn fold(h: &mut Harness) {
    h.resize(PHONE);
}

fn unfold(h: &mut Harness) {
    h.resize(TABLET);
}

#[test]
fn an_open_session_switcher_leaves_on_fold() {
    let _g = serial();
    let _ambient = setup();
    assert_popover_leaves_with_the_frame(open_session_switcher, fold, unfold);
}

#[test]
fn an_open_needs_you_popover_leaves_on_fold() {
    let _g = serial();
    let _ambient = setup();
    assert_popover_leaves_with_the_frame(open_needs_you, fold, unfold);
}

#[test]
fn an_open_all_agents_popover_leaves_on_fold() {
    let _g = serial();
    let _ambient = setup();
    assert_popover_leaves_with_the_frame(open_every_agent, fold, unfold);
}

#[test]
fn an_open_session_switcher_leaves_when_the_workbench_is_turned_off() {
    let _g = serial();
    let _ambient = setup();
    assert_popover_leaves_with_the_frame(
        open_session_switcher,
        |h| {
            set_workbench(false);
            h.settle();
        },
        |h| {
            set_workbench(true);
            h.settle();
        },
    );
}

fn focus_verbs() -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|verb| verb.starts_with("go_to_tab") || verb.starts_with("focus_pane"))
        .collect()
}

/// Moves the live selection off the URL's tab and pane, then answers it.
fn move_off_the_url(h: &mut Harness, url: &Selection) -> Selection {
    assert!(run_terminal_command(TerminalCommand::NextPane));
    h.pump_until("the pane to move", |_| {
        selection().is_some_and(|s| s.pane != url.pane)
    });
    assert!(run_terminal_command(TerminalCommand::GoToTab(1)));
    h.pump_until("the tab to move", |_| {
        selection().is_some_and(|s| s.tab != url.tab)
    });
    h.pump_for(Duration::from_millis(200));
    selection().expect("a terminal")
}

fn assert_same_session(
    first: &Arc<muxr::features::terminal::presentation::controller::TerminalController>,
    emulator: &muxr::features::terminal::presentation::term::SharedEmulator,
) {
    let second = debug_controller().expect("a terminal");
    assert!(
        Arc::ptr_eq(first, &second),
        "the controller was handed over"
    );
    let probe = debug_live_probe().expect("a live session");
    assert!(
        Rc::ptr_eq(emulator, &probe.emulator),
        "the emulator was handed over"
    );
}

#[test]
fn a_fold_and_an_unfold_keep_the_live_tab_and_pane_and_the_live_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    let url = selection().expect("a terminal is mounted");
    let live = move_off_the_url(&mut h, &url);
    assert_ne!(live, url);
    let first = debug_controller().expect("a terminal");
    first.enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    let emulator = debug_live_probe().expect("a live session").emulator;
    let counts = live_counts_for_tests();

    clear_verb_log_for_tests();
    h.resize(PHONE);
    h.pump_for(Duration::from_millis(500));
    assert!(!h.workbench_mounted());
    assert_eq!(
        selection().as_ref(),
        Some(&live),
        "the live selection, not the URL's"
    );
    assert_same_session(&first, &emulator);
    assert_eq!(
        live_counts_for_tests(),
        counts,
        "the fold opened and closed no feed"
    );
    assert_eq!(
        focus_verbs(),
        Vec::<String>::new(),
        "the fold moved no focus"
    );

    h.resize(TABLET);
    h.pump_for(Duration::from_millis(500));
    assert!(h.workbench_mounted());
    assert_eq!(selection().as_ref(), Some(&live));
    assert_same_session(&first, &emulator);
    assert_eq!(
        live_counts_for_tests(),
        counts,
        "the unfold opened and closed no feed"
    );
    assert_eq!(
        focus_verbs(),
        Vec::<String>::new(),
        "the unfold moved no focus"
    );
    assert_eq!(paths(), [SESSIONS_ROUTE, TERMINAL_ROUTE]);
}

#[test]
fn a_phone_terminal_hands_its_live_selection_to_the_workbench() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions", TERMINAL_AT]);
    let url = selection().expect("a terminal is mounted");
    let live = move_off_the_url(&mut h, &url);
    let first = debug_controller().expect("a terminal");
    first.enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    let emulator = debug_live_probe().expect("a live session").emulator;
    let counts = live_counts_for_tests();

    clear_verb_log_for_tests();
    h.resize(TABLET);
    h.pump_for(Duration::from_millis(500));
    assert!(h.workbench_mounted());
    assert_eq!(selection().as_ref(), Some(&live));
    assert_same_session(&first, &emulator);
    assert_eq!(live_counts_for_tests(), counts, "no feed opened or closed");
    assert_eq!(focus_verbs(), Vec::<String>::new());
}

#[test]
fn leaving_the_terminal_normally_stops_it_and_a_new_one_starts_from_the_url() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    let first = debug_controller().expect("a terminal");
    first.enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    let (opened, closed, stopped) = live_counts_for_tests();
    app_nav().pop();
    h.settle();
    h.pump_for(Duration::from_millis(200));
    assert!(debug_controller().is_none(), "the terminal unmounted");
    assert!(!first.signals_alive(), "its signals went with it");
    assert_eq!(
        live_counts_for_tests(),
        (opened, closed + 1, stopped + 1),
        "Back closed the feed and stopped the pump"
    );

    app_nav().push(TERMINAL_AT);
    h.settle();
    h.await_terminal();
    let second = debug_controller().expect("a terminal");
    assert!(!Arc::ptr_eq(&first, &second), "a fresh controller");
    second.enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    assert_eq!(
        live_counts_for_tests(),
        (opened + 1, closed + 1, stopped + 1),
        "a fresh push opened exactly one feed"
    );
}

#[test]
fn switching_the_mode_away_from_a_live_terminal_closes_its_feed() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    let first = debug_controller().expect("a terminal");
    first.enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    let (opened, closed, stopped) = live_counts_for_tests();

    switch(&mut h, StageMode::Monitor);
    h.pump_for(Duration::from_millis(200));
    assert!(debug_controller().is_none(), "the terminal unmounted");
    assert_eq!(
        live_counts_for_tests(),
        (opened, closed + 1, stopped + 1),
        "the mode switch closed the feed and stopped the pump"
    );
}

#[test]
fn a_new_connection_after_a_disconnect_lands_on_sessions_whatever_the_class() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", SETTINGS_ROUTE]);
    expect_connection_controller().disconnect();
    app_nav().go("/");
    h.settle();
    h.resize(PHONE);

    h.open(&[]);
    app_nav().land_home();
    h.settle();
    h.pump_for(Duration::from_millis(200));
    assert_eq!(paths(), [SESSIONS_ROUTE], "{:?}", stack());
    assert!(app_nav().on_sessions());
}

/// Full band in portrait, whose rail is hidden by default.
const LARGE_PORTRAIT: Size = Size::new(1024.0, 1366.0);
/// Tablet-class and under the 840 band: the sidebar is a drawer.
const NARROW: Size = Size::new(700.0, 900.0);
const EMPTY_TITLE: &str = "No tab open";
const EMPTY_LINE: &str = "Select a tab to open it.";
const PANES_BUTTON: &str = "Panes & tabs";
const SAVED: (&str, u16) = ("bravo.example", 50051);

impl Harness {
    fn texts(&self) -> Vec<String> {
        let nodes = self.root.semantics().nodes;
        nodes
            .iter()
            .flat_map(|(_, node)| [node.label(), node.value(), node.description()])
            .flatten()
            .map(str::to_string)
            .collect()
    }

    fn reads(&self, text: &str) -> bool {
        self.texts().iter().any(|t| t == text)
    }

    fn has_grid(&self) -> bool {
        let nodes = self.root.semantics().nodes;
        nodes.iter().any(|(_, node)| node.role() == Role::Terminal)
    }

    fn tap_label(&mut self, label: &str) {
        let at = node_center_labeled(self, label)
            .unwrap_or_else(|| panic!("nothing labelled {label}: {:?}", node_labels(&self.root)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
        self.pump_for(Duration::from_millis(300));
    }

    /// A connect settled from Connect's form, as its controller lands it.
    fn connected_from_connect(size: Size) -> Self {
        let mut h = Harness::fresh(size);
        h.open(&[]);
        app_nav().land_home();
        h.settle();
        h.pump_for(Duration::from_millis(300));
        h
    }
}

fn assert_empty_stage(h: &Harness, context: &str) {
    assert_eq!(stack(), [SESSIONS_ROUTE, TERMINAL_ROUTE], "{context}");
    assert!(
        WorkbenchUi::ensure().workbench_mounted(),
        "{context}: the frame"
    );
    assert!(h.reads(EMPTY_TITLE), "{context}: {:?}", h.texts());
    assert!(h.reads(EMPTY_LINE), "{context}: {:?}", h.texts());
    assert!(!h.reads(PANES_BUTTON), "{context}");
    assert!(!h.has_grid(), "{context}: no grid");
    assert!(debug_live_probe().is_none(), "{context}: no stream");
    for bar in [
        "Escape",
        "More keys",
        "Hide key bar",
        "Go to session, tab or pane",
    ] {
        assert!(!h.reads(bar), "{context}: no {bar}");
    }
    assert_eq!(
        muxr::ui::toasts::app_toasts().pending_untracked(),
        Vec::<String>::new(),
        "{context}: no error"
    );
}

#[test]
fn a_connect_on_the_workbench_lands_on_the_empty_stage_beside_its_navigator() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected_from_connect(TABLET);
    assert_empty_stage(&h, "after the connect");
    assert!(h.shown(SIDEBAR_LABEL), "the sidebar is laid out");

    h.tap_label("dev");
    h.await_terminal();
    assert_eq!(paths(), [SESSIONS_ROUTE, TERMINAL_ROUTE]);
    assert!(stack()[1].contains("session="), "{:?}", stack());
    assert!(!h.reads(EMPTY_TITLE));
    h.pump_until("the tab bar", |h| h.shown("Go to session, tab or pane"));
}

#[test]
fn an_unlock_on_the_workbench_lands_on_the_empty_stage_beside_its_navigator() {
    let _g = serial();
    let _ambient = setup();
    set_biometrics_available_for_tests(Some(true));
    let mut h = Harness::mount_seeded(TABLET, false, true, || {
        let saved = expect_saved_servers();
        for row in saved.list().expect("mock store") {
            saved.remove(&row.endpoint()).expect("mock store");
        }
        let row = SavedServer {
            host: SAVED.0.to_string(),
            port: SAVED.1,
            trust_mode: TrustMode::System,
            label: "Bravo".to_string(),
            last_used_ms: epoch_millis(),
            read_only: false,
            has_credential: true,
            token_name: None,
            fingerprint: None,
        };
        let endpoint = row.endpoint();
        saved.save(row).expect("mock store");
        mock_credentials()
            .expect("mock credentials")
            .seed_vault(&[(&endpoint, "t0ken")]);
    });
    set_biometrics_available_for_tests(Some(false));
    h.settle();
    let dock = node_labels(&h.root)
        .into_iter()
        .find(|label| label.starts_with("Unlock"))
        .unwrap_or_else(|| panic!("no unlock button: {:?}", node_labels(&h.root)));
    h.tap_label(&dock);
    h.pump_until("the dock's connect", |_| {
        expect_connection_controller().connected.get_untracked()
    });
    h.pump_until("the stage", |h| h.reads(EMPTY_TITLE));
    h.pump_for(Duration::from_millis(300));
    assert_empty_stage(&h, "after the unlock");
    assert!(h.shown(SIDEBAR_LABEL), "the sidebar is laid out");
}

#[test]
fn the_empty_stage_docks_the_sidebar_over_a_hidden_memory_until_it_is_folded() {
    let _g = serial();
    let _ambient = setup();
    let remembered = || workbench_prefs_handle().get_untracked().rail;
    let mut h = Harness::connected_from_connect(TABLET);
    let prefs = workbench_prefs_handle();
    prefs.publish(WorkbenchPrefs {
        rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
        ..prefs.get_untracked()
    });
    h.settle();
    h.pump_for(Duration::from_millis(300));
    let before = remembered();
    assert_empty_stage(&h, "landscape");
    assert!(h.shown(SIDEBAR_LABEL), "over a hidden rail");
    assert_eq!(remembered(), before, "nothing is written");

    toggle_navigator_chord(&mut h);
    assert!(!h.shown(SIDEBAR_LABEL), "folded");
    assert_eq!(remembered().landscape, RailState::Hidden);
    toggle_navigator_chord(&mut h);
    assert!(h.shown(SIDEBAR_LABEL), "and back");
    assert_eq!(remembered().landscape, RailState::Shown);
}

#[test]
fn a_portrait_empty_stage_keeps_its_drawer_closed() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::connected_from_connect(LARGE_PORTRAIT);
    assert_empty_stage(&h, "portrait");
    assert!(!h.shown(SIDEBAR_LABEL));
    assert!(!WorkbenchUi::ensure().overlay_open.get_untracked());
}

fn toggle_navigator_chord(h: &mut Harness) {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    let chord = InputEvent::Key(KeyEvent {
        key: Key::Character("\\".to_string()),
        modifiers: Modifiers {
            ctrl: !apple,
            meta: apple,
            ..Modifiers::default()
        },
        repeat: false,
    });
    h.root.event(&mut h.state, &chord);
    h.settle();
    h.pump_for(Duration::from_millis(300));
}

#[test]
fn the_collapsed_band_keeps_its_drawer_closed_on_the_empty_stage() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::connected_from_connect(NARROW);
    assert_empty_stage(&h, "the collapsed band");
    assert!(!h.shown(SIDEBAR_LABEL), "the drawer opens on request");
}

#[test]
fn a_connect_on_the_phone_lands_on_sessions_and_an_unfold_opens_no_stage() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected_from_connect(PHONE);
    assert_eq!(paths(), [SESSIONS_ROUTE]);
    assert!(!h.reads(EMPTY_TITLE));

    h.resize(TABLET);
    h.pump_until("the workbench frame", |h| h.workbench_mounted());
    assert_eq!(paths(), [SESSIONS_ROUTE], "the landing was spent");
}

#[test]
fn a_fold_from_the_empty_stage_leaves_the_phone_on_sessions() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected_from_connect(TABLET);
    h.resize(PHONE);
    h.pump_for(Duration::from_millis(300));
    assert_eq!(paths(), [SESSIONS_ROUTE], "{:?}", stack());
    assert!(!h.workbench_mounted());
}

/// The frame's mode switch, resuming the terminal the stage last left.
fn open_mode(h: &mut Harness, target: StageMode) {
    mode::go(
        &app_nav(),
        target,
        muxr::features::terminal::di::terminal_facts().is_some(),
        muxr::workbench::shell::resumable_terminal(),
    );
    h.settle();
    h.pump_for(Duration::from_millis(300));
}

#[test]
fn sessions_with_nothing_attached_opens_the_empty_stage_and_map_the_map() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected_from_connect(TABLET);
    open_mode(&mut h, StageMode::Map);
    assert_eq!(paths(), [SESSIONS_ROUTE], "the map");
    open_mode(&mut h, StageMode::Session);
    assert_empty_stage(&h, "from the map");
    assert!(h.shown(SIDEBAR_LABEL));
    open_mode(&mut h, StageMode::Session);
    assert_empty_stage(&h, "a second tap stays");
}

#[test]
fn the_empty_stage_is_never_the_terminal_sessions_goes_back_to() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    h.pump_until("the terminal remembered", |_| {
        muxr::workbench::shell::resumable_terminal().is_some()
    });
    app_nav().switch_leaf(TERMINAL_ROUTE);
    h.settle();
    h.pump_for(Duration::from_millis(300));
    assert_empty_stage(&h, "the bare route");
    open_mode(&mut h, StageMode::Session);
    assert_empty_stage(&h, "Sessions leaves the stage it is on");

    open_mode(&mut h, StageMode::Map);
    open_mode(&mut h, StageMode::Session);
    let top = stack().pop().unwrap_or_default();
    assert!(
        top.contains("session=zellij:dev") && top.contains("pane=31"),
        "back to the one it left: {top}"
    );
}

#[test]
fn a_switch_settled_from_the_settings_stage_lands_on_the_empty_stage() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", SETTINGS_ROUTE]);
    let mark = app_nav().mark_top();
    app_nav().land_on_sessions(&mark);
    h.settle();
    h.pump_for(Duration::from_millis(300));
    assert_empty_stage(&h, "after the switch");
}

const SECOND_TAB: &str = "/terminal?session=zellij:dev&tab=1";
const THIRD_PANE: &str = "/terminal?session=zellij:dev&tab=2&pane=32";

/// A mounted page whose controller another page cleaned up panics on its next rebuild.
fn assert_mounted_alive(when: &str) {
    for controller in mounted_controllers_for_tests() {
        assert!(
            controller.signals_alive(),
            "a mounted terminal is dead {when}"
        );
    }
}

/// Pops until the stack is back on `/sessions`, settling after each pop; every pop must change
/// what is on top.
fn pop_back_to_sessions(h: &mut Harness) {
    for _ in 0..8 {
        if paths() == [SESSIONS_ROUTE] {
            return;
        }
        let before = stack();
        app_nav().pop();
        h.settle();
        h.pump_for(Duration::from_millis(200));
        assert_ne!(stack(), before, "a pop changed nothing");
        assert_mounted_alive("after a pop");
    }
    assert_eq!(paths(), [SESSIONS_ROUTE], "{:?}", stack());
}

#[test]
fn folding_after_two_picks_of_one_session_and_popping_back_neither_panics_nor_sticks() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    for pick in [SECOND_TAB, THIRD_PANE] {
        app_nav().push(pick);
        h.settle();
        h.await_terminal();
    }
    h.resize(PHONE);
    h.pump_for(Duration::from_millis(500));
    assert!(!h.workbench_mounted());
    assert!(debug_controller().is_some(), "a terminal is mounted");
    assert_mounted_alive("after the fold");

    pop_back_to_sessions(&mut h);
    assert!(debug_controller().is_none(), "no terminal is left");
}

#[test]
fn a_fold_and_an_unfold_with_a_twice_picked_terminal_keep_one_live_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    for pick in [SECOND_TAB, THIRD_PANE] {
        app_nav().push(pick);
        h.settle();
        h.await_terminal();
    }
    debug_controller().expect("a terminal").enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    let (opened, ..) = live_counts_for_tests();

    h.resize(PHONE);
    h.pump_for(Duration::from_millis(500));
    h.resize(TABLET);
    h.pump_for(Duration::from_millis(500));
    assert!(h.workbench_mounted());
    assert!(debug_live_probe().is_some(), "the session is still live");
    assert_eq!(live_counts_for_tests().0, opened, "no second feed opened");
    pop_back_to_sessions(&mut h);
}

#[test]
fn picks_of_one_session_in_the_workbench_never_stack_terminals() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    let (opened, closed, _) = live_counts_for_tests();
    for (round, pick) in [SECOND_TAB, THIRD_PANE, TERMINAL_AT, SECOND_TAB]
        .into_iter()
        .enumerate()
    {
        app_nav().open_terminal(pick);
        h.settle();
        h.await_terminal();
        h.pump_for(Duration::from_millis(300));
        debug_controller()
            .unwrap_or_else(|| panic!("round {round}: no terminal; stack {:?}", stack()))
            .enter_live();
        h.pump_until("the live session", |_| debug_live_probe().is_some());
        assert_eq!(terminal_leaves(), 1, "round {round}: {:?}", stack());
        assert_eq!(paths()[0], SESSIONS_ROUTE);
        assert_eq!(mounted_controllers_for_tests().len(), 1, "round {round}");
    }
    let (now_opened, now_closed, _) = live_counts_for_tests();
    assert_eq!(
        (now_opened - opened) - (now_closed - closed),
        1,
        "only the visible terminal's session is live"
    );
    h.resize(PHONE);
    h.pump_for(Duration::from_millis(500));
    assert_mounted_alive("after the fold");
    pop_back_to_sessions(&mut h);
}

fn terminal_leaves() -> usize {
    paths().iter().filter(|p| *p == TERMINAL_ROUTE).count()
}

const OTHER_SESSION_AT: &str = "/terminal?session=zellij:jumping-peach";

fn pick(h: &mut Harness, location: &str) {
    app_nav().open_terminal(location);
    h.settle();
    h.await_terminal();
    h.pump_for(Duration::from_millis(300));
}

#[test]
fn mode_round_trips_then_a_pick_leave_one_terminal_leaf() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    for round in 0..3 {
        mode::go(&app_nav(), StageMode::Monitor, true, None);
        h.settle();
        mode::go(&app_nav(), StageMode::Session, true, None);
        h.settle();
        pick(&mut h, TERMINAL_AT);
        assert_eq!(terminal_leaves(), 1, "round {round}: {:?}", stack());
        assert_eq!(paths()[0], SESSIONS_ROUTE);
        assert_eq!(mounted_controllers_for_tests().len(), 1, "round {round}");
    }
    h.resize(PHONE);
    h.pump_for(Duration::from_millis(500));
    assert_mounted_alive("after the fold");
    pop_back_to_sessions(&mut h);
}

#[test]
fn a_different_session_pick_in_the_workbench_replaces_the_leaf_and_its_feed() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    let (opened, closed, _) = live_counts_for_tests();
    for target in [TERMINAL_AT, OTHER_SESSION_AT] {
        pick(&mut h, target);
        debug_controller().expect("a terminal").enter_live();
        h.pump_until("the live session", |_| debug_live_probe().is_some());
    }
    assert_eq!(terminal_leaves(), 1, "{:?}", stack());
    assert_eq!(paths()[0], SESSIONS_ROUTE);
    assert!(stack()[1].contains("jumping-peach"), "{:?}", stack());
    assert_eq!(mounted_controllers_for_tests().len(), 1);
    let (now_opened, now_closed, _) = live_counts_for_tests();
    assert_eq!((now_opened - opened) - (now_closed - closed), 1);
    h.resize(PHONE);
    h.pump_for(Duration::from_millis(500));
    assert_mounted_alive("after the fold");
    pop_back_to_sessions(&mut h);
}

#[test]
fn on_the_phone_terminal_picks_still_push() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(PHONE, &["/sessions"]);
    pick(&mut h, TERMINAL_AT);
    assert_eq!(stack().len(), 2, "{:?}", stack());
    pick(&mut h, OTHER_SESSION_AT);
    assert_eq!(stack().len(), 3, "{:?}", stack());
}

#[test]
fn sessions_goes_back_to_the_terminal_the_stage_left() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    h.await_terminal();
    h.pump_until("the terminal remembered", |_| {
        muxr::workbench::shell::resumable_terminal().is_some()
    });

    mode::go(
        &app_nav(),
        StageMode::Settings,
        true,
        muxr::workbench::shell::resumable_terminal(),
    );
    h.settle();
    assert_eq!(paths().last().map(String::as_str), Some(SETTINGS_ROUTE));

    mode::go(
        &app_nav(),
        StageMode::Session,
        false,
        muxr::workbench::shell::resumable_terminal(),
    );
    h.settle();
    let top = stack().last().cloned().unwrap_or_default();
    assert!(
        top.starts_with(TERMINAL_ROUTE) && top.contains("session=zellij:dev"),
        "Sessions reopens the session it left, not the empty stage: {:?}",
        stack()
    );
}

#[test]
fn a_drawer_opened_by_a_reveal_closes_when_the_mode_changes() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", TERMINAL_AT]);
    let prefs = workbench_prefs_handle();
    prefs.publish(WorkbenchPrefs {
        rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
        ..prefs.get_untracked()
    });
    mode::go(&app_nav(), StageMode::Monitor, true, None);
    h.settle();
    support::reveal_navigator();
    let ui = WorkbenchUi::ensure();
    h.pump_until("the drawer", |_| ui.overlay_open.get_untracked());

    mode::go(&app_nav(), StageMode::Map, true, None);
    h.settle();
    h.pump_until("the drawer gone", |_| !ui.overlay_open.get_untracked());
    assert!(
        muxr::stage_host::stage_host().is_some_and(|host| !host.sidebar_docked()),
        "the map lays out no sidebar again"
    );
}

/// The feed a live terminal mounts, held weakly so the test sees whether leaving frees it.
fn live_feed_after_leaving(
    size: Size,
    leave: impl Fn(&mut Harness),
) -> std::rc::Weak<std::cell::RefCell<muxr::features::terminal::data::feeds::demo_feed::DemoFeed>> {
    let mut h = Harness::at(size, &["/sessions", TERMINAL_AT]);
    h.await_terminal();
    debug_controller().expect("a terminal").enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    h.pump_for(Duration::from_millis(300));
    let feed = debug_live_probe()
        .and_then(|probe| probe.feed.as_ref().map(std::rc::Rc::downgrade))
        .expect("a fixture feed");
    leave(&mut h);
    h.pump_for(Duration::from_millis(1000));
    feed
}

#[test]
fn leaving_a_stage_terminal_frees_its_feed() {
    let _g = serial();
    let _ambient = setup();
    let by_mode = live_feed_after_leaving(TABLET, |h| {
        mode::go(&app_nav(), StageMode::Map, true, None);
        h.settle();
    });
    assert_eq!(
        by_mode.strong_count(),
        0,
        "switching the stage to the map closes the attach"
    );
    let by_pop = live_feed_after_leaving(TABLET, |h| {
        app_nav().pop();
        h.settle();
    });
    assert_eq!(
        by_pop.strong_count(),
        0,
        "popping the terminal closes the attach"
    );
}

/// Three panes, the multiplexer's focus on the first, the other two seeded.
fn three_pane_stream() -> Vec<PaneStreamEvent> {
    let rects = [(0, 0, 30, 20), (30, 0, 30, 10), (30, 10, 30, 10)];
    let panes = (1..)
        .zip(rects)
        .map(|(pane_id, (x, y, cols, rows))| PaneEntry {
            pane_id,
            rect: CellRect { x, y, cols, rows },
            title: format!("mirror {pane_id}"),
            focused: pane_id == 1,
        })
        .collect();
    let mut events = vec![PaneStreamEvent::Layout(PaneLayout {
        tab_id: 1,
        area: CellSize { cols: 60, rows: 20 },
        panes,
        focused: Some(1),
        revision: 1,
        unmirrored: Vec::new(),
    })];
    events.extend([2, 3].map(|pane_id| PaneStreamEvent::Render {
        pane_id,
        bytes: b"seed".to_vec(),
        reset: true,
        revision: 1,
        seed: Some(CellSize { cols: 30, rows: 10 }),
    }));
    events
}

#[test]
fn leaving_a_stage_terminal_with_mirrors_up_frees_its_feed_and_emulators() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::at(TABLET, &["/sessions", "/terminal?session=herdr:alpha"]);
    h.await_terminal();
    let controller = debug_controller().expect("a terminal");
    controller.attach_live();
    controller.enter_live();
    h.pump_until("the live session", |_| debug_live_probe().is_some());
    let tick = |h: &mut Harness| {
        let probe = debug_live_probe().expect("live");
        controller.tick_mirrors(
            &mut probe.mirrors.borrow_mut(),
            LinkStatus::Connected,
            "conn-1",
            true,
            Instant::now(),
        );
        h.pump_for(Duration::from_millis(100));
    };
    tick(&mut h);
    for event in three_pane_stream() {
        mock_pane_stream_feed_for_tests().push(event);
    }
    tick(&mut h);

    let (feed, emulators) = {
        let probe = debug_live_probe().expect("live");
        let feed = probe
            .feed
            .as_ref()
            .map(Rc::downgrade)
            .expect("a fixture feed");
        let mirrors = probe.mirrors.borrow();
        assert_eq!(mirrors.snapshot().panes.len(), 3);
        let emulators: Vec<_> = (1..=3)
            .filter_map(|id| mirrors.emulator(id).map(|held| Rc::downgrade(&held)))
            .collect();
        (feed, emulators)
    };
    assert_eq!(emulators.len(), 3);
    assert!(
        node_labels(&h.root).iter().any(|l| l == "mirror 2"),
        "the mirrors are drawn"
    );

    mode::go(&app_nav(), StageMode::Map, true, None);
    h.settle();
    h.pump_for(Duration::from_millis(1000));

    assert_eq!(feed.strong_count(), 0, "the attach closed");
    let held: Vec<_> = emulators.iter().map(|weak| weak.strong_count()).collect();
    assert_eq!(held, [0, 0, 0], "the mirrors went with it");
    assert_eq!(mock_pane_stream_feed_for_tests().open_streams(), 0);
}
