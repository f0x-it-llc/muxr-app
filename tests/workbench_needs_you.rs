//! Blocked agents in the workbench frame, through the whole app at a tablet window over the mocks:
//! the sidebar's rows and the top bar's pill, with nothing floating over the stage's health bands.

use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::{AnyView, Component, Set, Update};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::Size;

use muxr::agents::AgentStatus;
use muxr::connection::{CAP_PANE_TEXT, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::attention::di::{expect_attention_controller, fetches_for_tests};
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::di::{expect_mock_sessions_repository, recency_repository};
use muxr::features::sessions::domain::entities::SessionAgent;
use muxr::features::settings::domain::entities::{RailMemory, RailState, WorkbenchPrefs};
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_pane_text_for_tests, clear_verb_log_for_tests, refuse_pane_writes_for_tests,
    seed_pane_text_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::domain::entities::PaneText;
use muxr::features::terminal::domain::feed::LinkStatus;
use muxr::features::terminal::presentation::pages::{debug_controller, debug_live_probe};
use muxr::routes::{SETTINGS_ROUTE, app_nav};
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::presentation::workbench_prefs_handle;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, metrics_at, node_center_by_label, node_labels, node_values, pump_frames,
    reprovide_metrics, serial, set_workbench, settle_sized, setup, tap,
};

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;
const TABLET: Size = Size::new(1194.0, 834.0);
const DEV: &str = "zellij:dev";
const DEADLINE: Duration = Duration::from_secs(5);
const DEVBOX_TITLE: &str = "ed@devbox: ~";
const HERDR: &str = "herdr:herdr";
const ENDPOINT: &str = "mock.example:7777";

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

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
}

impl Harness {
    fn attached(session: &str, quiet: bool) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        if quiet {
            expect_mock_sessions_repository().seed_agents_for_tests(SEEDED_HERDR_ID, None);
        }
        reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
        let mut h = Harness {
            root,
            logic: Box::new(|state: &mut AppState| AnyView::new(MuxrApp.build(state))),
            state,
            tcx: TextContext::new(),
        };
        set_workbench(true);
        h.frame();
        expect_connection_controller().connect(mock_target());
        app_nav().push(&format!("/terminal?session={session}"));
        h.settle();
        h.pump_until("the seeded workspace", |h| {
            node_values(&h.root).iter().any(|v| v == DEVBOX_TITLE)
        });
        h
    }

    fn frame(&mut self) -> RecScene {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            TABLET,
        )
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            TABLET,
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
}

fn labels(h: &Harness) -> Vec<String> {
    let mut all = node_labels(&h.root);
    all.extend(node_values(&h.root));
    all
}

impl Harness {
    fn shown(&self, label: &str) -> bool {
        labels(self).iter().any(|l| l == label)
    }

    fn tap_label(&mut self, label: &str) {
        let at = node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", labels(self)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
    }
}

fn with_pane_text() {
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.capabilities.insert(CAP_PANE_TEXT.to_string());
        }
    });
    for (pane, line) in [
        (0, "migrating"),
        (1, "refactor plan ready"),
        (7, "pane seven"),
    ] {
        seed_pane_text_for_tests(
            pane,
            PaneText {
                lines: vec!["$ run".to_string(), line.to_string(), String::new()],
                cols: 80,
                rows: 24,
                truncated: false,
            },
        );
    }
}

fn fresh(session: &str, quiet: bool) -> Harness {
    refuse_pane_writes_for_tests(false);
    clear_pane_text_for_tests();
    let h = Harness::attached(session, quiet);
    with_pane_text();
    clear_verb_log_for_tests();
    h
}

fn blocked(tab: u32, pane: u32, seq: u64) -> SessionAgent {
    SessionAgent {
        pane_id: pane,
        tab_position: Some(tab),
        space_id: None,
        space_name: None,
        tab_name: format!("tab{tab}"),
        kind: "codex".to_string(),
        name: None,
        display_kind: None,
        status: AgentStatus::Blocked,
        title: None,
        summary: Some(format!("summary {pane}")),
        change_seq: seq,
        state_since_unix_s: None,
    }
}

fn inject(rows: Vec<SessionAgent>) {
    expect_attention_controller().inject_for_tests(HERDR, rows);
}

fn verbs(prefix: &str) -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|entry| entry.starts_with(prefix))
        .collect()
}

fn opened_on(endpoint: &str) -> Vec<String> {
    let store = recency_repository().expect("the app provides the recency store");
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime")
        .block_on(store.load(endpoint))
        .into_iter()
        .map(|entry| entry.session_id)
        .collect()
}

const SEND: &str = "Send 1";

fn row_for(tab: u32) -> String {
    format!("Open herdr \u{b7} tab{tab}")
}

