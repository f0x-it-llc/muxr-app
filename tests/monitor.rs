//! Headless coverage of the `/monitor` routes: the Pro guard, the host strip, the full-page states,
//! the overflow menu and the overview cards, driven through the real router.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::{AnyView, Component, GetUntracked, Set, any, button, scroll_view, spawn_local};
use frust_charts::Samples;
use frust_core::RenderRoot;
use frust_core::accesskit::{Action, Role};
use frust_reactive::ReactiveRuntime;
use frust_text::TextContext;
use kurbo::{Point, Size};

use muxr::connection::{CAP_HOST_VITALS, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::monitor::di::expect_mock_monitor_repository;
use muxr::features::monitor::domain::entities::{
    DiskVolume, HostInfo, LoadAverage, Memory, NetInterface, ProcessRow, ProcessSnapshot,
    ProcessSort, Temperature, VitalsDetail, VitalsSample,
};
use muxr::features::monitor::presentation::controllers::{INTERVALS_MS, LiveSeries};
use muxr::features::monitor::presentation::pages::{
    CPU_PLACEHOLDER, DECIDING_LIMIT, PROCESSES_PLACEHOLDER,
};
use muxr::features::monitor::presentation::widgets::{
    ALL_PROCESSES, CORE_HEAT_LABEL, CORE_STRIP_LABEL, CPU_CARD_LABEL, CPU_CHART_LABEL, CPU_TITLE,
    DECIDING_TITLE, DISABLED_BODY, DISABLED_TITLE, DISKS_TITLE, IO_KEY, LOAD_KEY,
    MEMORY_METER_LABEL, MEMORY_TITLE, NETWORK_CHART_LABEL, NETWORK_TITLE, OFFLINE_TITLE,
    OVERVIEW_ROWS, Overview, OverviewTaps, PAUSE_LABEL, PROCESSES_CARD_LABEL, PROCESSES_TITLE,
    RESUME_LABEL, SWAP_METER_LABEL, UNSUPPORTED_TITLE, dimmed, overview, unsupported_body,
};
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::servers::di::expect_servers_controller;
use muxr::features::servers::domain::entities::PageSnapshot;
use muxr::features::servers::presentation::controller::ReconnectSeed;
use muxr::routes::{
    MONITOR_CPU_ROUTE, MONITOR_PROCESSES_ROUTE, MONITOR_ROUTE, MonitorView, app_nav,
    monitor_location,
};
use muxr::ui::palette::Palette;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    metrics_at, node_center_by_label, node_centers_by_value, node_labels, node_roles, node_values,
    serial, settle_sized, setup, tap,
};

const HOST: &str = "mock.example";
const OTHER_HOST: &str = "other.example";
const BRAND: &str = "muxr";
const BACK: &str = "Back";
const MENU_BUTTON: &str = "Monitor menu";
const SEEDED_IDENTITY: &str = "Arch Linux rolling \u{b7} x86_64 \u{b7} up ";
const LIVE_3S: &str = "live \u{b7} 3s";
const LIVE_5S: &str = "live \u{b7} 5s";
const RECONNECTING: &str = "reconnecting \u{b7} last sample";
const SEEDED_UPGRADE: &str = "Upgrade \u{b7} $4.99";
const SHEET_TITLE: &str = "Server monitor";
const CACHED_HOST: &str = "cached.example";
const PROBE: &str = "Probe";
const DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug)]
enum Layout {
    Compact,
    Tablet,
    TallCompact,
}

macro_rules! both_layouts {
    ($name:ident) => {
        mod $name {
            #[test]
            fn compact() {
                super::$name(super::Layout::Compact);
            }

            #[test]
            fn tablet() {
                super::$name(super::Layout::Tablet);
            }
        }
    };
}

impl Layout {
    fn size(self) -> Size {
        match self {
            Layout::Compact => Size::new(390.0, 844.0),
            Layout::Tablet => Size::new(1024.0, 768.0),
            Layout::TallCompact => Size::new(390.0, 1_600.0),
        }
    }
}

