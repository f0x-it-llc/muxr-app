//! The workbench navigator's sessions source, mounted through the whole app: with the workbench on,
//! one list poll serves the `/sessions` page and the navigator beside every stage; with it off the
//! page polls alone and pauses under the terminal as it always has.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers};
use frust::{AnyView, Component, GetUntracked, Set, Update, provide_context};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::Size;

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::sessions::data::repositories::MockSessionsRepository;
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_DEV_ID;
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_PEACH_ID;
use muxr::features::sessions::di::{
    SharedSessionsRepository, ShellSessionsHolders, is_shared_sessions, join_shell_sessions,
    shell_sessions_holders,
};
use muxr::features::sessions::domain::entities::{
    CreateSessionParams, RenameRequest, Session, SessionAgent, SessionClient,
};
use muxr::features::sessions::domain::repositories::SessionsRepository;
use muxr::features::settings::di::SharedPreferencesRepository;
use muxr::features::settings::domain::entities::{AppearancePrefs, PollPrefs, Preferences};
use muxr::features::settings::domain::repositories::PreferencesRepository;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::presentation::pages::{
    debug_controller, mounted_controllers_for_tests,
};
use muxr::routes::app_nav;
use muxr::workbench::navigator::model::{NavRow, NavView, TabRow};
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::shell::WorkbenchUi;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, char_key, frame_sized, metrics_at, node_centers_by_label, node_centers_by_value,
    node_labels, node_values, pump_frames, reprovide_metrics, reveal_navigator, serial,
    set_workbench, settle_sized, setup, tap,
};

const LANDSCAPE: Size = Size::new(1194.0, 834.0);
const ATTACH: &str = "\u{2192} attach";
const DEV: &str = "dev";
/// The navigator's overflow button for the dev row: on screen once the list has loaded.
const DEV_ROW: &str = "dev actions";
/// One poll period is one second here, so this window holds three or four ticks of one poller.
const WINDOW: Duration = Duration::from_millis(3_500);
const ONE_POLLER: std::ops::RangeInclusive<u32> = 2..=4;
const DEADLINE: Duration = Duration::from_secs(5);
const TERMINAL_LOAD: Duration = Duration::from_millis(500);

struct CountingSessions {
    lists: AtomicU32,
    agent_fetches: Mutex<Vec<String>>,
    inner: MockSessionsRepository,
    /// While set, a list call waits for `release` before it replies.
    held: AtomicBool,
    waiting: AtomicU32,
    release: tokio::sync::Notify,
}

impl CountingSessions {
    fn lists(&self) -> u32 {
        self.lists.load(Ordering::SeqCst)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for CountingSessions {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        if self.held.load(Ordering::SeqCst) {
            let reply = self.release.notified();
            tokio::pin!(reply);
            reply.as_mut().enable();
            self.waiting.fetch_add(1, Ordering::SeqCst);
            reply.await;
            self.waiting.fetch_sub(1, Ordering::SeqCst);
        }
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
        self.agent_fetches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(session_id.clone());
        self.inner.list_agents(session_id).await
    }

    async fn list_clients(&self, session_id: String) -> Result<Vec<SessionClient>, AppFailure> {
        self.inner.list_clients(session_id).await
    }
}

struct FastPoll {
    workbench: bool,
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl PreferencesRepository for FastPoll {
    async fn load_preferences(&self) -> Result<Preferences, AppFailure> {
        let mut prefs = Preferences::defaults();
        prefs.poll.layout_refresh_secs = 1;
        prefs.workbench.enabled = self.workbench;
        Ok(prefs)
    }

    async fn save_appearance(&self, prefs: AppearancePrefs) -> Result<AppearancePrefs, AppFailure> {
        Ok(prefs)
    }

    async fn save_theme_id(&self, id: String) -> Result<String, AppFailure> {
        Ok(id)
    }

    async fn save_poll_prefs(&self, prefs: PollPrefs) -> Result<PollPrefs, AppFailure> {
        Ok(prefs)
    }
}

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
    repo: Arc<CountingSessions>,
}

impl Harness {
    fn on_sessions(workbench: bool) -> Self {
        Self::mount(workbench, false)
    }

