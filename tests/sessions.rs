//! Headless behavior coverage for the `/sessions` screen, mounted as the bottom layer of a
//! `Stack` under a real navigator so dialog, sheet and route pushes run end to end.
//! Repository calls are real async work; `Harness::pump_until_values` deadline-waits.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use frust::authoring::text::FontWeight;
use frust::{
    AnyView, Component, GetUntracked, NavigatorController, Set, SizedBox, Stack, WindowMetrics,
    any, navigator, provide_context, spawn_local,
};
use frust_core::accesskit::Role;
use frust_core::{FrameTime, NamedKey, PaintScene, PointerPhase, RenderRoot};
use frust_scene::GlyphRun;
use frust_text::TextContext;
use kurbo::{Point, Rect, Size};
use peniko::Color;

use muxr::agents::{AgentStatus, AgentSummary};
use muxr::connection::{CAP_ATTACH_VIEW_ONLY, CAP_HOST_VITALS};
use muxr::connection::{
    ConnectTarget, HeldDial, ServerBackend, TrustMode, expect_connection_controller,
    hold_next_mock_dials_for_tests, set_mock_latest_version_for_tests,
};
use muxr::failure::AppFailure;
use muxr::features::connect::di::{expect_keyring, expect_saved_servers};
use muxr::features::connect::domain::entities::{SavedServer, epoch_millis};
use muxr::features::connect::domain::keyring::Keyring;
use muxr::features::monitor::di::{expect_mock_monitor_repository, expect_vitals_summary};
use muxr::features::monitor::domain::entities::{DiskVolume, Memory, VitalsDetail, VitalsSample};
use muxr::features::pro::di::{SharedMonitorTeaserStore, expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::pro::presentation::controller::ProController;
use muxr::features::servers::di::use_last_seen;
use muxr::features::servers::di::{
    BANNER_CONNECTING_DELAY_MS, UPDATE_NOTICE_DEFAULT_MS, expect_servers_controller,
    set_banner_connecting_delay_for_tests, set_banner_timings_for_tests,
    set_update_notice_ms_for_tests,
};
use muxr::features::servers::domain::entities::{PageSnapshot, SeenServer};
use muxr::features::servers::presentation::controller::SwitchGate;
use muxr::features::sessions::data::repositories::mock_sessions_repository::{
    MockSessionsRepository, SEEDED_DEV_ID, SEEDED_HERDR_ID, SEEDED_TMUX_ID,
};
use muxr::features::sessions::di::{
    NavigatorActions, SharedRecencyRepository, SharedSessionsRepository, all_agents_opener,
    clear_recency, expect_mock_recency_repository, expect_mock_sessions_repository,
    expect_sessions_repository, forget_server_recency, note_session_opened, recency_repository,
    request_goto, shell_sessions, start_shell_sessions,
};
use muxr::features::sessions::domain::entities::{
    CreateSessionParams, LayoutSummary, RenameRequest, Session, SessionAgent, SessionBackend,
    SessionStatus, ThirdMetric,
};
use muxr::features::sessions::domain::repositories::SessionsRepository;
use muxr::features::sessions::presentation::controllers::{
    ConnectionTrouble, POLL_PERIOD_SECS, SessionsController,
};
use muxr::features::sessions::presentation::pages::{
    rain_overlay_builds_for_tests, resolve_poll_interval, sessions_page,
    set_loading_rain_for_tests, trouble_reconnects_for_tests,
};
use muxr::features::settings::data::repositories::MockPreferencesRepository;
use muxr::features::settings::di::SharedPreferencesRepository;
use muxr::features::settings::domain::entities::{AppearancePrefs, PollPrefs, Preferences};
use muxr::features::settings::domain::repositories::PreferencesRepository;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, hold_next_pane_write_for_tests, verb_log_for_tests,
};
use muxr::routes::{
    APP_SETTINGS_ROUTE, BarAction, BarTitle, MONITOR_ROUTE, app_nav, install_app_router,
};
use muxr::ui::feedback::{recorded_feedback_for_tests, use_recording_feedback_for_tests};
use muxr::ui::palette::{Palette, active_theme, inked};
use muxr::ui::toasts::app_toasts;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    EPSILON, RecScene, added, by_width, center, char_key, frame_at_sized, frame_sized, home_rows,
    largest, long_press, named_key, node_centers_by_label, node_centers_by_name, node_labels,
    node_values, pointer, pump_frames, serial, server_title, settle_sized, setup, shown_names,
    smallest, tap,
};

const SCRIM_POINT: Point = Point::new(4.0, 4.0);
const PANEL_PADDING: f64 = 20.0;
const LIST_PAD_X: f64 = 12.0;
const NOTICE_TOP: f64 = 4.0;
/// How long a pumped wait may run before the test fails rather than hangs.
const PUMP_DEADLINE: Duration = Duration::from_secs(5);
const SESSIONS_CLAMP_WIDTH: f64 = 640.0;
const PHONE_LANDSCAPE_H: f64 = 390.0;
const FULL_TABLET: Size = Size::new(1024.0, 720.0);
const PHONE: Size = Size::new(390.0, 844.0);

const SEEDED: [&str; 5] = ["dev", "jumping-peach", "herdr", "ops", "api server"];
const HOME_ROW_HEIGHT: f64 = 60.0;
const NEW_SESSION: &str = "New session";
const WAITING_ROW: &str = "Open herdr \u{b7} reviewer";
const SHEET_HINT: &str = "keys go straight to the pane";
const INFO: &str = "Info";
const ATTACH: &str = "Attach";
const RENAME: &str = "Rename\u{2026}";
const KILL: &str = "Kill\u{2026}";
const PHONE_INFO: &str = "Session info";
const PHONE_KILL: &str = "Kill session";
const PHONE_VIEW_ONLY: &str = "Attach view only";
const RESTORE: &str = "Restore and attach";
const MOCK_ENDPOINT: &str = "mock.example:7777";
const OTHER_ENDPOINT: &str = "other.example:7777";

fn mock_target(offer_credential: bool) -> ConnectTarget {
    ConnectTarget {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::NoVerification,
        label: "Mock rig".to_string(),
        offer_credential,
        token: zeroize::Zeroizing::new(String::new()),
        remember: false,
        fingerprint: None,
    }
}

fn mount_with_metrics(metrics: Option<WindowMetrics>) -> Harness {
    support::mount_with_metrics(metrics, Harness::mount)
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    nav: NavigatorController<AppState>,
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    surface: Size,
}

impl Harness {
    fn mount() -> Self {
        Harness::mount_over(None, support::surface())
    }

    fn mount_over(repository: Option<SharedSessionsRepository>, surface: Size) -> Self {
        Harness::mount_with(repository, None, surface)
    }

    /// [`mount_over`](Self::mount_over), also swapping in `preferences` (the
    /// poll cadence's source) when given.
    fn mount_with(
        repository: Option<SharedSessionsRepository>,
        preferences: Option<SharedPreferencesRepository>,
        surface: Size,
    ) -> Self {
        Harness::mount_full(repository, preferences, None, surface)
    }

    fn mount_full(
        repository: Option<SharedSessionsRepository>,
        preferences: Option<SharedPreferencesRepository>,
        teaser: Option<SharedMonitorTeaserStore>,
        surface: Size,
    ) -> Self {
        // The real composition root, unbuilt: publishes DI including this
        // feature's repository, but never plays a splash.
        let state = MuxrApp.init();
        if let Some(repository) = repository {
            provide_context(repository);
        }
        if let Some(preferences) = preferences {
            provide_context(preferences);
        }
        if let Some(teaser) = teaser {
            provide_context(teaser);
        }
        let nav: NavigatorController<AppState> = NavigatorController::new();
        let _router = install_app_router(&nav, &nav, expect_connection_controller());
        let logic = page_logic(nav.clone());
        let mut harness = Harness {
            nav,
            root: RenderRoot::new(),
            logic,
            state,
            tcx: TextContext::new(),
            surface,
        };
        harness.frame();
        harness
    }

    fn connected() -> Self {
        let mut harness = Harness::mount();
        expect_connection_controller().connect(mock_target(false));
        harness.await_sessions();
        harness
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.surface,
        )
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.surface,
        )
    }

    /// The navigator delivers a pusher's `on_result` on the first event pass after the pop's
    /// rebuild, so the trailing Move hands the answer over.
    fn flush(&mut self) {
        self.settle();
        self.settle();
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Move, SCRIM_POINT));
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + PUMP_DEADLINE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; on screen: {:?}",
                node_values(&self.root)
            );
            pump_frames(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
                1,
            );
            if self.surface != support::surface() {
                self.frame();
            }
        }
    }

    fn pump_until_values(&mut self, what: &str, done: impl Fn(&[String]) -> bool) {
        self.pump_until(what, move |h| done(&shown_names(&h.root)));
    }

    fn await_sessions(&mut self) {
        self.pump_until_values("the seeded sessions", |values| {
            SEEDED.iter().all(|name| values.iter().any(|v| v == name))
        });
    }

    fn tap(&mut self, point: Point) {
        tap(&mut self.root, &mut self.state, point);
    }

    fn tap_value(&mut self, value: &str) {
        let point = self.center_of(value);
        self.tap(point);
    }

    fn tap_label(&mut self, label: &str) {
        let point = node_centers_by_label(&self.root, label)
            .first()
            .copied()
            .unwrap_or_else(|| {
                panic!(
                    "nothing labelled {label:?}; labels on screen: {:?}",
                    node_labels(&self.root)
                )
            });
        self.tap(point);
    }

    fn center_of(&self, value: &str) -> Point {
        node_centers_by_name(&self.root, value)
            .first()
            .copied()
            .unwrap_or_else(|| {
                panic!(
                    "nothing printing {value:?}; on screen: {:?}",
                    node_values(&self.root)
                )
            })
    }

    fn long_press_card(&mut self, name: &str) {
        let point = row_center(&self.root, name);
        long_press(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            point,
        );
    }

    /// The one text field of the dialog on top.
    fn tap_name_field(&mut self) {
        let field = support::node_center_by_role(&self.root, Role::TextInput);
        self.tap(field.expect("a name field"));
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.root.event(&mut self.state, &char_key(&c.to_string()));
        }
    }

    fn press(&mut self, key: NamedKey) {
        self.root.event(&mut self.state, &named_key(key));
    }

    fn row_count(&mut self) -> usize {
        self.frame();
        home_rows(&self.root).len()
    }

    /// The navigator's page-stack depth (1 = only the harness's empty base
    /// page).
    fn depth(&self) -> usize {
        self.nav.depth()
    }
}

/// A session's row. On the tablet it is the last node printing `name`: a session named like its
/// backend sits under its header.
fn row_center(root: &RenderRoot<AppState, AnyView<AppState>>, name: &str) -> Point {
    let named = node_centers_by_name(root, name);
    let row = if home_rows(root).iter().any(|(row, _)| row == name) {
        named.first()
    } else {
        named.last()
    };
    *row.unwrap_or_else(|| panic!("no row named {name:?}: {:?}", node_labels(root)))
}

fn page_logic(nav: NavigatorController<AppState>) -> Logic {
    Box::new(move |_state: &mut AppState| {
        let screen_nav = nav.clone();
        let overlay_nav = nav.clone();
        any(Stack(vec![
            any(sessions_page(screen_nav, nav.clone())),
            any(navigator(&overlay_nav, || {
                any(SizedBox::<AppState>(
                    Some(f64::INFINITY),
                    Some(f64::INFINITY),
                ))
            })),
        ]))
    })
}

/// Every server backend advertised, so each group exists whether or not it has sessions.
fn advertise(backends: Vec<ServerBackend>) {
    let connection = expect_connection_controller();
    let mut info = connection
        .server_info
        .get_untracked()
        .expect("the mock connect published server info");
    info.available_backends = backends;
    connection.server_info.set(Some(info));
}

fn open_dialog_by_label(h: &mut Harness, label: &str) -> Chrome {
    let before = h.frame();
    h.tap_label(label);
    let after = h.settle();
    Chrome::diff(&before, &after)
}

fn allow_view_only_attach() {
    let connection = expect_connection_controller();
    let mut info = connection
        .server_info
        .get_untracked()
        .expect("the mock connect published server info");
    info.capabilities.insert(CAP_ATTACH_VIEW_ONLY.to_string());
    connection.server_info.set(Some(info));
}

fn long_press_sheet(h: &mut Harness, name: &str) -> Chrome {
    let before = h.frame();
    h.long_press_card(name);
    let after = h.settle();
    Chrome::diff(&before, &after)
}

/// The phone's info sheet, reached through the manage sheet.
fn open_info_sheet(h: &mut Harness, name: &str) {
    long_press_sheet(h, name);
    h.tap_label(PHONE_INFO);
    h.settle();
}

/// The manage sheet's actions on screen, in order.
fn manage_rows(h: &Harness) -> Vec<String> {
    let known = [
        ATTACH,
        PHONE_VIEW_ONLY,
        PHONE_INFO,
        "Rename",
        PHONE_KILL,
        RESTORE,
    ];
    let labels = node_labels(&h.root).into_iter();
    labels.filter(|l| known.contains(&l.as_str())).collect()
}

struct Chrome {
    rounded: Vec<(Point, Size)>,
    strokes: Vec<(Point, Size)>,
    paths: Vec<(Point, Size)>,
}

impl Chrome {
    fn diff(before: &RecScene, after: &RecScene) -> Self {
        Chrome {
            rounded: added(&before.rounded, &after.rounded),
            strokes: added(&before.strokes, &after.strokes),
            paths: added(&before.paths, &after.paths),
        }
    }

    fn panel(&self) -> (Point, Size) {
        let mut candidates = self.rounded.clone();
        candidates.extend(self.paths.iter().copied());
        largest(&candidates).expect("an overlay always paints its own panel")
    }

    fn content_child(&self) -> (Point, Size) {
        let content_w = self.panel().1.width - 2.0 * PANEL_PADDING;
        by_width(&self.rounded, content_w)
            .unwrap_or_else(|| panic!("no full-width child in {:?}", self.rounded))
    }
}

/// An info-sheet stat tile's value, read off its merged semantics node.
fn info_stat(h: &Harness, label: &str) -> Option<String> {
    h.root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some(label) && node.value().is_some())
        .and_then(|(_, node)| node.value().map(str::to_string))
}

/// The multiplexer headers and the rows' names (New session included), top to bottom.
fn home_outline(h: &Harness) -> Vec<String> {
    let mut lines: Vec<(f64, String)> = Vec::new();
    for (_, node) in &h.root.semantics().nodes {
        let (Some(label), Some(bounds)) = (node.label(), node.bounds()) else {
            continue;
        };
        let header =
            node.role() == Role::Heading && ["ZELLIJ", "HERDR", "TMUX", "REX"].contains(&label);
        let new_row = node.role() == Role::Button && label == NEW_SESSION;
        let row = node.role() == Role::Button && home_rows(&h.root).iter().any(|(n, _)| n == label);
        if header || new_row || row {
            lines.push((bounds.y0, label.to_string()));
        }
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines.into_iter().map(|(_, label)| label).collect()
}

/// Counts the bitmaps a frame draws: the multiplexer marks are the home list's only ones.
#[derive(Default)]
struct ImageCounter(usize);

impl PaintScene for ImageCounter {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn fill_rounded_rect(&mut self, _origin: Point, _size: Size, _radius: f64, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, _run: GlyphRun) {}
    fn draw_image(&mut self, _data: &peniko::ImageData, _dest: Rect) {
        self.0 += 1;
    }
}

fn drawn_images(h: &mut Harness) -> usize {
    h.frame();
    let mut scene = ImageCounter::default();
    h.root.paint(&mut scene, FrameTime::ZERO);
    scene.0
}

#[test]
fn the_phone_groups_the_sessions_under_their_multiplexer_headers() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    assert_eq!(drawn_images(&mut h), 4, "one mark per header");
    assert_eq!(
        home_outline(&h),
        [
            "ZELLIJ",
            "dev",
            "jumping-peach",
            "HERDR",
            "herdr",
            "TMUX",
            "ops",
            "REX",
            "api server",
            NEW_SESSION,
        ]
    );
    let rows = home_rows(&h.root);
    let rows: Vec<(&str, &str)> = rows.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    assert_eq!(
        rows,
        [
            ("dev", "4 tabs \u{b7} open on this device"),
            ("jumping-peach", "saved"),
            ("herdr", "2 tabs \u{b7} 4 agents"),
            ("ops", "2 tabs"),
            ("api server", "1 tab"),
        ]
    );
    let shown = texts(&h);
    for gone in [
        "SESSIONS",
        "MULTIPLEXERS",
        "5 sessions",
        INFO,
        "Attach",
        "Rename",
        "Kill",
    ] {
        assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
    }
    assert!(
        !shown.iter().any(|t| t.starts_with("Collapse ")),
        "no collapsing: {shown:?}"
    );
    assert!(agent_pills(&h).is_empty(), "no agents button: {shown:?}");
}

/// A repository listing one running zellij session per name.
fn zellij_only(names: &[&str]) -> SharedSessionsRepository {
    Arc::new(SwitchableRepo {
        names: Mutex::new(names.iter().map(|n| n.to_string()).collect()),
        gated: std::sync::atomic::AtomicBool::new(false),
        release: tokio::sync::Notify::new(),
    })
}

#[test]
fn a_multiplexer_without_sessions_has_no_header() {
    let _g = serial();
    let _ambient = setup();
    let repo = zellij_only(&["alpha", "beta"]);
    let mut h = Harness::mount_over(Some(repo), support::surface());
    expect_connection_controller().connect(mock_target(false));
    h.pump_until("the rows", |h| has_label(h, "beta"));

    assert_eq!(drawn_images(&mut h), 1);
    assert_eq!(home_outline(&h), ["ZELLIJ", "alpha", "beta", NEW_SESSION]);

    expect_connection_controller().is_read_only.set(true);
    h.frame();
    assert_eq!(home_outline(&h), ["ZELLIJ", "alpha", "beta"]);
}

#[test]
fn opening_a_session_leaves_the_home_rows_where_they_were() {
    let _g = serial();
    let _ambient = setup();
    let repo = zellij_only(&["alpha", "beta", "gamma"]);
    let mut h = Harness::mount_over(Some(repo), support::surface());
    expect_connection_controller().connect(mock_target(false));
    h.pump_until("the rows", |h| has_label(h, "gamma"));
    h.settle();
    h.tap_value("gamma");
    h.settle();
    await_opened(&mut h, &["gamma"]);
    app_nav().pop();
    h.settle();
    assert_eq!(
        home_outline(&h),
        ["ZELLIJ", "alpha", "beta", "gamma", NEW_SESSION]
    );
}

#[test]
fn a_ringing_row_carries_a_bell_mark() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    h.frame();
    let bells = node_centers_by_label(&h.root, "Bell");
    assert_eq!(bells.len(), 1, "only dev rings");
    assert!((bells[0].y - h.center_of("dev").y).abs() < HOME_ROW_HEIGHT / 2.0);
}

#[test]
fn a_home_row_counts_its_working_agents_only_while_none_waits() {
    let _g = serial();
    let _ambient = setup();
    let mut h = connected_with(|_| {});
    h.frame();
    assert!(
        !texts(&h).iter().any(|t| t.ends_with(" working")),
        "herdr's blocked agent speaks for it: {:?}",
        texts(&h)
    );

    let mut h = connected_with(|repo| {
        repo.seed_agents_for_tests(SEEDED_HERDR_ID, Some(summary(0, 1, 2, 0, &["claude"])));
    });
    h.frame();
    assert!(has_label(&h, "2 agents working"), "{:?}", texts(&h));
}

#[test]
fn a_herdr_row_with_agents_ends_its_line_with_their_count() {
    let _g = serial();
    let _ambient = setup();
    let mut h = connected_with(|repo| {
        repo.seed_agents_for_tests(SEEDED_HERDR_ID, Some(summary(0, 0, 1, 0, &["claude"])));
    });
    h.frame();
    let rows = home_rows(&h.root);
    let line = rows.iter().find(|(name, _)| name == "herdr");
    assert_eq!(
        line.map(|(_, line)| line.as_str()),
        Some("2 tabs \u{b7} 1 agent"),
        "{rows:?}"
    );
}

