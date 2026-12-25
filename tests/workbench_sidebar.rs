//! The tablet sidebar mounted headless: its rows, notice and actions from plain mock data, then
//! over the frame's shared poller beside a live `/sessions` page.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use frust::{AnyView, Component, GetUntracked, SizedBox, any, provide_context, row};
use frust_core::accesskit::Role;
use frust_core::{PointerButton, RenderRoot};
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::agents::AgentSummary;
use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::attention::di::{PanePreview, WaitingAgent, WaitingElsewhere};
use muxr::features::monitor::di::VitalsSummary;
use muxr::features::sessions::data::repositories::MockSessionsRepository;
use muxr::features::sessions::di::{SharedSessionsRepository, shell_sessions_holders};
use muxr::features::sessions::domain::entities::{
    CreateSessionParams, LayoutSummary, RenameRequest, Session, SessionAgent, SessionBackend,
    SessionClient, SessionStatus, ThirdMetric,
};
use muxr::features::sessions::domain::repositories::SessionsRepository;
use muxr::features::settings::di::SharedPreferencesRepository;
use muxr::features::settings::domain::entities::{AppearancePrefs, PollPrefs, Preferences};
use muxr::features::settings::domain::repositories::PreferencesRepository;
use muxr::routes::app_nav;
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::sidebar::model::{SidebarInputs, SidebarModel};
use muxr::workbench::sidebar::view::{SidebarActions, live_actions, live_model, sidebar};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    frame_sized, long_press, metrics_at, node_by_label, node_center_by_label, node_labels,
    node_values, pointer, pump_frames, reprovide_metrics, serial, set_workbench, settle_sized,
    setup, tap,
};

const WINDOW_SIZE: Size = Size::new(1194.0, 834.0);
const SERVER: &str = "precision, connected. Switch server";

#[derive(Default)]
struct State {
    events: Vec<String>,
    /// The window rect the last anchored action was given.
    anchor: Option<kurbo::Rect>,
}

fn recording() -> SidebarActions<State> {
    fn note(state: &mut State, event: impl Into<String>) {
        state.events.push(event.into());
    }
    SidebarActions {
        open_server_menu: std::rc::Rc::new(|state: &mut State, anchor| {
            state.anchor = Some(anchor);
            note(state, "server menu");
        }),
        open_session_info: std::rc::Rc::new(|state: &mut State, anchor, id: &str| {
            state.anchor = Some(anchor);
            note(state, format!("info {id}"));
        }),
        attach: std::rc::Rc::new(|state: &mut State, id: &str| note(state, format!("attach {id}"))),
        open_new_session: std::rc::Rc::new(|state: &mut State| note(state, "new session")),
        open_settings: std::rc::Rc::new(|state: &mut State| note(state, "settings")),
        open_monitor: std::rc::Rc::new(|state: &mut State| note(state, "monitor")),
        open_agent: std::rc::Rc::new(|state: &mut State, agent: &WaitingAgent| {
            note(state, format!("agent {}", agent.key))
        }),
        switch_server: std::rc::Rc::new(|state: &mut State, endpoint: &str| {
            note(state, format!("switch {endpoint}"))
        }),
    }
}

type Logic = Box<dyn FnMut(&mut State) -> AnyView<State>>;

struct Mounted {
    root: RenderRoot<State, AnyView<State>>,
    logic: Logic,
    state: State,
    tcx: TextContext,
}

impl Mounted {
    fn new(model: impl Fn() -> SidebarModel + 'static) -> Mounted {
        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut mounted = Mounted {
            root,
            logic: Box::new(move |_| any(sidebar(&model(), &recording()))),
            state: State::default(),
            tcx: TextContext::new(),
        };
        mounted.frame();
        mounted
    }