    /// Mounted with the first list reply withheld, so the page's first load is in flight.
    fn first_load_in_flight(workbench: bool) -> Self {
        let mut h = Self::boot(workbench, false, true);
        h.pump_until("the first load waiting", |h| {
            h.repo.waiting.load(Ordering::SeqCst) > 0
        });
        h
    }

    /// `landed`: the connection and the route are set before the first frame, so the frame and
    /// the `/sessions` page mount in one build, as an unlock lands.
    fn mount(workbench: bool, landed: bool) -> Self {
        let mut h = Self::boot(workbench, landed, false);
        h.pump_until("the first load", |h| {
            h.repo.lists() >= 1 && h.dev_row_shown(workbench)
        });
        h
    }

    /// The dev row as this mode shows it: the navigator's row with the workbench on (the stage then
    /// shows the map), the page's row without.
    fn dev_row_shown(&self, workbench: bool) -> bool {
        if workbench {
            !node_centers_by_label(&self.root, DEV_ROW).is_empty()
        } else {
            !node_centers_by_value(&self.root, DEV).is_empty()
        }
    }

    fn boot(workbench: bool, landed: bool, held: bool) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(LANDSCAPE.width, LANDSCAPE.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        let repo = Arc::new(CountingSessions {
            lists: AtomicU32::new(0),
            agent_fetches: Mutex::new(Vec::new()),
            inner: MockSessionsRepository::seeded(),
            held: AtomicBool::new(held),
            waiting: AtomicU32::new(0),
            release: tokio::sync::Notify::new(),
        });
        provide_context(Arc::clone(&repo) as SharedSessionsRepository);
        provide_context(Arc::new(FastPoll { workbench }) as SharedPreferencesRepository);
        reprovide_metrics(metrics_at(LANDSCAPE.width, LANDSCAPE.height));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
            repo,
        };
        set_workbench(workbench);
        if landed {
            expect_connection_controller().connect(mock_target());
            app_nav().push("/sessions");
        } else {
            h.frame();
            expect_connection_controller().connect(mock_target());
            app_nav().push("/sessions");
        }
        h.settle();
        if workbench {
            h.reveal_navigator();
        }
        h
    }

    /// The map shows the strip alone: the navigator comes out on the reveal request.
    fn reveal_navigator(&mut self) {
        reveal_navigator();
        self.pump_until("the navigator revealed", |_| {
            WorkbenchUi::ensure().rail_revealed.get_untracked()
        });
        self.settle();
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            LANDSCAPE,
        )
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            LANDSCAPE,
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

    /// List calls made while frames are pumped for [`WINDOW`].
    fn lists_over_window(&mut self) -> u32 {
        let before = self.repo.lists();
        let until = Instant::now() + WINDOW;
        while Instant::now() < until {
            self.pump();
        }
        self.repo.lists() - before
    }

    fn tap_first(&mut self, points: Vec<kurbo::Point>, what: &str) {
        let point = *points
            .first()
            .unwrap_or_else(|| panic!("nothing to tap for {what}"));
        tap(&mut self.root, &mut self.state, point);
        self.settle();
    }

    /// The real attach path: the navigator's row attaches at once; without the workbench the
    /// row is selected and the detail header's Attach follows.
    fn attach_dev(&mut self) {
        let row = if NavigatorSource::current().is_some() {
            node_centers_by_label(&self.root, DEV)
        } else {
            node_centers_by_value(&self.root, DEV)
        };
        self.tap_first(row, "the dev row");
        if app_nav().on_sessions() {
            self.pump_until("the detail's attach", |h| {
                !node_centers_by_label(&h.root, ATTACH).is_empty()
            });
            let attach = node_centers_by_label(&self.root, ATTACH);
            self.tap_first(attach, ATTACH);
        }
        assert!(!app_nav().on_sessions(), "Attach pushed the terminal");
        self.let_the_terminal_load();
    }

    /// The terminal reads the session list once while it loads its workspace; a window measured
    /// after that read counts only the list poll.
    fn let_the_terminal_load(&mut self) {
        let until = Instant::now() + TERMINAL_LOAD;
        while Instant::now() < until {
            self.pump();
        }
    }
}

