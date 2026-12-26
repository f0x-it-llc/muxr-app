//! Headless coverage for the `/settings`, `/settings/tokens` and `/settings/app` screens: a `RenderRoot` over the real page builders, driven through `tests/support`.
//! The screen is the bottom layer of a `Stack` under an empty navigator; dialogs and picker sheets are located by painted geometry.
//! Every frame lays out at [`SURFACE`] (the screen runs past 1000px), hence the local `pump_once`.

use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use clean_signals::Failure;
use frust::{
    AnyView, Component, GetUntracked, NavigatorController, PopResult, Resolution, Set, SizedBox,
    Stack, WindowMetrics, any, navigator, provide_context, spawn_local,
};
use frust_core::accesskit::{Node, Rect, Role, Toggled};
use frust_core::{InputEvent, NamedKey, PointerPhase, RenderRoot, ScrollDelta};
use frust_reactive::ReactiveRuntime;
use frust_shared_preferences::SharedPreferences;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::connect::data::repositories::MockCredentialService;
use muxr::features::connect::data::repositories::mock_saved_servers::MockSavedServersRepository;
use muxr::features::connect::di::{
    KeyringHandle, expect_keyring, expect_saved_servers, mock_credentials,
};
use muxr::features::connect::domain::entities::{
    CredentialStatus, SavedServer, StoreRequest, UnlockRequest, UnlockedCredential,
    UnlockedKeyring, epoch_millis,
};
use muxr::features::connect::domain::keyring::Keyring;
use muxr::features::connect::domain::repositories::CredentialService;
use muxr::features::connect::presentation::pages::ADD_SERVER_HEADING;
use muxr::features::connect::presentation::widgets::getting_started::DOCS_URL;
use muxr::features::connect::presentation::widgets::getting_started::GETTING_STARTED_TITLE;
use muxr::features::pro::data::repositories::MockEntitlementRepository;
use muxr::features::pro::di::{
    SharedEntitlementRepository, expect_pro_controller, mock_entitlement,
};
use muxr::features::pro::domain::entities::{
    Entitlement, ProOffer, PurchaseOutcome, RestoreResult,
};
use muxr::features::pro::domain::repositories::EntitlementRepository;
use muxr::features::pro::presentation::controller::ProController;
use muxr::features::pro::presentation::widgets::upgrade_sheet::ALL_THEMES_COPY;
use muxr::features::pro::presentation::{NOT_NOW_LABEL, NOTHING_TO_RESTORE_TOAST, RESTORE_LABEL};
use muxr::features::settings::data::repositories::mock_auth_tokens_repository::MOCK_MINTED_SECRET_PREFIX;
use muxr::features::settings::data::repositories::{
    MockAuthTokensRepository, MockPreferencesRepository, PrefsRepository,
};
use muxr::features::settings::di::{
    SharedAuthTokensRepository, expect_auth_tokens_repository, expect_preferences_repository,
    expect_theme_selection,
};
use muxr::features::settings::domain::entities::{
    AppearancePrefs, AuthToken, CreateTokenRequest, CursorStyle, DEFAULT_THEME_ID, HintPrefs,
    MintedToken, PollPrefs, Preferences, TokenScope,
};
use muxr::features::settings::domain::repositories::{AuthTokensRepository, PreferencesRepository};
use muxr::features::settings::presentation::app_pages::{app_settings_page, app_settings_page_at};
use muxr::features::settings::presentation::controller::{
    AppSettingsController, EpochFence, SavedServersController, ThemeSelection,
};
use muxr::features::settings::presentation::pages::{settings_page, settings_page_at};
use muxr::features::settings::presentation::scramble::{
    TIMELINE_MS, advance_animation_clock_for_tests, set_animation_clock_for_tests,
};
use muxr::features::settings::presentation::theme_credits_page::{
    community_themes, credit_families, theme_credits_page,
};
use muxr::features::settings::presentation::theme_page::{CHECKING_PRO_TOAST, theme_page};
use muxr::features::settings::presentation::token_pages::{open_new_token, tokens_page};
use muxr::features::settings::presentation::widgets::{
    ABOUT_LINK, BEHAVIOUR_LINK, CREDENTIAL_CHIP, CURRENT_THEME_VALUE, DARK_TAB, DELETE_LABEL,
    FORGET_SERVER_LABEL, LIGHT_TAB, NEW_TOKEN_ACTION, NO_MATCH_LABEL, PLAN_LABEL, PRO_LINK,
    PRO_TAG_LABEL, READ_ONLY_SUB_LINE, SAVED_CREDENTIAL_LABEL, SERVERS_LINK, SHEET_FOOTNOTE,
    SWITCH_LABEL, THEME_CREDITS_LABEL, THEME_LABEL, THIS_DEVICE_TAG, THIS_SERVER_CHIP, TokenMenu,
    set_copy_name_sink_for_tests, token_actions_label,
};
use muxr::features::settings::presentation::widgets::{
    CLOSE_LABEL, CONNECTED_META, HOW_TO_UPDATE_LABEL,
};
use muxr::fonts::catalog::{CatalogStatus, FontState};
use muxr::fonts::source::FontSource;
use muxr::links::set_link_opener_for_tests;
use muxr::routes::{APP_SETTINGS_ROUTE, TOKENS_ROUTE, app_nav, install_app_router};
use muxr::ui::feedback;
use muxr::ui::themes::{MUXR_DARK_ID, MUXR_LIGHT_ID, ThemeMode, all as all_themes};
use muxr::ui::toasts::app_toasts;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    EPSILON, RecScene, added, by_width, center, char_key, frame_sized, ime_bottom_inset, largest,
    named_key, node_center_by_label, node_center_by_role, node_centers_by_label,
    node_centers_by_value, node_labels, node_roles, node_values, pointer, serial, settle_sized,
    setup, smallest, tap,
};

const SURFACE: Size = Size::new(800.0, 1700.0);
/// Tall enough to lay every theme row of either tab inside the viewport.
/// Tall enough to lay the family list and the whole notice inside the viewport.
const CREDITS_SURFACE: Size = Size::new(800.0, 40000.0);
const THEME_SURFACE: Size = Size::new(800.0, 7200.0);

const SCRIM_POINT: Point = Point::new(4.0, 4.0);
const PANEL_PADDING: f64 = 20.0;
const PUMP_DEADLINE: Duration = Duration::from_secs(5);
const SETTINGS_CLAMP_WIDTH: f64 = 640.0;
const MOCK_LATENCY_VALUE: &str = "36ms";
const ROW_PAD_X: f64 = 16.0;
const LOCK_AND_DISCONNECT: &str = "Lock & disconnect";
const ADD_SERVER_ROW: &str = "add server";

const SEEDED_TOKENS: [&str; 2] = ["zelli-mobile-100-71-31-57-mr3g6w5g", "token_2"];
const SERVER_GROUPS: [&str; 3] = ["ACCESS", "THIS SERVER", "APP"];
const SEEDED_COUNT_VALUE: &str = "2 tokens \u{b7} 1 read-only";
const TABLET_TOKENS_TITLE: &str = "AUTH TOKENS \u{b7} 2";
const APP_GROUPS: [&str; 3] = ["TERMINAL", "APPEARANCE", "SIZE AND SPACING"];
const APP_SETTINGS_ROW: &str = "app settings";

const CRED_ENDPOINT: &str = "cred.example:50051";
const CRED_LABEL: &str = "Cred rig";
const CRED_TOKEN: &str = "stored-s3cr3t";
const CRED_TOKEN_NAME: &str = "token_2";

fn mock_target(trust_mode: TrustMode) -> ConnectTarget {
    ConnectTarget {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: zeroize::Zeroizing::new(String::new()),
        remember: false,
        fingerprint: None,
    }
}

fn mock_rig_row() -> SavedServer {
    SavedServer {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::NoVerification,
        label: "Mock rig".to_string(),
        last_used_ms: epoch_millis(),
        read_only: false,
        has_credential: false,
        token_name: None,
        fingerprint: None,
    }
}

fn mount_with_metrics(metrics: Option<WindowMetrics>) -> Harness {
    support::mount_with_metrics(metrics, Harness::mount)
}

fn app_with_metrics(metrics: Option<WindowMetrics>) -> Harness {
    support::mount_with_metrics(metrics, Harness::app)
}

fn bounds_by_label(root: &RenderRoot<AppState, AnyView<AppState>>, label: &str) -> Rect {
    root.semantics()
        .nodes
        .iter()
        .find(|(_, node): &&(_, Node)| node.label() == Some(label))
        .and_then(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("nothing labelled {label:?}"))
}

fn all_bounds_by_label(root: &RenderRoot<AppState, AnyView<AppState>>, label: &str) -> Vec<Rect> {
    root.semantics()
        .nodes
        .iter()
        .filter(|(_, node): &&(_, Node)| node.label() == Some(label))
        .filter_map(|(_, node)| node.bounds())
        .collect()
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

#[derive(Clone, Copy)]
enum Page {
    Server,
    Tokens,
    App,
    ServerSection(&'static str),
    AppSection(&'static str),
    Theme,
    ThemeCredits,
}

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
        Self::mount_seeded(|| {})
    }

    fn mount_seeded(seed: impl FnOnce()) -> Self {
        Self::mount_page(Page::Server, seed)
    }

    /// The device-wide page, left disconnected: it needs no server.
    fn app() -> Self {
        Self::app_seeded(|| {})
    }

    fn app_seeded(seed: impl FnOnce()) -> Self {
        let mut harness = Self::mount_page(Page::App, seed);
        harness.await_preferences();
        harness
    }

    /// The phone's sub page for one app section.
    fn section(key: &'static str) -> Self {
        Self::section_seeded(key, || {})
    }

    fn section_seeded(key: &'static str, seed: impl FnOnce()) -> Self {
        let mut harness = Self::mount_page(Page::AppSection(key), seed);
        harness.await_preferences();
        harness
    }

    fn tap_segment(&mut self, label: &str) {
        let update = self.root.semantics();
        let named = update
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Tab && node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("no segment {label:?}: {:?}", node_labels(&self.root)));
        let tabs: Vec<_> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Tab && node.bounds() == Some(named))
            .collect();
        let at = tabs
            .iter()
            .position(|(_, node)| node.label() == Some(label))
            .expect("the segment is among its siblings");
        let share = (at as f64 * 2.0 + 1.0) / (tabs.len() as f64 * 2.0);
        self.tap(Point::new(
            named.x0 + (named.x1 - named.x0) * share,
            (named.y0 + named.y1) / 2.0,
        ));
        self.settle();
    }

    fn mount_page(page: Page, seed: impl FnOnce()) -> Self {
        let state = MuxrApp.init();
        seed();
        let nav: NavigatorController<AppState> = NavigatorController::new();
        let _router = install_app_router(&nav, &nav, expect_connection_controller());
        let logic_nav = nav.clone();
        let logic: Logic = Box::new(move |_state: &mut AppState| {
            let screen_nav = logic_nav.clone();
            let overlay_nav = logic_nav.clone();
            let screen = match page {
                Page::Server => any(settings_page(screen_nav)),
                Page::Tokens => any(tokens_page(screen_nav)),
                Page::App => any(app_settings_page(screen_nav)),
                Page::ServerSection(key) => any(settings_page_at(screen_nav, Some(key.into()))),
                Page::AppSection(key) => any(app_settings_page_at(screen_nav, Some(key.into()))),
                Page::Theme => any(theme_page(screen_nav)),
                Page::ThemeCredits => any(theme_credits_page()),
            };
            any(Stack(vec![
                screen,
                any(navigator(&overlay_nav, || {
                    any(SizedBox::<AppState>(
                        Some(f64::INFINITY),
                        Some(f64::INFINITY),
                    ))
                })),
            ]))
        });
        let mut harness = Harness {
            nav,
            root: RenderRoot::new(),
            logic,
            state,
            tcx: TextContext::new(),
            surface: match page {
                Page::Theme => THEME_SURFACE,
                Page::ThemeCredits => CREDITS_SURFACE,
                Page::Server
                | Page::Tokens
                | Page::App
                | Page::ServerSection(_)
                | Page::AppSection(_) => SURFACE,
            },
        };
        harness.frame();
        harness
    }

    fn connected_with(trust_mode: TrustMode) -> Self {
        let mut harness = Harness::mount();
        expect_connection_controller().connect(mock_target(trust_mode));
        harness.await_tokens();
        harness
    }

    /// The `/settings/tokens` page over the seeded store, connected to the mock rig.
    fn tokens() -> Self {
        Self::tokens_seeded(|| {})
    }

    fn tokens_seeded(seed: impl FnOnce()) -> Self {
        let mut harness = Self::mount_page(Page::Tokens, seed);
        expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
        harness.await_tokens();
        harness
    }

    fn connected() -> Self {
        Harness::connected_with(TrustMode::NoVerification)
    }

    /// Connected to the mock rig with a saved profile for it, so its forget row renders.
    fn connected_saved() -> Self {
        let mut harness = Harness::mount_seeded(|| {
            expect_saved_servers()
                .save(mock_rig_row())
                .expect("the mock store never fails");
        });
        expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
        harness.await_tokens();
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

    /// Settle, then deliver a pop's result at the first event pass after the pop's rebuild.
    fn flush(&mut self) {
        self.settle();
        self.settle();
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Move, SCRIM_POINT));
    }

    fn pump_once(&mut self) {
        let runtime =
            ReactiveRuntime::get().expect("pump_once: ReactiveRuntime::init must have run");
        runtime.pump_local();
        std::thread::sleep(Duration::from_millis(1));
        self.frame();
    }

    fn pump_until_values(&mut self, what: &str, done: impl Fn(&[String]) -> bool) {
        let deadline = Instant::now() + PUMP_DEADLINE;
        while !done(&node_values(&self.root)) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; on screen: {:?}",
                node_values(&self.root)
            );
            self.pump_once();
        }
    }

    fn pump_until_shown(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PUMP_DEADLINE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; on screen: {:?}",
                node_values(&self.root)
            );
            self.pump_once();
        }
    }

    /// The mock store answers in one poll; a few rounds land the load and the Pro refresh.
    fn await_preferences(&mut self) {
        for _ in 0..3 {
            self.pump_once();
        }
    }

    /// The list itself where one renders, else the server page's count row.
    fn await_tokens(&mut self) {
        self.pump_until_values("the seeded tokens", |values| {
            values.iter().any(|v| v == SEEDED_COUNT_VALUE)
                || SEEDED_TOKENS
                    .iter()
                    .all(|name| values.iter().any(|v| v == name))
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
        let point = node_center_by_label(&self.root, label).unwrap_or_else(|| {
            panic!(
                "nothing labelled {label:?}; labels on screen: {:?}",
                node_labels(&self.root)
            )
        });
        self.tap(point);
    }

    fn center_of(&self, value: &str) -> Point {
        node_centers_by_value(&self.root, value)
            .first()
            .copied()
            .unwrap_or_else(|| {
                panic!(
                    "nothing printing {value:?}; on screen: {:?}",
                    node_values(&self.root)
                )
            })
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.root.event(&mut self.state, &char_key(&c.to_string()));
        }
    }

    fn press(&mut self, key: NamedKey) {
        self.root.event(&mut self.state, &named_key(key));
    }

    fn bell_state(&self) -> Option<Toggled> {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("bell notifications"))
            .and_then(|(_, node)| node.toggled())
    }

    fn touch_state(&self) -> Option<Toggled> {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Touch feedback"))
            .and_then(|(_, node)| node.toggled())
    }

    fn read_only_toggle(&self) -> Option<(Role, Toggled)> {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some("read-only"))
            .map(|(_, node)| {
                (
                    node.role(),
                    node.toggled()
                        .expect("a switch node always carries a toggled state"),
                )
            })
    }

    fn font_progress_bar_visible(&self) -> bool {
        self.root
            .semantics()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::ProgressIndicator)
    }

    fn depth(&self) -> usize {
        self.nav.depth()
    }

    fn push_route_floor(&mut self) -> usize {
        self.nav.push(|| {
            any(SizedBox::<AppState>(
                Some(f64::INFINITY),
                Some(f64::INFINITY),
            ))
        });
        self.settle();
        self.depth()
    }
}

struct Chrome {
    rounded: Vec<(Point, Size)>,
    strokes: Vec<(Point, Size)>,
    paths: Vec<(Point, Size)>,
    runs: usize,
}

impl Chrome {
    fn diff(before: &RecScene, after: &RecScene) -> Self {
        Chrome {
            rounded: added(&before.rounded, &after.rounded),
            strokes: added(&before.strokes, &after.strokes),
            paths: added(&before.paths, &after.paths),
            runs: after.glyph_runs.saturating_sub(before.glyph_runs),
        }
    }

    fn panel(&self) -> (Point, Size) {
        let mut candidates = self.rounded.clone();
        candidates.extend(self.paths.iter().copied());
        largest(&candidates).expect("an overlay always paints its own panel")
    }

    fn vectors(&self) -> Vec<(Point, Size)> {
        let panel = self.panel();
        self.paths
            .iter()
            .copied()
            .filter(|painted| *painted != panel)
            .collect()
    }

    fn content_child(&self) -> (Point, Size) {
        let content_w = self.panel().1.width - 2.0 * PANEL_PADDING;
        by_width(&self.rounded, content_w)
            .unwrap_or_else(|| panic!("no full-width child in {:?}", self.rounded))
    }

    fn selected_pick_row(&self) -> (Point, Size) {
        let (panel_origin, panel_size) = self.panel();
        let mut rows: Vec<(Point, Size)> = self
            .rounded
            .iter()
            .copied()
            .filter(|(origin, size)| {
                (size.width - panel_size.width).abs() < EPSILON && *origin != panel_origin
            })
            .collect();
        rows.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        assert_eq!(
            rows.len(),
            1,
            "exactly one picker row fills, and it is the selected one: {rows:?}"
        );
        rows[0]
    }
}

fn pick(h: &mut Harness, sheet: &Chrome, selected: usize, target: usize) {
    h.tap(pick_row(sheet, selected, target));
    h.flush();
}

fn pick_row(sheet: &Chrome, selected: usize, target: usize) -> Point {
    let (origin, size) = sheet.selected_pick_row();
    let offset = target as f64 - selected as f64;
    Point::new(
        origin.x + size.width / 2.0,
        origin.y + offset * size.height + size.height / 2.0,
    )
}

fn open_dialog_by_label(h: &mut Harness, label: &str) -> Chrome {
    let before = h.frame();
    h.tap_label(label);
    let after = h.settle();
    Chrome::diff(&before, &after)
}

fn open_dialog_by_value(h: &mut Harness, value: &str) -> Chrome {
    let before = h.frame();
    h.tap_value(value);
    let after = h.settle();
    Chrome::diff(&before, &after)
}

fn confirm(h: &mut Harness, dialog: &Chrome) {
    let action = smallest(&dialog.strokes).expect("the danger action strokes its border");
    h.tap(center(action));
    h.flush();
}

fn group_labels_in_order(h: &Harness) -> Vec<String> {
    let known = [
        SERVER_GROUPS.as_slice(),
        APP_GROUPS.as_slice(),
        &["SAVED SERVERS", "TERMINAL APPEARANCE", "SESSION POLL"],
    ]
    .concat();
    node_values(&h.root)
        .into_iter()
        .filter(|value| known.contains(&value.as_str()))
        .collect()
}

#[test]
fn the_server_page_shows_only_its_own_groups_and_the_disconnect_action() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::connected_saved();

    assert_eq!(
        group_labels_in_order(&h),
        ["ACCESS"],
        "{:?}",
        node_values(&h.root)
    );
    let values = node_values(&h.root);
    for label in [
        "Address",
        "Certificate",
        "muxrd",
        "Multiplexers",
        "auth tokens",
        FORGET_SERVER_LABEL,
        APP_SETTINGS_ROW,
    ] {
        assert!(
            values.iter().any(|v| v == label),
            "the {label:?} row renders: {values:?}"
        );
    }
    for gone in ["server url", "tls certificate", "zellij version"] {
        assert!(
            !values.iter().any(|v| v == gone),
            "the connection rows replaced the {gone:?} row: {values:?}"
        );
    }
    for moved in [
        PLAN_LABEL,
        "font family",
        "font size",
        "cursor style",
        "layout refresh",
        "bell notifications",
        "Touch feedback",
    ] {
        assert!(
            !values.iter().any(|v| v == moved),
            "the device-wide {moved:?} row lives on the app page: {values:?}"
        );
    }
    assert!(
        !SEEDED_TOKENS
            .iter()
            .any(|name| values.iter().any(|v| v == name)),
        "the token list lives on its own page: {values:?}"
    );
    assert!(
        values.iter().any(|v| v == "fonts, bell, Muxr Pro, servers"),
        "{values:?}"
    );
    assert!(
        !values
            .iter()
            .any(|v| v.eq_ignore_ascii_case("saved servers") || v == ADD_SERVER_ROW),
        "saved servers live on the app page: {values:?}"
    );
    let labels = node_labels(&h.root);
    assert!(
        labels.iter().any(|l| l == LOCK_AND_DISCONNECT),
        "{labels:?}"
    );
}

#[test]
fn the_server_pages_app_settings_row_pushes_the_app_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    h.tap_value(APP_SETTINGS_ROW);
    h.settle();

    assert_eq!(
        h.nav
            .route_stack()
            .current_route()
            .map(|location| location.path.clone())
            .as_deref(),
        Some(APP_SETTINGS_ROUTE),
        "the row navigates to the app page"
    );
}

#[test]
fn the_app_page_renders_its_preview_three_cards_and_the_section_links_on_a_phone() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::app();

    assert_eq!(
        group_labels_in_order(&h),
        APP_GROUPS,
        "{:?}",
        node_values(&h.root)
    );
    let values = node_values(&h.root);
    let order = [
        "TERMINAL",
        "font family",
        "font size",
        "cursor style",
        "APPEARANCE",
        THEME_LABEL,
        "brightness",
        "SIZE AND SPACING",
        "pane spacing",
        "pane padding",
        BEHAVIOUR_LINK,
        PRO_LINK,
        SERVERS_LINK,
        ABOUT_LINK,
    ];
    let mut from = 0;
    for wanted in order {
        from += values[from..]
            .iter()
            .position(|v| v == wanted)
            .unwrap_or_else(|| panic!("{wanted:?} in order: {values:?}"))
            + 1;
    }
    for absent in [
        "layout refresh",
        "bell notifications",
        "Touch feedback",
        PLAN_LABEL,
        ADD_SERVER_ROW,
        "version",
        APP_SETTINGS_ROW,
    ] {
        assert!(
            !values.iter().any(|v| v == absent),
            "{absent:?} is on a sub page: {values:?}"
        );
    }
}

#[test]
fn each_phone_sub_page_lists_exactly_its_own_rows() {
    let _g = serial();
    let _ambient = setup();
    let cases: [(&str, &[&str], &[&str]); 4] = [
        (
            "behaviour",
            &["layout refresh", "bell notifications", "Touch feedback"],
            &["font family", PLAN_LABEL, ADD_SERVER_ROW, "version"],
        ),
        (
            "pro",
            &[PLAN_LABEL],
            &["font family", "layout refresh", ADD_SERVER_ROW, "version"],
        ),
        (
            "servers",
            &["Home rig", ADD_SERVER_ROW],
            &["font family", "layout refresh", PLAN_LABEL, "version"],
        ),
        (
            "about",
            &["version", "getting started", THEME_CREDITS_LABEL],
            &["font family", "layout refresh", PLAN_LABEL, ADD_SERVER_ROW],
        ),
    ];
    for (key, present, absent) in cases {
        let h = Harness::section(key);
        let values = node_values(&h.root);
        for wanted in present {
            assert!(
                values.iter().any(|v| v == wanted),
                "{key} {wanted}: {values:?}"
            );
        }
        for unwanted in absent {
            assert!(
                !values.iter().any(|v| v == unwanted),
                "{key} {unwanted}: {values:?}"
            );
        }
    }
}

#[test]
fn a_section_link_pushes_its_sub_page() {
    let _g = serial();
    let _ambient = setup();
    for (link, key) in [
        (BEHAVIOUR_LINK, "behaviour"),
        (PRO_LINK, "pro"),
        (SERVERS_LINK, "servers"),
        (ABOUT_LINK, "about"),
    ] {
        let mut h = Harness::app();
        h.tap_value(link);
        h.settle();
        let pushed = h
            .nav
            .route_stack()
            .current_route()
            .cloned()
            .expect("a route is pushed");
        assert_eq!(pushed.path, APP_SETTINGS_ROUTE, "{link}");
        assert_eq!(
            pushed.query.get("section").map(String::as_str),
            Some(key),
            "{link}"
        );
    }
}

/// The plus and minus halves of the stepper announced under `value`'s row.
fn stepper_ends(h: &Harness, nth: usize) -> (Point, Point) {
    let b = h
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::SpinButton)
        .filter_map(|(_, node)| node.bounds())
        .nth(nth)
        .expect("the stepper");
    let middle = (b.y0 + b.y1) / 2.0;
    (
        Point::new(b.x0 + 14.0, middle),
        Point::new(b.x1 - 14.0, middle),
    )
}

fn stored_appearance() -> AppearancePrefs {
    block_on_theme(expect_preferences_repository().load_preferences())
        .expect("the mock store never fails a load")
        .appearance
}

#[test]
fn the_phone_steppers_write_their_preferences_and_hold_at_their_bounds() {
    let _g = serial();
    let _ambient = setup();
    type Read = fn(&AppearancePrefs) -> u32;
    let cases: [(usize, Read, u32, u32, u32); 3] = [
        (0, |prefs| prefs.font_size_px, 1, 10, 24),
        (1, |prefs| prefs.pane_gap_px, 2, 0, 32),
        (2, |prefs| prefs.pane_inset_px, 2, 0, 32),
    ];
    for (nth, read, step, min, max) in cases {
        let mut h = Harness::app();
        for (target, plus) in [(min, false), (max, true)] {
            for _ in 0..40 {
                let before = read(&stored_appearance());
                if before == target {
                    break;
                }
                let ends = stepper_ends(&h, nth);
                h.tap(if plus { ends.1 } else { ends.0 });
                h.settle();
                h.pump_until_shown("the step", |_| read(&stored_appearance()) != before);
                h.pump_once();
                assert_eq!(read(&stored_appearance()).abs_diff(before), step, "{nth}");
            }
            assert_eq!(read(&stored_appearance()), target, "{nth}");
            let ends = stepper_ends(&h, nth);
            h.tap(if plus { ends.1 } else { ends.0 });
            h.settle();
            h.pump_once();
            assert_eq!(read(&stored_appearance()), target, "{nth} holds");
            assert!(
                node_values(&h.root)
                    .iter()
                    .any(|v| v == &format!("{target} px")),
                "{:?}",
                node_values(&h.root)
            );
        }
    }
}

#[test]
fn the_cursor_and_refresh_segments_write_their_preferences() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::app();
    for (segment, style) in [
        ("Bar", CursorStyle::Bar),
        ("Underline", CursorStyle::Underline),
        ("Block", CursorStyle::Block),
    ] {
        h.tap_segment(segment);
        h.pump_until_shown(segment, |_| stored_appearance().cursor_style == style);
    }

    let mut h = Harness::section("behaviour");
    let refresh = || {
        block_on_theme(expect_preferences_repository().load_preferences())
            .expect("the mock store never fails a load")
            .poll
            .layout_refresh_secs
    };
    for secs in [10, 1, 5, 3] {
        h.tap_segment(&format!("{secs}s"));
        h.pump_until_shown("the refresh write", |_| refresh() == secs);
    }
}

#[test]
fn every_control_is_announced_under_its_rows_name() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::app();
    let labels = node_labels(&h.root);
    for wanted in [
        "font size",
        "cursor style",
        "brightness",
        "pane spacing",
        "pane padding",
    ] {
        assert!(labels.iter().any(|l| l == wanted), "{wanted}: {labels:?}");
    }
    let h = Harness::section("behaviour");
    let labels = node_labels(&h.root);
    for wanted in ["layout refresh", "bell notifications", "Touch feedback"] {
        assert!(labels.iter().any(|l| l == wanted), "{wanted}: {labels:?}");
    }
}