    fn frame(&mut self) {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            WINDOW_SIZE,
        );
    }

    fn center(&self, label: &str) -> Point {
        node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", node_labels(&self.root)))
    }

    /// The events a tap on `label` produced.
    fn tap(&mut self, label: &str) -> Vec<String> {
        let at = self.center(label);
        tap(&mut self.root, &mut self.state, at);
        self.frame();
        std::mem::take(&mut self.state.events)
    }

    fn texts(&self) -> Vec<String> {
        let mut texts = node_values(&self.root);
        texts.extend(node_labels(&self.root));
        texts
    }

    fn shows(&self, text: &str) -> bool {
        self.texts().iter().any(|shown| shown == text)
    }

    fn top(&self, label: &str) -> f64 {
        node_by_label(&self.root, label)
            .and_then(|node| node.bounds())
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", node_labels(&self.root)))
            .y0
    }

    /// Each session row as `(name, tag)`, top to bottom: the pass lists a row's text before the
    /// row's own node.
    fn session_rows(&self) -> Vec<(String, String)> {
        let nodes = self.root.semantics().nodes;
        let tags = ["zellij", "herdr", "tmux", "rex", "saved"];
        let mut rows = Vec::new();
        let mut tag = None;
        for (_, node) in &nodes {
            if node.role() == Role::Button {
                if let (Some(name), Some(tag)) = (node.label(), tag.take()) {
                    rows.push((name.to_string(), tag));
                }
            } else if let Some(value) = node.value()
                && tags.contains(&value)
            {
                tag = Some(value.to_string());
            }
        }
        rows
    }
}

fn session(name: &str, backend: SessionBackend, status: SessionStatus) -> Session {
    Session {
        id: format!("id-{name}"),
        name: name.to_string(),
        status,
        backend,
        age_secs: 0,
        has_bell: false,
        is_current: false,
        layout: LayoutSummary {
            tabs: 1,
            panes: 1,
            third: ThirdMetric::Clients(0),
            preview: Vec::new(),
            tabs_detail: Vec::new(),
            space: None,
        },
        agents: None,
    }
}

fn mock_sessions() -> Vec<Session> {
    let running = |name, backend| session(name, backend, SessionStatus::Running);
    let mut sessions = vec![
        session(
            "peach",
            SessionBackend::Zellij,
            SessionStatus::Resurrectible,
        ),
        running("work", SessionBackend::Tmux),
        running("agents", SessionBackend::Herdr),
        running("dev", SessionBackend::Zellij),
    ];
    sessions[2].agents = Some(AgentSummary {
        total: 2,
        working: 2,
        ..AgentSummary::default()
    });
    sessions[1].has_bell = true;
    sessions[3].is_current = true;
    sessions
}

fn waiting() -> WaitingAgent {
    WaitingAgent {
        key: "id-api#4".to_string(),
        session_id: "id-api".to_string(),
        session_name: "api".to_string(),
        backend: SessionBackend::Herdr,
        space_id: None,
        tab: Some(0),
        tab_name: "migrate".to_string(),
        pane_id: 4,
        kind: "claude".to_string(),
        agent_name: Some("claude".to_string()),
        summary: Some("asks to edit keybar.rs".to_string()),
        change_seq: 1,
        state_since_unix_s: None,
        preview: PanePreview::Unsupported,
        replies: Vec::new(),
    }
}

fn elsewhere() -> WaitingElsewhere {
    WaitingElsewhere {
        endpoint: "studio.lan:7777".to_string(),
        label: "studio".to_string(),
        blocked: 2,
        age: "2h ago".to_string(),
    }
}

#[derive(Clone, Copy, Default)]
struct Scene {
    waiting: bool,
    read_only: bool,
    unverified: bool,
    lost: bool,
    strained: bool,
}

fn model(scene: Scene) -> SidebarModel {
    let sessions = mock_sessions();
    let critical = VitalsSummary {
        cpu_percent: 99.0,
        memory_used_fraction: 0.1,
        fullest_disk: None,
    };
    SidebarModel::build(SidebarInputs {
        label: "precision",
        connected: true,
        banner: None,
        offline: scene.lost.then(|| "studio".to_string()),
        reconnecting: false,
        trust: Some(if scene.unverified {
            TrustMode::NoVerification
        } else {
            TrustMode::System
        }),
        read_only: scene.read_only,
        health: scene.strained.then_some(&critical),
        update: None,
        backends: &[SessionBackend::Zellij, SessionBackend::Herdr],
        sessions: &sessions,
        loaded: true,
        recency: &HashMap::from([("id-agents".to_string(), 7)]),
        attached: Some("id-dev"),
        needs_you: scene.waiting.then(waiting).into_iter().collect(),
        elsewhere: scene.waiting.then(elsewhere).into_iter().collect(),
    })
}

fn mounted(scene: Scene) -> Mounted {
    Mounted::new(move || model(scene))
}