/// Until the waiting agent's own rows are in.
fn await_needs_you(h: &mut Harness) {
    h.pump_until("the waiting agent", |h| has_label(h, WAITING_ROW));
    h.settle();
}

#[test]
fn a_blocked_agent_heads_the_phone_list_and_opens_at_its_own_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    await_needs_you(&mut h);
    let top = |label: &str| node_centers_by_label(&h.root, label)[0].y;
    assert!(top("NEEDS YOU") < top(WAITING_ROW));
    assert!(top(WAITING_ROW) < top("ZELLIJ"));
    assert!(top("ZELLIJ") < h.center_of("dev").y);

    use_recording_feedback_for_tests();
    h.tap_label(WAITING_ROW);
    h.settle();
    assert_eq!(recorded_feedback_for_tests().len(), 1, "one tick");
    assert_eq!(h.depth(), 2, "the sheet is up");
    assert!(has_value(&h, SHEET_HINT) && has_label(&h, "Send 1"));

    // The home's own row is behind the scrim; the card's `Open` is the last of that name.
    let open = *node_centers_by_label(&h.root, WAITING_ROW)
        .last()
        .expect("the card's Open");
    h.tap(open);
    h.flush();
    h.settle();
    assert_eq!(h.depth(), 2, "the terminal took the sheet's place");
    assert!(!has_value(&h, SHEET_HINT));
    use muxr::routes::{
        TERMINAL_PANE_QUERY_KEY, TERMINAL_SESSION_QUERY_KEY, TERMINAL_SPACE_QUERY_KEY,
        TERMINAL_TAB_QUERY_KEY,
    };
    let at = [
        TERMINAL_SESSION_QUERY_KEY,
        TERMINAL_TAB_QUERY_KEY,
        TERMINAL_PANE_QUERY_KEY,
        TERMINAL_SPACE_QUERY_KEY,
    ]
    .map(|key| terminal_param(key).unwrap_or_default());
    assert_eq!(at, [SEEDED_HERDR_ID, "0", "0", "home"]);
    await_opened(&mut h, &[SEEDED_HERDR_ID]);
}

#[test]
fn the_working_row_of_the_homes_needs_you_sheet_opens_the_grouped_agents_list() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    await_needs_you(&mut h);
    h.tap_label(WAITING_ROW);
    h.settle();
    let working = node_labels(&h.root)
        .into_iter()
        .find(|label| label.ends_with("working, show all agents"))
        .expect("the working row");

    h.tap_label(&working);
    h.flush();
    h.pump_until("the agents list", |h| {
        has_value(h, "4 on mock.example") || node_values(&h.root).iter().any(|v| v == "Agents")
    });
    h.settle();
    assert_eq!(h.depth(), 2, "the list took the sheet's place");
    assert!(!has_value(&h, SHEET_HINT));
}

#[test]
fn a_drag_that_starts_on_a_row_scrolls_the_list_and_attaches_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = sized(Size::new(PHONE.width, 340.0), None);
    h.await_sessions();
    await_needs_you(&mut h);
    let from = h.center_of("dev");
    let path: Vec<Point> = (1..=8)
        .map(|step| Point::new(from.x, from.y - f64::from(step) * 15.0))
        .collect();
    support::drag(&mut h.root, &mut h.state, from, &path);
    h.root
        .event(&mut h.state, &pointer(PointerPhase::Up, path[7]));
    h.settle();
    assert!(h.center_of("dev").y < from.y - 40.0, "the list moved");
    assert_eq!(h.depth(), 1);
}

#[test]
fn the_first_load_shows_skeleton_rows_and_names_the_server() {
    let _g = serial();
    let _ambient = setup();
    let repo = Arc::new(SwitchableRepo {
        names: Mutex::new(vec!["late".to_string()]),
        gated: std::sync::atomic::AtomicBool::new(true),
        release: tokio::sync::Notify::new(),
    });
    let mut h = Harness::mount_over(Some(repo), support::surface());
    expect_connection_controller().connect(mock_target(false));
    h.pump_until("the loading line", |h| {
        has_value(h, "Loading sessions from mock.example")
    });
    assert!(has_label(&h, "SESSIONS"), "{:?}", texts(&h));
    assert_eq!(h.row_count(), 0);
    assert!(!has_label(&h, "No sessions"));
}

/// The home's tiles, left to right.
fn tiles(h: &Harness) -> Vec<(String, frust_core::accesskit::Rect)> {
    let nodes = h.root.semantics().nodes;
    let buttons = nodes.iter().filter(|(_, n)| n.role() == Role::Button);
    buttons
        .filter_map(|(_, n)| Some((n.label()?.to_string(), n.bounds()?)))
        .filter(|(label, _)| label.ends_with(". Show all agents") || label.starts_with("Monitor: "))
        .collect()
}

const TILE_GAP: f64 = 8.0;
const TILE_TOP: f64 = 12.0;
const TILE_WIDTH: f64 = (support::W - 2.0 * LIST_PAD_X - TILE_GAP) / 2.0;
const NO_VITALS: &str = "Monitor: Pro";

fn tile_labels(h: &Harness) -> Vec<String> {
    tiles(h).into_iter().map(|(label, _)| label).collect()
}

#[test]
fn the_agents_tile_counts_the_servers_agents_and_opens_the_full_list() {
    let _g = serial();
    let _ambient = setup();
    let mut h = connected_with(|repo| {
        repo.seed_agents_for_tests(SEEDED_HERDR_ID, Some(summary(0, 1, 1, 1, &["claude"])));
        repo.seed_agents_for_tests(SEEDED_DEV_ID, Some(summary(0, 0, 1, 0, &["codex"])));
    });
    h.settle();
    let shown = tiles(&h);
    assert_eq!(shown.len(), 2, "{:?}", texts(&h));
    let (label, at) = &shown[0];
    assert_eq!(label, "Agents: 2 working, 1 done, 1 idle. Show all agents");
    assert_eq!(
        (at.x0, at.y0, at.width(), at.height()),
        (LIST_PAD_X, TILE_TOP, TILE_WIDTH, 56.0)
    );
    let (label_after, after) = &shown[1];
    assert_eq!(label_after, NO_VITALS);
    assert_eq!((after.x0, after.y0), (at.x1 + TILE_GAP, at.y0));
    assert_eq!((after.width(), after.height()), (TILE_WIDTH, 56.0));
    let notice = status_boxes(&h)[0];
    assert_eq!(notice.y0, at.y1 + 8.0 + NOTICE_TOP, "the notice follows");

    use_recording_feedback_for_tests();
    h.tap_label(label);
    h.settle();
    assert_eq!(recorded_feedback_for_tests().len(), 1, "one tick");
    assert_eq!(h.depth(), 2);
    assert!(has_value(&h, "4 on mock.example"), "{:?}", texts(&h));
}

#[test]
fn the_agents_tile_says_how_many_need_the_user() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    await_needs_you(&mut h);
    let label = "Agents: 1 needs you, 1 working. Show all agents";
    assert_eq!(tile_labels(&h), [label, NO_VITALS]);
    let tile = tiles(&h)[0].1;
    assert!(tile.y1 < node_centers_by_label(&h.root, "NEEDS YOU")[0].y);
    let mark = Point::new(tile.x0 + 12.0, tile.y0 + (56.0 - 18.0) / 2.0);
    let dot = (
        Point::new(mark.x + 18.0 + 3.0 - 8.0, mark.y - 3.0),
        Size::new(8.0, 8.0),
    );
    let painted = h.frame().rounded;
    assert!(painted.iter().any(|at| support::same(at, &dot)));
}

#[test]
fn a_server_without_agents_has_the_monitor_tile_alone_across_the_strip() {
    let _g = serial();
    let _ambient = setup();
    for none in [None, Some(AgentSummary::default())] {
        let mut h = connected_with(|repo| repo.seed_agents_for_tests(SEEDED_HERDR_ID, none));
        h.settle();
        assert_eq!(tile_labels(&h), [NO_VITALS]);
        let at = tiles(&h)[0].1;
        assert_eq!(
            (at.x0, at.y0, at.width(), at.height()),
            (LIST_PAD_X, TILE_TOP, support::W - 2.0 * LIST_PAD_X, 56.0)
        );
        assert_eq!(status_boxes(&h)[0].y0, at.y1 + 8.0 + NOTICE_TOP);
    }
}

#[test]
fn a_tablet_has_no_tile_strip() {
    let _g = serial();
    let _ambient = setup();
    let mut h = sized(PHONE, None);
    h.await_sessions();
    h.settle();
    assert_eq!(tiles(&h).len(), 2);

    support::reprovide_metrics(support::metrics_at(FULL_TABLET.width, FULL_TABLET.height));
    h.surface = FULL_TABLET;
    h.settle();
    assert_eq!(tile_labels(&h), Vec::<String>::new());
}

fn connected_with(seed: impl FnOnce(&MockSessionsRepository)) -> Harness {
    let mock = Arc::new(MockSessionsRepository::seeded());
    seed(&mock);
    let mut h = Harness::mount_over(Some(mock), support::surface());
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    h
}

fn summary(blocked: u32, done: u32, working: u32, idle: u32, kinds: &[&str]) -> AgentSummary {
    AgentSummary {
        total: blocked + done + working + idle,
        blocked,
        done,
        working,
        idle,
        unknown: 0,
        kinds: kinds.iter().map(|k| k.to_string()).collect(),
    }
}

fn position(labels: &[String], wanted: &str) -> usize {
    labels
        .iter()
        .position(|l| l == wanted)
        .unwrap_or_else(|| panic!("{wanted:?} missing: {labels:?}"))
}

fn agent_pills(h: &Harness) -> Vec<String> {
    node_labels(&h.root)
        .into_iter()
        .filter(|l| l.contains(" agent, ") || l.contains(" agents, "))
        .collect()
}

fn tap_outcome(connected: bool) -> (usize, usize) {
    let mut h = Harness::mount();
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    if !connected {
        expect_connection_controller().disconnect();
        h.frame();
    }

    let before = h.frame();
    h.tap_value(SEEDED[0]);
    let after = h.settle();
    (h.depth(), added(&before.rounded, &after.rounded).len())
}

#[test]
fn a_card_tap_pushes_the_terminal_route_and_the_guard_still_applies() {
    let _g = serial();
    let _ambient = setup();

    let (connected_depth, _) = tap_outcome(true);
    let (guarded_depth, guarded_rects) = tap_outcome(false);

    assert_eq!(connected_depth, 2, "a card tap places the shell");
    assert_eq!(guarded_depth, 1, "…and a bounced one pushes nothing");
    assert_eq!(
        guarded_rects, 0,
        "…leaving the frame it was tapped on untouched"
    );
}

#[test]
fn a_long_press_opens_the_manage_sheet_without_attaching() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    let sheet = long_press_sheet(&mut h, SEEDED[0]);
    assert_eq!(h.depth(), 2, "the sheet is pushed as its own page");

    let (origin, size) = sheet.panel();
    assert!(
        (origin.y + size.height - support::H).abs() < EPSILON,
        "a sheet, not a dialog: {origin:?}/{size:?}"
    );
    assert_eq!(
        manage_rows(&h),
        [ATTACH, PHONE_INFO, "Rename", PHONE_KILL],
        "no view-only row without the capability"
    );

    h.tap(SCRIM_POINT);
    h.flush();
    assert_eq!(h.depth(), 1, "a scrim tap dismisses it, and nothing else");
    assert!(
        shown_names(&h.root).iter().any(|v| v == SEEDED[0]),
        "…back to the list, not to the terminal"
    );
}

#[test]
fn every_manage_sheet_row_paints_an_icon_ahead_of_its_label() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    allow_view_only_attach();
    h.frame();

    let sheet = long_press_sheet(&mut h, SEEDED[0]);

    for label in [ATTACH, PHONE_VIEW_ONLY, PHONE_INFO, "Rename", PHONE_KILL] {
        let row = h
            .root
            .semantics()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("no row labelled {label:?}"));
        assert!(
            sheet.paths.iter().any(|(origin, size)| {
                (origin.x - row.x0 - 10.0).abs() < 0.5
                    && (row.y0..row.y1).contains(&origin.y)
                    && size.width <= 18.0
            }),
            "{label}"
        );
    }
}

#[test]
fn the_manage_sheet_offers_what_the_token_the_server_and_the_backend_allow() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    let rows = |h: &mut Harness, name: &str| {
        long_press_sheet(h, name);
        let rows = manage_rows(h);
        h.tap(SCRIM_POINT);
        h.flush();
        assert_eq!(h.depth(), 1);
        rows
    };

    assert_eq!(rows(&mut h, "herdr"), [ATTACH, PHONE_INFO]);
    allow_view_only_attach();
    h.frame();
    assert_eq!(
        rows(&mut h, SEEDED[0]),
        [ATTACH, PHONE_VIEW_ONLY, PHONE_INFO, "Rename", PHONE_KILL]
    );
    assert_eq!(rows(&mut h, "herdr"), [ATTACH, PHONE_VIEW_ONLY, PHONE_INFO]);
    assert_eq!(rows(&mut h, "jumping-peach"), [RESTORE, PHONE_KILL]);

    expect_connection_controller().is_read_only.set(true);
    h.frame();
    assert_eq!(rows(&mut h, SEEDED[0]), [ATTACH, PHONE_INFO]);
    assert_eq!(rows(&mut h, "jumping-peach"), [RESTORE]);
}

#[test]
fn a_saved_session_is_restored_from_its_manage_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    long_press_sheet(&mut h, "jumping-peach");
    assert!(
        has_value(&h, "Not running. Attaching brings it back."),
        "{:?}",
        node_values(&h.root)
    );
    assert!(
        node_labels(&h.root).iter().any(|l| l == PHONE_KILL),
        "a saved session can still be removed: {:?}",
        node_labels(&h.root)
    );
    h.tap_label(RESTORE);
    h.flush();
    h.settle();
    assert_eq!(h.depth(), 2, "the terminal took the sheet's place");
    let session = terminal_param(muxr::routes::TERMINAL_SESSION_QUERY_KEY);
    assert!(session.is_some_and(|id| id.contains("jumping-peach")));
}

#[test]
fn attach_view_only_opens_the_terminal_with_a_view_only_link() {
    use muxr::routes::{TERMINAL_VIEW_ONLY, TERMINAL_VIEW_QUERY_KEY};
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    allow_view_only_attach();
    h.frame();
    use_recording_feedback_for_tests();

    long_press_sheet(&mut h, SEEDED[0]);
    let before = recorded_feedback_for_tests().len();
    h.tap_label(PHONE_VIEW_ONLY);
    h.flush();
    h.settle();
    assert_eq!(h.depth(), 2, "the terminal took the sheet's place");
    assert_eq!(
        terminal_param(TERMINAL_VIEW_QUERY_KEY).as_deref(),
        Some(TERMINAL_VIEW_ONLY)
    );
    assert_eq!(recorded_feedback_for_tests().len(), before + 1, "one tick");
}

#[test]
fn session_info_opens_the_info_sheet_whose_footer_only_attaches() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    open_info_sheet(&mut h, SEEDED[0]);
    assert_eq!(h.depth(), 2, "the info sheet took the manage sheet's place");
    assert!(has_value(&h, "LAYOUT") && has_label(&h, ATTACH));
    for gone in ["View only", RENAME, KILL, "Rename", PHONE_KILL] {
        assert!(!has_label(&h, gone), "{gone}: {:?}", node_labels(&h.root));
    }
    h.tap(SCRIM_POINT);
    h.flush();

    allow_view_only_attach();
    h.frame();
    open_info_sheet(&mut h, SEEDED[0]);
    let labels = node_labels(&h.root);
    assert!(position(&labels, "View only") < position(&labels, ATTACH));
    h.tap_label("View only");
    h.flush();
    h.settle();
    assert_eq!(h.depth(), 2);
    let view = terminal_param(muxr::routes::TERMINAL_VIEW_QUERY_KEY);
    assert_eq!(view.as_deref(), Some(muxr::routes::TERMINAL_VIEW_ONLY));
}

#[test]
fn the_sheets_rename_action_round_trips() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    long_press_sheet(&mut h, SEEDED[0]);
    let dialog = open_dialog_by_label(&mut h, "Rename");
    assert_eq!(
        h.depth(),
        2,
        "the sheet popped and the rename dialog took its place"
    );

    let field = dialog.content_child();
    h.tap(Point::new(
        field.0.x + field.1.width - 4.0,
        field.0.y + field.1.height / 2.0,
    ));
    h.type_text("-2");
    h.press(NamedKey::Enter);
    h.flush();

    h.pump_until_values("the renamed card", |values| {
        values.iter().any(|v| v == "dev-2")
    });
    let values = shown_names(&h.root);
    assert!(
        !values.iter().any(|v| v == "dev"),
        "the old name is gone, not duplicated: {values:?}"
    );
    assert_eq!(
        h.row_count(),
        SEEDED.len(),
        "a rename never changes the list length"
    );
}

#[test]
fn the_rename_action_leaves_the_sheet_mounted_until_its_exit_completes_before_the_dialog_lands() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    long_press_sheet(&mut h, SEEDED[0]);
    let sheet_depth = h.depth();
    let before = h.frame();
    h.tap_label("Rename");

    h.frame();
    assert_eq!(
        h.depth(),
        sheet_depth,
        "the sheet is still mounted one frame after Rename — playing its \
         exit, the dialog not yet pushed"
    );

    let after = h.settle();
    assert_eq!(
        h.depth(),
        sheet_depth,
        "…and the dialog lands once the exit finishes, in the sheet's own place"
    );
    let dialog = Chrome::diff(&before, &after);
    dialog.content_child();
}

#[test]
fn the_sheets_kill_action_confirms_first_then_removes_the_row() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    kill_through_the_sheet(&mut h, SEEDED[0], false);
    assert_eq!(h.depth(), 1, "the scrim tap closed the dialog");
    assert_eq!(h.row_count(), SEEDED.len(), "…and nothing was killed");

    kill_through_the_sheet(&mut h, SEEDED[0], true);
    h.pump_until_values("the killed card to disappear", |values| {
        !values.iter().any(|v| v == SEEDED[0])
    });
    assert_eq!(h.depth(), 1);
    assert_eq!(h.row_count(), SEEDED.len() - 1);
}

fn kill_through_the_sheet(h: &mut Harness, name: &str, confirm: bool) {
    long_press_sheet(h, name);
    let kill = if h.surface == FULL_TABLET {
        KILL
    } else {
        PHONE_KILL
    };
    let dialog = open_dialog_by_label(h, kill);

    if confirm {
        let action = smallest(&dialog.strokes).expect("the danger action strokes its border");
        h.tap(center(action));
    } else {
        h.tap(SCRIM_POINT);
    }
    h.flush();
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 4);
}

#[test]
fn new_session_creates_in_the_backend_the_sheet_picked() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, repo) = offering(PHONE, vec![ServerBackend::Zellij, ServerBackend::Tmux]);

    open_dialog_by_label(&mut h, NEW_SESSION);
    assert_eq!(h.depth(), 2, "the sheet is pushed as its own page");
    for label in ["NAME", "RUNS IN", "Cancel", "Create & attach"] {
        assert!(shows(&h, label), "{label}: {:?}", node_labels(&h.root));
    }
    assert_eq!(backend_choices(&h), ["zellij", "tmux"]);
    assert_eq!(picked_backend(&h).as_deref(), Some("zellij"), "the default");

    h.tap_label("tmux");
    h.settle();
    assert_eq!(picked_backend(&h).as_deref(), Some("tmux"));
    h.tap_name_field();
    h.type_text("staging");
    h.press(NamedKey::Enter);
    h.flush();
    h.pump_until("the created session", |_| {
        !repo.created.lock().unwrap().is_empty()
    });
    let created = repo.created.lock().unwrap();
    assert_eq!(created[0].name, "staging");
    assert_eq!(created[0].backend, SessionBackend::Tmux);
}

