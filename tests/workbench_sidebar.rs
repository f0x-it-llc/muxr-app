//! The tablet sidebar mounted headless: its rows, notice and actions from plain mock data, then
//! over the frame's shared poller, beside a live `/sessions` page and inside the workbench frame.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use frust::{
    AnyView, Component, GetUntracked, Set, SizedBox, Update, any, provide_context, row, spawn_local,
};
use frust_core::accesskit::Role;
use frust_core::{FrameTime, PaintScene};
use frust_core::{PointerButton, RenderRoot};
use frust_scene::GlyphRun;
use frust_text::TextContext;
use kurbo::{Point, Size};
use peniko::{Brush, Color};

use muxr::agents::AgentSummary;
use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::attention::di::{PanePreview, WaitingAgent, WaitingElsewhere};
use muxr::features::monitor::di::VitalsSummary;
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::sessions::data::repositories::MockSessionsRepository;
use muxr::features::sessions::data::repositories::mock_sessions_repository::{
    SEEDED_DEV_ID, SEEDED_HERDR_ID, SEEDED_PEACH_ID, SEEDED_TMUX_ID,
};
use muxr::features::sessions::di::{
    SharedSessionsRepository, ShellSessionsHolders, is_shared_sessions, shell_sessions,
    shell_sessions_holders,
};
use muxr::features::sessions::domain::entities::{
    CreateSessionParams, LayoutSummary, RenameRequest, Session, SessionAgent, SessionBackend,
    SessionClient, SessionStatus, ThirdMetric,
};
use muxr::features::sessions::domain::repositories::SessionsRepository;
use muxr::features::settings::di::SharedPreferencesRepository;
use muxr::features::settings::domain::entities::{
    AppearancePrefs, PollPrefs, Preferences, RailMemory, RailState, WorkbenchPrefs,
};
use muxr::features::settings::domain::repositories::PreferencesRepository;
use muxr::features::terminal::domain::feed::LinkStatus;
use muxr::features::terminal::presentation::pages::{
    debug_controller, mounted_controllers_for_tests,
};
use muxr::routes::app_nav;
use muxr::ui::palette::Palette;
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::session_info::InfoAnchor;
use muxr::workbench::shell::{SIDEBAR_LABEL, WorkbenchUi};
use muxr::workbench::sidebar::model::{SidebarInputs, SidebarModel};
use muxr::workbench::sidebar::view::{
    LOADING, SidebarActions, live_actions, live_model, sidebar, sidebar_pending,
};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, long_press, metrics_at, node_by_label, node_center_by_label,
    node_centers_by_label, node_centers_by_name, node_centers_by_value, node_labels, node_values,
    pointer, pump_frames, reprovide_metrics, serial, settle_sized, setup, tap,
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

    /// The grouped list top to bottom: each multiplexer header, then its rows as `name` or
    /// `name (saved)`. The pass lists a row's text before the row's own node.
    fn session_list(&self) -> Vec<String> {
        const HEADERS: [&str; 4] = ["ZELLIJ", "HERDR", "TMUX", "REX"];
        let mut list: Vec<String> = Vec::new();
        let mut saved = false;
        for (_, node) in &self.root.semantics().nodes {
            if node.role() == Role::Button {
                let tag = if std::mem::take(&mut saved) {
                    " (saved)"
                } else {
                    ""
                };
                match node.label() {
                    Some("New session" | "Settings") => {}
                    Some(name) if !list.is_empty() => list.push(format!("{name}{tag}")),
                    _ => {}
                }
            } else if let Some(text) = node.value().or_else(|| node.label()) {
                if HEADERS.contains(&text) {
                    list.push(text.to_string());
                }
                saved |= text == "saved";
            }
        }
        list
    }

    /// The names among `names` whose row reads as selected.
    fn selected<'a>(&self, names: &[&'a str]) -> Vec<&'a str> {
        names
            .iter()
            .copied()
            .filter(|name| {
                node_by_label(&self.root, name).and_then(|n| n.is_selected()) == Some(true)
            })
            .collect()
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
fn rows_sit_under_their_multiplexer_and_the_attached_one_is_selected() {
    let _g = serial();
    let _ambient = setup();
    let h = mounted(Scene::default());

    assert_eq!(
        h.session_list(),
        [
            "ZELLIJ",
            "dev",
            "peach (saved)",
            "HERDR",
            "agents",
            "TMUX",
            "work",
        ]
    );
    assert_eq!(h.selected(&["dev", "agents", "work", "peach"]), ["dev"]);
    assert!(h.shows("2 agents working") && h.shows("Bell"));
    assert!(!h.shows("SESSIONS"), "the groups head the list");
    assert!(!h.shows("zellij") && !h.shows("herdr") && !h.shows("tmux"));
    assert!(!h.shows("NEEDS YOU"), "nothing waits");
    assert!(h.top(SERVER) < h.top("dev"));
    assert!(h.top("New session") < h.top("Settings"));
    assert!(
        h.top("Settings") > WINDOW_SIZE.height - 70.0,
        "the foot sits at the bottom"
    );
}

