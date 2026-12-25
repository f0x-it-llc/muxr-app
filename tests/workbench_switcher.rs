//! The switcher (go to anything), through the whole app at a tablet window with the workbench on
//! and the mock repositories: Cmd+K opens Go to, and the keys, the preview and the quick replies
//! are driven as a user would.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use frust::authoring::{InputEvent, Key, KeyEvent, Modifiers, NamedKey};
use frust::{AnyView, Component, GetUntracked, Update, spawn_local};
use frust_core::RenderRoot;
use frust_text::TextContext;
use kurbo::Size;

use muxr::agents::AgentStatus;
use muxr::connection::{CAP_PANE_TEXT, ConnectTarget, TrustMode, expect_connection_controller};
use muxr::features::attention::di::expect_attention_controller;
use muxr::features::connect::di::{expect_keyring, expect_saved_servers};
use muxr::features::connect::domain::entities::{SavedServer, epoch_millis};
use muxr::features::connect::domain::keyring::Keyring;
use muxr::features::pro::di::{expect_pro_controller, mock_entitlement};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::servers::di::use_last_seen;
use muxr::features::servers::domain::entities::{PageSnapshot, SeenServer};
use muxr::features::sessions::di::{
    SessionsController, expect_mock_sessions_repository, recency_repository,
};
use muxr::features::sessions::domain::entities::SessionAgent;
use muxr::features::settings::di::settings_sections;
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_pane_text_for_tests, clear_pane_text_in_calls_for_tests, clear_verb_log_for_tests,
    pane_text_in_calls_for_tests, refuse_pane_writes_for_tests, seed_pane_text_for_tests,
    verb_log_for_tests,
};
use muxr::features::terminal::di::FOCUS_MOVED_TOAST;
use muxr::features::terminal::domain::entities::PaneText;
use muxr::routes::{BarTitle, app_nav};
use muxr::ui::toasts::app_toasts;
use muxr::workbench::navigator::source::NavigatorSource;
use muxr::workbench::shell::WorkbenchUi;
use muxr::workbench::switcher::model::{
    ACTIONS_TITLE, NEEDS_YOU_TITLE, OVERVIEW_LABEL, PLACES_TITLE, RECENT_TITLE, SETTINGS_TITLE,
};
use muxr::workbench::switcher::view::{
    PEEK_HINT, PIN_LABEL, PLACEHOLDER, REPLY_CAPTION, UNPIN_LABEL,
};
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    RecScene, char_key, frame_sized, metrics_at, node_center_by_label, node_labels, node_values,
    pump_frames, reprovide_metrics, serial, set_workbench, settle_sized, setup, tap,
};

const TABLET: Size = Size::new(1194.0, 834.0);
const DEADLINE: Duration = Duration::from_secs(5);
const DEVBOX_TITLE: &str = "ed@devbox: ~";
const HERDR: &str = "herdr:herdr";
const ENDPOINT: &str = "mock.example:7777";
const PEER_HOST: &str = "bravo.example";
const PEER_ENDPOINT: &str = "bravo.example:50051";
const PEER_SESSION: &str = "zellij:dev";
const BLOCKED_AGENT: &str = "herdr \u{b7} reviewer";
const OTHER_SESSION: &str = "zellij:dev";
const SUMMARY: &str = "Waiting for approval to run the migration";
const SETTLE: Duration = Duration::from_millis(400);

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

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

struct Harness {
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
}

impl Harness {
    fn attached() -> Self {
        spend_cold_start();
        reprovide_metrics(metrics_at(TABLET.width, TABLET.height));
        let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
        root.set_theme(Box::new(frust_glyph::baseline()));
        let state = MuxrApp.init();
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
        app_nav().push(&format!("/terminal?session={HERDR}"));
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

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.root.event(
            &mut self.state,
            &InputEvent::Key(KeyEvent {
                key,
                modifiers,
                repeat: false,
            }),
        );
        self.settle();
    }
}

fn labels(h: &Harness) -> Vec<String> {
    let mut all = node_labels(&h.root);
    all.extend(node_values(&h.root));
    all
}

fn plain() -> Modifiers {
    Modifiers::default()
}

fn modded() -> Modifiers {
    let apple = cfg!(any(target_os = "macos", target_os = "ios"));
    Modifiers {
        shift: false,
        alt: false,
        ctrl: !apple,
        meta: apple,
    }
}