fn shows(h: &Harness, text: &str) -> bool {
    has_label(h, text) || has_value(h, text)
}

fn radios(h: &Harness) -> Vec<(String, bool, bool)> {
    let tree = h.root.semantics();
    let nodes = tree.nodes.iter().map(|(_, node)| node);
    nodes
        .filter(|node| node.role() == Role::RadioButton)
        .filter_map(|node| {
            let picked = node.toggled() == Some(frust_core::accesskit::Toggled::True)
                || node.is_selected() == Some(true);
            Some((node.label()?.to_string(), picked, node.is_disabled()))
        })
        .collect()
}

fn backend_choices(h: &Harness) -> Vec<String> {
    radios(h).into_iter().map(|(label, ..)| label).collect()
}

fn picked_backend(h: &Harness) -> Option<String> {
    let picked = radios(h).into_iter().find(|(_, picked, _)| *picked);
    picked.map(|(label, ..)| label)
}

#[test]
fn a_server_with_one_backend_offers_no_choice_and_a_blank_name_creates_nothing() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, repo) = offering(PHONE, vec![ServerBackend::Zellij]);

    open_dialog_by_label(&mut h, NEW_SESSION);
    assert!(!shows(&h, "RUNS IN"));
    assert!(backend_choices(&h).is_empty());

    h.tap_name_field();
    h.type_text("   ");
    h.press(NamedKey::Enter);
    h.tap_label("Create & attach");
    h.flush();
    assert_eq!(h.depth(), 2, "a blank name leaves the sheet open");
    assert!(repo.created.lock().unwrap().is_empty());

    h.tap_name_field();
    h.type_text("solo");
    h.settle();
    h.tap_label("Create & attach");
    h.flush();
    h.pump_until("the terminal of the created session", |h| {
        h.depth() == 2 && !has_value(h, "NAME") && !repo.created.lock().unwrap().is_empty()
    });
    assert_eq!(repo.created.lock().unwrap()[0].name, "solo");
}

#[test]
fn a_running_herdr_is_shown_disabled_with_its_reason() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    advertise(vec![
        ServerBackend::Zellij,
        ServerBackend::Tmux,
        ServerBackend::Herdr,
    ]);
    h.frame();

    open_dialog_by_label(&mut h, NEW_SESSION);
    assert!(has_value(
        &h,
        "herdr keeps a single session, and it is already running."
    ));
    let herdr = ("herdr".to_string(), false, true);
    assert!(radios(&h).contains(&herdr), "{:?}", radios(&h));

    let tree = h.root.semantics();
    let mut nodes = tree.nodes.iter().map(|(_, node)| node);
    let herdr = nodes.find(|n| n.role() == Role::RadioButton && n.label() == Some("herdr"));
    let bounds = herdr.and_then(|n| n.bounds()).expect("the herdr choice");
    h.tap(Point::new(
        (bounds.x0 + bounds.x1) / 2.0,
        (bounds.y0 + bounds.y1) / 2.0,
    ));
    h.settle();
    assert_eq!(picked_backend(&h).as_deref(), Some("zellij"));
}

#[test]
fn the_phone_offers_no_new_session_a_server_would_refuse() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    assert!(has_label(&h, NEW_SESSION));
    let last = h.center_of("jumping-peach").y;
    assert!(node_centers_by_label(&h.root, NEW_SESSION)[0].y > last);

    expect_connection_controller().is_read_only.set(true);
    h.frame();
    assert!(!has_label(&h, NEW_SESSION), "a read-only token");

    expect_connection_controller().is_read_only.set(false);
    advertise(vec![ServerBackend::Herdr]);
    h.frame();
    assert!(!has_label(&h, NEW_SESSION), "herdr has one session");
}

#[test]
fn a_dead_space_down_blurs_the_focused_name_field_without_closing_the_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    long_press_sheet(&mut h, SEEDED[0]);
    let dialog = open_dialog_by_label(&mut h, "Rename");
    assert_eq!(h.depth(), 2, "the dialog is pushed as its own page");

    h.tap_name_field();
    assert!(
        h.root.ime_state().is_some(),
        "precondition: the field owns a live IME session"
    );

    let (panel_origin, _) = dialog.panel();
    let dead = Point::new(panel_origin.x + 2.0, panel_origin.y + 2.0);
    h.tap(dead);

    assert!(
        h.root.ime_state().is_none(),
        "a Down on dead panel space ends the field's IME session — the keyboard retracts"
    );
    assert_eq!(h.depth(), 2, "the dialog itself is still open");

    h.tap_name_field();
    assert!(
        h.root.ime_state().is_some(),
        "a second tap on the field re-engages it"
    );
}

/// herdr's sheet offers no kill, nor does a saved session's on the phone: those go through the
/// repository and the next poll.
fn kill_every_seeded_session(h: &mut Harness) {
    for name in SEEDED {
        if name == "herdr" || (name == "jumping-peach" && h.surface != FULL_TABLET) {
            let repo = expect_mock_sessions_repository();
            let sessions = repo.snapshot();
            let id = sessions.into_iter().find(|s| s.name == name);
            let id = id.expect("the seeded session").id;
            spawn_local(async move {
                repo.kill_session(id)
                    .await
                    .expect("the seeded session exists");
            });
        } else {
            kill_through_the_sheet(h, name, true);
        }
        h.pump_until_values("the killed row to disappear", move |values| {
            !values.iter().any(|v| v == name)
        });
    }
}

#[test]
fn an_emptied_phone_list_shows_the_empty_state_and_creates_from_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    kill_every_seeded_session(&mut h);

    let labels = node_labels(&h.root);
    assert!(
        labels.iter().any(|l| l == "No sessions"),
        "an emptied list shows the empty state: {labels:?}"
    );
    assert!(has_empty_hint(&h), "{labels:?} {:?}", node_values(&h.root));
    assert_eq!(h.row_count(), 0, "…and no rows");

    open_dialog_by_label(&mut h, NEW_SESSION);
    h.tap_name_field();
    h.type_text("first");
    h.press(NamedKey::Enter);
    h.flush();
    h.pump_until_values("a session created from the empty state", |values| {
        values.iter().any(|v| v == "first")
    });
    assert!(
        !node_labels(&h.root).iter().any(|l| l == "No sessions"),
        "…and creating one leaves the empty state behind"
    );
}

#[test]
fn the_screen_carries_no_settings_affordance_of_its_own() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::connected();

    let labels = node_labels(&h.root);
    assert!(
        !labels.iter().any(|l| l == "\u{2699}"),
        "the gear moved to the shell's bar: {labels:?}"
    );
}

const OFFER_TITLE: &str = "Save this server?";

#[test]
fn a_pending_credential_offer_paints_nothing_on_this_screen() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    expect_connection_controller().connect(mock_target(true));
    h.await_sessions();

    assert_eq!(
        expect_connection_controller()
            .credential_offer
            .get_untracked(),
        Some("Mock rig".to_string()),
        "the offer is genuinely pending — this test would pass for the wrong \
         reason otherwise"
    );
    let labels = node_labels(&h.root);
    assert!(
        !labels.iter().any(|l| l == OFFER_TITLE),
        "the offer is answered on Connect, before the redirect that lands here \
         (see `crate::connection`'s credential-offer placement): {labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l == "Not now"),
        "…and so is neither of its actions: {labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l == "Save"),
        "…including the one that raised the biometric prompt over this screen: \
         {labels:?}"
    );
}

#[test]
fn this_screen_never_touches_the_pending_offer() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    expect_connection_controller().connect(mock_target(true));
    h.await_sessions();
    // Whatever this screen does — load, poll, rebuild — the offer is not its
    // state to consume: only Connect's own dialog (or a teardown) clears it.
    h.frame();
    h.frame();

    assert_eq!(
        expect_connection_controller()
            .credential_offer
            .get_untracked(),
        Some("Mock rig".to_string()),
        "Sessions neither renders nor clears the offer any more"
    );
}

fn home_row_span(h: &Harness, name: &str) -> (f64, f64) {
    let row = support::node_by_label(&h.root, name).expect("the row");
    let bounds = row.bounds().expect("laid out");
    assert!((bounds.height() - HOME_ROW_HEIGHT).abs() < EPSILON);
    (bounds.x0, bounds.width())
}

#[test]
fn wide_metrics_clamp_and_center_the_list_column_and_the_notice_above_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mount_with_metrics(Some(support::metrics_at(support::W, PHONE_LANDSCAPE_H)));
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();

    h.frame();
    let margin = (support::W - SESSIONS_CLAMP_WIDTH) / 2.0;
    let list_left = margin + LIST_PAD_X;
    let list_width = SESSIONS_CLAMP_WIDTH - 2.0 * LIST_PAD_X;
    assert_eq!(home_row_span(&h, "dev"), (list_left, list_width));

    let notice = status_boxes(&h);
    assert_eq!(notice.len(), 1, "{:?}", texts(&h));
    assert_eq!(
        (notice[0].x0, notice[0].width()),
        (list_left, list_width),
        "the notice sits on the list's own edges"
    );
}

#[test]
fn narrow_metrics_leave_the_list_column_unclamped_like_no_metrics_at_all() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mount_with_metrics(Some(support::metrics_at(400.0, support::H)));
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();

    h.frame();
    assert_eq!(
        home_row_span(&h, "dev"),
        (LIST_PAD_X, support::W - 2.0 * LIST_PAD_X),
        "narrow metrics take the same unclamped branch as no metrics at all"
    );
}

#[test]
fn read_only_leaves_the_empty_states_own_create_action_disabled_too() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    kill_every_seeded_session(&mut h);
    assert!(
        node_labels(&h.root).iter().any(|l| l == "No sessions"),
        "an emptied list shows the empty state"
    );

    expect_connection_controller().is_read_only.set(true);
    h.frame();

    let before = h.frame();
    h.tap_label(NEW_SESSION);
    let after = h.settle();
    assert_eq!(h.depth(), 1, "a read-only tap opens no create dialog");
    assert!(added(&before.rounded, &after.rounded).is_empty());
}

/// A minimal [`Session`], distinguishable only by `name` — the one field
/// either test below reads.
fn stub_session(name: &str) -> Session {
    Session {
        id: name.to_string(),
        name: name.to_string(),
        status: SessionStatus::Running,
        backend: SessionBackend::Zellij,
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

struct CountingSessionsRepo {
    calls: AtomicU32,
}

impl CountingSessionsRepo {
    fn new() -> Self {
        Self {
            calls: AtomicU32::new(0),
        }
    }

    fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for CountingSessionsRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }

    async fn create_session(&self, _params: CreateSessionParams) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the poll/staleness tests")
    }

    async fn rename_session(&self, _request: RenameRequest) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the poll/staleness tests")
    }

    async fn kill_session(&self, _id: String) -> Result<(), AppFailure> {
        unreachable!("not exercised by the poll/staleness tests")
    }
}

#[tokio::test]
async fn a_tick_mid_flight_does_not_spawn_a_second_poll_refresh() {
    let repo = Arc::new(CountingSessionsRepo::new());
    let controller = SessionsController::new(Arc::clone(&repo) as SharedSessionsRepository);
    controller.refresh().await;
    assert_eq!(repo.calls(), 1, "the first load ran exactly once");

    assert!(
        controller.take_poll_tick(),
        "the first tick claims the in-flight guard"
    );
    assert!(
        !controller.take_poll_tick(),
        "a second tick before the claimed refresh finishes is skipped, not stacked"
    );

    controller.refresh_from_poll().await;
    assert_eq!(
        repo.calls(),
        2,
        "exactly one poll-triggered fan-out ran, not two"
    );

    assert!(
        controller.take_poll_tick(),
        "the claim released once the poll refresh finished, so the next tick is taken again"
    );
}

struct RaceSessionsRepo {
    calls: AtomicU32,
}

impl RaceSessionsRepo {
    fn new() -> Self {
        Self {
            calls: AtomicU32::new(0),
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for RaceSessionsRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            clean_signals::time::sleep(Duration::from_millis(80)).await;
            Ok(vec![stub_session("stale")])
        } else {
            clean_signals::time::sleep(Duration::from_millis(5)).await;
            Ok(vec![stub_session("fresh")])
        }
    }

    async fn create_session(&self, _params: CreateSessionParams) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the poll/staleness tests")
    }

    async fn rename_session(&self, _request: RenameRequest) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the poll/staleness tests")
    }

    async fn kill_session(&self, _id: String) -> Result<(), AppFailure> {
        unreachable!("not exercised by the poll/staleness tests")
    }
}

#[tokio::test]
async fn a_slow_stale_refresh_completing_after_a_newer_one_does_not_clobber_it() {
    let controller = SessionsController::new(Arc::new(RaceSessionsRepo::new()));

    tokio::join!(controller.refresh(), controller.refresh());

    let names: Vec<String> = controller
        .sessions
        .get_untracked()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(
        names,
        vec!["fresh".to_string()],
        "the newer, faster refresh's result wins, not the older, slower one: {names:?}"
    );
}

#[test]
fn a_restart_ignores_the_old_generations_late_reply_and_clears_the_selection() {
    use frust_reactive::ReactiveRuntime;

    let _g = serial();
    let _ambient = setup();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let controller = Arc::new(SessionsController::new(Arc::new(RaceSessionsRepo::new())));
    controller.select("stale");
    runtime.block_on(async {
        let late = {
            let controller = Arc::clone(&controller);
            async move { controller.refresh().await }
        };
        let restart = {
            let controller = Arc::clone(&controller);
            async move {
                tokio::task::yield_now().await;
                controller.restart();
            }
        };
        tokio::join!(late, restart);
    });
    assert!(
        controller.sessions.get_untracked().is_empty(),
        "the late old-generation reply was ignored"
    );
    assert_eq!(controller.selected.get_untracked(), None);
    assert!(!controller.loaded.get_untracked(), "the first load is anew");

    let pump = ReactiveRuntime::get().expect("runtime installed by setup()");
    let deadline = Instant::now() + PUMP_DEADLINE;
    while !controller.first_load_settled.get_untracked() {
        assert!(Instant::now() < deadline, "the restarted load never landed");
        pump.pump_local();
        runtime.block_on(async { tokio::time::sleep(Duration::from_millis(5)).await });
    }
    let names: Vec<String> = controller
        .sessions
        .get_untracked()
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(names, vec!["fresh".to_string()]);
}

struct SwitchableRepo {
    names: Mutex<Vec<String>>,
    gated: std::sync::atomic::AtomicBool,
    release: tokio::sync::Notify,
}

impl SwitchableRepo {
    fn open(&self) {
        self.gated.store(false, Ordering::SeqCst);
        self.release.notify_waiters();
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for SwitchableRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        while self.gated.load(Ordering::SeqCst) {
            let parked = self.release.notified();
            if !self.gated.load(Ordering::SeqCst) {
                break;
            }
            parked.await;
        }
        let names = self.names.lock().expect("ok").clone();
        Ok(names.iter().map(|n| stub_session(n)).collect())
    }

    async fn create_session(&self, _params: CreateSessionParams) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the switch test")
    }

    async fn rename_session(&self, _request: RenameRequest) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the switch test")
    }

    async fn kill_session(&self, _id: String) -> Result<(), AppFailure> {
        unreachable!("not exercised by the switch test")
    }
}

/// Opts the loading rain in for one test and back out when dropped, even on a panic.
struct RainOn;

impl RainOn {
    fn new() -> Self {
        set_loading_rain_for_tests(true);
        RainOn
    }
}

impl Drop for RainOn {
    fn drop(&mut self) {
        set_loading_rain_for_tests(false);
    }
}

fn switchable(names: &[&str], wait_for: &str) -> (Harness, Arc<SwitchableRepo>) {
    let repo = Arc::new(SwitchableRepo {
        names: Mutex::new(names.iter().map(|n| n.to_string()).collect()),
        gated: std::sync::atomic::AtomicBool::new(false),
        release: tokio::sync::Notify::new(),
    });
    let mut h = Harness::mount_over(
        Some(Arc::clone(&repo) as SharedSessionsRepository),
        support::surface(),
    );
    expect_connection_controller().connect(mock_target(false));
    h.pump_until_values("host A's list", |v| v.iter().any(|s| s == wait_for));
    (h, repo)
}

fn set_names(repo: &SwitchableRepo, names: &[&str]) {
    *repo.names.lock().expect("ok") = names.iter().map(|n| n.to_string()).collect();
}

fn assert_only_beta(h: &mut Harness) {
    let values = shown_names(&h.root);
    assert!(
        !values.iter().any(|s| s.starts_with("alpha")),
        "host A's cards are gone: {values:?}"
    );
    assert_eq!(h.row_count(), 1);
}

#[test]
fn switching_servers_in_one_frame_replaces_the_old_hosts_cards() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, repo) = switchable(&["alpha-one", "alpha-two"], "alpha-two");
    set_names(&repo, &["beta-one"]);
    let connection = expect_connection_controller();
    connection.disconnect();
    connection.connect(mock_target(false));

    h.pump_until_values("host B's list", |v| v.iter().any(|s| s == "beta-one"));
    assert_only_beta(&mut h);
}

#[test]
fn switching_servers_across_frames_replaces_the_old_hosts_cards_and_selection() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, repo) = switchable(&["alpha-one", "alpha-two"], "alpha-two");
    let connection = expect_connection_controller();

    connection.disconnect();
    for _ in 0..3 {
        h.frame();
    }
    assert!(
        shown_names(&h.root).iter().any(|s| s == "alpha-two"),
        "the screen is still mounted, showing host A's last list"
    );

    set_names(&repo, &["beta-one"]);
    repo.gated.store(true, Ordering::SeqCst);
    connection.connect(mock_target(false));
    h.pump_until("the dial to settle", |_| {
        connection.connected.get_untracked()
    });
    for _ in 0..2 {
        h.frame();
    }
    let values = shown_names(&h.root);
    assert!(
        !values.iter().any(|s| s.starts_with("alpha")),
        "host A's cards are gone as soon as host B is up, before its list lands: {values:?}"
    );
    assert_eq!(h.row_count(), 0);

    repo.open();
    h.pump_until_values("host B's list", |v| v.iter().any(|s| s == "beta-one"));
    assert_only_beta(&mut h);
}

#[test]
fn a_switch_replays_the_loading_rain_and_the_new_first_load_releases_it() {
    let _g = serial();
    let _ambient = setup();
    let _rain = RainOn::new();
    let (mut h, repo) = switchable(&["alpha-one", "alpha-two"], "alpha-two");
    let mut clock = 0.0;
    let run_to = |h: &mut Harness, clock: &mut f64, until: f64| {
        let mut scene = h.frame();
        while *clock < until {
            *clock += 100.0;
            scene = frame_at_sized(
                &mut h.root,
                &mut h.logic,
                &mut h.state,
                &mut h.tcx,
                h.surface,
                support::ms(*clock),
            );
        }
        scene
    };

    let up = h.frame();
    assert!(up.glyph_runs > RAIN_RUNS, "the first load opens under rain");
    let released = run_to(&mut h, &mut clock, 5_000.0);
    assert!(
        released.glyph_runs < RAIN_RUNS,
        "the first load released it"
    );

    set_names(&repo, &["beta-one"]);
    let connection = expect_connection_controller();
    connection.disconnect();
    connection.connect(mock_target(false));
    h.pump_until_values("host B's list", |v| v.iter().any(|s| s == "beta-one"));
    assert_only_beta(&mut h);
    let replay = h.frame();
    assert!(
        replay.glyph_runs > RAIN_RUNS,
        "the switch re-mounts the rain: {} runs",
        replay.glyph_runs
    );
    let until = clock + 5_000.0;
    let released = run_to(&mut h, &mut clock, until);
    assert!(
        released.glyph_runs < RAIN_RUNS,
        "the new first load releases it: {} runs",
        released.glyph_runs
    );
}

fn rain_builds_over(h: &mut Harness, wall: Duration) -> usize {
    let before = rain_overlay_builds_for_tests();
    let end = Instant::now() + wall;
    h.frame();
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
        pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 1);
        h.frame();
    }
    rain_overlay_builds_for_tests() - before
}