#[test]
fn rows_follow_the_home_order_with_their_tags_and_the_attached_one_is_selected() {
    let _g = serial();
    let _ambient = setup();
    let h = mounted(Scene::default());

    let rows = h.session_rows();
    let rows: Vec<(&str, &str)> = rows
        .iter()
        .map(|(name, tag)| (name.as_str(), tag.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("dev", "zellij"),
            ("agents", "herdr"),
            ("work", "tmux"),
            ("peach", "saved"),
        ]
    );
    let selected: Vec<&str> = ["dev", "agents", "work", "peach"]
        .into_iter()
        .filter(|name| node_by_label(&h.root, name).and_then(|n| n.is_selected()) == Some(true))
        .collect();
    assert_eq!(selected, ["dev"]);
    assert!(h.shows("2 agents working") && h.shows("Bell"));
    assert!(h.shows("SESSIONS"));
    assert!(!h.shows("NEEDS YOU"), "nothing waits");
    assert!(h.top(SERVER) < h.top("dev"));
    assert!(h.top("New session") < h.top("Settings"));
    assert!(
        h.top("Settings") > WINDOW_SIZE.height - 70.0,
        "the foot sits at the bottom"
    );
}

#[test]
fn a_blocked_agent_and_another_server_lead_the_list_and_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mounted(Scene {
        waiting: true,
        ..Scene::default()
    });

    assert!(h.shows("NEEDS YOU"));
    let agent = waiting().open_label();
    assert!(h.top(&agent) < h.top("dev"));
    assert!(
        node_by_label(&h.root, "Switch to studio")
            .and_then(|node| node.description().map(str::to_string))
            .is_some_and(|line| line.contains("as of 2h ago"))
    );
    assert_eq!(h.tap(&agent), ["agent id-api#4"]);
    assert_eq!(h.tap("Switch to studio"), ["switch studio.lan:7777"]);
}

#[test]
fn each_action_fires_once_with_its_argument() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mounted(Scene::default());

    assert_eq!(h.tap(SERVER), ["server menu"]);
    let anchor = h.state.anchor.expect("an anchor");
    assert!(anchor.contains(h.center(SERVER)), "{anchor:?}");
    assert_eq!(anchor.height(), 56.0);

    assert_eq!(h.tap("Settings"), ["settings"]);
    assert_eq!(h.tap("New session"), ["new session"]);
    assert_eq!(h.tap("work"), ["attach id-work"]);
    assert_eq!(h.tap("peach"), ["attach id-peach"]);

    let at = h.center("work");
    long_press(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, at);
    assert_eq!(std::mem::take(&mut h.state.events), ["info id-work"]);
    let anchor = h.state.anchor.take().expect("an anchor");
    assert!(anchor.contains(at), "{anchor:?}");
    assert_eq!(anchor.height(), 44.0);

    let at = h.center("agents");
    for phase in [
        frust::authoring::PointerPhase::Down,
        frust::authoring::PointerPhase::Up,
    ] {
        let mut event = pointer(phase, at);
        if let frust::authoring::InputEvent::Pointer(pointer) = &mut event {
            pointer.button = PointerButton::Secondary;
        }
        h.root.event(&mut h.state, &event);
    }
    h.frame();
    assert_eq!(std::mem::take(&mut h.state.events), ["info id-agents"]);
    assert!(h.state.anchor.is_some_and(|anchor| anchor.contains(at)));
}

#[test]
fn only_the_first_notice_shows_and_its_action_leads_on() {
    let _g = serial();
    let _ambient = setup();
    const UNVERIFIED: &str = "Connection is not verified";

    let quiet = mounted(Scene::default());
    assert!(!quiet.shows(UNVERIFIED) && !quiet.shows("View only"));

    let watcher = mounted(Scene {
        read_only: true,
        ..Scene::default()
    });
    assert!(watcher.shows("View only"));
    assert!(!watcher.shows("New session"), "a watcher creates nothing");

    let mut unverified = mounted(Scene {
        unverified: true,
        read_only: true,
        ..Scene::default()
    });
    assert!(unverified.shows(UNVERIFIED) && !unverified.shows("View only"));
    assert!(unverified.top(SERVER) < unverified.top("Details"));
    assert!(unverified.top("Details") < unverified.top("dev"));
    assert_eq!(unverified.tap("Details"), ["settings"]);

    let mut lost = mounted(Scene {
        lost: true,
        unverified: true,
        ..Scene::default()
    });
    assert!(lost.shows("Couldn't reach studio") && !lost.shows(UNVERIFIED));
    assert_eq!(lost.tap("Servers"), ["server menu"]);
    let anchor = lost.state.anchor.expect("the server row's anchor");
    assert!(anchor.contains(lost.center(SERVER)), "{anchor:?}");
}