#[test]
fn the_brightness_control_switches_a_theme_to_its_counterpart() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::app();
    for (segment, id) in [("Light", MUXR_LIGHT_ID), ("Dark", "muxr-dark")] {
        h.tap_segment(segment);
        h.pump_until_shown(segment, |_| stored_appearance().theme_id == id);
    }
    assert_eq!(h.depth(), 1, "a paired theme switches in place");
}

#[test]
fn the_brightness_control_opens_the_theme_page_where_there_is_no_pair() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::app_seeded(|| {
        let selection = expect_theme_selection();
        let repository = expect_preferences_repository();
        let controller = AppSettingsController::new(repository, selection);
        block_on_theme(controller.set_theme("gruvbox-dark".to_string()));
    });
    h.tap_segment("Light");
    h.settle();
    let pushed = h
        .nav
        .route_stack()
        .current_route()
        .cloned()
        .expect("the theme page is pushed");
    assert_eq!(pushed.path, "/settings/app/theme");
    assert_eq!(
        pushed.query.get("brightness").map(String::as_str),
        Some(LIGHT_TAB)
    );
    assert_eq!(stored_appearance().theme_id, "gruvbox-dark");
}
#[test]
fn the_app_page_mounts_and_works_with_no_server_connected() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::app();
    assert!(!expect_connection_controller().connected.get_untracked());

    h.tap_segment("Bar");
    h.pump_until_shown("the cursor write", |_| {
        stored_appearance().cursor_style == CursorStyle::Bar
    });
    assert!(
        !expect_connection_controller().connected.get_untracked(),
        "…and nothing dialed a server"
    );
}
#[test]
fn the_version_row_shows_the_package_version() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::section("about");

    let values = node_values(&h.root);
    let at = values
        .iter()
        .position(|v| v == "version")
        .unwrap_or_else(|| panic!("the version row renders: {values:?}"));
    assert_eq!(values[at + 1], env!("CARGO_PKG_VERSION"), "{values:?}");
}

#[test]
fn the_getting_started_row_opens_the_connect_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("about");

    h.tap_value("getting started");
    h.settle();

    assert_eq!(h.depth(), 2, "the dialog is pushed as its own page");
    let shown = [node_values(&h.root), node_labels(&h.root)].concat();
    assert!(
        shown.iter().any(|v| v == GETTING_STARTED_TITLE),
        "{shown:?}"
    );
}

#[test]
fn a_tablet_with_the_workbench_off_lists_the_seven_sections_beside_one_detail() {
    let _g = serial();
    let _ambient = setup();
    let mut h = app_with_metrics(Some(support::metrics_at(1024.0, 720.0)));
    h.frame();

    let labels = node_labels(&h.root);
    for title in [
        "terminal",
        "appearance",
        "size and spacing",
        "behaviour",
        "muxr pro",
        "saved servers",
        "about",
    ] {
        assert!(labels.iter().any(|l| l == title), "{title}: {labels:?}");
    }
    assert!(
        !labels.iter().any(|l| l == "connection"),
        "no server group off the workbench: {labels:?}"
    );
    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == "font family"), "{values:?}");
    assert!(!values.iter().any(|v| v == "version"), "{values:?}");
}
fn value_after(values: &[String], needle: &str) -> String {
    let at = values
        .iter()
        .position(|v| v == needle)
        .unwrap_or_else(|| panic!("{needle:?} renders: {values:?}"));
    values[at + 1].clone()
}

#[test]
fn the_connection_rows_print_the_live_servers_facts() {
    let _g = serial();
    let _ambient = setup();
    muxr::connection::set_mock_latest_version_for_tests(None);
    let h = Harness::connected();

    let values = node_values(&h.root);
    let status = format!("connected \u{b7} {MOCK_LATENCY_VALUE}");
    assert!(values.contains(&status), "{values:?}");
    assert_eq!(value_after(&values, "Address"), "mock.example:7777");
    assert_eq!(value_after(&values, "Certificate"), "insecure (plaintext)");
    assert_eq!(
        value_after(&values, "muxrd"),
        muxr::connection::MOCK_MUXRD_VERSION
    );
    assert_eq!(value_after(&values, "Multiplexers"), "zellij");
    assert!(
        !values.iter().any(|v| v.contains("available")),
        "a current server announces nothing: {values:?}"
    );
}

struct ResetLatest;

impl Drop for ResetLatest {
    fn drop(&mut self) {
        muxr::connection::set_mock_latest_version_for_tests(None);
    }
}

fn outdated() -> ResetLatest {
    muxr::connection::set_mock_latest_version_for_tests(Some("9.9.9"));
    ResetLatest
}

fn update_value() -> String {
    format!(
        "{} \u{b7} 9.9.9 available",
        muxr::connection::MOCK_MUXRD_VERSION
    )
}

#[test]
fn the_daemon_row_names_the_newer_release_the_server_reports() {
    let _g = serial();
    let _ambient = setup();
    let _reset = outdated();
    let h = Harness::connected();

    let values = node_values(&h.root);
    assert_eq!(value_after(&values, "muxrd"), update_value());
}

#[test]
fn a_current_server_has_no_update_sheet_to_open() {
    let _g = serial();
    let _ambient = setup();
    muxr::connection::set_mock_latest_version_for_tests(None);
    let mut h = Harness::connected();

    h.tap_value("muxrd");
    h.settle();
    assert_eq!(h.depth(), 1, "the row is inert");
}

fn record_links() -> Arc<Mutex<Vec<String>>> {
    let opened = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&opened);
    set_link_opener_for_tests(move |url| sink.lock().expect("unpoisoned").push(url.to_string()));
    opened
}

#[test]
fn the_update_row_opens_a_sheet_on_a_phone_and_a_dialog_on_a_tablet() {
    let _g = serial();
    let _ambient = setup();
    let _reset = outdated();
    let opened = record_links();
    let body = format!(
        "mock.example runs {}. Updating happens on the server, not from this device.",
        muxr::connection::MOCK_MUXRD_VERSION
    );

    for metrics in [
        Some(support::metrics_at(400.0, 800.0)),
        Some(support::metrics_at(1024.0, 720.0)),
    ] {
        let mut h = connected_with_metrics(metrics);
        h.frame();
        h.tap_value("muxrd");
        h.settle();
        assert_eq!(h.depth(), 2, "the sheet is its own page");
        let values = node_values(&h.root);
        assert!(
            values.iter().any(|v| v == "muxrd 9.9.9 is available"),
            "{values:?}"
        );
        assert!(values.contains(&body), "{values:?}");

        opened.lock().expect("unpoisoned").clear();
        h.tap_label(HOW_TO_UPDATE_LABEL);
        h.settle();
        assert_eq!(
            *opened.lock().expect("unpoisoned"),
            [DOCS_URL.to_string()],
            "the documentation link"
        );

        h.tap_label(CLOSE_LABEL);
        h.flush();
        assert_eq!(h.depth(), 1, "closed");
    }
}

#[test]
fn the_multiplexers_row_pushes_its_sub_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    h.tap_value("Multiplexers");
    h.settle();

    let pushed = h
        .nav
        .route_stack()
        .current_route()
        .cloned()
        .expect("a route is pushed");
    assert_eq!(pushed.path, "/settings");
    assert_eq!(
        pushed.query.get("section").map(String::as_str),
        Some("multiplexers")
    );
}

#[test]
fn the_multiplexers_page_lists_each_backend_with_its_version_and_session_count() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount_page(Page::ServerSection("multiplexers"), || {});
    expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
    h.pump_until_values("the session count", |values| {
        values.iter().any(|v| v == "2 sessions")
    });

    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == "MULTIPLEXERS"), "{values:?}");
    assert_eq!(value_after(&values, "zellij"), "2 sessions");
    assert!(values.iter().any(|v| v == "0.44.3"), "{values:?}");
    for absent in ["herdr", "tmux", "rex", "Address", "auth tokens"] {
        assert!(!values.iter().any(|v| v == absent), "{absent}: {values:?}");
    }
}

#[test]
fn disconnected_rows_say_not_connected() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::mount();

    let values = node_values(&h.root);
    for row in ["Address", "Certificate", "muxrd", "Multiplexers"] {
        assert_eq!(value_after(&values, row), "not connected", "{row}");
    }
    assert!(
        values.iter().filter(|v| *v == "not connected").count() >= 5,
        "the status line and each row say so: {values:?}"
    );
    for absent in [FORGET_SERVER_LABEL, SAVED_CREDENTIAL_LABEL] {
        assert!(
            !values.iter().any(|v| v == absent),
            "{absent:?} needs a server: {values:?}"
        );
    }
    assert!(
        node_labels(&h.root)
            .iter()
            .any(|l| l == LOCK_AND_DISCONNECT),
        "the page still renders its action"
    );
}

#[test]
fn the_certificate_row_names_each_posture() {
    let _g = serial();
    let _ambient = setup();

    let insecure = Harness::connected_with(TrustMode::NoVerification);
    let values = node_values(&insecure.root);
    assert_eq!(
        value_after(&values, "Certificate"),
        "insecure (plaintext)",
        "the unverified posture is named by its consequence: {values:?}"
    );
    drop(insecure);

    let validated = Harness::connected_with(TrustMode::System);
    let values = node_values(&validated.root);
    assert_eq!(
        value_after(&values, "Certificate"),
        "public CA",
        "{values:?}"
    );
    assert!(
        !values.iter().any(|v| v == "insecure (plaintext)"),
        "…and never as the insecure one: {values:?}"
    );
}

#[test]
fn the_address_and_certificate_rows_are_informational() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    app_toasts().clear();

    for row in ["Address", "Certificate"] {
        h.tap_value(row);
        h.frame();
        let pending = app_toasts().pending_untracked();
        assert!(
            pending.is_empty(),
            "{row:?} is inert, no toast: {pending:?}"
        );
        assert_eq!(h.depth(), 1, "…and it pushed nothing");
    }
}

#[test]
fn the_tokens_row_counts_the_tokens_and_the_read_only_ones() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::connected();

    let values = node_values(&h.root);
    assert_eq!(
        value_after(&values, "auth tokens"),
        SEEDED_COUNT_VALUE,
        "{values:?}"
    );
    assert!(
        !values.iter().any(|v| v == SEEDED_TOKENS[0]),
        "no list renders below the row: {values:?}"
    );
}

#[test]
fn the_tokens_row_recounts_when_its_page_is_returned_to() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    let repository = expect_auth_tokens_repository();

    let revoked = run_to_end(&mut h, async move {
        repository
            .revoke_token(SEEDED_TOKENS[0].to_string())
            .await
            .is_ok()
    });
    assert!(revoked, "the mock revoked the token behind the page's back");
    h.push_route_floor();
    h.nav.pop();
    h.settle();
    h.pump_until_values("the count to drop to one", |values| {
        values.iter().any(|v| v == "1 token \u{b7} 1 read-only")
    });
}

#[test]
fn the_tokens_row_pushes_the_tokens_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();

    h.tap_value("auth tokens");
    h.settle();
    assert_eq!(current_path(&h).as_deref(), Some(TOKENS_ROUTE));
}

/// The server page over the seeded store plus the credential row, connected to that server.
fn server_page_on_cred(has_credential: bool) -> (Harness, Arc<RecordingRevoke>) {
    let recording = Rc::new(std::cell::RefCell::new(None));
    let slot = Rc::clone(&recording);
    let mut harness = Harness::mount_seeded(move || {
        *slot.borrow_mut() = Some(provide_recording_revoke());
        expect_saved_servers()
            .save(credential_row(has_credential))
            .expect("the mock store never fails");
        if has_credential {
            mock_credentials()
                .expect("tests/support opted this process into the mock")
                .seed(CRED_ENDPOINT, CRED_TOKEN);
        }
    });
    expect_connection_controller().connect(connected_to_cred());
    harness.await_tokens();
    await_label(
        &mut harness,
        if has_credential {
            SAVED_CREDENTIAL_LABEL
        } else {
            FORGET_SERVER_LABEL
        },
    );
    let recording = recording.borrow_mut().take().expect("the seed ran");
    (harness, recording)
}

#[test]
fn the_saved_credential_row_shows_only_for_a_server_with_a_credential() {
    let _g = serial();
    let _ambient = setup();

    let (with, _recording) = server_page_on_cred(true);
    let values = node_values(&with.root);
    assert_eq!(
        value_after(&values, SAVED_CREDENTIAL_LABEL),
        "on this device",
        "{values:?}"
    );
    assert!(node_labels(&with.root).iter().any(|l| l == DELETE_LABEL));
    drop(with);

    let (without, _recording) = server_page_on_cred(false);
    let values = node_values(&without.root);
    assert!(
        !values.iter().any(|v| v == SAVED_CREDENTIAL_LABEL),
        "{values:?}"
    );
    assert!(!node_labels(&without.root).iter().any(|l| l == DELETE_LABEL));
}

#[test]
fn deleting_the_connected_servers_credential_confirms_then_revokes_its_token() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, recording) = server_page_on_cred(true);
    let credentials = mock_credentials().expect("the mock service is published");

    open_dialog_by_label(&mut h, DELETE_LABEL);
    assert_eq!(h.depth(), 2, "the confirmation is its own page");
    assert!(
        dialog_says(&h, "its token revoked on the server"),
        "the connected server's copy promises the revoke: {:?}",
        node_values(&h.root)
    );
    h.tap(SCRIM_POINT);
    h.flush();
    assert_eq!(h.depth(), 1, "dismissed");
    assert!(recording.revoked().is_empty(), "{:?}", recording.revoked());
    assert_eq!(
        credentials.stored(CRED_ENDPOINT).as_deref(),
        Some(CRED_TOKEN)
    );

    let dialog = open_dialog_by_label(&mut h, DELETE_LABEL);
    confirm(&mut h, &dialog);
    h.pump_until_shown("the credential row to go", |h| {
        !node_values(&h.root)
            .iter()
            .any(|v| v == SAVED_CREDENTIAL_LABEL)
    });
    assert_eq!(recording.revoked(), vec![CRED_TOKEN_NAME.to_string()]);
    assert_eq!(credentials.stored(CRED_ENDPOINT), None);
    assert!(
        saved_endpoints().contains(&CRED_ENDPOINT.to_string()),
        "the saved server itself is kept"
    );
}

#[test]
fn forgetting_the_connected_server_confirms_then_removes_its_profile() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, recording) = server_page_on_cred(true);
    let credentials = mock_credentials().expect("the mock service is published");

    open_dialog_by_value(&mut h, FORGET_SERVER_LABEL);
    assert_eq!(h.depth(), 2, "the confirmation is its own page");
    assert!(
        dialog_says(&h, "along with its saved credential"),
        "{:?}",
        node_values(&h.root)
    );
    h.tap(SCRIM_POINT);
    h.flush();
    assert!(
        saved_endpoints().contains(&CRED_ENDPOINT.to_string()),
        "a dismissed confirmation forgets nothing"
    );

    let dialog = open_dialog_by_value(&mut h, FORGET_SERVER_LABEL);
    confirm(&mut h, &dialog);
    pump_until(&mut h, "the profile to go", || {
        !saved_endpoints().contains(&CRED_ENDPOINT.to_string())
    });
    assert_eq!(credentials.stored(CRED_ENDPOINT), None);
    assert_eq!(recording.revoked(), vec![CRED_TOKEN_NAME.to_string()]);
}

fn shows_forget(h: &Harness) -> bool {
    node_values(&h.root)
        .iter()
        .any(|v| v == FORGET_SERVER_LABEL)
}

#[test]
fn the_forget_row_shows_only_while_the_connected_server_has_a_saved_profile() {
    let _g = serial();
    let _ambient = setup();
    let unsaved = Harness::connected();
    assert!(
        !shows_forget(&unsaved),
        "no profile, nothing to forget: {:?}",
        node_values(&unsaved.root)
    );
    drop(unsaved);

    let (mut h, _recording) = server_page_on_cred(false);
    assert!(shows_forget(&h), "{:?}", node_values(&h.root));
    let dialog = open_dialog_by_value(&mut h, FORGET_SERVER_LABEL);
    confirm(&mut h, &dialog);
    h.pump_until_shown("the forget row to go with the profile", |h| {
        !shows_forget(h)
    });
    assert!(
        expect_connection_controller().connected.get_untracked(),
        "the connection outlives its forgotten profile"
    );
}

#[test]
fn the_tablet_this_server_card_carries_the_forget_row_only_for_a_saved_server() {
    let _g = serial();
    let _ambient = setup();
    let full = || Some(support::metrics_at(1024.0, 720.0));
    let mut unsaved = connected_with_metrics(full());
    unsaved.frame();
    let values = node_values(&unsaved.root);
    assert!(values.iter().any(|v| v == "THIS SERVER"), "{values:?}");
    assert!(!shows_forget(&unsaved), "{values:?}");
    drop(unsaved);

    let mut saved = support::mount_with_metrics(full(), Harness::connected_saved);
    saved.frame();
    assert!(shows_forget(&saved), "{:?}", node_values(&saved.root));
}

#[test]
fn a_reconnect_while_the_delete_confirm_is_open_sends_no_revoke() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, recording) = server_page_on_cred(true);
    let credentials = mock_credentials().expect("the mock service is published");
    let connection = expect_connection_controller();
    let dialog = open_dialog_by_label(&mut h, DELETE_LABEL);
    assert!(dialog_says(&h, "its token revoked on the server"));

    let epoch = connection.connection_epoch.get_untracked();
    connection.switch_to(connected_to_cred(), |_| {});
    pump_until(&mut h, "the reconnect to land", || {
        connection.connected.get_untracked() && connection.connection_epoch.get_untracked() > epoch
    });
    assert_eq!(connected_endpoint().as_deref(), Some(CRED_ENDPOINT));
    confirm(&mut h, &dialog);
    h.pump_until_shown("the credential row to go", |h| {
        !node_values(&h.root)
            .iter()
            .any(|v| v == SAVED_CREDENTIAL_LABEL)
    });

    assert_eq!(
        credentials.stored(CRED_ENDPOINT),
        None,
        "the delete still ran"
    );
    assert!(
        recording.revoked().is_empty(),
        "the revoke belonged to the connection the dialog was opened under: {:?}",
        recording.revoked()
    );
}

#[test]
fn the_phone_server_page_fits_one_viewport_and_ends_at_the_app_row() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _recording) = server_page_on_cred(true);

    let phone = Size::new(402.0, 874.0);
    for _ in 0..2 {
        settle_sized(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, phone);
    }
    let last = node_centers_by_value(&h.root, "fonts, bell, Muxr Pro, servers");
    assert!(
        last.first().is_some_and(|p| p.y < phone.height),
        "the app row is on screen: {last:?}"
    );
    let values = node_values(&h.root);
    assert!(
        !values.iter().any(|v| v.starts_with("AUTH TOKENS")),
        "no token group follows it: {values:?}"
    );
}

fn open_row_menu(h: &mut Harness, name: &str) {
    h.tap_label(&token_actions_label(name));
    h.settle();
    assert_eq!(h.depth(), 2, "the row menu is its own page");
}

/// What the choice opened, by painted geometry.
fn choose(h: &mut Harness, entry: TokenMenu) -> Chrome {
    let before = h.frame();
    h.nav.pop_with_result(PopResult::of(entry.index()));
    h.flush();
    let after = h.settle();
    Chrome::diff(&before, &after)
}

fn open_revoke(h: &mut Harness, name: &str) -> Chrome {
    open_row_menu(h, name);
    choose(h, TokenMenu::Revoke)
}

fn actions_buttons(h: &Harness, name: &str) -> usize {
    node_centers_by_label(&h.root, &token_actions_label(name)).len()
}

#[test]
fn the_token_page_is_the_redesigns_two_tokens_verbatim() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::tokens();

    let values = node_values(&h.root);
    for name in SEEDED_TOKENS {
        assert!(values.iter().any(|v| v == name), "{name:?}: {values:?}");
        assert_eq!(actions_buttons(&h, name), 1, "one ⋯ per row");
    }
    for meta in ["created 2026-07-02", "created 2026-07-10"] {
        assert!(values.iter().any(|v| v == meta), "{meta:?}: {values:?}");
    }
    assert!(
        values.iter().any(|v| v == "read-write") && values.iter().any(|v| v == "read-only"),
        "both scope chips render: {values:?}"
    );
    let labels = node_labels(&h.root);
    assert!(
        !labels.iter().any(|l| l == "revoke"),
        "no inline revoke button: {labels:?}"
    );
    assert!(
        h.center_of(SEEDED_TOKENS[0]).y < h.center_of(SEEDED_TOKENS[1]).y,
        "in the server's order"
    );
}

#[test]
fn revoking_a_token_confirms_first_then_removes_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    let clock = AnimationClock::pinned();

    open_revoke(&mut h, SEEDED_TOKENS[0]);
    assert_eq!(h.depth(), 2, "the confirmation is its own page");
    h.tap(SCRIM_POINT);
    h.flush();
    for _ in 0..4 {
        h.pump_once();
    }
    assert_eq!(h.depth(), 1, "the scrim tap closed it");
    assert!(
        node_values(&h.root).iter().any(|v| v == SEEDED_TOKENS[0]),
        "…and nothing was revoked"
    );

    let dialog = open_revoke(&mut h, SEEDED_TOKENS[0]);
    confirm(&mut h, &dialog);
    clock.advance(TIMELINE_MS + 1.0);
    h.pump_until_values("the revoked row to disappear", |values| {
        !values.iter().any(|v| v == "created 2026-07-02")
    });
    assert_eq!(h.depth(), 1);
    let values = node_values(&h.root);
    assert!(
        values.iter().any(|v| v == SEEDED_TOKENS[1]),
        "…and only the one token went: {values:?}"
    );
    assert!(
        scrambled_variant(&values, SEEDED_TOKENS[0]).is_none(),
        "no trace of the collapsed row is left: {values:?}"
    );
}

/// The revoke timeline runs off a wall clock; pinning it through a test seam makes "three scramble
/// frames in" exact. Restores the wall clock on drop.
struct AnimationClock;

impl AnimationClock {
    fn pinned() -> Self {
        set_animation_clock_for_tests(Some(0.0));
        AnimationClock
    }

    fn advance(&self, ms: f64) {
        advance_animation_clock_for_tests(ms);
    }
}

impl Drop for AnimationClock {
    fn drop(&mut self) {
        set_animation_clock_for_tests(None);
    }
}

fn scrambled_variant(values: &[String], name: &str) -> Option<String> {
    values
        .iter()
        .find(|value| {
            value.chars().count() == name.chars().count()
                && !value.chars().any(char::is_whitespace)
                && value.as_str() != name
        })
        .cloned()
}

struct RefusingRevoke {
    inner: MockAuthTokensRepository,
}

impl RefusingRevoke {
    fn seeded() -> Self {
        Self {
            inner: MockAuthTokensRepository::seeded(),
        }
    }
}

#[clean_signals::async_trait]
impl AuthTokensRepository for RefusingRevoke {
    async fn list_tokens(&self) -> Result<Vec<AuthToken>, AppFailure> {
        self.inner.list_tokens().await
    }

    async fn create_token(&self, request: CreateTokenRequest) -> Result<MintedToken, AppFailure> {
        self.inner.create_token(request).await
    }

    async fn revoke_token(&self, name: String) -> Result<(), AppFailure> {
        Err(AppFailure::Internal(format!("refused revoking {name}")))
    }
}

fn mount_with_reduced_motion() -> Harness {
    let mut theme = frust_glyph::baseline();
    theme.motion.reduce_motion = true;
    provide_context(theme);
    Harness::tokens()
}

fn pump_until(h: &mut Harness, what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + PUMP_DEADLINE;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        h.pump_once();
    }
}

fn revoke_landed(name: &str) -> bool {
    app_toasts()
        .pending_untracked()
        .contains(&format!("Revoked {name}"))
}

#[test]
fn a_confirmed_revoke_scrambles_the_row_in_place_before_it_collapses() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    let clock = AnimationClock::pinned();

    let second_row = h.center_of(SEEDED_TOKENS[1]).y;
    let dialog = open_revoke(&mut h, SEEDED_TOKENS[0]);
    confirm(&mut h, &dialog);

    // Three of the scramble's fourteen frames in.
    clock.advance(120.0);
    h.frame();

    let values = node_values(&h.root);
    assert!(
        !values.iter().any(|v| v == SEEDED_TOKENS[0]),
        "the name is glitching, not itself: {values:?}"
    );
    let glitched = scrambled_variant(&values, SEEDED_TOKENS[0])
        .unwrap_or_else(|| panic!("no scrambled name on screen: {values:?}"));
    assert!(
        values.iter().any(|v| v == "created 2026-07-02"),
        "…and the whole row is still on screen: {values:?}"
    );
    assert!(
        h.center_of(&glitched).y < h.center_of(SEEDED_TOKENS[1]).y,
        "the scrambling row is still the first of the two"
    );
    assert!(
        (h.center_of(SEEDED_TOKENS[1]).y - second_row).abs() < EPSILON,
        "…and nothing under it moved: the collapse has not started yet"
    );
}

#[test]
fn the_scrambling_row_outlives_the_refresh_that_removes_its_token() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();
    let clock = AnimationClock::pinned();

    let second_row = h.center_of(SEEDED_TOKENS[1]).y;
    let dialog = open_revoke(&mut h, SEEDED_TOKENS[0]);
    confirm(&mut h, &dialog);

    // Hold the timeline early while the RPC and its refresh land.
    clock.advance(200.0);
    pump_until(&mut h, "the revoke to land", || {
        revoke_landed(SEEDED_TOKENS[0])
    });

    let values = node_values(&h.root);
    let glitched = scrambled_variant(&values, SEEDED_TOKENS[0]).unwrap_or_else(|| {
        panic!("the row stopped rendering when its token left the list: {values:?}")
    });
    assert!(
        values.iter().any(|v| v == "created 2026-07-02"),
        "…the whole snapshot keeps rendering: {values:?}"
    );
    assert!(
        h.center_of(&glitched).y < h.center_of(SEEDED_TOKENS[1]).y,
        "at the index it is vanishing from, above the token that stayed"
    );
    assert!(
        (h.center_of(SEEDED_TOKENS[1]).y - second_row).abs() < EPSILON,
        "…and the row under it never jumped up into the gap"
    );

    clock.advance(TIMELINE_MS);
    h.pump_once();
    let values = node_values(&h.root);
    assert!(
        scrambled_variant(&values, SEEDED_TOKENS[0]).is_none(),
        "{values:?}"
    );
    assert!(
        !values.iter().any(|v| v == "created 2026-07-02"),
        "{values:?}"
    );
    assert!(
        values.iter().any(|v| v == SEEDED_TOKENS[1]),
        "…and only that row went: {values:?}"
    );
    assert_eq!(
        actions_buttons(&h, SEEDED_TOKENS[0]),
        0,
        "the collapsed row's own button went with it"
    );
}

#[test]
fn a_refused_revoke_restores_the_row_and_raises_the_failure_toast() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens_seeded(|| {
        let refusing: SharedAuthTokensRepository = Arc::new(RefusingRevoke::seeded());
        provide_context(refusing);
    });
    app_toasts().clear();
    let clock = AnimationClock::pinned();

    let dialog = open_revoke(&mut h, SEEDED_TOKENS[0]);
    confirm(&mut h, &dialog);
    pump_until(&mut h, "the refusal to surface", || {
        !app_toasts().pending_untracked().is_empty()
    });

    let toasted = app_toasts().pending_untracked();
    assert!(
        !toasted.iter().any(|m| m.starts_with("Revoked")),
        "a refused revoke confirms nothing: {toasted:?}"
    );
    assert!(
        toasted.iter().any(|m| m.contains("Something went wrong")),
        "…the screen's own failure bridge speaks instead: {toasted:?}"
    );

    clock.advance(TIMELINE_MS + 1.0);
    h.pump_once();
    h.pump_once();
    let values = node_values(&h.root);
    assert!(
        values.iter().any(|v| v == SEEDED_TOKENS[0]),
        "the refused row is back: {values:?}"
    );
    assert!(
        values.iter().any(|v| v == "created 2026-07-02"),
        "…all of it: {values:?}"
    );
    assert_eq!(
        actions_buttons(&h, SEEDED_TOKENS[0]),
        1,
        "…with its ⋯ on it again"
    );
}