impl Harness {
    fn shown(&self, label: &str) -> bool {
        labels(self).iter().any(|l| l == label)
    }

    fn open(&mut self) {
        self.key(Key::Character("k".to_string()), modded());
        self.pump_until("the palette", |h| h.shown(PLACEHOLDER));
        // The field takes focus on its first paint; keys sent before that miss it.
        self.settle();
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.root.event(&mut self.state, &char_key(&c.to_string()));
            self.settle();
        }
    }

    fn tap_label(&mut self, label: &str) {
        let at = node_center_by_label(&self.root, label)
            .unwrap_or_else(|| panic!("no {label:?} in {:?}", labels(self)));
        tap(&mut self.root, &mut self.state, at);
        self.settle();
    }

    fn palette_open(&self) -> bool {
        WorkbenchUi::ensure().palette_open.get_untracked()
    }

    /// The attached session's agents are the switcher's agents; the blocked one leads.
    fn load_agents(&mut self) {
        let source = NavigatorSource::current().expect("the frame owns a source");
        self.pump_until("the agents", |_| {
            source.sessions().controller.agents.get_untracked().len() == 4
        });
    }
}

fn with_pane_text() {
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.capabilities.insert(CAP_PANE_TEXT.to_string());
        }
    });
    for (pane, line) in [(0, "migrating"), (1, "refactor plan ready")] {
        seed_pane_text_for_tests(
            pane,
            PaneText {
                lines: vec!["$ run".to_string(), line.to_string()],
                cols: 80,
                rows: 24,
                truncated: false,
            },
        );
    }
}

fn fresh() -> Harness {
    refuse_pane_writes_for_tests(false);
    clear_pane_text_in_calls_for_tests();
    clear_pane_text_for_tests();
    let mut h = Harness::attached();
    with_pane_text();
    h.load_agents();
    clear_verb_log_for_tests();
    h
}

/// A blocked agent the server did not report, on `session`'s `pane`.
fn blocked(pane: u32, name: &str, change_seq: u64, since: Option<u64>) -> SessionAgent {
    SessionAgent {
        pane_id: pane,
        tab_position: Some(0),
        space_id: None,
        space_name: None,
        tab_name: "work".to_string(),
        kind: "claude".to_string(),
        name: Some(name.to_string()),
        display_kind: None,
        status: AgentStatus::Blocked,
        title: None,
        summary: Some("asks y / n".to_string()),
        change_seq,
        state_since_unix_s: since,
    }
}

/// Two more panes of the attached session that wait, after the seeded one.
fn two_more_waiting(h: &mut Harness) {
    expect_attention_controller().inject_for_tests(
        HERDR,
        vec![
            blocked(1, "planner", u64::MAX - 1, None),
            blocked(2, "tester", u64::MAX, None),
        ],
    );
    h.settle();
}

fn verbs(prefix: &str) -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|entry| entry.starts_with(prefix))
        .collect()
}

#[test]
fn cmd_k_opens_the_palette_with_its_preview_and_escape_closes_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    assert!(!h.palette_open());
    h.open();
    assert!(h.palette_open());
    for wanted in [
        NEEDS_YOU_TITLE,
        "MOCK.EXAMPLE:7777",
        OVERVIEW_LABEL,
        BLOCKED_AGENT,
    ] {
        assert!(h.shown(wanted), "no {wanted:?} in {:?}", labels(&h));
    }
    for cap in [
        "\u{2191}\u{2193}",
        "\u{21e5}",
        "\u{21b5}",
        "\u{2325}\u{21b5}",
        "esc",
    ] {
        assert!(h.shown(cap), "no key cap {cap:?}");
    }
    assert!(h.shown(PIN_LABEL), "the preview pane is up at 1194x834");

    h.key(Key::Named(NamedKey::Escape), plain());
    h.pump_until("the palette closed", |h| !h.shown(PLACEHOLDER));
    assert!(!h.palette_open());
}