fn target(host: &str) -> ConnectTarget {
    ConnectTarget {
        host: host.to_string(),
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

fn give_host_vitals() {
    let connection = expect_connection_controller();
    let mut info = connection
        .server_info
        .get_untracked()
        .expect("a connected server reports its info");
    info.capabilities = BTreeSet::from([CAP_HOST_VITALS.to_string()]);
    connection.server_info.set(Some(info));
}

fn grant_pro() {
    mock_entitlement()
        .expect("the test seam publishes the scriptable store")
        .set_entitlement(Entitlement::Pro);
    expect_pro_controller().entitlement.set(Entitlement::Pro);
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    size: Size,
}

impl Harness {
    fn mount(layout: Layout) -> Self {
        spend_cold_start();
        support::reprovide_metrics(metrics_at(layout.size().width, layout.size().height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let mut harness = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state: MuxrApp.init(),
            tcx: TextContext::new(),
            size: layout.size(),
        };
        harness.settle();
        harness
    }

    fn pro(layout: Layout) -> Self {
        let mut harness = Harness::free(layout);
        grant_pro();
        harness.settle();
        harness
    }

    fn free(layout: Layout) -> Self {
        let mut harness = Harness::mount(layout);
        expect_connection_controller().connect(target(HOST));
        give_host_vitals();
        harness.settle();
        harness.push("/sessions");
        harness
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

    fn until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; on screen: {:?}",
                self.texts()
            );
            self.pump();
        }
    }

    fn texts(&self) -> Vec<String> {
        let mut texts = node_labels(&self.root);
        texts.extend(node_values(&self.root));
        texts
    }

    fn shows(&self, text: &str) -> bool {
        self.texts().iter().any(|t| t == text)
    }

    fn shows_prefix(&self, prefix: &str) -> bool {
        self.texts().iter().any(|t| t.starts_with(prefix))
    }

    fn tap(&mut self, label: &str) {
        let point = node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("nothing labelled {label:?}; on screen: {:?}", self.texts()));
        tap(&mut self.root, &mut self.state, point);
        self.settle();
        self.pump();
    }

    fn has_bar(&self) -> bool {
        node_roles(&self.root).contains(&Role::TitleBar)
    }

    fn depth(&self) -> usize {
        self.state.nav.controller().depth()
    }
}

/// The screen's own opens; the Sessions vitals row underneath opens the summary.
fn full_opens() -> usize {
    expect_mock_monitor_repository()
        .vitals_opens()
        .iter()
        .filter(|detail| **detail != VitalsDetail::Summary)
        .count()
}

fn opens_at(interval_ms: u32) -> usize {
    expect_mock_monitor_repository()
        .vitals_opens()
        .iter()
        .filter(|detail| **detail == VitalsDetail::Full { interval_ms })
        .count()
}

fn a_pro_mount_shows_the_hosts_strip_and_the_live_interval(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);

    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));

    assert!(
        h.shows_prefix(SEEDED_IDENTITY),
        "{layout:?}: {:?}",
        h.texts()
    );
    assert!(
        h.shows(HOST),
        "{layout:?}: the bar names the connected host"
    );
    assert!(h.shows(BACK), "{layout:?}");
    assert!(h.shows(MENU_BUTTON), "{layout:?}");
}

both_layouts!(a_pro_mount_shows_the_hosts_strip_and_the_live_interval);

fn a_free_mount_lands_on_sessions_with_the_upgrade_sheet_and_opens_no_stream(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);

    h.push(MONITOR_ROUTE);
    h.until("the upgrade sheet", |h| h.shows("Server monitor"));

    let texts = h.texts();
    let position = |needle: &str| texts.iter().position(|t| t == needle);
    assert!(
        position("Server monitor") < position("Multiple servers"),
        "{layout:?}: {texts:?}"
    );
    h.tap("Not now");

    assert!(
        h.shows(BRAND),
        "{layout:?}: Sessions is underneath: {:?}",
        h.texts()
    );
    assert!(!h.shows(LIVE_3S), "{layout:?}");
    assert!(!h.shows(BACK), "{layout:?}");
    assert!(
        expect_mock_monitor_repository().vitals_opens().is_empty(),
        "{layout:?}: no stream was opened"
    );
}

both_layouts!(a_free_mount_lands_on_sessions_with_the_upgrade_sheet_and_opens_no_stream);

fn a_server_without_the_capability_gets_the_too_old_state_naming_its_muxrd(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    let connection = expect_connection_controller();
    let mut info = connection.server_info.get_untracked().expect("connected");
    info.capabilities.clear();
    connection.server_info.set(Some(info.clone()));

    h.push(MONITOR_ROUTE);

    let body = unsupported_body(HOST, &info.server_version);
    assert!(h.shows(UNSUPPORTED_TITLE), "{layout:?}: {:?}", h.texts());
    assert!(body.contains(&info.server_version));
    assert!(
        h.shows(HOST),
        "{layout:?}: the host is on screen (the empty state's body is not a semantics node): {:?}",
        h.texts()
    );
    assert!(body.starts_with(HOST));
    assert!(!h.shows_prefix("live"), "{layout:?}");
    assert_eq!(full_opens(), 0, "{layout:?}: the screen opened no stream");
}