#[test]
fn reduced_motion_revokes_instantly_with_no_scramble_frames() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mount_with_reduced_motion();
    app_toasts().clear();
    let _clock = AnimationClock::pinned();

    let dialog = open_revoke(&mut h, SEEDED_TOKENS[0]);
    confirm(&mut h, &dialog);

    let deadline = Instant::now() + PUMP_DEADLINE;
    while !revoke_landed(SEEDED_TOKENS[0]) {
        let values = node_values(&h.root);
        assert!(
            scrambled_variant(&values, SEEDED_TOKENS[0]).is_none(),
            "reduced motion drew a scramble frame: {values:?}"
        );
        assert!(
            !values.iter().any(|v| v == SEEDED_TOKENS[0]),
            "…and the row went at once: {values:?}"
        );
        assert!(Instant::now() < deadline, "the revoke never landed");
        h.pump_once();
    }

    h.pump_once();
    h.pump_once();
    let values = node_values(&h.root);
    assert!(
        !values.iter().any(|v| v == "created 2026-07-02"),
        "{values:?}"
    );
    assert_eq!(
        actions_buttons(&h, SEEDED_TOKENS[0]),
        0,
        "the timeline was dropped, not left collapsed at zero height"
    );
}

/// The bar's `+`, as the shell's press reaches it.
fn open_create_dialog(h: &mut Harness) -> Chrome {
    let before = h.frame();
    open_new_token(&mut h.state);
    let after = h.settle();
    Chrome::diff(&before, &after)
}

fn mint_token(h: &mut Harness, name: &str, read_only: bool) {
    let dialog = open_create_dialog(h);
    assert_eq!(h.depth(), 2, "the dialog is pushed as its own page");
    h.tap(center(dialog.content_child()));
    h.type_text(name);
    h.frame();
    if read_only {
        h.tap_label("read-only");
        h.tap_label("Save");
    } else {
        h.press(NamedKey::Enter);
    }
    h.flush();
}

fn await_secret_reveal(h: &mut Harness, minted_name: &str) {
    h.pump_until_values("the minted token", |values| {
        values.iter().any(|v| v == minted_name)
    });
    h.settle();
    assert_eq!(
        h.depth(),
        2,
        "a landed mint opens the one-time secret reveal over the (already-popped) dialog"
    );
}

fn dismiss_secret_reveal(h: &mut Harness) {
    h.tap_label("Done");
    h.flush();
    assert_eq!(h.depth(), 1, "dismissing the reveal closes it, and only it");
}

#[test]
fn the_bars_plus_mints_a_token_then_reveals_and_reloads() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();

    mint_token(&mut h, "laptop", false);
    await_secret_reveal(&mut h, "laptop");

    let secret = format!("{MOCK_MINTED_SECRET_PREFIX}laptop");
    let values = node_values(&h.root);
    assert!(
        values.contains(&secret),
        "the reveal prints the one-time secret: {values:?}"
    );

    dismiss_secret_reveal(&mut h);

    let values = node_values(&h.root);
    assert!(
        !values.iter().any(|v| v.contains(MOCK_MINTED_SECRET_PREFIX)),
        "the secret is gone for good once dismissed: {values:?}"
    );
    for name in SEEDED_TOKENS {
        assert!(values.iter().any(|v| v == name), "{name:?}: {values:?}");
    }
    assert!(
        values.iter().any(|v| v == "created 2026-07-31"),
        "the minted token is dated today (mock): {values:?}"
    );
    assert_eq!(
        values.iter().filter(|v| *v == "read-write").count(),
        2,
        "a minted token is read-write by default: {values:?}"
    );
    let pending = app_toasts().pending_untracked();
    assert!(
        pending.iter().any(|m| m == "Created laptop"),
        "…and the mint is confirmed: {pending:?}"
    );
}

#[test]
fn a_mint_that_lands_before_the_create_sheet_has_left_still_reveals_its_secret() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();

    let form = open_create_dialog(&mut h);
    h.tap(center(form.content_child()));
    h.type_text("laptop");
    h.frame();
    h.press(NamedKey::Enter);

    // Every frame until the flush is at time zero, so an exit animation cannot finish here.
    let secret = format!("{MOCK_MINTED_SECRET_PREFIX}laptop");
    h.pump_until_values("the secret", |values| values.contains(&secret));
    assert_eq!(
        h.depth(),
        2,
        "the create sheet is gone by the time the reveal is up"
    );
    h.flush();

    assert_eq!(h.depth(), 2, "only the reveal is over the page");
    let values = node_values(&h.root);
    assert!(values.contains(&secret), "{values:?}");

    dismiss_secret_reveal(&mut h);
    filter_tokens(&mut h, "laptop");
    assert_eq!(
        filter_value(&h).as_deref(),
        Some("laptop"),
        "no stranded page swallows the page's input"
    );
}

#[test]
fn a_mint_that_lands_after_a_server_switch_reveals_no_secret() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();

    mint_token(&mut h, "laptop", false);
    expect_connection_controller().switch_to(connected_to_cred(), |_| {});
    let deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < deadline {
        h.pump_once();
    }
    h.settle();

    assert_eq!(h.depth(), 1, "no secret reveal opened");
    let values = node_values(&h.root);
    assert!(
        !values.iter().any(|v| v.contains(MOCK_MINTED_SECRET_PREFIX)),
        "{values:?}"
    );
    let pending = app_toasts().pending_untracked();
    assert!(
        !pending.iter().any(|m| m == "Created laptop"),
        "{pending:?}"
    );
}

#[test]
fn the_read_only_toggle_mints_a_read_only_token_that_reloads_into_the_list() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();

    mint_token(&mut h, "phone", true);
    await_secret_reveal(&mut h, "phone");
    dismiss_secret_reveal(&mut h);

    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == "phone"), "{values:?}");
    assert_eq!(
        values.iter().filter(|v| *v == "read-only").count(),
        2,
        "the toggle's scope survives the reload: {values:?}"
    );
}

#[test]
fn the_read_only_toggle_is_a_real_switch_role_whose_own_tap_flips_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();

    open_create_dialog(&mut h);
    assert_eq!(h.depth(), 2, "the dialog is pushed as its own page");

    let (role, state) = h
        .read_only_toggle()
        .expect("the dialog's toggle contributes a Switch node");
    assert_eq!(
        role,
        Role::Switch,
        "the create dialog's toggle is the real themed switch, not hand-drawn art"
    );
    assert_eq!(state, Toggled::False, "unchecked by default");

    h.tap_label("read-only");
    h.frame();
    let (_, state) = h
        .read_only_toggle()
        .expect("the dialog's toggle still contributes a Switch node");
    assert_eq!(state, Toggled::True, "the tap landed on the switch itself");
}

#[test]
fn a_rejected_mint_never_claims_to_have_created_anything() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();

    mint_token(&mut h, SEEDED_TOKENS[1], false);
    let deadline = Instant::now() + PUMP_DEADLINE;
    while app_toasts().pending_untracked().is_empty() {
        assert!(
            Instant::now() < deadline,
            "the rejected mint surfaced nothing at all"
        );
        h.pump_once();
    }

    let pending = app_toasts().pending_untracked();
    assert!(
        !pending.iter().any(|m| m.starts_with("Created")),
        "a rejected mint raises no confirmation: {pending:?}"
    );
    assert_eq!(h.depth(), 1, "a rejected mint opens no secret reveal");
    let values = node_values(&h.root);
    assert_eq!(
        values.iter().filter(|v| *v == "created 2026-07-31").count(),
        0,
        "nothing was minted: {values:?}"
    );
}

#[test]
fn a_read_only_connected_session_disables_minting_and_revoking_but_not_copying() {
    // The mock connect flow always logs in read-write, so this flips the read-only signal directly.
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    expect_connection_controller().is_read_only.set(true);
    h.frame();
    app_toasts().clear();

    open_new_token(&mut h.state);
    h.settle();
    assert_eq!(h.depth(), 1, "a read-only session opens no create dialog");
    let toasted = app_toasts().pending_untracked();
    assert!(
        toasted.iter().any(|m| m.contains("Read-only session")),
        "…and says why: {toasted:?}"
    );

    app_toasts().clear();
    open_revoke(&mut h, SEEDED_TOKENS[1]);
    assert_eq!(
        h.depth(),
        1,
        "a read-only session opens no revoke confirmation"
    );
    let toasted = app_toasts().pending_untracked();
    assert!(
        toasted.iter().any(|m| m.contains("Read-only session")),
        "…and says why: {toasted:?}"
    );

    let copied = record_copies();
    open_row_menu(&mut h, SEEDED_TOKENS[1]);
    choose(&mut h, TokenMenu::CopyName);
    assert_eq!(copied.borrow().as_slice(), [SEEDED_TOKENS[1]]);
    set_copy_name_sink_for_tests(None);

    let values = node_values(&h.root);
    for name in SEEDED_TOKENS {
        assert!(values.iter().any(|v| v == name), "{name:?}: {values:?}");
    }
}

#[test]
fn new_token_dialog_actions_clear_the_keyboard_on_a_short_display() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();

    open_create_dialog(&mut h);
    assert_eq!(h.depth(), 2, "the dialog is pushed as its own page");

    // An iPhone-SE-class display with a keyboard up.
    let se = Size::new(320.0, 568.0);
    let ime_bottom = 216.0;
    let free_bottom = se.height - ime_bottom;

    frame_sized(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, se);
    let baseline_save = bounds_by_label(&h.root, "Save");
    assert!(
        baseline_save.y1 > free_bottom,
        "sanity: full-window centering overlaps where the keyboard would sit \
         at this size: {baseline_save:?} vs free_bottom={free_bottom}"
    );

    // Publish the keyboard inset, as the shell's IME listener does.
    h.root.set_insets(ime_bottom_inset(ime_bottom));
    frame_sized(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, se);

    let save = bounds_by_label(&h.root, "Save");
    let cancel = bounds_by_label(&h.root, "Cancel");
    for (label, bounds) in [("Save", save), ("Cancel", cancel)] {
        assert!(
            bounds.y0 >= 0.0 && bounds.y1 <= free_bottom,
            "{label} sits fully inside the keyboard-free area (0..{free_bottom}): {bounds:?}"
        );
    }
}

#[test]
fn a_dead_space_down_blurs_the_focused_name_field_without_closing_the_dialog() {
    let _g = serial();
    let _ambient = setup();
    let mut h = tablet_tokens();

    let dialog = open_create_dialog(&mut h);
    assert_eq!(h.depth(), 2, "the dialog is pushed as its own page");

    h.tap(center(dialog.content_child()));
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

    h.tap(center(dialog.content_child()));
    assert!(
        h.root.ime_state().is_some(),
        "a second tap on the field re-engages it"
    );
}

/// The tokens page in a tablet window, with the workbench preview off.
fn tablet_tokens() -> Harness {
    support::mount_with_metrics(Some(support::metrics_at(1024.0, 720.0)), Harness::tokens)
}

#[test]
fn the_new_token_form_is_a_sheet_on_a_phone_and_a_dialog_on_a_tablet() {
    let _g = serial();
    let _ambient = setup();
    for tablet in [false, true] {
        let mut h = if tablet {
            tablet_tokens()
        } else {
            Harness::tokens()
        };
        let form = open_create_dialog(&mut h);
        assert_eq!(h.depth(), 2);
        let width = form.panel().1.width;
        assert_eq!(
            (width - h.surface.width).abs() < EPSILON,
            !tablet,
            "tablet={tablet}: a sheet spans the window, a dialog does not: {width}"
        );
        let values = node_values(&h.root);
        for line in ["New token", "NAME", "read-only", READ_ONLY_SUB_LINE] {
            assert!(values.iter().any(|v| v == line), "{line:?}: {values:?}");
        }
        h.tap_label("Cancel");
        h.flush();
        assert_eq!(h.depth(), 1, "tablet={tablet}: Cancel closes the form");
        assert!(
            !node_values(&h.root)
                .iter()
                .any(|v| v.contains(MOCK_MINTED_SECRET_PREFIX))
        );
    }
}

#[test]
fn the_revealed_secret_copies_from_its_button() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();
    let copied = record_copies();

    mint_token(&mut h, "laptop", true);
    await_secret_reveal(&mut h, "laptop");
    h.tap_label("Copy secret");
    set_copy_name_sink_for_tests(None);

    assert_eq!(
        copied.borrow().as_slice(),
        [format!("{MOCK_MINTED_SECRET_PREFIX}laptop")]
    );
    assert!(
        app_toasts()
            .pending_untracked()
            .iter()
            .any(|toast| toast == "Copied to clipboard")
    );
    dismiss_secret_reveal(&mut h);
}

#[test]
fn an_empty_token_list_says_so() {
    let _g = serial();
    let _ambient = setup();
    let shared: SharedAuthTokensRepository = ScriptedTokens::named("none", 0);
    let mut h = Harness::mount_page(Page::Tokens, move || provide_context(shared));
    expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
    h.pump_until_values("the empty list", |values| {
        values.iter().any(|v| v == "no tokens")
    });
}

fn record_copies() -> Rc<std::cell::RefCell<Vec<String>>> {
    let copied = Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = Rc::clone(&copied);
    set_copy_name_sink_for_tests(Some(Rc::new(move |name: &str| {
        sink.borrow_mut().push(name.to_string())
    })));
    copied
}

fn filter_tokens(h: &mut Harness, query: &str) {
    let field = node_center_by_role(&h.root, Role::TextInput).expect("the filter field");
    h.tap(field);
    h.type_text(query);
    h.frame();
    h.frame();
}

fn filter_value(h: &Harness) -> Option<String> {
    h.root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::TextInput)
        .and_then(|(_, node)| node.value().map(str::to_string))
}

fn segment_labels(h: &Harness) -> Vec<String> {
    h.root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Tab)
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect()
}

fn selected_segment(h: &Harness) -> Option<String> {
    h.root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Tab && node.is_selected() == Some(true))
        .and_then(|(_, node)| node.label().map(str::to_string))
}

/// Every segment node carries the whole control's bounds, so this walks the control's width
/// until the one named `prefix` reads selected.
fn select_segment(h: &mut Harness, prefix: &str) {
    let bar = h
        .root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::TabList)
        .and_then(|(_, node)| node.bounds())
        .expect("the segmented control");
    let y = (bar.y0 + bar.y1) / 2.0;
    let mut x = bar.x0 + 2.0;
    while x < bar.x1 {
        if selected_segment(h).is_some_and(|label| label.starts_with(prefix)) {
            return;
        }
        h.tap(Point::new(x, y));
        h.frame();
        x += 6.0;
    }
    assert!(
        selected_segment(h).is_some_and(|label| label.starts_with(prefix)),
        "no segment named {prefix:?}: {:?}",
        segment_labels(h)
    );
}

#[test]
fn the_filter_matches_a_case_insensitive_substring_and_counts_what_it_shows() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();

    filter_tokens(&mut h, "TOKEN");
    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == SEEDED_TOKENS[1]), "{values:?}");
    assert!(!values.iter().any(|v| v == SEEDED_TOKENS[0]), "{values:?}");
    assert!(values.iter().any(|v| v == "1 of 2 tokens"), "{values:?}");

    filter_tokens(&mut h, "zz");
    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == NO_MATCH_LABEL), "{values:?}");
    assert!(
        !values
            .iter()
            .any(|v| v.ends_with(" tokens") && v.contains(" of ")),
        "no count under an empty result: {values:?}"
    );
}

#[test]
fn each_segment_narrows_by_scope_and_combines_with_the_filter() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    assert_eq!(segment_labels(&h), ["All 2", "Read-write 1", "Read-only 1"]);
    assert_eq!(selected_segment(&h).as_deref(), Some("All 2"));
    assert!(
        !node_values(&h.root).iter().any(|v| v.contains(" of ")),
        "no count with nothing narrowed"
    );

    select_segment(&mut h, "Read-only");
    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == SEEDED_TOKENS[1]), "{values:?}");
    assert!(!values.iter().any(|v| v == SEEDED_TOKENS[0]), "{values:?}");
    assert!(values.iter().any(|v| v == "1 of 2 tokens"), "{values:?}");

    select_segment(&mut h, "Read-write");
    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == SEEDED_TOKENS[0]), "{values:?}");
    assert!(!values.iter().any(|v| v == SEEDED_TOKENS[1]), "{values:?}");

    filter_tokens(&mut h, "token");
    let values = node_values(&h.root);
    assert!(
        values.iter().any(|v| v == NO_MATCH_LABEL),
        "read-write and \"token\" match nothing: {values:?}"
    );
    assert_eq!(
        segment_labels(&h),
        ["All 2", "Read-write 1", "Read-only 1"],
        "the counts stay the server's"
    );

    select_segment(&mut h, "All");
    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == SEEDED_TOKENS[1]), "{values:?}");
}

#[test]
fn copy_name_writes_the_rows_name_to_the_clipboard() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::tokens();
    app_toasts().clear();
    let copied = record_copies();

    open_row_menu(&mut h, SEEDED_TOKENS[0]);
    choose(&mut h, TokenMenu::CopyName);
    set_copy_name_sink_for_tests(None);

    assert_eq!(copied.borrow().as_slice(), [SEEDED_TOKENS[0]]);
    assert_eq!(h.depth(), 1, "copying opens nothing");
    let toasted = app_toasts().pending_untracked();
    assert!(
        toasted.iter().any(|m| m == "Copied to clipboard"),
        "{toasted:?}"
    );
}

#[test]
fn the_row_menus_revoke_targets_its_own_row() {
    let _g = serial();
    let _ambient = setup();
    let recording = Rc::new(std::cell::RefCell::new(None));
    let slot = Rc::clone(&recording);
    let mut h = Harness::tokens_seeded(move || {
        *slot.borrow_mut() = Some(provide_recording_revoke());
    });
    let recording = recording.borrow_mut().take().expect("the seed ran");
    let _clock = AnimationClock::pinned();

    let dialog = open_revoke(&mut h, SEEDED_TOKENS[1]);
    assert!(
        dialog_says(&h, "disconnected immediately"),
        "the existing confirm: {:?}",
        node_values(&h.root)
    );
    confirm(&mut h, &dialog);
    pump_until(&mut h, "the revoke to land", || {
        !recording.revoked().is_empty()
    });
    assert_eq!(recording.revoked(), [SEEDED_TOKENS[1]]);
}

/// The pinned row needs the saved credential's token name for the connected endpoint.
fn tokens_on_cred(token_name: Option<&str>) -> Harness {
    let token_name = token_name.map(str::to_string);
    let mut harness = Harness::mount_page(Page::Tokens, move || {
        let mut row = credential_row(true);
        row.token_name = token_name;
        expect_saved_servers()
            .save(row)
            .expect("the mock store never fails");
    });
    expect_connection_controller().connect(connected_to_cred());
    harness.await_tokens();
    harness
}

#[test]
fn the_token_this_device_signed_in_with_is_pinned_first_and_marked() {
    let _g = serial();
    let _ambient = setup();
    let mut h = tokens_on_cred(Some(SEEDED_TOKENS[1]));
    h.pump_until_shown("the pinned row", |h| tag_count(h) == 1);

    assert!(
        h.center_of(SEEDED_TOKENS[1]).y < h.center_of(SEEDED_TOKENS[0]).y,
        "pinned above the server's first token"
    );
    let tag = bounds_by_label(&h.root, THIS_DEVICE_TAG);
    let pinned = h.center_of(SEEDED_TOKENS[1]);
    assert!(
        tag.y0 < pinned.y && pinned.y < tag.y1,
        "the tag sits on the pinned row's name line: {tag:?} vs {pinned:?}"
    );
    let values = node_values(&h.root);
    assert!(
        values.iter().any(|v| v == "created 2026-07-02")
            && values.iter().any(|v| v == "created 2026-07-10"),
        "both rows keep a plain meta line: {values:?}"
    );
    assert_eq!(tag_count(&h), 1);
}

#[test]
fn an_unknown_or_unmatched_credential_name_pins_and_marks_nothing() {
    let _g = serial();
    let _ambient = setup();
    for name in [None, Some("gone")] {
        let mut h = tokens_on_cred(name);
        for _ in 0..3 {
            h.pump_once();
        }
        assert_eq!(tag_count(&h), 0, "{name:?}: {:?}", node_labels(&h.root));
        assert!(
            h.center_of(SEEDED_TOKENS[0]).y < h.center_of(SEEDED_TOKENS[1]).y,
            "{name:?}: the server's order"
        );
    }
}

/// The `this device` tags on screen.
fn tag_count(h: &Harness) -> usize {
    node_labels(&h.root)
        .iter()
        .filter(|label| *label == THIS_DEVICE_TAG)
        .count()
}

/// A token store with a fixed list, recording its revokes.
struct ScriptedTokens {
    tokens: Mutex<Vec<AuthToken>>,
    revoked: Mutex<Vec<String>>,
}

impl ScriptedTokens {
    fn named(prefix: &str, count: usize) -> Arc<Self> {
        Arc::new(Self {
            tokens: Mutex::new(
                (0..count)
                    .map(|i| AuthToken {
                        name: format!("{prefix}-{i:02}"),
                        scope: if i % 3 == 2 {
                            TokenScope::ReadOnly
                        } else {
                            TokenScope::ReadWrite
                        },
                        created: "2026-11-02".to_string(),
                    })
                    .collect(),
            ),
            revoked: Mutex::new(Vec::new()),
        })
    }

    fn revoked(&self) -> Vec<String> {
        self.revoked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[clean_signals::async_trait]
impl AuthTokensRepository for ScriptedTokens {
    async fn list_tokens(&self) -> Result<Vec<AuthToken>, AppFailure> {
        Ok(self
            .tokens
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone())
    }

    async fn create_token(&self, request: CreateTokenRequest) -> Result<MintedToken, AppFailure> {
        Err(AppFailure::Internal(format!(
            "not scripted: {}",
            request.name
        )))
    }

    async fn revoke_token(&self, name: String) -> Result<(), AppFailure> {
        self.revoked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(name.clone());
        self.tokens
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|token| token.name != name);
        Ok(())
    }
}

/// Answers for whichever server is live, as the real repository does over its connection.
struct PerServerTokens {
    servers: [Arc<ScriptedTokens>; 2],
    second: AtomicBool,
}

impl PerServerTokens {
    fn live(&self) -> &ScriptedTokens {
        &self.servers[usize::from(self.second.load(Ordering::SeqCst))]
    }
}

#[clean_signals::async_trait]
impl AuthTokensRepository for PerServerTokens {
    async fn list_tokens(&self) -> Result<Vec<AuthToken>, AppFailure> {
        self.live().list_tokens().await
    }

    async fn create_token(&self, request: CreateTokenRequest) -> Result<MintedToken, AppFailure> {
        self.live().create_token(request).await
    }

    async fn revoke_token(&self, name: String) -> Result<(), AppFailure> {
        self.live().revoke_token(name).await
    }
}

#[test]
fn a_server_switch_reloads_the_list_clears_the_filter_and_revokes_on_the_new_server() {
    let _g = serial();
    let _ambient = setup();
    let first = ScriptedTokens::named("alpha", 3);
    let second = ScriptedTokens::named("beta", 2);
    let repository = Arc::new(PerServerTokens {
        servers: [Arc::clone(&first), Arc::clone(&second)],
        second: AtomicBool::new(false),
    });
    let shared: SharedAuthTokensRepository = repository.clone();
    let mut h = Harness::mount_page(Page::Tokens, move || provide_context(shared));
    expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
    h.pump_until_values("the first server's tokens", |values| {
        values.iter().any(|v| v == "alpha-00")
    });
    filter_tokens(&mut h, "alpha");
    assert_eq!(filter_value(&h).as_deref(), Some("alpha"));

    repository.second.store(true, Ordering::SeqCst);
    expect_connection_controller().switch_to(connected_to_cred(), |_| {});
    h.frame();
    let values = node_values(&h.root);
    assert!(
        !values.iter().any(|v| v.starts_with("alpha-")),
        "the previous server's tokens leave with it: {values:?}"
    );
    h.pump_until_values("the new server's tokens", |values| {
        values.iter().any(|v| v == "beta-00") && values.iter().any(|v| v == "beta-01")
    });
    assert_eq!(filter_value(&h).as_deref(), Some(""), "the filter cleared");
    assert_eq!(segment_labels(&h), ["All 2", "Read-write 2", "Read-only 0"]);

    let _clock = AnimationClock::pinned();
    let dialog = open_revoke(&mut h, "beta-01");
    confirm(&mut h, &dialog);
    pump_until(&mut h, "the revoke to land", || {
        !second.revoked().is_empty()
    });
    assert_eq!(second.revoked(), ["beta-01"]);
    assert!(first.revoked().is_empty(), "the old server is never asked");
}

#[test]
fn forty_tokens_scroll_beneath_a_filter_that_stays_in_reach() {
    let _g = serial();
    let _ambient = setup();
    let shared: SharedAuthTokensRepository = ScriptedTokens::named("fleet", 40);
    let mut h = Harness::mount_page(Page::Tokens, move || provide_context(shared));
    expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
    h.pump_until_values("the fleet", |values| values.iter().any(|v| v == "fleet-00"));

    let phone = Size::new(402.0, 874.0);
    let settle_phone =
        |h: &mut Harness| settle_sized(&mut h.root, &mut h.logic, &mut h.state, &mut h.tcx, phone);
    settle_phone(&mut h);
    assert_eq!(
        segment_labels(&h),
        ["All 40", "Read-write 27", "Read-only 13"]
    );
    let field = node_center_by_role(&h.root, Role::TextInput).expect("the filter field");
    let last = h.center_of("fleet-39");
    assert!(
        last.y > phone.height,
        "the list overflows the phone: {last:?}"
    );

    let list = h.center_of("fleet-03");
    for _ in 0..60 {
        h.root.event(
            &mut h.state,
            &InputEvent::Scroll {
                position: list,
                delta: ScrollDelta::Lines(0.0, 3.0),
            },
        );
        settle_phone(&mut h);
    }
    let last = h.center_of("fleet-39");
    assert!(
        last.y < phone.height,
        "wheeling reached the last row: {last:?}"
    );
    let still = node_center_by_role(&h.root, Role::TextInput).expect("the filter field");
    assert!(
        (still.y - field.y).abs() < EPSILON,
        "the filter never scrolled away: {field:?} -> {still:?}"
    );
}

fn credential_row(has_credential: bool) -> SavedServer {
    SavedServer {
        host: "cred.example".to_string(),
        port: 50051,
        trust_mode: TrustMode::System,
        label: CRED_LABEL.to_string(),
        last_used_ms: epoch_millis(),
        read_only: false,
        has_credential,
        token_name: has_credential.then(|| CRED_TOKEN_NAME.to_string()),
        fingerprint: None,
    }
}

/// An auth-tokens mock that records every revoke it is asked for.
struct RecordingRevoke {
    inner: MockAuthTokensRepository,
    revoked: Mutex<Vec<String>>,
}

impl RecordingRevoke {
    fn revoked(&self) -> Vec<String> {
        self.revoked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[clean_signals::async_trait]
impl AuthTokensRepository for RecordingRevoke {
    async fn list_tokens(&self) -> Result<Vec<AuthToken>, AppFailure> {
        self.inner.list_tokens().await
    }

    async fn create_token(&self, request: CreateTokenRequest) -> Result<MintedToken, AppFailure> {
        self.inner.create_token(request).await
    }

    async fn revoke_token(&self, name: String) -> Result<(), AppFailure> {
        self.revoked
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(name.clone());
        self.inner.revoke_token(name).await
    }
}

/// Published before any screen resolves its repository, so the page's revokes land here.
fn provide_recording_revoke() -> Arc<RecordingRevoke> {
    let recording = Arc::new(RecordingRevoke {
        inner: MockAuthTokensRepository::seeded(),
        revoked: Mutex::new(Vec::new()),
    });
    let shared: SharedAuthTokensRepository = recording.clone();
    provide_context(shared);
    recording
}

fn await_label(h: &mut Harness, label: &str) {
    h.pump_until_values("the saved-server rows", |values| {
        values.iter().any(|v| v == label)
    });
}

/// The app page over the seeded store plus the credential row, connected to the mock rig.
fn with_saved_credential(has_credential: bool) -> (Harness, Arc<RecordingRevoke>) {
    let recording = Rc::new(std::cell::RefCell::new(None));
    let slot = Rc::clone(&recording);
    let mut harness = Harness::section_seeded("servers", move || {
        *slot.borrow_mut() = Some(provide_recording_revoke());
        expect_saved_servers()
            .save(credential_row(has_credential))
            .expect("the mock store never fails");
        if has_credential {
            mock_credentials()
                .expect("tests/support opted this process into the mock")
                .seed(CRED_ENDPOINT, CRED_TOKEN);
        }
    });
    expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
    await_label(&mut harness, CRED_LABEL);
    let recording = recording.borrow_mut().take().expect("the seed ran");
    (harness, recording)
}

fn open_server_sheet(h: &mut Harness, label: &str) {
    h.tap_value(label);
    h.settle();
    assert_eq!(h.depth(), 2, "the server sheet is its own page");
    assert!(
        node_labels(&h.root).iter().any(|l| l == SWITCH_LABEL),
        "{:?}",
        node_labels(&h.root)
    );
}

fn chip_count(h: &Harness, chip: &str) -> usize {
    node_labels(&h.root).iter().filter(|l| *l == chip).count()
}

fn current_path(h: &Harness) -> Option<String> {
    h.nav
        .route_stack()
        .current_route()
        .map(|location| location.path.clone())
}

#[test]
fn the_servers_group_rows_print_label_meta_and_the_right_chip() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _) = with_saved_credential(true);
    expect_saved_servers()
        .save(mock_row_without_credential())
        .expect("the mock store never fails");
    h.push_route_floor();
    h.nav.pop();
    h.settle();
    await_label(&mut h, "Mock rig");