#[test]
fn with_the_workbench_on_one_list_poll_runs_on_sessions_and_keeps_running_under_the_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    assert!(
        NavigatorSource::current().is_some(),
        "the frame owns a source"
    );
    assert!(
        !node_centers_by_label(&h.root, "Close map").is_empty(),
        "/sessions shows the map, which joins the frame's poll"
    );

    let on_sessions = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&on_sessions),
        "one poller while /sessions joins the frame's: {on_sessions}"
    );

    h.attach_dev();
    let under_terminal = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&under_terminal),
        "the frame's poll keeps the navigator fresh, alone: {under_terminal}"
    );
}

#[test]
fn with_the_workbench_off_the_page_polls_alone_and_pauses_under_the_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(false);
    assert!(NavigatorSource::current().is_none(), "no frame, no source");
    assert!(
        join_shell_sessions().is_none(),
        "nothing for a page to join"
    );

    let on_sessions = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&on_sessions),
        "the page's own poller: {on_sessions}"
    );

    h.attach_dev();
    assert_eq!(h.lists_over_window(), 0, "covered, the page's poll pauses");
}

#[test]
fn switching_the_workbench_on_over_a_mounted_page_polls_through_that_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(false);

    set_workbench(true);
    h.settle();
    assert!(NavigatorSource::current().is_some());
    let lists = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&lists),
        "the frame adopts the page's poller instead of starting one: {lists}"
    );

    set_workbench(false);
    h.settle();
    assert!(NavigatorSource::current().is_none());
    let lists = h.lists_over_window();
    assert!(ONE_POLLER.contains(&lists), "the page polls on: {lists}");
}

#[test]
fn switching_the_workbench_off_leaves_the_page_a_live_poller() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);

    set_workbench(false);
    h.settle();
    assert!(NavigatorSource::current().is_none());
    let lists = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&lists),
        "the page keeps the frame's controller and its one poll: {lists}"
    );
}

/// The validator's sequence, as switching the workbench on over a mounted `/sessions` plays it: the
/// frame enters and polls through the page's own controller, then that page unmounts under it
/// (the stage re-mounts inside the frame). The frame must take the list over without a gap.
#[test]
fn the_page_that_lent_its_poller_leaving_hands_the_list_to_the_frame() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(false);
    let row = node_centers_by_value(&h.root, DEV);
    h.tap_first(row, "the dev row");
    assert_eq!(
        shell_sessions_holders(),
        Some(ShellSessionsHolders {
            frame_started: false,
            frame_holds: false,
            pages: 1,
        }),
        "the page polls its own controller"
    );
    let before = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&before),
        "the page's own poller: {before}"
    );

    set_workbench(true);
    h.settle();
    let source = NavigatorSource::current().expect("the frame owns a source");
    let controller = source.sessions().controller;
    assert!(
        is_shared_sessions(&controller),
        "the frame polls a live shared controller, not the page's disposed one"
    );
    assert_eq!(
        shell_sessions_holders(),
        Some(ShellSessionsHolders {
            frame_started: true,
            frame_holds: true,
            pages: 1,
        }),
        "the frame took the poller over and the re-mounted page joined it"
    );
    assert!(
        controller.loaded.get_untracked() && controller.selected.get_untracked().is_some(),
        "the list and the selection carried over from the page's controller"
    );

    let polls = controller.polls_taken();
    let after = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&after),
        "the same cadence after the page left, from one poller: {after}"
    );
    assert!(
        controller.polls_taken() > polls,
        "the frame's controller is the one polling"
    );
}

/// The reverse: the frame leaves while the page sharing its poller stays, and the page polls on.
#[test]
fn the_frame_leaving_while_the_page_stays_leaves_the_page_polling() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(false);
    set_workbench(true);
    h.settle();
    let source = NavigatorSource::current().expect("the frame owns a source");
    let controller = source.sessions().controller;
    let before = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&before),
        "one poller while the frame holds the list: {before}"
    );

    set_workbench(false);
    h.settle();
    assert!(NavigatorSource::current().is_none(), "the frame left");
    assert_eq!(
        shell_sessions_holders(),
        Some(ShellSessionsHolders {
            frame_started: true,
            frame_holds: false,
            pages: 1,
        }),
        "the page alone holds the poller the frame started"
    );
    assert!(is_shared_sessions(&controller), "the same controller");
    let polls = controller.polls_taken();
    let after = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&after),
        "the page polls on, alone: {after}"
    );
    assert!(
        controller.polls_taken() > polls,
        "and it is that controller"
    );
}

