//! Headless coverage of the `/monitor` routes: the Pro guard, the host strip, the full-page states,
//! the overflow menu, the overview, the cpu view, the processes view with its sheet, and the
//! full-band tablet dashboard.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use clean_signals::Failure;
use frust::authoring::Brush;
use frust::{
    AnyView, Color, Component, FrameTime, GetUntracked, PopResult, Set, any, button, scroll_view,
    spawn_local,
};
use frust_core::accesskit::{Action, Role};
use frust_core::{InputEvent, PaintScene, RenderRoot, ScrollDelta};
use frust_reactive::ReactiveRuntime;
use frust_scene::GlyphRun;
use frust_text::TextContext;
use kurbo::{BezPath, Point, Rect, Size};

use muxr::connection::CAP_SIGNALS_EXTENDED;
use muxr::connection::{CAP_HOST_VITALS, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::failure::AppFailure;
use muxr::features::monitor::di::{docked_process, expect_process_lists, stage_host};
use muxr::features::monitor::di::{
    expect_mock_monitor_repository, expect_monitor_controller, expect_vitals_summary,
};
use muxr::features::monitor::domain::entities::{
    DiskVolume, HistoryRange, HostInfo, LoadAverage, Memory, NetInterface, ProcessQuery,
    ProcessRow, ProcessSignal, ProcessSnapshot, ProcessSort, ProcessState, Temperature,
    VitalsDetail, VitalsSample,
};
use muxr::features::monitor::presentation::controllers::{
    FILTER_DEBOUNCE, INTERVALS_MS, LiveSeries, MONITOR_UNAVAILABLE, PROCESS_LIMIT,
};
use muxr::features::monitor::presentation::pages::{DECIDING_LIMIT, RECONNECT_TITLE};
use muxr::features::monitor::presentation::widgets::STAGE_CPU_TITLE;
use muxr::features::monitor::presentation::widgets::{
    ADDRESS_ROW, INTERFACE_ROW, NETWORK_HISTORY_LABEL, NO_NETWORK_TITLE, SINCE_BOOT_ROW,
    STAGE_NETWORK_TITLE,
};
use muxr::features::monitor::presentation::widgets::{
    COMMAND_HIDDEN, PANEL_CLOSE, PANEL_LABEL, PAUSE_BUTTON, RESUME_BUTTON,
};
use muxr::features::monitor::presentation::widgets::{
    CORE_GRID_LABEL, CORES_TITLE, CPU_CARD_LABEL, CPU_CHART_LABEL, CPU_TITLE, DECIDING_TITLE,
    DISABLED_BODY, DISABLED_TITLE, DISKS_TITLE, MEMORY_METER_LABEL, MEMORY_TITLE,
    NETWORK_CARD_LABEL, NETWORK_CHART_LABEL, NETWORK_TITLE, OFFLINE_TITLE, OVERVIEW_ROWS, Overview,
    OverviewForm, OverviewTaps, PAUSE_LABEL, RANGE_CHIPS, RESUME_LABEL, STAGE_PROCESSES_TITLE,
    SYSTEM_TITLE, TABLET_ROWS, TOP_PROCESSES_TITLE, UNSUPPORTED_TITLE, UNVERIFIED_RETRY,
    UNVERIFIED_TITLE, USAGE_CHART_LABEL, USAGE_TITLE, dimmed, overview, unsupported_body,
};
use muxr::features::monitor::presentation::widgets::{
    CPU_HEADING, DETAILS, MEM_HEADING, PID_HEADING, PROCESS_HEADING, USER_HEADING,
};
use muxr::features::monitor::presentation::widgets::{
    DISKS_CARD_LABEL, DISKS_NOTE, MEMORY_BAR_LABEL, MEMORY_CARD_LABEL, MEMORY_CHART_LABEL, NO_SWAP,
    STAGE_DISKS_TITLE, STAGE_MEMORY_TITLE, disk_bar_label,
};
use muxr::features::monitor::presentation::widgets::{
    EXITED, EXTENDED_SIGNAL_SET, NO_MATCHES, OTHER_SIGNAL_SET, OTHER_SIGNALS, OTHER_SIGNALS_BASIC,
    PROCESS_CHART_LABEL, PROCESS_CHART_TITLE, READ_ONLY_NOTE, SIGNALS, SORTS, confirm_body,
    confirm_title, row_label, sent_toast, signal_label, sort_button_label, sort_label,
};
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::servers::di::expect_servers_controller;
use muxr::features::servers::domain::entities::PageSnapshot;
use muxr::features::servers::presentation::controller::ReconnectSeed;
use muxr::routes::{
    MONITOR_CPU_ROUTE, MONITOR_DISKS_ROUTE, MONITOR_MEMORY_ROUTE, MONITOR_NETWORK_ROUTE,
    MONITOR_PROCESSES_ROUTE, MONITOR_ROUTE, MonitorView, app_nav, monitor_location,
};
use muxr::ui::palette::{Palette, active_theme};
use muxr::ui::spacing;
use muxr::ui::toasts::app_toasts;
use muxr::workbench::stage::page_bar::MONITOR_TITLE;
use muxr::workbench::stage::tab_bar::{
    HIDE_SIDEBAR_LABEL as HIDE_SIDEBAR, SHOW_SIDEBAR_LABEL as SHOW_SIDEBAR,
};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    char_key, metrics_at, node_by_label, node_center_by_label, node_center_by_role,
    node_centers_by_label, node_centers_by_value, node_labels, node_roles, node_values, serial,
    server_title, settle_sized, setup, tap,
};

const HOST: &str = "mock.example";
const OTHER_HOST: &str = "other.example";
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
    /// A tablet window whose stage, beside the open rail, is still on the Full band.
    WorkbenchFull,
    /// A tablet window narrow enough that the stage is on the Collapsed band.
    WorkbenchNarrow,
    /// The unfolded iPhone Duo in landscape, less its status-bar inset: the open navigator leaves
    /// the stage under 600 pt.
    WorkbenchDuo,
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
            Layout::WorkbenchFull => Size::new(1_194.0, 834.0),
            Layout::WorkbenchNarrow => Size::new(700.0, 900.0),
            Layout::WorkbenchDuo => Size::new(867.0, 669.0),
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

    /// The phone's own bar names the server; the tablet frame has no bar, so its route tells.
    fn on_sessions(&self) -> bool {
        if self.size.width < 600.0 {
            self.shows(&server_title(HOST))
        } else {
            app_nav().on_sessions()
        }
    }

    fn phone(&self) -> bool {
        self.size.width < 600.0
    }

    /// The phone bar prints the host alone; the stage's page bar runs the uptime on after it.
    fn names_host(&self, host: &str) -> bool {
        let with_uptime = format!("{host} \u{b7} up ");
        self.shows(host) || (!self.phone() && self.shows_prefix(&with_uptime))
    }

    /// The monitor's own header: the phone bar's back arrow, or the stage's page bar.
    fn on_monitor(&self) -> bool {
        self.shows(if self.phone() { BACK } else { MONITOR_TITLE })
    }

    /// The overview's own control: the phone's menu, or the stage's pause.
    fn has_overview_control(&self) -> bool {
        self.shows(if self.phone() {
            MENU_BUTTON
        } else {
            PAUSE_BUTTON
        })
    }

    /// The host's identity line, which the phone runs on into the uptime.
    fn shows_identity(&self) -> bool {
        if self.phone() {
            self.shows_prefix(SEEDED_IDENTITY)
        } else {
            self.shows(SEEDED_STAGE_IDENTITY)
        }
    }

    /// A detail page's title, which the stage files under the monitor's.
    fn page_title(&self, name: &str) -> String {
        if self.phone() {
            match name {
                "cpu" => "CPU".to_string(),
                _ => name[..1].to_uppercase() + &name[1..],
            }
        } else {
            format!("monitor \u{b7} {name}")
        }
    }

    /// The stage's range control shares its labels with the page bar, so its own tab is tapped.
    fn tap_range(&mut self, label: &str) {
        if self.phone() {
            self.tap(label);
        } else {
            self.tap_tab(label);
        }
    }

    /// Leaves the monitor: the phone's back arrow, or the frame's switch to the sessions map.
    fn leave(&mut self) {
        if self.phone() {
            self.tap(BACK);
        } else {
            muxr::routes::open_map();
            self.settle();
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

    assert!(h.shows_identity(), "{layout:?}: {:?}", h.texts());
    assert!(
        h.names_host(HOST),
        "{layout:?}: the header names the connected host"
    );
    assert!(h.on_monitor(), "{layout:?}");
    assert!(h.has_overview_control(), "{layout:?}");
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
        h.on_sessions(),
        "{layout:?}: Sessions is underneath: {:?}",
        h.texts()
    );
    assert!(!h.shows(LIVE_3S), "{layout:?}");
    assert!(!h.on_monitor(), "{layout:?}");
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

    let stale = if h.phone() { "stale" } else { RECONNECT_TITLE };
    assert!(h.shows(stale), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows(LIVE_3S), "{layout:?}");

    expect_mock_monitor_repository().set_dropped(false);
    h.until("live again", |h| h.shows(LIVE_3S));

    assert!(!h.shows(stale), "{layout:?}");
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

mod the_menu_reopens_the_stream_at_the_chosen_interval_and_pauses_it {
    #[test]
    fn compact() {
        super::the_menu_reopens_the_stream_at_the_chosen_interval_and_pauses_it(
            super::Layout::Compact,
        );
    }
}

fn the_sub_views_mount_with_their_titles_and_back_returns_to_the_overview(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));

    for (view, title) in [
        (MonitorView::Cpu, "cpu"),
        (MonitorView::Memory, "memory"),
        (MonitorView::Disks, "disks"),
        (MonitorView::Network, "network"),
        (MonitorView::Processes, "processes"),
    ] {
        let location = monitor_location(view);
        assert!(location.starts_with(MONITOR_ROUTE));
        h.push(location);
        h.until("the sub-view strip", |h| h.shows(LIVE_3S));

        assert!(
            h.shows(&h.page_title(title)),
            "{layout:?}: {location}: {:?}",
            h.texts()
        );
        assert!(
            !h.shows(MENU_BUTTON),
            "{layout:?}: only the overview has the menu"
        );

        h.back_to_the_overview();

        assert!(
            h.names_host(HOST),
            "{layout:?}: back on the overview: {:?}",
            h.texts()
        );
        assert!(h.has_overview_control(), "{layout:?}");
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
    h.until("the live strip", Harness::shows_identity);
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

    assert!(h.names_host(OTHER_HOST), "{layout:?}: {:?}", h.texts());
    assert!(!h.names_host(HOST), "{layout:?}");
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
    assert!(
        h.names_host(HOST),
        "{layout:?}: the bar names the live host"
    );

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
        h.names_host(CACHED_HOST) || h.shows(&format!("{CACHED_HOST}, offline. Switch server")),
        "{layout:?}: the bar names the cached server: {:?}",
        h.texts()
    );
    assert!(!h.names_host(HOST), "{layout:?}");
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

    assert!(h.on_monitor(), "{layout:?}: {:?}", h.texts());
    assert!(h.names_host(HOST), "{layout:?}");
    assert!(!h.shows(SHEET_TITLE), "{layout:?}: the sheet is gone");
}

both_layouts!(unlocking_from_the_redirected_sheet_lands_on_the_monitor);

fn an_unresolved_entitlement_waits_and_a_pro_answer_never_bounces(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    let pro = expect_pro_controller();
    pro.resolved.set(false);
    let store = mock_entitlement().expect("the test seam publishes the scriptable store");
    store.set_entitlement(Entitlement::Pro);
    store.fail_next_refresh(store_unreachable());

    h.push(MONITOR_ROUTE);

    assert!(!h.shows(SHEET_TITLE), "{layout:?}: no bounce while unknown");
    assert!(h.on_monitor(), "{layout:?}: still on the monitor route");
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
    assert!(h.names_host(HOST), "{layout:?}");
}

both_layouts!(an_unresolved_entitlement_waits_and_a_pro_answer_never_bounces);

fn store_unreachable() -> AppFailure {
    AppFailure::Network("store unreachable".to_string())
}

/// Mounts with the store failing, and pumps to the retry state; the wait never bounces or streams.
fn wait_out_an_unreachable_store(h: &mut Harness, layout: Layout) {
    expect_pro_controller().resolved.set(false);
    let store = mock_entitlement().expect("the test seam publishes the scriptable store");
    store.fail_next_refresh(store_unreachable());
    let asked = store.refresh_calls();

    let pushed = Instant::now();
    h.push(MONITOR_ROUTE);
    let deadline = pushed + DECIDING_LIMIT + DEADLINE;
    while !h.shows(UNVERIFIED_TITLE) {
        assert!(
            Instant::now() < deadline,
            "{layout:?}: no retry state after the limit: {:?}",
            h.texts()
        );
        assert!(h.shows(DECIDING_TITLE), "{layout:?}: {:?}", h.texts());
        assert!(!h.shows(SHEET_TITLE), "{layout:?}: no upgrade sheet");
        h.pump();
    }

    assert!(
        pushed.elapsed() >= DECIDING_LIMIT,
        "{layout:?}: gave up after {:?}, before the limit",
        pushed.elapsed()
    );
    assert_eq!(
        store.refresh_calls(),
        asked + 1,
        "{layout:?}: the mount asked the store once"
    );
    assert!(h.on_monitor(), "{layout:?}: still on the monitor route");
    assert!(!h.shows(SHEET_TITLE), "{layout:?}: {:?}", h.texts());
    assert_eq!(full_opens(), 0, "{layout:?}");
}

fn a_store_that_never_answers_offers_a_retry_that_lets_a_paying_user_in(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    mock_entitlement()
        .expect("the test seam publishes the scriptable store")
        .set_entitlement(Entitlement::Pro);
    wait_out_an_unreachable_store(&mut h, layout);

    h.tap(UNVERIFIED_RETRY);
    h.until("the live strip once the store answers", |h| {
        h.shows(LIVE_3S)
    });

    assert!(!h.shows(SHEET_TITLE), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows(UNVERIFIED_TITLE), "{layout:?}");
    assert!(h.names_host(HOST), "{layout:?}");
}

both_layouts!(a_store_that_never_answers_offers_a_retry_that_lets_a_paying_user_in);

