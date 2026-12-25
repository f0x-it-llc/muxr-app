//! The all-agents popover, through the whole app at a tablet window over the mocks: opened from
//! the needs-you popover's working row, grouped by state, each row going to its pane.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::{AnyView, Component};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::Size;

use muxr::agents::{AgentStatus, AgentSummary};
use muxr::connection::{ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::di::expect_mock_sessions_repository;
use muxr::features::sessions::domain::entities::SessionAgent;
use muxr::features::settings::domain::entities::{RailMemory, RailState, WorkbenchPrefs};
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_verb_log_for_tests, verb_log_for_tests,
};
use muxr::routes::app_nav;
use muxr::workbench::agents::ALL_AGENTS_LABEL;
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
    fn attached(session: &str, rows: &[SessionAgent]) -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
        seed(rows);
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

    fn top_of(&self, label: &str) -> f64 {
        node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", labels(self)))
            .y
    }

    /// Folds the sidebar, opens the pill and goes from its working row to every agent.
    fn open_all_agents(&mut self) {
        workbench_prefs_handle().publish(WorkbenchPrefs {
            enabled: true,
            rail: RailMemory::new(RailState::Hidden, RailState::Hidden),
            ..WorkbenchPrefs::default()
        });
        self.settle();
        self.pump_until("the pill", |h| h.shown("1 agent needs you"));
        self.tap_label("1 agent needs you");
        self.pump_until("the working row", |h| h.shown(WORKING_ROW));
        self.tap_label(WORKING_ROW);
        self.pump_until("every agent", |h| {
            h.shown(ALL_AGENTS_LABEL) && h.shown("builder, working")
        });
        self.settle();
    }
}

const WORKING_ROW: &str = "1 working, show all agents";

fn agent(name: &str, pane: u32, status: AgentStatus) -> SessionAgent {
    SessionAgent {
        pane_id: pane,
        tab_position: Some(1),
        space_id: None,
        space_name: None,
        tab_name: "work".to_string(),
        kind: "claude".to_string(),
        name: Some(name.to_string()),
        display_kind: None,
        status,
        title: None,
        summary: Some(format!("{name} says")),
        change_seq: u64::from(pane),
        state_since_unix_s: None,
    }
}

/// The herdr session reports exactly `rows`, in its summary and in its agent list.
fn seed(rows: &[SessionAgent]) {
    let repository = expect_mock_sessions_repository();
    repository.seed_agent_rows_for_tests(SEEDED_HERDR_ID, rows.to_vec());
    let summary = AgentSummary::from_statuses(rows.iter().map(|r| (r.status, r.kind.as_str())));
    repository.seed_agents_for_tests(SEEDED_HERDR_ID, Some(summary));
}

fn every_state() -> Vec<SessionAgent> {
    vec![
        agent("scout", 2, AgentStatus::Idle),
        agent("planner", 3, AgentStatus::Done),
        agent("builder", 7, AgentStatus::Working),
        agent("reviewer", 4, AgentStatus::Blocked),
        agent("stranger", 5, AgentStatus::Unknown),
    ]
}

fn verbs(prefix: &str) -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|entry| entry.starts_with(prefix))
        .collect()
}

#[test]
fn every_agent_is_listed_once_under_its_state_from_the_most_urgent() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(DEV, &every_state());
    h.open_all_agents();

    let order = [
        "NEEDS YOU",
        "reviewer, needs you",
        "WORKING",
        "builder, working",
        "DONE",
        "planner, done",
        "IDLE",
        "scout, idle",
    ];
    let tops: Vec<f64> = order.iter().map(|label| h.top_of(label)).collect();
    assert!(tops.is_sorted(), "{order:?} at {tops:?}");
    assert!(h.top_of("stranger, unknown") > h.top_of("IDLE"));
    let reviewers = labels(&h)
        .into_iter()
        .filter(|label| label == "reviewer, needs you")
        .count();
    assert_eq!(reviewers, 1, "once, though both features report it");
}

#[test]
fn a_state_nobody_is_in_has_no_header() {
    let _g = serial();
    let _ambient = setup();
    let rows = [
        agent("builder", 7, AgentStatus::Working),
        agent("reviewer", 4, AgentStatus::Blocked),
    ];
    let mut h = Harness::attached(DEV, &rows);
    h.open_all_agents();

    assert!(h.shown("NEEDS YOU") && h.shown("WORKING"));
    assert!(!h.shown("DONE"), "{:?}", labels(&h));
    assert!(!h.shown("IDLE"), "{:?}", labels(&h));
}

#[test]
fn a_row_of_the_attached_session_focuses_its_pane_in_place() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(HERDR, &every_state());
    h.open_all_agents();
    let before = app_nav().inner_stack_for_tests();
    clear_verb_log_for_tests();

    h.tap_label("builder, working");

    h.pump_until("the focus verbs", |_| {
        !verbs("focus_pane").is_empty() || !verbs("go_to_tab").is_empty()
    });
    assert_eq!(app_nav().inner_stack_for_tests(), before);
    h.pump_until("the popover to leave", |h| !h.shown(ALL_AGENTS_LABEL));
}

#[test]
fn a_row_of_another_session_lands_on_that_agents_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = Harness::attached(DEV, &every_state());
    h.open_all_agents();

    h.tap_label("builder, working");

    h.pump_until("the herdr terminal", |_| {
        app_nav().inner_stack_for_tests().last().is_some_and(|top| {
            top.starts_with("/terminal") && top.contains("herdr") && top.contains("pane=7")
        })
    });
    h.pump_until("the popover to leave", |h| !h.shown(ALL_AGENTS_LABEL));
}