both_layouts!(a_server_without_the_capability_gets_the_too_old_state_naming_its_muxrd);

fn a_server_with_monitoring_off_gets_the_off_state(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    expect_mock_monitor_repository().set_disabled(true);

    h.push(MONITOR_ROUTE);
    h.until("the off state", |h| h.shows(DISABLED_TITLE));

    assert!(DISABLED_BODY.contains("muxrctl"));
    assert!(!h.shows_prefix("live"), "{layout:?}");
}

both_layouts!(a_server_with_monitoring_off_gets_the_off_state);

fn losing_the_connection_shows_the_offline_state_not_the_too_old_one(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));

    expect_connection_controller().disconnect();
    h.until("the offline state", |h| h.shows(OFFLINE_TITLE));

    assert!(!h.shows(UNSUPPORTED_TITLE), "{layout:?}");
    assert!(!h.shows(LIVE_3S), "{layout:?}");
}

both_layouts!(losing_the_connection_shows_the_offline_state_not_the_too_old_one);

fn a_dropped_stream_reads_stale_and_returns_to_live(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));

    expect_mock_monitor_repository().set_dropped(true);
    h.until("the stale strip", |h| h.shows_prefix(RECONNECTING));

    assert!(h.shows("stale"), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows(LIVE_3S), "{layout:?}");

    expect_mock_monitor_repository().set_dropped(false);
    h.until("live again", |h| h.shows(LIVE_3S));

    assert!(!h.shows("stale"), "{layout:?}");
}

both_layouts!(a_dropped_stream_reads_stale_and_returns_to_live);

fn the_menu_reopens_the_stream_at_the_chosen_interval_and_pauses_it(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));
    let mock = expect_mock_monitor_repository();
    assert_eq!(opens_at(5_000), 0);

    h.tap(MENU_BUTTON);
    for interval in INTERVALS_MS {
        let current = format!("{} s", interval / 1_000);
        assert!(
            h.shows(&current) || h.shows(&format!("\u{25cf} {current}")),
            "{layout:?}: {current} is offered: {:?}",
            h.texts()
        );
    }
    assert!(
        h.shows("\u{25cf} 3 s"),
        "{layout:?}: the current one is marked"
    );
    h.tap("5 s");
    h.until("the 5 s stream", |h| h.shows(LIVE_5S));

    assert_eq!(opens_at(5_000), 1, "{layout:?}");
    assert_eq!(
        mock.open_watches(),
        2,
        "{layout:?}: vitals and the top rows"
    );

    h.tap(MENU_BUTTON);
    h.tap(PAUSE_LABEL);
    h.until("the pause", |h| h.shows("paused"));

    assert_eq!(mock.open_watches(), 0, "{layout:?}");

    h.tap(MENU_BUTTON);
    assert!(h.shows(RESUME_LABEL), "{layout:?}");
    h.tap(RESUME_LABEL);
    h.until("the resume", |h| h.shows(LIVE_5S));
    assert_eq!(mock.open_watches(), 2, "{layout:?}");
}

both_layouts!(the_menu_reopens_the_stream_at_the_chosen_interval_and_pauses_it);

fn the_sub_views_mount_with_their_titles_and_back_returns_to_the_overview(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));

    for (view, title) in [
        (MonitorView::Cpu, "cpu"),
        (MonitorView::Processes, "processes"),
    ] {
        let location = monitor_location(view);
        assert!(location.starts_with(MONITOR_ROUTE));
        h.push(location);
        h.until("the sub-view strip", |h| h.shows(LIVE_3S));

        assert!(h.shows(title), "{layout:?}: {location}: {:?}", h.texts());
        assert!(
            !h.shows(MENU_BUTTON),
            "{layout:?}: only the overview has the menu"
        );

        h.tap(BACK);

        assert!(
            h.shows(HOST),
            "{layout:?}: back on the overview: {:?}",
            h.texts()
        );
        assert!(h.shows(MENU_BUTTON), "{layout:?}");
    }
    assert_eq!(MONITOR_CPU_ROUTE, "/monitor/cpu");
    assert_eq!(MONITOR_PROCESSES_ROUTE, "/monitor/processes");
}

both_layouts!(the_sub_views_mount_with_their_titles_and_back_returns_to_the_overview);