fn a_retry_that_answers_free_redirects_once(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    wait_out_an_unreachable_store(&mut h, layout);

    h.tap(UNVERIFIED_RETRY);
    h.until("the upgrade sheet", |h| h.shows(SHEET_TITLE));

    let sheets = h.texts().iter().filter(|t| *t == SHEET_TITLE).count();
    assert_eq!(sheets, 1, "{layout:?}: one sheet");
    h.tap("Not now");

    assert!(h.on_sessions(), "{layout:?}: Sessions is underneath");
    assert!(!h.on_monitor(), "{layout:?}");
    assert!(!h.shows(SHEET_TITLE), "{layout:?}");
    assert_eq!(full_opens(), 0, "{layout:?}");
}

both_layouts!(a_retry_that_answers_free_redirects_once);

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
        h.on_sessions(),
        "{layout:?}: Sessions is underneath: {:?}",
        h.texts()
    );
    assert!(!h.shows(LIVE_3S), "{layout:?}");
    assert!(!h.on_monitor(), "{layout:?}");
}

both_layouts!(a_revocation_while_mounted_redirects_to_sessions);

fn leaving_while_deciding_never_redirects_later(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);
    expect_pro_controller().resolved.set(false);
    mock_entitlement()
        .expect("the test seam publishes the scriptable store")
        .fail_next_refresh(store_unreachable());
    h.push(MONITOR_ROUTE);
    assert!(h.shows(DECIDING_TITLE), "{layout:?}: {:?}", h.texts());

    h.leave();
    let after = Instant::now() + DECIDING_LIMIT + Duration::from_millis(500);
    while Instant::now() < after {
        h.pump();
    }

    assert!(!h.shows(SHEET_TITLE), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows(UNVERIFIED_TITLE), "{layout:?}");
    assert!(h.on_sessions(), "{layout:?}");
}

both_layouts!(leaving_while_deciding_never_redirects_later);

/// A sample at `disk`, `memory` and `cpu` percent, the disk on `/data`.
fn loaded_sample(disk: u64, memory: u64, cpu: f32) -> VitalsSample {
    VitalsSample {
        cpu_percent: cpu,
        memory: Memory {
            total: 100 * GIB,
            used: memory * GIB,
            ..Memory::default()
        },
        disks: vec![
            DiskVolume {
                mount: "/".to_string(),
                total_bytes: 100 * GIB,
                used_bytes: 40 * GIB,
                ..DiskVolume::default()
            },
            DiskVolume {
                mount: "/data".to_string(),
                total_bytes: 100 * GIB,
                used_bytes: disk * GIB,
                ..DiskVolume::default()
            },
        ],
        ..VitalsSample::default()
    }
}

fn a_critical_summary_names_the_disk_then_the_memory_then_the_cpu(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    let summary = expect_vitals_summary();
    h.until("the seeded summary", |_| {
        summary.summary.get_untracked().is_some()
    });
    let titles = ["/data is 87% full", "Memory is 85% used", "CPU is at 97%"];

    for (disk, memory, cpu, wanted) in [
        (87, 91, 97.0, Some(titles[0])),
        (84, 85, 97.0, Some(titles[1])),
        (84, 84, 97.0, Some(titles[2])),
        (84, 84, 84.0, None),
    ] {
        expect_mock_monitor_repository().push_sample(loaded_sample(disk, memory, cpu));
        h.until("the pushed sample", |_| {
            let summary = summary.summary.get_untracked();
            summary.is_some_and(|summary| {
                summary.cpu_percent == cpu && summary.memory_used_fraction == memory as f32 / 100.0
            })
        });
        h.settle();
        // The phone's Monitor tile says it; the tablet's sidebar shows a notice.
        let said = |title: &str| {
            if h.phone() {
                h.shows(&format!("Monitor: {title}")) && !h.shows(title)
            } else {
                h.shows(title)
            }
        };
        let shown: Vec<_> = titles.into_iter().filter(|t| said(t)).collect();
        assert_eq!(shown, Vec::from_iter(wanted), "{layout:?}: {:?}", h.texts());
        assert!(!h.shows("Server vitals"), "{:?}", h.texts());
    }
}

both_layouts!(a_critical_summary_names_the_disk_then_the_memory_then_the_cpu);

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
        h.until("the tiles' readings", |h| {
            h.shows("63%") && h.shows("cargo")
        });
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
        self.until("the overview", |h| {
            if h.phone() {
                h.shows(HOST) && h.shows(MENU_BUTTON)
            } else {
                h.shows(TOP_PROCESSES_TITLE)
            }
        });
    }
}

const ALL_214: &str = "All 214 processes";
const LOADING: &str = "Loading";

fn tiles_show_the_stated_numbers(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let h = Harness::overview_with(layout, overview_sample(8));

    for title in [CPU_TITLE, MEMORY_TITLE, DISKS_TITLE, NETWORK_TITLE] {
        assert!(h.shows(&title.to_uppercase()), "{title}: {:?}", h.texts());
    }
    let cpu_sub = if h.phone() {
        "load 2.41 \u{b7} 8 cores"
    } else {
        "load 2.41 \u{b7} 8 cores \u{b7} 54\u{b0}C"
    };
    for reading in [
        "63%",
        cpu_sub,
        "9.8 GB",
        "of 16.0 GB \u{b7} swap 512 MB",
        "87%",
        "/data is nearly full",
        "4.2 MB/s",
        "down \u{b7} 380 KB/s up",
        TOP_PROCESSES_TITLE,
        "cargo",
        "kworker",
        "root",
        "61.4",
        "1.2 GB",
        ALL_214,
    ] {
        assert!(h.shows(reading), "{layout:?} {reading}: {:?}", h.texts());
    }
    for label in [
        CPU_CHART_LABEL,
        MEMORY_METER_LABEL,
        NETWORK_CHART_LABEL,
        "disk /data",
    ] {
        assert!(h.shows(label), "{layout:?}: {label} is labelled");
    }
    let descriptions = h.descriptions();
    for spoken in ["cpu 63 percent", "down 4.2 MB/s, up 380 KB/s"] {
        assert!(
            descriptions.iter().any(|d| d == spoken),
            "{layout:?}: {descriptions:?}"
        );
    }
    let at = |title: &str| h.center_of(&title.to_uppercase()).y;
    assert_eq!(at(CPU_TITLE), at(MEMORY_TITLE), "{layout:?}");
    assert_eq!(at(DISKS_TITLE), at(NETWORK_TITLE), "{layout:?}");
    // The stage beside the sidebar is narrow here, so neither size gets all four in one row.
    assert_ne!(at(CPU_TITLE), at(DISKS_TITLE), "{layout:?}");
}

both_layouts!(tiles_show_the_stated_numbers);

/// Every glyph run's first glyph position and ink.
#[derive(Default)]
struct InkScene {
    runs: Vec<(Point, Brush)>,
}

impl PaintScene for InkScene {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: frust::Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, run: GlyphRun) {
        let offset = run.transform.translation();
        if let Some(glyph) = run.glyphs.first() {
            let at = Point::new(offset.x + f64::from(glyph.x), offset.y + f64::from(glyph.y));
            self.runs.push((at, run.brush.clone()));
        }
    }
}

impl Harness {
    /// The ink of the text node reading `text`.
    fn ink_of(&mut self, text: &str) -> Brush {
        let mut scene = InkScene::default();
        self.root.paint(&mut scene, FrameTime::ZERO);
        let bounds = self
            .root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.value() == Some(text))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("nothing reads {text:?}: {:?}", self.texts()));
        scene
            .runs
            .into_iter()
            .find(|(at, _)| {
                (bounds.x0 - 1.0..bounds.x1).contains(&at.x)
                    && (bounds.y0..bounds.y1).contains(&at.y)
            })
            .map(|(_, ink)| ink)
            .unwrap_or_else(|| panic!("{text:?} was not painted"))
    }
}

fn a_critical_reading_takes_the_error_colour(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(layout, overview_sample(8));
    let colors = Palette::from_theme(&active_theme());

    assert_eq!(h.ink_of("87%"), Brush::Solid(colors.error), "{layout:?}");
    assert_eq!(h.ink_of("63%"), Brush::Solid(colors.fg), "{layout:?}");
    assert_eq!(h.ink_of("9.8 GB"), Brush::Solid(colors.fg), "{layout:?}");

    expect_mock_monitor_repository().push_sample(VitalsSample {
        cpu_percent: 85.0,
        ..overview_sample(8)
    });
    h.until("the critical cpu", |h| h.shows("85%"));
    assert_eq!(h.ink_of("85%"), Brush::Solid(colors.error), "{layout:?}");
}

both_layouts!(a_critical_reading_takes_the_error_colour);

fn a_sample_without_optional_fields_drops_their_parts(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let sample = VitalsSample {
        temperatures: Vec::new(),
        swap_used_bytes: 0,
        disks: overview_sample(8).disks[..1].to_vec(),
        ..overview_sample(8)
    };
    let h = Harness::overview_with(layout, sample);

    for reading in [
        "load 2.41 \u{b7} 8 cores",
        "of 16.0 GB \u{b7} swap unused",
        "46%",
        "/ fullest \u{b7} 1 volume",
    ] {
        assert!(h.shows(reading), "{layout:?} {reading}: {:?}", h.texts());
    }
}

both_layouts!(a_sample_without_optional_fields_drops_their_parts);

fn the_cpu_tile_and_the_all_processes_row_open_their_routes(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(layout, overview_sample(8));

    for title in [CPU_TITLE, MEMORY_TITLE, DISKS_TITLE, NETWORK_TITLE] {
        assert!(h.tappable_at(&title.to_uppercase()), "{layout:?}: {title}");
    }
    assert!(h.tappable_at(ALL_214), "{layout:?}");

    h.tap(CPU_CARD_LABEL);
    h.until("the cpu route", |h| h.shows(&USAGE_TITLE.to_uppercase()));
    assert!(!h.shows(TOP_PROCESSES_TITLE), "{:?}", h.texts());
    h.back_to_the_overview();

    h.tap(ALL_214);
    h.until("the processes route", |h| {
        h.shows(ACTIVE_SORT) || h.shows(PID_HEADING)
    });
    h.back_to_the_overview();
}

both_layouts!(the_cpu_tile_and_the_all_processes_row_open_their_routes);

const LARGEST_CARGO: &str = "cargo \u{b7} 1.2 GB";

impl Harness {
    /// The overview's tile `label` tapped, on the known sample.
    fn detail(layout: Layout, label: &str, shown: &str) -> Self {
        let mut h = Harness::overview_with(layout, overview_sample(8));
        h.tap(label);
        h.until("the detail page", |h| h.shows(shown));
        h
    }

    fn labelled(&self, label: &str) -> bool {
        node_center_by_label(&self.root, label).is_some()
    }
}

fn the_memory_page_shows_the_samples_numbers_and_the_largest_process(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::detail(layout, MEMORY_CARD_LABEL, "GB used");
    expect_mock_monitor_repository().push_snapshot(overview_snapshot());
    h.until("the largest process", |h| h.shows(LARGEST_CARGO));

    for text in [
        &h.page_title("memory"),
        "9.8",
        "61%",
        "used 9.8 GB",
        "cache 3.0 GB",
        "free 3.2 GB",
        "Swap",
        "0.5 of 4.0 GB",
        "Largest",
        "LAST 60S",
    ] {
        assert!(h.shows(text), "{layout:?} {text}: {:?}", h.texts());
    }
    assert!(h.labelled(MEMORY_BAR_LABEL), "{layout:?}: {:?}", h.texts());
    assert!(
        h.labelled(MEMORY_CHART_LABEL),
        "{layout:?}: {:?}",
        h.texts()
    );
    assert!(!h.shows(TOP_PROCESSES_TITLE), "{layout:?}");
    let query = last_open();
    assert_eq!((query.sort, query.limit), (ProcessSort::Memory, 1));

    h.tap("open cargo");
    h.until("the process sheet", |h| h.shows(OTHER_SIGNALS_BASIC));
}

both_layouts!(the_memory_page_shows_the_samples_numbers_and_the_largest_process);

fn a_host_without_swap_reads_none_and_no_rows_omit_the_largest(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    let mock = expect_mock_monitor_repository();
    h.push(MONITOR_MEMORY_ROUTE);
    h.until("the memory page", |h| h.shows(LIVE_3S));
    mock.push_sample(VitalsSample {
        swap_used_bytes: 0,
        swap_total_bytes: 0,
        ..overview_sample(8)
    });
    mock.push_snapshot(ProcessSnapshot {
        rows: vec![process("kworker", "root", "", 18.2, None)],
        ..overview_snapshot()
    });
    h.until("no swap", |h| h.shows(NO_SWAP));

    assert!(h.shows("Swap"), "{layout:?}");
    assert!(!h.shows("Largest"), "{layout:?}: {:?}", h.texts());
}

both_layouts!(a_host_without_swap_reads_none_and_no_rows_omit_the_largest);

fn the_memory_range_chips_change_the_history_and_leaving_restores_the_minute(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::detail(layout, MEMORY_CARD_LABEL, "GB used");

    h.tap_range("5m");
    h.until("the 5m range", |h| h.shows("LAST 5M"));
    assert_eq!(history_calls(HistoryRange::FiveMinutes), 1);
    assert!(h.labelled(MEMORY_CHART_LABEL), "{layout:?}");

    h.back_to_the_overview();
    h.tap(MEMORY_CARD_LABEL);
    h.until("the live minute", |h| h.shows("LAST 60S"));
}

both_layouts!(the_memory_range_chips_change_the_history_and_leaving_restores_the_minute);