fn tab_rows_of(source: &NavigatorSource, session_id: &str) -> Vec<TabRow> {
    source
        .model()
        .map(|model| {
            model
                .sections
                .into_iter()
                .flat_map(|section| section.rows)
                .filter_map(|row| match row {
                    NavRow::Tab(tab) if tab.session_id == session_id => Some(tab),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn the_attached_session_expands_into_its_tabs_and_its_agents_are_fetched() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    h.attach_dev();
    let source = NavigatorSource::current().expect("the frame owns a source");
    h.pump_until("the attached tabs", |_| {
        !tab_rows_of(&source, SEEDED_DEV_ID).is_empty()
    });

    let rows = tab_rows_of(&source, SEEDED_DEV_ID);
    let names: Vec<&str> = rows.iter().map(|tab| tab.name.as_str()).collect();
    assert_eq!(names, ["btop", "lumen-api", "harbor", "devbox"]);
    let active: Vec<&str> = rows
        .iter()
        .filter(|tab| tab.is_active)
        .map(|tab| tab.name.as_str())
        .collect();
    assert_eq!(active, ["devbox"], "the active tab is the one marked");

    let controller = source.sessions().controller;
    assert_eq!(
        controller.selected.get_untracked().as_deref(),
        Some(SEEDED_DEV_ID),
        "the attached session is the selection"
    );
    h.let_the_terminal_load();
    let fetched = h
        .repo
        .agent_fetches
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    assert!(
        fetched
            .iter()
            .all(|id| id == SEEDED_DEV_ID || id == SEEDED_HERDR_ID),
        "only the attached session and a blocking one are fetched: {fetched:?}"
    );
}

#[test]
fn leaving_the_terminal_collapses_the_expansion() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    h.attach_dev();
    let source = NavigatorSource::current().expect("the frame owns a source");
    h.pump_until("the attached tabs", |_| {
        !tab_rows_of(&source, SEEDED_DEV_ID).is_empty()
    });

    app_nav().go("/sessions");
    h.settle();
    let source = NavigatorSource::current().expect("the frame owns a source");
    h.pump_until("the expansion to go", |_| {
        source.attached.get_untracked().is_none()
    });
    assert!(
        tab_rows_of(&source, SEEDED_DEV_ID).is_empty(),
        "no terminal, no expanded rows"
    );
}

fn has_label(h: &Harness, label: &str) -> bool {
    node_labels(&h.root).iter().any(|l| l == label)
}

fn has_value(h: &Harness, value: &str) -> bool {
    node_values(&h.root).iter().any(|v| v == value)
}

impl Harness {
    fn tap_label(&mut self, label: &str) {
        let points = node_centers_by_label(&self.root, label);
        self.tap_first(points, label);
    }

    fn mod_p(&mut self) {
        let apple = cfg!(any(target_os = "macos", target_os = "ios"));
        let modifiers = Modifiers {
            ctrl: !apple,
            meta: apple,
            ..Modifiers::default()
        };
        self.root.event(
            &mut self.state,
            &InputEvent::Key(KeyEvent {
                key: Key::Character("p".to_string()),
                modifiers,
                repeat: false,
            }),
        );
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.root.event(&mut self.state, &char_key(&c.to_string()));
            self.settle();
        }
    }
}

#[test]
fn the_navigator_shows_the_server_header_chips_filter_and_counts() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::on_sessions(true);

    assert!(has_value(&h, "mock.example"), "the server label");
    assert!(
        node_values(&h.root)
            .iter()
            .any(|v| v.starts_with("muxrd ") && v.contains("ms")),
        "version and latency"
    );
    assert!(has_label(&h, "mock.example server menu"));
    assert!(has_label(&h, "tls"), "the trust posture");
    assert!(has_value(&h, "zellij 0.44.3"), "a backend pill");
    assert!(has_label(&h, "Filter sessions, tabs and panes"));
    assert!(has_label(&h, "\u{2318}P"), "the key cap");
    assert!(has_label(&h, "sessions 5"));
    assert!(has_label(&h, "agents 4"));
}

#[test]
fn the_sessions_view_groups_rows_by_backend() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::on_sessions(true);

    for label in [
        "zellij",
        "dev",
        "jumping-peach",
        "herdr",
        "tmux",
        "ops",
        "rex",
        "api server",
        "New zellij session",
        "New tmux session",
        "New rex session",
        "dev actions",
    ] {
        assert!(has_label(&h, label), "{label}");
    }
    assert!(!has_label(&h, "New herdr session"), "herdr takes no create");
    assert!(has_value(&h, "one session"), "herdr's caption");
    // The saved caption is painted meta text, which semantics do not publish: the model carries it.
    let source = NavigatorSource::current().expect("the frame owns a source");
    let saved: Vec<String> = source
        .model()
        .into_iter()
        .flat_map(|model| model.sections)
        .flat_map(|section| section.rows)
        .filter_map(|row| match row {
            NavRow::Saved(session) => Some(session.name),
            _ => None,
        })
        .collect();
    assert_eq!(saved, ["jumping-peach"], "the saved row");
}