/// Each glyph run a paint drew: its window y, its ink and its font size.
#[derive(Default)]
struct Inks(Vec<(f64, Color, f32)>);

impl PaintScene for Inks {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn fill_rounded_rect(&mut self, _origin: Point, _size: Size, _radius: f64, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, run: GlyphRun) {
        if let Brush::Solid(ink) = run.brush {
            let y = run.transform.translation().y
                + run.glyphs.first().map_or(0.0, |glyph| f64::from(glyph.y));
            self.0.push((y, ink, run.font_size));
        }
    }
    fn stroke_path(&mut self, _o: Point, _p: &kurbo::BezPath, _w: f64, _b: &Brush) {}
}

impl Mounted {
    /// The inks and sizes of the text inside the row labelled `label`.
    fn inks(&mut self, label: &str) -> Vec<(Color, f32)> {
        let bounds = node_by_label(&self.root, label)
            .and_then(|node| node.bounds())
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", node_labels(&self.root)));
        let mut scene = Inks::default();
        self.root.paint(&mut scene, FrameTime::ZERO);
        scene
            .0
            .into_iter()
            .filter(|(y, _, _)| (bounds.y0..bounds.y1).contains(y))
            .map(|(_, ink, size)| (ink, size))
            .collect()
    }
}

#[test]
fn only_the_selected_row_reads_in_the_full_foreground() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mounted(Scene::default());
    let colors = Palette::from_theme(&frust_glyph::baseline());
    let title = |runs: &[(Color, f32)]| {
        runs.iter()
            .find(|(_, size)| *size == 13.0)
            .map(|(ink, _)| *ink)
            .unwrap_or_else(|| panic!("no title in {runs:?}"))
    };

    assert_eq!(title(&h.inks("dev")), colors.on_selected, "selected");
    assert_eq!(title(&h.inks("work")), colors.fg_muted, "live, unselected");
    assert_eq!(title(&h.inks("peach")), colors.fg_dim, "saved");
    assert_ne!(colors.fg_muted, colors.on_selected);
    let agents = h.inks("agents");
    assert!(agents.contains(&(colors.cyan, 11.0)), "{agents:?}");
}

fn listed(sessions: Vec<Session>) -> Mounted {
    Mounted::new(move || {
        SidebarModel::build(SidebarInputs {
            label: "precision",
            connected: true,
            banner: None,
            offline: None,
            reconnecting: false,
            trust: Some(TrustMode::System),
            read_only: false,
            health: None,
            update: None,
            backends: &[SessionBackend::Zellij, SessionBackend::Herdr],
            sessions: &sessions,
            loaded: true,
            recency: &HashMap::new(),
            attached: Some("id-logs"),
            needs_you: Vec::new(),
            elsewhere: Vec::new(),
        })
    })
}