fn the_disks_page_lists_the_volumes_fullest_first_and_the_rates(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::detail(layout, DISKS_CARD_LABEL, DISKS_NOTE);

    for text in [
        &h.page_title("disks"),
        "1.7 of 2.0 TB",
        "118 of 256 GB",
        "87%",
        "46%",
        "Reading",
        "12.0 MB/s",
        "Writing",
        "3.4 MB/s",
    ] {
        assert!(h.shows(text), "{layout:?} {text}: {:?}", h.texts());
    }
    assert!(h.center_of("/data").y < h.center_of("/").y, "{layout:?}");
    assert!(h.labelled(&disk_bar_label("/data")), "{layout:?}");
    let colors = Palette::from_theme(&active_theme());
    assert_eq!(h.ink_of("87%"), Brush::Solid(colors.error), "{layout:?}");
    assert_eq!(h.ink_of("46%"), Brush::Solid(colors.cyan), "{layout:?}");

    let disk = |mount: &str, used| DiskVolume {
        mount: mount.to_string(),
        total_bytes: 100 * GIB,
        used_bytes: used * GIB,
        ..DiskVolume::default()
    };
    expect_mock_monitor_repository().push_sample(VitalsSample {
        unix_ms: 1_790_086_503_000,
        disks: vec![disk("/under", 84), disk("/at", 85)],
        ..overview_sample(8)
    });
    h.until("the pushed volumes", |h| h.shows("/at"));
    assert!(h.center_of("/at").y < h.center_of("/under").y, "{layout:?}");
    let colors = Palette::from_theme(&active_theme());
    assert_eq!(h.ink_of("85%"), Brush::Solid(colors.error), "{layout:?}");
    assert_eq!(h.ink_of("84%"), Brush::Solid(colors.cyan), "{layout:?}");

    h.back_to_the_overview();
}

both_layouts!(the_disks_page_lists_the_volumes_fullest_first_and_the_rates);

fn the_network_page_shows_the_primary_interfaces_rates_and_totals(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::detail(layout, NETWORK_CARD_LABEL, SINCE_BOOT_ROW);

    for text in [
        &h.page_title("network"),
        "down",
        "4.2",
        "MB/s",
        "up",
        "380",
        "KB/s",
        INTERFACE_ROW,
        "eth0",
        ADDRESS_ROW,
        "192.168.1.20",
        "18.4 GB down \u{b7} 2.1 GB up",
        "LAST 60S",
    ] {
        assert!(h.shows(text), "{layout:?} {text}: {:?}", h.texts());
    }
    assert!(h.labelled(NETWORK_HISTORY_LABEL), "{:?}", h.texts());
    assert!(
        h.descriptions()
            .iter()
            .any(|d| d == "down 4.2 MB/s, up 380 KB/s, last 60s"),
        "{layout:?}: {:?}",
        h.descriptions()
    );
    for text in h.texts() {
        let lower = text.to_lowercase();
        for absent in ["ports", "listening", "connections", "interfaces", "peers"] {
            assert!(!lower.contains(absent), "{layout:?}: {text:?}");
        }
    }
    assert!(!h.shows(TOP_PROCESSES_TITLE), "{layout:?}");

    let mut sample = overview_sample(8);
    sample.unix_ms += 3_000;
    if let Some(net) = &mut sample.net {
        net.address = None;
        net.name = "wg0".to_string();
    }
    expect_mock_monitor_repository().push_sample(sample);
    h.until("the pushed interface", |h| h.shows("wg0"));
    assert!(!h.shows(ADDRESS_ROW), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows("192.168.1.20"), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows("eth0"), "{layout:?}: one interface only");

    h.back_to_the_overview();
}

both_layouts!(the_network_page_shows_the_primary_interfaces_rates_and_totals);

fn a_sample_without_a_network_shows_the_empty_state(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::detail(layout, NETWORK_CARD_LABEL, SINCE_BOOT_ROW);

    expect_mock_monitor_repository().push_sample(VitalsSample {
        unix_ms: 1_790_086_503_000,
        net: None,
        ..overview_sample(8)
    });
    h.until("the empty state", |h| h.shows(NO_NETWORK_TITLE));

    for gone in [INTERFACE_ROW, ADDRESS_ROW, SINCE_BOOT_ROW, "eth0"] {
        assert!(!h.shows(gone), "{layout:?} {gone}: {:?}", h.texts());
    }
    assert!(!h.labelled(NETWORK_HISTORY_LABEL), "{:?}", h.texts());
    h.back_to_the_overview();
}

both_layouts!(a_sample_without_a_network_shows_the_empty_state);

fn the_network_range_chips_change_the_history_and_leaving_restores_the_minute(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::detail(layout, NETWORK_CARD_LABEL, SINCE_BOOT_ROW);

    h.tap_range("5m");
    h.until("the 5m range", |h| h.shows("LAST 5M"));
    assert_eq!(history_calls(HistoryRange::FiveMinutes), 1);
    assert!(h.labelled(NETWORK_HISTORY_LABEL), "{layout:?}");

    h.back_to_the_overview();
    h.tap(NETWORK_CARD_LABEL);
    h.until("the live minute", |h| h.shows("LAST 60S"));
}

both_layouts!(the_network_range_chips_change_the_history_and_leaving_restores_the_minute);

fn a_detail_route_shows_the_off_state(layout: Layout, route: &str) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    expect_mock_monitor_repository().set_disabled(true);

    h.push(route);
    h.until("the off state", |h| h.shows(DISABLED_TITLE));
}

fn a_detail_route_shows_the_too_old_state(layout: Layout, route: &str) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    let connection = expect_connection_controller();
    let mut info = connection.server_info.get_untracked().expect("connected");
    info.capabilities.clear();
    connection.server_info.set(Some(info));

    h.push(route);

    assert!(h.shows(UNSUPPORTED_TITLE), "{route}: {:?}", h.texts());
    assert_eq!(full_opens(), 0, "{route}");
}

fn a_detail_route_shows_the_offline_state(layout: Layout, route: &str) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(route);
    h.until("the live strip", |h| h.shows(LIVE_3S));

    expect_connection_controller().disconnect();
    h.until("the offline state", |h| h.shows(OFFLINE_TITLE));
}

fn a_detail_route_without_pro_offers_the_upgrade(layout: Layout, route: &str) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::free(layout);

    h.push(route);
    h.until("the upgrade sheet", |h| h.shows(SHEET_TITLE));

    assert!(
        expect_mock_monitor_repository().vitals_opens().is_empty(),
        "{route}: no stream was opened"
    );
}

macro_rules! route_states {
    ($name:ident, $route:ident, $path:literal) => {
        mod $name {
            macro_rules! state {
                ($state:ident) => {
                    mod $state {
                        #[test]
                        fn compact() {
                            super::super::$state(
                                super::super::Layout::Compact,
                                super::super::$route,
                            );
                        }

                        #[test]
                        fn tablet() {
                            super::super::$state(
                                super::super::Layout::Tablet,
                                super::super::$route,
                            );
                        }
                    }
                };
            }

            #[test]
            fn path() {
                assert_eq!(super::$route, $path);
            }

            state!(a_detail_route_shows_the_off_state);
            state!(a_detail_route_shows_the_too_old_state);
            state!(a_detail_route_shows_the_offline_state);
            state!(a_detail_route_without_pro_offers_the_upgrade);
        }
    };
}

route_states!(memory_states, MONITOR_MEMORY_ROUTE, "/monitor/memory");
route_states!(disks_states, MONITOR_DISKS_ROUTE, "/monitor/disks");
route_states!(network_states, MONITOR_NETWORK_ROUTE, "/monitor/network");

fn a_top_row_opens_the_process_sheet(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(layout, overview_sample(8));

    h.tap(&row_label(&overview_snapshot().rows[0]));
    h.until("the process sheet", |h| h.shows(OTHER_SIGNALS_BASIC));
}

both_layouts!(a_top_row_opens_the_process_sheet);

fn the_top_list_stops_at_its_layouts_rows(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(layout, overview_sample(8));
    let rows: Vec<ProcessRow> = (0..10)
        .map(|n| process(&format!("job-{n}"), "ed", "", 1.0, None))
        .collect();
    expect_mock_monitor_repository().push_snapshot(ProcessSnapshot {
        rows,
        total: 312,
        ..overview_snapshot()
    });
    h.until("the longer list", |h| h.shows("All 312 processes"));

    let limit = match layout {
        Layout::Tablet => TABLET_ROWS,
        _ => OVERVIEW_ROWS,
    };
    let listed = (0..10).filter(|n| h.shows(&format!("job-{n}"))).count();
    assert_eq!(listed, limit as usize, "{layout:?}");
}

both_layouts!(the_top_list_stops_at_its_layouts_rows);

fn an_empty_first_snapshot_shows_skeleton_rows_not_no_matches(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));
    expect_mock_monitor_repository().push_snapshot(ProcessSnapshot::default());
    h.pump();

    assert!(h.shows(LOADING), "{layout:?}: {:?}", h.texts());
    assert!(!h.shows(NO_MATCHES), "{layout:?}");

    h.tap("All processes");
    h.until("the processes page", |h| !h.shows(TOP_PROCESSES_TITLE));
    assert!(!h.shows(NO_MATCHES), "{layout:?}: {:?}", h.texts());
}

both_layouts!(an_empty_first_snapshot_shows_skeleton_rows_not_no_matches);

#[test]
fn the_row_stream_runs_only_while_the_overview_is_on_top() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(Layout::Compact, overview_sample(8));
    let mock = expect_mock_monitor_repository();

    let opens = mock.process_opens();
    assert_eq!(opens.len(), 1, "{opens:?}");
    assert_eq!(opens[0].limit, TABLET_ROWS);
    assert_eq!(opens[0].sort, ProcessSort::Cpu);
    assert_eq!(mock.open_watches(), 2, "the overview's vitals and rows");

    let (drops, screens) = (mock.watch_drops(), full_opens());
    h.tap(CPU_CARD_LABEL);
    h.until("the cpu route", |h| h.shows(&USAGE_TITLE.to_uppercase()));
    assert_eq!(
        full_opens(),
        screens,
        "the cpu view shares the overview's vitals"
    );
    assert_eq!(mock.watch_drops(), drops + 1, "the rows closed");
    assert_eq!(mock.open_watches(), 1, "one vitals stream, no rows");

    h.back_to_the_overview();
    h.until("the rows reopened", |_| {
        expect_mock_monitor_repository().process_opens().len() == 2
    });
    assert_eq!(mock.open_watches(), 2, "the vitals and the rows");
    assert_eq!(full_opens(), screens, "popping back kept the stream");

    let drops = mock.watch_drops();
    h.tap(BACK);
    h.until("sessions", Harness::on_sessions);
    assert_eq!(mock.watch_drops(), drops + 2, "the vitals and the rows");
    assert_eq!(mock.process_opens().len(), 2, "nothing reopened");
    assert!(mock.open_watches() <= 1, "at most the sessions summary");
}

fn a_stale_overview_keeps_its_readings_under_the_notice_and_wash(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(layout, overview_sample(8));

    expect_mock_monitor_repository().set_dropped(true);
    h.until("the stale strip", |h| h.shows_prefix(RECONNECTING));

    assert!(h.shows(RECONNECT_TITLE), "{:?}", h.texts());
    assert!(h.shows_prefix("numbers are from "), "{:?}", h.texts());
    for reading in ["63%", "9.8 GB", "cargo", "87%", "4.2 MB/s"] {
        assert!(h.shows(reading), "{reading} kept: {:?}", h.texts());
    }
    h.tap(CPU_CARD_LABEL);
    assert!(
        h.shows(TOP_PROCESSES_TITLE),
        "the wash takes the tap: {:?}",
        h.texts()
    );
    assert!(!h.shows(&USAGE_TITLE.to_uppercase()));
}

both_layouts!(a_stale_overview_keeps_its_readings_under_the_notice_and_wash);

#[test]
fn before_the_first_sample_the_tiles_show_dashes_and_the_list_skeleton_rows() {
    let _g = serial();
    let _ambient = setup();
    let colors = Palette::from_theme(&frust_glyph::baseline());
    let live = LiveSeries::new(20);
    let data = Overview {
        sample: None,
        host: None,
        cpu: &live.cpu_total,
        live: &live,
        processes: None,
    };
    let taps = OverviewTaps {
        on_cpu: Rc::new(|| {}),
        on_memory: Rc::new(|| {}),
        on_disks: Rc::new(|| {}),
        on_network: Rc::new(|| {}),
        on_processes: Rc::new(|| {}),
        on_open: Rc::new(|_| {}),
    };
    let mut root: RenderRoot<u32, AnyView<u32>> = RenderRoot::new();
    root.set_theme(Box::new(frust_glyph::baseline()));
    let mut logic = |_: &mut u32| {
        any(scroll_view(overview::<u32>(
            &data,
            &taps,
            OverviewForm::Phone,
            &colors,
        )))
    };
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
    assert!(labels.iter().any(|t| t == LOADING), "{labels:?}");
    assert!(labels.iter().any(|t| t == "All processes"), "{labels:?}");
    assert!(labels.iter().any(|t| t == CPU_CHART_LABEL), "{labels:?}");
    assert!(!labels.iter().any(|t| t == NO_MATCHES), "{labels:?}");
}

const SHORT_CPU: &str = "load 2.49 \u{b7} 10 cores";
const FULL_CPU: &str = "load 2.49 \u{b7} 10 cores \u{b7} 37\u{b0}C";

fn uneven_sample() -> VitalsSample {
    VitalsSample {
        load: Some(LoadAverage {
            one: 2.49,
            five: 1.18,
            fifteen: 0.92,
        }),
        temperatures: vec![Temperature {
            label: "Tctl".to_string(),
            celsius: 37.0,
        }],
        disks: vec![DiskVolume {
            mount: "/System/Volumes/Data".to_string(),
            fs: "apfs".to_string(),
            total_bytes: 100 * GIB,
            used_bytes: 92 * GIB,
        }],
        ..overview_sample(10)
    }
}

#[derive(Default)]
struct LineScene {
    strokes: Vec<Color>,
}

impl PaintScene for LineScene {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, _run: GlyphRun) {}
    fn stroke_path(&mut self, _origin: Point, _path: &BezPath, _width: f64, brush: &Brush) {
        if let Brush::Solid(color) = brush {
            self.strokes.push(*color);
        }
    }
}

struct Tile {
    card: Rect,
    slots: Vec<Rect>,
}

struct Laid {
    tiles: Vec<Tile>,
    charts: Vec<Rect>,
    texts: Vec<String>,
    lines: usize,
}

