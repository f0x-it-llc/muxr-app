//! Route smoke tests: each route's page renders text headlessly through the full `MuxrApp` shell.
//! The guard is checked against `Router::resolve` and the `app_nav` handle; the top bar is not exercised here.

use frust::authoring::{InputEvent, ScrollDelta};
use frust::{AnyView, Component, Location, Resolution};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::Point;

use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::routes::{
    APP_SETTINGS_ROUTE, BarLeading, BarTitle, MONITOR_DISKS_ROUTE, MONITOR_MEMORY_ROUTE,
    MONITOR_NETWORK_ROUTE, Nav, THEME_CREDITS_ROUTE, THEME_ROUTE, TOKENS_ROUTE, app_nav,
    route_meta, settings_section_location,
};
use muxr::{AppState, MuxrApp};

mod support;
use support::{frame, node_centers_by_value, node_labels, node_values, serial, settle, setup, tap};

type Root = RenderRoot<AppState, AnyView<AppState>>;

fn render(route: &str, connected: bool) -> support::RecScene {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();

    if connected {
        expect_connection_controller().connect(mock_target());
    }
    app_nav().go(route);
    frame(&mut root, &mut logic, &mut state, &mut tcx)
}

#[test]
fn connect_route_renders_its_placeholder() {
    let scene = render("/", false);
    assert!(
        scene.glyph_runs > 0,
        "the Connect placeholder (app bar title + centered page text) renders text"
    );
}

#[test]
fn sessions_route_renders_its_placeholder() {
    let scene = render("/sessions", true);
    assert!(
        scene.glyph_runs > 0,
        "the Sessions placeholder (app bar title + centered page text) renders text"
    );
}

#[test]
fn terminal_route_renders_its_placeholder() {
    let scene = render("/terminal", true);
    assert!(
        scene.glyph_runs > 0,
        "the Terminal placeholder (centered page text — its bar is the shell's \
         now) renders text"
    );
}

#[test]
fn settings_route_renders_its_placeholder() {
    let scene = render("/settings", true);
    assert!(
        scene.glyph_runs > 0,
        "the Settings placeholder (centered page text — its bar is the shell's \
         now) renders text"
    );
}

#[test]
fn app_settings_route_renders_with_no_server_connected() {
    let scene = render(APP_SETTINGS_ROUTE, false);
    assert!(
        scene.glyph_runs > 0,
        "the app settings page renders text with nothing connected"
    );
}

#[test]
fn shell_builds_at_the_connect_route_by_default() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();

    let scene = frame(&mut root, &mut logic, &mut state, &mut tcx);
    assert!(scene.glyph_runs > 0, "the default \"/\" route renders text");
}

/// A mock connect target — plain data, none of its fields matter to the guard
/// itself (only `ConnectionController::connected` flipping `true` does).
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

fn resolved_path(state: &AppState, raw: &str) -> String {
    matched_path(state.nav.resolve(raw))
}

fn resolved_path_through(nav: &Nav, raw: &str) -> String {
    matched_path(nav.resolve(raw))
}

fn matched_path(resolution: Resolution<AppState>) -> String {
    match resolution {
        Resolution::Matched { location, .. } => location.path,
        Resolution::Error { location } => {
            panic!("expected a matched resolution for {location:?}, got Resolution::Error")
        }
    }
}

#[test]
fn unauthenticated_sessions_push_redirects_to_connect() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    assert_eq!(
        resolved_path(&state, "/sessions"),
        "/",
        "an unauthenticated push to /sessions bounces to Connect"
    );
}

#[test]
fn unauthenticated_terminal_push_redirects_to_connect() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    assert_eq!(
        resolved_path(&state, "/terminal"),
        "/",
        "an unauthenticated push to /terminal bounces to Connect"
    );
}