    let values = node_values(&h.root);
    assert!(
        values
            .iter()
            .any(|v| v.starts_with(&format!("{CRED_ENDPOINT} \u{b7} "))),
        "a plain row's meta is its endpoint and recency: {values:?}"
    );
    assert!(
        values
            .iter()
            .any(|v| v == &format!("mock.example:7777 \u{b7} {CONNECTED_META}")),
        "…the connected row's says so: {values:?}"
    );
    assert_eq!(chip_count(&h, THIS_SERVER_CHIP), 1, "only the live row");
    assert_eq!(
        chip_count(&h, CREDENTIAL_CHIP),
        1,
        "only the credentialed row that is not connected: {:?}",
        node_labels(&h.root)
    );
    for plain in ["Home rig", "zelli", "herdr staging"] {
        assert!(values.iter().any(|v| v == plain), "{plain}: {values:?}");
    }
    assert!(values.iter().any(|v| v == ADD_SERVER_ROW), "{values:?}");
}

#[test]
fn with_no_connection_no_row_is_marked_connected() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section_seeded("servers", || {
        expect_saved_servers()
            .save(mock_row_without_credential())
            .expect("the mock store never fails");
    });
    await_label(&mut h, "Mock rig");

    assert_eq!(chip_count(&h, THIS_SERVER_CHIP), 0);
    assert!(
        !node_values(&h.root)
            .iter()
            .any(|v| v.ends_with(CONNECTED_META)),
        "{:?}",
        node_values(&h.root)
    );
}

#[test]
fn an_empty_store_says_no_saved_servers_above_add_server() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section_seeded("servers", || {
        for server in expect_saved_servers()
            .list()
            .expect("the mock store never fails")
        {
            expect_saved_servers()
                .remove(&server.endpoint())
                .expect("the mock store never fails");
        }
    });
    h.frame();

    let values = node_values(&h.root);
    let at = |needle: &str| values.iter().position(|v| v == needle);
    let empty = at("no saved servers").unwrap_or_else(|| panic!("{values:?}"));
    assert!(
        at(ADD_SERVER_ROW).is_some_and(|add| add > empty),
        "{values:?}"
    );
}

#[test]
fn the_connected_row_pushes_server_settings() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _) = with_saved_credential(false);
    expect_saved_servers()
        .save(mock_row_without_credential())
        .expect("the mock store never fails");
    h.push_route_floor();
    h.nav.pop();
    h.settle();
    await_label(&mut h, "Mock rig");

    h.tap_value("Mock rig");
    h.settle();

    assert_eq!(current_path(&h).as_deref(), Some("/settings"));
    assert!(
        !node_labels(&h.root).iter().any(|l| l == SWITCH_LABEL),
        "no sheet for the connected server"
    );
}

#[test]
fn another_row_opens_its_sheet_with_the_three_actions() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _) = with_saved_credential(true);

    open_server_sheet(&mut h, CRED_LABEL);

    let values = node_values(&h.root);
    for value in [SAVED_CREDENTIAL_LABEL, FORGET_SERVER_LABEL, SHEET_FOOTNOTE] {
        assert!(values.iter().any(|v| v == value), "{value:?}: {values:?}");
    }
    assert!(
        values
            .iter()
            .any(|v| v.starts_with(&format!("{CRED_ENDPOINT} \u{b7} public CA \u{b7} "))),
        "the header names the endpoint, its trust posture and its recency: {values:?}"
    );
    let labels = node_labels(&h.root);
    assert!(labels.iter().any(|l| l == DELETE_LABEL), "{labels:?}");
    assert_eq!(current_path(&h), None, "the sheet pushes no route");
}

#[test]
fn a_sheet_for_a_row_without_a_credential_offers_no_delete() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _) = with_saved_credential(false);

    open_server_sheet(&mut h, CRED_LABEL);

    assert!(!node_labels(&h.root).iter().any(|l| l == DELETE_LABEL));
    assert!(
        !node_values(&h.root)
            .iter()
            .any(|v| v == SAVED_CREDENTIAL_LABEL)
    );
    assert!(
        node_values(&h.root)
            .iter()
            .any(|v| v == FORGET_SERVER_LABEL)
    );
}

const DEVICE_ONLY_COPY: &str = "Its token stays valid on that server until revoked there";

fn dialog_says(h: &Harness, needle: &str) -> bool {
    node_values(&h.root).iter().any(|v| v.contains(needle))
}

#[test]
fn deleting_a_credential_from_the_sheet_confirms_then_clears_it_without_revoking_elsewhere() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, recording) = with_saved_credential(true);
    let credentials = mock_credentials().expect("the mock service is published");
    open_server_sheet(&mut h, CRED_LABEL);

    open_dialog_by_label(&mut h, DELETE_LABEL);
    assert_eq!(
        h.depth(),
        3,
        "the confirmation is its own page over the sheet"
    );
    assert!(
        dialog_says(&h, DEVICE_ONLY_COPY),
        "{:?}",
        node_values(&h.root)
    );
    assert!(
        !dialog_says(&h, "revoked on the server"),
        "the copy never promises a revoke it cannot send"
    );
    h.tap(SCRIM_POINT);
    h.flush();
    assert_eq!(h.depth(), 2, "dismissed back to the sheet");
    assert_eq!(
        credentials.stored(CRED_ENDPOINT).as_deref(),
        Some(CRED_TOKEN),
        "the secret survives a dismissed confirmation"
    );

    let dialog = open_dialog_by_label(&mut h, DELETE_LABEL);
    confirm(&mut h, &dialog);
    h.pump_until_shown("the credential chip to disappear", |h| {
        chip_count(h, CREDENTIAL_CHIP) == 0
    });
    h.flush();
    assert_eq!(h.depth(), 1, "the sheet closed once the delete landed");

    assert_eq!(
        credentials.stored(CRED_ENDPOINT),
        None,
        "the secret is gone from the store"
    );
    let prompts = credentials.prompts();
    assert!(
        !prompts.is_empty() && prompts.iter().all(|reason| reason.starts_with("Unlock ")),
        "…and the only prompt raised was the keyring unlock: {prompts:?}"
    );
    assert!(
        node_values(&h.root).iter().any(|v| v == CRED_LABEL),
        "the saved server itself is kept"
    );
    assert!(
        recording.revoked().is_empty(),
        "the live session is another server's: {:?}",
        recording.revoked()
    );
}

#[test]
fn forgetting_from_the_sheet_removes_the_row_and_its_credential_without_revoking_elsewhere() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, recording) = with_saved_credential(true);
    let credentials = mock_credentials().expect("the mock service is published");
    open_server_sheet(&mut h, CRED_LABEL);

    let dialog = open_dialog_by_value(&mut h, FORGET_SERVER_LABEL);
    assert!(
        dialog_says(&h, DEVICE_ONLY_COPY),
        "{:?}",
        node_values(&h.root)
    );
    confirm(&mut h, &dialog);
    h.pump_until_shown("the row to disappear", |h| {
        !node_values(&h.root).iter().any(|v| v == CRED_LABEL)
    });
    h.flush();
    assert_eq!(h.depth(), 1, "the sheet closed once the forget landed");

    assert_eq!(
        credentials.stored(CRED_ENDPOINT),
        None,
        "a secret filed under a forgotten endpoint would be unreachable forever"
    );
    assert!(
        node_values(&h.root).iter().any(|v| v == "Home rig"),
        "…and only that row went"
    );
    assert!(recording.revoked().is_empty(), "{:?}", recording.revoked());
}

fn connected_to_cred() -> ConnectTarget {
    ConnectTarget {
        host: "cred.example".to_string(),
        port: 50051,
        label: CRED_LABEL.to_string(),
        ..mock_target(TrustMode::System)
    }
}

fn run_to_end<T: 'static>(h: &mut Harness, future: impl Future<Output = T> + 'static) -> T {
    let out = Rc::new(std::cell::RefCell::new(None));
    let slot = Rc::clone(&out);
    spawn_local(async move { *slot.borrow_mut() = Some(future.await) });
    pump_until(h, "the action to settle", || out.borrow().is_some());
    out.borrow_mut().take().expect("settled")
}

fn servers_controller(tokens: SharedAuthTokensRepository) -> Arc<SavedServersController> {
    Arc::new(SavedServersController::new(
        tokens,
        expect_saved_servers(),
        mock_credentials().expect("the mock service is published"),
        expect_keyring(),
        expect_connection_controller(),
    ))
}

#[test]
fn deleting_or_forgetting_on_the_connected_endpoint_revokes_its_token() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, recording) = with_saved_credential(true);
    let connection = expect_connection_controller();
    connection.switch_to(connected_to_cred(), |_| {});
    pump_until(&mut h, "the switch to land", || {
        connected_endpoint().as_deref() == Some(CRED_ENDPOINT)
    });
    let servers = servers_controller(recording.clone());
    assert!(servers.is_connected_endpoint(CRED_ENDPOINT));

    let deleting = Arc::clone(&servers);
    let fence = EpochFence::capture(connection.connection_epoch);
    assert!(run_to_end(&mut h, async move {
        deleting
            .delete_credential(CRED_ENDPOINT.to_string(), fence)
            .await
    }));
    assert_eq!(recording.revoked(), vec![CRED_TOKEN_NAME.to_string()]);

    expect_saved_servers()
        .save(credential_row(true))
        .expect("the mock store never fails");
    mock_credentials()
        .expect("the mock service is published")
        .seed(CRED_ENDPOINT, CRED_TOKEN);
    let forgetting = Arc::clone(&servers);
    assert!(run_to_end(&mut h, async move {
        forgetting
            .forget_server(CRED_ENDPOINT.to_string(), fence)
            .await
    }));
    assert_eq!(recording.revoked().len(), 2, "{:?}", recording.revoked());
}

fn with_vault_credential(page: Page, unlocked: bool, pro: bool) -> Harness {
    let mut harness = Harness::mount_page(page, || {
        expect_saved_servers()
            .save(credential_row(true))
            .expect("the mock store never fails");
        mock_credentials()
            .expect("tests/support opted this process into the mock")
            .seed_vault(&[(CRED_ENDPOINT, CRED_TOKEN)]);
        if unlocked {
            let mut keyring = Keyring::new();
            keyring.insert(
                CRED_ENDPOINT,
                zeroize::Zeroizing::new(CRED_TOKEN.to_string()),
            );
            expect_keyring().publish(keyring);
        }
        if pro {
            mock_entitlement()
                .expect("tests/support opted this process into the mock")
                .set_entitlement(Entitlement::Pro);
        }
    });
    expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
    match page {
        Page::Server | Page::ServerSection(_) | Page::Tokens => harness.await_tokens(),
        Page::App | Page::AppSection(_) => await_label(&mut harness, CRED_LABEL),
        Page::Theme | Page::ThemeCredits => {}
    }
    if pro {
        pump_until(
            &mut harness,
            "the mount's entitlement refresh to read Pro",
            || expect_pro_controller().entitlement.get_untracked() == Entitlement::Pro,
        );
    }
    harness
}

fn connected_endpoint() -> Option<String> {
    expect_connection_controller()
        .server_info
        .get_untracked()
        .map(|info| info.endpoint)
}

fn tap_switch(h: &mut Harness) {
    h.tap_label(SWITCH_LABEL);
    h.pump_once();
}

#[test]
fn switching_from_the_sheet_with_the_keyring_unlocked_needs_no_prompt_and_closes_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, true);
    let credentials = mock_credentials().expect("the mock service is published");
    assert_eq!(connected_endpoint().as_deref(), Some("mock.example:7777"));
    assert_eq!(
        chip_count(&h, THIS_SERVER_CHIP),
        0,
        "no saved row is live yet"
    );
    open_server_sheet(&mut h, CRED_LABEL);

    tap_switch(&mut h);

    assert_eq!(
        connected_endpoint().as_deref(),
        Some(CRED_ENDPOINT),
        "the connection moved to the tapped row"
    );
    assert!(expect_connection_controller().connected.get_untracked());
    assert!(
        credentials.prompts().is_empty(),
        "the token came straight off the unlocked keyring"
    );
    h.flush();
    assert_eq!(h.depth(), 1, "the sheet closed once the switch landed");
    h.pump_until_shown("the live row", |h| chip_count(h, THIS_SERVER_CHIP) == 1);
}

#[test]
fn the_list_rereads_the_store_after_a_switch() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, true);
    open_server_sheet(&mut h, CRED_LABEL);
    let mut late = mock_row_without_credential();
    late.host = "late.example".to_string();
    late.label = "Late rig".to_string();
    expect_saved_servers()
        .save(late)
        .expect("the mock store never fails");

    tap_switch(&mut h);
    h.pump_until_shown("the switched list", |h| {
        node_values(&h.root).iter().any(|v| v == "Late rig")
    });
    assert_eq!(connected_endpoint().as_deref(), Some(CRED_ENDPOINT));
}

#[test]
fn the_list_rereads_the_store_after_add_server() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, true);

    h.tap_value(ADD_SERVER_ROW);
    h.settle();
    assert_eq!(h.depth(), 2, "the add-server page is pushed");
    assert!(
        node_values(&h.root).iter().any(|v| v == ADD_SERVER_HEADING),
        "{:?}",
        node_values(&h.root)
    );
    let mut added = mock_row_without_credential();
    added.host = "added.example".to_string();
    added.label = "Added rig".to_string();
    expect_saved_servers()
        .save(added)
        .expect("the mock store never fails");

    h.nav.pop();
    h.settle();
    h.pump_until_shown("the added row", |h| {
        node_values(&h.root).iter().any(|v| v == "Added rig")
    });
}

fn make_credential_row_unverified() {
    let mut row = credential_row(true);
    row.trust_mode = TrustMode::NoVerification;
    expect_saved_servers()
        .save(row)
        .expect("the mock store never fails");
}

const RETIRED_UNVERIFIED_TITLE: &str = "Connect without verification?";

#[test]
fn a_saved_unverified_row_switches_unlocked_with_no_confirm_and_no_prompt() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, true);
    make_credential_row_unverified();
    let credentials = mock_credentials().expect("the mock service is published");
    open_server_sheet(&mut h, CRED_LABEL);

    tap_switch(&mut h);

    assert_eq!(connected_endpoint().as_deref(), Some(CRED_ENDPOINT));
    assert!(credentials.prompts().is_empty(), "no biometric prompt");
    assert!(
        !node_values(&h.root)
            .iter()
            .any(|v| v == RETIRED_UNVERIFIED_TITLE),
        "no confirm overlay"
    );
}

#[test]
fn a_saved_unverified_row_switches_locked_with_exactly_one_prompt_and_no_confirm() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), false, true);
    make_credential_row_unverified();
    let credentials = mock_credentials().expect("the mock service is published");
    open_server_sheet(&mut h, CRED_LABEL);

    tap_switch(&mut h);
    pump_until(&mut h, "the switch to land", || {
        connected_endpoint().as_deref() == Some(CRED_ENDPOINT)
    });

    assert_eq!(credentials.prompts().len(), 1, "one keyring prompt only");
    assert!(
        !node_values(&h.root)
            .iter()
            .any(|v| v == RETIRED_UNVERIFIED_TITLE),
        "no confirm overlay"
    );
}

fn mock_row_without_credential() -> SavedServer {
    SavedServer {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::NoVerification,
        label: "Mock rig".to_string(),
        last_used_ms: epoch_millis(),
        read_only: true,
        has_credential: false,
        token_name: None,
        fingerprint: None,
    }
}

fn saved_endpoints() -> Vec<String> {
    expect_saved_servers()
        .list()
        .expect("the mock store never fails")
        .iter()
        .map(SavedServer::endpoint)
        .collect()
}

#[test]
fn switching_away_from_a_credentialless_server_via_the_sheet_forgets_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, true);
    expect_saved_servers()
        .save(mock_row_without_credential())
        .expect("the mock store never fails");
    open_server_sheet(&mut h, CRED_LABEL);

    tap_switch(&mut h);

    assert_eq!(connected_endpoint().as_deref(), Some(CRED_ENDPOINT));
    let saved = saved_endpoints();
    assert!(
        !saved.iter().any(|e| e == "mock.example:7777"),
        "the credential-less row is gone: {saved:?}"
    );
    assert!(saved.iter().any(|e| e == CRED_ENDPOINT));
}

#[test]
fn lock_and_disconnect_from_a_credentialless_server_keeps_its_row() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::Server, true, false);
    expect_saved_servers()
        .save(mock_row_without_credential())
        .expect("the mock store never fails");

    let dialog = open_dialog_by_label(&mut h, LOCK_AND_DISCONNECT);
    confirm(&mut h, &dialog);

    assert!(!expect_connection_controller().connected.get_untracked());
    assert!(
        saved_endpoints().iter().any(|e| e == "mock.example:7777"),
        "only switching away forgets"
    );
}

#[test]
fn switching_from_the_sheet_with_the_keyring_locked_prompts_once_then_switches() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), false, true);
    let credentials = mock_credentials().expect("the mock service is published");
    open_server_sheet(&mut h, CRED_LABEL);

    tap_switch(&mut h);
    pump_until(&mut h, "the switch to land", || {
        connected_endpoint().as_deref() == Some(CRED_ENDPOINT)
    });

    assert_eq!(
        credentials.prompts().len(),
        1,
        "one keyring prompt: {:?}",
        credentials.prompts()
    );
    assert!(
        expect_keyring().is_unlocked(),
        "…which published the keyring"
    );
}

#[test]
fn a_blocked_switch_from_the_sheet_raises_the_paywall_and_dials_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, false);
    let credentials = mock_credentials().expect("the mock service is published");
    open_server_sheet(&mut h, CRED_LABEL);

    h.tap_label(SWITCH_LABEL);
    h.settle();

    assert_eq!(h.depth(), 3, "the paywall is up over the sheet");
    assert!(
        node_center_by_label(&h.root, NOT_NOW_LABEL).is_some(),
        "{:?}",
        node_labels(&h.root)
    );
    assert_eq!(
        connected_endpoint().as_deref(),
        Some("mock.example:7777"),
        "the free tier refused the switch before it dialed"
    );
    assert!(credentials.prompts().is_empty(), "…or unlocked anything");
}

#[test]
fn lock_and_disconnect_locks_the_keyring_and_returns_to_connect() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::Server, true, false);
    let keyring = expect_keyring();
    assert!(keyring.is_unlocked());

    let dialog = open_dialog_by_label(&mut h, LOCK_AND_DISCONNECT);
    assert!(
        node_values(&h.root)
            .iter()
            .any(|v| v.starts_with("Locks the keyring on this device")),
        "the confirmation says what locking means: {:?}",
        node_values(&h.root)
    );
    confirm(&mut h, &dialog);

    assert!(!keyring.is_unlocked(), "the keyring is locked");
    assert!(keyring.endpoints().is_empty(), "…and holds no token");
    assert!(!expect_connection_controller().connected.get_untracked());
    assert_eq!(
        current_path(&h).as_deref(),
        Some("/"),
        "…and the stack went to Connect"
    );
}

#[test]
fn forgetting_with_the_keyring_unlocked_evicts_its_entry() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, false);
    let credentials = mock_credentials().expect("the mock service is published");
    let keyring = expect_keyring();
    open_server_sheet(&mut h, CRED_LABEL);

    let dialog = open_dialog_by_value(&mut h, FORGET_SERVER_LABEL);
    confirm(&mut h, &dialog);
    h.pump_until_shown("the row to disappear", |h| {
        !node_values(&h.root).iter().any(|v| v == CRED_LABEL)
    });

    assert!(
        !keyring.endpoints().iter().any(|e| e == CRED_ENDPOINT),
        "the keyring dropped it: {:?}",
        keyring.endpoints()
    );
    assert_eq!(
        credentials.stored(CRED_ENDPOINT),
        None,
        "…and so did the vault"
    );
}

#[test]
fn deleting_a_credential_with_the_keyring_unlocked_rewrites_the_vault_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, false);
    let credentials = mock_credentials().expect("the mock service is published");
    let keyring = expect_keyring();
    open_server_sheet(&mut h, CRED_LABEL);

    let dialog = open_dialog_by_label(&mut h, DELETE_LABEL);
    confirm(&mut h, &dialog);
    h.pump_until_shown("the credential chip to disappear", |h| {
        chip_count(h, CREDENTIAL_CHIP) == 0
    });

    assert!(
        !credentials
            .vault_endpoints()
            .unwrap_or_default()
            .iter()
            .any(|e| e == CRED_ENDPOINT),
        "the vault no longer lists it: {:?}",
        credentials.vault_endpoints()
    );
    assert_eq!(credentials.stored(CRED_ENDPOINT), None);
    assert_eq!(credentials.writes(), 1, "one gated vault write");
    assert!(credentials.prompts().is_empty(), "…and no unlock prompt");
    assert!(keyring.endpoints().is_empty(), "the keyring dropped it too");
    assert!(
        node_values(&h.root).iter().any(|v| v == CRED_LABEL),
        "the saved server itself is kept"
    );
}

#[test]
fn forgetting_while_unlocked_drops_the_handles_token_even_when_the_vault_rewrite_is_refused() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, false);
    let credentials = mock_credentials().expect("the mock service is published");
    credentials.set_gate(CredentialStatus::Canceled);
    let keyring = expect_keyring();
    open_server_sheet(&mut h, CRED_LABEL);

    let dialog = open_dialog_by_value(&mut h, FORGET_SERVER_LABEL);
    confirm(&mut h, &dialog);
    h.pump_until_shown("the row to disappear", |h| {
        !node_values(&h.root).iter().any(|v| v == CRED_LABEL)
    });

    assert!(
        keyring.token_for(CRED_ENDPOINT).is_none(),
        "the handle dropped it: {:?}",
        keyring.endpoints()
    );
    assert_eq!(
        credentials.vault_endpoints(),
        Some(vec![CRED_ENDPOINT.to_string()]),
        "the refused rewrite left the vault's copy for the next unlock to prune"
    );
}

#[test]
fn switching_to_a_row_without_a_credential_opens_the_add_page_and_never_spends_a_keyring_token() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section_seeded("servers", || {
        expect_saved_servers()
            .save(credential_row(false))
            .expect("the mock store never fails");
        let mut keyring = Keyring::new();
        keyring.insert(
            CRED_ENDPOINT,
            zeroize::Zeroizing::new(CRED_TOKEN.to_string()),
        );
        expect_keyring().publish(keyring);
        mock_entitlement()
            .expect("tests/support opted this process into the mock")
            .set_entitlement(Entitlement::Pro);
    });
    expect_connection_controller().connect(mock_target(TrustMode::NoVerification));
    await_label(&mut h, CRED_LABEL);
    open_server_sheet(&mut h, CRED_LABEL);

    h.tap_label(SWITCH_LABEL);
    h.settle();
    h.settle();

    assert!(
        node_values(&h.root).iter().any(|v| v == ADD_SERVER_HEADING),
        "{:?}",
        node_values(&h.root)
    );
    assert!(
        !node_labels(&h.root).iter().any(|l| l == SWITCH_LABEL),
        "the sheet closed onto the add page"
    );
    assert_eq!(connected_endpoint().as_deref(), Some("mock.example:7777"));
}

#[test]
fn a_row_that_lost_its_credential_behind_the_screens_back_is_never_dialed_with_a_keyring_token() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, true);
    open_server_sheet(&mut h, CRED_LABEL);
    expect_saved_servers()
        .save(credential_row(false))
        .expect("the mock store never fails");

    tap_switch(&mut h);
    h.settle();

    assert_eq!(
        connected_endpoint().as_deref(),
        Some("mock.example:7777"),
        "the switch refused the keyring's token"
    );
    assert!(
        expect_keyring().token_for(CRED_ENDPOINT).is_some(),
        "…without touching the keyring"
    );
}

#[test]
fn the_add_server_row_closes_the_group_and_pushes_the_add_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = with_vault_credential(Page::AppSection("servers"), true, true);
    assert_eq!(h.depth(), 1);
    let values = node_values(&h.root);
    let at = |needle: &str| values.iter().position(|v| v == needle);
    assert!(
        at(CRED_LABEL) < at(ADD_SERVER_ROW)
            && values.last().map(String::as_str) == Some(ADD_SERVER_ROW),
        "{values:?}"
    );

    h.tap_value(ADD_SERVER_ROW);
    h.settle();

    assert_eq!(h.depth(), 2, "the add-server page is pushed");
    assert!(
        node_values(&h.root).iter().any(|v| v == ADD_SERVER_HEADING),
        "{:?}",
        node_values(&h.root)
    );
}

const PRO_UPSELL: &str = "Every theme, more servers and the server monitor. One-time purchase.";

#[test]
fn the_pro_group_prints_free_and_its_plan_row_opens_the_paywall() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");

    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == "Free"), "{values:?}");
    let labels = node_labels(&h.root);
    assert!(
        !labels.iter().any(|l| l == "Upgrade to Pro"),
        "the actions line is gone: {labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l == "Restore purchases"),
        "…both of them: {labels:?}"
    );

    assert!(values.iter().any(|v| v == PRO_UPSELL), "{values:?}");
    assert!(
        position_of(&values, PLAN_LABEL) < position_of(&values, PRO_UPSELL)
            && position_of(&values, PRO_UPSELL) < position_of(&values, RESTORE_LABEL),
        "plan, then the upsell, then restore: {values:?}"
    );
    assert!(
        values
            .iter()
            .any(|v| v == "for a purchase made on another device"),
        "{values:?}"
    );

    h.tap_value(PLAN_LABEL);
    h.settle();

    assert_eq!(
        h.depth(),
        2,
        "the plan row opens the paywall as its own page"
    );
    assert!(
        node_center_by_label(&h.root, NOT_NOW_LABEL).is_some(),
        "the sheet's own dismissal action is reachable: {:?}",
        node_labels(&h.root)
    );

    h.tap_label(NOT_NOW_LABEL);
    h.flush();

    assert_eq!(h.depth(), 1, "Not now dismisses the sheet");

    h.tap_label("Upgrade");
    h.settle();

    assert_eq!(h.depth(), 2, "the section's button opens the same paywall");
    assert!(node_center_by_label(&h.root, NOT_NOW_LABEL).is_some());
}

#[test]
fn a_pro_entitlement_prints_pro_and_the_plan_row_leads_nowhere() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");
    let mock = mock_entitlement().expect("tests/support opted this process into the mock");
    mock.set_entitlement(Entitlement::Pro);

    let controller = expect_pro_controller();
    spawn_local(async move { controller.refresh().await });
    h.pump_until_values("the plan row to flip to Pro", |values| {
        values.iter().any(|v| v == "Pro")
    });

    h.tap_value(PLAN_LABEL);
    h.settle();

    assert_eq!(h.depth(), 1, "an entitled plan row opens nothing");
    let values = node_values(&h.root);
    assert!(!values.iter().any(|v| v == PRO_UPSELL), "{values:?}");
    let labels = node_labels(&h.root);
    assert!(!labels.iter().any(|l| l == "Upgrade"), "{labels:?}");
    assert!(
        !labels.iter().any(|l| l == "Upgrade to Pro"),
        "an entitled install offers nothing to buy: {labels:?}"
    );
    assert!(
        !labels.iter().any(|l| l == "Restore purchases"),
        "…nor anything to restore: {labels:?}"
    );
}