fn lay_out_overview(form: OverviewForm, width: f64, readings: usize) -> Laid {
    let colors = Palette::from_theme(&frust_glyph::baseline());
    let live = LiveSeries::new(20);
    for reading in 0..readings {
        live.cpu_total.push(20.0 + reading as f32 * 10.0);
        live.net_rx.push(1_000.0 + reading as f32 * 500.0);
    }
    let sample = uneven_sample();
    let data = Overview {
        sample: Some(&sample),
        host: None,
        cpu: &live.cpu_total,
        live: &live,
        processes: None,
    };
    let taps = OverviewTaps {
        on_cpu: Rc::new(|| {}),
        on_memory: Rc::new(|| {}),
        on_disks: Rc::new(|| {}),
        on_network: Rc::new(|| {}),
        on_processes: Rc::new(|| {}),
        on_open: Rc::new(|_| {}),
    };
    let mut root: RenderRoot<u32, AnyView<u32>> = RenderRoot::new();
    root.set_theme(Box::new(frust_glyph::baseline()));
    let mut logic = |_: &mut u32| any(scroll_view(overview::<u32>(&data, &taps, form, &colors)));
    let mut tcx = TextContext::new();
    settle_sized(
        &mut root,
        &mut logic,
        &mut 0,
        &mut tcx,
        Size::new(width, 874.0),
    );
    let mut scene = LineScene::default();
    root.paint(&mut scene, FrameTime::ZERO);

    let nodes = root.inspect();
    let bounds = |id| {
        nodes
            .iter()
            .find(|node| node.id == id)
            .expect("a listed child is in the tree")
            .bounds
    };
    let tiles = nodes
        .iter()
        .filter(|node| node.type_name.contains("GlyphCardWidget"))
        .map(|node| Tile {
            card: node.bounds,
            slots: node.children.iter().map(|id| bounds(*id)).collect(),
        })
        .collect();
    let charts = nodes
        .iter()
        .filter(|node| node.type_name.contains("SparklineWidget"))
        .map(|node| node.bounds)
        .collect();
    let mut texts = node_labels(&root);
    texts.extend(node_values(&root));
    Laid {
        tiles,
        charts,
        texts,
        lines: scene
            .strokes
            .iter()
            .filter(|color| **color == colors.cyan)
            .count(),
    }
}

fn assert_tiles_line_up(laid: &Laid, per_row: usize) {
    assert_eq!(laid.tiles.len(), 4);
    let footer = laid.tiles[0].slots[2].height();
    assert!(footer > 0.0);
    for row in laid.tiles.chunks(per_row) {
        let first = &row[0];
        for tile in row {
            assert_eq!(tile.card.y0, first.card.y0);
            assert_eq!(tile.card.height(), first.card.height());
            assert_eq!(tile.slots.len(), 3, "title, readout and footer");
            for (slot, other) in tile.slots.iter().zip(&first.slots) {
                assert_eq!(slot.y0, other.y0);
                assert_eq!(slot.height(), other.height());
            }
        }
    }
    for tile in &laid.tiles {
        assert_eq!(tile.slots[2].height(), footer);
    }
    assert_eq!(laid.charts.len(), 2);
    for chart in &laid.charts {
        assert!(chart.width() > 0.0, "{chart:?}");
        assert_eq!(chart.height(), footer);
    }
}

#[test]
fn the_phone_tiles_line_up_when_the_cpu_and_disk_lines_are_too_long() {
    let _g = serial();
    let _ambient = setup();
    let laid = lay_out_overview(OverviewForm::Phone, 402.0, 2);

    assert_tiles_line_up(&laid, 2);
    assert!(
        laid.texts.iter().any(|t| t == SHORT_CPU),
        "{:?}",
        laid.texts
    );
    assert!(
        !laid.texts.iter().any(|t| t == FULL_CPU),
        "{:?}",
        laid.texts
    );
    assert_eq!(laid.lines, 2, "both sparklines draw from two readings");
}

#[test]
fn the_wide_tiles_line_up_in_one_row_and_keep_the_temperature() {
    let _g = serial();
    let _ambient = setup();
    let laid = lay_out_overview(OverviewForm::Wide, 1_194.0, 2);

    assert_tiles_line_up(&laid, 4);
    assert!(laid.texts.iter().any(|t| t == FULL_CPU), "{:?}", laid.texts);
}

#[test]
fn a_sparkline_with_one_reading_stays_empty_at_its_height() {
    let _g = serial();
    let _ambient = setup();
    let laid = lay_out_overview(OverviewForm::Phone, 402.0, 1);

    assert_tiles_line_up(&laid, 2);
    assert_eq!(laid.lines, 0);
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

const USAGE: &str = "USAGE";
const LIVE_SPAN: &str = "LAST 60S";
const PAUSED: &str = "paused";

impl Harness {
    fn cpu_view(layout: Layout) -> Self {
        let mut h = Harness::pro(layout);
        h.push(MONITOR_ROUTE);
        h.until("the live strip", |h| h.shows(LIVE_3S));
        h.tap(CPU_CARD_LABEL);
        h.until("the cpu view", |h| h.shows(USAGE) && h.shows(LIVE_3S));
        h
    }

    fn chip_selected(&self, label: &str) -> bool {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::RadioButton && node.label() == Some(label))
            .and_then(|(_, node)| node.is_selected())
            .unwrap_or_else(|| panic!("no chip {label:?}: {:?}", self.texts()))
    }

    fn selected_chips(&self) -> Vec<&'static str> {
        RANGE_CHIPS
            .into_iter()
            .filter(|chip| self.chip_selected(chip))
            .collect()
    }

    fn push_sample(&mut self, sample: VitalsSample, shown: &str) {
        expect_mock_monitor_repository().push_sample(sample);
        self.until(shown, |h| h.shows(shown));
    }
}

fn history_calls(range: HistoryRange) -> usize {
    expect_mock_monitor_repository()
        .history_requests()
        .iter()
        .filter(|asked| **asked == range)
        .count()
}

#[test]
fn the_cpu_route_shares_one_full_stream_its_interval_and_its_pause_with_the_overview() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(Layout::Compact);
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));
    let mock = expect_mock_monitor_repository();
    h.tap(MENU_BUTTON);
    h.tap("5 s");
    h.until("the 5 s stream", |h| h.shows(LIVE_5S));
    let screens = full_opens();

    h.tap(CPU_CARD_LABEL);
    h.until("the cpu view", |h| h.shows(USAGE));
    assert!(h.shows(LIVE_5S), "the overview's interval: {:?}", h.texts());
    assert_eq!(full_opens(), screens, "no second stream");
    assert_eq!(mock.open_watches(), 1, "exactly one open vitals stream");
    assert!(
        h.shows("AMD Ryzen 7 7840U \u{b7} 16 cores"),
        "{:?}",
        h.texts()
    );
    let clocked = VitalsSample {
        cpu_freq_mhz: Some(2_400),
        ..overview_sample(8)
    };
    h.push_sample(clocked, "AMD Ryzen 7 7840U \u{b7} 8 cores \u{b7} 2.4 GHz");
    assert!(h.shows("54\u{b0}C"), "the temperature on the right");

    h.back_to_the_overview();
    assert_eq!(full_opens(), screens, "popping back keeps the stream");
    h.tap(MENU_BUTTON);
    h.tap(PAUSE_LABEL);
    h.until("the pause", |h| h.shows(PAUSED));
    h.tap(CPU_CARD_LABEL);
    h.until("the cpu view", |h| h.shows(USAGE));
    assert!(h.shows(PAUSED), "the overview's pause: {:?}", h.texts());
    assert_eq!(mock.open_watches(), 0);

    h.back_to_the_overview();
    h.tap(MENU_BUTTON);
    h.tap(RESUME_LABEL);
    h.until("the resume", |h| h.shows(LIVE_5S));
    let resumed = full_opens();
    h.tap(BACK);
    h.until("sessions", Harness::on_sessions);
    assert!(mock.open_watches() <= 1, "at most the sessions summary");
    assert_eq!(full_opens(), resumed, "nothing reopened after leaving");
}

#[test]
fn the_range_chips_fetch_once_keep_the_last_selection_and_toast_a_failure() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::cpu_view(Layout::Compact);
    assert_eq!(h.selected_chips(), ["1m"]);
    assert!(h.shows(LIVE_SPAN), "{:?}", h.texts());
    assert!(h.shows(USAGE_CHART_LABEL));

    h.tap("15m");
    h.until("the 15m range", |h| h.shows("LAST 15M"));
    assert_eq!(history_calls(HistoryRange::FifteenMinutes), 1);
    assert_eq!(h.selected_chips(), ["15m"]);

    h.tap("5m");
    h.tap("1h");
    h.until("the 1h range", |h| h.shows("LAST 1H"));
    assert_eq!(h.selected_chips(), ["1h"]);

    expect_monitor_controller().set_paused(true);
    h.until("the pause", |h| h.shows(PAUSED));
    app_toasts().clear();
    let mock = expect_mock_monitor_repository();
    mock.set_disabled(true);
    h.tap("15m");
    h.until("the failure toast", |_| {
        !app_toasts().pending_untracked().is_empty()
    });
    mock.set_disabled(false);
    h.pump();
    assert_eq!(h.selected_chips(), ["1h"], "the previous chip stays");
    assert!(h.shows("LAST 1H"));
    assert_eq!(history_calls(HistoryRange::FifteenMinutes), 2);
}

#[test]
fn back_restores_the_live_minute_on_the_next_cpu_visit() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::cpu_view(Layout::Compact);
    h.tap("15m");
    h.until("the 15m range", |h| h.shows("LAST 15M"));

    h.back_to_the_overview();
    h.tap(CPU_CARD_LABEL);
    h.until("the cpu view", |h| h.shows(USAGE));

    assert_eq!(h.selected_chips(), ["1m"]);
    assert!(h.shows(LIVE_SPAN), "{:?}", h.texts());
    assert_eq!(history_calls(HistoryRange::FifteenMinutes), 1);
}

#[test]
fn the_usage_legend_appears_only_with_the_hosts_split() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::cpu_view(Layout::Compact);
    let split = VitalsSample {
        cpu_user_percent: Some(48.0),
        cpu_system_percent: Some(12.0),
        cpu_iowait_percent: Some(3.0),
        ..overview_sample(8)
    };
    h.push_sample(split, "user 48%");
    for entry in ["system 12%", "iowait 3%", "idle 37%"] {
        assert!(h.shows(entry), "{entry}: {:?}", h.texts());
    }

    let bare = VitalsSample {
        cpu_user_percent: None,
        cpu_system_percent: None,
        cpu_percent: 41.0,
        ..overview_sample(8)
    };
    h.push_sample(bare, "41");
    assert!(
        !h.texts()
            .iter()
            .any(|t| t.starts_with("user ") || t.starts_with("idle ")),
        "{:?}",
        h.texts()
    );
}

#[test]
fn eight_cores_draw_eight_rows_and_sixty_four_draw_the_grid() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::cpu_view(Layout::TallCompact);
    expect_mock_monitor_repository().push_sample(overview_sample(8));
    h.until("eight rows", |h| h.shows("core 7") && !h.shows("core 8"));

    assert!(h.shows(&CORES_TITLE.to_uppercase()));
    for core in 0..8 {
        assert!(h.shows(&format!("core {core}")), "{core}: {:?}", h.texts());
    }
    for percent in ["0%", "7%", "49%"] {
        assert!(h.shows(percent), "{percent}: {:?}", h.texts());
    }
    assert!(!h.shows(CORE_GRID_LABEL));

    h.push_sample(overview_sample(64), CORE_GRID_LABEL);
    assert!(!h.shows("core 0"), "{:?}", h.texts());
}

#[test]
fn the_system_card_lists_the_slow_facts_and_omits_absent_temperatures() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::cpu_view(Layout::TallCompact);
    h.push_sample(overview_sample(8), "2.41");

    assert!(h.shows(&SYSTEM_TITLE.to_uppercase()));
    for fact in [
        "LOAD 1M",
        "1.18",
        "0.92",
        "TASKS",
        "214",
        "TCTL",
        "54\u{b0}C",
        "UPTIME",
    ] {
        assert!(h.shows(fact), "{fact}: {:?}", h.texts());
    }
    assert!(!h.shows("FREQUENCY"), "no frequency reported");

    let cold = VitalsSample {
        temperatures: Vec::new(),
        process_count: None,
        ..overview_sample(8)
    };
    expect_mock_monitor_repository().push_sample(cold);
    h.until("no temperature", |h| !h.shows("TCTL"));
    assert!(
        !h.texts().iter().any(|t| t.contains('\u{b0}')),
        "{:?}",
        h.texts()
    );
    assert!(!h.shows("TASKS"));
    assert!(h.shows("LOAD 1M"));
}

const ACTIVE_SORT: &str = "Sort: cpu \u{25be}";
const SERVER_VERSION: &str = "0.7.1";
const CARGO_PID: u32 = 48_213;
const CARGO_START: i64 = 1_790_085_000;
const CARGO_COMMAND: &str = "cargo build --workspace --release";
const SCRIM: Point = Point::new(195.0, 40.0);

#[allow(clippy::too_many_arguments)]
fn listed(
    pid: u32,
    parent_pid: Option<u32>,
    name: &str,
    user: &str,
    command: &str,
    cpu: f32,
    memory: Option<u64>,
    threads: Option<u32>,
) -> ProcessRow {
    ProcessRow {
        pid,
        parent_pid,
        name: name.to_string(),
        command: command.to_string(),
        user: user.to_string(),
        cpu_percent: cpu,
        memory_bytes: memory,
        threads,
        start_unix_s: 1_790_000_000 + i64::from(pid),
        cpu_time_ms: 0,
        state: ProcessState::Sleeping,
    }
}

fn cargo_row() -> ProcessRow {
    ProcessRow {
        start_unix_s: CARGO_START,
        cpu_time_ms: (6 * 60 + 12) * 1_000,
        state: ProcessState::Running,
        ..listed(
            CARGO_PID,
            Some(47_120),
            "cargo",
            "ed",
            CARGO_COMMAND,
            61.4,
            Some(12 * GIB / 10),
            Some(17),
        )
    }
}

fn process_table() -> ProcessSnapshot {
    ProcessSnapshot {
        revision: 7,
        unix_ms: 1_790_086_500_000,
        total: 214,
        running: 3,
        rows: vec![
            listed(
                3_100,
                Some(1),
                "zellij",
                "ed",
                "zellij --server",
                6.3,
                Some(184 * MIB),
                None,
            ),
            cargo_row(),
            listed(
                47_120,
                Some(3_100),
                "zsh",
                "ed",
                "-zsh",
                0.2,
                Some(6 * MIB),
                None,
            ),
            listed(12, Some(2), "kworker", "root", "", 0.0, None, None),
        ],
    }
}