fn rain_released_then_gated(h: &mut Harness, repo: &SwitchableRepo) {
    let mut clock = 0.0;
    let mut runs = h.frame().glyph_runs;
    assert!(runs > RAIN_RUNS, "the first load opens under rain");
    while runs >= RAIN_RUNS {
        assert!(clock < 5_000.0, "the first rain never ended");
        clock += 100.0;
        runs = frame_at_sized(
            &mut h.root,
            &mut h.logic,
            &mut h.state,
            &mut h.tcx,
            h.surface,
            support::ms(clock),
        )
        .glyph_runs;
    }
    repo.gated.store(true, Ordering::SeqCst);
}

#[test]
fn a_switch_arms_the_rain_at_once() {
    let _g = serial();
    let _ambient = setup();
    let _rain = RainOn::new();
    let (mut h, repo) = switchable(&["alpha-one"], "alpha-one");
    rain_released_then_gated(&mut h, &repo);

    set_names(&repo, &["beta-one"]);
    let connection = expect_connection_controller();
    connection.disconnect();
    connection.connect(mock_target(false));
    h.pump_until("the dial to settle", |_| {
        connection.connected.get_untracked()
    });
    assert!(
        rain_builds_over(&mut h, Duration::from_millis(100)) > 0,
        "a Settings-initiated switch replays the rain immediately"
    );
}

const RAIN_RUNS: usize = 100;

const AGENTS_SESSION: &str = "herdr:agents";

struct AgentsRepo {
    agents: Mutex<Vec<SessionAgent>>,
    fail: std::sync::atomic::AtomicBool,
    calls: AtomicU32,
    lists: AtomicU32,
    stall: std::sync::atomic::AtomicBool,
    release: tokio::sync::Notify,
}

impl AgentsRepo {
    fn new(agents: Vec<SessionAgent>) -> Self {
        Self {
            agents: Mutex::new(agents),
            fail: std::sync::atomic::AtomicBool::new(false),
            calls: AtomicU32::new(0),
            lists: AtomicU32::new(0),
            stall: std::sync::atomic::AtomicBool::new(false),
            release: tokio::sync::Notify::new(),
        }
    }

    fn calls(&self) -> u32 {
        self.calls.load(Ordering::SeqCst)
    }

    fn lists(&self) -> u32 {
        self.lists.load(Ordering::SeqCst)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for AgentsRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        let mut session = stub_session(AGENTS_SESSION);
        session.backend = SessionBackend::Herdr;
        session.agents = Some(summary(1, 0, 1, 0, &["claude"]));
        Ok(vec![session, stub_session("other")])
    }

    async fn list_agents(&self, _session_id: String) -> Result<Vec<SessionAgent>, AppFailure> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.stall.swap(false, Ordering::SeqCst) {
            self.release.notified().await;
        }
        if self.fail.load(Ordering::SeqCst) {
            return Err(AppFailure::Network("list_agents refused".to_string()));
        }
        Ok(self.agents.lock().expect("ok").clone())
    }

    async fn create_session(&self, _params: CreateSessionParams) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the agent-list tests")
    }

    async fn rename_session(&self, _request: RenameRequest) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the agent-list tests")
    }

    async fn kill_session(&self, _id: String) -> Result<(), AppFailure> {
        unreachable!("not exercised by the agent-list tests")
    }
}

fn session_agent(pane_id: u32, status: AgentStatus) -> SessionAgent {
    SessionAgent {
        pane_id,
        tab_position: Some(0),
        space_id: None,
        space_name: None,
        tab_name: "work".to_string(),
        kind: "claude".to_string(),
        name: Some(format!("agent{pane_id}")),
        display_kind: None,
        status,
        title: None,
        summary: None,
        change_seq: 1,
        state_since_unix_s: None,
    }
}

fn agent_rows(controller: &SessionsController) -> Vec<(u32, AgentStatus)> {
    controller
        .agents
        .get_untracked()
        .iter()
        .map(|agent| (agent.pane_id, agent.status))
        .collect()
}

async fn selected_with_agents(repo: &Arc<AgentsRepo>) -> Arc<SessionsController> {
    let controller = Arc::new(SessionsController::new(
        Arc::clone(repo) as SharedSessionsRepository
    ));
    controller.set_detail_visible(true);
    controller.refresh().await;
    controller.select(AGENTS_SESSION);
    controller.refresh_agents().await;
    controller
}

async fn tick(controller: &SessionsController) {
    assert!(controller.take_poll_tick(), "the poll is armed");
    controller.refresh_from_poll().await;
}

#[tokio::test]
async fn swapping_two_agents_statuses_at_constant_counts_updates_the_rows_on_the_next_tick() {
    let repo = Arc::new(AgentsRepo::new(vec![
        session_agent(1, AgentStatus::Blocked),
        session_agent(2, AgentStatus::Working),
    ]));
    let controller = selected_with_agents(&repo).await;
    assert_eq!(
        agent_rows(&controller),
        [(1, AgentStatus::Blocked), (2, AgentStatus::Working)]
    );

    // The roll-up still reads one blocked, one working: only the rows moved.
    *repo.agents.lock().expect("ok") = vec![
        session_agent(1, AgentStatus::Working),
        session_agent(2, AgentStatus::Blocked),
    ];
    tick(&controller).await;

    assert_eq!(
        agent_rows(&controller),
        [(2, AgentStatus::Blocked), (1, AgentStatus::Working)]
    );
}

#[tokio::test]
async fn a_failed_agent_read_keeps_the_previous_rows_and_the_next_tick_retries() {
    let repo = Arc::new(AgentsRepo::new(vec![session_agent(
        1,
        AgentStatus::Blocked,
    )]));
    let controller = selected_with_agents(&repo).await;

    repo.fail.store(true, Ordering::SeqCst);
    *repo.agents.lock().expect("ok") = vec![session_agent(1, AgentStatus::Idle)];
    tick(&controller).await;
    assert_eq!(agent_rows(&controller), [(1, AgentStatus::Blocked)]);

    repo.fail.store(false, Ordering::SeqCst);
    tick(&controller).await;
    assert_eq!(agent_rows(&controller), [(1, AgentStatus::Idle)]);
}

#[tokio::test]
async fn a_hidden_detail_never_reads_agents_and_a_selection_change_empties_the_list_at_once() {
    let repo = Arc::new(AgentsRepo::new(vec![session_agent(
        1,
        AgentStatus::Blocked,
    )]));
    let controller = selected_with_agents(&repo).await;
    assert_eq!(repo.calls(), 1);

    controller.select("other");
    assert!(
        controller.agents.get_untracked().is_empty(),
        "cleared on the change"
    );
    tick(&controller).await;
    assert_eq!(repo.calls(), 1, "a session without agents is never asked");

    controller.select(AGENTS_SESSION);
    controller.set_detail_visible(false);
    tick(&controller).await;
    assert_eq!(repo.calls(), 1, "a Compact window pays for nothing");
    assert!(controller.agents.get_untracked().is_empty());
}

#[tokio::test]
async fn a_stalled_agents_read_does_not_delay_the_next_list_poll() {
    let repo = Arc::new(AgentsRepo::new(vec![session_agent(
        1,
        AgentStatus::Blocked,
    )]));
    let controller = selected_with_agents(&repo).await;
    let (calls, lists) = (repo.calls(), repo.lists());

    repo.stall.store(true, Ordering::SeqCst);
    assert!(controller.take_poll_tick(), "the poll is armed");
    let first = controller.refresh_from_poll();
    let second = async {
        while repo.calls() == calls {
            tokio::task::yield_now().await;
        }
        assert!(
            controller.take_poll_tick(),
            "the list poll's claim is free while the agents read hangs"
        );
        controller.refresh_from_poll().await;
        assert_eq!(repo.lists(), lists + 2, "the second list refresh ran");
        assert_eq!(
            repo.calls(),
            calls + 1,
            "the hung agents read is single-flight: no second one stacked"
        );
        repo.release.notify_one();
    };
    tokio::join!(first, second);

    tick(&controller).await;
    assert_eq!(
        repo.calls(),
        calls + 2,
        "the claim released: agents read again"
    );
}

#[test]
fn a_visible_edge_with_a_selected_session_fetches_the_agents_without_a_tick() {
    use frust_reactive::ReactiveRuntime;

    let _g = serial();
    let _ambient = setup();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    let repo = Arc::new(AgentsRepo::new(vec![session_agent(
        1,
        AgentStatus::Blocked,
    )]));
    let controller = Arc::new(SessionsController::new(
        Arc::clone(&repo) as SharedSessionsRepository
    ));
    runtime.block_on(async {
        controller.refresh().await;
        controller.select(AGENTS_SESSION);
    });
    assert_eq!(repo.calls(), 0, "hidden: nothing read yet");

    controller.set_detail_visible(true);
    let pump = ReactiveRuntime::get().expect("runtime installed by setup()");
    let deadline = Instant::now() + PUMP_DEADLINE;
    while repo.calls() == 0 {
        assert!(Instant::now() < deadline, "the edge never fetched");
        pump.pump_local();
        runtime.block_on(tokio::task::yield_now());
    }
    while agent_rows(&controller).is_empty() {
        assert!(Instant::now() < deadline, "the rows never landed");
        pump.pump_local();
        runtime.block_on(tokio::task::yield_now());
    }
    assert_eq!(agent_rows(&controller), [(1, AgentStatus::Blocked)]);

    controller.set_detail_visible(true);
    assert_eq!(repo.calls(), 1, "a repeated value is not an edge");
    controller.set_detail_visible(false);
    assert!(
        controller.agents.get_untracked().is_empty(),
        "the hidden edge clears the list"
    );
}

struct FailingPreferencesRepo;

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl PreferencesRepository for FailingPreferencesRepo {
    async fn load_preferences(&self) -> Result<Preferences, AppFailure> {
        Err(AppFailure::Storage("simulated read failure".to_string()))
    }

    async fn save_appearance(
        &self,
        _prefs: AppearancePrefs,
    ) -> Result<AppearancePrefs, AppFailure> {
        unreachable!("not exercised by the cadence tests")
    }

    async fn save_theme_id(&self, _id: String) -> Result<String, AppFailure> {
        unreachable!("not exercised by the cadence tests")
    }

    async fn save_poll_prefs(&self, _prefs: PollPrefs) -> Result<PollPrefs, AppFailure> {
        unreachable!("not exercised by the cadence tests")
    }
}

#[tokio::test]
async fn the_default_pref_resolves_to_the_three_second_pin() {
    let preferences: SharedPreferencesRepository = Arc::new(MockPreferencesRepository::seeded());

    let interval = resolve_poll_interval(&preferences).await;

    assert_eq!(interval, Duration::from_secs(u64::from(POLL_PERIOD_SECS)));
}

#[tokio::test]
async fn changing_the_pref_mid_mount_changes_the_next_scheduled_interval_for_both_loops() {
    let preferences: SharedPreferencesRepository = Arc::new(MockPreferencesRepository::seeded());

    let first = resolve_poll_interval(&preferences).await;
    assert_eq!(
        first,
        Duration::from_secs(3),
        "the shipped default, before any settings edit"
    );

    preferences
        .save_poll_prefs(PollPrefs {
            layout_refresh_secs: 10,
            bell_notifications: true,
            touch_feedback: true,
        })
        .await
        .expect("a legal choice-set value is accepted");

    let second = resolve_poll_interval(&preferences).await;
    assert_eq!(
        second,
        Duration::from_secs(10),
        "the next resolve — the one either loop's next scheduled sleep reads — sees the live value"
    );
}

#[tokio::test]
async fn a_pref_read_failure_falls_back_to_the_default_without_killing_the_loop() {
    let preferences: SharedPreferencesRepository = Arc::new(FailingPreferencesRepo);

    let interval = resolve_poll_interval(&preferences).await;

    assert_eq!(interval, Duration::from_secs(u64::from(POLL_PERIOD_SECS)));
}

fn sized(size: Size, repository: Option<SharedSessionsRepository>) -> Harness {
    let metrics = support::metrics_at(size.width, size.height);
    let mut h =
        support::mount_with_metrics(Some(metrics), || Harness::mount_over(repository, size));
    expect_connection_controller().connect(mock_target(false));
    h.frame();
    h
}

fn count_values(h: &Harness, value: &str) -> usize {
    node_values(&h.root).iter().filter(|v| *v == value).count()
}

fn has_empty_hint(h: &Harness) -> bool {
    let hint = "Create one to start working on this server.";
    texts(h).iter().any(|t| t.contains(hint))
        || h.root
            .semantics()
            .nodes
            .iter()
            .any(|(_, n)| n.description().is_some_and(|d| d.contains(hint)))
}

fn has_label(h: &Harness, label: &str) -> bool {
    node_labels(&h.root).iter().any(|l| l == label)
}

fn has_value(h: &Harness, value: &str) -> bool {
    count_values(h, value) > 0
}

#[test]
fn a_rex_session_with_a_spaced_label_shows_in_the_list_and_opens_its_info() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    assert!(
        home_rows(&h.root)
            .iter()
            .any(|(name, _)| name == "api server"),
        "the list row prints the label"
    );
    open_info_sheet(&mut h, "api server");

    assert!(
        has_value(&h, "api server"),
        "the sheet prints the label, not a bare id"
    );
    assert!(!has_value(&h, "rex:7c1d2e4a-5b3f-4a86-9d10-3e8f6a2b1c04"));
}

struct FailFirstRepo {
    calls: AtomicU32,
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for FailFirstRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(AppFailure::Network("first load".to_string()));
        }
        Ok(vec![stub_session("alpha")])
    }

    async fn create_session(&self, _params: CreateSessionParams) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the retry test")
    }

    async fn rename_session(&self, _request: RenameRequest) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the retry test")
    }

    async fn kill_session(&self, _id: String) -> Result<(), AppFailure> {
        unreachable!("not exercised by the retry test")
    }
}

#[test]
fn a_failed_first_load_on_the_phone_shows_the_retry_state_instead_of_empty_groups() {
    let _g = serial();
    let _ambient = setup();
    let repo = Arc::new(FailFirstRepo {
        calls: AtomicU32::new(0),
    });
    let mut h = sized(PHONE, Some(Arc::clone(&repo) as SharedSessionsRepository));
    h.pump_until("the failed state", |h| {
        has_label(h, "Couldn't load sessions")
    });
    assert!(has_label(&h, "Retry"));
    assert!(
        !node_values(&h.root)
            .iter()
            .any(|v| v.contains("no sessions")),
        "no empty backend group stands in for the failure"
    );
    assert!(!has_value(&h, "MULTIPLEXERS"));

    h.tap_label("Retry");
    h.pump_until_values("the retried load", |values| {
        values.iter().any(|v| v == "alpha")
    });
    assert_eq!(repo.calls.load(Ordering::SeqCst), 2);
    assert!(!has_label(&h, "Couldn't load sessions"));
}

#[test]
fn a_phone_card_tap_still_attaches_and_marks_this_device() {
    let _g = serial();
    let _ambient = setup();
    let mut h = sized(PHONE, None);
    h.await_sessions();
    assert!(
        !has_label(&h, "Select a session"),
        "no detail pane on a phone"
    );
    let rows = home_rows(&h.root);
    let here = rows.iter().filter(|(_, sub)| sub.contains("this device"));
    assert_eq!(here.count(), 1, "{rows:?}");

    h.tap_value(SEEDED[0]);
    h.settle();

    assert_eq!(h.depth(), 2, "a phone tap attaches");
}

struct RecordingCreateRepo {
    created: Mutex<Vec<CreateSessionParams>>,
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for RecordingCreateRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        let mut all = vec![stub_session("alpha")];
        all.extend(
            self.created
                .lock()
                .unwrap()
                .iter()
                .map(|params| stub_session(&params.name)),
        );
        Ok(all)
    }

    async fn create_session(&self, params: CreateSessionParams) -> Result<Session, AppFailure> {
        let session = stub_session(&params.name);
        self.created.lock().unwrap().push(params);
        Ok(session)
    }

    async fn rename_session(&self, _request: RenameRequest) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the backend-choice tests")
    }

    async fn kill_session(&self, _id: String) -> Result<(), AppFailure> {
        unreachable!("not exercised by the backend-choice tests")
    }
}

fn offering(size: Size, backends: Vec<ServerBackend>) -> (Harness, Arc<RecordingCreateRepo>) {
    let repo = Arc::new(RecordingCreateRepo {
        created: Mutex::new(Vec::new()),
    });
    let mut h = sized(size, Some(Arc::clone(&repo) as SharedSessionsRepository));
    advertise(backends);
    h.pump_until_values("the seeded row", |values| {
        values.iter().any(|v| v == "alpha")
    });
    (h, repo)
}

#[test]
fn the_info_sheet_shows_the_name_and_four_stats() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    open_info_sheet(&mut h, SEEDED[0]);
    assert_eq!(h.depth(), 2, "the sheet is pushed as its own page");
    assert_eq!(count_values(&h, "dev"), 1, "the sheet's header");
    assert!(has_value(&h, "zellij \u{b7} started 3 hours ago"));
    assert!(has_label(&h, "running"), "{:?}", node_labels(&h.root));
    let stats: Vec<Option<String>> = ["tabs", "panes", "clients", "bell"]
        .iter()
        .map(|label| info_stat(&h, label))
        .collect();
    assert_eq!(
        stats,
        [
            Some("4".to_string()),
            Some("9".to_string()),
            Some("0".to_string()),
            Some("ringing".to_string()),
        ]
    );
    for value in ["LAYOUT", "CLIENTS", "0 attached"] {
        assert!(has_value(&h, value), "{value}: {:?}", node_values(&h.root));
    }
    assert_eq!(count_values(&h, "this device"), 1, "the sheet's client");
    assert!(!has_value(&h, "AGENTS"));
}

#[test]
fn a_tab_chip_switches_the_pane_map_to_that_tabs_panes() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    open_info_sheet(&mut h, SEEDED[0]);
    for wanted in ["btop", "ed@workbench:~", "+1 floating"] {
        assert!(has_value(&h, wanted), "the focused tab: {wanted}");
    }
    assert!(!has_value(&h, "hx"));

    h.tap_label("Tab edit");
    h.frame();
    for wanted in ["hx", "shell", "tests"] {
        assert!(has_value(&h, wanted), "the chosen tab: {wanted}");
    }
    assert!(!has_value(&h, "btop"), "{:?}", node_values(&h.root));
    assert!(!has_value(&h, "+1 floating"), "edit has no floating pane");
}

const SHORT_LANDSCAPE: Size = Size::new(800.0, 360.0);

fn attach_on_screen(h: &Harness) -> Option<Point> {
    node_centers_by_label(&h.root, ATTACH)
        .first()
        .copied()
        .filter(|p| p.y > 0.0 && p.y < SHORT_LANDSCAPE.height)
}

#[test]
fn a_short_window_scrolls_the_info_sheet_until_its_attach_button_is_reachable() {
    let _g = serial();
    let _ambient = setup();
    let mut h = sized(SHORT_LANDSCAPE, None);
    h.await_sessions();
    open_info_sheet(&mut h, SEEDED[0]);
    assert!(has_value(&h, "LAYOUT"), "{:?}", node_values(&h.root));

    let x = SHORT_LANDSCAPE.width / 2.0;
    for _ in 0..4 {
        if attach_on_screen(&h).is_some() {
            break;
        }
        let path: Vec<Point> = (1..=12)
            .map(|step| Point::new(x, 300.0 - f64::from(step) * 20.0))
            .collect();
        support::drag(&mut h.root, &mut h.state, Point::new(x, 300.0), &path);
        h.root.event(
            &mut h.state,
            &pointer(PointerPhase::Up, path[path.len() - 1]),
        );
        h.settle();
    }
    let attach = attach_on_screen(&h).unwrap_or_else(|| {
        panic!(
            "Attach never came on screen: {:?}",
            node_centers_by_label(&h.root, ATTACH)
        )
    });
    h.tap(attach);
    h.flush();
    h.settle();
    assert_eq!(h.depth(), 2, "the reachable Attach pushed the terminal");
}