#[test]
fn restoring_from_the_paywall_flips_the_plan_row_and_closes_the_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");
    let mock = mock_entitlement().expect("tests/support opted this process into the mock");
    mock.set_entitlement(Entitlement::Pro);

    h.tap_value(PLAN_LABEL);
    h.settle();

    h.tap_label(RESTORE_LABEL);
    h.pump_until_values("the plan row to flip to Pro", |values| {
        values.iter().any(|v| v == "Pro")
    });
    h.flush();

    assert_eq!(mock.restore_calls(), 1);
    assert_eq!(
        h.depth(),
        1,
        "the sheet's own close_then lands behind the restore"
    );
}

#[test]
fn mounting_app_settings_refreshes_the_pro_entitlement_beside_the_apps_own_launch_refresh() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");
    let mock = mock_entitlement().expect("tests/support opted this process into the mock");

    pump_until(
        &mut h,
        "both the app's launch refresh and Settings' own mount refresh",
        || mock.refresh_calls() >= 2,
    );

    assert_eq!(
        mock.refresh_calls(),
        2,
        "one from MuxrApp::init's launch refresh, one from Settings' own mount"
    );
}

#[test]
fn a_second_tap_on_a_picker_row_closes_the_sheet_once_and_keeps_the_route() {
    // The picker's close is immediate, but a pop only lands at the next rebuild.
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::app();
    let floor = h.push_route_floor();

    h.tap_value("font family");
    h.settle();
    assert_eq!(h.depth(), floor + 1, "the picker is up over the route");

    // Twice, with no frame in between.
    let row = node_centers_by_value(&h.root, "JetBrains Mono")
        .into_iter()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("the sheet's own row");
    h.tap(row);
    h.tap(row);
    h.flush();

    assert_eq!(h.depth(), floor, "one pop, and the route is still under it");
}
/// The bytes every fixture download serves: a real, parseable TTF.
const FIXTURE_FONT: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Light.ttf");

const FIXTURE_A_FAMILY: &str = "FixtureA Nerd Font Mono";
const FIXTURE_A_DISPLAY: &str = "Fixture A Nerd Font Mono";
const FIXTURE_B_FAMILY: &str = "Fixture B Nerd Font Mono";

const CACHED_FAMILY: &str = "Cached Nerd Font Mono";
const CACHED_DISPLAY: &str = "Cached Display Nerd Font";

struct FixtureFontSource {
    manifest: Vec<u8>,
    fetched: Arc<Mutex<Vec<String>>>,
    corrupt: bool,
}

#[clean_signals::async_trait]
impl FontSource for FixtureFontSource {
    async fn fetch_manifest(&self) -> Result<Vec<u8>, AppFailure> {
        self.fetched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push("manifest".to_string());
        Ok(self.manifest.clone())
    }

    async fn fetch_font(&self, url: &str) -> Result<Vec<u8>, AppFailure> {
        self.fetched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(url.to_string());
        let mut bytes = FIXTURE_FONT.to_vec();
        if self.corrupt {
            // Still a font by its magic bytes; only the hash can catch this.
            bytes[400] ^= 0xff;
        }
        Ok(bytes)
    }
}

fn use_fixture_catalog() -> Arc<Mutex<Vec<String>>> {
    use_fixture_catalog_serving(false)
}

fn use_fixture_catalog_serving(corrupt: bool) -> Arc<Mutex<Vec<String>>> {
    let digest = sha256_hex(FIXTURE_FONT);
    let manifest = format!(
        r#"{{ "version": 1, "fonts": [
          {{ "id": "fixture-a", "displayName": "{FIXTURE_A_DISPLAY}",
             "family": "{FIXTURE_A_FAMILY}", "license": "OFL-1.1", "isNerdFont": true,
             "files": [ {{ "weight": 400, "style": "normal", "path": "FixtureA-Regular.ttf",
                          "bytes": {len}, "sha256": "{digest}",
                          "url": "https://example.invalid/FixtureA-Regular.ttf" }} ] }},
          {{ "id": "fixture-b", "displayName": "{FIXTURE_B_FAMILY}",
             "family": "{FIXTURE_B_FAMILY}", "license": "OFL-1.1", "isNerdFont": true,
             "files": [ {{ "weight": 400, "style": "normal", "path": "FixtureB-Regular.ttf",
                          "bytes": {len}, "sha256": "{digest}",
                          "url": "https://example.invalid/FixtureB-Regular.ttf" }} ] }}
        ] }}"#,
        len = FIXTURE_FONT.len(),
    );
    let fetched = Arc::new(Mutex::new(Vec::new()));
    muxr::fonts::use_font_source_for_tests(Arc::new(FixtureFontSource {
        manifest: manifest.into_bytes(),
        fetched: Arc::clone(&fetched),
        corrupt,
    }));
    fetched
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn fresh_font_cache(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "muxr-settings-fonts-{tag}-{}-{:?}",
        std::process::id(),
        Instant::now()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp font cache");
    muxr::fonts::use_font_cache_dir_for_tests(dir.clone());
    muxr::fonts::reset_installed_fonts_for_tests();
    dir
}

fn seed_cached_family(dir: &std::path::Path) {
    let family_dir = dir.join("Cached_Nerd_Font_Mono");
    std::fs::create_dir_all(&family_dir).expect("a family dir");
    std::fs::write(family_dir.join("Cached-Regular.ttf"), FIXTURE_FONT).expect("the face");
    std::fs::write(
        family_dir.join("meta"),
        format!(
            "family={CACHED_FAMILY}\ndisplay={CACHED_DISPLAY}\nmanifest={CACHED_FAMILY}\n\
             file={} Cached-Regular.ttf\n",
            sha256_hex(FIXTURE_FONT)
        ),
    )
    .expect("the sidecar");
    let registered = muxr::fonts::store::scan_cache_and_register();
    assert_eq!(
        registered,
        vec![CACHED_FAMILY.to_string()],
        "the seeded family must register before the screen mounts"
    );
}

fn open_font_picker(h: &mut Harness) -> Chrome {
    let before = h.frame();
    h.tap_value("font family");
    let after = h.settle();
    let sheet = Chrome::diff(&before, &after);
    assert_eq!(h.depth(), 2, "the font sheet is pushed as its own page");
    sheet
}

fn close_sheet(h: &mut Harness) {
    h.tap(SCRIM_POINT);
    h.flush();
    assert_eq!(h.depth(), 1, "the sheet dismissed");
}

fn await_catalog(h: &mut Harness, expected: CatalogStatus) {
    let deadline = Instant::now() + PUMP_DEADLINE;
    while muxr::fonts::catalog::font_catalog().status() != expected {
        assert!(
            Instant::now() < deadline,
            "the catalog never reached {expected:?}"
        );
        h.pump_once();
    }
}

fn stored_font_family() -> String {
    let repository = expect_preferences_repository();
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a current-thread runtime")
        .block_on(async move {
            repository
                .load_preferences()
                .await
                .expect("the mock store never fails a load")
                .appearance
                .font_family
        })
}

#[test]
fn the_font_sheet_lists_the_bundled_face_and_says_so_quietly_when_the_catalog_is_gone() {
    let _g = serial();
    let _ambient = setup();
    let _cache = fresh_font_cache("offline");
    let mut h = Harness::app();
    app_toasts().clear();

    let sheet = open_font_picker(&mut h);
    await_catalog(&mut h, CatalogStatus::Unavailable);

    assert_eq!(
        sheet.vectors().len(),
        1,
        "exactly one row carries the check vector: the face in use"
    );
    assert_eq!(
        sheet.runs,
        font_sheet_runs(1, 0, true),
        "the bundled face, and one quiet line where the catalog would be"
    );
    let (origin, size) = sheet.selected_pick_row();
    let (panel_origin, panel_size) = sheet.panel();
    assert!((origin.x - panel_origin.x).abs() < EPSILON, "{origin:?}");
    assert!((size.width - panel_size.width).abs() < EPSILON);

    assert!(
        app_toasts().pending_untracked().is_empty(),
        "a missing catalog raises no toast: {:?}",
        app_toasts().pending_untracked()
    );
    h.tap(SCRIM_POINT);
    h.flush();
    assert_eq!(h.depth(), 1, "dismissed");
}

#[test]
fn a_cached_download_is_offered_beside_the_bundled_face_and_persists_its_family() {
    let _g = serial();
    let _ambient = setup();
    let cache = fresh_font_cache("cached");
    seed_cached_family(&cache);
    let mut h = Harness::app();

    assert!(
        muxr::fonts::installed_families().contains(&CACHED_FAMILY.to_string()),
        "the cached family is installed for this process: {:?}",
        muxr::fonts::installed_families()
    );

    let sheet = open_font_picker(&mut h);
    pick(&mut h, &sheet, 0, 1);

    h.pump_until_values(CACHED_DISPLAY, |values| {
        values.iter().any(|v| v == CACHED_DISPLAY)
    });
    assert_eq!(h.depth(), 1, "the sheet closed behind the choice");
    assert_eq!(
        stored_font_family(),
        CACHED_FAMILY,
        "the FAMILY is what persists — a display name would resolve to nothing"
    );
    assert!(
        !node_values(&h.root).iter().any(|v| v == CACHED_FAMILY),
        "…and the raw family name is never what the row shows: {:?}",
        node_values(&h.root)
    );
}

#[test]
fn selecting_a_font_row_plays_the_staged_exit_rather_than_vanishing_the_sheet() {
    let _g = serial();
    let _ambient = setup();
    let cache = fresh_font_cache("anti-vanish");
    seed_cached_family(&cache);
    let mut h = Harness::app();

    let sheet = open_font_picker(&mut h);
    let row = pick_row(&sheet, 0, 1);
    h.tap(row);

    h.frame();
    assert_eq!(
        h.depth(),
        2,
        "the sheet is still mounted one frame after the pick — playing its \
         exit, not gone"
    );

    h.flush();
    assert_eq!(h.depth(), 1, "…and the pop lands once the exit finishes");
    h.pump_until_values(CACHED_DISPLAY, |values| {
        values.iter().any(|v| v == CACHED_DISPLAY)
    });
    assert_eq!(
        stored_font_family(),
        CACHED_FAMILY,
        "the picked family still persists behind the staged close"
    );
}

#[test]
fn the_catalog_lists_downloadable_fonts_and_a_download_installs_and_flips_the_row() {
    let _g = serial();
    let _ambient = setup();
    let _cache = fresh_font_cache("catalog");
    let fetched = use_fixture_catalog();
    let mut h = Harness::app();
    app_toasts().clear();

    open_font_picker(&mut h);
    await_catalog(&mut h, CatalogStatus::Ready);
    assert!(
        fetched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&"manifest".to_string()),
        "the sheet fetched the catalog on open"
    );
    close_sheet(&mut h);

    let with_catalog = open_font_picker(&mut h).runs;
    assert_eq!(
        with_catalog,
        font_sheet_runs(1, 2, false),
        "the bundled face, then both catalog entries"
    );
    close_sheet(&mut h);

    let catalog = muxr::fonts::catalog::font_catalog();
    let entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.family == FIXTURE_A_FAMILY)
        .cloned()
        .expect("the fixture catalog carries it");
    let installing = entry.clone();
    frust::spawn_local(async move {
        catalog
            .install(installing)
            .await
            .expect("the fixture download verifies");
    });
    let deadline = Instant::now() + PUMP_DEADLINE;
    while muxr::fonts::store::registered_family_for(FIXTURE_A_FAMILY).is_none() {
        assert!(Instant::now() < deadline, "the download never landed");
        h.pump_once();
    }

    assert!(
        fetched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .any(|url| url.ends_with("FixtureA-Regular.ttf")),
        "the entry's own file was fetched"
    );
    assert_eq!(
        muxr::fonts::store::registered_family_for(FIXTURE_A_FAMILY).as_deref(),
        Some("JetBrains Mono"),
        "the family the bytes really register as wins over the manifest's claim"
    );
    assert_eq!(
        catalog.state_of(&entry),
        FontState::Installed,
        "the row flips to installed"
    );
    assert!(
        app_toasts().pending_untracked().is_empty(),
        "a clean install says nothing: {:?}",
        app_toasts().pending_untracked()
    );

    let after_install = open_font_picker(&mut h).runs;
    assert_eq!(
        after_install,
        font_sheet_runs(1, 1, false),
        "exactly one catalog row fewer than the sheet that offered it ({with_catalog})"
    );
    assert_eq!(
        catalog
            .entries()
            .iter()
            .filter(|entry| catalog.state_of(entry) == FontState::Available)
            .map(|entry| entry.family.clone())
            .collect::<Vec<_>>(),
        vec![FIXTURE_B_FAMILY.to_string()]
    );
}

/// Opens the sheet on the fixture catalog and presses the first row's `download`.
fn press_download(corrupt: bool) -> (Harness, Arc<Mutex<Vec<String>>>) {
    let fetched = use_fixture_catalog_serving(corrupt);
    let mut h = Harness::app();
    open_font_picker(&mut h);
    await_catalog(&mut h, CatalogStatus::Ready);
    h.pump_until_shown("the download buttons", |h| {
        node_labels(&h.root).iter().any(|l| l == "download")
    });
    h.tap_label("download");
    (h, fetched)
}

fn face_fetches(fetched: &Mutex<Vec<String>>) -> usize {
    fetched
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .filter(|url| url.ends_with("FixtureA-Regular.ttf"))
        .count()
}

#[test]
fn a_rows_download_button_installs_its_face_once_and_keeps_the_sheet() {
    let _g = serial();
    let _ambient = setup();
    let _cache = fresh_font_cache("btn-ok");
    let (mut h, fetched) = press_download(false);

    h.pump_until_shown("the font to install", |_| {
        muxr::fonts::store::registered_family_for(FIXTURE_A_FAMILY).is_some()
    });

    assert_eq!(h.depth(), 2, "a download selects nothing");
    assert_eq!(face_fetches(&fetched), 1, "one press, one download");
}

#[test]
fn a_rows_failed_download_offers_a_retry_button() {
    let _g = serial();
    let _ambient = setup();
    let _cache = fresh_font_cache("btn-bad");
    let (mut h, fetched) = press_download(true);

    h.pump_until_shown("the retry button", |h| {
        node_labels(&h.root).iter().any(|l| l == "retry")
    });
    assert_eq!(face_fetches(&fetched), 1, "one press, one download");

    h.tap_label("retry");
    h.pump_until_shown("the second attempt", |_| face_fetches(&fetched) == 2);
    assert_eq!(h.depth(), 2);
}

#[test]
fn a_tablet_theme_page_lays_three_cards_to_a_line_and_links_the_credits() {
    let _g = serial();
    let _ambient = setup();
    let mut h =
        support::mount_with_metrics(Some(support::metrics_at(1024.0, 720.0)), Harness::theme);
    let card = |h: &Harness, name: &str| {
        h.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some(name))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("no card {name:?}: {:?}", theme_listing(h)))
    };
    let names: Vec<&str> = all_themes()
        .iter()
        .filter(|info| info.family == "Catppuccin" && info.mode == ThemeMode::Dark)
        .map(|info| info.name)
        .collect();
    assert_eq!(names.len(), 3);
    let cards: Vec<Rect> = names.iter().map(|name| card(&h, name)).collect();
    assert!(
        cards.iter().all(|c| (c.y0 - cards[0].y0).abs() < EPSILON),
        "{cards:?}"
    );
    assert!(cards[0].x1 < cards[1].x0 && cards[1].x1 < cards[2].x0);

    tap_theme(&mut h, "Gruvbox Dark");
    await_installed(&mut h, "gruvbox-dark");
    assert!(is_current(&h, "Gruvbox Dark"));
}

#[test]
fn a_download_whose_bytes_do_not_verify_fails_the_row_and_caches_nothing() {
    let _g = serial();
    let _ambient = setup();
    let cache = fresh_font_cache("corrupt");
    use_fixture_catalog_serving(true);
    let mut h = Harness::app();
    app_toasts().clear();

    open_font_picker(&mut h);
    await_catalog(&mut h, CatalogStatus::Ready);
    close_sheet(&mut h);

    let catalog = muxr::fonts::catalog::font_catalog();
    let entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.family == FIXTURE_A_FAMILY)
        .cloned()
        .expect("the fixture catalog carries it");
    let installing = entry.clone();
    let failed = Arc::new(Mutex::new(false));
    let recorded = Arc::clone(&failed);
    frust::spawn_local(async move {
        let outcome = catalog.install(installing).await;
        *recorded.lock().unwrap_or_else(|p| p.into_inner()) = outcome.is_err();
        if let Err(failure) = outcome {
            muxr::ui::toasts::app_toasts().raise(&failure);
        }
    });

    let deadline = Instant::now() + PUMP_DEADLINE;
    while !*failed.lock().unwrap_or_else(|p| p.into_inner()) {
        assert!(Instant::now() < deadline, "the install never answered");
        h.pump_once();
    }

    assert_eq!(
        catalog.state_of(&entry),
        FontState::Failed,
        "the row stays retryable rather than claiming to be installed"
    );
    assert_eq!(
        catalog.progress_of_entry(&entry),
        None,
        "a failed download leaves no stale progress fraction behind for a retry to inherit"
    );
    assert!(
        !muxr::fonts::installed_families().contains(&FIXTURE_A_FAMILY.to_string()),
        "nothing was registered: {:?}",
        muxr::fonts::installed_families()
    );
    assert_eq!(
        std::fs::read_dir(&cache)
            .expect("the cache root")
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .count(),
        0,
        "…and nothing was cached"
    );
    let toasts = app_toasts().pending_untracked();
    assert_eq!(toasts.len(), 1, "exactly one failure toast: {toasts:?}");
    assert!(
        !toasts[0].contains("sha256") && !toasts[0].contains(FIXTURE_A_FAMILY),
        "the toast never leaks the integrity detail: {toasts:?}"
    );
}

const STAGED_STEP_DELAY: Duration = Duration::from_millis(15);

struct StagedFontSource {
    manifest: Vec<u8>,
}

#[clean_signals::async_trait]
impl FontSource for StagedFontSource {
    async fn fetch_manifest(&self) -> Result<Vec<u8>, AppFailure> {
        Ok(self.manifest.clone())
    }

    async fn fetch_font(&self, _url: &str) -> Result<Vec<u8>, AppFailure> {
        Ok(FIXTURE_FONT.to_vec())
    }

    async fn fetch_font_with_progress(
        &self,
        _url: &str,
        progress: muxr::fonts::source::ProgressSink<'_>,
    ) -> Result<Vec<u8>, AppFailure> {
        let bytes = FIXTURE_FONT.to_vec();
        let total = bytes.len() as u64;
        for step in 1..=4u64 {
            std::thread::sleep(STAGED_STEP_DELAY);
            progress(total * step / 4);
        }
        Ok(bytes)
    }
}

fn staged_manifest(family: &str, sized: bool) -> String {
    let digest = sha256_hex(FIXTURE_FONT);
    let bytes = if sized { FIXTURE_FONT.len() } else { 0 };
    format!(
        r#"{{ "version": 1, "fonts": [
          {{ "id": "staged", "displayName": "{family} Display",
             "family": "{family}", "license": "OFL-1.1", "isNerdFont": true,
             "files": [ {{ "weight": 400, "style": "normal", "path": "Staged-Regular.ttf",
                          "bytes": {bytes}, "sha256": "{digest}",
                          "url": "https://example.invalid/Staged-Regular.ttf" }} ] }}
        ] }}"#
    )
}

#[test]
fn downloading_a_font_drives_its_progress_fraction_from_zero_toward_one_with_throttled_writes() {
    let _g = serial();
    let _ambient = setup();
    let _cache = fresh_font_cache("progress-sized");
    const FAMILY: &str = "Staged Sized Nerd Font Mono";
    muxr::fonts::use_font_source_for_tests(Arc::new(StagedFontSource {
        manifest: staged_manifest(FAMILY, true).into_bytes(),
    }));
    let mut h = Harness::app();

    open_font_picker(&mut h);
    await_catalog(&mut h, CatalogStatus::Ready);
    close_sheet(&mut h);

    let catalog = muxr::fonts::catalog::font_catalog();
    let entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.family == FAMILY)
        .cloned()
        .expect("the staged catalog carries it");
    assert!(entry.total_bytes() > 0, "the fixture carries a size hint");

    let installing = entry.clone();
    frust::spawn_local(async move {
        catalog
            .install(installing)
            .await
            .expect("the staged download verifies");
    });

    let mut observed: Vec<f64> = Vec::new();
    let deadline = Instant::now() + PUMP_DEADLINE;
    while catalog.state_of(&entry) != FontState::Installed {
        assert!(
            Instant::now() < deadline,
            "the staged download never landed"
        );
        if let Some(fraction) = catalog.progress_of_entry(&entry)
            && observed.last() != Some(&fraction)
        {
            observed.push(fraction);
        }
        h.pump_once();
    }

    assert!(
        observed.iter().any(|f| *f > 0.0 && *f < 1.0),
        "at least one intermediate fraction must have been observed: {observed:?}"
    );
    assert!(
        observed.windows(2).all(|pair| pair[1] >= pair[0]),
        "progress must never regress: {observed:?}"
    );
    assert!(
        observed.iter().all(|f| (0.0..=1.0).contains(f)),
        "progress must stay clamped to 0..=1: {observed:?}"
    );
    assert_eq!(
        catalog.progress_of_entry(&entry),
        None,
        "a landed download leaves no stale progress fraction behind"
    );
}

#[test]
fn an_entry_with_no_size_hint_stays_indeterminate_while_downloading() {
    let _g = serial();
    let _ambient = setup();
    let _cache = fresh_font_cache("progress-unsized");
    const FAMILY: &str = "Staged Unsized Nerd Font Mono";
    muxr::fonts::use_font_source_for_tests(Arc::new(StagedFontSource {
        manifest: staged_manifest(FAMILY, false).into_bytes(),
    }));
    let mut h = Harness::app();

    open_font_picker(&mut h);
    await_catalog(&mut h, CatalogStatus::Ready);
    close_sheet(&mut h);

    let catalog = muxr::fonts::catalog::font_catalog();
    let entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.family == FAMILY)
        .cloned()
        .expect("the staged catalog carries it");
    assert_eq!(entry.total_bytes(), 0, "the fixture carries no size hint");

    let installing = entry.clone();
    frust::spawn_local(async move {
        catalog
            .install(installing)
            .await
            .expect("the staged download verifies");
    });

    let deadline = Instant::now() + PUMP_DEADLINE;
    while catalog.state_of(&entry) != FontState::Installed {
        assert!(
            Instant::now() < deadline,
            "the staged download never landed"
        );
        assert_eq!(
            catalog.progress_of_entry(&entry),
            None,
            "an unknown-size entry never reports a determinate fraction"
        );
        h.pump_once();
    }
}

#[test]
fn the_downloading_row_paints_a_progress_bar_and_flips_to_selectable_once_installed() {
    let _g = serial();
    let _ambient = setup();
    let _cache = fresh_font_cache("progress-row");
    const FAMILY: &str = "Staged Row Nerd Font Mono";
    muxr::fonts::use_font_source_for_tests(Arc::new(StagedFontSource {
        manifest: staged_manifest(FAMILY, true).into_bytes(),
    }));
    let mut h = Harness::app();

    open_font_picker(&mut h);
    await_catalog(&mut h, CatalogStatus::Ready);

    let catalog = muxr::fonts::catalog::font_catalog();
    let entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.family == FAMILY)
        .cloned()
        .expect("the staged catalog carries it");

    let installing = entry.clone();
    frust::spawn_local(async move {
        catalog
            .install(installing)
            .await
            .expect("the staged download verifies");
    });

    let deadline = Instant::now() + PUMP_DEADLINE;
    loop {
        h.pump_once();
        if h.font_progress_bar_visible() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the downloading row never painted a progress bar"
        );
    }

    let deadline = Instant::now() + PUMP_DEADLINE;
    while catalog.state_of(&entry) != FontState::Installed {
        assert!(
            Instant::now() < deadline,
            "the staged download never landed"
        );
        h.pump_once();
    }

    let deadline = Instant::now() + PUMP_DEADLINE;
    while h.font_progress_bar_visible() {
        assert!(
            Instant::now() < deadline,
            "an installed row carries no progress bar"
        );
        h.pump_once();
    }
    close_sheet(&mut h);

    let reopened = open_font_picker(&mut h);
    assert!(reopened.runs > 0);
    assert!(
        !h.font_progress_bar_visible(),
        "a re-opened, already-installed row still carries no progress bar"
    );
}

fn font_sheet_runs(installed: usize, available: usize, note: bool) -> usize {
    const HEAD: usize = 2;
    const SECTION_HEADING: usize = 1;
    const INSTALLED_ROW: usize = 2;
    const AVAILABLE_ROW: usize = INSTALLED_ROW + 1;
    HEAD + SECTION_HEADING
        + installed * INSTALLED_ROW
        + SECTION_HEADING
        + usize::from(note)
        + available * AVAILABLE_ROW
}

#[test]
fn the_bell_row_toggles_its_preference() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("behaviour");

    assert_eq!(
        h.bell_state(),
        Some(Toggled::True),
        "the mock seeds the bell on, as the redesign draws it"
    );

    h.tap_label("bell notifications");
    let deadline = Instant::now() + PUMP_DEADLINE;
    while h.bell_state() != Some(Toggled::False) {
        assert!(Instant::now() < deadline, "the bell never turned off");
        h.pump_once();
    }

    h.tap_label("bell notifications");
    let deadline = Instant::now() + PUMP_DEADLINE;
    while h.bell_state() != Some(Toggled::True) {
        assert!(Instant::now() < deadline, "the bell never came back on");
        h.pump_once();
    }
    assert_eq!(h.depth(), 1, "the bell row pushes nothing");
}

#[test]
fn the_bell_switch_is_a_real_switch_role_whose_own_tap_flips_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("behaviour");

    assert_eq!(
        h.bell_state(),
        Some(Toggled::True),
        "the mock seeds the bell on, and bell_state() finds a Switch role"
    );

    h.tap_label("bell notifications");
    let deadline = Instant::now() + PUMP_DEADLINE;
    while h.bell_state() != Some(Toggled::False) {
        assert!(Instant::now() < deadline, "the switch never turned off");
        h.pump_once();
    }
}

#[test]
fn the_touch_feedback_row_starts_on_and_its_choice_survives_a_reload() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("behaviour");
    feedback::use_recording_feedback_for_tests();

    assert_eq!(h.touch_state(), Some(Toggled::True));
    assert!(
        node_values(&h.root)
            .iter()
            .any(|v| v == "light taps on keys and tab changes")
    );
    feedback::tick();
    assert_eq!(feedback::recorded_feedback_for_tests().len(), 1);

    h.tap_label("Touch feedback");
    h.pump_until_shown("touch feedback off", |h| {
        h.touch_state() == Some(Toggled::False)
    });
    assert_eq!(h.bell_state(), Some(Toggled::True), "the bell is its own");
    feedback::use_recording_feedback_for_tests();
    feedback::tick();
    assert!(feedback::recorded_feedback_for_tests().is_empty());

    let reloaded =
        AppSettingsController::new(expect_preferences_repository(), expect_theme_selection());
    block_on_theme(reloaded.refresh());
    assert!(!reloaded.poll_untracked().touch_feedback);
    assert!(reloaded.poll_untracked().bell_notifications);

    h.tap_label("Touch feedback");
    h.pump_until_shown("touch feedback on", |h| {
        h.touch_state() == Some(Toggled::True)
    });
    feedback::tick();
    assert_eq!(feedback::recorded_feedback_for_tests().len(), 1);
    assert_eq!(h.depth(), 1, "the row pushes nothing");
}