fn without_commands(mut snapshot: ProcessSnapshot) -> ProcessSnapshot {
    snapshot.rows.iter_mut().for_each(|row| row.command.clear());
    snapshot
}

fn last_open() -> ProcessQuery {
    expect_mock_monitor_repository()
        .process_opens()
        .last()
        .cloned()
        .expect("the processes view opened a stream")
}

fn label_of(name: &str) -> String {
    let table = process_table();
    let row = table
        .rows
        .iter()
        .find(|row| row.name == name)
        .expect("a listed process");
    row_label(row)
}

impl Harness {
    fn processes(layout: Layout) -> Self {
        app_toasts().clear();
        let mut h = Harness::pro(layout);
        h.push(MONITOR_ROUTE);
        h.until("the live strip", |h| h.shows(LIVE_3S));
        h.push(monitor_location(MonitorView::Processes));
        h.until("the processes view", |h| {
            h.shows(ACTIVE_SORT) && h.shows(LIVE_3S)
        });
        h.show_table(process_table());
        h
    }

    fn show_table(&mut self, snapshot: ProcessSnapshot) {
        let shown = row_label(&snapshot.rows[0]);
        expect_mock_monitor_repository().push_snapshot(snapshot);
        self.until("the table", |h| h.shows(&shown));
    }

    fn open_sheet(&mut self, name: &str) {
        self.tap(&label_of(name));
        self.until("the process sheet", |h| h.shows("pid"));
    }

    fn close_sheet(&mut self) {
        tap(&mut self.root, &mut self.state, SCRIM);
        self.settle();
        self.pump();
        self.until("the sheet closed", |h| !h.shows("pid"));
    }

    /// The Glyph menu's rows share the menu's bounds, so the pick pops the page as a row would.
    fn pick_sort(&mut self, button: &str, sort: ProcessSort) {
        let rest = self.state.overlays.depth();
        self.tap(button);
        assert_eq!(self.state.overlays.depth(), rest + 1, "the sort menu is up");
        let index = SORTS.iter().position(|s| *s == sort).expect("a sort key");
        self.state.overlays.pop_with_result(PopResult::of(index));
        self.settle();
        self.pump();
        self.until("the menu closed", |h| h.state.overlays.depth() == rest);
    }

    fn type_filter(&mut self, typed: &str) {
        let field = node_center_by_role(&self.root, Role::TextInput).expect("the filter field");
        tap(&mut self.root, &mut self.state, field);
        self.settle();
        for c in typed.chars() {
            self.root.event(&mut self.state, &char_key(&c.to_string()));
        }
        self.settle();
    }

    /// The dialog sits above the sheet, so its action is the last node with the label.
    fn confirm_raw(&mut self, label: &str) {
        let action = node_centers_by_label(&self.root, label)
            .last()
            .copied()
            .unwrap_or_else(|| panic!("no {label:?} action: {:?}", self.texts()));
        tap(&mut self.root, &mut self.state, action);
    }

    fn confirm(&mut self, label: &str) {
        self.confirm_raw(label);
        self.settle();
        self.pump();
    }

    fn disabled(&self, label: &str) -> bool {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
            .map(|(_, node)| node.is_disabled())
            .unwrap_or_else(|| panic!("no button {label:?}: {:?}", self.texts()))
    }

    fn toasted(&self, message: &str) -> bool {
        app_toasts()
            .pending_untracked()
            .iter()
            .any(|toast| toast == message)
    }
}

fn set_server_version(version: &str) {
    let connection = expect_connection_controller();
    let mut info = connection.server_info.get_untracked().expect("connected");
    info.server_version = version.to_string();
    connection.server_info.set(Some(info));
}

#[test]
fn the_list_keeps_the_servers_order_and_requeries_on_filter_and_sort() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();

    assert!(h.shows("214 processes \u{b7} 3 running"), "{:?}", h.texts());
    let texts = h.texts();
    let at = |name: &str| texts.iter().position(|t| *t == label_of(name));
    assert!(at("zellij") < at("cargo"), "{texts:?}");
    assert!(at("cargo") < at("zsh"));
    assert!(at("zsh") < at("kworker"));
    assert!(h.shows(ACTIVE_SORT), "{texts:?}");

    let before = mock.process_opens().len();
    h.type_filter("car");
    h.until("the debounced reopen", |_| {
        expect_mock_monitor_repository().process_opens().len() > before
    });
    let quiet = Instant::now() + FILTER_DEBOUNCE * 2;
    while Instant::now() < quiet {
        h.pump();
    }
    let filtered = mock.process_opens()[before..].to_vec();
    assert_eq!(
        filtered.len(),
        1,
        "one reopen for the whole word: {filtered:?}"
    );
    assert_eq!(filtered[0].filter, "car");

    let before = mock.process_opens().len();
    h.pick_sort(ACTIVE_SORT, ProcessSort::Memory);
    let chosen = last_open();
    assert_eq!(mock.process_opens().len(), before + 1);
    assert_eq!(
        (chosen.sort, chosen.reverse, chosen.filter.as_str()),
        (ProcessSort::Memory, false, "car")
    );
    let descending = sort_button_label(ProcessSort::Memory, false);
    assert!(h.shows(&descending), "{:?}", h.texts());

    h.pick_sort(&descending, ProcessSort::Memory);
    let flipped = last_open();
    assert_eq!(mock.process_opens().len(), before + 2);
    assert_eq!((flipped.sort, flipped.reverse), (ProcessSort::Memory, true));
    assert!(h.shows(&sort_button_label(ProcessSort::Memory, true)));

    expect_mock_monitor_repository().push_snapshot(ProcessSnapshot {
        rows: Vec::new(),
        ..process_table()
    });
    h.until("the empty result", |h| h.shows(NO_MATCHES));
}

#[test]
fn the_sort_button_opens_a_menu_of_the_sort_keys() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let opens = expect_mock_monitor_repository().process_opens().len();
    assert!(!h.shows("memory") && !h.shows("pid"), "{:?}", h.texts());

    h.tap(ACTIVE_SORT);

    for sort in SORTS {
        let entry = sort_label(sort, ProcessSort::Cpu, false);
        assert!(h.shows(&entry), "{entry}: {:?}", h.texts());
    }
    assert_eq!(
        expect_mock_monitor_repository().process_opens().len(),
        opens
    );
}

#[test]
fn a_row_reads_its_name_over_the_command_with_the_numbers_at_the_right() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let colors = Palette::from_theme(&active_theme());
    let row = bounds_where(&h, |t| t == label_of("cargo"))[0];
    let mut scene = InkScene::default();
    h.root.paint(&mut scene, FrameTime::ZERO);
    let mut runs: Vec<(Point, Brush)> = scene
        .runs
        .into_iter()
        .filter(|(at, _)| at.y > row.y0 && at.y < row.y1)
        .collect();
    runs.sort_by(|a, b| a.0.x.total_cmp(&b.0.x).then(a.0.y.total_cmp(&b.0.y)));

    // A cut command paints its ellipsis as a run of its own, between the command and the numbers.
    assert!(runs.len() >= 4, "name, command, cpu, memory: {runs:?}");
    let [name, command] = [&runs[0], &runs[1]];
    let [cpu, memory] = [&runs[runs.len() - 2], &runs[runs.len() - 1]];
    assert_eq!(name.0.x, command.0.x, "{runs:?}");
    assert!(name.0.y < command.0.y, "{runs:?}");
    assert_eq!(name.1, Brush::Solid(colors.fg));
    assert_eq!(command.1, Brush::Solid(colors.fg_dim));
    assert!(cpu.0.x > row.x1 - 140.0 && memory.0.x > cpu.0.x, "{runs:?}");
}
#[test]
fn opening_a_row_pins_it_shows_the_command_and_closing_releases_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();

    h.open_sheet("cargo");

    assert_eq!(last_open().pinned, Some((CARGO_PID, CARGO_START)));
    for line in [
        CARGO_COMMAND,
        "running",
        "pid",
        "48213 \u{b7} 17 threads",
        "parent",
        "zsh (47120)",
        "user",
        "started",
        "cpu \u{b7} mem",
        "61.4% \u{b7} 1.2 GB",
        OTHER_SIGNALS_BASIC,
        signal_label(ProcessSignal::Term),
        signal_label(ProcessSignal::Kill),
        &PROCESS_CHART_TITLE.to_uppercase(),
        PROCESS_CHART_LABEL,
    ] {
        assert!(h.shows(line), "{line}: {:?}", h.texts());
    }
    assert!(
        h.texts()
            .iter()
            .any(|t| t.ends_with(" \u{b7} cpu time 6m 12s")),
        "{:?}",
        h.texts()
    );
    for absent in ["tree", "nice", "NICE", "Interrupt", "Hang up", "Pause"] {
        assert!(!h.shows(absent), "{absent}: {:?}", h.texts());
    }

    h.tap(OTHER_SIGNALS_BASIC);
    assert!(
        h.shows("Interrupt") && h.shows("Hang up"),
        "{:?}",
        h.texts()
    );
    assert!(!h.shows("Pause"), "no capability: {:?}", h.texts());
    assert!(!h.shows(OTHER_SIGNALS_BASIC));

    h.close_sheet();
    assert_eq!(
        last_open().pinned,
        None,
        "closing the sheet releases the pin"
    );
    assert!(mock.signals().is_empty());
}
#[test]
fn a_read_only_token_sees_no_command_and_no_signal_controls() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    expect_connection_controller().is_read_only.set(true);
    let read_only = without_commands(ProcessSnapshot {
        revision: 8,
        ..process_table()
    });
    mock.push_snapshot(read_only);
    h.pump();

    h.open_sheet("cargo");

    assert!(h.shows(READ_ONLY_NOTE), "{:?}", h.texts());
    for absent in [
        CARGO_COMMAND,
        OTHER_SIGNALS,
        OTHER_SIGNALS_BASIC,
        "Terminate",
        "Kill",
        "Interrupt",
        "Hang up",
    ] {
        assert!(!h.shows(absent), "{absent}: {:?}", h.texts());
    }
    for target in [
        READ_ONLY_NOTE,
        "cargo",
        PROCESS_CHART_LABEL,
        "cpu \u{b7} mem",
    ] {
        h.tap_text(target);
    }
    h.close_sheet();
    assert!(mock.signals().is_empty(), "{:?}", mock.signals());
}

#[test]
fn kill_confirms_naming_the_process_pid_host_and_version_and_sends_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    set_server_version(SERVER_VERSION);
    h.open_sheet("cargo");
    let title = confirm_title(ProcessSignal::Kill, "cargo");

    h.tap("Kill");
    h.until("the confirmation", |h| h.shows(&title));
    let body = h
        .texts()
        .into_iter()
        .find(|t| t.starts_with("SIGKILL"))
        .unwrap_or_else(|| panic!("no body: {:?}", h.texts()));
    for part in ["48213", HOST, SERVER_VERSION] {
        assert!(body.contains(part), "{part}: {body}");
    }
    assert!(title.contains("cargo"));

    h.tap("Cancel");
    h.until("the dialog gone", |h| !h.shows(&title));
    assert!(mock.signals().is_empty(), "Cancel sends nothing");
    assert!(h.shows(OTHER_SIGNALS_BASIC), "the sheet stays");

    h.tap("Kill");
    h.until("the confirmation", |h| h.shows(&title));
    h.confirm("Kill");
    let toast = sent_toast(ProcessSignal::Kill, "cargo");
    h.until("the sent toast", |h| h.toasted(&toast));
    h.until("the sheet closed", |h| !h.shows(OTHER_SIGNALS_BASIC));

    assert_eq!(
        mock.signals(),
        [(CARGO_PID, CARGO_START, ProcessSignal::Kill)]
    );
    assert_eq!(toast, "Sent SIGKILL to cargo");
}

#[test]
fn a_failing_signal_leaves_the_sheet_open_and_toasts_the_failure() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    let failure = AppFailure::Network("refused".to_string());
    mock.fail_signal(Some(failure.clone()));
    h.open_sheet("cargo");

    h.tap("Terminate");
    h.until("the confirmation", |h| {
        h.shows(&confirm_title(ProcessSignal::Term, "cargo"))
    });
    h.confirm("Terminate");
    h.until("the failure toast", |h| h.toasted(&failure.user_message()));

    assert_eq!(
        mock.signals(),
        [(CARGO_PID, CARGO_START, ProcessSignal::Term)]
    );
    assert!(
        h.shows(OTHER_SIGNALS_BASIC),
        "the sheet stays: {:?}",
        h.texts()
    );
    assert!(!h.disabled("Terminate"), "a retry is allowed");
    mock.fail_signal(None);
}

#[test]
fn a_second_confirm_while_one_is_in_flight_sends_one_call() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    h.open_sheet("cargo");
    let title = confirm_title(ProcessSignal::Kill, "cargo");
    h.tap("Kill");
    h.until("the confirmation", |h| h.shows(&title));

    h.confirm_raw("Kill");
    h.confirm_raw("Kill");
    h.settle();

    assert!(!h.shows(&title), "{:?}", h.texts());
    assert!(h.disabled("Kill"), "in flight: {:?}", h.texts());
    assert!(h.disabled("Terminate"));
    let again = node_center_by_label(&h.root, "Kill").expect("the sheet's Kill");
    tap(&mut h.root, &mut h.state, again);
    h.settle();
    assert!(
        !h.shows(&title),
        "no second confirmation while one is in flight"
    );

    let toast = sent_toast(ProcessSignal::Kill, "cargo");
    h.until("the sent toast", |h| h.toasted(&toast));
    assert_eq!(mock.signals().len(), 1, "{:?}", mock.signals());
}

fn all_signals() -> Vec<ProcessSignal> {
    let mut signals = SIGNALS.to_vec();
    signals.extend(OTHER_SIGNAL_SET);
    signals.extend(EXTENDED_SIGNAL_SET);
    signals
}

fn support_extended_signals() {
    let connection = expect_connection_controller();
    let mut info = connection.server_info.get_untracked().expect("connected");
    info.capabilities.insert(CAP_SIGNALS_EXTENDED.to_string());
    connection.server_info.set(Some(info));
}