#[test]
fn a_tall_phone_keeps_the_whole_info_sheet_in_view_without_scrolling() {
    let _g = serial();
    let _ambient = setup();
    let mut h = sized(PHONE, None);
    h.await_sessions();
    open_info_sheet(&mut h, SEEDED[0]);
    let attach = node_centers_by_label(&h.root, ATTACH)[0];
    assert!(attach.y < PHONE.height, "{attach:?}");
    let sheet_top = node_centers_by_label(&h.root, "D")
        .last()
        .expect("the sheet's avatar")
        .y;
    assert!(
        sheet_top > PHONE.height / 3.0,
        "the panel still fits its content: {sheet_top}"
    );

    let x = PHONE.width / 2.0;
    let path: Vec<Point> = (1..=8)
        .map(|step| Point::new(x, 700.0 - f64::from(step) * 20.0))
        .collect();
    support::drag(&mut h.root, &mut h.state, Point::new(x, 700.0), &path);
    h.root.event(
        &mut h.state,
        &pointer(PointerPhase::Up, path[path.len() - 1]),
    );
    h.settle();
    h.settle();
    let after = node_centers_by_label(&h.root, ATTACH)[0];
    assert!(
        (after.y - attach.y).abs() < EPSILON,
        "a drag moves nothing for good: {attach:?} {after:?}"
    );
}

#[test]
fn a_herdr_info_sheet_has_no_rename_or_kill_and_shows_the_agents_line() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    open_info_sheet(&mut h, "herdr");
    let labels = node_labels(&h.root);
    assert!(labels.iter().any(|l| l == ATTACH), "{labels:?}");
    for gone in [RENAME, KILL] {
        assert!(!labels.iter().any(|l| l == gone), "{gone}: {labels:?}");
    }
    assert!(has_value(&h, "AGENTS"), "{:?}", node_values(&h.root));
    assert!(!has_value(&h, "CLIENTS"));
    assert_eq!(info_stat(&h, "spaces").as_deref(), Some("5"));
}

#[test]
fn the_sheets_attach_closes_it_and_pushes_the_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    open_info_sheet(&mut h, "ops");
    h.tap_label(ATTACH);
    h.settle();
    assert_eq!(h.depth(), 2, "the sheet gave its place to the terminal");
    assert!(!has_value(&h, "LAYOUT"), "{:?}", node_values(&h.root));
}

#[test]
fn the_sheet_closes_when_its_session_leaves_the_list() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount_with(
        None,
        Some(Arc::new(FastPollPreferences)),
        support::surface(),
    );
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();

    open_info_sheet(&mut h, "ops");
    assert_eq!(h.depth(), 2);
    let repo = expect_mock_sessions_repository();
    spawn_local(async move {
        repo.kill_session(SEEDED_TMUX_ID.to_string())
            .await
            .expect("the seeded tmux session exists");
    });
    h.pump_until("the row to leave the list", |h| {
        !home_rows(&h.root).iter().any(|(name, _)| name == "ops")
    });
    h.flush();
    assert_eq!(h.depth(), 1, "the sheet closed itself");
    assert!(
        !shown_names(&h.root).iter().any(|v| v == "ops"),
        "{:?}",
        node_values(&h.root)
    );
}

#[test]
fn tapping_a_row_attaches() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    h.tap_value("ops");
    h.settle();
    assert_eq!(h.depth(), 2, "the row tap pushed the terminal");
}

#[test]
fn the_seeded_herdr_summary_is_the_rollup_of_the_terminal_mocks_default_agents() {
    use muxr::features::terminal::data::repositories::mock_terminal_repository::default_agents_for_preview;
    let rollup = AgentSummary::from_statuses(
        default_agents_for_preview()
            .iter()
            .map(|agent| (agent.status, agent.kind.as_str())),
    );
    let sessions = MockSessionsRepository::seeded().snapshot();
    let herdr = sessions
        .iter()
        .find(|session| session.id == SEEDED_HERDR_ID)
        .expect("herdr");
    assert_eq!(herdr.agents.as_ref(), Some(&rollup));
}

struct FastPollPreferences;

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl PreferencesRepository for FastPollPreferences {
    async fn load_preferences(&self) -> Result<Preferences, AppFailure> {
        let mut prefs = Preferences::defaults();
        prefs.poll.layout_refresh_secs = 1;
        Ok(prefs)
    }

    async fn save_appearance(
        &self,
        _prefs: AppearancePrefs,
    ) -> Result<AppearancePrefs, AppFailure> {
        unreachable!("not exercised by the pause test")
    }

    async fn save_theme_id(&self, _id: String) -> Result<String, AppFailure> {
        unreachable!("not exercised by the pause test")
    }

    async fn save_poll_prefs(&self, _prefs: PollPrefs) -> Result<PollPrefs, AppFailure> {
        unreachable!("not exercised by the pause test")
    }
}

const SERVERS_FAB: &str = "Servers";
const SAVED_HOST: &str = "saved.example";
const SAVED_ENDPOINT: &str = "saved.example:50051";

struct Shell {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    surface: Size,
}

impl Shell {
    fn mount(size: Size) -> Shell {
        static SPENT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        SPENT.get_or_init(|| {
            let mut throwaway = MuxrApp.init();
            let _ = MuxrApp.build(&mut throwaway);
        });
        provide_context(support::metrics_at(size.width, size.height));
        let mut shell = Shell {
            root: RenderRoot::new(),
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state: MuxrApp.init(),
            tcx: TextContext::new(),
            surface: size,
        };
        shell.settle();
        expect_connection_controller().connect(mock_target(false));
        app_nav().push("/sessions");
        shell.settle();
        shell.pump_until("the seeded sessions", |s| s.shows_seeded());
        shell.settle();
        shell
    }

    fn shows_seeded(&self) -> bool {
        let values = shown_names(&self.root);
        SEEDED.iter().all(|name| values.iter().any(|v| v == name))
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.surface,
        )
    }

    fn pump_until(&mut self, what: &str, done: impl Fn(&Shell) -> bool) {
        let deadline = Instant::now() + PUMP_DEADLINE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            pump_frames(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
                1,
            );
            self.settle();
        }
    }
}

#[test]
fn a_phone_has_neither_the_fab_nor_the_gear() {
    let _g = serial();
    let _ambient = setup();
    let shell = Shell::mount(PHONE);
    let labels = node_labels(&shell.root);
    for gone in [SERVERS_FAB, "Settings"] {
        assert!(!labels.iter().any(|l| l == gone), "{gone}: {labels:?}");
    }
}

fn save_server(host: &str, port: u16, label: &str) {
    expect_saved_servers()
        .save(SavedServer {
            host: host.to_string(),
            port,
            trust_mode: TrustMode::System,
            label: label.to_string(),
            last_used_ms: epoch_millis(),
            read_only: false,
            has_credential: true,
            token_name: None,
            fingerprint: None,
        })
        .expect("the mock store never fails");
}

/// Pro, plus a saved server with an unlocked credential.
fn save_an_unlocked_peer(shell: &mut Shell) -> Arc<ProController> {
    mock_entitlement()
        .expect("tests/support opted this process into the mock")
        .set_entitlement(Entitlement::Pro);
    let pro = expect_pro_controller();
    let refreshing = Arc::clone(&pro);
    spawn_local(async move { refreshing.refresh().await });
    shell.pump_until("pro", |_| pro.is_pro_untracked());
    save_server(SAVED_HOST, 50051, "Saved rig");
    let mut keyring = Keyring::new();
    keyring.insert(
        SAVED_ENDPOINT,
        zeroize::Zeroizing::new("s3cr3t".to_string()),
    );
    expect_keyring().publish(keyring);
    pro
}

const ELSEWHERE_ROW: &str = "Switch to Saved rig";

/// A phone whose list names the saved server, last seen with an agent waiting.
fn phone_with_a_server_waiting_elsewhere() -> (Shell, Arc<ProController>) {
    let mut shell = Shell::mount(PHONE);
    let pro = save_an_unlocked_peer(&mut shell);
    let page = PageSnapshot {
        sessions: expect_mock_sessions_repository().snapshot(),
        info: None,
        read_only: false,
    };
    use_last_seen()
        .expect("the app provides the last-seen handle")
        .record_seen(
            SAVED_ENDPOINT,
            SeenServer {
                glimpses: Vec::new(),
                seen_at_ms: epoch_millis(),
                page: Some(Arc::new(page)),
            },
        );
    shell.pump_until("the other server's row", |s| {
        node_labels(&s.root).iter().any(|l| l == ELSEWHERE_ROW)
    });
    (shell, pro)
}

fn tap_elsewhere(shell: &mut Shell) {
    let row = node_centers_by_label(&shell.root, ELSEWHERE_ROW)[0];
    tap(&mut shell.root, &mut shell.state, row);
    shell.settle();
}

fn live_endpoint() -> Option<String> {
    let info = expect_connection_controller().server_info.get_untracked();
    info.map(|info| info.endpoint)
}

#[test]
fn a_row_waiting_elsewhere_switches_to_its_server() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, _pro) = phone_with_a_server_waiting_elsewhere();
    tap_elsewhere(&mut shell);
    shell.pump_until("the switch to land", |_| {
        live_endpoint().as_deref() == Some(SAVED_ENDPOINT)
    });
    shell.pump_until("the new server's list", |s| {
        s.shows_seeded() && !node_labels(&s.root).iter().any(|l| l == ELSEWHERE_ROW)
    });
}

#[test]
fn the_server_sheet_counts_the_agents_waiting_elsewhere_and_switches_to_them() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, _pro) = phone_with_a_server_waiting_elsewhere();
    let title = node_centers_by_label(&shell.root, &server_title("mock.example"))[0];
    tap(&mut shell.root, &mut shell.state, title);
    shell.settle();
    let labels = node_labels(&shell.root);
    let row = labels
        .iter()
        .find(|l| l.starts_with("Saved rig, "))
        .unwrap_or_else(|| panic!("{labels:?}"))
        .clone();
    assert_eq!(row, "Saved rig, 1 waiting \u{b7} just now");

    let at = node_centers_by_label(&shell.root, &row)[0];
    tap(&mut shell.root, &mut shell.state, at);
    shell.pump_until("the switch to land", |s| {
        live_endpoint().as_deref() == Some(SAVED_ENDPOINT) && s.state.overlays.depth() == 1
    });
    shell.pump_until("the new server's list", |s| s.shows_seeded());
}

#[test]
fn a_free_install_meets_the_paywall_instead_of_the_other_server() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, pro) = phone_with_a_server_waiting_elsewhere();
    save_server("mock.example", 7777, "Mock rig");
    pro.entitlement.set(Entitlement::Free);
    shell.settle();
    let pages = shell.state.overlays.depth();
    tap_elsewhere(&mut shell);
    shell.pump_until("the paywall", |s| s.state.overlays.depth() == pages + 1);
    assert_eq!(live_endpoint().as_deref(), Some(MOCK_ENDPOINT));
}

const GOTO: &str = "Go to";
const CANCEL: &str = "Cancel";
const FARAWAY: &str = "faraway, 1 tab, zellij";

fn shell_has(shell: &Shell, label: &str) -> bool {
    node_labels(&shell.root).iter().any(|l| l == label)
}

fn shell_tap(shell: &mut Shell, label: &str) {
    let at = *node_centers_by_label(&shell.root, label)
        .first()
        .unwrap_or_else(|| panic!("no {label:?}: {:?}", node_labels(&shell.root)));
    tap(&mut shell.root, &mut shell.state, at);
    shell.settle();
}

/// The Go to sheet's rows, each named by its title, sub line and trailing word.
fn goto_rows(shell: &Shell) -> Vec<String> {
    node_labels(&shell.root)
        .into_iter()
        .filter(|label| {
            ["zellij", "herdr", "tmux", "rex", "mock.example"]
                .iter()
                .any(|word| label.ends_with(&format!(", {word}")))
        })
        .collect()
}

fn goto_row(shell: &Shell, title: &str) -> String {
    goto_rows(shell)
        .into_iter()
        .find(|row| row.starts_with(&format!("{title}, ")))
        .unwrap_or_else(|| panic!("no row {title:?}: {:?}", goto_rows(shell)))
}

fn open_goto(shell: &mut Shell) {
    shell_tap(shell, GOTO);
    shell.pump_until("Go to", |s| {
        shell_has(s, CANCEL) && !goto_rows(s).is_empty()
    });
    shell.settle();
}

fn type_query(shell: &mut Shell, query: &str) {
    for c in query.chars() {
        shell
            .root
            .event(&mut shell.state, &char_key(&c.to_string()));
    }
    shell.settle();
}

fn attached_session() -> Option<String> {
    (!app_nav().on_sessions())
        .then(|| terminal_param(muxr::routes::TERMINAL_SESSION_QUERY_KEY))
        .flatten()
}

/// The saved server, last seen with one session the mock will also list.
fn record_a_session_elsewhere() {
    let mut session = stub_session("faraway");
    session.id = SEEDED_DEV_ID.to_string();
    session.layout.tabs = 1;
    session.backend = SessionBackend::Zellij;
    let page = PageSnapshot {
        sessions: vec![session],
        info: None,
        read_only: false,
    };
    use_last_seen()
        .expect("the app provides the last-seen handle")
        .record_seen(
            SAVED_ENDPOINT,
            SeenServer {
                glimpses: Vec::new(),
                seen_at_ms: epoch_millis(),
                page: Some(Arc::new(page)),
            },
        );
}

fn phone_with_a_session_elsewhere() -> (Shell, Arc<ProController>) {
    let mut shell = Shell::mount(PHONE);
    let pro = save_an_unlocked_peer(&mut shell);
    record_a_session_elsewhere();
    (shell, pro)
}

#[test]
fn go_to_opens_on_a_focused_field_filters_as_typed_and_cancel_closes_it() {
    let _g = serial();
    let _ambient = setup();
    let mut shell = Shell::mount(PHONE);
    let rest = shell.state.overlays.depth();
    open_goto(&mut shell);
    assert_eq!(shell.state.overlays.depth(), rest + 1);
    let all = goto_rows(&shell).len();
    goto_row(&shell, "dev");
    goto_row(&shell, "ops");

    type_query(&mut shell, "jumping");
    let rows = goto_rows(&shell);
    assert!(rows.len() < all, "{rows:?}");
    assert!(
        rows.iter().all(|row| row.starts_with("jumping-peach")),
        "{rows:?}"
    );

    shell_tap(&mut shell, CANCEL);
    shell.pump_until("Go to to close", |s| s.state.overlays.depth() == rest);
}

#[test]
fn a_pane_title_typed_in_go_to_leaves_its_sessions_row() {
    let _g = serial();
    let _ambient = setup();
    let mut shell = Shell::mount(PHONE);
    open_goto(&mut shell);

    type_query(&mut shell, "tail -f");
    assert_eq!(goto_rows(&shell), ["dev, tail -f, zellij"]);
}

#[test]
fn a_go_to_row_of_the_connected_server_attaches() {
    let _g = serial();
    let _ambient = setup();
    let mut shell = Shell::mount(PHONE);
    open_goto(&mut shell);
    let row = goto_row(&shell, "dev");
    shell_tap(&mut shell, &row);
    shell.pump_until("the terminal", |_| {
        attached_session().as_deref() == Some(SEEDED_DEV_ID)
    });
}

#[test]
fn a_go_to_needs_you_row_opens_the_needs_you_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut shell = Shell::mount(PHONE);
    shell.pump_until("the waiting agent", |s| shell_has(s, WAITING_ROW));
    let rest = shell.state.overlays.depth();
    open_goto(&mut shell);
    let row = goto_row(&shell, "herdr \u{b7} reviewer");
    shell_tap(&mut shell, &row);
    shell.pump_until("the needs-you sheet", |s| {
        shell_has(s, "Send 1") && !shell_has(s, CANCEL)
    });
    assert_eq!(shell.state.overlays.depth(), rest + 1);
    assert!(app_nav().on_sessions());
}

#[test]
fn a_go_to_row_of_another_server_switches_and_attaches_when_its_list_arrives() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, _pro) = phone_with_a_session_elsewhere();
    open_goto(&mut shell);
    shell_tap(&mut shell, FARAWAY);
    shell.pump_until("the attach", |_| {
        attached_session().as_deref() == Some(SEEDED_DEV_ID)
    });
    assert_eq!(live_endpoint().as_deref(), Some(SAVED_ENDPOINT));
}

#[test]
fn opening_go_to_again_drops_the_attach_still_waiting_for_another_server() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, _pro) = phone_with_a_session_elsewhere();
    let rest = shell.state.overlays.depth();
    open_goto(&mut shell);
    shell_tap(&mut shell, FARAWAY);
    shell_tap(&mut shell, GOTO);
    shell.pump_until("the switch to land", |_| {
        live_endpoint().as_deref() == Some(SAVED_ENDPOINT)
    });
    // The second sheet covers the home, so its own rows tell when the new list is in.
    shell.pump_until("the new server's list", |s| {
        goto_rows(s).iter().any(|row| row.starts_with("ops, "))
    });
    shell.settle();
    assert_eq!(shell.state.overlays.depth(), rest + 1);
    assert_eq!(attached_session(), None);
}

#[test]
fn a_free_install_meets_the_paywall_on_another_servers_go_to_row() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, pro) = phone_with_a_session_elsewhere();
    save_server("mock.example", 7777, "Mock rig");
    pro.entitlement.set(Entitlement::Free);
    shell.settle();
    let rest = shell.state.overlays.depth();
    open_goto(&mut shell);
    shell_tap(&mut shell, FARAWAY);
    shell.pump_until("the paywall", |s| {
        s.state.overlays.depth() == rest + 1 && !shell_has(s, CANCEL)
    });
    assert_eq!(live_endpoint().as_deref(), Some(MOCK_ENDPOINT));
    assert_eq!(attached_session(), None);
}

#[test]
fn go_to_closes_when_the_window_grows_to_a_tablet_whose_bar_has_no_search() {
    let _g = serial();
    let _ambient = setup();
    let mut shell = Shell::mount(PHONE);
    let rest = shell.state.overlays.depth();
    open_goto(&mut shell);
    support::reprovide_metrics(support::metrics_at(FULL_TABLET.width, FULL_TABLET.height));
    shell.surface = FULL_TABLET;
    shell.settle();
    shell.pump_until("Go to to close", |s| s.state.overlays.depth() == rest);
    assert!(!shell_has(&shell, GOTO), "{:?}", node_labels(&shell.root));
}

/// Frames for whatever is still in flight to land, where nothing visible says it has.
fn pump_shell(shell: &mut Shell, frames: usize) {
    for _ in 0..frames {
        pump_frames(
            &mut shell.root,
            &mut shell.logic,
            &mut shell.state,
            &mut shell.tcx,
            1,
        );
        shell.settle();
    }
}

fn titled(shell: &Shell, host: &str) -> Option<String> {
    node_labels(&shell.root)
        .into_iter()
        .find(|l| l.starts_with(&format!("{host}, ")) && l.ends_with("Servers and settings"))
}

/// Picks the saved server's session in Go to while its dial is held, so the attach waits.
fn wait_on_a_go_to_attach(shell: &mut Shell) -> HeldDial {
    let held = hold_next_mock_dials_for_tests(1).remove(0);
    open_goto(shell);
    shell_tap(shell, FARAWAY);
    shell.pump_until("the cached switch", |s| {
        !shell_has(s, CANCEL) && titled(s, SAVED_HOST).is_some()
    });
    shell.settle();
    held
}

/// Lets the dial through and waits for the home to show the new server's own list.
fn land_the_held_switch(shell: &mut Shell, held: HeldDial) {
    held.release(true);
    shell.pump_until("the new server's list", |s| {
        attached_session().is_some() || s.shows_seeded()
    });
    pump_shell(shell, 20);
}

/// A phone window's page alone, with Go to open over it; the shell's bar is not mounted here.
fn open_goto_over_the_page(h: &mut Harness) {
    request_goto();
    h.pump_until("Go to", |h| {
        let labels = node_labels(&h.root);
        labels.iter().any(|l| l == CANCEL)
            && labels
                .iter()
                .any(|l| l.starts_with("dev, ") || l == FARAWAY)
    });
    h.settle();
}