fn a_server_switch_shows_the_new_host_and_never_the_old_one(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows_prefix(SEEDED_IDENTITY));
    expect_mock_monitor_repository().set_host(HostInfo {
        os_name: "Debian".to_string(),
        os_version: "13".to_string(),
        arch: "aarch64".to_string(),
        boot_unix_s: None,
        ..HostInfo::default()
    });

    expect_connection_controller().switch_to(target(OTHER_HOST), |_| {});
    give_host_vitals();
    h.until("the new host", |h| h.shows("Debian 13 \u{b7} aarch64"));

    assert!(h.shows(OTHER_HOST), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows(HOST), "{layout:?}");
    assert!(!h.shows_prefix("Arch Linux"), "{layout:?}");
}

both_layouts!(a_server_switch_shows_the_new_host_and_never_the_old_one);

fn a_disconnected_navigation_to_monitor_bounces_to_connect(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::mount(layout);

    h.push(MONITOR_ROUTE);

    assert_eq!(h.depth(), 1, "{layout:?}: the shell was never placed");
    assert!(!h.has_bar(), "{layout:?}");
    assert!(expect_mock_monitor_repository().vitals_opens().is_empty());
}

both_layouts!(a_disconnected_navigation_to_monitor_bounces_to_connect);

/// Taps the probe under the wash and counts what reaches the control.
fn taps_reaching_a_control_under_the_wash(layout: Layout, stale: bool) -> u32 {
    let mut root: RenderRoot<u32, AnyView<u32>> = RenderRoot::new();
    root.set_theme(Box::new(frust_glyph::baseline()));
    let mut logic =
        move |_: &mut u32| any(dimmed(button(PROBE, |count: &mut u32| *count += 1), stale));
    let mut count = 0_u32;
    let mut tcx = TextContext::new();
    settle_sized(&mut root, &mut logic, &mut count, &mut tcx, layout.size());
    let point = node_center_by_label(&root, PROBE).expect("the probe control is on screen");
    tap(&mut root, &mut count, point);
    settle_sized(&mut root, &mut logic, &mut count, &mut tcx, layout.size());
    count
}

fn the_stale_wash_swallows_a_tap_on_a_control_under_it(layout: Layout) {
    let _g = serial();
    let _ambient = setup();

    assert_eq!(
        taps_reaching_a_control_under_the_wash(layout, false),
        1,
        "{layout:?}: a live body takes the tap"
    );
    assert_eq!(
        taps_reaching_a_control_under_the_wash(layout, true),
        0,
        "{layout:?}: the stale wash absorbs it"
    );
}

both_layouts!(the_stale_wash_swallows_a_tap_on_a_control_under_it);

fn an_offline_cached_switch_titles_the_bar_with_the_cached_host(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));
    assert!(h.shows(HOST), "{layout:?}: the bar names the live host");

    expect_servers_controller()
        .seed
        .set(Some(Arc::new(ReconnectSeed {
            generation: 1,
            endpoint: format!("{CACHED_HOST}:7777"),
            host: CACHED_HOST.to_string(),
            page: Arc::new(PageSnapshot {
                sessions: Vec::new(),
                info: None,
                read_only: false,
            }),
        })));
    expect_connection_controller().disconnect();
    h.until("the offline state", |h| h.shows(OFFLINE_TITLE));

    assert!(
        h.shows(CACHED_HOST),
        "{layout:?}: the bar names the cached server: {:?}",
        h.texts()
    );
    assert!(!h.shows(HOST), "{layout:?}");
}

both_layouts!(an_offline_cached_switch_titles_the_bar_with_the_cached_host);

fn unlocking_from_the_redirected_sheet_lands_on_the_monitor(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    h.push(MONITOR_ROUTE);
    h.until("the upgrade sheet", |h| h.shows(SHEET_TITLE));

    h.tap(SEEDED_UPGRADE);
    h.until("the monitor after the purchase", |h| h.shows(LIVE_3S));

    assert!(h.shows(BACK), "{layout:?}: {:?}", h.texts());
    assert!(h.shows(HOST), "{layout:?}");
    assert!(!h.shows(SHEET_TITLE), "{layout:?}: the sheet is gone");
}

both_layouts!(unlocking_from_the_redirected_sheet_lands_on_the_monitor);