impl Harness {
    /// Taps the signal's button, checks the dialog's words and confirms it.
    fn send_signal(&mut self, signal: ProcessSignal) {
        let (label, title) = (signal_label(signal), confirm_title(signal, "cargo"));
        self.tap(label);
        self.until("the confirmation", |h| h.shows(&title));
        let body = confirm_body(signal, CARGO_PID, HOST, SERVER_VERSION);
        assert!(self.shows(&body), "{body}: {:?}", self.texts());
        self.confirm(label);
        let toast = sent_toast(signal, "cargo");
        self.until("the sent toast", |h| h.toasted(&toast));
    }
}

#[test]
fn every_one_of_the_nine_signals_sends_from_the_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    set_server_version(SERVER_VERSION);
    support_extended_signals();
    h.settle();

    for signal in all_signals() {
        h.open_sheet("cargo");
        if !SIGNALS.contains(&signal) {
            h.tap(OTHER_SIGNALS);
        }
        h.send_signal(signal);
        h.until("the sheet closed", |h| !h.shows("pid"));
    }

    let sent: Vec<ProcessSignal> = mock.signals().iter().map(|sent| sent.2).collect();
    assert_eq!(sent, all_signals());
    assert_eq!(sent.len(), 9);
}

#[test]
fn a_vanished_process_reads_exited_and_disables_the_signals() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    h.open_sheet("cargo");

    let mut gone = process_table();
    gone.rows.retain(|row| row.pid != CARGO_PID);
    mock.push_snapshot(gone);
    h.until("the exited sheet", |h| h.shows(EXITED));

    assert!(!h.shows("61.4% \u{b7} 1.2 GB"), "{:?}", h.texts());
    assert!(!h.shows("started"), "{:?}", h.texts());
    assert!(h.disabled("Kill") && h.disabled("Terminate"));
    let kill = node_center_by_label(&h.root, "Kill").expect("the sheet's Kill");
    tap(&mut h.root, &mut h.state, kill);
    h.settle();
    h.pump();
    assert!(!h.shows(&confirm_title(ProcessSignal::Kill, "cargo")));
    assert!(mock.signals().is_empty());
}

#[test]
fn a_row_without_threads_or_memory_shows_dashes_not_zero() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    h.open_sheet("kworker");

    let texts = h.texts();
    assert!(h.shows(&format!("0.0% \u{b7} {DASH}")), "{texts:?}");
    assert!(h.shows("12"), "the pid alone: {texts:?}");
    assert!(!texts.iter().any(|t| t.contains("threads")), "{texts:?}");
    assert!(!texts.iter().any(|t| t == "0"), "{texts:?}");
    assert!(h.shows("2"), "the parent's pid: {texts:?}");
    assert!(h.shows("root"));
}
#[test]
fn a_server_switch_under_an_open_sheet_never_signals_the_new_server() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    h.open_sheet("cargo");

    expect_connection_controller().switch_to(target(OTHER_HOST), |_| {});
    give_host_vitals();
    h.until("the sheet gives the process up", |h| {
        h.shows(EXITED) || !h.shows(OTHER_SIGNALS_BASIC)
    });

    if let Some(kill) = node_center_by_label(&h.root, "Kill") {
        tap(&mut h.root, &mut h.state, kill);
        h.settle();
        h.pump();
    }
    assert!(!h.shows(&confirm_title(ProcessSignal::Kill, "cargo")));
    assert!(mock.signals().is_empty());
}

impl Harness {
    fn resize(&mut self, layout: Layout) {
        self.size = layout.size();
        support::reprovide_metrics(metrics_at(self.size.width, self.size.height));
        self.settle();
        self.pump();
    }
}

#[test]
fn a_paused_overview_shows_no_row_of_the_old_server_after_a_switch() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(Layout::Compact, overview_sample(8));
    expect_monitor_controller().set_paused(true);
    h.until("the pause", |h| h.shows(PAUSED));
    assert!(h.shows("cargo"), "the rows hold still: {:?}", h.texts());

    expect_connection_controller().switch_to(target(OTHER_HOST), |_| {});
    give_host_vitals();
    h.until("the paused overview on the new server", |h| {
        h.shows(OTHER_HOST) && h.shows(PAUSED)
    });
    h.pump();

    for old in ["cargo", "kworker", "zellij", "muxrd"] {
        assert!(!h.shows(old), "{old}: {:?}", h.texts());
    }
}

#[test]
fn a_paused_processes_route_streams_nothing_keeps_its_rows_and_resumes_one_list() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::processes(Layout::Compact);
    let mock = expect_mock_monitor_repository();
    let (opened, query) = (mock.process_opens().len(), last_open());

    expect_monitor_controller().set_paused(true);
    h.until("the pause", |h| h.shows(PAUSED));
    assert_eq!(mock.open_watches(), 0, "no vitals and no process stream");
    assert!(h.shows(&label_of("cargo")), "{:?}", h.texts());
    assert!(h.shows(&label_of("kworker")));

    let depth = h.state.overlays.depth();
    h.tap(ACTIVE_SORT);
    h.tap(&label_of("cargo"));
    h.pump();
    assert_eq!(
        h.state.overlays.depth(),
        depth,
        "no sort menu on a still list"
    );
    assert!(h.shows(ACTIVE_SORT), "{:?}", h.texts());
    assert!(!h.shows(PROCESS_CHART_LABEL), "no sheet on a still list");

    expect_monitor_controller().set_paused(false);
    h.until("the resume", |h| h.shows(LIVE_3S));
    assert_eq!(mock.process_opens().len(), opened + 1, "one reopen");
    assert_eq!(last_open(), query, "the same query");
    assert_eq!(mock.open_watches(), 2, "the vitals and the list");
}

#[test]
fn a_failed_range_fetch_on_the_full_band_cpu_route_toasts_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::overview_with(Layout::Tablet, overview_sample(8));
    let mock = expect_mock_monitor_repository();
    h.tap(CPU_CARD_LABEL);
    h.until("the cpu view", |h| h.shows(USAGE));
    expect_monitor_controller().set_paused(true);
    h.until("the pause", |h| h.shows(PAUSED));

    app_toasts().clear();
    mock.set_disabled(true);
    h.tap("15m");
    h.until("the failure toast", |_| {
        !app_toasts().pending_untracked().is_empty()
    });
    h.pump();
    mock.set_disabled(false);

    let toasts = app_toasts().pending_untracked();
    assert_eq!(toasts.len(), 1, "{toasts:?}");
}

fn leaving_every_monitor_route_closes_every_monitor_stream(layout: Layout) {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(layout);
    let mock = expect_mock_monitor_repository();
    let sessions = mock.open_watches();
    h.push(MONITOR_ROUTE);
    h.until("the live strip", |h| h.shows(LIVE_3S));
    for view in [MonitorView::Processes, MonitorView::Cpu] {
        h.push(monitor_location(view));
        h.until("the sub-route", |h| {
            !h.shows(MENU_BUTTON) && h.shows(LIVE_3S)
        });
        h.back_to_the_overview();
    }
    let (screens, lists) = (full_opens(), mock.process_opens().len());

    h.leave();
    h.until("sessions", Harness::on_sessions);
    h.until("only the sessions streams", |_| {
        expect_mock_monitor_repository().open_watches() == sessions
    });
    h.pump();

    assert_eq!(mock.open_watches(), sessions, "{layout:?}");
    assert_eq!(full_opens(), screens, "{layout:?}: no vitals reopened");
    assert_eq!(mock.process_opens().len(), lists, "{layout:?}");
}

both_layouts!(leaving_every_monitor_route_closes_every_monitor_stream);

// The workbench stage: the same monitor on a tablet with the workbench frame mounted.

const SEEDED_STAGE_IDENTITY: &str = "Arch Linux rolling \u{b7} x86_64";
const USER_HEADING_LABEL: &str = "USER";
const DISMISS_BANNER: &str = "Dismiss";

/// What the stage table's row reads as: its cells, joined.
fn stage_row_label(row: &ProcessRow) -> String {
    let user = if row.user.is_empty() {
        "\u{2014}"
    } else {
        &row.user
    };
    format!(
        "{}, {}, {user}, {:.1}, {}",
        row.pid,
        row.name,
        row.cpu_percent,
        muxr::features::monitor::presentation::widgets::process_memory(row)
    )
}

impl Harness {
    /// A Pro mount on the monitor route, the page bar and a live stream showing.
    fn stage(layout: Layout) -> Self {
        app_toasts().clear();
        let mut h = Harness::mount(layout);
        h.settle();
        expect_connection_controller().connect(target(HOST));
        give_host_vitals();
        h.settle();
        h.push("/sessions");
        grant_pro();
        h.settle();
        h.push(MONITOR_ROUTE);
        h.until("the monitor page", |h| {
            h.shows(MONITOR_TITLE) && h.shows(LIVE_3S)
        });
        h
    }

    /// Dismisses the needs-you card, which lies over the table's top rows and the docked inspector.
    fn dismiss_card(&mut self) {
        for _ in 0..30 {
            if self.shows(DISMISS_BANNER) {
                self.tap(DISMISS_BANNER);
                return;
            }
            self.pump();
        }
    }

    /// The stage's overview with a known sample and rows on the tiles and the list.
    fn stage_with_readings(layout: Layout) -> Self {
        let mut h = Harness::stage(layout);
        let mock = expect_mock_monitor_repository();
        mock.push_sample(overview_sample(8));
        mock.push_snapshot(overview_snapshot());
        h.until("the readings", |h| {
            h.shows("63%") && h.shows("All 214 processes")
        });
        h.dismiss_card();
        h
    }

    fn stage_with_table(layout: Layout) -> Self {
        let mut h = Harness::stage(layout);
        h.push(MONITOR_PROCESSES_ROUTE);
        h.until("the table page", |h| h.shows(STAGE_PROCESSES_TITLE));
        h.show_stage_table(process_table());
        h.dismiss_card();
        h
    }

    fn show_stage_table(&mut self, snapshot: ProcessSnapshot) {
        let first = stage_row_label(&snapshot.rows[0]);
        expect_mock_monitor_repository().push_snapshot(snapshot);
        self.until("the table", |h| h.shows(&first));
    }

    /// The range control's segment, not a session age that reads the same. The tabs share the
    /// list's bounds, so the point is the segment's own share of them.
    fn tap_tab(&mut self, label: &str) {
        let update = self.root.semantics();
        let named = update
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::Tab && node.label() == Some(label))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("no tab {label:?}: {:?}", self.texts()));
        let tabs: Vec<_> = update
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Tab && node.bounds() == Some(named))
            .collect();
        let at = tabs
            .iter()
            .position(|(_, node)| node.label() == Some(label))
            .unwrap_or_else(|| panic!("no tab {label:?}: {:?}", self.texts()));
        let bounds = tabs[at].1.bounds().expect("the tab has bounds");
        let share = (at as f64 * 2.0 + 1.0) / (tabs.len() as f64 * 2.0);
        let centre = Point::new(
            bounds.x0 + (bounds.x1 - bounds.x0) * share,
            (bounds.y0 + bounds.y1) / 2.0,
        );
        tap(&mut self.root, &mut self.state, centre);
        self.settle();
        self.pump();
    }

    /// Wheels the stage's scrolling column down by `lines` at its middle.
    fn wheel_down(&mut self, lines: f64) {
        let position = Point::new(self.size.width / 2.0, self.size.height / 2.0);
        let delta = ScrollDelta::Lines(0.0, lines);
        self.root
            .event(&mut self.state, &InputEvent::Scroll { position, delta });
        self.settle();
        self.pump();
    }

    fn dock(&mut self, name: &str) {
        let row = process_table()
            .rows
            .into_iter()
            .find(|row| row.name == name)
            .expect("a listed process");
        self.tap(&stage_row_label(&row));
        self.until("the docked inspector", |h| h.shows(PANEL_CLOSE));
    }
}

/// The stage's page bar, the page's only header.
const PAGE_BAR: f64 = 44.0;

/// The bounds of every node whose label or value `wanted` accepts.
fn bounds_where(h: &Harness, wanted: impl Fn(&str) -> bool) -> Vec<frust_core::accesskit::Rect> {
    h.root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| {
            [node.label(), node.value()]
                .into_iter()
                .flatten()
                .any(&wanted)
        })
        .filter_map(|(_, node)| node.bounds())
        .collect()
}

#[test]
fn the_page_bar_names_the_server_its_uptime_the_range_and_pause() {
    let _g = serial();
    let _ambient = setup();
    let sub = format!("{HOST} \u{b7} up ");
    for layout in [Layout::WorkbenchFull, Layout::WorkbenchNarrow] {
        let h = Harness::stage(layout);

        for text in [MONITOR_TITLE, "60s", "5m", PAUSE_BUTTON] {
            let found = bounds_where(&h, |t| t == text);
            assert!(
                found.iter().any(|b| b.y1 <= PAGE_BAR),
                "{layout:?} {text}: {found:?} {:?}",
                h.texts()
            );
            assert!(
                found.iter().all(|b| b.y1 <= PAGE_BAR),
                "{layout:?} {text}: drawn again in the page: {found:?}"
            );
        }
        let summary = bounds_where(&h, |t| t.starts_with(&sub));
        assert!(
            !summary.is_empty() && summary.iter().all(|b| b.y1 <= PAGE_BAR),
            "{layout:?}: {summary:?} {:?}",
            h.texts()
        );
        assert!(!h.shows("monitor"), "{layout:?}: no second header");
        assert!(
            !h.has_bar(),
            "{layout:?}: the page bar is the top, not the phone's"
        );
        assert!(!h.shows(MENU_BUTTON), "{layout:?}");
    }
}

#[test]
fn the_host_line_and_link_state_top_the_page_body() {
    let _g = serial();
    let _ambient = setup();
    // The status row is 32 pt tall under the 44 pt bar.
    let expected = PAGE_BAR + 16.0;
    for layout in [Layout::WorkbenchFull, Layout::WorkbenchNarrow] {
        let h = Harness::stage(layout);
        let identity = bounds_where(&h, |t| t == SEEDED_STAGE_IDENTITY);
        let link = bounds_where(&h, |t| t == LIVE_3S);
        for found in [identity, link] {
            assert_eq!(found.len(), 1, "{layout:?}: {:?}", h.texts());
            let centre = (found[0].y0 + found[0].y1) / 2.0;
            assert!(
                (centre - expected).abs() < 1.0,
                "{layout:?}: {centre}, not {expected}"
            );
        }
    }
}