fn goto_phone_page() -> Harness {
    let metrics = support::metrics_at(HOME_PHONE.0, HOME_PHONE.1);
    let mut h = support::mount_with_metrics(Some(metrics), Harness::connected);
    h.settle();
    h
}

/// [`phone_with_a_session_elsewhere`] for the page alone, which a test can take away.
fn goto_phone_page_with_a_session_elsewhere() -> Harness {
    let mut h = goto_phone_page();
    mock_entitlement()
        .expect("tests/support opted this process into the mock")
        .set_entitlement(Entitlement::Pro);
    let pro = expect_pro_controller();
    let refreshing = Arc::clone(&pro);
    spawn_local(async move { refreshing.refresh().await });
    h.pump_until("pro", |_| pro.is_pro_untracked());
    save_server(SAVED_HOST, 50051, "Saved rig");
    let mut keyring = Keyring::new();
    keyring.insert(
        SAVED_ENDPOINT,
        zeroize::Zeroizing::new("s3cr3t".to_string()),
    );
    expect_keyring().publish(keyring);
    record_a_session_elsewhere();
    h.settle();
    h
}

#[test]
fn a_go_to_row_whose_action_lands_after_the_page_left_does_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = goto_phone_page();
    open_goto_over_the_page(&mut h);
    let row = node_labels(&h.root)
        .into_iter()
        .find(|l| l.starts_with("dev, "))
        .expect("the connected server's row");

    h.tap_label(&row);
    drop_the_page(&mut h);
    pump_for(&mut h, SHEET_CLOSE);
    assert_eq!(h.depth(), 1);
    assert_eq!(terminal_param("session"), None);
}

#[test]
fn a_go_to_switch_that_completes_after_the_page_left_attaches_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = goto_phone_page_with_a_session_elsewhere();
    open_goto_over_the_page(&mut h);
    let held = hold_next_mock_dials_for_tests(1).remove(0);
    h.tap_label(FARAWAY);
    pump_for(&mut h, SHEET_CLOSE);
    assert_eq!(h.depth(), 1);

    drop_the_page(&mut h);
    held.release(true);
    h.pump_until("the switch to land", |_| {
        live_endpoint().as_deref() == Some(SAVED_ENDPOINT)
    });
    pump_for(&mut h, SHEET_CLOSE);
    assert_eq!(terminal_param("session"), None);
}

#[test]
fn a_waiting_go_to_attach_is_dropped_by_opening_another_page() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, _pro) = phone_with_a_session_elsewhere();
    let held = wait_on_a_go_to_attach(&mut shell);
    app_nav().push(APP_SETTINGS_ROUTE);
    pump_shell(&mut shell, 20);
    held.release(true);
    pump_shell(&mut shell, 40);
    assert_eq!(live_endpoint().as_deref(), Some(SAVED_ENDPOINT));
    assert_eq!(attached_session(), None);
    app_nav().pop();
    pump_shell(&mut shell, 40);
    assert_eq!(attached_session(), None);
}

#[test]
fn a_waiting_go_to_attach_stays_dropped_after_leaving_and_coming_back() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, _pro) = phone_with_a_session_elsewhere();
    let held = wait_on_a_go_to_attach(&mut shell);
    app_nav().push(APP_SETTINGS_ROUTE);
    pump_shell(&mut shell, 20);
    app_nav().pop();
    shell.pump_until("the home again", |_| app_nav().on_sessions());
    pump_shell(&mut shell, 20);
    land_the_held_switch(&mut shell, held);
    assert_eq!(live_endpoint().as_deref(), Some(SAVED_ENDPOINT));
    assert_eq!(attached_session(), None);
}

#[test]
fn a_waiting_go_to_attach_is_dropped_by_a_switch_from_the_server_sheet() {
    let _g = serial();
    let _ambient = setup();
    let (mut shell, _pro) = phone_with_a_session_elsewhere();
    save_server("third.example", 7001, "Third rig");
    let mut keyring = Keyring::new();
    for endpoint in [SAVED_ENDPOINT, "third.example:7001"] {
        keyring.insert(endpoint, zeroize::Zeroizing::new("s3cr3t".to_string()));
    }
    expect_keyring().publish(keyring);
    let held = wait_on_a_go_to_attach(&mut shell);

    let title = titled(&shell, SAVED_HOST).expect("the cached switch shows its title");
    shell_tap(&mut shell, &title);
    shell.pump_until("the server sheet", |s| {
        node_labels(&s.root)
            .iter()
            .any(|l| l.starts_with("Third rig, "))
    });
    let third = node_labels(&shell.root)
        .into_iter()
        .find(|l| l.starts_with("Third rig, "))
        .expect("just seen");
    shell_tap(&mut shell, &third);
    shell.pump_until("the other switch", |_| {
        live_endpoint().as_deref() == Some("third.example:7001")
    });
    pump_shell(&mut shell, 20);
    assert_eq!(attached_session(), None);

    // Back to the first pick by hand: its list arriving now must not attach.
    expect_servers_controller().select_endpoint(
        SAVED_ENDPOINT.to_string(),
        &SwitchGate::standard(&shell.state.overlays, &expect_pro_controller(), &app_nav()),
    );
    shell.pump_until("the first server", |_| {
        live_endpoint().as_deref() == Some(SAVED_ENDPOINT)
    });
    pump_shell(&mut shell, 40);
    assert_eq!(attached_session(), None);
    drop(held);
    hold_next_mock_dials_for_tests(0);
}

struct ScriptedRepo {
    list_failure: Mutex<Option<AppFailure>>,
    kill_failure: Mutex<Option<AppFailure>>,
    list_calls: AtomicU32,
}

impl ScriptedRepo {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            list_failure: Mutex::new(None),
            kill_failure: Mutex::new(None),
            list_calls: AtomicU32::new(0),
        })
    }

    fn fail_list(&self, failure: Option<AppFailure>) {
        *self.list_failure.lock().expect("ok") = failure;
    }

    fn list_calls(&self) -> u32 {
        self.list_calls.load(Ordering::SeqCst)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for ScriptedRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        self.list_calls.fetch_add(1, Ordering::SeqCst);
        match self.list_failure.lock().expect("ok").clone() {
            Some(failure) => Err(failure),
            None => Ok(vec![stub_session("a")]),
        }
    }

    async fn create_session(&self, _params: CreateSessionParams) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the banner tests")
    }

    async fn rename_session(&self, _request: RenameRequest) -> Result<Session, AppFailure> {
        unreachable!("not exercised by the banner tests")
    }

    async fn kill_session(&self, _id: String) -> Result<(), AppFailure> {
        match self.kill_failure.lock().expect("ok").clone() {
            Some(failure) => Err(failure),
            None => Ok(()),
        }
    }
}

fn counting_controller(repo: &Arc<ScriptedRepo>) -> (SessionsController, Arc<AtomicU32>) {
    let controller = SessionsController::new(Arc::clone(repo) as SharedSessionsRepository);
    let emitted = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&emitted);
    controller
        .core()
        .failures()
        .subscribe(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        })
        .forget();
    (controller, emitted)
}

#[tokio::test]
async fn background_refreshes_raise_no_failure_for_connection_class_errors() {
    let repo = ScriptedRepo::new();
    let (controller, emitted) = counting_controller(&repo);
    controller.refresh_background().await;
    for failure in [
        AppFailure::Network("not connected to a server".to_string()),
        AppFailure::Auth("expired".to_string()),
    ] {
        repo.fail_list(Some(failure));
        controller.refresh_background().await;
        controller.refresh_from_poll().await;
    }
    assert_eq!(emitted.load(Ordering::SeqCst), 0, "no toast-bound failure");

    repo.fail_list(Some(AppFailure::Internal("boom".to_string())));
    controller.refresh_background().await;
    assert_eq!(emitted.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_user_action_failure_still_reaches_the_sink() {
    let repo = ScriptedRepo::new();
    *repo.kill_failure.lock().expect("ok") = Some(AppFailure::Network("dropped".to_string()));
    let (controller, emitted) = counting_controller(&repo);
    controller.kill("a".to_string()).await;
    assert_eq!(
        emitted.load(Ordering::SeqCst),
        1,
        "the kill's failure shows"
    );
}

fn network(message: &str) -> Option<AppFailure> {
    Some(AppFailure::Network(message.to_string()))
}

#[tokio::test]
async fn a_network_streak_raises_trouble_then_persistence_then_recovery_once_each() {
    let repo = ScriptedRepo::new();
    let (controller, emitted) = counting_controller(&repo);
    controller.refresh_background().await;
    repo.fail_list(network("down"));

    controller.refresh_from_poll().await;
    assert_eq!(
        controller.take_trouble(),
        None,
        "one failure is not a streak"
    );
    controller.refresh_from_poll().await;
    assert_eq!(controller.take_trouble(), Some(ConnectionTrouble::Started));
    assert_eq!(controller.take_trouble(), None, "taken once");
    controller.refresh_from_poll().await;
    assert_eq!(controller.take_trouble(), None);
    controller.refresh_from_poll().await;
    assert_eq!(
        controller.take_trouble(),
        Some(ConnectionTrouble::Persistent)
    );
    controller.refresh_from_poll().await;
    assert_eq!(
        controller.take_trouble(),
        None,
        "never again within the streak"
    );

    repo.fail_list(None);
    controller.refresh_from_poll().await;
    assert_eq!(
        controller.take_trouble(),
        Some(ConnectionTrouble::Recovered)
    );
    controller.refresh_from_poll().await;
    assert_eq!(controller.take_trouble(), None);

    repo.fail_list(network("blip"));
    controller.refresh_from_poll().await;
    repo.fail_list(None);
    controller.refresh_from_poll().await;
    assert_eq!(controller.take_trouble(), None);
    assert_eq!(emitted.load(Ordering::SeqCst), 0, "no toast-bound failure");
}

#[tokio::test]
async fn internal_and_auth_failures_never_count_and_internal_still_reaches_the_sink() {
    let repo = ScriptedRepo::new();
    let (controller, emitted) = counting_controller(&repo);
    controller.refresh_background().await;

    repo.fail_list(Some(AppFailure::Internal("boom".to_string())));
    for _ in 0..4 {
        controller.refresh_from_poll().await;
    }
    assert_eq!(
        controller.take_trouble(),
        None,
        "Internal is not connection trouble"
    );
    assert_eq!(
        emitted.load(Ordering::SeqCst),
        4,
        "each still emits, as before"
    );

    repo.fail_list(Some(AppFailure::Auth("expired".to_string())));
    for _ in 0..4 {
        controller.refresh_from_poll().await;
    }
    assert_eq!(
        controller.take_trouble(),
        None,
        "Auth is the renewal's, not the streak's"
    );
    assert_eq!(emitted.load(Ordering::SeqCst), 4, "and raises no toast");

    repo.fail_list(network("down"));
    controller.refresh_from_poll().await;
    repo.fail_list(Some(AppFailure::Internal("boom".to_string())));
    controller.refresh_from_poll().await;
    repo.fail_list(network("down"));
    controller.refresh_from_poll().await;
    assert_eq!(controller.take_trouble(), Some(ConnectionTrouble::Started));
}

fn poll_fast() -> Option<SharedPreferencesRepository> {
    Some(Arc::new(FastPollPreferences))
}

#[test]
fn a_network_streak_reports_trouble_under_the_banner_and_never_tears_the_connection_down() {
    use muxr::features::servers::presentation::controller::ReconnectBanner;

    let _g = serial();
    let _ambient = setup();
    let repo = ScriptedRepo::new();
    let mut h = Harness::mount_with(
        Some(Arc::clone(&repo) as SharedSessionsRepository),
        poll_fast(),
        support::surface(),
    );
    assert!(!expect_keyring().is_unlocked());
    assert!(expect_keyring().token_for("mock.example:7777").is_none());
    expect_connection_controller().connect(mock_target(false));
    h.pump_until("the first load", |_| repo.list_calls() >= 1);
    let toasts = muxr::ui::toasts::app_toasts();
    toasts.clear();
    let connection = expect_connection_controller();
    let dials = connection.dial_generation();
    let rebuilds = trouble_reconnects_for_tests();
    set_banner_connecting_delay_for_tests(50);
    set_banner_timings_for_tests(60, 100);

    repo.fail_list(network("deadline exceeded"));
    let banner = || expect_servers_controller().banner.get_untracked();
    h.pump_until("the trouble's Connecting banner", |_| {
        matches!(banner(), Some(ReconnectBanner::Connecting { .. }))
    });
    assert_eq!(
        banner(),
        Some(ReconnectBanner::Connecting {
            host: "mock.example".to_string()
        })
    );
    assert!(
        repo.list_calls() >= 3,
        "the first load plus two failed ticks"
    );
    assert!(
        trouble_reconnects_for_tests() > rebuilds,
        "the channel rebuild was asked for"
    );
    assert_eq!(connection.dial_generation(), dials, "no teardown, no dial");
    assert!(connection.connected.get_untracked(), "still connected");

    h.pump_until("the persistent trouble's Failed banner", |_| {
        matches!(banner(), Some(ReconnectBanner::Failed { .. }))
    });
    let until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < until {
        pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 1);
        assert!(matches!(banner(), Some(ReconnectBanner::Failed { .. })));
    }
    assert_eq!(connection.dial_generation(), dials, "still no dial");
    assert!(connection.connected.get_untracked());

    repo.fail_list(None);
    h.pump_until("the recovery's Connected flash", |_| {
        banner() == Some(ReconnectBanner::Connected)
    });
    h.pump_until("the banner to clear", |_| banner().is_none());
    assert_eq!(connection.dial_generation(), dials);
    set_banner_connecting_delay_for_tests(BANNER_CONNECTING_DELAY_MS);
    set_banner_timings_for_tests(1_500, 6_000);
    assert!(
        toasts.pending_untracked().is_empty(),
        "no toast: {:?}",
        toasts.pending_untracked()
    );
}

#[test]
fn a_disconnected_screen_polls_nothing_and_toasts_nothing() {
    let _g = serial();
    let _ambient = setup();
    let repo = ScriptedRepo::new();
    let mut h = Harness::mount_with(
        Some(Arc::clone(&repo) as SharedSessionsRepository),
        poll_fast(),
        support::surface(),
    );
    h.pump_until("the first load", |_| repo.list_calls() >= 1);
    let after_first = repo.list_calls();
    repo.fail_list(Some(AppFailure::Network(
        "not connected to a server".to_string(),
    )));
    let toasts = muxr::ui::toasts::app_toasts();
    toasts.clear();
    assert!(!expect_connection_controller().connected.get_untracked());

    let until = Instant::now() + Duration::from_millis(2600);
    while Instant::now() < until {
        pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 1);
    }
    assert_eq!(repo.list_calls(), after_first, "no poll RPC while offline");
    assert!(toasts.pending_untracked().is_empty());
}

/// What a vitals row and its teaser would print.
const VITALS_LABEL: &str = "Server vitals";
const TEASER_TEXT: &str = "server vitals";
const TEASER_VALUE: &str = "pro feature";
const DISMISS_LABEL: &str = "Dismiss";

#[derive(Clone, Copy, Debug)]
enum VitalsLayout {
    Compact,
}

impl VitalsLayout {
    fn size(self) -> Size {
        match self {
            VitalsLayout::Compact => PHONE,
        }
    }
}

macro_rules! vitals_layouts {
    ($name:ident) => {
        mod $name {
            #[test]
            fn compact() {
                super::$name(super::VitalsLayout::Compact);
            }
        }
    };
}

fn give_host_vitals() {
    let connection = expect_connection_controller();
    let mut info = connection
        .server_info
        .get_untracked()
        .expect("a connected server reports its info");
    info.capabilities.insert(CAP_HOST_VITALS.to_string());
    connection.server_info.set(Some(info));
}

fn grant_pro() {
    mock_entitlement()
        .expect("the test seam publishes the scriptable store")
        .set_entitlement(Entitlement::Pro);
    expect_pro_controller().entitlement.set(Entitlement::Pro);
}

/// A connected screen at `layout` with the entitlement resolved, over `teaser` when given.
fn vitals_mount(layout: VitalsLayout, teaser: Option<SharedMonitorTeaserStore>) -> Harness {
    let size = layout.size();
    let metrics = support::metrics_at(size.width, size.height);
    let mut h = support::mount_with_metrics(Some(metrics), || {
        Harness::mount_full(None, None, teaser, size)
    });
    expect_connection_controller().connect(mock_target(false));
    h.frame();
    h.await_sessions();
    let pro = expect_pro_controller();
    h.pump_until("the entitlement", |_| pro.resolved.get_untracked());
    h
}

fn summary_opens() -> usize {
    expect_mock_monitor_repository()
        .vitals_opens()
        .iter()
        .filter(|detail| **detail == VitalsDetail::Summary)
        .count()
}

fn meter_values(h: &Harness) -> Vec<f64> {
    h.root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == frust_core::accesskit::Role::ProgressIndicator)
        .filter_map(|(_, node)| node.numeric_value())
        .collect()
}

fn texts(h: &Harness) -> Vec<String> {
    let mut texts = node_labels(&h.root);
    texts.extend(node_values(&h.root));
    texts
}

fn has_summary() -> bool {
    expect_vitals_summary().summary.get_untracked().is_some()
}

fn live_on(layout: VitalsLayout) -> Harness {
    let mut h = vitals_mount(layout, None);
    grant_pro();
    give_host_vitals();
    h.settle();
    match layout {
        VitalsLayout::Compact => h.pump_until("the seeded summary", |_| has_summary()),
    }
    h
}

fn without_the_capability_there_is_no_row_and_no_monitor_call(layout: VitalsLayout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = vitals_mount(layout, None);
    grant_pro();
    h.settle();

    assert!(!has_label(&h, VITALS_LABEL), "{layout:?}: {:?}", texts(&h));
    assert!(meter_values(&h).is_empty(), "{layout:?}");
    assert!(
        expect_mock_monitor_repository().vitals_opens().is_empty(),
        "{layout:?}: no monitor call"
    );
    assert!(
        !has_value(&h, "zellij 0.44.3"),
        "the phone home has no strip"
    );
}

vitals_layouts!(without_the_capability_there_is_no_row_and_no_monitor_call);

/// The phone home carries no part of the strip, the vitals row or its teaser.
fn assert_no_strip(h: &Harness) {
    let shown = texts(h);
    for gone in [
        "zellij 0.44.3",
        "36ms",
        "insecure",
        "read-only",
        "not connected",
        VITALS_LABEL,
        TEASER_TEXT,
        TEASER_VALUE,
        DISMISS_LABEL,
    ] {
        assert!(!shown.iter().any(|t| t == gone), "{gone}: {shown:?}");
    }
    assert!(meter_values(h).is_empty(), "{shown:?}");
}

fn a_pro_row_shows_the_seeded_vitals_and_holds_one_stream_while_uncovered(layout: VitalsLayout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = live_on(layout);
    let mock = expect_mock_monitor_repository();

    match layout {
        VitalsLayout::Compact => assert_no_strip(&h),
    }
    assert_eq!(summary_opens(), 1, "{layout:?}");
    assert_eq!(mock.open_watches(), 1, "{layout:?}");

    h.tap_label(match layout {
        VitalsLayout::Compact => NEW_SESSION,
    });
    h.settle();
    assert_eq!(
        h.depth(),
        2,
        "{layout:?}: the create dialog covers the screen"
    );
    h.pump_until("the covering push to close the stream", |_| {
        mock.open_watches() == 0
    });
    h.tap(SCRIM_POINT);
    h.flush();
    h.pump_until("the stream back once uncovered", |_| {
        mock.open_watches() == 1
    });
    assert_eq!(summary_opens(), 2, "{layout:?}");

    h.logic = Box::new(|_state: &mut AppState| {
        any(SizedBox::<AppState>(
            Some(f64::INFINITY),
            Some(f64::INFINITY),
        ))
    });
    h.frame();
    h.pump_until("the unmount to close the stream", |_| {
        mock.open_watches() == 0
    });
}