#[test]
fn a_critical_host_notices_and_its_action_opens_the_monitor() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mounted(Scene {
        strained: true,
        ..Scene::default()
    });

    assert!(h.shows("CPU is at 99%"));
    assert_eq!(h.tap("Monitor"), ["monitor"]);
}

struct CountingSessions {
    lists: AtomicU32,
    inner: MockSessionsRepository,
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

struct FastPoll;

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl PreferencesRepository for FastPoll {
    async fn load_preferences(&self) -> Result<Preferences, AppFailure> {
        let mut prefs = Preferences::defaults();
        prefs.poll.layout_refresh_secs = 1;
        prefs.workbench.enabled = false;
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

type LiveLogic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

/// The app with the workbench off, so `/sessions` is the page, beside the sidebar over the
/// frame's shared source.
struct Live {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: LiveLogic,
    state: AppState,
    tcx: TextContext,
    repo: Arc<CountingSessions>,
}

impl Live {
    fn mount() -> Live {
        let mut throwaway = MuxrApp.init();
        let _ = MuxrApp.build(&mut throwaway);
        reprovide_metrics(metrics_at(WINDOW_SIZE.width, WINDOW_SIZE.height));
        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        let repo = Arc::new(CountingSessions {
            lists: AtomicU32::new(0),
            inner: MockSessionsRepository::seeded(),
        });
        provide_context(Arc::clone(&repo) as SharedSessionsRepository);
        provide_context(Arc::new(FastPoll) as SharedPreferencesRepository);
        reprovide_metrics(metrics_at(WINDOW_SIZE.width, WINDOW_SIZE.height));
        set_workbench(false);
        expect_connection_controller().connect(ConnectTarget {
            host: "mock.example".to_string(),
            port: 7777,
            trust_mode: TrustMode::System,
            label: "Mock rig".to_string(),
            offer_credential: false,
            token: zeroize::Zeroizing::new(String::new()),
            remember: false,
            fingerprint: None,
        });
        app_nav().push("/sessions");
        let builds = Cell::new(0_u32);
        let logic = move |state: &mut AppState| {
            let app = MuxrApp.build(state);
            builds.set(builds.get() + 1);
            let source = NavigatorSource::ensure();
            let actions = live_actions(&app_nav(), &state.overlays, &source);
            let side = live_model(&source).map(|model| sidebar(&model, &actions));
            let side = match side {
                Some(side) => any(side),
                None => any(SizedBox::<AppState>(Some(248.0), None)),
            };
            any(row::<AppState>().child(side).flex(1, app))
        };
        Live {
            root,
            logic: Box::new(logic),
            state,
            tcx: TextContext::new(),
            repo,
        }
    }

    fn settle(&mut self) {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            WINDOW_SIZE,
        );
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Live) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump();
        }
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

    fn lists_over_window(&mut self) -> u32 {
        let before = self.repo.lists.load(Ordering::SeqCst);
        let until = Instant::now() + Duration::from_millis(3_500);
        while Instant::now() < until {
            self.pump();
        }
        self.repo.lists.load(Ordering::SeqCst) - before
    }
}

#[test]
fn the_sidebar_and_a_sessions_page_share_one_poll_and_a_row_attaches() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Live::mount();
    h.settle();
    const ROW: &str = "mock.example, connected. Switch server";
    h.pump_until("the sidebar's sessions and its waiting agent", |h| {
        node_by_label(&h.root, "dev").is_some()
            && node_values(&h.root)
                .into_iter()
                .chain(node_labels(&h.root))
                .any(|text| text == "NEEDS YOU")
    });
    assert!(node_by_label(&h.root, ROW).is_some());

    let holders = shell_sessions_holders().expect("a shared poller");
    assert!(holders.frame_holds && holders.pages == 1, "{holders:?}");
    let polls = h.lists_over_window();
    assert!(
        (2..=4).contains(&polls),
        "one poller for the sidebar and the page: {polls}"
    );

    let at = node_center_by_label(&h.root, "dev").expect("the dev row");
    assert!(at.x < 248.0, "the sidebar's row: {at:?}");
    tap(&mut h.root, &mut h.state, at);
    h.pump_until("the attach", |_| !app_nav().on_sessions());
    let source = NavigatorSource::current().expect("the source");
    h.pump_until("the attached session", |_| {
        source.attached.get_untracked().is_some()
    });
    h.pump_until("the selection", |h| {
        node_by_label(&h.root, "dev").and_then(|node| node.is_selected()) == Some(true)
    });
    source.dispose();
}