#[test]
fn a_host_that_reports_no_boot_time_leaves_the_page_bar_with_the_server_alone() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage(Layout::WorkbenchFull);
    let controller = expect_monitor_controller();
    let mut host = controller.host.get_untracked().expect("the seeded host");
    host.boot_unix_s = None;
    controller.host.set(Some(host));
    h.settle();
    h.pump();

    assert!(
        !h.shows_prefix(&format!("{HOST} \u{b7} up ")),
        "{:?}",
        h.texts()
    );
    assert!(
        bounds_where(&h, |t| t == HOST)
            .iter()
            .any(|b| b.y1 <= PAGE_BAR),
        "{:?}",
        h.texts()
    );
}

#[test]
fn pause_reaches_its_action_from_the_page_bar_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    for layout in [Layout::WorkbenchFull, Layout::WorkbenchNarrow] {
        let mut h = Harness::stage(layout);
        h.tap(PAUSE_BUTTON);
        assert!(h.shows(RESUME_BUTTON), "{layout:?}: {:?}", h.texts());
        assert!(h.shows("paused"), "{layout:?}: the status row says so");
    }
}

#[test]
fn the_stage_shows_the_tiles_and_each_route_its_own_page_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    for layout in [Layout::WorkbenchFull, Layout::WorkbenchNarrow] {
        let mut h = Harness::stage_with_readings(layout);
        for title in [CPU_TITLE, MEMORY_TITLE, DISKS_TITLE, NETWORK_TITLE] {
            assert!(
                h.shows(&title.to_uppercase()),
                "{layout:?} {title}: {:?}",
                h.texts()
            );
        }
        for text in [
            TOP_PROCESSES_TITLE,
            PROCESS_HEADING,
            USER_HEADING,
            CPU_HEADING,
            MEM_HEADING,
            "9.8 GB",
            "87%",
            "cargo",
        ] {
            assert!(h.shows(text), "{layout:?} {text}: {:?}", h.texts());
        }
        assert!(!h.shows(PID_HEADING), "{layout:?}: no table here");
        let at = |title: &str| h.center_of(&title.to_uppercase()).y;
        let one_row = matches!(layout, Layout::WorkbenchFull);
        assert_eq!(at(CPU_TITLE) == at(DISKS_TITLE), one_row, "{layout:?}");

        let screens = full_opens();
        h.tap("All 214 processes");
        h.until("the table page", |h| h.shows(STAGE_PROCESSES_TITLE));
        h.show_stage_table(process_table());
        assert!(h.shows(PID_HEADING), "{layout:?}: {:?}", h.texts());
        assert!(!h.shows(TOP_PROCESSES_TITLE), "{layout:?}");
        assert_eq!(full_opens(), screens, "{layout:?}: one vitals stream");
        h.tap(BACK);
        h.until("the overview stage", |h| h.shows(TOP_PROCESSES_TITLE));

        h.tap(CPU_CARD_LABEL);
        h.until("the cpu route", |h| h.shows(STAGE_CPU_TITLE));
        assert!(
            !h.shows(TOP_PROCESSES_TITLE),
            "{layout:?}: no list on the cpu view"
        );
        assert_eq!(full_opens(), screens, "{layout:?}: one vitals stream");
    }
}

#[test]
fn the_stage_memory_disks_and_network_pages_have_their_back_rows_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    for layout in [Layout::WorkbenchFull, Layout::WorkbenchNarrow] {
        let mut h = Harness::stage_with_readings(layout);
        let screens = full_opens();
        for (card, title, text) in [
            (MEMORY_CARD_LABEL, STAGE_MEMORY_TITLE, "0.5 of 4.0 GB"),
            (DISKS_CARD_LABEL, STAGE_DISKS_TITLE, "1.7 of 2.0 TB"),
            (
                NETWORK_CARD_LABEL,
                STAGE_NETWORK_TITLE,
                "18.4 GB down \u{b7} 2.1 GB up",
            ),
        ] {
            h.tap(card);
            h.until("the detail stage", |h| h.shows(title));
            assert!(h.shows(MONITOR_TITLE), "{layout:?}: the page bar");
            assert!(h.shows(text), "{layout:?} {text}: {:?}", h.texts());
            assert!(!h.shows(TOP_PROCESSES_TITLE), "{layout:?}");
            h.tap(BACK);
            h.until("the overview stage", |h| h.shows(TOP_PROCESSES_TITLE));
        }
        assert_eq!(full_opens(), screens, "{layout:?}: one vitals stream");
    }
}

#[test]
fn a_stage_row_opens_the_process_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_readings(Layout::WorkbenchFull);

    h.tap(&row_label(&overview_snapshot().rows[0]));
    h.until("the process sheet", |h| h.shows(OTHER_SIGNALS_BASIC));
}

#[test]
fn a_stale_stage_shows_the_notice_over_its_tiles() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_readings(Layout::WorkbenchFull);

    expect_mock_monitor_repository().set_dropped(true);
    h.until("the notice", |h| h.shows(RECONNECT_TITLE));

    assert!(h.shows_prefix("numbers are from "), "{:?}", h.texts());
    assert!(h.shows("63%"), "{:?}", h.texts());
}

#[test]
fn a_phone_process_sheet_docks_over_the_stage_overview_on_unfolding() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_readings(Layout::WorkbenchFull);
    h.resize(Layout::Compact);
    let row = row_label(&overview_snapshot().rows[0]);
    h.until("the phone rows", |h| {
        node_center_by_label(&h.root, &row).is_some()
    });
    h.tap(&row);
    h.until("the process sheet", |h| h.shows(OTHER_SIGNALS_BASIC));

    h.resize(Layout::WorkbenchFull);

    h.until("the docked inspector", |h| h.shows(PANEL_CLOSE));
    assert_eq!(docked_process(), Some(overview_snapshot().rows[0].pid));
    assert!(h.shows(TOP_PROCESSES_TITLE), "{:?}", h.texts());
}

const CARGO_FACTS: &str = "48213 \u{b7} 17 threads";

impl Harness {
    /// The stage's overview folded to the phone, its top rows carrying real start times.
    fn folded_with_table() -> Self {
        let mut h = Harness::stage_with_readings(Layout::WorkbenchFull);
        h.resize(Layout::Compact);
        expect_mock_monitor_repository().push_snapshot(process_table());
        h.until("the phone rows", |h| {
            node_center_by_label(&h.root, &label_of("zsh")).is_some()
        });
        h
    }

    fn unfold_with_sheet(&mut self, row: &str) {
        self.tap(row);
        self.until("the process sheet", |h| h.shows(OTHER_SIGNALS_BASIC));
        self.resize(Layout::WorkbenchFull);
        self.until("the docked inspector", |h| h.shows(PANEL_CLOSE));
    }

    fn terminate(&mut self, name: &str) {
        self.tap("Terminate");
        self.until("the confirmation", |h| {
            h.shows(&confirm_title(ProcessSignal::Term, name))
        });
        self.confirm("Terminate");
    }
}

fn shared_opens() -> Vec<ProcessQuery> {
    let mut opens = expect_mock_monitor_repository().process_opens();
    opens.retain(|query| query.limit == PROCESS_LIMIT);
    opens
}

fn assert_docked_cargo_signals_once(h: &mut Harness) {
    assert_eq!(docked_process(), Some(CARGO_PID));
    assert_eq!(
        shared_opens().last().and_then(|query| query.pinned),
        Some((CARGO_PID, CARGO_START))
    );
    assert!(h.shows(CARGO_FACTS), "{:?}", h.texts());
    assert!(h.shows("running") && !h.shows(EXITED), "{:?}", h.texts());

    h.terminate("cargo");
    h.until("the sent toast", |h| {
        h.toasted(&sent_toast(ProcessSignal::Term, "cargo"))
    });
    assert_eq!(
        expect_mock_monitor_repository().signals(),
        [(CARGO_PID, CARGO_START, ProcessSignal::Term)]
    );
}

#[test]
fn a_top_rows_sheet_docks_pinned_and_signals_before_the_shared_list_reports() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::folded_with_table();
    assert!(shared_opens().is_empty(), "the processes page never ran");

    h.unfold_with_sheet(&label_of("cargo"));

    assert_docked_cargo_signals_once(&mut h);
    let top = expect_process_lists().top;
    assert_eq!(top.selected.get_untracked(), None);
    assert_eq!(top.query.get_untracked().pinned, None);
}

#[test]
fn the_largest_rows_sheet_docks_on_the_stage_memory_page_and_signals() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_readings(Layout::WorkbenchFull);
    h.resize(Layout::Compact);
    h.push(monitor_location(MonitorView::Memory));
    expect_mock_monitor_repository().push_snapshot(process_table());
    h.until("the largest process", |h| h.shows(LARGEST_CARGO));

    h.unfold_with_sheet("open cargo");

    assert!(h.shows(STAGE_MEMORY_TITLE), "{:?}", h.texts());
    assert_docked_cargo_signals_once(&mut h);
    let largest = expect_process_lists().largest;
    assert_eq!(largest.selected.get_untracked(), None);
    assert_eq!(largest.query.get_untracked().pinned, None);
}

#[test]
fn the_docked_inspector_stays_on_the_stage_memory_disks_and_network_pages() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::folded_with_table();
    h.unfold_with_sheet(&label_of("cargo"));

    for (view, title) in [
        (MonitorView::Memory, STAGE_MEMORY_TITLE),
        (MonitorView::Disks, STAGE_DISKS_TITLE),
        (MonitorView::Network, STAGE_NETWORK_TITLE),
    ] {
        h.push(monitor_location(view));
        h.until("the detail page", |h| h.shows(title));
        h.until("the inspector", |h| h.shows(PANEL_CLOSE));
        assert!(h.shows(CARGO_FACTS), "{title}: {:?}", h.texts());
        h.tap(BACK);
        h.until("the overview stage", |h| h.shows(TOP_PROCESSES_TITLE));
    }
}

#[test]
fn a_docked_process_outside_the_shared_rows_reads_live_until_the_pinned_list_drops_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_readings(Layout::WorkbenchFull);
    h.resize(Layout::Compact);
    h.push(monitor_location(MonitorView::Processes));
    h.show_table(process_table());
    h.tap(BACK);
    h.until("the overview", |h| h.shows(MENU_BUTTON));
    let rustc = listed(999, Some(1), "rustc", "ed", "rustc", 90.0, None, Some(8));
    let mut snapshot = process_table();
    snapshot.rows.insert(0, rustc.clone());
    expect_mock_monitor_repository().push_snapshot(snapshot);
    h.until("the new row", |h| {
        node_center_by_label(&h.root, &row_label(&rustc)).is_some()
    });

    h.unfold_with_sheet(&row_label(&rustc));

    assert!(h.shows("999 \u{b7} 8 threads"), "{:?}", h.texts());
    assert!(!h.shows(EXITED), "{:?}", h.texts());
    assert!(!h.disabled("Terminate"));
    h.terminate("rustc");
    h.until("the sent toast", |h| {
        h.toasted(&sent_toast(ProcessSignal::Term, "rustc"))
    });
    assert_eq!(
        expect_mock_monitor_repository().signals(),
        [(999, rustc.start_unix_s, ProcessSignal::Term)]
    );

    expect_mock_monitor_repository().push_snapshot(process_table());
    h.until("the process gone", |h| h.shows(EXITED));
}

#[test]
fn a_server_switch_under_the_docked_confirmation_sends_nothing_and_says_so() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::folded_with_table();
    h.unfold_with_sheet(&label_of("cargo"));
    h.tap("Terminate");
    h.until("the confirmation", |h| {
        h.shows(&confirm_title(ProcessSignal::Term, "cargo"))
    });

    expect_connection_controller().switch_to(target(OTHER_HOST), |_| {});
    give_host_vitals();
    h.settle();
    h.pump();
    h.confirm("Terminate");

    let refusal = AppFailure::Internal(MONITOR_UNAVAILABLE.to_string()).user_message();
    h.until("the failure toast", |h| h.toasted(&refusal));
    assert!(expect_mock_monitor_repository().signals().is_empty());
}

#[test]
fn folding_before_the_shared_list_reports_reopens_the_live_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::folded_with_table();
    h.unfold_with_sheet(&label_of("cargo"));

    h.resize(Layout::Compact);
    h.until("the process sheet", |h| h.shows(CARGO_FACTS));
    assert_eq!(docked_process(), None);
    assert!(!h.shows(EXITED), "{:?}", h.texts());
    h.terminate("cargo");
    h.until("the sent toast", |h| {
        h.toasted(&sent_toast(ProcessSignal::Term, "cargo"))
    });
    assert_eq!(
        expect_mock_monitor_repository().signals(),
        [(CARGO_PID, CARGO_START, ProcessSignal::Term)]
    );
}

/// The range tabs' and the pause button's bounds.
fn bar_controls(h: &Harness) -> Vec<frust_core::accesskit::Rect> {
    let update = h.root.semantics();
    let tab = update
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Tab && node.label() == Some("60s"))
        .and_then(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("no range tabs: {:?}", h.texts()));
    let pause = node_by_label(&h.root, PAUSE_BUTTON)
        .and_then(|node| node.bounds())
        .expect("the pause button");
    vec![tab, pause]
}

#[test]
fn the_page_bar_controls_fit_inside_the_bar() {
    let _g = serial();
    let _ambient = setup();
    for layout in [Layout::WorkbenchDuo, Layout::WorkbenchFull] {
        let h = Harness::stage(layout);
        for bounds in bar_controls(&h) {
            assert!(
                bounds.y0 >= spacing::TIGHT && bounds.y1 <= PAGE_BAR - spacing::TIGHT,
                "{layout:?}: {bounds:?} in the {PAGE_BAR} page bar"
            );
            assert!(
                bounds.x1 <= layout.size().width,
                "{layout:?}: {bounds:?} runs off the window"
            );
        }
    }
}