fn an_unresolved_entitlement_waits_and_a_pro_answer_never_bounces(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    let pro = expect_pro_controller();
    pro.resolved.set(false);
    mock_entitlement()
        .expect("the test seam publishes the scriptable store")
        .set_entitlement(Entitlement::Pro);

    h.push(MONITOR_ROUTE);

    assert!(!h.shows(SHEET_TITLE), "{layout:?}: no bounce while unknown");
    assert!(h.shows(BACK), "{layout:?}: still on the monitor route");
    assert!(
        h.shows(DECIDING_TITLE),
        "{layout:?}: the wait is a loading state, not a blank box: {:?}",
        h.texts()
    );
    assert!(!h.shows(LIVE_3S), "{layout:?}");
    assert!(expect_mock_monitor_repository().vitals_opens().is_empty());

    let refreshing = Arc::clone(&pro);
    spawn_local(async move { refreshing.refresh().await });
    h.until("the live strip once Pro resolves", |h| h.shows(LIVE_3S));

    assert!(!h.shows(SHEET_TITLE), "{layout:?}");
    assert!(!h.shows(DECIDING_TITLE), "{layout:?}");
    assert!(h.shows(HOST), "{layout:?}");
}

both_layouts!(an_unresolved_entitlement_waits_and_a_pro_answer_never_bounces);

fn an_entitlement_still_unresolved_at_the_limit_redirects_once(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    expect_pro_controller().resolved.set(false);

    let pushed = Instant::now();
    h.push(MONITOR_ROUTE);
    let deadline = pushed + DECIDING_LIMIT + DEADLINE;
    while !h.shows(SHEET_TITLE) {
        assert!(
            Instant::now() < deadline,
            "{layout:?}: no redirect after the limit: {:?}",
            h.texts()
        );
        if pushed.elapsed() < DECIDING_LIMIT {
            assert!(h.shows(DECIDING_TITLE), "{layout:?}: {:?}", h.texts());
        }
        h.pump();
    }

    assert!(
        pushed.elapsed() >= DECIDING_LIMIT,
        "{layout:?}: redirected after {:?}, before the limit",
        pushed.elapsed()
    );
    let sheets = h.texts().iter().filter(|t| *t == SHEET_TITLE).count();
    assert_eq!(sheets, 1, "{layout:?}: one sheet");
    h.tap("Not now");

    assert!(h.shows(BRAND), "{layout:?}: Sessions is underneath");
    assert!(!h.shows(BACK), "{layout:?}");
    assert!(!h.shows(SHEET_TITLE), "{layout:?}");
    assert_eq!(full_opens(), 0, "{layout:?}");
}

both_layouts!(an_entitlement_still_unresolved_at_the_limit_redirects_once);

fn a_revocation_while_mounted_redirects_to_sessions(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));

    mock_entitlement()
        .expect("the test seam publishes the scriptable store")
        .set_entitlement(Entitlement::Free);
    expect_pro_controller().entitlement.set(Entitlement::Free);
    h.until("the upgrade sheet", |h| h.shows(SHEET_TITLE));
    h.tap("Not now");

    assert!(
        h.shows(BRAND),
        "{layout:?}: Sessions is underneath: {:?}",
        h.texts()
    );
    assert!(!h.shows(LIVE_3S), "{layout:?}");
    assert!(!h.shows(BACK), "{layout:?}");
}

both_layouts!(a_revocation_while_mounted_redirects_to_sessions);

fn leaving_while_deciding_never_redirects_later(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    expect_pro_controller().resolved.set(false);
    h.push(MONITOR_ROUTE);
    assert!(h.shows(DECIDING_TITLE), "{layout:?}: {:?}", h.texts());

    h.tap(BACK);
    let after = Instant::now() + DECIDING_LIMIT + Duration::from_millis(500);
    while Instant::now() < after {
        h.pump();
    }

    assert!(!h.shows(SHEET_TITLE), "{layout:?}: {:?}", h.texts());
    assert!(h.shows(BRAND), "{layout:?}");
}

both_layouts!(leaving_while_deciding_never_redirects_later);

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;
const DASH: &str = "\u{2014}";