/// Once the mock `ConnectionController::connect` has run, `/sessions` and
/// `/terminal` resolve normally — the guard only fires while unauthenticated.
#[test]
fn sessions_and_terminal_resolve_normally_once_connected() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    expect_connection_controller().connect(mock_target());

    assert_eq!(
        resolved_path(&state, "/sessions"),
        "/sessions",
        "an authenticated push to /sessions is not redirected"
    );
    assert_eq!(
        resolved_path(&state, "/terminal"),
        "/terminal",
        "an authenticated push to /terminal is not redirected"
    );
}

/// `/` is never redirected — it is what the guard bounces *to*. `/settings` is:
/// it lives inside the shell, so resolving it while unauthenticated would place
/// the whole connected scaffold.
#[test]
fn root_is_never_redirected_and_settings_is_guarded_with_the_rest_of_the_shell() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    assert_eq!(resolved_path(&state, "/"), "/", "/ is never redirected");
    assert_eq!(
        resolved_path(&state, "/settings"),
        "/",
        "/settings bounces while unauthenticated"
    );

    expect_connection_controller().connect(mock_target());

    assert_eq!(
        resolved_path(&state, "/"),
        "/",
        "/ is never redirected once connected either"
    );
    assert_eq!(
        resolved_path(&state, "/settings"),
        "/settings",
        "…and /settings resolves normally once connected"
    );
}

#[test]
fn a_push_through_the_app_nav_handle_is_guarded_too() {
    let _g = serial();
    let _ambient = setup();
    let _state = MuxrApp.init();
    let nav = app_nav();

    assert_eq!(
        resolved_path_through(&nav, "/sessions"),
        "/",
        "an unauthenticated push through the handle bounces to Connect"
    );
    assert_eq!(
        resolved_path_through(&nav, "/terminal?session=s-1"),
        "/",
        "…query param and all (the guard matches on the path)"
    );

    expect_connection_controller().connect(mock_target());

    assert_eq!(
        resolved_path_through(&nav, "/sessions"),
        "/sessions",
        "a connected push through the handle lands"
    );
    assert_eq!(
        resolved_path_through(&nav, "/terminal?session=s-1"),
        "/terminal",
        "…and so does the attach location"
    );
}

#[test]
fn a_push_through_the_app_nav_handle_lands_on_the_apps_own_navigator() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    frame(&mut root, &mut logic, &mut state, &mut tcx);
    assert_eq!(state.nav.controller().depth(), 1, "only the start location");

    expect_connection_controller().connect(mock_target());
    app_nav().push("/settings");
    frame(&mut root, &mut logic, &mut state, &mut tcx);

    assert_eq!(
        state.nav.controller().depth(),
        2,
        "the push the handle made landed on the app's own page stack"
    );
}

#[test]
fn app_settings_resolves_connected_and_disconnected_while_settings_still_bounces() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    assert_eq!(
        resolved_path(&state, APP_SETTINGS_ROUTE),
        APP_SETTINGS_ROUTE,
        "app settings is never redirected"
    );
    assert_eq!(
        resolved_path(&state, "/settings"),
        "/",
        "…while server settings still bounces"
    );

    expect_connection_controller().connect(mock_target());

    assert_eq!(
        resolved_path(&state, APP_SETTINGS_ROUTE),
        APP_SETTINGS_ROUTE
    );
    assert_eq!(resolved_path(&state, "/settings"), "/settings");
}

#[test]
fn the_tokens_page_redirects_to_connect_until_a_server_is_connected() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    assert_eq!(
        resolved_path(&state, TOKENS_ROUTE),
        "/",
        "/settings/tokens bounces while unauthenticated"
    );

    expect_connection_controller().connect(mock_target());

    assert_eq!(resolved_path(&state, TOKENS_ROUTE), TOKENS_ROUTE);
}

fn shown(root: &Root) -> Vec<String> {
    [node_values(root), node_labels(root)].concat()
}

fn current_path(state: &AppState) -> Option<String> {
    state
        .nav
        .controller()
        .route_stack()
        .current_route()
        .map(|location| location.path.clone())
}