vitals_layouts!(a_pro_row_shows_the_seeded_vitals_and_holds_one_stream_while_uncovered);

fn an_unresolved_entitlement_shows_no_row(layout: VitalsLayout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = vitals_mount(layout, None);
    expect_pro_controller().resolved.set(false);
    give_host_vitals();
    h.settle();
    h.pump_until("a settled frame", |_| true);

    assert!(!has_label(&h, VITALS_LABEL), "{layout:?}: {:?}", texts(&h));
    assert!(!has_value(&h, TEASER_TEXT), "{layout:?}");
    assert!(expect_mock_monitor_repository().vitals_opens().is_empty());
}

vitals_layouts!(an_unresolved_entitlement_shows_no_row);

fn monitoring_turned_off_removes_the_row(layout: VitalsLayout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = live_on(layout);

    expect_mock_monitor_repository().set_disabled(true);
    h.pump_until("the row to go", |h| {
        !has_label(h, VITALS_LABEL) && !has_summary()
    });

    assert!(meter_values(&h).is_empty(), "{layout:?}");
    assert_eq!(expect_mock_monitor_repository().open_watches(), 0);
}

vitals_layouts!(monitoring_turned_off_removes_the_row);

/// What can trouble a phone home: the Monitor tile carries `Health`, the notice slot the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Condition {
    Link,
    Security,
    Access,
    Health,
    Update,
}

/// What the notice slot can report, first over last.
const CONDITIONS: [Condition; 4] = [
    Condition::Link,
    Condition::Security,
    Condition::Access,
    Condition::Update,
];

impl Condition {
    fn title(self) -> &'static str {
        match self {
            Condition::Link => "Couldn't reach mock.example",
            Condition::Security => "Connection is not verified",
            Condition::Access => "View only",
            Condition::Health => "/data is 87% full",
            Condition::Update => "muxrd 9.9.9 is available",
        }
    }

    fn detail(self) -> Option<&'static str> {
        match self {
            Condition::Security => Some("Trust anyway is on for this server"),
            Condition::Access => Some("This token can watch but not type"),
            Condition::Link | Condition::Health | Condition::Update => None,
        }
    }

    fn action(self) -> Option<&'static str> {
        match self {
            Condition::Link => Some("Servers"),
            Condition::Access | Condition::Health => None,
            Condition::Security => Some("Details"),
            Condition::Update => Some("How"),
        }
    }
}

/// Restores the process-wide hooks even when an assertion fails.
struct UpdateRig;

impl Drop for UpdateRig {
    fn drop(&mut self) {
        set_mock_latest_version_for_tests(None);
        set_update_notice_ms_for_tests(UPDATE_NOTICE_DEFAULT_MS);
    }
}

/// A connected phone home on a verified, read-write, current server but for `conditions`.
fn phone_home(size: Size, conditions: &[Condition]) -> (Harness, UpdateRig) {
    let has = |condition| conditions.contains(&condition);
    let rig = UpdateRig;
    set_mock_latest_version_for_tests(has(Condition::Update).then_some("9.9.9"));
    set_update_notice_ms_for_tests(60_000);
    let metrics = support::metrics_at(size.width, size.height);
    let mut h = support::mount_with_metrics(Some(metrics), || Harness::mount_over(None, size));
    let mut target = mock_target(false);
    if !has(Condition::Security) {
        target.trust_mode = TrustMode::System;
    }
    let connection = expect_connection_controller();
    connection.connect(target);
    connection.is_read_only.set(has(Condition::Access));
    h.frame();
    h.await_sessions();
    if has(Condition::Health) {
        let pro = expect_pro_controller();
        h.pump_until("the entitlement", |_| pro.resolved.get_untracked());
        grant_pro();
        give_host_vitals();
        h.settle();
        h.pump_until("the seeded summary", |_| has_summary());
        expect_mock_monitor_repository().push_sample(full_disk_sample());
        h.pump_until("the full disk", |_| {
            let summary = expect_vitals_summary().summary.get_untracked();
            let disk = summary.and_then(|summary| summary.fullest_disk);
            disk.is_some_and(|disk| disk.mount == "/data")
        });
    }
    if has(Condition::Link) {
        expect_servers_controller().report_trouble(true);
    }
    h.settle();
    (h, rig)
}

fn full_disk_sample() -> VitalsSample {
    VitalsSample {
        cpu_percent: 97.0,
        disks: vec![DiskVolume {
            mount: "/data".to_string(),
            total_bytes: 1_000,
            used_bytes: 870,
            ..DiskVolume::default()
        }],
        ..VitalsSample::default()
    }
}

fn status_boxes(h: &Harness) -> Vec<frust_core::accesskit::Rect> {
    let nodes = h.root.semantics().nodes;
    let status = nodes.iter().filter(|(_, n)| n.role() == Role::Status);
    status.filter_map(|(_, n)| n.bounds()).collect()
}

fn notice_titles(h: &Harness) -> Vec<&'static str> {
    let titles = CONDITIONS.map(Condition::title);
    titles.into_iter().filter(|t| has_value(h, t)).collect()
}

fn list_top(h: &Harness) -> f64 {
    let nodes = h.root.semantics().nodes;
    let headings = nodes.iter().filter(|(_, n)| n.role() == Role::Heading);
    headings
        .filter_map(|(_, n)| n.bounds())
        .map(|b| b.y0)
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn the_phone_home_shows_one_notice_the_first_of_any_two_conditions() {
    let _g = serial();
    let _ambient = setup();
    for (rank, first) in CONDITIONS.into_iter().enumerate() {
        for second in &CONDITIONS[rank..] {
            let (h, _rig) = phone_home(PHONE, &[*second, first]);
            let pair = format!("{first:?} with {second:?}: {:?}", texts(&h));
            assert_eq!(notice_titles(&h), [first.title()], "{pair}");
            assert_eq!(status_boxes(&h).len(), 1, "{pair}");
            if let Some(detail) = first.detail() {
                assert!(has_value(&h, detail), "{pair}");
            }
            for other in CONDITIONS {
                let label = other.action();
                let shown = label.is_some_and(|label| has_label(&h, label));
                assert_eq!(shown, label.is_some() && label == first.action(), "{pair}");
            }
            assert_no_strip(&h);
        }
    }
}

#[test]
fn a_healthy_phone_home_shows_no_notice_and_its_list_takes_the_top() {
    let _g = serial();
    let _ambient = setup();
    let (h, _rig) = phone_home(PHONE, &[]);
    assert!(notice_titles(&h).is_empty(), "{:?}", texts(&h));
    assert!(status_boxes(&h).is_empty(), "{:?}", texts(&h));
    assert_no_strip(&h);
    let healthy = list_top(&h);
    let under_tiles = healthy - tiles(&h)[0].1.y1;
    assert!(under_tiles < HOME_ROW_HEIGHT / 2.0, "{under_tiles}");
    drop(h);

    let (h, _rig) = phone_home(PHONE, &[Condition::Access]);
    let notice = status_boxes(&h)[0];
    assert!(notice.y0 < healthy, "the notice leads: {notice:?}");
    assert!(list_top(&h) >= notice.y1, "and the list starts below it");
}

#[test]
fn the_notice_stays_while_the_list_scrolls_under_it() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _rig) = phone_home(Size::new(390.0, 400.0), &[Condition::Access]);
    let (notice, top) = (status_boxes(&h), list_top(&h));

    let from = Point::new(195.0, 300.0);
    let path = [Point::new(195.0, 260.0), Point::new(195.0, 180.0)];
    support::drag(&mut h.root, &mut h.state, from, &path);
    h.frame();

    assert!(list_top(&h) < top, "the list moved from {top}");
    assert_eq!(status_boxes(&h), notice, "the notice did not");
}

#[test]
fn each_notice_action_opens_its_page() {
    let _g = serial();
    let _ambient = setup();
    for (condition, title) in [
        (Condition::Security, BarTitle::ServerLabel),
        (Condition::Update, BarTitle::ServerLabel),
    ] {
        let (mut h, _rig) = phone_home(PHONE, &[condition]);
        h.tap_label(condition.action().expect("an action"));
        h.settle();

        assert_eq!(h.depth(), 2, "{condition:?}: one push");
        let meta = app_nav().bar().meta.expect("a bar-bearing route");
        assert_eq!(meta.title, title, "{condition:?}");
    }
}

/// Taps the Monitor tile and expects one tick and the monitor's own bar.
fn open_from_the_monitor_tile(h: &mut Harness, label: &str) {
    use_recording_feedback_for_tests();
    h.tap_label(label);
    h.settle();
    assert_eq!(recorded_feedback_for_tests().len(), 1, "one tick");
    assert_eq!(h.depth(), 2);
    let meta = app_nav().bar().meta.expect("a bar-bearing route");
    assert_eq!(meta.title, BarTitle::ConnectedHost);
    assert_eq!(
        meta.action,
        Some(BarAction::MonitorMenu),
        "{MONITOR_ROUTE} is up"
    );
}

#[test]
fn the_monitor_tile_shows_a_calm_hosts_figures_and_opens_the_monitor() {
    let _g = serial();
    let _ambient = setup();
    let mut h = live_on(VitalsLayout::Compact);
    expect_mock_monitor_repository().push_sample(VitalsSample {
        cpu_percent: 13.0,
        memory: Memory {
            total: 100,
            used: 61,
            ..Memory::default()
        },
        ..VitalsSample::default()
    });
    let label = "Monitor: cpu 13 percent, memory 61 percent";
    h.pump_until("the calm figures", |h| {
        tile_labels(h).iter().any(|shown| shown == label)
    });
    open_from_the_monitor_tile(&mut h, label);
}

#[test]
fn a_full_disk_alerts_on_the_monitor_tile_and_leaves_the_slot_to_other_notices() {
    let _g = serial();
    let _ambient = setup();
    let label = format!("Monitor: {}", Condition::Health.title());
    for other in CONDITIONS.into_iter().filter(|c| *c != Condition::Link) {
        let (h, _rig) = phone_home(PHONE, &[Condition::Health, other]);
        assert_eq!(notice_titles(&h), [other.title()], "{:?}", texts(&h));
        assert!(tile_labels(&h).contains(&label), "{:?}", texts(&h));
    }

    let (mut h, _rig) = phone_home(PHONE, &[Condition::Health]);
    assert!(status_boxes(&h).is_empty(), "{:?}", texts(&h));
    assert!(!has_value(&h, Condition::Health.title()));
    let tile = tiles(&h).into_iter().find(|(shown, _)| *shown == label);
    let tile = tile.expect("the alerting tile").1;
    let mark = Point::new(tile.x0 + 12.0, tile.y0 + (56.0 - 18.0) / 2.0);
    let dot = (
        Point::new(mark.x + 18.0 + 3.0 - 8.0, mark.y - 3.0),
        Size::new(8.0, 8.0),
    );
    let painted = h.frame().rounded;
    assert!(painted.iter().any(|at| support::same(at, &dot)));
    open_from_the_monitor_tile(&mut h, &label);
}

/// Each painted glyph run's ids and first glyph position.
#[derive(Default)]
struct RunRecorder(Vec<(Vec<u32>, Point)>);

impl PaintScene for RunRecorder {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn fill_rounded_rect(&mut self, _origin: Point, _size: Size, _radius: f64, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, run: GlyphRun) {
        let Some(first) = run.glyphs.first() else {
            return;
        };
        let by = run.transform.translation();
        let at = Point::new(by.x + f64::from(first.x), by.y + f64::from(first.y));
        self.0
            .push((run.glyphs.iter().map(|glyph| glyph.id).collect(), at));
    }
}

#[test]
fn a_long_mount_never_cuts_the_reading_off_the_monitor_tile() {
    const MOUNT: &str = "/System/Volumes/Data";
    let _g = serial();
    let _ambient = setup();
    let (mut h, _rig) = phone_home(PHONE, &[Condition::Health]);
    let mut sample = full_disk_sample();
    sample.disks[0].mount = MOUNT.to_string();
    sample.disks[0].used_bytes = 920;
    expect_mock_monitor_repository().push_sample(sample);
    let label = format!("Monitor: {MOUNT} is 92% full");
    h.pump_until("the long mount", |h| tile_labels(h).contains(&label));
    h.settle();
    let shown = tiles(&h);
    assert_eq!(shown.len(), 2, "{:?}", texts(&h));
    let tile = shown[1].1;
    assert_eq!(tile.height(), 56.0);

    let colors = Palette::from_theme(&active_theme());
    let style = inked(&active_theme().type_scale.label_small, colors.error)
        .with_size(11.0)
        .with_weight(FontWeight::BOLD);
    let reading = h.tcx.layout("92% full", &style, None);
    let width = reading.size().width;
    let ids: Vec<u32> = reading
        .to_scene_runs(Point::ORIGIN)
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.id))
        .collect();
    let mut scene = RunRecorder::default();
    h.root.paint(&mut scene, FrameTime::ZERO);
    let painted = scene.0.iter().find(|(run, _)| *run == ids);
    let at = painted.expect("the whole reading is painted").1;
    assert!(
        at.x >= tile.x0 && at.x + width <= tile.x1,
        "{at:?} {tile:?}"
    );
    assert!(at.y > tile.y0 && at.y < tile.y1, "{at:?} {tile:?}");
}

#[test]
fn a_free_phone_homes_monitor_tile_shows_no_figures_and_leads_to_the_upgrade() {
    let _g = serial();
    let _ambient = setup();
    let mut h = vitals_mount(VitalsLayout::Compact, None);
    give_host_vitals();
    expect_mock_monitor_repository().push_sample(full_disk_sample());
    h.settle();
    h.pump_until("a settled frame", |_| true);

    assert_eq!(notice_titles(&h), [Condition::Security.title()]);
    assert_no_strip(&h);
    assert!(tile_labels(&h).iter().any(|label| label == NO_VITALS));

    h.tap_label(NO_VITALS);
    h.pump_until("the upgrade sheet", |h| {
        texts(h).iter().any(|t| t == "Server monitor")
    });
    assert!(expect_mock_monitor_repository().vitals_opens().is_empty());
}

const OPEN_SESSION: &str = "Open session";
const SHOW_AGENTS: &str = "Show agents";
const AGENTS_LOADING: &str = "loading agents\u{2026}";
const HERDR_ROWS: [&str; 4] = [
    "reviewer, needs you",
    "planner, done",
    "scout, working",
    "notes, idle",
];
const SECOND_TMUX_ID: &str = "tmux:work";

/// The seeded mock with ops (tmux) reporting two agents, one the layout cannot place, and every
/// agents read recorded.
struct DialogRepo {
    inner: MockSessionsRepository,
    second_tmux: bool,
    reads: Mutex<Vec<String>>,
    lists: AtomicU32,
    hold: std::sync::atomic::AtomicBool,
    release: tokio::sync::Notify,
}

impl DialogRepo {
    fn new(second_tmux: bool) -> Arc<Self> {
        let inner = MockSessionsRepository::seeded();
        let pair = Some(summary(0, 0, 1, 1, &["codex", "claude"]));
        inner.seed_agents_for_tests(SEEDED_TMUX_ID, pair);
        Arc::new(Self {
            inner,
            second_tmux,
            reads: Mutex::default(),
            lists: AtomicU32::new(0),
            hold: std::sync::atomic::AtomicBool::new(false),
            release: tokio::sync::Notify::new(),
        })
    }

    fn reads(&self) -> Vec<String> {
        self.reads.lock().expect("reads").clone()
    }

    fn lists(&self) -> u32 {
        self.lists.load(Ordering::SeqCst)
    }
}

fn tmux_agent(pane_id: u32, name: &str, status: AgentStatus, tab: Option<u32>) -> SessionAgent {
    SessionAgent {
        pane_id,
        tab_position: tab,
        space_id: None,
        space_name: None,
        tab_name: "api".to_string(),
        kind: "codex".to_string(),
        name: Some(name.to_string()),
        display_kind: None,
        status,
        title: None,
        summary: Some("running cargo test".to_string()),
        change_seq: u64::from(pane_id),
        state_since_unix_s: None,
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl SessionsRepository for DialogRepo {
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure> {
        self.lists.fetch_add(1, Ordering::SeqCst);
        let mut sessions = self.inner.list_sessions().await?;
        let ops = sessions.iter().find(|s| s.id == SEEDED_TMUX_ID).cloned();
        if let Some(mut work) = ops.filter(|_| self.second_tmux) {
            work.id = SECOND_TMUX_ID.to_string();
            work.name = "work".to_string();
            sessions.push(work);
        }
        Ok(sessions)
    }

    async fn list_agents(&self, session_id: String) -> Result<Vec<SessionAgent>, AppFailure> {
        self.reads.lock().expect("reads").push(session_id.clone());
        if self.hold.load(Ordering::SeqCst) {
            self.release.notified().await;
        }
        if session_id == SEEDED_TMUX_ID {
            return Ok(vec![
                tmux_agent(3, "builder", AgentStatus::Working, Some(1)),
                tmux_agent(5, "watcher", AgentStatus::Idle, None),
            ]);
        }
        self.inner.list_agents(session_id).await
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
}

/// Connected at `size`, for the info sheet to open the agents list from.
fn agents_harness(repo: &Arc<DialogRepo>, fast_poll: bool, size: Size) -> Harness {
    let preferences: Option<SharedPreferencesRepository> =
        fast_poll.then(|| Arc::new(FastPollPreferences) as SharedPreferencesRepository);
    let repository = Some(Arc::clone(repo) as SharedSessionsRepository);
    let metrics = support::metrics_at(size.width, size.height);
    let mut h = support::mount_with_metrics(Some(metrics), || {
        Harness::mount_with(repository, preferences, size)
    });
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    h
}

/// Opens the agents of the row `session` through its info sheet.
fn open_agents(h: &mut Harness, session: &str, first_row: &str) {
    request_agents(h, session);
    h.pump_until("the agent rows", |h| has_label(h, first_row));
}

fn request_agents(h: &mut Harness, session: &str) {
    open_info_sheet(h, session);
    h.tap_label(SHOW_AGENTS);
    h.settle();
}

fn terminal_param(key: &str) -> Option<String> {
    app_nav().param(key)
}

#[test]
fn opening_one_agents_list_after_another_never_shows_the_first_sessions_rows() {
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, false, PHONE);
    open_agents(&mut h, "herdr", HERDR_ROWS[0]);
    h.tap(SCRIM_POINT);
    h.flush();

    request_agents(&mut h, "ops");
    h.pump_until("the tmux rows", |h| {
        assert!(!has_label(h, HERDR_ROWS[0]), "{:?}", node_labels(&h.root));
        has_label(h, "builder, working")
    });
}

#[test]
fn the_count_shows_at_once_and_the_rows_read_as_loading_until_the_first_read_lands() {
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, false, PHONE);
    repo.hold.store(true, Ordering::SeqCst);

    request_agents(&mut h, "herdr");
    h.pump_until("the held read", |_| {
        repo.reads().last().map(String::as_str) == Some(SEEDED_HERDR_ID)
    });
    h.frame();
    assert!(has_value(&h, AGENTS_LOADING), "{:?}", node_values(&h.root));
    assert!(has_value(&h, "4 in herdr"), "the count does not wait");

    repo.hold.store(false, Ordering::SeqCst);
    repo.release.notify_waiters();
    h.pump_until("the rows", |h| has_label(h, HERDR_ROWS[0]));
    assert!(!has_value(&h, AGENTS_LOADING));
}

#[test]
fn a_transient_drop_of_the_agents_summary_keeps_the_list_open_until_they_return() {
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, true, PHONE);
    open_agents(&mut h, "ops", "builder, working");

    repo.inner.seed_agents_for_tests(SEEDED_TMUX_ID, None);
    h.pump_until("the quiet dialog", |h| has_value(h, "no agents right now"));
    assert_eq!(h.depth(), 2, "still the dialog");
    assert!(!has_label(&h, "builder, working"));

    let pair = Some(summary(0, 0, 1, 1, &["codex", "claude"]));
    repo.inner.seed_agents_for_tests(SEEDED_TMUX_ID, pair);
    h.pump_until("the rows back", |h| has_label(h, "builder, working"));
    assert!(!has_value(&h, "no agents right now"));
    assert_eq!(h.depth(), 2);
}