#[test]
fn typing_in_the_filter_narrows_the_rows_and_mod_p_focuses_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    assert!(has_label(&h, "jumping-peach actions"));

    h.mod_p();
    h.type_text("ops");

    assert!(has_label(&h, "ops actions"), "the match stays");
    assert!(
        !has_label(&h, "jumping-peach actions"),
        "the rest narrows away"
    );
    assert!(!has_label(&h, "dev actions"));
}

#[test]
fn the_agents_view_lists_agents_and_a_row_attaches_to_its_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    let source = NavigatorSource::current().expect("the frame owns a source");
    source
        .sessions()
        .controller
        .select_and_refresh_agents(SEEDED_HERDR_ID);
    h.pump_until("the agents", |h| {
        source
            .model()
            .is_some_and(|model| model.view == NavView::Sessions)
            && !source
                .sessions()
                .controller
                .agents
                .get_untracked()
                .is_empty()
            && h.repo
                .agent_fetches
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|id| id == SEEDED_HERDR_ID)
    });

    h.tap_label("agents 4");
    assert!(!has_label(&h, "dev actions"), "no session rows");
    for name in ["reviewer", "planner", "scout", "notes"] {
        assert!(has_label(&h, name), "{name}");
    }

    h.tap_label("scout");
    assert!(
        !app_nav().on_sessions(),
        "an agent of another session attaches"
    );
}

#[test]
fn tapping_a_session_row_navigates_to_its_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    assert!(app_nav().on_sessions());

    h.tap_label("dev");

    assert!(!app_nav().on_sessions(), "attached");
    assert!(debug_controller().is_some(), "the terminal mounted");
}

#[test]
fn tapping_a_tab_of_the_attached_session_moves_the_terminal_without_navigating() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    h.attach_dev();
    let source = NavigatorSource::current().expect("the frame owns a source");
    h.pump_until("the attached tabs", |_| {
        !tab_rows_of(&source, SEEDED_DEV_ID).is_empty()
    });
    let before = debug_controller().expect("the terminal");
    clear_verb_log_for_tests();

    h.tap_label("btop");
    h.let_the_terminal_load();

    assert!(
        verb_log_for_tests()
            .iter()
            .any(|v| v.starts_with("go_to_tab")),
        "{:?}",
        verb_log_for_tests()
    );
    assert!(
        Arc::ptr_eq(&before, &debug_controller().expect("still mounted")),
        "no navigation: the same terminal"
    );
}

#[test]
fn the_overflow_menu_of_a_session_row_offers_info_rename_and_kill() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);

    h.tap_label("dev actions");

    for entry in ["Info", "Rename", "Kill"] {
        assert!(has_label(&h, entry), "{entry}");
    }
}

#[test]
fn read_only_hides_every_mutating_affordance() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    h.attach_dev();
    h.pump_until("the new tab row", |h| has_label(h, "+ new tab"));

    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    h.settle();

    assert!(!has_label(&h, "+ new tab"));
    assert!(!has_label(&h, "New zellij session"));
    assert!(!has_label(&h, "New tmux session"));
    h.tap_label("dev actions");
    assert!(has_label(&h, "Info"));
    assert!(!has_label(&h, "Kill"), "no kill while read-only");
}