#[test]
fn typing_narrows_the_rows_and_a_tab_moves_the_highlight_between_sections() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    assert!(!h.shown(ACTIONS_TITLE) && !h.shown(RECENT_TITLE));
    h.type_text("se");
    for wanted in [ACTIONS_TITLE, PLACES_TITLE, SETTINGS_TITLE, "saved servers"] {
        assert!(h.shown(wanted), "no {wanted:?} in {:?}", labels(&h));
    }
    assert!(!h.shown(BLOCKED_AGENT), "{:?}", labels(&h));
    for _ in 0..2 {
        h.key(Key::Named(NamedKey::Backspace), plain());
    }
    assert!(h.shown(BLOCKED_AGENT));

    assert!(
        h.shown("send 1"),
        "the blocked agent leads and takes replies"
    );
    h.key(Key::Named(NamedKey::Tab), plain());
    assert!(
        !h.shown("send 1") && h.shown(PEEK_HINT),
        "a session row has no peek"
    );
    let back = Modifiers {
        shift: true,
        ..plain()
    };
    h.key(Key::Named(NamedKey::Tab), back);
    assert!(h.shown("send 1"), "Shift+Tab is back on what waits");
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

/// A second saved server, unlocked and last seen holding [`PEER_SESSION`] alone.
fn save_a_visited_peer(h: &mut Harness) {
    for (host, port) in [("mock.example", 7777), (PEER_HOST, 50051)] {
        expect_saved_servers()
            .save(SavedServer {
                host: host.to_string(),
                port,
                trust_mode: TrustMode::System,
                label: host.to_string(),
                last_used_ms: epoch_millis(),
                read_only: false,
                has_credential: true,
                token_name: None,
                fingerprint: None,
            })
            .expect("the mock store never fails");
    }
    let mut keyring = Keyring::new();
    for endpoint in [ENDPOINT, PEER_ENDPOINT] {
        keyring.insert(endpoint, zeroize::Zeroizing::new("t".to_string()));
    }
    expect_keyring().publish(keyring);
    let mut sessions = expect_mock_sessions_repository().snapshot();
    sessions.retain(|session| session.id == PEER_SESSION);
    use_last_seen().expect("the last-seen handle").record_seen(
        PEER_ENDPOINT,
        SeenServer {
            glimpses: Vec::new(),
            seen_at_ms: epoch_millis(),
            page: Some(Arc::new(PageSnapshot {
                sessions,
                info: None,
                read_only: false,
            })),
        },
    );
    mock_entitlement()
        .expect("the mock entitlement")
        .set_entitlement(Entitlement::Pro);
    let pro = expect_pro_controller();
    let refreshing = Arc::clone(&pro);
    spawn_local(async move { refreshing.refresh().await });
    h.pump_until("pro", |_| pro.is_pro_untracked());
}

#[test]
fn going_to_a_tab_records_the_open_of_its_session() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    assert!(opened_on(ENDPOINT).is_empty());
    h.open();
    h.type_text("notes");
    h.key(Key::Named(NamedKey::Enter), plain());
    h.pump_until("the open to be stored", |_| opened_on(ENDPOINT) == [HERDR]);
}

#[test]
fn a_server_switch_records_the_open_on_the_server_switched_to() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    save_a_visited_peer(&mut h);
    h.open();
    h.type_text("bravo");
    h.key(Key::Named(NamedKey::Enter), plain());
    h.pump_until("the open to be stored", |_| {
        opened_on(PEER_ENDPOINT) == [PEER_SESSION]
    });
    assert!(opened_on(ENDPOINT).is_empty());
    let live = expect_connection_controller().server_info.get_untracked();
    assert_eq!(
        live.map(|info| info.endpoint).as_deref(),
        Some(PEER_ENDPOINT)
    );
}

#[test]
fn enter_on_a_tab_goes_there_and_closes_and_enter_on_an_action_runs_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    h.type_text("notes");
    h.key(Key::Named(NamedKey::Enter), plain());
    h.pump_until("the palette closed", |h| !h.shown(PLACEHOLDER));
    assert!(!h.palette_open());
    h.pump_until("the tab change", |_| !verbs("go_to_tab").is_empty());

    h.open();
    h.type_text("settings");
    h.key(Key::Named(NamedKey::Enter), plain());
    h.pump_until("settings", |_| {
        app_nav().bar().meta.map(|meta| meta.title) == Some(BarTitle::Fixed("server settings"))
    });
    assert!(!h.palette_open());
}

#[test]
fn the_preview_reads_the_pane_once_per_settled_highlight_and_shows_its_lines() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    two_more_waiting(&mut h);
    clear_pane_text_in_calls_for_tests();
    clear_verb_log_for_tests();
    h.open();
    h.pump_for(SETTLE);
    assert_eq!(pane_text_in_calls_for_tests(), 1);
    assert!(h.shown("migrating"), "{:?}", labels(&h));
    assert_eq!(
        verbs("pane_text_in:herdr:herdr:0"),
        ["pane_text_in:herdr:herdr:0:false"]
    );

    h.key(Key::Named(NamedKey::ArrowDown), plain());
    h.key(Key::Named(NamedKey::ArrowDown), plain());
    h.pump_for(SETTLE);
    assert_eq!(
        pane_text_in_calls_for_tests(),
        2,
        "two quick moves read the pane they settled on, not the one passed over"
    );
}

