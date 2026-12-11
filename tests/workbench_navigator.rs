//! The workbench navigator's sessions source, mounted through the whole app: with the workbench on,
//! one list poll serves the `/sessions` page and the navigator beside every stage; with it off the
//! page polls alone and pauses under the terminal as it always has.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use frust::{AnyView, Component, GetUntracked, provide_context};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::Size;

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::sessions::data::repositories::MockSessionsRepository;
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_DEV_ID;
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
use muxr::routes::app_nav;
use muxr::workbench::navigator::model::{NavRow, TabRow};
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, metrics_at, node_centers_by_label, node_centers_by_value, pump_frames,
    reprovide_metrics, serial, set_workbench, settle_sized, setup, tap,
};

const LANDSCAPE: Size = Size::new(1194.0, 834.0);
const ATTACH: &str = "\u{2192} attach";
const DEV: &str = "dev";
/// One poll period is one second here, so this window holds three or four ticks of one poller.
const WINDOW: Duration = Duration::from_millis(3_500);
const ONE_POLLER: std::ops::RangeInclusive<u32> = 2..=4;
const DEADLINE: Duration = Duration::from_secs(5);
const TERMINAL_LOAD: Duration = Duration::from_millis(500);

struct CountingSessions {
    lists: AtomicU32,
    agent_fetches: Mutex<Vec<String>>,
    inner: MockSessionsRepository,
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
        spend_cold_start();
        reprovide_metrics(metrics_at(LANDSCAPE.width, LANDSCAPE.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        let repo = Arc::new(CountingSessions {
            lists: AtomicU32::new(0),
            agent_fetches: Mutex::new(Vec::new()),
            inner: MockSessionsRepository::seeded(),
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
        h.frame();
        expect_connection_controller().connect(mock_target());
        app_nav().push("/sessions");
        h.settle();
        h.pump_until("the first load", |h| {
            h.repo.lists() >= 1 && !node_centers_by_value(&h.root, DEV).is_empty()
        });
        h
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

    /// The real attach path: select the row, then the detail header's Attach.
    fn attach_dev(&mut self) {
        let row = node_centers_by_value(&self.root, DEV);
        self.tap_first(row, "the dev row");
        self.pump_until("the detail's attach", |h| {
            !node_centers_by_label(&h.root, ATTACH).is_empty()
        });
        let attach = node_centers_by_label(&self.root, ATTACH);
        self.tap_first(attach, ATTACH);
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
        fetched.iter().all(|id| id == SEEDED_DEV_ID),
        "the agents fetch targets the attached session: {fetched:?}"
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