fn overview_sample(cores: usize) -> VitalsSample {
    VitalsSample {
        unix_ms: 1_790_086_500_000,
        cpu_percent: 63.0,
        cpu_user_percent: Some(50.0),
        cpu_system_percent: Some(13.0),
        cpu_iowait_percent: None,
        core_percent: (0..cores).map(|core| (core * 7 % 100) as f32).collect(),
        load: Some(LoadAverage {
            one: 2.41,
            five: 1.18,
            fifteen: 0.92,
        }),
        cpu_freq_mhz: None,
        memory: Memory {
            total: 16 * GIB,
            used: 98 * GIB / 10,
            cache: 3 * GIB,
            free: 16 * GIB - 98 * GIB / 10 - 3 * GIB,
            available: 6 * GIB,
        },
        swap_used_bytes: GIB / 2,
        swap_total_bytes: 4 * GIB,
        disks: vec![
            DiskVolume {
                mount: "/".to_string(),
                fs: "ext4".to_string(),
                total_bytes: 256 * GIB,
                used_bytes: 118 * GIB,
            },
            DiskVolume {
                mount: "/data".to_string(),
                fs: "xfs".to_string(),
                total_bytes: 2_048 * GIB,
                used_bytes: 1_782 * GIB,
            },
        ],
        disk_read_bps: Some(12 * MIB),
        disk_write_bps: Some(34 * MIB / 10),
        net: Some(NetInterface {
            name: "eth0".to_string(),
            address: Some("192.168.1.20".to_string()),
            rx_bps: Some(42 * MIB / 10),
            tx_bps: Some(380 * 1024),
            rx_total_bytes: 184 * GIB / 10,
            tx_total_bytes: 21 * GIB / 10,
        }),
        temperatures: vec![Temperature {
            label: "Tctl".to_string(),
            celsius: 54.0,
        }],
        process_count: Some(214),
        running_count: Some(3),
    }
}

fn process(name: &str, user: &str, command: &str, cpu: f32, memory: Option<u64>) -> ProcessRow {
    ProcessRow {
        pid: name.len() as u32,
        name: name.to_string(),
        user: user.to_string(),
        command: command.to_string(),
        cpu_percent: cpu,
        memory_bytes: memory,
        ..ProcessRow::default()
    }
}

fn overview_snapshot() -> ProcessSnapshot {
    ProcessSnapshot {
        revision: 2,
        unix_ms: 1_790_086_500_000,
        total: 214,
        running: 3,
        rows: vec![
            process(
                "cargo",
                "ed",
                "cargo build --workspace",
                61.4,
                Some(12 * GIB / 10),
            ),
            process("kworker", "root", "", 18.2, None),
            process("zellij", "ed", "zellij --server", 6.3, Some(184 * MIB)),
            process("muxrd", "ed", "muxrd --config", 1.1, Some(38 * MIB)),
        ],
    }
}

impl Harness {
    fn overview_with(layout: Layout, sample: VitalsSample) -> Self {
        let mut h = Harness::pro(layout);
        h.push(MONITOR_ROUTE);
        h.until("the live strip", |h| h.shows(LIVE_3S));
        let mock = expect_mock_monitor_repository();
        mock.push_sample(sample);
        mock.push_snapshot(overview_snapshot());
        h.until("the cards' readings", |h| h.shows("63") && h.shows("cargo"));
        h
    }

    fn descriptions(&self) -> Vec<String> {
        self.root
            .semantics()
            .nodes
            .iter()
            .filter_map(|(_, node)| node.description().map(str::to_string))
            .collect()
    }

    fn center_of(&self, text: &str) -> Point {
        node_center_by_label(&self.root, text)
            .or_else(|| node_centers_by_value(&self.root, text).first().copied())
            .unwrap_or_else(|| panic!("nothing reads {text:?}; on screen: {:?}", self.texts()))
    }

    fn tap_text(&mut self, text: &str) {
        let point = self.center_of(text);
        tap(&mut self.root, &mut self.state, point);
        self.settle();
        self.pump();
    }

    fn tappable_at(&self, text: &str) -> bool {
        let point = self.center_of(text);
        self.root.semantics().nodes.iter().any(|(_, node)| {
            node.supports_action(Action::Click)
                && node.bounds().is_some_and(|b| {
                    (b.x0..=b.x1).contains(&point.x) && (b.y0..=b.y1).contains(&point.y)
                })
        })
    }

    fn back_to_the_overview(&mut self) {
        self.tap(BACK);
        self.until("the overview", |h| h.shows(HOST) && h.shows(MENU_BUTTON));
    }
}