#[test]
fn alt_enter_pins_the_preview_and_a_later_move_keeps_the_pane() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    two_more_waiting(&mut h);
    clear_pane_text_in_calls_for_tests();
    h.open();
    h.pump_for(SETTLE);
    let alt = Modifiers {
        alt: true,
        ..plain()
    };
    h.key(Key::Named(NamedKey::Enter), alt);
    assert!(h.shown(UNPIN_LABEL), "pinned");
    assert!(h.palette_open(), "pinning does not close");

    h.key(Key::Named(NamedKey::ArrowDown), plain());
    h.pump_for(SETTLE);
    assert!(h.shown("migrating") && h.shown(UNPIN_LABEL));
    assert_eq!(
        pane_text_in_calls_for_tests(),
        1,
        "the pinned pane is not re-read"
    );
    h.tap_label(UNPIN_LABEL);
    h.pump_for(SETTLE);
    assert!(
        h.shown("refactor plan ready"),
        "unpinned: the highlight's pane"
    );
}

#[test]
fn send_one_writes_to_that_pane_and_stays_where_it_is() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    let before = app_nav().inner_stack_for_tests();
    h.open();
    h.pump_for(SETTLE);
    h.tap_label("send 1");
    h.pump_until("the write", |_| !verbs("write_to_pane").is_empty());
    assert_eq!(
        verbs("write_to_pane"),
        ["write_to_pane:herdr:herdr:0:false:31"]
    );
    assert!(h.palette_open(), "the palette stays open");
    assert_eq!(
        app_nav().inner_stack_for_tests(),
        before,
        "nothing navigated"
    );
    h.pump_until("the buttons gone", |h| {
        !h.shown("send 1") && !h.shown("send esc")
    });
    let controller = the_blocked_agent_blocks_again();
    spawn_local(async move { controller.refresh_agents().await });
    h.pump_until("the buttons back", |h| h.shown("send esc"));
    h.tap_label("send esc");
    h.pump_until("the escape", |_| verbs("write_to_pane").len() == 2);
    assert_eq!(
        verbs("write_to_pane")[1],
        "write_to_pane:herdr:herdr:0:false:1b"
    );
}

/// Moves the server's blocked agent to its next block; the rows on screen stay as they are.
fn the_blocked_agent_blocks_again() -> Arc<SessionsController> {
    let source = NavigatorSource::current().expect("the frame owns a source");
    let controller = source.sessions().controller;
    let mut rows: Vec<SessionAgent> = controller.agents.get_untracked();
    rows[0].change_seq += 10;
    expect_mock_sessions_repository().seed_agent_rows_for_tests(HERDR, rows);
    controller
}

#[test]
fn a_pinned_agent_that_blocks_again_reads_its_pane_and_takes_a_reply() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    h.pump_for(SETTLE);
    let alt = Modifiers {
        alt: true,
        ..plain()
    };
    h.key(Key::Named(NamedKey::Enter), alt);
    assert!(h.shown(UNPIN_LABEL), "pinned");
    assert_eq!(pane_text_in_calls_for_tests(), 1);
    app_toasts().clear();

    let controller = the_blocked_agent_blocks_again();
    spawn_local(async move { controller.refresh_agents().await });
    h.pump_until("the new block's read", |_| {
        pane_text_in_calls_for_tests() == 2
    });
    assert!(h.shown(UNPIN_LABEL), "still pinned");
    h.tap_label("send 1");
    h.pump_until("the write", |_| !verbs("write_to_pane").is_empty());
    assert_eq!(
        verbs("write_to_pane"),
        ["write_to_pane:herdr:herdr:0:false:31"]
    );
    assert!(app_toasts().pending_untracked().is_empty(), "not refused");
}

#[test]
fn a_reply_to_a_block_that_was_replaced_sends_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    h.pump_for(SETTLE);
    app_toasts().clear();
    the_blocked_agent_blocks_again();
    h.tap_label("send 1");
    h.pump_until("the toast", |_| {
        !app_toasts().pending_untracked().is_empty()
    });
    assert_eq!(app_toasts().pending_untracked(), [FOCUS_MOVED_TOAST]);
    assert!(verbs("write_to_pane").is_empty());
}

