//! The needs-you cards, through the whole app at a tablet window with the workbench on and the
//! mock repositories: a block out of sight raises a sticky card at the stage's top right.

use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use frust::{AnyView, Component, GetUntracked, Set, Update};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::Size;

use muxr::agents::AgentStatus;
use muxr::connection::{CAP_PANE_TEXT, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::attention::di::{expect_attention_controller, fetches_for_tests};
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::di::{expect_mock_sessions_repository, recency_repository};
use muxr::features::sessions::domain::entities::SessionAgent;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_pane_text_for_tests, clear_verb_log_for_tests, refuse_pane_writes_for_tests,
    seed_pane_text_for_tests, verb_log_for_tests,
};
use muxr::features::terminal::domain::entities::PaneText;
use muxr::features::terminal::domain::feed::LinkStatus;
use muxr::features::terminal::presentation::pages::{debug_controller, debug_live_probe};
use muxr::routes::{SETTINGS_ROUTE, app_nav};
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::needs_you::{ESC_LABEL, OPEN_LABEL, SEND_LABEL, SWITCHER_LABEL};
use muxr::workbench::shell::WorkbenchUi;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, frame_sized, metrics_at, node_by_label, node_center_by_label, node_labels,
    node_values, pump_frames, reprovide_metrics, serial, set_workbench, settle_sized, setup, tap,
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

    fn place(&self, title: &str) -> Option<String> {
        node_by_label(&self.root, title).and_then(|node| node.description().map(str::to_string))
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

fn cards(h: &Harness) -> usize {
    labels(h)
        .iter()
        .filter(|l| l.ends_with(" needs you") && l.starts_with('\u{25c6}'))
        .count()
}

#[test]
fn a_block_in_another_session_fetches_its_agents_once_per_list_update_and_raises_a_card() {
    let _g = serial();
    let _ambient = setup();
    let before = fetches_for_tests();
    let mut h = fresh(DEV, false);
    h.pump_until("the card", |h| h.shown("\u{25c6} claude needs you"));
    assert_eq!(
        h.place("\u{25c6} claude needs you").as_deref(),
        Some("herdr \u{203a} work")
    );
    for wanted in [OPEN_LABEL, SEND_LABEL, ESC_LABEL] {
        assert!(h.shown(wanted), "no {wanted:?} in {:?}", labels(&h));
    }
    h.pump_until("the pane line", |h| h.shown("migrating"));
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
fn a_block_on_the_visible_pane_raises_none_while_one_out_of_sight_does() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(3, 5, 9), blocked(1, 7, 8)]);
    h.pump_until("the card", |h| cards(h) == 1);
    h.pump_for(Duration::from_millis(400));
    assert_eq!(cards(&h), 1, "{:?}", labels(&h));
    assert_eq!(
        h.place("\u{25c6} codex needs you").as_deref(),
        Some("herdr \u{203a} tab1")
    );
}

#[test]
fn a_block_out_of_sight_in_the_attached_session_raises_a_card_and_open_pane_focuses_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    h.pump_until("the card", |h| h.shown("\u{25c6} codex needs you"));
    assert_eq!(
        h.place("\u{25c6} codex needs you").as_deref(),
        Some("herdr \u{203a} tab1")
    );
    assert!(h.shown(SEND_LABEL));
    h.pump_until("the pane line", |h| h.shown("pane seven"));
    let before = app_nav().inner_stack_for_tests();
    assert!(opened_on(ENDPOINT).is_empty());
    h.tap_label(OPEN_LABEL);
    h.pump_until("the focus verbs", |_| {
        !verbs("focus_pane").is_empty() || !verbs("go_to_tab").is_empty()
    });
    h.pump_until("the card gone", |h| cards(h) == 0);
    assert_eq!(app_nav().inner_stack_for_tests(), before);
    h.pump_until("the open to be stored", |_| opened_on(ENDPOINT) == [HERDR]);
}

#[test]
fn open_pane_for_another_session_lands_on_its_terminal() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(DEV, false);
    h.pump_until("the card", |h| h.shown(OPEN_LABEL));
    h.tap_label(OPEN_LABEL);
    h.pump_until("the herdr terminal", |_| {
        app_nav()
            .inner_stack_for_tests()
            .last()
            .is_some_and(|top| top.starts_with("/terminal") && top.contains("herdr"))
    });
    h.pump_until("the open to be stored", |_| opened_on(ENDPOINT) == [HERDR]);
    h.pump_until("the card gone", |h| cards(h) == 0);
}