#[test]
fn a_store_without_the_touch_key_loads_as_on_and_keeps_a_saved_off() {
    let store = SharedPreferences::in_memory();
    store
        .set_bool("pref_bell_notifications", false)
        .expect("an in-memory write");
    let repository = PrefsRepository::over_store_for_tests(store.clone());

    let loaded = block_on_theme(repository.load_preferences()).expect("loads");
    assert!(loaded.poll.touch_feedback);
    assert!(!loaded.poll.bell_notifications);
    assert_eq!(repository.stored_feedback(), (true, false));

    block_on_theme(repository.save_poll_prefs(PollPrefs {
        touch_feedback: false,
        ..loaded.poll
    }))
    .expect("saves");
    let deadline = Instant::now() + PUMP_DEADLINE;
    while store.get_bool("pref_touch_feedback") != Some(false) {
        assert!(
            Instant::now() < deadline,
            "the choice never reached the store"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let reopened = PrefsRepository::over_store_for_tests(store);
    let again = block_on_theme(reopened.load_preferences()).expect("loads");
    assert!(!again.poll.touch_feedback);
}

#[test]
fn the_long_press_hint_flag_defaults_to_unseen_and_persists() {
    let store = SharedPreferences::in_memory();
    let repository = PrefsRepository::over_store_for_tests(store.clone());

    let loaded = block_on_theme(repository.load_preferences()).expect("loads");
    assert!(!loaded.hint.pane_long_press_seen);

    block_on_theme(repository.save_hint_prefs(HintPrefs {
        pane_long_press_seen: true,
    }))
    .expect("saves");
    let deadline = Instant::now() + PUMP_DEADLINE;
    while store.get_bool("pref_hint_pane_long_press_seen") != Some(true) {
        assert!(
            Instant::now() < deadline,
            "the flag never reached the store"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    let reopened = PrefsRepository::over_store_for_tests(store);
    let again = block_on_theme(reopened.load_preferences()).expect("loads");
    assert!(again.hint.pane_long_press_seen);
}

#[test]
fn disconnect_confirms_first_then_deauthenticates_and_lands_on_connect() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::connected();
    assert!(expect_connection_controller().connected.get_untracked());

    open_dialog_by_label(&mut h, LOCK_AND_DISCONNECT);
    assert_eq!(h.depth(), 2);
    h.tap(SCRIM_POINT);
    h.flush();
    assert!(
        expect_connection_controller().connected.get_untracked(),
        "cancelling leaves the connection up"
    );

    let dialog = open_dialog_by_label(&mut h, LOCK_AND_DISCONNECT);
    confirm(&mut h, &dialog);

    let connection = expect_connection_controller();
    assert!(!connection.connected.get_untracked(), "deauthenticated");
    assert_eq!(connection.server_info.get_untracked(), None);
    h.frame();
    assert!(
        node_values(&h.root).iter().any(|v| v == "not connected"),
        "the connection rows cleared: {:?}",
        node_values(&h.root)
    );
    match app_nav().resolve("/sessions") {
        Resolution::Matched { location, .. } => assert_eq!(
            location.path, "/",
            "an unauthenticated /sessions is bounced to Connect"
        ),
        Resolution::Error { .. } => panic!("/sessions is a real route"),
    }
}

#[test]
fn wide_metrics_clamp_and_center_the_groups_column() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mount_with_metrics(Some(support::metrics_at(SURFACE.width, 500.0)));
    h.frame();

    let disconnect = bounds_by_label(&h.root, LOCK_AND_DISCONNECT);
    let margin = (SURFACE.width - SETTINGS_CLAMP_WIDTH) / 2.0;
    assert!(
        (disconnect.x0 - (margin + ROW_PAD_X)).abs() < 0.5,
        "the column centers within the surface: left edge at {:.1}, expected {:.1}",
        disconnect.x0,
        margin + ROW_PAD_X
    );
    assert!(
        (disconnect.width() - (SETTINGS_CLAMP_WIDTH - 2.0 * ROW_PAD_X)).abs() < 0.5,
        "Disconnect spans the clamped column, not the whole surface: {:.1}",
        disconnect.width()
    );
}

#[test]
fn narrow_metrics_leave_the_groups_column_unclamped_like_no_metrics_at_all() {
    let _g = serial();
    let _ambient = setup();
    let mut h = mount_with_metrics(Some(support::metrics_at(400.0, SURFACE.height)));
    h.frame();

    let disconnect = bounds_by_label(&h.root, LOCK_AND_DISCONNECT);
    let expected_width = SURFACE.width - 2.0 * ROW_PAD_X;
    assert!(
        (disconnect.width() - expected_width).abs() < 0.5,
        "narrow metrics take the same unclamped branch as no metrics: {:.1}",
        disconnect.width()
    );
    assert!((disconnect.x0 - ROW_PAD_X).abs() < 0.5, "{:?}", disconnect);
}

fn value_center(h: &Harness, value: &str) -> Point {
    h.center_of(value)
}

fn connected_with_metrics(metrics: Option<WindowMetrics>) -> Harness {
    support::mount_with_metrics(metrics, Harness::connected)
}

#[test]
fn a_full_band_tablet_packs_the_cards_into_two_columns() {
    let _g = serial();
    let _ambient = setup();
    let mut h = support::mount_with_metrics(
        Some(support::metrics_at(1024.0, 720.0)),
        Harness::connected_saved,
    );
    h.frame();

    let values = node_values(&h.root);
    for group in ["ACCESS", "THIS SERVER", TABLET_TOKENS_TITLE] {
        assert!(values.iter().any(|v| v == group), "{group:?}: {values:?}");
    }
    assert!(
        !values.iter().any(|v| v == "auth tokens"),
        "the tokens card replaces the tokens row: {values:?}"
    );
    let identity = value_center(&h, "Certificate");
    let access = value_center(&h, "ACCESS");
    let this_server = value_center(&h, "THIS SERVER");
    let tokens = value_center(&h, TABLET_TOKENS_TITLE);
    assert!(
        identity.y < access.y && access.y < this_server.y,
        "the left column runs identity, access, this server: {identity:?} {access:?} {this_server:?}"
    );
    let app_row = value_center(&h, APP_SETTINGS_ROW);
    assert!(
        (identity.x - app_row.x).abs() < 20.0 && (access.x - this_server.x).abs() < 20.0,
        "…in one column: {identity:?} {access:?} {this_server:?}"
    );
    assert!(tokens.x > access.x + 100.0, "side by side: {tokens:?}");
    assert!(tokens.y < access.y, "the tokens card tops its column");
    for left in [APP_SETTINGS_ROW, FORGET_SERVER_LABEL] {
        let at = value_center(&h, left);
        assert!(at.x < tokens.x - 100.0, "{left:?} sits left: {at:?}");
    }
    let lock = node_center_by_label(&h.root, LOCK_AND_DISCONNECT)
        .expect("the this-server card holds the button");
    assert!(
        lock.x < tokens.x - 100.0 && lock.y > this_server.y,
        "…under its title, in the left column: {lock:?}"
    );
    for name in SEEDED_TOKENS {
        assert!(
            value_center(&h, name).x > tokens.x - 100.0,
            "the token list is in the right card: {values:?}"
        );
    }
}

#[test]
fn the_full_band_tokens_card_carries_the_filter_segments_rows_and_new_token() {
    let _g = serial();
    let _ambient = setup();
    let mut h = connected_with_metrics(Some(support::metrics_at(1024.0, 720.0)));
    h.frame();

    let roles = node_roles(&h.root);
    assert!(roles.contains(&Role::TextInput), "the filter: {roles:?}");
    assert!(roles.contains(&Role::TabList), "the segments: {roles:?}");
    assert_eq!(segment_labels(&h), ["All 2", "Read-write 1", "Read-only 1"]);
    for name in SEEDED_TOKENS {
        assert_eq!(actions_buttons(&h, name), 1, "{name:?} has its row");
    }

    filter_tokens(&mut h, "token");
    let values = node_values(&h.root);
    assert!(
        !values.iter().any(|v| v == SEEDED_TOKENS[0]),
        "the card filters like the page: {values:?}"
    );
    assert!(values.iter().any(|v| v == "1 of 2 tokens"), "{values:?}");

    h.tap_value(NEW_TOKEN_ACTION);
    h.settle();
    assert_eq!(h.depth(), 2, "+ new token opens the create dialog");
    assert!(node_labels(&h.root).iter().any(|l| l == "Save"));
}

#[test]
fn a_collapsed_band_tablet_stacks_the_cards() {
    let _g = serial();
    let _ambient = setup();
    let mut h = connected_with_metrics(Some(support::metrics_at(720.0, 720.0)));
    h.frame();

    let identity = value_center(&h, "Certificate");
    let access = value_center(&h, "ACCESS");
    let this_server = value_center(&h, "THIS SERVER");
    let tokens_row = value_center(&h, "auth tokens");
    assert!(
        (access.x - this_server.x).abs() < 20.0,
        "one column (title centres differ only by text width): {access:?} {this_server:?}"
    );
    assert!(
        identity.y < access.y && access.y < tokens_row.y && tokens_row.y < this_server.y,
        "stacked in phone order, the tokens row in access: {identity:?} {access:?} {tokens_row:?} \
         {this_server:?}"
    );
    let values = node_values(&h.root);
    assert_eq!(value_after(&values, "auth tokens"), SEEDED_COUNT_VALUE);
    assert!(
        !values
            .iter()
            .any(|v| v.starts_with("AUTH TOKENS") || v == SEEDED_TOKENS[0]),
        "the list is the page's, not a card's: {values:?}"
    );
}

#[test]
fn the_restore_row_restores_once_and_toasts_when_nothing_is_found() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");
    let mock = mock_entitlement().expect("tests/support opted this process into the mock");
    app_toasts().clear();

    let values = node_values(&h.root);
    assert!(values.iter().any(|v| v == RESTORE_LABEL), "{values:?}");
    h.tap_label("restore");
    pump_until(&mut h, "the not-found toast", || {
        !app_toasts().pending_untracked().is_empty()
    });

    assert_eq!(mock.restore_calls(), 1);
    assert_eq!(
        app_toasts().pending_untracked(),
        vec![NOTHING_TO_RESTORE_TOAST.to_string()]
    );
    assert_eq!(h.depth(), 1, "the row opens no sheet");
}

#[test]
fn the_restore_row_is_absent_on_pro() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");
    let mock = mock_entitlement().expect("tests/support opted this process into the mock");
    mock.set_entitlement(Entitlement::Pro);
    let controller = expect_pro_controller();
    spawn_local(async move { controller.refresh().await });
    h.pump_until_values("the plan row to flip to Pro", |values| {
        values.iter().any(|v| v == "Pro")
    });

    let values = node_values(&h.root);
    assert!(!values.iter().any(|v| v == RESTORE_LABEL), "{values:?}");
    assert!(!node_labels(&h.root).iter().any(|l| l == "restore"));
}

#[test]
fn a_failed_restore_from_the_row_toasts_the_failure_message_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");
    let mock = mock_entitlement().expect("tests/support opted this process into the mock");
    let failure = AppFailure::Network("store unreachable".to_string());
    mock.fail_next_restore(failure.clone());
    app_toasts().clear();

    h.tap_label("restore");
    pump_until(&mut h, "the failure toast", || {
        !app_toasts().pending_untracked().is_empty()
    });

    assert_eq!(
        app_toasts().pending_untracked(),
        vec![failure.user_message()]
    );
}

struct GatedStore {
    inner: MockEntitlementRepository,
    gate: Arc<Gate>,
}

#[derive(Default)]
struct Gate {
    open: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Gate {
    fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
        if let Some(waker) = self.waker.lock().unwrap().take() {
            waker.wake();
        }
    }
}

struct UntilOpen(Arc<Gate>);

impl Future for UntilOpen {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0.open.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        *self.0.waker.lock().unwrap() = Some(cx.waker().clone());
        Poll::Pending
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl EntitlementRepository for GatedStore {
    fn cached(&self) -> Entitlement {
        self.inner.cached()
    }

    async fn refresh(&self) -> Result<Entitlement, AppFailure> {
        self.inner.refresh().await
    }

    async fn offer(&self) -> Result<Option<ProOffer>, AppFailure> {
        self.inner.offer().await
    }

    async fn purchase(&self) -> Result<PurchaseOutcome, AppFailure> {
        self.inner.purchase().await
    }

    async fn restore(&self) -> Result<RestoreResult, AppFailure> {
        UntilOpen(Arc::clone(&self.gate)).await;
        self.inner.restore().await
    }
}

#[test]
fn a_second_restore_tap_while_the_first_is_in_flight_leaves_restoring_standing() {
    let _g = serial();
    let _ambient = setup();
    let gate = Arc::new(Gate::default());
    let gated = Arc::clone(&gate);
    let mut h = Harness::section_seeded("pro", move || {
        let store: SharedEntitlementRepository = Arc::new(GatedStore {
            inner: MockEntitlementRepository::free(),
            gate: gated,
        });
        provide_context(Arc::new(ProController::new(store)));
    });
    let restoring = |values: &[String]| values.iter().any(|v| v == "restoring\u{2026}");
    app_toasts().clear();

    h.tap_label("restore");
    h.pump_until_values("the first restore to be in flight", |values| {
        restoring(values)
    });
    h.tap_label("restore");
    pump_until(&mut h, "the second tap's busy toast", || {
        !app_toasts().pending_untracked().is_empty()
    });
    assert_eq!(
        app_toasts().pending_untracked(),
        vec!["A store operation is already running".to_string()]
    );
    h.pump_once();
    assert!(
        restoring(&node_values(&h.root)),
        "the first restore is still running: {:?}",
        node_values(&h.root)
    );

    gate.open();
    h.pump_until_values("the first restore to land", |values| !restoring(values));
    assert_eq!(app_toasts().pending_untracked().len(), 2);
}

#[test]
fn a_purchase_side_busy_never_switches_the_restore_row_to_restoring() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("pro");
    let restoring = |values: &[String]| values.iter().any(|v| v == "restoring\u{2026}");

    let pro = expect_pro_controller();
    pro.busy.set(true);
    h.pump_once();
    h.pump_once();
    assert!(
        !restoring(&node_values(&h.root)),
        "a purchase is not a restore"
    );

    app_toasts().clear();
    h.tap_label("restore");
    pump_until(&mut h, "the busy toast", || {
        !app_toasts().pending_untracked().is_empty()
    });
    assert_eq!(app_toasts().pending_untracked().len(), 1);
    assert!(!restoring(&node_values(&h.root)), "a refused restore");
    pro.busy.set(false);

    app_toasts().clear();
    h.tap_label("restore");
    pump_until(&mut h, "the restore to land", || {
        !app_toasts().pending_untracked().is_empty()
    });
    assert!(!restoring(&node_values(&h.root)), "released once it lands");
}

const NARROW_SURFACE: Size = Size::new(360.0, 3000.0);

#[test]
fn a_server_rows_chip_never_clips_off_the_narrow_frame() {
    let _g = serial();
    let _ambient = setup();
    let (mut h, _) = with_saved_credential(true);
    let mut long = credential_row(true);
    long.label = "a saved server with a label far too long for a phone".to_string();
    expect_saved_servers()
        .save(long)
        .expect("the mock store never fails");
    h.push_route_floor();
    h.nav.pop();
    h.settle();

    frame_sized(
        &mut h.root,
        &mut h.logic,
        &mut h.state,
        &mut h.tcx,
        NARROW_SURFACE,
    );

    let chips = all_bounds_by_label(&h.root, CREDENTIAL_CHIP);
    assert!(!chips.is_empty(), "the credentialed row renders its chip");
    for rect in &chips {
        assert!(
            rect.x1 <= NARROW_SURFACE.width + EPSILON,
            "the chip's right edge ({:.1}) stays inside the {:.0}px frame: {rect:?}",
            rect.x1,
            NARROW_SURFACE.width,
        );
    }
}

#[derive(Default)]
struct HeldUnlockPrompt {
    entered: AtomicBool,
    released: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl HeldUnlockPrompt {
    fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
        if let Some(waker) = self.waker.lock().unwrap_or_else(|p| p.into_inner()).take() {
            waker.wake();
        }
    }
}

struct HoldUnlock(Arc<HeldUnlockPrompt>);

impl Future for HoldUnlock {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let held = &self.0;
        held.entered.store(true, Ordering::SeqCst);
        if held.released.load(Ordering::SeqCst) {
            return Poll::Ready(());
        }
        *held.waker.lock().unwrap_or_else(|p| p.into_inner()) = Some(cx.waker().clone());
        Poll::Pending
    }
}

struct HeldUnlockVault {
    inner: Arc<MockCredentialService>,
    prompt: Arc<HeldUnlockPrompt>,
}

#[clean_signals::async_trait]
impl CredentialService for HeldUnlockVault {
    async fn store(&self, request: StoreRequest) -> CredentialStatus {
        self.inner.store(request).await
    }

    async fn unlock(&self, request: UnlockRequest) -> UnlockedCredential {
        self.inner.unlock(request).await
    }

    async fn unlock_all(&self, reason: &str, endpoints: &[String]) -> UnlockedKeyring {
        HoldUnlock(Arc::clone(&self.prompt)).await;
        self.inner.unlock_all(reason, endpoints).await
    }

    async fn store_in_vault(
        &self,
        request: StoreRequest,
        keyring: &mut Keyring,
    ) -> CredentialStatus {
        self.inner.store_in_vault(request, keyring).await
    }

    async fn delete_from_vault(
        &self,
        server_key: String,
        keyring: &mut Keyring,
    ) -> Result<(), AppFailure> {
        self.inner.delete_from_vault(server_key, keyring).await
    }

    async fn delete(&self, server_key: String) -> Result<(), AppFailure> {
        self.inner.delete(server_key).await
    }

    async fn reset_vault(&self) -> Result<(), AppFailure> {
        self.inner.reset_vault().await
    }
}

fn held_switch_rig() -> (
    Arc<SavedServersController>,
    KeyringHandle,
    Arc<MockCredentialService>,
    Arc<HeldUnlockPrompt>,
) {
    let connection = muxr::connection::provide_connection_controller();
    let credentials = Arc::new(MockCredentialService::new());
    credentials.seed_vault(&[(CRED_ENDPOINT, CRED_TOKEN)]);
    let prompt = Arc::new(HeldUnlockPrompt::default());
    let held = Arc::new(HeldUnlockVault {
        inner: Arc::clone(&credentials),
        prompt: Arc::clone(&prompt),
    });
    let keyring = KeyringHandle::new();
    let controller = Arc::new(SavedServersController::new(
        Arc::new(MockAuthTokensRepository::seeded()),
        Arc::new(MockSavedServersRepository::with_servers(vec![
            credential_row(true),
        ])),
        held as _,
        keyring.clone(),
        connection,
    ));
    (controller, keyring, credentials, prompt)
}

fn pump_runtime(rounds: usize) {
    let runtime = ReactiveRuntime::get().expect("setup() installed the runtime");
    for _ in 0..rounds {
        runtime.pump_local();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_lock_and_disconnect_during_a_pending_switch_unlock_dials_nothing() {
    let _g = serial();
    let _ambient = setup();
    let (controller, keyring, _credentials, prompt) = held_switch_rig();
    let connection = expect_connection_controller();
    let switched = Rc::new(std::cell::Cell::new(false));

    let landed = Rc::clone(&switched);
    controller.switch_server(
        CRED_ENDPOINT.to_string(),
        Box::new(move || landed.set(true)),
    );
    let deadline = Instant::now() + PUMP_DEADLINE;
    while !prompt.entered.load(Ordering::SeqCst) {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the prompt"
        );
        pump_runtime(1);
    }
    assert!(controller.switching.get_untracked());

    connection.lock_and_disconnect(&keyring);
    prompt.release();
    let deadline = Instant::now() + PUMP_DEADLINE;
    while controller.switching.get_untracked() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for the switch"
        );
        pump_runtime(1);
    }
    pump_runtime(20);

    assert!(
        !keyring.is_unlocked() && keyring.endpoints().is_empty(),
        "the late unlock must not re-open a locked keyring"
    );
    assert!(!connection.connected.get_untracked(), "nothing was dialed");
    assert!(!switched.get(), "…and nothing switched");
    assert!(app_toasts().pending_untracked().is_empty(), "no toast");
}

#[test]
fn a_settings_tap_while_a_dock_unlock_is_in_flight_raises_no_prompt() {
    let _g = serial();
    let _ambient = setup();
    let (controller, keyring, credentials, prompt) = held_switch_rig();
    let dock_ticket = keyring.begin_unlock().expect("nothing in flight yet");

    controller.switch_server(CRED_ENDPOINT.to_string(), Box::new(|| {}));
    pump_runtime(20);

    assert!(
        !prompt.entered.load(Ordering::SeqCst) && credentials.prompts().is_empty(),
        "no second biometric prompt"
    );
    assert!(
        !controller.switching.get_untracked(),
        "…and Settings is idle"
    );
    assert!(!keyring.is_unlocked());
    assert!(app_toasts().pending_untracked().is_empty(), "silent");
    drop(dock_ticket);
}

struct ThemeRig {
    entitlement: Arc<MockEntitlementRepository>,
    pro: Arc<ProController>,
    prefs: Arc<MockPreferencesRepository>,
    selection: Arc<ThemeSelection>,
    controller: AppSettingsController,
}

impl ThemeRig {
    fn launch(stored: &str, entitlement: MockEntitlementRepository) -> Self {
        let entitlement = Arc::new(entitlement);
        let pro = Arc::new(ProController::new(
            Arc::clone(&entitlement) as SharedEntitlementRepository
        ));
        let prefs = Arc::new(MockPreferencesRepository::seeded());
        block_on_theme(prefs.save_theme_id(stored.to_string())).expect("the launch's stored theme");
        let selection = ThemeSelection::install(stored.to_string(), Arc::clone(&pro));
        let controller = AppSettingsController::new(
            Arc::clone(&prefs) as Arc<dyn PreferencesRepository + Send + Sync>,
            Arc::clone(&selection),
        );
        Self {
            entitlement,
            pro,
            prefs,
            selection,
            controller,
        }
    }

    fn stored_theme(&self) -> String {
        self.prefs.snapshot().appearance.theme_id
    }

    fn settle_entitlement(&self, entitlement: Entitlement) {
        self.entitlement.set_entitlement(entitlement);
        block_on_theme(self.pro.refresh());
    }
}

fn block_on_theme<T>(fut: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a current-thread runtime")
        .block_on(fut)
}

#[test]
fn the_default_theme_preference_is_the_catalogues_default_theme() {
    assert_eq!(DEFAULT_THEME_ID, muxr::ui::themes::DEFAULT_THEME_ID);
    assert_eq!(
        Preferences::defaults().appearance.theme_id,
        muxr::ui::themes::DEFAULT_THEME_ID
    );
}

#[test]
fn set_theme_persists_the_choice_and_reads_it_back() {
    let rig = ThemeRig::launch(DEFAULT_THEME_ID, MockEntitlementRepository::free());

    block_on_theme(rig.controller.set_theme("gruvbox-dark".to_string()));

    assert_eq!(rig.stored_theme(), "gruvbox-dark");
    assert_eq!(
        rig.controller.appearance_untracked().theme_id,
        "gruvbox-dark"
    );
    let remounted = AppSettingsController::new(
        Arc::clone(&rig.prefs) as Arc<dyn PreferencesRepository + Send + Sync>,
        Arc::clone(&rig.selection),
    );
    block_on_theme(remounted.refresh());
    assert_eq!(remounted.appearance_untracked().theme_id, "gruvbox-dark");
    assert_eq!(remounted.effective_theme_id(), "gruvbox-dark");
    assert_eq!(rig.selection.installed().as_deref(), Some("gruvbox-dark"));
}

#[test]
fn a_free_install_choosing_a_pro_theme_keeps_the_choice_but_gets_muxr_dark() {
    let rig = ThemeRig::launch(DEFAULT_THEME_ID, MockEntitlementRepository::free());

    block_on_theme(rig.controller.set_theme("dracula".to_string()));

    assert_eq!(rig.controller.effective_theme_id(), "muxr-dark");
    assert_eq!(rig.selection.installed().as_deref(), Some("muxr-dark"));
    assert_eq!(
        rig.stored_theme(),
        "dracula",
        "the choice is never rewritten"
    );
    assert_eq!(rig.controller.appearance_untracked().theme_id, "dracula");
}

#[test]
fn a_launch_installs_the_stored_theme_the_cached_entitlement_allows() {
    let free = ThemeRig::launch("dracula", MockEntitlementRepository::free());
    assert_eq!(free.selection.installed().as_deref(), Some("muxr-dark"));

    let pro = ThemeRig::launch("dracula", MockEntitlementRepository::pro());
    assert_eq!(pro.selection.installed().as_deref(), Some("dracula"));
}

#[test]
fn a_purchase_unlocks_a_stored_pro_theme_and_a_refund_falls_back_to_muxr_dark() {
    let rig = ThemeRig::launch("dracula", MockEntitlementRepository::free());

    rig.settle_entitlement(Entitlement::Pro);
    assert_eq!(rig.selection.installed().as_deref(), Some("dracula"));

    rig.settle_entitlement(Entitlement::Free);
    assert_eq!(rig.selection.installed().as_deref(), Some("muxr-dark"));
    assert_eq!(rig.selection.stored(), "dracula");
}

#[test]
fn an_unsettled_purchase_keeps_a_stored_pro_theme_locked() {
    let rig = ThemeRig::launch("dracula", MockEntitlementRepository::free());

    rig.settle_entitlement(Entitlement::Pending);

    assert_eq!(rig.controller.effective_theme_id(), "muxr-dark");
}

#[test]
fn a_font_change_carries_the_chosen_theme_along() {
    let rig = ThemeRig::launch("gruvbox-dark", MockEntitlementRepository::free());

    let next = AppearancePrefs {
        font_size_px: 14,
        ..rig.controller.appearance_untracked()
    };
    block_on_theme(rig.controller.set_appearance(next));

    assert_eq!(rig.stored_theme(), "gruvbox-dark");
    assert_eq!(rig.selection.installed().as_deref(), Some("gruvbox-dark"));
}

type AppearanceEdit = fn(AppearancePrefs) -> AppearancePrefs;

const APPEARANCE_EDITS: [(&str, AppearanceEdit); 3] = [
    ("font size", |prefs| AppearancePrefs {
        font_size_px: 14,
        ..prefs
    }),
    ("cursor style", |prefs| AppearancePrefs {
        cursor_style: CursorStyle::Bar,
        ..prefs
    }),
    ("font family", |prefs| AppearancePrefs {
        font_family: "Space Mono".to_string(),
        ..prefs
    }),
];

impl ThemeRig {
    fn second_controller(&self) -> AppSettingsController {
        AppSettingsController::new(
            Arc::clone(&self.prefs) as Arc<dyn PreferencesRepository + Send + Sync>,
            Arc::clone(&self.selection),
        )
    }
}

#[test]
fn an_appearance_edit_from_a_stale_controller_keeps_the_theme_another_controller_chose() {
    for (edited, edit) in APPEARANCE_EDITS {
        let rig = ThemeRig::launch(DEFAULT_THEME_ID, MockEntitlementRepository::free());
        let picker = rig.second_controller();
        block_on_theme(rig.controller.refresh());

        block_on_theme(picker.set_theme("gruvbox-dark".to_string()));
        let next = edit(rig.controller.appearance_untracked());
        block_on_theme(rig.controller.set_appearance(next));

        assert_eq!(
            rig.prefs.snapshot().appearance,
            AppearancePrefs {
                theme_id: "gruvbox-dark".to_string(),
                ..edit(Preferences::defaults().appearance)
            },
            "the {edited} is saved and the stored theme is the picker's"
        );
        assert_eq!(
            rig.selection.installed().as_deref(),
            Some("gruvbox-dark"),
            "{edited}"
        );
        assert_eq!(
            rig.controller.effective_theme_id(),
            "gruvbox-dark",
            "{edited}"
        );
        assert_eq!(
            rig.controller.appearance_untracked().theme_id,
            "gruvbox-dark",
            "the {edited} writer's signal holds the stored theme"
        );
    }
}