#[test]
fn the_five_cards_title_themselves_and_show_the_readings() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::overview_with(Layout::Compact, overview_sample(8));

    let titles = [
        CPU_TITLE,
        MEMORY_TITLE,
        DISKS_TITLE,
        NETWORK_TITLE,
        PROCESSES_TITLE,
    ];
    for title in titles {
        assert!(h.shows(&title.to_uppercase()), "{title}: {:?}", h.texts());
    }
    for reading in [
        "8 CORES \u{b7} 54\u{b0}C",
        &LOAD_KEY.to_uppercase(),
        "2.41  1.18  0.92",
        "9.8",
        "GB used",
        "61%",
        "used 9.8 GB",
        "cache 3.0 GB",
        "0.5 / 4.0 GB",
        "2 VOLUMES",
        "118 / 256 GB",
        "46%",
        "/data",
        "87%",
        &IO_KEY.to_uppercase(),
        "read 12.0 MB/s   write 3.4 MB/s",
        "ETH0",
        "4.2",
        "MB/s",
        "380",
        "KB/s",
        "total \u{2193} 18.4 GB  \u{2191} 2.1 GB \u{b7} 192.168.1.20",
        "214 \u{b7} 3 RUNNING",
        "ed \u{b7} cargo build --workspace",
        "61.4",
        "1.2 GB",
        "184 MB",
        ALL_PROCESSES,
    ] {
        assert!(h.shows(reading), "{reading}: {:?}", h.texts());
    }
    for label in [
        CPU_CHART_LABEL,
        MEMORY_METER_LABEL,
        SWAP_METER_LABEL,
        NETWORK_CHART_LABEL,
        "disk /",
        "disk /data",
        "cargo cpu",
    ] {
        assert!(h.shows(label), "{label} is labelled");
    }
    let descriptions = h.descriptions();
    assert!(
        descriptions.iter().any(|d| d == "cpu 63 percent"),
        "{descriptions:?}"
    );
    assert!(
        descriptions
            .iter()
            .any(|d| d == "down 4.2 MB/s, up 380 KB/s"),
        "{descriptions:?}"
    );
}

#[test]
fn a_sample_without_optional_fields_drops_their_labels() {
    let _g = serial();
    let _ambient = setup();
    let sample = VitalsSample {
        cpu_user_percent: None,
        cpu_system_percent: None,
        temperatures: Vec::new(),
        disk_read_bps: None,
        disk_write_bps: None,
        ..overview_sample(8)
    };
    let h = Harness::overview_with(Layout::Compact, sample);

    assert!(h.shows("8 CORES"), "{:?}", h.texts());
    assert!(
        !h.texts().iter().any(|t| t.contains('\u{b0}')),
        "no temperature: {:?}",
        h.texts()
    );
    assert!(!h.shows(&IO_KEY.to_uppercase()), "no disk I/O line");
    assert!(!h.texts().iter().any(|t| t.starts_with("read ")));
    assert!(h.shows("118 / 256 GB"), "the disks themselves stay");
}

#[test]
fn eight_cores_draw_a_meter_strip_and_sixty_four_draw_heat_cells() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(Layout::Compact, overview_sample(8));

    assert!(h.shows(CORE_STRIP_LABEL), "{:?}", h.texts());
    assert!(!h.shows(CORE_HEAT_LABEL));

    expect_mock_monitor_repository().push_sample(VitalsSample {
        cpu_percent: 64.0,
        ..overview_sample(64)
    });
    h.until("the heat cells", |h| h.shows(CORE_HEAT_LABEL));

    assert!(!h.shows(CORE_STRIP_LABEL));
    assert!(h.shows("64 CORES \u{b7} 54\u{b0}C"), "{:?}", h.texts());
}

#[test]
fn a_row_without_a_command_shows_its_user_and_unknown_memory_a_dash() {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::overview_with(Layout::Compact, overview_sample(8));

    assert!(h.shows("kworker"));
    assert!(h.shows("root"), "{:?}", h.texts());
    assert!(!h.texts().iter().any(|t| t.starts_with("root \u{b7}")));
    let dashes = h.texts().iter().filter(|t| *t == DASH).count();
    assert_eq!(dashes, 1, "only kworker's memory: {:?}", h.texts());
}

#[test]
fn the_cpu_and_processes_cards_open_their_routes_and_the_rest_are_not_buttons() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(Layout::TallCompact, overview_sample(8));

    for title in [MEMORY_TITLE, DISKS_TITLE, NETWORK_TITLE] {
        assert!(
            !h.tappable_at(&title.to_uppercase()),
            "{title} has no tap target"
        );
    }
    h.tap_text(&MEMORY_TITLE.to_uppercase());
    assert!(h.shows(HOST), "a memory tap stays on the overview");
    assert!(h.tappable_at(&CPU_TITLE.to_uppercase()));
    assert!(h.tappable_at(ALL_PROCESSES));

    h.tap(CPU_CARD_LABEL);
    h.until("the cpu route", |h| h.shows(CPU_PLACEHOLDER));
    assert!(!h.shows(HOST), "{:?}", h.texts());
    h.back_to_the_overview();

    h.tap(PROCESSES_CARD_LABEL);
    h.until("the processes route", |h| h.shows(PROCESSES_PLACEHOLDER));
    h.back_to_the_overview();

    h.tap(ALL_PROCESSES);
    h.until("the processes route", |h| h.shows(PROCESSES_PLACEHOLDER));
}