#[test]
fn app_settings_opens_from_connect_with_no_server_and_back_returns_there() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    app_nav().push(APP_SETTINGS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    assert_eq!(state.nav.controller().depth(), 2, "the shell is placed");
    assert_eq!(current_path(&state).as_deref(), Some(APP_SETTINGS_ROUTE));
    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "App settings") && values.iter().any(|v| v == "font family"),
        "the bar's title and the page's rows: {values:?}"
    );

    app_nav().pop();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    assert_eq!(state.nav.controller().depth(), 1, "back left the shell");
    assert_eq!(current_path(&state).as_deref(), Some("/"), "…to Connect");
}

#[test]
fn a_back_press_on_app_settings_reached_from_connect_pops_rather_than_asking() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    app_nav().push(APP_SETTINGS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    assert_eq!(state.nav.controller().depth(), 2);

    frust::push_back_press();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    assert_eq!(
        current_path(&state).as_deref(),
        Some("/"),
        "back reached Connect"
    );
}

#[test]
fn app_settings_pushed_from_server_settings_pops_back_to_it() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    expect_connection_controller().connect(mock_target());
    app_nav().push("/settings");
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    app_nav().push(APP_SETTINGS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    assert!(
        node_values(&root).iter().any(|v| v == "font family"),
        "{:?}",
        node_values(&root)
    );

    app_nav().pop();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    assert_eq!(state.nav.controller().depth(), 2, "the shell stays placed");
    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "mock.example")
            && values.iter().any(|v| v == "Address")
            && !values.iter().any(|v| v == "font family"),
        "back landed on server settings: {values:?}"
    );
}

#[test]
fn the_tokens_page_pushed_from_server_settings_wears_its_bar_and_pops_back_to_it() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    expect_connection_controller().connect(mock_target());
    app_nav().push("/settings");
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    app_nav().push(TOKENS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "Auth tokens") && values.iter().any(|v| v == "New token"),
        "the bar's title and its + action: {values:?}"
    );

    app_nav().pop();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "mock.example")
            && values.iter().any(|v| v == "Address")
            && !values.iter().any(|v| v == "New token"),
        "back landed on server settings: {values:?}"
    );
}

#[test]
fn the_theme_page_is_titled_backed_and_unguarded_with_no_bar_action() {
    let meta = route_meta(THEME_ROUTE).expect("a shell route");
    assert_eq!(meta.title, BarTitle::Fixed("Theme"));
    assert_eq!(meta.leading, BarLeading::Back);
    assert_eq!(meta.action, None);
    assert!(!meta.guarded);
}

#[test]
fn the_theme_page_resolves_with_no_server_connected() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    assert_eq!(resolved_path(&state, THEME_ROUTE), THEME_ROUTE);
}

#[test]
fn the_theme_row_in_app_settings_pushes_the_theme_page_and_back_returns_there() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    app_nav().push(APP_SETTINGS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    // The row sits below the terminal card, so wheel the page until it is on screen.
    let position = Point::new(200.0, 300.0);
    for _ in 0..60 {
        let on_screen = node_centers_by_value(&root, "theme")
            .first()
            .is_some_and(|row| row.y > 60.0 && row.y < 500.0);
        if on_screen {
            break;
        }
        let delta = ScrollDelta::Lines(0.0, 2.0);
        root.event(&mut state, &InputEvent::Scroll { position, delta });
        settle(&mut root, &mut logic, &mut state, &mut tcx);
    }

    let row = node_centers_by_value(&root, "theme")
        .first()
        .copied()
        .unwrap_or_else(|| panic!("no theme row: {:?}", shown(&root)));
    tap(&mut root, &mut state, row);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "Theme")
            && values.iter().any(|v| v == "dark")
            && values.iter().any(|v| v == "light")
            && !values.iter().any(|v| v == "font family"),
        "the bar's title and the page's tabs, over app settings: {values:?}"
    );

    app_nav().pop();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "font family") && !values.iter().any(|v| v == "light"),
        "back landed on app settings: {values:?}"
    );
}