#[test]
fn a_theme_pick_from_a_stale_controller_keeps_the_fonts_and_cursor_another_controller_saved() {
    let rig = ThemeRig::launch(DEFAULT_THEME_ID, MockEntitlementRepository::free());
    let picker = rig.second_controller();
    block_on_theme(rig.controller.refresh());
    block_on_theme(picker.refresh());

    let edited = APPEARANCE_EDITS
        .iter()
        .fold(rig.controller.appearance_untracked(), |prefs, (_, edit)| {
            edit(prefs)
        });
    block_on_theme(rig.controller.set_appearance(edited.clone()));
    block_on_theme(picker.set_theme("gruvbox-dark".to_string()));

    assert_eq!(
        rig.prefs.snapshot().appearance,
        AppearancePrefs {
            theme_id: "gruvbox-dark".to_string(),
            ..edited
        }
    );
    assert_eq!(rig.selection.installed().as_deref(), Some("gruvbox-dark"));
    assert_eq!(picker.appearance_untracked().theme_id, "gruvbox-dark");
}

#[test]
fn the_composition_root_publishes_the_theme_selection_at_the_default() {
    let _g = serial();
    let _ambient = setup();
    let _state = MuxrApp.init();

    let selection = muxr::features::settings::di::expect_theme_selection();
    assert_eq!(selection.stored(), DEFAULT_THEME_ID);
    assert_eq!(selection.installed().as_deref(), Some(DEFAULT_THEME_ID));
}

impl Harness {
    fn theme() -> Self {
        Self::theme_seeded(|| {})
    }

    fn theme_seeded(seed: impl FnOnce()) -> Self {
        let mut harness = Self::mount_page(Page::Theme, seed);
        harness.await_preferences();
        harness
    }
}

/// A theme picker node: a family heading or a theme row, in tree order.
#[derive(Debug, PartialEq)]
enum Listed {
    Family(String),
    Theme(String),
}

fn theme_listing(h: &Harness) -> Vec<Listed> {
    h.root
        .semantics()
        .nodes
        .iter()
        .filter_map(|(_, node)| {
            let label = node.label()?.to_string();
            match node.role() {
                Role::Heading => Some(Listed::Family(label)),
                Role::Button if label != THEME_CREDITS_LABEL => Some(Listed::Theme(label)),
                _ => None,
            }
        })
        .collect()
}

fn theme_row_value(h: &Harness, name: &str) -> String {
    h.root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some(name))
        .map(|(_, node)| node.value().unwrap_or_default().to_string())
        .unwrap_or_else(|| panic!("no theme row {name:?}: {:?}", theme_listing(h)))
}

fn row_marks(h: &Harness, name: &str) -> Vec<String> {
    theme_row_value(h, name)
        .split(", ")
        .filter(|mark| !mark.is_empty())
        .map(str::to_string)
        .collect()
}

fn wears_pro_tag(h: &Harness, name: &str) -> bool {
    row_marks(h, name).iter().any(|mark| mark == PRO_TAG_LABEL)
}

fn is_current(h: &Harness, name: &str) -> bool {
    row_marks(h, name)
        .iter()
        .any(|mark| mark == CURRENT_THEME_VALUE)
}

fn selected_tab(h: &Harness) -> Vec<String> {
    h.root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Tab && node.is_selected() == Some(true))
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect()
}

fn stored_theme_id() -> String {
    let repository = expect_preferences_repository();
    block_on_theme(async move {
        repository
            .load_preferences()
            .await
            .expect("the mock store never fails a load")
            .appearance
            .theme_id
    })
}

fn installed_theme_id() -> Option<String> {
    expect_theme_selection().installed()
}

/// Stores a choice through the app's own selection, as an earlier visit to the picker would.
fn choose_theme(id: &str) {
    let controller =
        AppSettingsController::new(expect_preferences_repository(), expect_theme_selection());
    block_on_theme(controller.set_theme(id.to_string()));
}

fn grant_pro_at_launch() {
    set_store_entitlement(Entitlement::Pro);
}

fn set_store_entitlement(entitlement: Entitlement) {
    mock_entitlement()
        .expect("tests/support opted this process into the mock")
        .set_entitlement(entitlement);
}

fn refresh_entitlement(h: &mut Harness, entitlement: Entitlement) {
    set_store_entitlement(entitlement);
    let pro = expect_pro_controller();
    spawn_local(async move { pro.refresh().await });
    await_entitlement(h, entitlement);
}

fn await_entitlement(h: &mut Harness, entitlement: Entitlement) {
    pump_until(h, "the entitlement refresh to land", || {
        let pro = expect_pro_controller();
        pro.entitlement.get_untracked() == entitlement && pro.resolved.get_untracked()
    });
    h.settle();
}

/// By role: a family heading can carry the same name as its one theme, as Dracula's does.
fn tap_theme(h: &mut Harness, name: &str) {
    let row = h
        .root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some(name))
        .and_then(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("no theme row {name:?}: {:?}", theme_listing(h)));
    h.tap(Point::new((row.x0 + row.x1) / 2.0, (row.y0 + row.y1) / 2.0));
    h.pump_once();
    h.settle();
}

fn tap_tab(h: &mut Harness, label: &str) {
    select_segment(h, label);
    h.settle();
}

fn await_installed(h: &mut Harness, id: &str) {
    pump_until(h, "the theme to install", || {
        installed_theme_id().as_deref() == Some(id)
    });
    h.settle();
}

fn position_of(values: &[String], wanted: &str) -> usize {
    values
        .iter()
        .position(|v| v == wanted)
        .unwrap_or_else(|| panic!("{wanted:?} is not on screen: {values:?}"))
}

#[test]
fn the_appearance_group_opens_with_the_theme_row_naming_the_installed_theme() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::app();

    let values = node_values(&h.root);
    let group = position_of(&values, "APPEARANCE");
    assert_eq!(
        values.get(group + 1).map(String::as_str),
        Some(THEME_LABEL),
        "{values:?}"
    );
    assert_eq!(
        values.get(group + 2).map(String::as_str),
        Some("Muxr Dark"),
        "{values:?}"
    );
    assert!(
        position_of(&values, "font family") < group,
        "terminal comes first: {values:?}"
    );
}
#[test]
fn the_theme_row_names_the_effective_theme_once_the_stored_one_is_locked() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::app_seeded(grant_pro_at_launch);
    await_entitlement(&mut h, Entitlement::Pro);
    choose_theme("dracula");
    h.pump_until_values("the theme row to name Dracula", |values| {
        values.iter().any(|v| v == "Dracula")
    });

    refresh_entitlement(&mut h, Entitlement::Free);

    let values = node_values(&h.root);
    assert!(
        values.iter().any(|v| v == "Muxr Dark") && !values.iter().any(|v| v == "Dracula"),
        "{values:?}"
    );
    assert_eq!(stored_theme_id(), "dracula", "the choice itself is kept");
}

#[test]
fn the_theme_page_lists_every_theme_once_under_its_own_tab_and_family_with_muxr_first() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme();
    let catalogue = all_themes();

    for (tab, mode) in [(DARK_TAB, ThemeMode::Dark), (LIGHT_TAB, ThemeMode::Light)] {
        tap_tab(&mut h, tab);
        assert_eq!(selected_tab(&h), vec![tab.to_string()]);
        let listing = theme_listing(&h);
        assert_eq!(
            listing.first(),
            Some(&Listed::Family("Muxr".to_string())),
            "{tab}"
        );

        let mut heading: Option<String> = None;
        let mut families: Vec<String> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for entry in &listing {
            match entry {
                Listed::Family(family) => {
                    families.push(family.clone());
                    heading = Some(family.clone());
                }
                Listed::Theme(name) => {
                    let info = catalogue
                        .iter()
                        .find(|info| info.name == name)
                        .unwrap_or_else(|| panic!("{name} is not in the catalogue"));
                    assert_eq!(info.mode, mode, "{name} sits on the {tab} tab");
                    assert_eq!(heading.as_deref(), Some(info.family), "{name}'s heading");
                    names.push(name.clone());
                }
            }
        }

        let mut catalogue_families: Vec<String> = Vec::new();
        for info in catalogue.iter().filter(|info| info.mode == mode) {
            if !catalogue_families
                .iter()
                .any(|family| family == info.family)
            {
                catalogue_families.push(info.family.to_string());
            }
        }
        assert_eq!(
            families, catalogue_families,
            "{tab}: one heading per family"
        );
        let mut expected: Vec<String> = catalogue
            .iter()
            .filter(|info| info.mode == mode)
            .map(|info| info.name.to_string())
            .collect();
        expected.sort();
        names.sort();
        assert_eq!(names, expected, "{tab}: every theme of the mode, once");
    }
}

#[test]
fn the_theme_page_links_the_theme_credits_under_its_list() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme();

    h.tap_label(THEME_CREDITS_LABEL);
    h.settle();

    assert_eq!(
        current_path(&h).as_deref(),
        Some("/settings/app/theme-credits")
    );
}

#[test]
fn the_theme_page_opens_on_the_tab_of_the_installed_theme() {
    let _g = serial();
    let _ambient = setup();
    let dark = Harness::theme();
    assert_eq!(selected_tab(&dark), vec![DARK_TAB.to_string()]);
    drop(dark);

    let light = Harness::theme_seeded(|| choose_theme(MUXR_LIGHT_ID));
    assert_eq!(installed_theme_id().as_deref(), Some(MUXR_LIGHT_ID));
    assert_eq!(selected_tab(&light), vec![LIGHT_TAB.to_string()]);
    assert!(is_current(&light, "Muxr Light"));
}

#[test]
fn tapping_a_free_theme_persists_and_installs_it_and_the_page_stays_open() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme();
    assert!(is_current(&h, "Muxr Dark"));

    tap_theme(&mut h, "Gruvbox Dark");
    await_installed(&mut h, "gruvbox-dark");

    assert_eq!(stored_theme_id(), "gruvbox-dark");
    assert_eq!(h.depth(), 1, "the page stays open");
    assert!(is_current(&h, "Gruvbox Dark"));
    assert!(!is_current(&h, "Muxr Dark"), "one check mark");
}

#[test]
fn the_chosen_tab_survives_the_rebuilds_an_install_and_an_entitlement_change_trigger() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme();

    tap_tab(&mut h, LIGHT_TAB);
    tap_theme(&mut h, "Muxr Light");
    await_installed(&mut h, MUXR_LIGHT_ID);
    assert_eq!(selected_tab(&h), vec![LIGHT_TAB.to_string()]);

    tap_tab(&mut h, DARK_TAB);
    tap_theme(&mut h, "Gruvbox Dark");
    await_installed(&mut h, "gruvbox-dark");
    tap_tab(&mut h, LIGHT_TAB);
    refresh_entitlement(&mut h, Entitlement::Pro);

    assert_eq!(
        selected_tab(&h),
        vec![LIGHT_TAB.to_string()],
        "the light tab holds although the installed theme is dark"
    );
}

#[test]
fn on_a_free_entitlement_a_locked_theme_wears_the_pro_tag_and_its_tap_opens_the_themes_paywall() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme();
    await_entitlement(&mut h, Entitlement::Free);

    assert!(wears_pro_tag(&h, "Dracula"));
    assert!(wears_pro_tag(&h, "Catppuccin Mocha"));
    assert!(
        !wears_pro_tag(&h, "Gruvbox Dark"),
        "a free theme is never tagged"
    );
    assert!(!wears_pro_tag(&h, "Muxr Dark"));

    tap_theme(&mut h, "Dracula");

    assert_eq!(h.depth(), 2, "the paywall is pushed");
    let values = node_values(&h.root);
    assert!(
        position_of(&values, ALL_THEMES_COPY) < position_of(&values, "Multiple servers"),
        "raised for themes, so all themes leads: {values:?}"
    );
    assert_eq!(stored_theme_id(), MUXR_DARK_ID, "nothing was chosen");
    assert_eq!(installed_theme_id().as_deref(), Some(MUXR_DARK_ID));
}

#[test]
fn a_purchase_from_the_theme_paywall_lifts_the_tags_but_installs_nothing_until_the_next_tap() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme();
    await_entitlement(&mut h, Entitlement::Free);
    tap_theme(&mut h, "Dracula");
    h.pump_until_shown("the offer", |h| {
        node_labels(&h.root)
            .iter()
            .any(|l| l.starts_with("Upgrade"))
    });

    let upgrade = node_labels(&h.root)
        .into_iter()
        .find(|l| l.starts_with("Upgrade"))
        .expect("the offer's button");
    h.tap_label(&upgrade);
    pump_until(&mut h, "the purchase to grant Pro", || {
        expect_pro_controller().entitlement.get_untracked() == Entitlement::Pro
    });
    h.flush();

    assert_eq!(h.depth(), 1, "the paywall closed");
    assert!(!wears_pro_tag(&h, "Dracula"));
    assert_eq!(
        stored_theme_id(),
        MUXR_DARK_ID,
        "the purchase picked nothing"
    );
    assert_eq!(installed_theme_id().as_deref(), Some(MUXR_DARK_ID));

    tap_theme(&mut h, "Dracula");
    await_installed(&mut h, "dracula");
    assert_eq!(stored_theme_id(), "dracula");
}

#[test]
fn with_pro_no_theme_wears_the_tag_and_a_pro_theme_installs_on_tap() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme_seeded(grant_pro_at_launch);
    await_entitlement(&mut h, Entitlement::Pro);

    for mode_tab in [DARK_TAB, LIGHT_TAB] {
        tap_tab(&mut h, mode_tab);
        let tagged: Vec<String> = theme_listing(&h)
            .into_iter()
            .filter_map(|entry| match entry {
                Listed::Theme(name) => Some(name),
                Listed::Family(_) => None,
            })
            .filter(|name| wears_pro_tag(&h, name))
            .collect();
        assert!(tagged.is_empty(), "{mode_tab}: {tagged:?}");
    }

    tap_tab(&mut h, DARK_TAB);
    tap_theme(&mut h, "Dracula");
    await_installed(&mut h, "dracula");

    assert_eq!(h.depth(), 1, "no paywall");
    assert_eq!(stored_theme_id(), "dracula");
    assert!(is_current(&h, "Dracula"));
}

#[test]
fn a_stored_pro_theme_on_a_free_entitlement_keeps_its_tag_while_the_check_sits_on_muxr_dark() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme_seeded(grant_pro_at_launch);
    await_entitlement(&mut h, Entitlement::Pro);
    tap_theme(&mut h, "Dracula");
    await_installed(&mut h, "dracula");

    refresh_entitlement(&mut h, Entitlement::Free);

    assert_eq!(stored_theme_id(), "dracula");
    assert_eq!(installed_theme_id().as_deref(), Some(MUXR_DARK_ID));
    assert!(is_current(&h, "Muxr Dark"));
    assert!(!is_current(&h, "Dracula"));
    assert!(wears_pro_tag(&h, "Dracula"));
}

#[test]
fn a_locked_tap_while_the_store_has_not_answered_asks_again_instead_of_upselling() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::theme();
    await_entitlement(&mut h, Entitlement::Free);
    let store = mock_entitlement().expect("tests/support opted this process into the mock");
    expect_pro_controller().resolved.set(false);
    store.fail_next_refresh(AppFailure::Network("store unreachable".to_string()));
    h.settle();
    let asked = store.refresh_calls();
    app_toasts().clear();

    assert!(wears_pro_tag(&h, "Dracula"), "unusable, so still tagged");
    tap_theme(&mut h, "Dracula");
    pump_until(&mut h, "the store to be asked again", || {
        store.refresh_calls() > asked
    });
    h.settle();

    assert_eq!(h.depth(), 1, "no paywall while the entitlement is unknown");
    assert_eq!(store.refresh_calls(), asked + 1);
    assert!(
        !expect_pro_controller().resolved.get_untracked(),
        "the store failed again"
    );
    assert!(
        app_toasts()
            .pending_untracked()
            .iter()
            .any(|toast| toast == CHECKING_PRO_TOAST),
        "{:?}",
        app_toasts().pending_untracked()
    );
    assert_eq!(stored_theme_id(), MUXR_DARK_ID);
    assert_eq!(installed_theme_id().as_deref(), Some(MUXR_DARK_ID));
}

fn credits() -> Harness {
    Harness::mount_page(Page::ThemeCredits, || {})
}

#[test]
fn the_theme_credits_row_counts_the_community_themes_and_leaves_out_muxrs_own() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::section("about");

    let community = all_themes()
        .iter()
        .filter(|info| info.family != "Muxr")
        .count();
    assert!(community > 0);
    assert_eq!(community_themes().len(), community);
    let values = node_values(&h.root);
    assert_eq!(
        value_after(&values, "theme credits"),
        format!("{community} themes, open-source licences"),
        "{values:?}"
    );
}

#[test]
fn tapping_the_theme_credits_row_pushes_the_notices_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::section("about");

    h.tap_value("theme credits");
    h.settle();

    assert_eq!(h.depth(), 2, "the notices are pushed as their own page");
}

#[test]
fn the_theme_credits_page_lists_every_community_family_with_its_licence_and_host() {
    let _g = serial();
    let _ambient = setup();
    let h = credits();

    let values = node_values(&h.root);
    let families = credit_families();
    assert!(!families.is_empty());
    for family in &families {
        assert_eq!(
            value_after(&values, family.name),
            format!("{} \u{b7} {}", family.licence, family.hosts),
            "{}",
            family.name
        );
    }
    assert!(!values.iter().any(|v| v == "Muxr"), "{values:?}");
}

#[test]
fn the_theme_credits_page_prints_the_bundled_licence_texts_without_fence_markers() {
    let _g = serial();
    let _ambient = setup();
    let h = credits();

    let values = node_values(&h.root);
    for wanted in ["MIT License", "Apache License"] {
        assert!(
            values.iter().any(|v| v.contains(wanted)),
            "{wanted:?} is shown among {} values",
            values.len()
        );
    }
    assert!(!values.iter().any(|v| v.lines().any(|line| line == "```")));
}

#[test]
fn the_theme_credits_page_shows_the_notice_headings_as_headings() {
    let _g = serial();
    let _ambient = setup();
    let h = credits();

    let headings: Vec<String> = h
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Heading)
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect();
    for wanted in ["Theme credits", "Licence texts"] {
        assert!(
            headings.iter().any(|h| h == wanted),
            "{wanted}: {headings:?}"
        );
    }
}

mod workbench_settings {
    use super::*;

    use std::sync::OnceLock;

    use frust::authoring::WindowInsets;
    use muxr::features::settings::di::workbench_prefs_handle;
    use muxr::features::settings::presentation::app_pages::{
        SHOW_ALL_PANES_LABEL, SHOW_ALL_PANES_VALUE,
    };
    use muxr::routes::{
        APP_SETTINGS_ROUTE as APP_ROUTE, SETTINGS_ROUTE, THEME_ROUTE, settings_section_location,
    };

    const FULL: Size = Size::new(1_194.0, 834.0);
    const PORTRAIT: Size = Size::new(834.0, 1_194.0);
    const DEADLINE: Duration = Duration::from_secs(5);
    const APP_SECTIONS: [&str; 7] = [
        "terminal",
        "appearance",
        "size and spacing",
        "behaviour",
        "muxr pro",
        "saved servers",
        "about",
    ];
    const SERVER_SECTIONS: [&str; 2] = ["connection", "auth tokens"];
    const LOCK_SECTION: &str = "lock & disconnect";

    fn spend_cold_start() {
        static SPENT: OnceLock<()> = OnceLock::new();
        SPENT.get_or_init(|| {
            let mut throwaway = MuxrApp.init();
            let _ = MuxrApp.build(&mut throwaway);
        });
    }

    fn app_at(key: &str) -> String {
        settings_section_location(APP_ROUTE, key)
    }

    fn server_at(key: &str) -> String {
        settings_section_location(SETTINGS_ROUTE, key)
    }

    struct Wb {
        root: RenderRoot<AppState, AnyView<AppState>>,
        logic: Logic,
        state: AppState,
        tcx: TextContext,
        size: Size,
    }

    impl Wb {
        fn mount(size: Size) -> Self {
            spend_cold_start();
            support::reprovide_metrics(WindowMetrics::new(size, 1.0, WindowInsets::default()));
            let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
            root.set_theme(Box::new(frust_glyph::baseline()));
            let mut wb = Wb {
                root,
                logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
                state: MuxrApp.init(),
                tcx: TextContext::new(),
                size,
            };
            support::set_workbench(true);
            wb.settle();
            wb
        }

        fn on_cred(size: Size) -> Self {
            let mut wb = Wb::mount(size);
            let mut row = credential_row(true);
            row.token_name = Some(SEEDED_TOKENS[1].to_string());
            expect_saved_servers()
                .save(row)
                .expect("the mock store never fails");
            expect_connection_controller().connect(connected_to_cred());
            wb.settle();
            wb.push("/sessions");
            wb
        }

        fn connected(size: Size) -> Self {
            let mut wb = Wb::mount(size);
            expect_connection_controller().connect(mock_target(TrustMode::System));
            wb.settle();
            wb.push("/sessions");
            wb
        }

        fn settle(&mut self) {
            settle_sized(
                &mut self.root,
                &mut self.logic,
                &mut self.state,
                &mut self.tcx,
                self.size,
            );
        }

        fn pump(&mut self) {
            let runtime = ReactiveRuntime::get().expect("the reactive runtime is installed");
            for _ in 0..4 {
                runtime.pump_local();
                std::thread::sleep(Duration::from_millis(1));
                self.settle();
            }
        }

        fn push(&mut self, location: &str) {
            app_nav().push(location);
            self.settle();
            self.pump();
        }

        fn switch(&mut self, location: &str) {
            app_nav().switch_leaf(location);
            self.settle();
            self.pump();
        }

        fn until(&mut self, what: &str, done: impl Fn(&Wb) -> bool) {
            let deadline = Instant::now() + DEADLINE;
            while !done(self) {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {what}; on screen: {}",
                    self.digest()
                );
                self.pump();
            }
        }

        fn texts(&self) -> Vec<String> {
            let mut texts = node_labels(&self.root);
            texts.extend(node_values(&self.root));
            texts
        }

        fn digest(&self) -> String {
            let joined = self.texts().join(" | ");
            joined.chars().take(1_200).collect()
        }

        fn shows(&self, text: &str) -> bool {
            self.texts().iter().any(|t| t == text)
        }

        fn tap_label(&mut self, label: &str) {
            let at = node_center_by_label(&self.root, label)
                .or_else(|| node_centers_by_value(&self.root, label).first().copied())
                .unwrap_or_else(|| panic!("nothing labelled {label:?}: {}", self.digest()));
            tap(&mut self.root, &mut self.state, at);
            self.settle();
            self.pump();
        }

        fn scroll_button_into_view(&mut self, label: &str) {
            let position = Point::new(self.size.width * 0.7, self.size.height / 2.0);
            for _ in 0..80 {
                let seen = self
                    .root
                    .semantics()
                    .nodes
                    .iter()
                    .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
                    .and_then(|(_, node)| node.bounds());
                if seen.is_some_and(|b| b.y0 > 120.0 && b.y1 < self.size.height - 40.0) {
                    return;
                }
                let delta = ScrollDelta::Lines(0.0, 3.0);
                self.root
                    .event(&mut self.state, &InputEvent::Scroll { position, delta });
                self.settle();
            }
            panic!("never scrolled {label:?} into view: {}", self.digest());
        }