#[test]
fn send_one_writes_to_that_pane_and_keeps_the_view() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    h.pump_until("the card", |h| h.shown(SEND_LABEL));
    let before = app_nav().inner_stack_for_tests();
    h.tap_label(SEND_LABEL);
    h.pump_until("the write", |_| !verbs("write_to_pane").is_empty());
    assert_eq!(
        verbs("write_to_pane"),
        ["write_to_pane:herdr:herdr:7:false:31"]
    );
    assert_eq!(app_nav().inner_stack_for_tests(), before);
    h.pump_until("the card gone", |h| cards(h) == 0);
}

#[test]
fn a_user_dismissal_holds_until_the_change_seq_advances() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    h.pump_until("the card", |h| cards(h) == 1);
    h.tap_label("Dismiss");
    h.pump_until("the card gone", |h| cards(h) == 0);
    h.pump_for(Duration::from_millis(600));
    assert_eq!(cards(&h), 0, "still dismissed");
    inject(vec![blocked(1, 7, 10)]);
    h.pump_until("the card back", |h| cards(h) == 1);
}

#[test]
fn three_blocked_agents_show_three_cards() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 3), blocked(2, 8, 4), blocked(5, 9, 5)]);
    h.pump_until("three cards", |h| cards(h) == 3);
    assert!(!labels(&h).iter().any(|l| l.ends_with(" more")));
}

#[test]
fn four_show_the_two_newest_and_a_more_card_that_opens_the_switcher() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![
        blocked(1, 7, 3),
        blocked(2, 8, 4),
        blocked(5, 9, 5),
        blocked(6, 10, 6),
    ]);
    h.pump_until("the more card", |h| h.shown("+2 more"));
    assert_eq!(cards(&h), 2);
    assert!(
        !h.shown("herdr \u{203a} tab1"),
        "the oldest folded into the more card"
    );
    h.tap_label(SWITCHER_LABEL);
    assert!(WorkbenchUi::ensure().palette_open.get_untracked());
}

#[test]
fn a_read_only_credential_keeps_only_open_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    inject(vec![blocked(1, 7, 9)]);
    h.pump_until("the card", |h| h.shown(OPEN_LABEL));
    assert!(!h.shown(SEND_LABEL) && !h.shown(ESC_LABEL));
}

#[test]
fn the_open_palette_suppresses_the_cards() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    h.pump_until("the card", |h| h.shown(OPEN_LABEL));
    WorkbenchUi::ensure().palette_open.set(true);
    h.pump_until("the card hidden", |h| !h.shown(SEND_LABEL));
}

const CARD: &str = "\u{25c6} codex needs you";

fn top_of(h: &Harness, label: &str) -> f64 {
    node_by_label(&h.root, label)
        .and_then(|node| node.bounds())
        .unwrap_or_else(|| panic!("no bounds for {label:?} in {:?}", labels(h)))
        .y0
}

fn bottom_of(h: &Harness, label: &str) -> f64 {
    node_by_label(&h.root, label)
        .and_then(|node| node.bounds())
        .unwrap_or_else(|| panic!("no bounds for {label:?} in {:?}", labels(h)))
        .y1
}

#[test]
fn a_disconnected_band_keeps_its_retry_above_the_card_and_reachable() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    let controller = debug_controller().expect("mounted");
    controller.enter_live();
    h.settle();
    h.pump_until("the live grid", |_| debug_live_probe().is_some());
    inject(vec![blocked(1, 7, 9)]);
    controller.link.set(Some(LinkStatus::Disconnected));
    h.pump_until("the band and the card", |h| {
        h.shown("Retry") && h.shown(CARD)
    });
    h.settle();
    assert!(
        top_of(&h, CARD) >= bottom_of(&h, "Retry"),
        "the card starts at {} under the band's action ending at {}",
        top_of(&h, CARD),
        bottom_of(&h, "Retry")
    );
    let probe = debug_live_probe().expect("live");
    assert_eq!(probe.retries.get(), 0);
    h.tap_label("Retry");
    assert_eq!(probe.retries.get(), 1, "one press, one retry");
}

#[test]
fn the_read_only_band_keeps_server_settings_above_the_card_and_reachable() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh(HERDR, true);
    inject(vec![blocked(1, 7, 9)]);
    expect_connection_controller().is_read_only.set(true);
    h.pump_until("the band and the card", |h| {
        h.shown("server settings") && h.shown(CARD)
    });
    h.settle();
    assert!(
        top_of(&h, CARD) >= bottom_of(&h, "server settings"),
        "the card starts at {} under the link ending at {}",
        top_of(&h, CARD),
        bottom_of(&h, "server settings")
    );
    h.tap_label("server settings");
    h.pump_until("settings", |_| {
        app_nav()
            .inner_stack_for_tests()
            .last()
            .is_some_and(|top| top.starts_with(SETTINGS_ROUTE))
    });
}