#[test]
fn groups_keep_the_fixed_order_and_an_unused_multiplexer_has_no_header() {
    let _g = serial();
    let _ambient = setup();
    let running = |name, backend| session(name, backend, SessionStatus::Running);
    let saved = |name, backend| session(name, backend, SessionStatus::Resurrectible);
    let mixed = vec![
        running("shell", SessionBackend::Rex),
        running("logs", SessionBackend::Tmux),
        running("agents", SessionBackend::Herdr),
        saved("peach", SessionBackend::Zellij),
        running("dev", SessionBackend::Zellij),
    ];

    let h = listed(mixed.clone());
    assert_eq!(
        h.session_list(),
        [
            "ZELLIJ",
            "dev",
            "peach (saved)",
            "HERDR",
            "agents",
            "TMUX",
            "logs",
            "REX",
            "shell",
        ]
    );
    assert_eq!(
        h.selected(&["dev", "peach", "agents", "logs", "shell"]),
        ["logs"]
    );
    assert!(!h.shows("SESSIONS"));

    let without_tmux = mixed
        .into_iter()
        .filter(|session| session.backend != SessionBackend::Tmux)
        .collect();
    let h = listed(without_tmux);
    assert!(h.shows("REX") && !h.shows("TMUX"), "{:?}", h.session_list());

    let h = listed(Vec::new());
    assert!(h.shows("SESSIONS") && h.shows("None yet."));
    assert!(h.session_list().is_empty());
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
    agent_fetches: Mutex<Vec<String>>,
    inner: MockSessionsRepository,
    /// While set, a list call waits for `release` before it replies.
    held: AtomicBool,
    waiting: AtomicU32,
    release: tokio::sync::Notify,
}