#[test]
fn a_refresh_in_flight_survives_the_navigator_inputs_changing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount(true, true);
    let source = NavigatorSource::current().expect("the frame owns a source");
    let controller = source.sessions().controller;

    h.repo.held.store(true, Ordering::SeqCst);
    h.pump_until("a poll waiting on its reply", |h| {
        h.repo.waiting.load(Ordering::SeqCst) > 0
    });

    h.mod_p();
    h.type_text("ops");
    source.view.set(NavView::Agents);
    h.settle();

    assert!(
        Arc::ptr_eq(
            &NavigatorSource::current()
                .expect("source")
                .sessions()
                .controller,
            &controller
        ),
        "the frame's controller is the one the refresh holds"
    );
    h.repo.held.store(false, Ordering::SeqCst);
    h.repo.release.notify_waiters();
    h.pump_until("the reply landing", |h| {
        h.repo.waiting.load(Ordering::SeqCst) == 0
    });
    for _ in 0..5 {
        h.pump();
    }
}

#[test]
fn a_page_that_mounted_first_leaving_for_the_frame_mid_load_drops_its_reply() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::first_load_in_flight(false);
    set_workbench(true);
    h.settle();
    h.reveal_navigator();
    assert!(
        NavigatorSource::current().is_some(),
        "the frame took over from the page"
    );

    h.repo.held.store(false, Ordering::SeqCst);
    h.repo.release.notify_waiters();
    h.pump_until("the reply landing", |h| {
        h.repo.waiting.load(Ordering::SeqCst) == 0
    });
    h.pump_until("the frame's list", |h| h.dev_row_shown(true));
}

/// Attaching a second session from the navigator while a terminal is mounted must leave exactly
/// one publisher: the first terminal rebuilding on its own signals may not take the view back.
#[test]
fn attaching_a_second_session_leaves_one_terminal_publishing_the_attached_view() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::on_sessions(true);
    h.attach_dev();
    let source = NavigatorSource::current().expect("the frame owns a source");
    h.pump_until("the first attached tabs", |_| {
        !tab_rows_of(&source, SEEDED_DEV_ID).is_empty()
    });
    let first = debug_controller().expect("the first terminal");

    h.tap_label("jumping-peach");
    h.let_the_terminal_load();
    let second = debug_controller().expect("the second terminal");
    assert!(
        !Arc::ptr_eq(&first, &second),
        "a second session, a second controller"
    );
    let source = NavigatorSource::current().expect("the frame owns a source");

    let attached_id = || source.attached.get_untracked().map(|view| view.session_id);
    assert_eq!(attached_id().as_deref(), Some(SEEDED_PEACH_ID));
    for round in 0..12 {
        second.lines.update(|_| {});
        for _ in 0..4 {
            h.pump();
        }
        assert_eq!(
            attached_id().as_deref(),
            Some(SEEDED_PEACH_ID),
            "round {round}: the attached view stays the second session's"
        );
    }

    let leaves = app_nav()
        .inner_stack_for_tests()
        .iter()
        .filter(|l| l.starts_with("/terminal"))
        .count();
    assert_eq!(leaves, 1, "the workbench stage holds one terminal leaf");
    assert_eq!(mounted_controllers_for_tests().len(), 1);
}

#[test]
fn a_community_theme_navigator_rows_paint_no_fill_at_rest() {
    let _g = serial();
    let _ambient = setup();
    provide_context(muxr::ui::themes::theme_for(
        "dracula",
        frust_glyph::baseline(),
    ));
    let mut h = Harness::on_sessions(true);
    let scene = h.settle();
    let rows: Vec<frust_core::accesskit::Rect> = h
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == frust_core::accesskit::Role::Button)
        .filter(|(_, node)| matches!(node.label(), Some("dev" | "herdr")))
        .filter_map(|(_, node)| node.bounds())
        .collect();
    assert!(rows.len() >= 2, "session rows are on screen: {rows:?}");
    let covers = |origin: kurbo::Point, size: Size, row: &frust_core::accesskit::Rect| {
        origin.x < row.x1
            && origin.x + size.width > row.x0
            && origin.y < row.y1
            && origin.y + size.height > row.y0
            && size.width >= row.width() - 1.0
            && size.height <= row.height() + 1.0
    };
    for row in &rows {
        assert!(
            !scene.fills.iter().any(|(o, s, _)| covers(*o, *s, row)),
            "a square fill under {row:?}"
        );
        assert!(
            !scene
                .rounded_fills
                .iter()
                .any(|(o, s, _, _)| covers(*o, *s, row)),
            "a rounded fill under {row:?}"
        );
    }
}