        fn tap_button(&mut self, label: &str) {
            self.scroll_button_into_view(label);
            let at = self
                .root
                .semantics()
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
                .and_then(|(_, node)| node.bounds())
                .map(|b| Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
                .unwrap_or_else(|| panic!("no button {label:?}: {}", self.digest()));
            self.tap_at(at);
        }

        fn tap_segment(&mut self, label: &str) {
            let update = self.root.semantics();
            let named = update
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::Tab && node.label() == Some(label))
                .and_then(|(_, node)| node.bounds())
                .unwrap_or_else(|| panic!("no segment {label:?}: {}", self.digest()));
            let tabs: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::Tab && node.bounds() == Some(named))
                .collect();
            let at = tabs
                .iter()
                .position(|(_, node)| node.label() == Some(label))
                .expect("the segment is among its siblings");
            let share = (at as f64 * 2.0 + 1.0) / (tabs.len() as f64 * 2.0);
            self.tap_at(Point::new(
                named.x0 + (named.x1 - named.x0) * share,
                (named.y0 + named.y1) / 2.0,
            ));
        }

        fn tap_at(&mut self, at: Point) {
            tap(&mut self.root, &mut self.state, at);
            self.settle();
            self.pump();
        }

        fn bounds(&self, label: &str) -> Rect {
            self.root
                .semantics()
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(label) || node.value() == Some(label))
                .and_then(|(_, node)| node.bounds())
                .unwrap_or_else(|| panic!("no bounds for {label:?}: {}", self.digest()))
        }

        fn selected_sections(&self) -> Vec<String> {
            self.root
                .semantics()
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::Button && node.is_selected() == Some(true))
                .filter_map(|(_, node)| node.label().map(str::to_string))
                .collect()
        }

        fn listed(&self, title: &str) -> bool {
            self.root
                .semantics()
                .nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Button && node.label() == Some(title))
        }
    }

    fn stored() -> Preferences {
        let prefs = expect_preferences_repository();
        block_on_theme(async move {
            prefs
                .load_preferences()
                .await
                .expect("the mock store never fails a load")
        })
    }

    const PANE_SIDE_INSET: f64 = 28.0;
    const PANE_HEADER_GAP: f64 = 12.0;

    /// The card raised for the mock rig's blocked agent, when it shows (not every band shows it).
    fn area(b: &Rect) -> f64 {
        (b.x1 - b.x0) * (b.y1 - b.y0)
    }

    fn detail_pane(wb: &Wb) -> Rect {
        wb.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::ScrollView)
            .filter_map(|(_, node)| node.bounds())
            .filter(|b| b.y0 >= 56.0 && (b.x1 - wb.size.width).abs() < 0.5)
            .max_by(|a, b| area(a).total_cmp(&area(b)))
            .expect("the detail pane scrolls")
    }

    fn smallest_around(wb: &Wb, role: Role, inner: Rect) -> Rect {
        wb.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == role)
            .filter_map(|(_, node)| node.bounds())
            .filter(|b| {
                b.x0 <= inner.x0 && b.x1 >= inner.x1 && b.y0 <= inner.y0 && b.y1 >= inner.y1
            })
            .min_by(|a, b| area(a).total_cmp(&area(b)))
            .expect("a container surrounds it")
    }

    fn assert_inset(inner: Rect, pane: Rect, what: &str) {
        assert!(
            inner.x0 >= pane.x0 + PANE_SIDE_INSET && inner.x1 <= pane.x1 - PANE_SIDE_INSET,
            "{what} {inner:?} is not inset {PANE_SIDE_INSET} inside {pane:?}"
        );
    }

    #[test]
    fn the_connection_card_sits_inside_the_detail_pane_under_a_gap() {
        let _g = serial();
        let _ambient = setup();
        for size in [FULL, PORTRAIT] {
            let mut wb = Wb::connected(size);
            wb.push(&server_at("connection"));
            let pane = detail_pane(&wb);
            let card = smallest_around(&wb, Role::GenericContainer, wb.bounds("Certificate"));
            assert_inset(card, pane, "the card");
            assert!(
                card.y0 - pane.y0 >= PANE_HEADER_GAP,
                "{size:?}: the card {card:?} is too close under the header of {pane:?}"
            );
        }
    }

    #[test]
    fn the_forget_row_is_inset_like_the_connection_card() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::on_cred(FULL);
        wb.push(&server_at("connection"));
        let pane = detail_pane(&wb);
        let card = smallest_around(&wb, Role::GenericContainer, wb.bounds("Certificate"));
        let label = text_bounds(&wb, "forget server");
        let value = text_bounds(&wb, "remove the profile and its credential");
        assert_inset(label, pane, "the forget row's label");
        let inset = 2.0 * 28.0;
        assert!(
            label.x0 >= card.x0 + inset && value.x1 <= card.x1 - 28.0,
            "the forget row's text {label:?} {value:?} is not inset like the card {card:?}"
        );
    }

    #[test]
    fn the_section_list_names_every_section_and_the_selection_follows_navigation() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.push(APP_ROUTE);
        for title in APP_SECTIONS.iter().chain(SERVER_SECTIONS.iter()) {
            assert!(wb.listed(title), "{title}: {}", wb.digest());
        }
        assert!(
            !wb.shows("SETTINGS") && !wb.shows("settings"),
            "no list header under the page bar: {}",
            wb.digest()
        );
        assert_eq!(wb.selected_sections(), ["terminal"]);

        wb.switch(&app_at("behaviour"));
        assert_eq!(wb.selected_sections(), ["behaviour"]);
        wb.switch(&server_at("lock"));
        assert_eq!(wb.selected_sections(), ["connection"]);
        assert!(!wb.listed(LOCK_SECTION), "{}", wb.digest());
        wb.switch(TOKENS_ROUTE);
        assert_eq!(wb.selected_sections(), ["auth tokens"]);
        wb.switch(&server_at("connection"));
        assert_eq!(wb.selected_sections(), ["connection"]);
        wb.switch(THEME_ROUTE);
        assert_eq!(wb.selected_sections(), ["appearance"]);
    }

    #[test]
    fn the_multiplexers_detail_opens_beside_the_list_and_goes_back_to_the_connection() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&server_at("connection"));

        wb.tap_label("Multiplexers");
        wb.until("the session count", |wb| wb.shows("2 sessions"));
        assert!(wb.shows("0.44.3"), "{}", wb.digest());
        assert!(!wb.shows("Address"), "{}", wb.digest());
        assert_eq!(wb.selected_sections(), ["connection"]);
        assert_eq!(app_nav().inner_stack_for_tests().len(), 2);

        wb.tap_label("\u{2039} Back");
        wb.until("the connection rows", |wb| wb.shows("Address"));
        assert!(!wb.shows("2 sessions"), "{}", wb.digest());
    }

    #[test]
    fn the_phone_bar_is_titled_with_the_saved_label() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::on_cred(Size::new(402.0, 874.0));
        wb.push(SETTINGS_ROUTE);
        assert!(wb.shows(CRED_LABEL), "{}", wb.digest());
        assert!(!wb.shows("server settings"), "{}", wb.digest());
    }

    #[test]
    fn a_tap_on_a_section_opens_its_route() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.push(APP_ROUTE);
        wb.tap_label("auth tokens");
        wb.until("the tokens section", |wb| {
            wb.selected_sections() == ["auth tokens"]
        });
        let stack = app_nav().inner_stack_for_tests();
        assert!(
            stack
                .last()
                .is_some_and(|top| top.starts_with(TOKENS_ROUTE)),
            "{stack:?}"
        );
    }

    fn text_inputs(wb: &Wb) -> Vec<Point> {
        wb.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::TextInput)
            .filter_map(|(_, node)| node.bounds())
            .map(|b| Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
            .collect()
    }

    fn type_text(wb: &mut Wb, text: &str) {
        for c in text.chars() {
            wb.root.event(&mut wb.state, &char_key(&c.to_string()));
        }
        wb.settle();
    }

    #[test]
    fn each_section_shows_its_key_rows() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        let cases: [(String, &[&str]); 10] = [
            (
                app_at("terminal"),
                &[
                    "font family",
                    "JetBrains Mono",
                    "font size",
                    "or pinch in a pane",
                    "12 px",
                    "cursor style",
                    "Block",
                    "Underline",
                    "Bar",
                ],
            ),
            (
                app_at("appearance"),
                &["theme", "Muxr Dark", "brightness", "Dark", "Light"],
            ),
            (
                app_at("spacing"),
                &["pane spacing", "pane padding", "12 px", "6 px", "htop"],
            ),
            (
                app_at("behaviour"),
                &[
                    "layout refresh",
                    "how often the session list is polled",
                    "1s",
                    "3s",
                    "5s",
                    "10s",
                    "bell notifications",
                    "Touch feedback",
                    SHOW_ALL_PANES_LABEL,
                ],
            ),
            (app_at("pro"), &["plan", "Free", "Restore purchases"]),
            (
                app_at("servers"),
                &["Home rig", "zelli", "herdr staging", "add server"],
            ),
            (
                app_at("about"),
                &["version", "getting started", "theme credits"],
            ),
            (
                server_at("connection"),
                &[
                    "mock.example:7777",
                    "connected \u{b7} 36ms",
                    "Address",
                    "Certificate",
                    "public CA",
                    "muxrd",
                    "Multiplexers",
                ],
            ),
            (
                TOKENS_ROUTE.to_string(),
                &["+ new token", "name", "scope", "created", "filter tokens"],
            ),
            (server_at("lock"), &["Lock & disconnect"]),
        ];
        for (location, wanted) in cases {
            wb.switch(&location);
            for text in wanted {
                assert!(wb.shows(text), "{location} {text}: {}", wb.digest());
            }
        }
    }

    #[test]
    fn the_font_size_stepper_stops_at_its_bounds_and_writes_each_step() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("terminal"));
        let spin = |wb: &Wb| {
            wb.root
                .semantics()
                .nodes
                .iter()
                .find(|(_, node)| node.role() == Role::SpinButton)
                .and_then(|(_, node)| node.bounds())
                .expect("the stepper")
        };
        let plus = |wb: &Wb| {
            let b = spin(wb);
            Point::new(b.x1 - 14.0, (b.y0 + b.y1) / 2.0)
        };
        let minus = |wb: &Wb| {
            let b = spin(wb);
            Point::new(b.x0 + 14.0, (b.y0 + b.y1) / 2.0)
        };
        let size = || stored().appearance.font_size_px;
        let start = size();
        let at = plus(&wb);
        wb.tap_at(at);
        wb.until("the step up", |_| size() == start + 1);
        let at = minus(&wb);
        wb.tap_at(at);
        wb.until("the step down", |_| size() == start);

        for (edge, tap_minus) in [(10_u32, true), (24_u32, false)] {
            let prefs = AppearancePrefs {
                font_size_px: edge,
                ..stored().appearance
            };
            let repository = expect_preferences_repository();
            block_on_theme(async move { repository.save_appearance(prefs).await })
                .expect("the mock store never fails");
            wb.switch(&app_at("behaviour"));
            wb.switch(&app_at("terminal"));
            wb.until("the stored size", |wb| wb.shows(&format!("{edge} px")));
            let at = if tap_minus { minus(&wb) } else { plus(&wb) };
            wb.tap_at(at);
            wb.pump();
            assert_eq!(size(), edge, "the stepper holds at {edge}px");
        }
    }

    #[test]
    fn the_pane_spacing_stepper_walks_in_twos_persists_and_holds_at_zero() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("spacing"));
        assert!(wb.shows("pane spacing"), "{}", wb.digest());
        assert!(wb.shows("space between pane frames; applies to the tablet layout"));
        let gap = || stored().appearance.pane_gap_px;
        assert_eq!(gap(), 12, "the design's spacing until it is changed");
        a_px_stepper_walks_in_twos_and_holds_at_zero(&mut wb, 0, &gap, |prefs| AppearancePrefs {
            pane_gap_px: 0,
            ..prefs
        });
        assert_eq!(stored().appearance.pane_inset_px, 6);
    }

    #[test]
    fn the_pane_padding_stepper_walks_in_twos_and_leaves_the_spacing_alone() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("spacing"));
        assert!(wb.shows("pane padding"), "{}", wb.digest());
        assert!(wb.shows("space inside each pane frame; applies to the tablet layout"));
        let padding = || stored().appearance.pane_inset_px;
        assert_eq!(padding(), 6);
        a_px_stepper_walks_in_twos_and_holds_at_zero(&mut wb, 1, &padding, |prefs| {
            AppearancePrefs {
                pane_inset_px: 0,
                ..prefs
            }
        });
        assert_eq!(stored().appearance.pane_gap_px, 12);
    }

    /// Steps the `nth` stepper up, back down, and then below the zero that `zeroed` stores.
    fn a_px_stepper_walks_in_twos_and_holds_at_zero(
        wb: &mut Wb,
        nth: usize,
        value: &dyn Fn() -> u32,
        zeroed: AppearanceEdit,
    ) {
        let ends = |wb: &Wb| {
            let b = wb
                .root
                .semantics()
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == Role::SpinButton)
                .filter_map(|(_, node)| node.bounds())
                .nth(nth)
                .expect("the stepper");
            let middle = (b.y0 + b.y1) / 2.0;
            (
                Point::new(b.x0 + 14.0, middle),
                Point::new(b.x1 - 14.0, middle),
            )
        };
        let start = value();
        let (_, plus) = ends(wb);
        wb.tap_at(plus);
        wb.until("the step up", |_| value() == start + 2);
        let (minus, _) = ends(wb);
        wb.tap_at(minus);
        wb.until("the step down", |_| value() == start);

        let repository = expect_preferences_repository();
        let zero = zeroed(stored().appearance);
        block_on_theme(async move { repository.save_appearance(zero).await })
            .expect("the mock store never fails");
        wb.switch(&app_at("behaviour"));
        wb.switch(&app_at("spacing"));
        wb.until("the stored zero", |wb| wb.shows("0 px"));
        let (minus, _) = ends(wb);
        wb.tap_at(minus);
        wb.pump();
        assert_eq!(value(), 0, "the stepper holds at zero");
    }

    #[test]
    fn the_cursor_control_writes_the_preference() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("terminal"));
        wb.tap_segment("Underline");
        wb.until("the cursor write", |_| {
            stored().appearance.cursor_style == CursorStyle::Underline
        });
        wb.tap_segment("Bar");
        wb.until("the cursor write", |_| {
            stored().appearance.cursor_style == CursorStyle::Bar
        });
    }

    #[test]
    fn a_free_theme_installs_and_a_locked_one_opens_the_paywall() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(THEME_ROUTE);
        assert!(wb.shows(PRO_TAG_LABEL), "{}", wb.digest());
        assert!(wb.shows("Upgrade"));

        wb.tap_button("Dracula");
        wb.pump();
        assert!(wb.shows(ALL_THEMES_COPY), "{}", wb.digest());
        assert_ne!(stored().appearance.theme_id, "dracula");
        wb.tap_label("Not now");

        wb.switch(&app_at("behaviour"));
        wb.switch(THEME_ROUTE);
        wb.tap_segment("light");
        wb.tap_button("Muxr Light");
        wb.until("the free theme", |_| {
            stored().appearance.theme_id == MUXR_LIGHT_ID
        });
    }

    #[test]
    fn a_font_download_installs_from_its_row() {
        let _g = serial();
        let _ambient = setup();
        let _cache = fresh_font_cache("wb-settings");
        let fetched = use_fixture_catalog();
        let mut wb = Wb::connected(FULL);
        app_toasts().clear();
        wb.switch(&app_at("terminal"));
        wb.tap_label("font family");
        wb.until("the catalog row", |wb| wb.shows(FIXTURE_A_DISPLAY));
        wb.tap_label(FIXTURE_A_DISPLAY);
        wb.until("the install", |_| {
            muxr::fonts::store::registered_family_for(FIXTURE_A_FAMILY).is_some()
        });
        assert!(
            fetched
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .iter()
                .any(|url| url.ends_with("FixtureA-Regular.ttf"))
        );
        wb.pump();
        assert!(app_toasts().pending_untracked().is_empty());
    }

    #[test]
    fn the_tokens_table_lists_filters_and_marks_this_device() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::on_cred(FULL);
        wb.switch(TOKENS_ROUTE);
        wb.until("the rows", |wb| wb.shows(SEEDED_TOKENS[0]));
        for text in [
            SEEDED_TOKENS[1],
            "read-write",
            "read-only",
            "copy name",
            "revoke\u{2026}",
            "this device",
        ] {
            assert!(wb.shows(text), "{text}: {}", wb.digest());
        }
        wb.tap_segment("Read-only 1");
        wb.pump();
        assert!(wb.shows(SEEDED_TOKENS[1]));
        assert!(!wb.shows(SEEDED_TOKENS[0]), "{}", wb.digest());
    }

    #[test]
    fn a_created_token_shows_its_secret_once_in_the_page() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(TOKENS_ROUTE);
        wb.until("the rows", |wb| wb.shows(SEEDED_TOKENS[0]));
        wb.tap_label(NEW_TOKEN_ACTION);
        let field = *text_inputs(&wb).last().expect("the dialog's field");
        wb.tap_at(field);
        type_text(&mut wb, "laptop");
        wb.root.event(&mut wb.state, &named_key(NamedKey::Enter));
        let secret = format!("{MOCK_MINTED_SECRET_PREFIX}laptop");
        wb.until("the secret", |wb| wb.shows(&secret));
        assert!(wb.shows("Created laptop"));
        assert_eq!(
            app_nav().inner_stack_for_tests().len(),
            2,
            "no sheet opened"
        );

        wb.tap_label("Done");
        wb.pump();
        assert!(
            !wb.texts()
                .iter()
                .any(|t| t.contains(MOCK_MINTED_SECRET_PREFIX))
        );
        assert!(wb.shows("laptop"), "the new token is in the table");
    }

    #[test]
    fn a_revoke_confirms_then_removes_the_row() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(TOKENS_ROUTE);
        wb.until("the rows", |wb| wb.shows(SEEDED_TOKENS[1]));
        let targets = node_centers_by_label(&wb.root, "revoke\u{2026}");
        wb.tap_at(targets[1]);
        assert!(
            wb.texts()
                .iter()
                .any(|t| t.contains("disconnected immediately"))
        );
        wb.tap_label("Revoke");
        wb.until("the revoke", |wb| !wb.shows(SEEDED_TOKENS[1]));
        assert!(wb.shows(SEEDED_TOKENS[0]));
    }

    #[test]
    fn the_server_group_is_absent_while_disconnected() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::mount(FULL);
        wb.push(APP_ROUTE);
        for title in APP_SECTIONS {
            assert!(wb.listed(title), "{title}: {}", wb.digest());
        }
        for title in SERVER_SECTIONS {
            assert!(!wb.listed(title), "{title}: {}", wb.digest());
        }
        assert!(!wb.texts().iter().any(|t| t.starts_with("server \u{b7}")));
    }

    #[test]
    fn a_one_pane_window_shows_the_list_then_a_detail_and_back_returns() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(PORTRAIT);
        wb.push(APP_ROUTE);
        let subtitle = "how often the layout refreshes, and bell alerts";
        assert!(wb.listed("behaviour"), "{}", wb.digest());
        assert!(!wb.shows(subtitle));
        assert!(!wb.shows("layout refresh"));

        wb.tap_label("behaviour");
        wb.until("the detail", |wb| wb.shows(subtitle));
        assert!(!wb.listed("about"), "the list left: {}", wb.digest());

        let back = wb
            .texts()
            .into_iter()
            .find(|t| t.ends_with(" Back"))
            .expect("a back row");
        wb.tap_label(&back);
        wb.until("the list", |wb| wb.listed("about"));
        assert!(!wb.shows(subtitle));
    }

    #[test]
    fn new_token_opens_its_dialog_at_full_and_in_portrait() {
        let _g = serial();
        let _ambient = setup();
        for size in [FULL, PORTRAIT] {
            let mut wb = Wb::connected(size);
            wb.push(TOKENS_ROUTE);
            wb.tap_label(NEW_TOKEN_ACTION);
            assert!(
                wb.shows("Save"),
                "{size:?}: the dialog opened: {}",
                wb.digest()
            );
        }
    }

    #[test]
    fn theme_credits_stays_a_pushed_detail_with_a_back_row() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("about"));
        wb.tap_label("theme credits");
        wb.until("the credits", |wb| {
            wb.shows("families") || wb.shows("FAMILIES")
        });
        let back = wb
            .texts()
            .into_iter()
            .find(|t| t.ends_with(" Back"))
            .expect("a back row");
        wb.tap_label(&back);
        wb.until("the about section", |wb| wb.shows("getting started"));
    }

    fn text_bounds(wb: &Wb, text: &str) -> Rect {
        wb.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() != Role::Button)
            .filter(|(_, node)| node.label() == Some(text) || node.value() == Some(text))
            .filter_map(|(_, node)| node.bounds())
            .next()
            .unwrap_or_else(|| panic!("no text {text:?}: {}", wb.digest()))
    }

    fn button_bounds(wb: &Wb, label: &str) -> Rect {
        wb.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("no button {label:?}: {}", wb.digest()))
    }

    #[test]
    fn the_theme_grid_shows_three_cards_on_a_row_at_full() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(Size::new(1_366.0, 1_024.0));
        wb.switch(THEME_ROUTE);
        let names: Vec<&str> = muxr::ui::themes::all()
            .into_iter()
            .filter(|info| info.mode == muxr::ui::themes::ThemeMode::Dark)
            .map(|info| info.name)
            .take(4)
            .collect();
        let cards: Vec<Rect> = names.iter().map(|name| button_bounds(&wb, name)).collect();
        for card in &cards[..3] {
            assert!((card.y0 - cards[0].y0).abs() < 1.0, "{cards:?}");
        }
        assert!(cards[3].y0 > cards[0].y1, "{cards:?}");
        assert!(cards[2].x0 > cards[0].x0, "{cards:?}");
    }

    #[test]
    fn the_lock_button_sits_at_the_list_foot_and_opens_the_confirm() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.push(APP_ROUTE);
        assert!(!wb.listed(LOCK_SECTION), "{}", wb.digest());
        let lock = button_bounds(&wb, "Lock & disconnect");
        let entry = button_bounds(&wb, "behaviour");
        assert!(
            lock.x0 >= entry.x0 && lock.x1 <= entry.x1 && lock.y1 > FULL.height - 40.0,
            "{lock:?} against the list entry {entry:?}"
        );
        wb.tap_label("Lock & disconnect");
        assert!(
            wb.texts().iter().any(|t| t.contains("Locks the keyring")),
            "{}",
            wb.digest()
        );
    }

    #[test]
    fn a_one_pane_window_keeps_lock_and_disconnect_in_the_list() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(PORTRAIT);
        wb.push(APP_ROUTE);
        wb.until("the list", |wb| wb.listed(LOCK_SECTION));
    }

    #[test]
    fn the_detail_title_and_subtitle_share_a_row() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("behaviour"));
        let title = text_bounds(&wb, "behaviour");
        let subtitle = text_bounds(&wb, "how often the layout refreshes, and bell alerts");
        assert!(
            (title.y1 - subtitle.y1).abs() < 6.0,
            "{title:?} {subtitle:?}"
        );
        assert!(subtitle.x0 > title.x1, "{title:?} {subtitle:?}");
        assert!(title.height() > subtitle.height(), "{title:?} {subtitle:?}");
    }

    const PAGE_BAR: f64 = 44.0;
    const SHOW_SIDEBAR: &str = "Show sidebar";
    const HIDE_SIDEBAR: &str = "Hide sidebar";

    #[test]
    fn the_page_bar_toggle_folds_a_docked_sidebar_and_brings_it_back() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.push(APP_ROUTE);
        wb.until("the section list", |wb| wb.listed("behaviour"));
        wb.until("the hide button", |wb| wb.shows(HIDE_SIDEBAR));
        assert!(
            muxr::stage_host::stage_host().is_some_and(|host| host.sidebar_docked()),
            "settings keeps the docked sidebar: {}",
            wb.digest()
        );
        assert!(button_bounds(&wb, HIDE_SIDEBAR).y1 <= PAGE_BAR);

        wb.tap_label(HIDE_SIDEBAR);
        wb.until("the sidebar folded", |wb| wb.shows(SHOW_SIDEBAR));
        assert!(
            muxr::stage_host::stage_host().is_some_and(|host| !host.sidebar_docked()),
            "the stage alone"
        );
        assert!(button_bounds(&wb, SHOW_SIDEBAR).y1 <= PAGE_BAR);

        wb.tap_label(SHOW_SIDEBAR);
        wb.until("the sidebar back", |wb| wb.shows(HIDE_SIDEBAR));
    }

    #[test]
    fn a_hidden_rail_leaves_the_page_bar_a_toggle_that_opens_the_drawer() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(PORTRAIT);
        wb.push(APP_ROUTE);
        wb.until("the toggle", |wb| wb.shows(SHOW_SIDEBAR));
        assert!(button_bounds(&wb, SHOW_SIDEBAR).y1 <= PAGE_BAR);
        let ui = muxr::workbench::shell::WorkbenchUi::ensure();
        assert!(!ui.overlay_open.get_untracked());

        wb.tap_label(SHOW_SIDEBAR);
        wb.until("the drawer", |_| ui.overlay_open.get_untracked());
    }

    /// Whether `title` is read inside the page bar.
    fn in_page_bar(wb: &Wb, title: &str) -> bool {
        wb.root.semantics().nodes.iter().any(|(_, node)| {
            (node.label() == Some(title) || node.value() == Some(title))
                && node.bounds().is_some_and(|b| b.y1 <= PAGE_BAR)
        })
    }

    #[test]
    fn the_page_bar_names_app_settings_and_the_connected_server() {
        let _g = serial();
        let _ambient = setup();
        for size in [FULL, PORTRAIT] {
            let mut wb = Wb::connected(size);
            wb.push(APP_ROUTE);
            wb.until("the app title", |wb| in_page_bar(wb, "Settings"));
            assert!(!wb.shows("settings"), "{}", wb.digest());

            wb.switch(SETTINGS_ROUTE);
            wb.until("the server title", |wb| in_page_bar(wb, "mock.example"));
            assert!(!in_page_bar(&wb, "Settings"), "{}", wb.digest());
            assert!(!wb.shows("settings"), "{}", wb.digest());
        }
    }

    #[test]
    fn the_detail_header_centres_its_title_under_the_page_bar() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("behaviour"));
        wb.until("the behaviour detail", |wb| {
            wb.selected_sections() == ["behaviour"]
        });
        // The detail header starts under the 44 px page bar.
        let bar_middle = PAGE_BAR + 28.0;
        let rows: Vec<Rect> = wb
            .root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() != Role::Button)
            .filter(|(_, node)| {
                node.label() == Some("behaviour") || node.value() == Some("behaviour")
            })
            .filter_map(|(_, node)| node.bounds())
            .filter(|b| b.y0 >= PAGE_BAR && b.y1 <= PAGE_BAR + 56.0)
            .collect();
        let header = rows
            .first()
            .unwrap_or_else(|| panic!("no header text: {}", wb.digest()));
        let middle = (header.y0 + header.y1) / 2.0;
        assert!(
            middle > bar_middle - 12.0 && header.y0 > PAGE_BAR + 4.0,
            "{header:?} hugs the bar's top"
        );
    }

    fn switch_center(wb: &Wb, label: &str) -> Option<Point> {
        wb.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Switch && node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .map(|b| Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
    }

    #[test]
    fn the_show_all_panes_switch_persists_and_flips_the_live_preference() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.switch(&app_at("behaviour"));
        assert!(wb.shows(SHOW_ALL_PANES_VALUE), "{}", wb.digest());
        let live = || workbench_prefs_handle().get_untracked().show_all_panes;
        assert!(live());

        for on in [false, true] {
            let at = switch_center(&wb, SHOW_ALL_PANES_LABEL).expect("the switch");
            wb.tap_at(at);
            wb.until("the live preference", |_| live() == on);
            let stored =
                block_on_theme(expect_preferences_repository().load_preferences()).expect("loads");
            assert_eq!(stored.workbench.show_all_panes, on);
        }
    }

    #[test]
    fn a_phone_has_no_show_all_panes_switch() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(Size::new(390.0, 3_000.0));
        wb.push(&app_at("behaviour"));
        assert!(wb.shows("layout refresh"), "{}", wb.digest());
        assert!(!wb.shows(SHOW_ALL_PANES_VALUE), "{}", wb.digest());
        assert!(switch_center(&wb, SHOW_ALL_PANES_LABEL).is_none());
    }

    #[test]
    fn the_theme_page_opens_at_the_themes_block() {
        let _g = serial();
        let _ambient = setup();
        for size in [FULL, PORTRAIT] {
            let mut wb = Wb::connected(size);
            wb.push(THEME_ROUTE);
            let pane = detail_pane(&wb);
            let caption = text_bounds(&wb, "THEME");
            assert!(
                caption.y0 - pane.y0 < 40.0,
                "{size:?}: {caption:?} heads {pane:?}"
            );
            assert!(wb.listed("Muxr Dark"), "{}", wb.digest());
            assert!(wb.listed("Upgrade"), "{}", wb.digest());
            assert!(!wb.shows("font family"), "{}", wb.digest());
        }
    }

    #[test]
    fn a_pro_account_sees_the_themes_block_with_no_card() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.push(THEME_ROUTE);
        set_store_entitlement(Entitlement::Pro);
        let pro = expect_pro_controller();
        spawn_local(async move { pro.refresh().await });
        wb.until("the card to leave", |wb| !wb.listed("Upgrade"));
    }

    #[test]
    fn the_brightness_shortcut_opens_the_themes_on_that_tab() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        wb.push(THEME_ROUTE);
        wb.tap_button("Gruvbox Dark");
        wb.until("the theme", |_| {
            stored().appearance.theme_id == "gruvbox-dark"
        });
        wb.switch(&app_at("appearance"));
        wb.tap_segment("Light");
        wb.until("the light themes", |wb| wb.listed("Muxr Light"));
        let stack = app_nav().inner_stack_for_tests();
        assert!(
            stack
                .last()
                .is_some_and(|top| top.ends_with("theme?brightness=light")),
            "{stack:?}"
        );
        assert_eq!(stored().appearance.theme_id, "gruvbox-dark");
    }

    #[test]
    fn each_section_lists_no_other_sections_rows() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        let rows: [(&str, &[&str]); 4] = [
            ("terminal", &["font family", "font size", "cursor style"]),
            ("appearance", &["theme", "brightness"]),
            ("spacing", &["pane spacing", "pane padding"]),
            (
                "behaviour",
                &["layout refresh", "bell notifications", "Touch feedback"],
            ),
        ];
        for (key, _) in rows {
            wb.switch(&app_at(key));
            for (other, theirs) in rows {
                for row in theirs {
                    assert_eq!(wb.shows(row), key == other, "{key} {row}: {}", wb.digest());
                }
            }
        }
    }

    fn press(wb: &mut Wb, key: NamedKey) {
        wb.root.event(&mut wb.state, &named_key(key));
        wb.settle();
        wb.pump();
    }

    #[test]
    fn the_arrow_keys_walk_the_section_list() {
        let _g = serial();
        let _ambient = setup();
        for workbench in [true, false] {
            let mut wb = Wb::connected(FULL);
            support::set_workbench(workbench);
            wb.push(APP_ROUTE);
            let depth = app_nav().inner_stack_for_tests().len();
            let steps = [
                (NamedKey::ArrowDown, "appearance"),
                (NamedKey::ArrowDown, "size and spacing"),
                (NamedKey::ArrowUp, "appearance"),
                (
                    NamedKey::End,
                    if workbench { "auth tokens" } else { "about" },
                ),
                (NamedKey::Home, "terminal"),
                (NamedKey::ArrowUp, "terminal"),
            ];
            for (key, wanted) in steps {
                press(&mut wb, key);
                wb.until(wanted, |wb| wb.selected_sections() == [wanted]);
            }
            assert_eq!(
                app_nav().inner_stack_for_tests().len(),
                depth,
                "a section replaces the one before it"
            );
        }
    }

    #[test]
    fn escape_returns_from_a_one_pane_detail_to_the_list() {
        let _g = serial();
        let _ambient = setup();
        for workbench in [true, false] {
            let mut wb = Wb::connected(PORTRAIT);
            support::set_workbench(workbench);
            wb.push(APP_ROUTE);
            press(&mut wb, NamedKey::ArrowDown);
            wb.until("the first detail", |wb| wb.shows("font family"));
            assert!(!wb.listed("about"), "{}", wb.digest());
            press(&mut wb, NamedKey::Escape);
            wb.until("the list", |wb| wb.listed("about"));
        }
    }

    #[test]
    fn every_section_key_old_and_new_opens_its_section() {
        let _g = serial();
        let _ambient = setup();
        let mut wb = Wb::connected(FULL);
        for (key, title) in [
            ("terminal", "terminal"),
            ("appearance", "appearance"),
            ("spacing", "size and spacing"),
            ("behaviour", "behaviour"),
            ("pro", "muxr pro"),
            ("servers", "saved servers"),
            ("about", "about"),
        ] {
            wb.switch(&app_at(key));
            assert_eq!(wb.selected_sections(), [title], "{key}");
        }
    }
}