impl CountingSessions {
    fn new(held: bool) -> Arc<CountingSessions> {
        Arc::new(CountingSessions {
            lists: AtomicU32::new(0),
            agent_fetches: Mutex::new(Vec::new()),
            inner: MockSessionsRepository::seeded(),
            held: AtomicBool::new(held),
            waiting: AtomicU32::new(0),
            release: tokio::sync::Notify::new(),
        })
    }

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

struct FastPoll;

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl PreferencesRepository for FastPoll {
    async fn load_preferences(&self) -> Result<Preferences, AppFailure> {
        let mut prefs = Preferences::defaults();
        prefs.poll.layout_refresh_secs = 1;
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

/// The app told it has a phone window, so `/sessions` is the page, beside the sidebar over the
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
        reprovide_metrics(metrics_at(PHONE.width, PHONE.height));
        let mut root = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        let repo = CountingSessions::new(false);
        provide_context(Arc::clone(&repo) as SharedSessionsRepository);
        provide_context(Arc::new(FastPoll) as SharedPreferencesRepository);
        reprovide_metrics(metrics_at(PHONE.width, PHONE.height));
        expect_connection_controller().connect(mock_target());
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

#[test]
fn before_a_server_is_known_the_column_reads_loading_over_its_settings_row() {
    let _g = serial();
    let _ambient = setup();
    let mut root: RenderRoot<State, AnyView<State>> = RenderRoot::new();
    root.set_theme(Box::new(frust_glyph::baseline()));
    let mut h = Mounted {
        root,
        logic: Box::new(|_| any(sidebar_pending(&recording()))),
        state: State::default(),
        tcx: TextContext::new(),
    };
    h.frame();

    assert!(h.shows("SESSIONS") && h.shows(LOADING));
    assert_eq!(h.tap("Settings"), ["settings"]);
}

const LANDSCAPE: Size = WINDOW_SIZE;
const PHONE: Size = Size::new(390.0, 844.0);
const SERVER_ROW: &str = "mock.example, connected. Switch server";
const DEV: &str = "dev";
/// One poll period is one second here, so this window holds three or four ticks of one poller.
const POLL_WINDOW: Duration = Duration::from_millis(3_500);
const ONE_POLLER: std::ops::RangeInclusive<u32> = 2..=4;
const TERMINAL_LOAD: Duration = Duration::from_millis(500);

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

/// The whole app, on a landscape tablet (the frame) or a phone (the page).
struct App {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: LiveLogic,
    state: AppState,
    tcx: TextContext,
    repo: Arc<CountingSessions>,
    size: Size,
}

impl App {
    fn on_sessions(size: Size) -> App {
        App::mount(size, false)
    }

    /// Mounted with the first list reply withheld, so the page's first load is in flight.
    fn first_load_in_flight(size: Size) -> App {
        let mut h = App::boot(size, false, true);
        h.pump_until("the first load waiting", |h| {
            h.repo.waiting.load(Ordering::SeqCst) > 0
        });
        h
    }

    /// `landed`: the connection and the route are set before the first frame, so the frame and
    /// the `/sessions` page mount in one build, as an unlock lands.
    fn mount(size: Size, landed: bool) -> App {
        let mut h = App::boot(size, landed, false);
        h.pump_until("the first load", |h| {
            h.repo.lists() >= 1 && h.dev_row_shown()
        });
        h
    }

    fn boot(size: Size, landed: bool, held: bool) -> App {
        spend_cold_start();
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        let repo = CountingSessions::new(held);
        provide_context(Arc::clone(&repo) as SharedSessionsRepository);
        provide_context(Arc::new(FastPoll) as SharedPreferencesRepository);
        reprovide_metrics(metrics_at(size.width, size.height));
        let mut h = App {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
            repo,
            size,
        };
        if !landed {
            h.frame();
        }
        expect_connection_controller().connect(mock_target());
        app_nav().push("/sessions");
        h.settle();
        h
    }

    fn resize(&mut self, size: Size) {
        self.size = size;
        reprovide_metrics(metrics_at(size.width, size.height));
        self.settle();
    }

    /// The sidebar's row for `name`: the one in the column, not on the stage.
    fn row(&self, name: &str) -> Option<Point> {
        node_centers_by_label(&self.root, name)
            .into_iter()
            .find(|at| at.x < 248.0)
    }

    /// The dev row as this window shows it: the sidebar's on a tablet (the stage then shows
    /// the map), the home list's on a phone.
    fn dev_row_shown(&self) -> bool {
        if self.size == PHONE {
            !node_centers_by_name(&self.root, DEV).is_empty()
        } else {
            self.row(DEV).is_some()
        }
    }

    fn has_label(&self, label: &str) -> bool {
        node_labels(&self.root).iter().any(|shown| shown == label)
    }

    fn selected(&self, name: &str) -> bool {
        node_by_label(&self.root, name).and_then(|node| node.is_selected()) == Some(true)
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

    fn pump_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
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

    /// List calls made while frames are pumped for [`POLL_WINDOW`].
    fn lists_over_window(&mut self) -> u32 {
        let before = self.repo.lists();
        self.pump_for(POLL_WINDOW);
        self.repo.lists() - before
    }

    fn tap_at(&mut self, at: Option<Point>, what: &str) {
        let at = at
            .unwrap_or_else(|| panic!("nothing to tap for {what}: {:?}", node_labels(&self.root)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
    }

    /// The real attach path: the sidebar's row, or the home list's, attaches at once.
    fn attach_dev(&mut self) {
        let row = if NavigatorSource::current().is_some() {
            self.row(DEV)
        } else {
            node_centers_by_name(&self.root, DEV).first().copied()
        };
        self.tap_at(row, "the dev row");
        assert!(!app_nav().on_sessions(), "Attach pushed the terminal");
        // The terminal reads the session list once as it loads; a window measured after that
        // read counts only the list poll.
        self.pump_for(TERMINAL_LOAD);
    }

    /// Attached, with the terminal's view of the session published to the frame's source.
    fn attach_dev_and_follow(&mut self) -> std::rc::Rc<NavigatorSource> {
        self.attach_dev();
        let source = NavigatorSource::current().expect("the frame owns a source");
        self.pump_until("the attached session", |_| {
            source.attached.get_untracked().is_some()
        });
        self.pump_until("the selected row", |h| h.selected(DEV));
        source
    }
}

#[test]
fn on_a_tablet_one_list_poll_runs_on_sessions_and_keeps_running_under_the_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    assert!(
        NavigatorSource::current().is_some(),
        "the frame owns a source"
    );
    assert!(
        h.has_label("Zoom in"),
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
        "the frame's poll keeps the sidebar fresh, alone: {under_terminal}"
    );
}

#[test]
fn unfolding_over_a_mounted_page_polls_through_that_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(PHONE);

    h.resize(LANDSCAPE);
    assert!(NavigatorSource::current().is_some());
    let lists = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&lists),
        "the frame adopts the page's poller instead of starting one: {lists}"
    );

    h.resize(PHONE);
    assert!(NavigatorSource::current().is_none());
    let lists = h.lists_over_window();
    assert!(ONE_POLLER.contains(&lists), "the page polls on: {lists}");
}

#[test]
fn folding_leaves_the_page_a_live_poller() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);