const GROUPS: [&str; 4] = ["NEEDS YOU", "WORKING", "DONE", "IDLE"];

/// The headers and rows on screen, in order; the phone page may have a NEEDS YOU of its own first.
fn listed(h: &Harness, rows: &[&str]) -> Vec<String> {
    let labels = node_labels(&h.root).into_iter();
    labels
        .filter(|l| GROUPS.contains(&l.as_str()) || rows.contains(&l.as_str()))
        .collect()
}

#[test]
fn the_phone_groups_a_sessions_agents_by_state_and_a_row_attaches_at_its_pane() {
    use muxr::routes::{
        TERMINAL_PANE_QUERY_KEY, TERMINAL_SESSION_QUERY_KEY, TERMINAL_TAB_QUERY_KEY,
    };
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, false, PHONE);
    open_agents(&mut h, "herdr", HERDR_ROWS[0]);
    h.settle();
    assert_eq!(h.depth(), 2, "the list replaced the info sheet");
    assert!(shows(&h, "Agents") && has_value(&h, "4 in herdr"));
    assert!(!has_value(&h, "LAYOUT") && !has_label(&h, OPEN_SESSION));
    assert_eq!(
        listed(&h, &HERDR_ROWS)[1..],
        [
            "NEEDS YOU",
            HERDR_ROWS[0],
            "WORKING",
            HERDR_ROWS[2],
            "DONE",
            HERDR_ROWS[1],
            "IDLE",
            HERDR_ROWS[3],
        ]
    );

    h.tap_label(HERDR_ROWS[1]);
    h.flush();
    h.settle();
    assert_eq!(h.depth(), 2, "the terminal took the list's place");
    let param = |key| terminal_param(key);
    assert_eq!(
        param(TERMINAL_SESSION_QUERY_KEY).as_deref(),
        Some(SEEDED_HERDR_ID)
    );
    assert_eq!(param(TERMINAL_TAB_QUERY_KEY).as_deref(), Some("0"));
    assert_eq!(param(TERMINAL_PANE_QUERY_KEY).as_deref(), Some("1"));
}

#[test]
fn the_phones_agents_list_omits_empty_groups_and_an_unplaced_agent_takes_no_tap() {
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, true, PHONE);
    let rows = ["builder, working", "watcher, idle"];
    open_agents(&mut h, "ops", rows[0]);
    h.settle();
    let shown = listed(&h, &rows);
    let own = shown.iter().position(|l| l == "WORKING").unwrap_or(0);
    assert!(own <= 1, "only the home behind may add a header: {shown:?}");
    assert_eq!(shown[own..], ["WORKING", rows[0], "IDLE", rows[1]]);

    h.tap_label(rows[1]);
    h.flush();
    assert_eq!(h.depth(), 2, "still the list");
    assert!(has_label(&h, rows[0]));

    h.tap(SCRIM_POINT);
    h.flush();
    assert_eq!(h.depth(), 1);
    let (reads, lists) = (repo.reads().len(), repo.lists());
    h.pump_until("two polls", |_| repo.lists() >= lists + 2);
    assert!(
        repo.reads()[reads..].iter().all(|id| id == SEEDED_HERDR_ID),
        "a closed list hands the agents target back: {:?}",
        repo.reads()
    );
}

#[test]
fn the_phones_agents_list_closes_when_its_session_leaves() {
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, true, PHONE);
    open_agents(&mut h, "ops", "builder, working");

    let killing = Arc::clone(&repo);
    spawn_local(async move {
        let killed = killing.kill_session(SEEDED_TMUX_ID.to_string()).await;
        killed.expect("the seeded tmux session exists");
    });
    h.pump_until("the list to close", |h| {
        h.depth() == 1 || !has_label(h, "builder, working")
    });
    h.flush();
    assert_eq!(h.depth(), 1);
}

#[test]
fn the_list_of_all_agents_groups_every_live_sessions_and_attaches_in_the_right_one() {
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, false, PHONE);
    let open = all_agents_opener(&h.nav).expect("the page shares its sessions");
    open();
    h.settle();
    let rows = [
        HERDR_ROWS[0],
        HERDR_ROWS[1],
        HERDR_ROWS[2],
        HERDR_ROWS[3],
        "builder, working",
        "watcher, idle",
    ];
    h.pump_until("every session's agents", |h| {
        rows.iter().all(|row| has_label(h, row))
    });
    assert!(
        has_value(&h, "6 on mock.example"),
        "{:?}",
        node_values(&h.root)
    );
    let shown = listed(&h, &rows);
    let mut headers: Vec<&String> = shown
        .iter()
        .filter(|l| GROUPS.contains(&l.as_str()))
        .collect();
    // The home behind the sheet has a NEEDS YOU header of its own, drawn first.
    headers.dedup();
    assert_eq!(headers, ["NEEDS YOU", "WORKING", "DONE", "IDLE"]);
    assert!(position(&shown, "builder, working") < position(&shown, "DONE"));

    h.tap_label("builder, working");
    h.flush();
    h.settle();
    let session = terminal_param(muxr::routes::TERMINAL_SESSION_QUERY_KEY);
    assert_eq!(session.as_deref(), Some(SEEDED_TMUX_ID));
}

fn recency_store() -> SharedRecencyRepository {
    recency_repository().expect("the app provides the recency store")
}

/// The ids stored for `endpoint`, oldest first.
fn opened_ids(endpoint: &str) -> Vec<String> {
    let repository = recency_store();
    block_on_ready(repository.load(endpoint))
        .into_iter()
        .map(|entry| entry.session_id)
        .collect()
}

fn block_on_ready<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime")
        .block_on(future)
}

fn await_opened(h: &mut Harness, wanted: &[&str]) {
    h.pump_until("the open to be stored", |_| {
        opened_ids(MOCK_ENDPOINT) == wanted
    });
}

/// The controller the phone's page holds.
fn page_controller() -> Arc<SessionsController> {
    shell_sessions().expect("the page's sessions").controller
}

/// A controller built afresh over the same store, once its first list and recency have loaded.
fn reloaded_controller(h: &mut Harness) -> Arc<SessionsController> {
    let controller = Arc::new(SessionsController::new(expect_sessions_repository()));
    let first_load = Arc::clone(&controller);
    spawn_local(async move { first_load.refresh_background().await });
    h.pump_until("the reload", |_| controller.loaded.get_untracked());
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 2);
    controller
}

fn recency_ids(controller: &SessionsController) -> Vec<String> {
    let mut ids: Vec<String> = controller.recency.get_untracked().into_keys().collect();
    ids.sort();
    ids
}

#[test]
fn tapping_a_row_records_the_open_and_a_reload_returns_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    assert!(opened_ids(MOCK_ENDPOINT).is_empty());

    h.tap_value("ops");
    h.settle();
    await_opened(&mut h, &[SEEDED_TMUX_ID]);

    let reloaded = reloaded_controller(&mut h);
    assert_eq!(recency_ids(&reloaded), [SEEDED_TMUX_ID]);
    assert!(reloaded.recency.get_untracked()[SEEDED_TMUX_ID] > 0);
}

#[test]
fn a_read_only_tokens_attach_records_the_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    expect_connection_controller().is_read_only.set(true);
    h.frame();

    long_press_sheet(&mut h, SEEDED[0]);
    h.tap_label(ATTACH);
    h.settle();
    await_opened(&mut h, &[SEEDED_DEV_ID]);
}

#[test]
fn attaching_from_an_agent_row_records_the_open() {
    let _g = serial();
    let _ambient = setup();
    let repo = DialogRepo::new(false);
    let mut h = agents_harness(&repo, false, PHONE);
    open_agents(&mut h, "herdr", HERDR_ROWS[1]);

    h.tap_label(HERDR_ROWS[1]);
    h.flush();
    h.settle();
    assert_eq!(h.depth(), 2);
    await_opened(&mut h, &[SEEDED_HERDR_ID]);
}

#[test]
fn attaching_a_tab_from_the_navigator_records_the_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    let controller = page_controller();

    let navigator = NavigatorActions::new(&h.nav, Arc::clone(&controller));
    navigator.attach_tab(&h.state, SEEDED_DEV_ID, 1);
    await_opened(&mut h, &[SEEDED_DEV_ID]);
    assert_eq!(recency_ids(&controller), [SEEDED_DEV_ID]);

    navigator.attach_tab(&h.state, SEEDED_TMUX_ID, 0);
    await_opened(&mut h, &[SEEDED_DEV_ID, SEEDED_TMUX_ID]);
}

#[test]
fn an_offline_snapshot_records_no_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    let controller = page_controller();

    controller.set_offline(true);
    h.tap_value("ops");
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 2);

    assert_eq!(h.depth(), 1);
    assert!(opened_ids(MOCK_ENDPOINT).is_empty());
    assert!(controller.recency.get_untracked().is_empty());
}

#[test]
fn killing_a_session_forgets_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    let store = recency_store();
    block_on_ready(store.touch(MOCK_ENDPOINT, SEEDED_DEV_ID, 1));
    block_on_ready(store.touch(MOCK_ENDPOINT, SEEDED_TMUX_ID, 2));
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();

    kill_through_the_sheet(&mut h, SEEDED[0], true);
    await_opened(&mut h, &[SEEDED_TMUX_ID]);
    assert_eq!(recency_ids(&reloaded_controller(&mut h)), [SEEDED_TMUX_ID]);
}

#[test]
fn a_corrupt_stored_value_loads_as_empty_without_a_toast() {
    let _g = serial();
    let _ambient = setup();
    let toasts = muxr::ui::toasts::app_toasts();
    toasts.clear();
    let mut h = Harness::mount();
    expect_mock_recency_repository().set_raw(
        MOCK_ENDPOINT,
        vec!["junk".to_string(), "when|dev".to_string()],
    );
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();

    let controller = reloaded_controller(&mut h);
    assert!(controller.recency.get_untracked().is_empty());
    assert!(opened_ids(MOCK_ENDPOINT).is_empty());
    assert!(
        toasts.pending_untracked().is_empty(),
        "no toast: {:?}",
        toasts.pending_untracked()
    );
}

#[test]
fn the_store_holds_fifty_opens_per_server_and_keeps_servers_apart() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    let store = recency_store();
    for n in 0..60 {
        block_on_ready(store.touch(MOCK_ENDPOINT, &format!("s{n}"), n));
    }
    block_on_ready(store.touch(OTHER_ENDPOINT, "elsewhere", 1));

    let ids = opened_ids(MOCK_ENDPOINT);
    assert_eq!(ids.len(), 50);
    assert_eq!((ids[0].as_str(), ids[49].as_str()), ("s10", "s59"));
    assert_eq!(opened_ids(OTHER_ENDPOINT), ["elsewhere"]);

    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 2);
    assert_eq!(
        opened_ids(MOCK_ENDPOINT).len(),
        50,
        "a list that names none of them drops none"
    );
    assert_eq!(opened_ids(OTHER_ENDPOINT), ["elsewhere"]);
}

fn seed_two_opens() {
    let store = recency_store();
    block_on_ready(store.touch(MOCK_ENDPOINT, SEEDED_DEV_ID, 1));
    block_on_ready(store.touch(MOCK_ENDPOINT, SEEDED_TMUX_ID, 2));
}

#[test]
fn a_rename_that_changes_the_id_moves_the_open_to_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    seed_two_opens();
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    let controller = page_controller();
    h.pump_until("the opens read back", |_| {
        controller.recency.get_untracked().len() == 2
    });

    let renaming = Arc::clone(&controller);
    spawn_local(async move {
        renaming
            .rename(SEEDED_DEV_ID.to_string(), "dev-2".to_string())
            .await
    });
    await_opened(&mut h, &["zellij:dev-2", SEEDED_TMUX_ID]);
    h.pump_until("the renamed list", |_| {
        controller.session("zellij:dev-2").is_some()
    });
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 2);
    let recency = controller.recency.get_untracked();
    assert_eq!(recency.get("zellij:dev-2"), Some(&1), "{recency:?}");
    assert!(!recency.contains_key(SEEDED_DEV_ID), "{recency:?}");
    assert_eq!(opened_ids(MOCK_ENDPOINT), ["zellij:dev-2", SEEDED_TMUX_ID]);
}

#[test]
fn a_rename_while_the_first_read_is_out_still_ends_on_the_new_id_alone() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    seed_two_opens();
    let release = expect_mock_recency_repository().hold_next_load();
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    let controller = page_controller();
    assert!(controller.recency.get_untracked().is_empty());

    let renaming = Arc::clone(&controller);
    spawn_local(async move {
        renaming
            .rename(SEEDED_DEV_ID.to_string(), "dev-2".to_string())
            .await
    });
    await_opened(&mut h, &["zellij:dev-2", SEEDED_TMUX_ID]);
    release.notify_one();
    h.pump_until("the opens read back", |_| {
        controller.recency.get_untracked().len() == 2
    });
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 2);
    assert_eq!(recency_ids(&controller), [SEEDED_TMUX_ID, "zellij:dev-2"]);
}

/// A list can leave out a whole backend that failed to answer, so absence is not an ending.
#[test]
fn a_session_missing_from_a_later_list_keeps_its_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    seed_two_opens();
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    let controller = page_controller();
    h.pump_until("the opens read back", |_| {
        controller.recency.get_untracked().len() == 2
    });

    let (repository, refreshing) = (expect_sessions_repository(), Arc::clone(&controller));
    spawn_local(async move {
        repository
            .kill_session(SEEDED_DEV_ID.to_string())
            .await
            .expect("another client ends it");
        refreshing.refresh_background().await;
    });
    h.pump_until("the shorter list", |_| {
        controller.session(SEEDED_DEV_ID).is_none()
    });
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 2);
    assert_eq!(recency_ids(&controller), [SEEDED_TMUX_ID, SEEDED_DEV_ID]);
    assert_eq!(opened_ids(MOCK_ENDPOINT), [SEEDED_DEV_ID, SEEDED_TMUX_ID]);
}

#[test]
fn a_hand_over_while_the_first_read_is_out_still_shows_the_stored_opens() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    seed_two_opens();
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    let _never_released = expect_mock_recency_repository().hold_next_load();
    let leaving = Arc::new(SessionsController::new(expect_sessions_repository()));
    let first_load = Arc::clone(&leaving);
    spawn_local(async move { first_load.refresh_background().await });
    while !leaving.loaded.get_untracked() {
        frust_reactive::ReactiveRuntime::get()
            .expect("setup() installs the runtime")
            .pump_local();
    }
    assert!(leaving.recency.get_untracked().is_empty());

    let (sessions, owner) = start_shell_sessions(Some(&leaving));
    h.pump_until("the stored opens", |_| {
        sessions.controller.recency.get_untracked().len() == 2
    });
    assert_eq!(
        sessions.controller.recency.get_untracked()[SEEDED_DEV_ID],
        1
    );
    owner.cleanup();
}

#[test]
fn a_purge_empties_the_store_and_the_page_and_outlasts_a_racing_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount();
    seed_two_opens();
    block_on_ready(recency_store().touch(OTHER_ENDPOINT, "elsewhere", 1));
    expect_connection_controller().connect(mock_target(false));
    h.await_sessions();
    let controller = page_controller();
    h.pump_until("the opens read back", |_| {
        controller.recency.get_untracked().len() == 2
    });

    note_session_opened(MOCK_ENDPOINT, SEEDED_HERDR_ID);
    assert!(
        controller
            .recency
            .get_untracked()
            .contains_key(SEEDED_HERDR_ID)
    );
    forget_server_recency(MOCK_ENDPOINT);
    h.pump_until("the page's opens to go", |_| {
        controller.recency.get_untracked().is_empty()
    });
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 2);
    assert!(opened_ids(MOCK_ENDPOINT).is_empty());
    assert_eq!(opened_ids(OTHER_ENDPOINT), ["elsewhere"]);

    note_session_opened(MOCK_ENDPOINT, SEEDED_DEV_ID);
    clear_recency();
    pump_frames(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, 4);
    assert!(controller.recency.get_untracked().is_empty());
    assert!(opened_ids(MOCK_ENDPOINT).is_empty());
    assert!(opened_ids(OTHER_ENDPOINT).is_empty());
}

const HOME_PHONE: (f64, f64) = (402.0, 874.0);
const HOME_TABLET: (f64, f64) = (1200.0, 900.0);
const SHEET_CLOSE: Duration = Duration::from_millis(600);

/// The home on a phone window with its needs-you sheet up.
fn home_with_the_needs_you_sheet() -> Harness {
    let metrics = support::metrics_at(HOME_PHONE.0, HOME_PHONE.1);
    let mut h = support::mount_with_metrics(Some(metrics), Harness::connected);
    await_needs_you(&mut h);
    h.tap_label(WAITING_ROW);
    h.settle();
    assert!(has_value(&h, SHEET_HINT));
    h
}

fn pump_for(h: &mut Harness, span: Duration) {
    let until = Instant::now() + span;
    h.pump_until("the span to pass", |_| Instant::now() >= until);
    h.flush();
}

/// Swaps the page out from under whatever is open over it.
fn drop_the_page(h: &mut Harness) {
    let nav = h.nav.clone();
    h.logic = Box::new(move |_state: &mut AppState| {
        any(Stack(vec![
            any(SizedBox::<AppState>(
                Some(f64::INFINITY),
                Some(f64::INFINITY),
            )),
            any(navigator(&nav, || {
                any(SizedBox::<AppState>(
                    Some(f64::INFINITY),
                    Some(f64::INFINITY),
                ))
            })),
        ]))
    });
    h.frame();
}

#[test]
fn the_homes_needs_you_sheet_closes_when_the_window_grows_to_a_tablet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = home_with_the_needs_you_sheet();
    assert_eq!(h.depth(), 2);

    support::reprovide_metrics(support::metrics_at(HOME_TABLET.0, HOME_TABLET.1));
    h.settle();
    pump_for(&mut h, SHEET_CLOSE);
    assert_eq!(h.depth(), 1, "labels: {:?}", node_labels(&h.root));
    assert!(!has_value(&h, SHEET_HINT));
}

#[test]
fn a_reply_from_the_homes_sheet_that_lands_after_the_page_left_does_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = home_with_the_needs_you_sheet();
    clear_verb_log_for_tests();
    let release = hold_next_pane_write_for_tests();
    h.tap_label("Send 1");
    h.pump_until("the write", |_| !pane_writes().is_empty());

    drop_the_page(&mut h);
    app_toasts().clear();
    release.send(()).expect("the write is waiting");
    pump_for(&mut h, SHEET_CLOSE);
    assert_eq!(pane_writes().len(), 1);
    assert_eq!(terminal_param("session"), None);
    assert_eq!(app_toasts().pending_untracked(), Vec::<String>::new());
}

#[test]
fn an_open_from_the_homes_sheet_that_lands_after_the_page_left_attaches_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = home_with_the_needs_you_sheet();
    let open = *node_centers_by_label(&h.root, WAITING_ROW)
        .last()
        .expect("the card's Open");

    h.tap(open);
    drop_the_page(&mut h);
    pump_for(&mut h, SHEET_CLOSE);
    assert_eq!(h.depth(), 1);
    assert_eq!(terminal_param("session"), None);
}

#[test]
fn the_working_row_of_the_homes_sheet_after_the_page_left_opens_no_list() {
    let _g = serial();
    let _ambient = setup();
    let mut h = home_with_the_needs_you_sheet();
    let working = node_labels(&h.root)
        .into_iter()
        .find(|label| label.ends_with("working, show all agents"))
        .expect("the working row");

    h.tap_label(&working);
    drop_the_page(&mut h);
    pump_for(&mut h, SHEET_CLOSE);
    assert_eq!(h.depth(), 1, "labels: {:?}", node_labels(&h.root));
}

fn pane_writes() -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|verb| verb.starts_with("write_to_pane"))
        .collect()
}