#[test]
fn the_row_stream_runs_only_while_the_overview_is_on_top() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(Layout::Compact, overview_sample(8));
    let mock = expect_mock_monitor_repository();

    let opens = mock.process_opens();
    assert_eq!(opens.len(), 1, "{opens:?}");
    assert_eq!(opens[0].limit, OVERVIEW_ROWS);
    assert_eq!(opens[0].sort, ProcessSort::Cpu);
    assert_eq!(mock.open_watches(), 2, "the overview's vitals and rows");

    let (drops, screens) = (mock.watch_drops(), full_opens());
    h.tap(CPU_CARD_LABEL);
    h.until("the cpu route", |h| h.shows(CPU_PLACEHOLDER));
    assert_eq!(full_opens(), screens + 1, "the cpu view's own vitals");
    assert_eq!(mock.watch_drops(), drops + 1, "the rows closed");
    assert_eq!(mock.open_watches(), 2, "two vitals streams, no rows");

    h.back_to_the_overview();
    h.until("the rows reopened", |_| {
        expect_mock_monitor_repository().process_opens().len() == 2
    });
    assert_eq!(mock.open_watches(), 2, "the cpu view's vitals closed");

    let drops = mock.watch_drops();
    h.tap(BACK);
    h.until("sessions", |h| h.shows(BRAND));
    assert_eq!(mock.watch_drops(), drops + 2, "the vitals and the rows");
    assert_eq!(mock.process_opens().len(), 2, "nothing reopened");
    assert!(mock.open_watches() <= 1, "at most the sessions summary");
}

#[test]
fn a_stale_overview_keeps_its_readings_under_the_wash() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(Layout::Compact, overview_sample(8));

    expect_mock_monitor_repository().set_dropped(true);
    h.until("the stale strip", |h| h.shows_prefix(RECONNECTING));

    for reading in ["63", "9.8", "cargo", "118 / 256 GB", "4.2"] {
        assert!(h.shows(reading), "{reading} kept: {:?}", h.texts());
    }
    h.tap(CPU_CARD_LABEL);
    assert!(h.shows(HOST), "the wash takes the tap: {:?}", h.texts());
    assert!(!h.shows(CPU_PLACEHOLDER));
}

#[test]
fn before_the_first_sample_the_cards_show_dashes_and_empty_charts() {
    let _g = serial();
    let _ambient = setup();
    let colors = Palette::from_theme(&frust_glyph::baseline());
    let (live, empty, meters) = (LiveSeries::new(20), Samples::new(0), Samples::new(3));
    let data = Overview {
        sample: None,
        host: None,
        live: &live,
        cores: &empty,
        meters: &meters,
        disks: &empty,
        processes: None,
    };
    let taps = OverviewTaps {
        on_cpu: Rc::new(|| {}),
        on_processes: Rc::new(|| {}),
    };
    let mut root: RenderRoot<u32, AnyView<u32>> = RenderRoot::new();
    root.set_theme(Box::new(frust_glyph::baseline()));
    let mut logic = |_: &mut u32| any(scroll_view(overview::<u32>(&data, &taps, &colors)));
    let mut tcx = TextContext::new();
    settle_sized(
        &mut root,
        &mut logic,
        &mut 0,
        &mut tcx,
        Layout::Compact.size(),
    );

    let mut labels = node_labels(&root);
    labels.extend(node_values(&root));
    assert!(labels.iter().any(|t| t == DASH), "{labels:?}");
    assert!(labels.iter().any(|t| t == "used \u{2014}"), "{labels:?}");
    assert!(labels.iter().any(|t| t == CPU_CHART_LABEL), "{labels:?}");
    assert!(labels.iter().any(|t| t == CORE_STRIP_LABEL), "{labels:?}");
    assert!(!labels.iter().any(|t| t.ends_with("CORES")), "{labels:?}");
    assert!(!labels.iter().any(|t| t.starts_with("total")), "{labels:?}");
}

#[test]
fn the_monitor_presentation_reaches_no_sibling_slice() {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/features/monitor/presentation");
    let mut pending = vec![root];
    let mut hits = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("the presentation tree") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                pending.push(path);
                continue;
            }
            let source = std::fs::read_to_string(&path).expect("a source file");
            if source.contains("features::sessions") || source.contains("features::connect") {
                hits.push(path.display().to_string());
            }
        }
    }
    assert!(hits.is_empty(), "{hits:?}");
}