/// Folds the sidebar, opens the top bar's pill and waits for its popover.
fn open_pill(h: &mut Harness) {
    workbench_prefs_handle().publish(WorkbenchPrefs {
        enabled: true,
        rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
        ..WorkbenchPrefs::default()
    });
    h.settle();
    h.pump_until("the pill", |h| h.shown("1 agent needs you"));
    h.tap_label("1 agent needs you");
    h.pump_until("the popover", |h| h.shown("keys go straight to the pane"));
}

#[test]
fn a_block_in_another_session_fetches_its_agents_once_per_list_update_and_lists_it() {
    let _g = serial();
    let _ambient = setup();
    let before = fetches_for_tests();
    let mut h = fresh(DEV, false);
    h.pump_until("the row", |h| h.shown("Open herdr \u{b7} reviewer"));
    let source = NavigatorSource::current().expect("the frame owns a source");
    let controller = source.sessions().controller;
    let mut fetched = fetches_for_tests();
    assert!(fetched > before);
    for _ in 0..2 {
        let mut stamps = HashSet::from([controller.list_stamp()]);
        controller.refresh_in_place();
        let mut quiet_since = Instant::now();
        while stamps.len() == 1 || quiet_since.elapsed() < Duration::from_millis(300) {
            h.pump();
            if stamps.insert(controller.list_stamp()) {
                quiet_since = Instant::now();
            }
        }
        let updates = stamps.len() - 1;
        assert_eq!(
            fetches_for_tests() - fetched,
            updates,
            "one fetch per list update, not one per build"
        );
        fetched = fetches_for_tests();
    }
}

#[test]
fn a_sidebar_row_in_the_attached_session_focuses_its_pane_in_place() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    h.pump_until("the row", |h| h.shown(&row_for(1)));
    let before = app_nav().inner_stack_for_tests();
    assert!(opened_on(ENDPOINT).is_empty());
    h.tap_label(&row_for(1));
    h.pump_until("the focus verbs", |_| {
        !verbs("focus_pane").is_empty() || !verbs("go_to_tab").is_empty()
    });
    assert_eq!(app_nav().inner_stack_for_tests(), before);
    h.pump_until("the open to be stored", |_| opened_on(ENDPOINT) == [HERDR]);
}

#[test]
fn a_sidebar_row_for_another_session_lands_on_its_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(DEV, false);
    h.pump_until("the row", |h| h.shown("Open herdr \u{b7} reviewer"));
    h.tap_label("Open herdr \u{b7} reviewer");
    h.pump_until("the herdr terminal", |_| {
        app_nav()
            .inner_stack_for_tests()
            .last()
            .is_some_and(|top| top.starts_with("/terminal") && top.contains("herdr"))
    });
    h.pump_until("the open to be stored", |_| opened_on(ENDPOINT) == [HERDR]);
}

#[test]
fn the_pills_answer_key_writes_to_that_pane_and_keeps_the_view() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    open_pill(&mut h);
    h.pump_until("the answer key", |h| h.shown(SEND));
    let before = app_nav().inner_stack_for_tests();
    h.tap_label(SEND);
    h.pump_until("the write", |_| !verbs("write_to_pane").is_empty());
    assert_eq!(
        verbs("write_to_pane"),
        ["write_to_pane:herdr:herdr:7:false:31"]
    );
    assert_eq!(app_nav().inner_stack_for_tests(), before);
}

#[test]
fn a_read_only_credential_gets_no_answer_key() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    inject(vec![blocked(1, 7, 9)]);
    open_pill(&mut h);
    h.pump_for(Duration::from_millis(400));
    assert!(!h.shown(SEND), "{:?}", labels(&h));
}

#[test]
fn a_disconnected_bands_retry_is_reachable_while_an_agent_waits() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    let controller = debug_controller().expect("mounted");
    controller.enter_live();
    h.settle();
    h.pump_until("the live grid", |_| debug_live_probe().is_some());
    inject(vec![blocked(1, 7, 9)]);
    controller.link.set(Some(LinkStatus::Disconnected));
    h.pump_until("the band", |h| h.shown("Retry"));
    h.settle();
    let probe = debug_live_probe().expect("live");
    assert_eq!(probe.retries.get(), 0);
    h.tap_label("Retry");
    assert_eq!(probe.retries.get(), 1, "one press, one retry");
}

#[test]
fn the_read_only_bands_server_settings_link_is_reachable_while_an_agent_waits() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    expect_connection_controller().is_read_only.set(true);
    h.pump_until("the band", |h| h.shown("server settings"));
    h.settle();
    h.tap_label("server settings");
    h.pump_until("settings", |_| {
        app_nav()
            .inner_stack_for_tests()
            .last()
            .is_some_and(|top| top.starts_with(SETTINGS_ROUTE))
    });
}