#[test]
fn a_new_block_reads_its_pane_again() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    h.pump_for(SETTLE);
    assert_eq!(pane_text_in_calls_for_tests(), 1);
    let controller = the_blocked_agent_blocks_again();
    spawn_local(async move { controller.refresh_agents().await });
    h.pump_until("the second read", |_| pane_text_in_calls_for_tests() == 2);
}

#[test]
fn a_refused_write_hides_the_buttons_and_says_why_once() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    h.pump_for(SETTLE);
    refuse_pane_writes_for_tests(true);
    h.tap_label("send 1");
    h.pump_until("the buttons gone", |h| !h.shown("send 1"));
    refuse_pane_writes_for_tests(false);
    assert!(!h.shown("send 2") && !h.shown("send esc") && !h.shown(REPLY_CAPTION));
    assert_eq!(app_toasts().pending_untracked().len(), 1, "one toast");
}

#[test]
fn a_read_only_credential_shows_no_reply_buttons() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.is_read_only = true;
        }
    });
    h.open();
    h.pump_for(SETTLE);
    assert!(h.shown(PIN_LABEL), "the preview still shows");
    assert!(!h.shown("send 1") && !h.shown("send esc"));
}

#[test]
fn without_the_pane_text_capability_nothing_is_read_and_the_agents_summary_shows() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    expect_connection_controller().server_info.update(|info| {
        if let Some(info) = info {
            info.capabilities.remove(CAP_PANE_TEXT);
        }
    });
    h.open();
    h.pump_for(SETTLE);
    assert_eq!(pane_text_in_calls_for_tests(), 0);
    assert!(h.shown(SUMMARY), "{:?}", labels(&h));
    assert!(h.shown("send 1"), "the buttons stay");
}

#[test]
fn a_tap_outside_the_panel_closes_it() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    tap(&mut h.root, &mut h.state, kurbo::Point::new(1100.0, 780.0));
    h.settle();
    h.pump_until("the palette closed", |h| !h.shown(PLACEHOLDER));
    assert!(!h.palette_open());
}

#[test]
fn needs_you_lists_another_sessions_agent_and_recent_leaves_that_session_out() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    expect_attention_controller()
        .inject_for_tests(OTHER_SESSION, vec![blocked(3, "migrate", u64::MAX, None)]);
    let store = recency_repository().expect("the app provides the recency store");
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a current-thread runtime")
        .block_on(store.touch(ENDPOINT, OTHER_SESSION, 1));
    h.settle();
    h.open();
    assert!(h.shown("dev \u{b7} migrate"), "{:?}", labels(&h));
    assert!(!h.shown(RECENT_TITLE), "its only session waits");
}

#[test]
fn another_servers_sessions_are_listed_under_its_label() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    save_a_visited_peer(&mut h);
    h.open();
    assert!(h.shown(&PEER_HOST.to_uppercase()), "{:?}", labels(&h));
}

#[test]
fn the_overview_row_opens_the_map() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    h.open();
    h.key(Key::Named(NamedKey::End), plain());
    h.key(Key::Named(NamedKey::Enter), plain());
    h.pump_until("the map", |_| app_nav().on_sessions());
    assert!(!h.palette_open());
}

#[test]
fn every_settings_section_the_search_lists_opens_under_its_title() {
    let _g = serial();
    let _ambient = setup();
    let mut h = fresh();
    // Terminal last, and left to settle: it loads the font catalog for as long as it is mounted.
    for section in settings_sections().into_iter().rev() {
        app_nav().switch_leaf(&section.location);
        h.settle();
        // A wide window keeps the lock action at the list's foot, capitalised.
        assert!(
            labels(&h)
                .iter()
                .any(|label| label.eq_ignore_ascii_case(section.title)),
            "{}: {:?}",
            section.location,
            labels(&h)
        );
    }
    h.pump_for(SETTLE);
    h.open();
    h.type_text("saved servers");
    h.key(Key::Named(NamedKey::Enter), plain());
    h.pump_until("saved servers", |h| !h.shown(PLACEHOLDER));
    let stack = app_nav().inner_stack_for_tests();
    assert!(
        format!("{stack:?}").contains("/settings/app?section=servers"),
        "{stack:?}"
    );
}