    h.resize(PHONE);
    assert!(NavigatorSource::current().is_none());
    let lists = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&lists),
        "the page keeps the frame's controller and its one poll: {lists}"
    );
}

/// Unfolding over a mounted `/sessions`: the frame enters and polls through the
/// page's own controller, then that page unmounts under it (the stage re-mounts inside the frame).
/// The frame must take the list over without a gap.
#[test]
fn the_page_that_lent_its_poller_leaving_hands_the_list_to_the_frame() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(PHONE);
    assert_eq!(
        shell_sessions_holders(),
        Some(ShellSessionsHolders {
            frame_started: false,
            frame_holds: false,
            pages: 1,
        }),
        "the page polls its own controller"
    );
    let page = shell_sessions().expect("the page's controller").controller;
    page.select(SEEDED_DEV_ID);
    let before = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&before),
        "the page's own poller: {before}"
    );

    h.resize(LANDSCAPE);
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
        controller.loaded.get_untracked()
            && controller.selected.get_untracked().as_deref() == Some(SEEDED_DEV_ID),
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
    let mut h = App::on_sessions(PHONE);
    h.resize(LANDSCAPE);
    let source = NavigatorSource::current().expect("the frame owns a source");
    let controller = source.sessions().controller;
    let before = h.lists_over_window();
    assert!(
        ONE_POLLER.contains(&before),
        "one poller while the frame holds the list: {before}"
    );

    h.resize(PHONE);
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

#[test]
fn a_page_that_mounted_first_leaving_for_the_frame_mid_load_drops_its_reply() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::first_load_in_flight(PHONE);
    h.resize(LANDSCAPE);
    assert!(
        NavigatorSource::current().is_some(),
        "the frame took over from the page"
    );

    h.repo.held.store(false, Ordering::SeqCst);
    h.repo.release.notify_waiters();
    h.pump_until("the reply landing", |h| {
        h.repo.waiting.load(Ordering::SeqCst) == 0
    });
    h.pump_until("the frame's list", |h| h.dev_row_shown());
}