#[test]
fn the_cpu_card_opens_the_cpu_detail_on_the_stage_and_back_returns() {
    let _g = serial();
    let _ambient = setup();
    for layout in [Layout::WorkbenchFull, Layout::WorkbenchDuo] {
        let mut h = Harness::stage_with_readings(layout);
        let screens = full_opens();
        assert!(h.shows(TOP_PROCESSES_TITLE), "{layout:?}");

        h.tap(CPU_CARD_LABEL);
        h.until("the cpu detail", |h| h.shows(STAGE_CPU_TITLE));
        assert_eq!(
            app_nav().inner_stack_for_tests(),
            ["/sessions", MONITOR_ROUTE, MONITOR_CPU_ROUTE],
            "{layout:?}"
        );
        assert!(h.shows(BACK), "{layout:?}: {:?}", h.texts());
        assert!(
            h.shows(&CORES_TITLE.to_uppercase()) || h.shows(CORE_GRID_LABEL),
            "{layout:?}: {:?}",
            h.texts()
        );
        assert!(h.shows(&SYSTEM_TITLE.to_uppercase()), "{layout:?}");
        assert!(!h.shows(TOP_PROCESSES_TITLE), "{layout:?}: no process list");
        assert_eq!(full_opens(), screens, "{layout:?}: one vitals stream");

        h.tap(BACK);
        h.until("the overview stage", |h| h.shows(TOP_PROCESSES_TITLE));
        assert_eq!(
            app_nav().inner_stack_for_tests(),
            ["/sessions", MONITOR_ROUTE],
            "{layout:?}"
        );
        assert!(!h.shows(STAGE_CPU_TITLE), "{layout:?}");
        assert_eq!(full_opens(), screens, "{layout:?}: still one stream");
    }
}

#[test]
fn folding_from_the_stage_cpu_detail_lands_on_the_phone_cpu_page() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_readings(Layout::WorkbenchFull);
    h.tap(CPU_CARD_LABEL);
    h.until("the cpu detail", |h| h.shows(STAGE_CPU_TITLE));

    h.resize(Layout::Compact);
    h.until("the phone cpu page", |h| {
        h.shows(&USAGE_TITLE.to_uppercase()) && !h.shows(STAGE_CPU_TITLE)
    });
    h.back_to_the_overview();
    assert!(h.shows(CPU_CARD_LABEL), "{:?}", h.texts());
}

#[test]
fn the_page_bar_toggle_folds_a_docked_sidebar_and_brings_it_back() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage(Layout::WorkbenchFull);
    assert!(
        stage_host().is_some(),
        "the frame lends the monitor its host"
    );
    h.until("the hide button", |h| h.shows(HIDE_SIDEBAR));
    let toggles = node_centers_by_label(&h.root, HIDE_SIDEBAR);
    assert_eq!(toggles.len(), 1, "one toggle: {:?}", h.texts());
    assert!(toggles[0].y < PAGE_BAR, "in the page bar: {toggles:?}");
    assert!(
        stage_host().is_some_and(|host| host.sidebar_docked()),
        "the monitor keeps the docked sidebar: {:?}",
        h.texts()
    );

    h.tap(HIDE_SIDEBAR);
    h.until("the sidebar folded", |h| h.shows(SHOW_SIDEBAR));
    assert!(
        stage_host().is_some_and(|host| !host.sidebar_docked()),
        "the stage alone"
    );

    h.tap(SHOW_SIDEBAR);
    h.until("the sidebar back", |h| h.shows(HIDE_SIDEBAR));
    assert!(
        stage_host().is_some_and(|host| host.sidebar_docked()),
        "the frame docks the sidebar again"
    );
}

#[test]
fn pause_and_resume_toggle_the_stream_hold_once_each() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);
    let mock = expect_mock_monitor_repository();
    let screens = full_opens();
    assert_eq!(mock.open_watches(), 2, "the vitals and the process list");

    h.tap(PAUSE_BUTTON);
    h.until("the pause", |h| h.shows("paused") && h.shows(RESUME_BUTTON));
    assert_eq!(mock.open_watches(), 0);

    h.tap(RESUME_BUTTON);
    h.until("the resume", |h| h.shows(LIVE_3S) && h.shows(PAUSE_BUTTON));
    assert_eq!(mock.open_watches(), 2);
    assert_eq!(full_opens(), screens + 1, "one reopen, not two");
}

#[test]
fn the_range_control_requests_the_five_minute_window_and_the_live_minute() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage(Layout::WorkbenchFull);
    let controller = expect_monitor_controller();
    assert_eq!(history_calls(HistoryRange::FiveMinutes), 0);
    let live = history_calls(HistoryRange::OneMinute);

    h.tap_tab("5m");
    h.until("the 5m window", |_| {
        history_calls(HistoryRange::FiveMinutes) == 1
    });
    assert_eq!(
        controller.range.get_untracked(),
        Some(HistoryRange::FiveMinutes)
    );

    h.tap_tab("60s");
    h.until("the live minute", |_| {
        controller.range.get_untracked() == Some(HistoryRange::OneMinute)
    });
    assert_eq!(
        history_calls(HistoryRange::FiveMinutes),
        1,
        "no second fetch"
    );
    assert_eq!(
        history_calls(HistoryRange::OneMinute),
        live,
        "the live minute is not fetched again"
    );
}

#[test]
fn the_user_column_sorts_locally_and_the_cpu_column_requeries() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);
    let mock = expect_mock_monitor_repository();
    let opens = mock.process_opens().len();
    let order = |h: &Harness| -> Vec<String> {
        let rows: Vec<String> = process_table().rows.iter().map(stage_row_label).collect();
        h.texts().into_iter().filter(|t| rows.contains(t)).collect()
    };
    let before = order(&h);

    h.tap(CPU_HEADING);
    assert_eq!(
        mock.process_opens().len(),
        opens + 1,
        "the server sorts cpu"
    );
    assert_eq!(
        (last_open().sort, last_open().reverse),
        (ProcessSort::Cpu, true)
    );

    h.tap(USER_HEADING_LABEL);
    h.tap(USER_HEADING_LABEL);
    assert_eq!(
        mock.process_opens().len(),
        opens + 1,
        "the user order is the client's: no new subscription"
    );
    let after = order(&h);
    assert_ne!(before, after, "{before:?} then {after:?}");
    assert!(after[0].contains("kworker"), "root sorts first: {after:?}");

    h.tap(MEM_HEADING);
    assert_eq!(mock.process_opens().len(), opens + 2);
    assert_eq!(last_open().sort, ProcessSort::Memory);
    assert_eq!(order(&h), before, "the server's order is back");
}

#[test]
fn selecting_a_row_docks_the_inspector_over_the_dashboard_and_pins_the_process() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);
    set_server_version(SERVER_VERSION);
    let screens = full_opens();

    h.dock("cargo");

    assert_eq!(docked_process(), Some(CARGO_PID));
    assert_eq!(last_open().pinned, Some((CARGO_PID, CARGO_START)));
    for text in [
        "48213 \u{b7} 17 threads",
        "cargo",
        "running",
        "61.4% \u{b7} 1.2 GB",
        "zsh (47120)",
        "ed",
        "Terminate",
        "Kill",
        OTHER_SIGNALS_BASIC,
        CARGO_COMMAND,
    ] {
        assert!(h.shows(text), "{text}: {:?}", h.texts());
    }
    assert!(h.shows(PID_HEADING), "the dashboard stays under the panel");
    assert!(h.shows(PANEL_LABEL) || h.texts().iter().any(|t| t.contains("inspector")));
    assert!(!h.shows(DETAILS), "no action bar, no sheet");
    assert_eq!(full_opens(), screens, "one vitals stream still");

    h.tap(PANEL_CLOSE);
    h.until("the panel gone", |h| !h.shows(PANEL_CLOSE));
    assert_eq!(docked_process(), None);
    assert_eq!(last_open().pinned, None);
}

#[test]
fn a_parent_outside_the_rows_reads_as_its_pid_alone_and_a_hidden_command_shows_the_notice() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);

    h.dock("zellij");
    assert!(h.shows("1"), "{:?}", h.texts());
    assert!(!h.shows("init (1)"));
    h.tap(PANEL_CLOSE);

    h.dock("kworker");
    h.until("the notice", |h| h.shows(COMMAND_HIDDEN));
}

#[test]
fn the_extended_signals_appear_only_with_the_capability_and_send_the_right_enum() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);
    set_server_version(SERVER_VERSION);
    let mock = expect_mock_monitor_repository();
    h.dock("cargo");
    assert!(!h.shows(OTHER_SIGNALS), "{:?}", h.texts());
    h.tap(OTHER_SIGNALS_BASIC);
    assert!(h.shows("Interrupt") && h.shows("Hang up"));
    for absent in EXTENDED_SIGNAL_SET {
        assert!(
            !h.shows(signal_label(absent)),
            "{absent:?} without the capability"
        );
    }
    h.tap(PANEL_CLOSE);
    h.until("closed", |h| !h.shows(PANEL_CLOSE));

    support_extended_signals();
    h.settle();
    h.dock("cargo");
    h.tap(OTHER_SIGNALS);
    assert!(h.shows("Pause"), "{:?}", h.texts());
    for signal in all_signals() {
        h.send_signal(signal);
    }

    let sent: Vec<ProcessSignal> = mock.signals().iter().map(|sent| sent.2).collect();
    assert_eq!(sent, all_signals());
}
#[test]
fn terminate_confirms_in_the_designs_words_and_sends_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);
    let mock = expect_mock_monitor_repository();
    h.dock("cargo");

    h.tap("Terminate");
    h.until("the confirmation", |h| h.shows("Terminate cargo?"));
    let body = h
        .texts()
        .into_iter()
        .find(|t| t.starts_with("SIGTERM asks pid 48213 on"))
        .unwrap_or_else(|| panic!("no body: {:?}", h.texts()));
    assert!(
        body.ends_with("to exit. The process can save its work first."),
        "{body}"
    );
    h.confirm("Terminate");
    h.until("the sent toast", |h| {
        h.toasted(&sent_toast(ProcessSignal::Term, "cargo"))
    });
    assert_eq!(
        mock.signals(),
        [(CARGO_PID, CARGO_START, ProcessSignal::Term)]
    );
}

#[test]
fn a_read_only_token_docks_the_inspector_without_signals() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);
    let connection = expect_connection_controller();
    connection.is_read_only.set(true);
    h.settle();

    h.dock("cargo");

    assert!(h.shows(READ_ONLY_NOTE), "{:?}", h.texts());
    for absent in [OTHER_SIGNALS_BASIC, "Terminate", "Kill"] {
        assert!(!h.shows(absent), "{absent}");
    }
}

#[test]
fn the_cpu_legend_stays_inside_its_card_on_a_narrow_stage() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_readings(Layout::WorkbenchDuo);
    h.tap(CPU_CARD_LABEL);
    h.until("the cpu detail", |h| h.shows(STAGE_CPU_TITLE));
    let update = h.root.semantics();
    let bounds_of = |wanted: &dyn Fn(&str) -> bool| {
        update
            .nodes
            .iter()
            .find(|(_, node)| node.label().or(node.value()).is_some_and(wanted))
            .and_then(|(_, node)| node.bounds())
    };
    let chart = bounds_of(&|text| text == USAGE_CHART_LABEL).expect("the usage chart");
    for entry in ["user ", "system ", "idle "] {
        let legend = bounds_of(&|text| text.starts_with(entry))
            .unwrap_or_else(|| panic!("no {entry:?} legend: {:?}", h.texts()));
        assert!(
            legend.x1 <= chart.x1 + 0.5,
            "{entry:?} ends at {} past the card's {}",
            legend.x1,
            chart.x1
        );
    }
}

#[test]
fn the_collapsed_band_opens_the_inspector_as_a_trailing_side_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchNarrow);

    h.wheel_down(60.0);
    h.tap(&stage_row_label(&cargo_row()));
    h.pump();
    assert_eq!(docked_process(), Some(CARGO_PID), "{:?}", h.texts());
    h.until("the side sheet", |h| h.shows(OTHER_SIGNALS_BASIC));

    assert_eq!(docked_process(), Some(CARGO_PID));
    assert_eq!(last_open().pinned, Some((CARGO_PID, CARGO_START)));
    assert!(h.shows("Kill") && h.shows("running"), "{:?}", h.texts());
}

#[test]
fn losing_pro_on_the_stage_lands_on_the_map_with_the_upgrade_sheet() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage(Layout::WorkbenchFull);

    mock_entitlement()
        .expect("the test seam publishes the scriptable store")
        .set_entitlement(Entitlement::Free);
    expect_pro_controller().entitlement.set(Entitlement::Free);
    h.until("the upgrade sheet", |h| h.shows(SHEET_TITLE));
    h.tap("Not now");

    assert!(!h.shows(MONITOR_TITLE), "{:?}", h.texts());
    assert!(!h.shows(PAUSE_BUTTON));
}

#[test]
fn a_docked_process_becomes_the_sheet_on_the_phone_and_docks_again_on_the_way_back() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::stage_with_table(Layout::WorkbenchFull);
    h.dock("cargo");

    h.resize(Layout::Compact);
    h.until("the process sheet", |h| h.shows("48213 \u{b7} 17 threads"));
    assert_eq!(docked_process(), None, "the dock gave way to the sheet");
    assert!(
        bounds_where(&h, |t| t == "60s" || t == PAUSE_BUTTON).is_empty(),
        "{:?}",
        h.texts()
    );

    h.resize(Layout::WorkbenchFull);
    h.until("the docked inspector", |h| h.shows(PANEL_CLOSE));
    assert_eq!(docked_process(), Some(CARGO_PID));
    let pids = h
        .texts()
        .iter()
        .filter(|t| *t == "48213 \u{b7} 17 threads")
        .count();
    assert_eq!(pids, 1, "the sheet is gone: {:?}", h.texts());
}

#[test]
fn the_server_sheets_monitor_row_summarises_a_sample_and_opens_the_monitor() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::pro(Layout::Compact);
    h.until("a sample", |_| {
        muxr::features::monitor::di::expect_vitals_summary()
            .summary
            .get_untracked()
            .is_some()
    });
    h.tap(&server_title(HOST));
    let row = h
        .texts()
        .into_iter()
        .find(|t| t.starts_with("Monitor, "))
        .unwrap_or_else(|| panic!("{:?}", h.texts()));
    for part in ["cpu ", " \u{b7} mem ", " \u{b7} disk "] {
        assert!(row.contains(part) && row.ends_with('%'), "{row:?}");
    }
    h.tap(&row);
    h.until("the monitor", |h| h.shows(MENU_BUTTON));
    assert!(h.shows(BACK) && !h.shows(&row), "{:?}", h.texts());
}