#[test]
fn the_theme_credits_page_is_titled_backed_and_unguarded_with_no_bar_action() {
    let meta = route_meta(THEME_CREDITS_ROUTE).expect("a shell route");
    assert_eq!(meta.title, BarTitle::Fixed("Theme credits"));
    assert_eq!(meta.leading, BarLeading::Back);
    assert_eq!(meta.action, None);
    assert!(!meta.guarded);
}

#[test]
fn the_theme_credits_page_resolves_with_no_server_connected() {
    let _g = serial();
    let _ambient = setup();
    let state = MuxrApp.init();

    assert_eq!(
        resolved_path(&state, THEME_CREDITS_ROUTE),
        THEME_CREDITS_ROUTE
    );
}

#[test]
fn the_theme_credits_route_opens_the_notices_over_app_settings_and_back_returns_there() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    app_nav().push(APP_SETTINGS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    app_nav().push(THEME_CREDITS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "Licence texts"),
        "the notices page opened over app settings: {values:?}"
    );
    assert!(!values.iter().any(|v| v == "font family"), "{values:?}");

    app_nav().pop();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);

    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "font family") && !values.iter().any(|v| v == "Licence texts"),
        "back landed on app settings: {values:?}"
    );
}

#[test]
fn the_memory_disks_and_network_routes_are_guarded_backed_and_titled() {
    for (route, title) in [
        (MONITOR_MEMORY_ROUTE, "Memory"),
        (MONITOR_DISKS_ROUTE, "Disks"),
        (MONITOR_NETWORK_ROUTE, "Network"),
    ] {
        let meta = route_meta(route).expect("a shell route");
        assert_eq!(meta.title, BarTitle::Fixed(title));
        assert_eq!(meta.leading, BarLeading::Back);
        assert_eq!(meta.action, None);
        assert!(meta.guarded);
    }
}

#[test]
fn the_memory_disks_and_network_routes_resolve_with_a_server_connected_and_bounce_without() {
    let _g = serial();
    let _ambient = setup();

    let mut state = MuxrApp.init();
    let _view = MuxrApp.build(&mut state);
    for route in [
        MONITOR_MEMORY_ROUTE,
        MONITOR_DISKS_ROUTE,
        MONITOR_NETWORK_ROUTE,
    ] {
        assert_ne!(resolved_path(&state, route), route, "{route}");
    }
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
    for route in [
        MONITOR_MEMORY_ROUTE,
        MONITOR_DISKS_ROUTE,
        MONITOR_NETWORK_ROUTE,
    ] {
        assert_eq!(resolved_path(&state, route), route);
    }
}

#[test]
fn settings_section_location_covers_every_app_section_key() {
    for key in [
        "terminal",
        "appearance",
        "spacing",
        "behaviour",
        "pro",
        "servers",
        "about",
    ] {
        let location = settings_section_location(APP_SETTINGS_ROUTE, key);
        assert_eq!(location, format!("/settings/app?section={key}"));
        assert_eq!(Location::parse(&location).path, APP_SETTINGS_ROUTE);
    }
}

#[test]
fn a_phone_sub_page_opens_over_app_settings_and_back_returns() {
    let _g = serial();
    let _ambient = setup();

    let mut root: Root = RenderRoot::new();
    let mut state = MuxrApp.init();
    let mut logic = |s: &mut AppState| AnyView::new(MuxrApp.build(s));
    let mut tcx = TextContext::new();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    app_nav().push(APP_SETTINGS_ROUTE);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    app_nav().push(&settings_section_location(APP_SETTINGS_ROUTE, "about"));
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "getting started") && !values.iter().any(|v| v == "font family"),
        "the sub page holds its own rows: {values:?}"
    );

    app_nav().pop();
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    settle(&mut root, &mut logic, &mut state, &mut tcx);
    let values = shown(&root);
    assert!(
        values.iter().any(|v| v == "font family"),
        "back landed on app settings: {values:?}"
    );
}