#[test]
fn the_frame_mounts_the_sidebar_and_a_row_attaches_selects_and_fetches_its_agents() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::mount(LANDSCAPE, true);
    assert!(h.has_label(SIDEBAR_LABEL) && h.has_label(SERVER_ROW));
    assert!(!h.selected(DEV), "nothing is attached");

    let source = h.attach_dev_and_follow();

    assert!(debug_controller().is_some(), "the terminal mounted");
    assert_eq!(
        source
            .sessions()
            .controller
            .selected
            .get_untracked()
            .as_deref(),
        Some(SEEDED_DEV_ID),
        "the attached session is the selection"
    );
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

    let first = debug_controller().expect("the terminal");
    let row = h.row(DEV);
    h.tap_at(row, "the attached row");
    h.pump_for(TERMINAL_LOAD);
    assert!(
        Arc::ptr_eq(&first, &debug_controller().expect("still mounted")),
        "the session on the stage is not attached again"
    );

    app_nav().go("/sessions");
    h.settle();
    let source = NavigatorSource::current().expect("the frame owns a source");
    h.pump_until("the view to be withdrawn", |_| {
        source.attached.get_untracked().is_none()
    });
}

/// Attaching a second session from the sidebar while a terminal is mounted must leave exactly one
/// publisher: the first terminal rebuilding on its own signals may not take the view back.
#[test]
fn attaching_a_second_session_leaves_one_terminal_publishing_the_attached_view() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    let source = h.attach_dev_and_follow();
    let first = debug_controller().expect("the first terminal");

    let row = h.row("jumping-peach");
    h.tap_at(row, "the saved row");
    h.pump_for(TERMINAL_LOAD);
    let second = debug_controller().expect("the second terminal");
    assert!(
        !Arc::ptr_eq(&first, &second),
        "a second session, a second controller"
    );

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
fn a_long_press_on_a_row_opens_its_session_info_beside_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    let at = h.row("ops").expect("the ops row");

    long_press(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, at);
    h.settle();

    let ui = WorkbenchUi::ensure();
    let request = ui.session_info.get_untracked().expect("a request");
    assert_eq!(request.session, SEEDED_TMUX_ID);
    assert!(
        matches!(request.anchor, InfoAnchor::Row(row) if row.contains(at)),
        "{:?} against {at:?}",
        request.anchor
    );
    assert!(app_nav().on_sessions(), "and attaches nothing");
}

#[test]
fn a_gone_pane_brings_the_folded_sidebar_out() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    h.attach_dev_and_follow();
    let prefs = muxr::workbench::presentation::workbench_prefs_handle();
    prefs.publish(WorkbenchPrefs {
        rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
        ..prefs.get_untracked()
    });
    h.settle();
    assert!(
        !h.has_label(SIDEBAR_LABEL),
        "folded: {:?}",
        node_labels(&h.root)
    );

    let controller = debug_controller().expect("the terminal");
    controller.enter_live();
    h.settle();
    controller.link.set(Some(LinkStatus::PaneGone));

    h.pump_until("the drawer", |_| {
        WorkbenchUi::ensure().overlay_open.get_untracked()
    });
    h.settle();
    assert!(h.has_label(SIDEBAR_LABEL) && h.row(DEV).is_some());
}

#[test]
fn a_read_only_credential_leaves_the_frame_no_new_session_row() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    assert!(h.has_label("New session"));

    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    h.settle();

    assert!(!h.has_label("New session"), "{:?}", node_labels(&h.root));
    assert!(h.row(DEV).is_some());
}

#[test]
fn a_community_theme_sidebar_rows_paint_no_fill_at_rest() {
    let _g = serial();
    let _ambient = setup();
    provide_context(muxr::ui::themes::theme_for(
        "dracula",
        frust_glyph::baseline(),
    ));
    let mut h = App::on_sessions(LANDSCAPE);
    let scene = h.settle();
    let rows: Vec<frust_core::accesskit::Rect> = h
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Button)
        .filter(|(_, node)| matches!(node.label(), Some("dev" | "herdr")))
        .filter_map(|(_, node)| node.bounds())
        .collect();
    assert!(rows.len() >= 2, "session rows are on screen: {rows:?}");
    let covers = |origin: Point, size: Size, row: &frust_core::accesskit::Rect| {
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

const SETTINGS_ROW: &str = "Settings";

#[test]
fn the_sidebar_and_the_bar_are_ruled_with_the_hairline() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    let hairline = Palette::from_theme(&frust_glyph::baseline()).hairline;
    let scene = h.settle();
    let drawn: Vec<(Point, Size)> = scene
        .fills
        .iter()
        .map(|&(o, s, color)| (o, s, color))
        .chain(
            scene
                .rounded_fills
                .iter()
                .map(|&(o, s, _, color)| (o, s, color)),
        )
        .filter(|(_, _, color)| *color == hairline)
        .map(|(o, s, _)| (o, s))
        .collect();
    let ruled = |fits: &dyn Fn(Point, Size) -> bool| drawn.iter().any(|&(o, s)| fits(o, s));
    assert!(
        ruled(&|o, s| (o.x, s.width) == (247.0, 1.0) && s.height > LANDSCAPE.height / 2.0),
        "the sidebar's right rule: {drawn:?}"
    );
    assert!(
        ruled(&|o, s| (o.x, o.y, s.height) == (248.0, 43.0, 1.0)
            && s.width == LANDSCAPE.width - 248.0),
        "the bar's bottom rule: {drawn:?}"
    );
}

impl App {
    fn grant_pro(&mut self) {
        mock_entitlement()
            .expect("mock entitlement")
            .set_entitlement(Entitlement::Pro);
        let pro = expect_pro_controller();
        let refreshing = Arc::clone(&pro);
        spawn_local(async move { refreshing.refresh().await });
        self.pump_until("Pro", |_| pro.is_pro_untracked());
        self.settle();
    }

    /// Where the open menu shows `text`, as a node's label or value.
    fn in_menu(&self, text: &str) -> Option<Point> {
        node_centers_by_label(&self.root, text)
            .into_iter()
            .chain(node_centers_by_value(&self.root, text))
            .next()
    }

    fn open_server_menu(&mut self) {
        let row = node_centers_by_label(&self.root, SERVER_ROW)
            .first()
            .copied();
        self.tap_at(row, "the server row");
        self.pump_until("the menu", |h| h.in_menu("Server settings").is_some());
        self.settle();
    }

    fn pick(&mut self, text: &str) {
        let at = self.in_menu(text);
        self.tap_at(at, text);
        self.pump_until("the menu to close", |h| h.state.overlays.depth() == 1);
        self.settle();
    }
}

#[test]
fn the_server_row_opens_the_server_menu_below_itself() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    let row = node_by_label(&h.root, SERVER_ROW)
        .and_then(|node| node.bounds())
        .expect("the server row");

    h.open_server_menu();

    assert_eq!(h.state.overlays.depth(), 2, "one popover");
    let first = h.in_menu("Add server").expect("the menu");
    assert!(
        first.y > row.y1 && first.x > row.x0 && first.x < 400.0,
        "{first:?} against the row {row:?}"
    );
}

#[test]
fn the_menus_pages_and_the_settings_foot_switch_the_stage_alone() {
    let _g = serial();
    let _ambient = setup();
    let mut h = App::on_sessions(LANDSCAPE);
    h.grant_pro();
    let generation = app_nav().outer_generation_for_tests();
    let top = || app_nav().inner_stack_for_tests().pop().unwrap_or_default();

    h.open_server_menu();
    h.pick("Monitor");
    h.pump_until("the monitor", |_| top() == "/monitor");
    h.settle();

    h.open_server_menu();
    h.pick("Server settings");
    h.pump_until("the server settings", |_| top() == "/settings");
    h.settle();

    app_nav().switch_leaf("/sessions");
    h.settle();
    let foot = node_centers_by_label(&h.root, SETTINGS_ROW)
        .into_iter()
        .find(|at| at.x < 248.0);
    h.tap_at(foot, SETTINGS_ROW);
    h.pump_until("the settings", |_| top() == "/settings");
    assert_eq!(app_nav().outer_generation_for_tests(), generation);
}
