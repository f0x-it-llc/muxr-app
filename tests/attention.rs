//! The attention controller, headless over the mock sessions and terminal repositories: which
//! agents wait, what their panes say, and the replies sent to them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use frust::{GetUntracked, Update, spawn_local};
use frust_reactive::{Owner, ReactiveRuntime};

use muxr::agents::{AgentStatus, AgentSummary, PREVIEW_AGENT_MARKS};
use muxr::connection::{
    CAP_PANE_TEXT, ConnectTarget, ServerInfo, TrustMode, provide_connection_controller,
};
use muxr::features::attention::di::{
    AttentionController, PanePreview, QuickReply, WaitingAgent, expect_attention_controller,
    fetches_for_tests, replies_for, set_reply_failure_window_for_tests, waiting_for,
};
use muxr::features::connect::di::expect_saved_servers;
use muxr::features::connect::domain::entities::{SavedServer, epoch_millis};
use muxr::features::servers::di::use_last_seen;
use muxr::features::servers::domain::entities::{PageSnapshot, SeenServer};
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::di::{
    SessionsController, ShellSessions, expect_mock_sessions_repository, expect_sessions_repository,
};
use muxr::features::sessions::domain::entities::{Session, SessionAgent};
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_pane_text_for_tests, clear_verb_log_for_tests, hold_next_pane_read_for_tests,
    hold_next_pane_write_for_tests, refuse_pane_writes_for_tests, seed_pane_text_for_tests,
    verb_log_for_tests,
};
use muxr::features::terminal::di::FOCUS_MOVED_TOAST;
use muxr::features::terminal::domain::entities::PaneText;
use muxr::ui::toasts::app_toasts;

mod support;
use support::{serial, setup};

const DEADLINE: Duration = Duration::from_secs(5);
const SUMMARY: &str = "Waiting for approval to run the migration";
const REPLIES: [QuickReply; 3] = [QuickReply::ONE, QuickReply::TWO, QuickReply::ESC];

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

struct Rig {
    attention: Arc<AttentionController>,
    sessions: ShellSessions,
    _ambient: Owner,
}

impl Rig {
    /// Connected and listed once; `server` adjusts what the server reported about itself.
    fn new(server: impl FnOnce(&mut ServerInfo)) -> Rig {
        let ambient = setup();
        refuse_pane_writes_for_tests(false);
        clear_pane_text_for_tests();
        clear_verb_log_for_tests();
        set_reply_failure_window_for_tests(10_000);
        let connection = provide_connection_controller();
        muxr::features::connect::di::provide();
        muxr::features::pro::di::provide();
        muxr::features::servers::di::provide_last_seen();
        muxr::features::servers::di::provide_controller();
        muxr::features::sessions::di::provide();
        muxr::features::terminal::di::provide();
        muxr::features::attention::di::provide();
        let rig = Rig {
            attention: expect_attention_controller(),
            sessions: ShellSessions {
                controller: Arc::new(SessionsController::new(expect_sessions_repository())),
                connection: Arc::clone(&connection),
            },
            _ambient: ambient,
        };
        seed_pane_text_for_tests(
            0,
            PaneText {
                lines: vec!["$ run".to_string(), "migrating".to_string()],
                cols: 80,
                rows: 24,
                truncated: false,
            },
        );
        connection.connect(mock_target());
        rig.pump_until("the connection", |_| connection.connected.get_untracked());
        connection
            .server_info
            .update(|info| server(info.as_mut().expect("connected")));
        rig.poll();
        rig
    }

    /// Drops the connection and connects to `host`.
    fn dial(&self, host: &str) {
        let connection = &self.sessions.connection;
        connection.disconnect();
        connection.connect(ConnectTarget {
            host: host.to_string(),
            ..mock_target()
        });
        self.pump_until("the connection", |_| connection.connected.get_untracked());
        connection
            .server_info
            .update(|info| with_pane_text(info.as_mut().expect("connected")));
    }

    fn waiting(&self) -> Vec<WaitingAgent> {
        self.attention.waiting(&self.sessions)
    }

    /// One tick of the sessions poll, and what a surface does with it.
    fn poll(&self) {
        let controller = Arc::clone(&self.sessions.controller);
        let done = Arc::new(());
        let held = Arc::clone(&done);
        spawn_local(async move {
            controller.refresh_background().await;
            drop(held);
        });
        self.pump_until("the list", |_| Arc::strong_count(&done) == 1);
        self.attention.refresh(&self.sessions.controller);
        self.pump_for(Duration::from_millis(100));
    }

    fn pump(&self) {
        ReactiveRuntime::get().expect("setup ran").pump_local();
        std::thread::sleep(Duration::from_millis(1));
    }

    fn pump_for(&self, span: Duration) {
        let until = Instant::now() + span;
        while Instant::now() < until {
            self.pump();
        }
    }

    fn pump_until(&self, what: &str, done: impl Fn(&Rig) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.pump();
        }
    }
}

fn with_pane_text(info: &mut ServerInfo) {
    info.capabilities.insert(CAP_PANE_TEXT.to_string());
}

fn blocked(pane: u32) -> SessionAgent {
    SessionAgent {
        pane_id: pane,
        tab_position: Some(1),
        space_id: None,
        space_name: None,
        tab_name: "notes".to_string(),
        kind: "codex".to_string(),
        name: None,
        display_kind: None,
        status: AgentStatus::Blocked,
        title: None,
        summary: None,
        change_seq: 9,
        state_since_unix_s: None,
    }
}

fn verbs(prefix: &str) -> Vec<String> {
    verb_log_for_tests()
        .into_iter()
        .filter(|entry| entry.starts_with(prefix))
        .collect()
}

#[test]
fn a_blocked_summary_yields_one_agent_with_its_preview_lines() {
    let _g = serial();
    let before = fetches_for_tests();
    let rig = Rig::new(with_pane_text);
    let found = rig.waiting();
    assert_eq!(found.len(), 1, "{found:?}");
    let agent = &found[0];
    assert_eq!(
        (agent.session_id.as_str(), agent.session_name.as_str()),
        (SEEDED_HERDR_ID, "herdr")
    );
    assert_eq!(
        (agent.tab, agent.tab_name.as_str(), agent.pane_id),
        (Some(0), "work", 0)
    );
    assert_eq!(
        (agent.kind.as_str(), agent.agent_name.as_deref()),
        ("claude", Some("reviewer"))
    );
    assert_eq!(agent.summary.as_deref(), Some(SUMMARY));
    assert_eq!(agent.replies, REPLIES);
    assert_eq!(agent.preview, PanePreview::Unread);
    assert_eq!(agent.line(), None);

    rig.attention.load_preview(agent);
    rig.attention.load_preview(agent);
    rig.pump_until("the pane lines", |rig| {
        rig.waiting()[0].preview != PanePreview::Unread
    });
    let read = rig.waiting().remove(0);
    assert_eq!(
        read.preview,
        PanePreview::Lines(vec!["$ run".to_string(), "migrating".to_string()])
    );
    assert_eq!(read.line().as_deref(), Some("migrating"));
    rig.attention.load_preview(&read);
    rig.pump_for(Duration::from_millis(100));
    assert_eq!(verbs("pane_text_in").len(), 1, "read once per change");

    rig.poll();
    assert_eq!(fetches_for_tests() - before, 2, "one per list update");
}

#[test]
fn an_agent_leaving_blocked_is_removed() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    assert_eq!(rig.waiting().len(), 1);
    let calm = PREVIEW_AGENT_MARKS
        .iter()
        .copied()
        .filter(|(status, _)| *status != AgentStatus::Blocked);
    expect_mock_sessions_repository()
        .seed_agents_for_tests(SEEDED_HERDR_ID, Some(AgentSummary::from_statuses(calm)));
    rig.poll();
    assert!(rig.waiting().is_empty());
}

#[test]
fn a_read_only_connection_yields_agents_without_replies_and_sends_none() {
    let _g = serial();
    let rig = Rig::new(|info| {
        with_pane_text(info);
        info.is_read_only = true;
    });
    let found = rig.waiting();
    assert_eq!(found.len(), 1);
    assert!(found[0].replies.is_empty());
    rig.attention.reply(&found[0], QuickReply::ONE);
    rig.pump_for(Duration::from_millis(100));
    assert!(verbs("write_to_pane").is_empty());
}

#[test]
fn a_server_without_pane_text_yields_agents_without_a_preview() {
    let _g = serial();
    let rig = Rig::new(|_| {});
    let found = rig.waiting();
    assert_eq!(found.len(), 1);
    rig.attention.load_preview(&found[0]);
    rig.pump_for(Duration::from_millis(100));
    assert!(verbs("pane_text_in").is_empty());
    assert_eq!(rig.waiting()[0].preview, PanePreview::Unsupported);
    assert_eq!(rig.waiting()[0].line().as_deref(), Some(SUMMARY));
}

#[test]
fn a_reply_sends_its_exact_bytes_to_the_agents_own_pane() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    let mut other = blocked(7);
    rig.attention
        .inject_for_tests(SEEDED_HERDR_ID, vec![other.clone()]);
    let found = rig.waiting();
    assert_eq!(found.len(), 2, "{found:?}");
    for (reply, wire) in REPLIES.into_iter().zip(["31", "32", "1b"]) {
        clear_verb_log_for_tests();
        rig.attention.reply(&rig.waiting()[1], reply);
        rig.pump_until("the write", |_| !verbs("write_to_pane").is_empty());
        assert_eq!(
            verbs("write_to_pane"),
            [format!("write_to_pane:{SEEDED_HERDR_ID}:7:false:{wire}")]
        );
        rig.pump_until("the reply taken", |rig| rig.waiting()[1].replies.is_empty());
        other.change_seq += 1;
        rig.attention
            .inject_for_tests(SEEDED_HERDR_ID, vec![other.clone()]);
    }
    other.status = AgentStatus::Working;
    rig.attention.inject_for_tests(SEEDED_HERDR_ID, vec![other]);
    assert_eq!(rig.waiting().len(), 1);
}

#[test]
fn a_failed_write_hides_that_items_replies_and_says_why_once() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    let before = app_toasts().pending_untracked().len();
    let agent = rig.waiting().remove(0);
    refuse_pane_writes_for_tests(true);
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.attention.reply(&agent, QuickReply::ESC);
    rig.pump_until("both writes", |_| verbs("write_to_pane").len() == 2);
    rig.pump_for(Duration::from_millis(50));
    assert!(rig.attention.reply_failed(&agent.peek_request()));
    assert!(rig.waiting()[0].replies.is_empty());
    assert!(rig.waiting()[0].answers().is_empty());
    assert_eq!(app_toasts().pending_untracked().len() - before, 1);
}

#[test]
fn a_failure_leaves_other_items_alone_and_ends_with_its_window() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    rig.attention
        .inject_for_tests(SEEDED_HERDR_ID, vec![blocked(7)]);
    let seventh = rig.waiting().remove(1);
    set_reply_failure_window_for_tests(300);
    refuse_pane_writes_for_tests(true);
    rig.attention.reply(&seventh, QuickReply::ONE);
    rig.pump_until("the failure", |rig| rig.waiting()[1].replies.is_empty());
    assert_eq!(rig.waiting()[0].replies, REPLIES, "the other item");
    rig.pump_until("the replies back", |rig| {
        rig.waiting()[1].replies == REPLIES
    });
}

#[test]
fn a_second_failure_outlives_the_firsts_window() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    let agent = rig.waiting().remove(0);
    set_reply_failure_window_for_tests(300);
    refuse_pane_writes_for_tests(true);
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.pump_until("the failure", |rig| rig.waiting()[0].replies.is_empty());
    set_reply_failure_window_for_tests(60_000);
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.pump_until("the second write", |_| verbs("write_to_pane").len() == 2);
    rig.pump_for(Duration::from_millis(500));
    assert!(rig.waiting()[0].replies.is_empty());
}

#[test]
fn a_reply_to_an_agent_that_left_blocked_sends_nothing_and_says_so() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    app_toasts().clear();
    let mut other = blocked(7);
    rig.attention
        .inject_for_tests(SEEDED_HERDR_ID, vec![other.clone()]);
    let seventh = rig.waiting().remove(1);
    other.status = AgentStatus::Working;
    rig.attention.inject_for_tests(SEEDED_HERDR_ID, vec![other]);
    rig.attention.reply(&seventh, QuickReply::ONE);
    rig.pump_until("the toast", |_| {
        !app_toasts().pending_untracked().is_empty()
    });
    rig.pump_for(Duration::from_millis(100));
    assert_eq!(app_toasts().pending_untracked(), [FOCUS_MOVED_TOAST]);
    assert!(verbs("write_to_pane").is_empty());
    assert!(!rig.attention.reply_failed(&seventh.peek_request()));
}

fn at(pane: u32, change_seq: u64) -> SessionAgent {
    SessionAgent {
        change_seq,
        ..blocked(pane)
    }
}

/// What the server answers for the herdr session's agents, its list roll-up unchanged.
fn serve(rows: Vec<SessionAgent>) {
    expect_mock_sessions_repository().seed_agent_rows_for_tests(SEEDED_HERDR_ID, rows);
}

fn serving(rows: Vec<SessionAgent>) -> Rig {
    let rig = Rig::new(with_pane_text);
    serve(rows);
    rig.poll();
    app_toasts().clear();
    rig
}

fn places(rig: &Rig) -> Vec<(u32, u64)> {
    let found = rig.waiting().into_iter();
    found
        .map(|agent| (agent.pane_id, agent.change_seq))
        .collect()
}

fn assert_refused(rig: &Rig, agent: &WaitingAgent) {
    rig.attention.reply(agent, QuickReply::ONE);
    rig.pump_until("the toast", |_| {
        !app_toasts().pending_untracked().is_empty()
    });
    rig.pump_for(Duration::from_millis(100));
    assert_eq!(app_toasts().pending_untracked(), [FOCUS_MOVED_TOAST]);
    assert!(verbs("write_to_pane").is_empty());
}

#[test]
fn a_reply_to_a_block_the_server_has_replaced_writes_nothing() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    serve(vec![at(7, 10)]);
    assert_eq!(places(&rig), [(7, 9)], "the local rows lag");
    assert_refused(&rig, &rig.waiting()[0]);
    assert_eq!(rig.waiting()[0].replies, REPLIES, "not taken");
}

#[test]
fn the_attached_sessions_replies_ask_the_server_too() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let controller = &rig.sessions.controller;
    controller.watch_agents_for(Some(SEEDED_HERDR_ID.to_string()));
    rig.pump_until("the attached rows", |_| {
        controller.agents_of.get_untracked().as_deref() == Some(SEEDED_HERDR_ID)
    });
    serve(vec![at(7, 10)]);
    assert_eq!(places(&rig), [(7, 9)]);
    assert_refused(&rig, &rig.waiting()[0]);
}

#[test]
fn a_reply_whose_check_fails_writes_nothing() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    expect_mock_sessions_repository().refuse_agents_for_tests(true);
    assert_refused(&rig, &rig.waiting()[0]);
}

#[test]
fn a_block_takes_one_reply_and_offers_none_until_the_next() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let agent = rig.waiting().remove(0);
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.attention.reply(&agent, QuickReply::TWO);
    rig.pump_until("the reply taken", |rig| rig.waiting()[0].replies.is_empty());
    assert!(rig.waiting()[0].answers().is_empty());
    rig.attention.reply(&agent, QuickReply::ESC);
    rig.pump_for(Duration::from_millis(200));
    assert_eq!(
        verbs("write_to_pane"),
        [format!("write_to_pane:{SEEDED_HERDR_ID}:7:false:31")]
    );
    rig.poll();
    assert!(rig.waiting()[0].replies.is_empty(), "still the same block");
    serve(vec![at(7, 10)]);
    rig.poll();
    assert_eq!(rig.waiting()[0].replies, REPLIES);
    assert!(!rig.waiting()[0].answers().is_empty());
}

#[test]
fn a_taken_reply_is_forgotten_with_its_block() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let request = rig.waiting()[0].peek_request();
    rig.attention.reply(&rig.waiting()[0], QuickReply::ONE);
    rig.pump_until("the reply taken", |rig| rig.attention.reply_taken(&request));
    serve(vec![at(8, 11)]);
    rig.poll();
    rig.pump_for(Duration::from_millis(50));
    rig.attention.refresh(&rig.sessions.controller);
    rig.pump_until("the block forgotten", |rig| {
        !rig.attention.reply_taken(&request)
    });
}

#[test]
fn rows_older_than_a_taken_reply_do_not_forget_it() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let request = rig.waiting()[0].peek_request();
    rig.attention.reply(&rig.waiting()[0], QuickReply::ONE);
    rig.pump_until("the reply taken", |rig| rig.attention.reply_taken(&request));
    serve(vec![at(7, 8)]);
    rig.poll();
    rig.pump_for(Duration::from_millis(50));
    rig.attention.refresh(&rig.sessions.controller);
    rig.pump_for(Duration::from_millis(200));
    assert!(
        rig.attention.reply_taken(&request),
        "an older row is no news"
    );
    serve(vec![at(7, 10)]);
    rig.poll();
    rig.pump_for(Duration::from_millis(50));
    rig.attention.refresh(&rig.sessions.controller);
    rig.pump_until("the block forgotten", |rig| {
        !rig.attention.reply_taken(&request)
    });
}

#[test]
fn a_failed_write_leaves_its_block_answerable_after_the_window() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let agent = rig.waiting().remove(0);
    set_reply_failure_window_for_tests(200);
    refuse_pane_writes_for_tests(true);
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.pump_until("the failure", |rig| rig.waiting()[0].replies.is_empty());
    assert!(!rig.attention.reply_taken(&agent.peek_request()));
    refuse_pane_writes_for_tests(false);
    rig.pump_until("the replies back", |rig| {
        rig.waiting()[0].replies == REPLIES
    });
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.pump_until("the second write", |_| verbs("write_to_pane").len() == 2);
}

#[test]
fn an_equal_summary_still_brings_the_new_blocks() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    rig.attention.load_preview(&rig.waiting()[0]);
    rig.pump_until("the pane lines", |rig| {
        rig.waiting()[0].preview != PanePreview::Unread
    });
    let summary = |rig: &Rig| {
        let listed = rig.sessions.controller.session(SEEDED_HERDR_ID);
        listed.and_then(|session| session.agents)
    };
    let before = summary(&rig);
    serve(vec![at(7, 10)]);
    rig.poll();
    assert_eq!(places(&rig), [(7, 10)]);
    assert_eq!(rig.waiting()[0].preview, PanePreview::Unread);
    let mut calm = at(7, 11);
    calm.status = AgentStatus::Working;
    serve(vec![calm, at(8, 12)]);
    rig.poll();
    assert_eq!(places(&rig), [(8, 12)]);
    assert_eq!(summary(&rig), before);
}

#[test]
fn builds_between_two_list_updates_fetch_a_blocked_session_once_and_a_calm_one_never() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    let before = fetches_for_tests();
    let build = |rig: &Rig| {
        for _ in 0..5 {
            rig.attention.refresh(&rig.sessions.controller);
            rig.pump_for(Duration::from_millis(30));
        }
    };
    build(&rig);
    assert_eq!(fetches_for_tests(), before, "no list update, no fetch");
    rig.poll();
    build(&rig);
    assert_eq!(fetches_for_tests() - before, 1);
    expect_mock_sessions_repository().refuse_agents_for_tests(true);
    rig.poll();
    build(&rig);
    assert_eq!(fetches_for_tests() - before, 2, "a failed fetch waits too");
    expect_mock_sessions_repository().seed_agents_for_tests(SEEDED_HERDR_ID, None);
    rig.poll();
    build(&rig);
    assert_eq!(fetches_for_tests() - before, 2, "nothing blocks");
}

#[test]
fn a_yes_no_prompt_in_the_pane_offers_y_and_n() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    seed_pane_text_for_tests(
        0,
        PaneText {
            lines: vec!["Apply the migration? [y/N]".to_string()],
            cols: 80,
            rows: 24,
            truncated: false,
        },
    );
    rig.attention.load_preview(&rig.waiting()[0]);
    rig.pump_until("the pane lines", |rig| {
        rig.waiting()[0].preview != PanePreview::Unread
    });
    let agent = rig.waiting().remove(0);
    assert_eq!(agent.answers(), [QuickReply::YES, QuickReply::NO]);
    rig.attention.reply(&agent, QuickReply::THREE);
    rig.attention.reply(&agent, QuickReply::YES);
    rig.pump_until("the write", |_| !verbs("write_to_pane").is_empty());
    rig.pump_for(Duration::from_millis(100));
    assert_eq!(
        verbs("write_to_pane"),
        [format!("write_to_pane:{SEEDED_HERDR_ID}:0:false:79")]
    );
}

#[test]
fn replies_for_reads_the_last_three_lines_that_say_something() {
    let lines = |of: &[&str]| of.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let labels =
        |of: &[&str]| -> Vec<&str> { replies_for(&lines(of)).iter().map(|r| r.label).collect() };
    for prompt in ["[y/N]", "[Y/n]", "(y/n)", "(yes/no)", "(Y/N)", "(YES/no)"] {
        assert_eq!(labels(&[&format!("Continue? {prompt} ")]), ["y", "n"]);
    }
    assert_eq!(labels(&["go? (y/n)", "", "a", " ", "b", ""]), ["y", "n"]);
    let numbered = ["1", "2", "3", "esc"];
    assert_eq!(labels(&["go? (y/n)", "a", "b", "c"]), numbered);
    assert_eq!(labels(&["1. Yes", "2. No"]), numbered);
    assert_eq!(labels(&[]), numbered);
    let bytes =
        |of: &[&str]| -> Vec<&[u8]> { replies_for(&lines(of)).iter().map(|r| r.bytes).collect() };
    assert_eq!(bytes(&["(y/n)"]), [b"y", b"n"]);
    assert_eq!(bytes(&[]), [b"1", b"2", b"3", b"\x1b"]);
}

#[test]
fn waiting_for_is_compact_and_silent_without_a_usable_stamp() {
    const NOW: u64 = 1_765_400_000;
    let after = |secs: u64| waiting_for(Some(NOW - secs), NOW);
    for (secs, text) in [
        (0, "now"),
        (59, "now"),
        (60, "1m"),
        (3_599, "59m"),
        (3_600, "1h"),
        (86_399, "23h"),
        (86_400, "1d"),
        (30 * 86_400, "30d"),
    ] {
        assert_eq!(after(secs).as_deref(), Some(text), "{secs} s");
    }
    assert_eq!(waiting_for(None, NOW), None);
    assert_eq!(waiting_for(Some(0), NOW), None);
    assert_eq!(waiting_for(Some(NOW + 1), NOW), None);
}

#[test]
fn a_waiting_agent_carries_when_its_block_began() {
    let _g = serial();
    let rig = Rig::new(|_| {
        expect_mock_sessions_repository().seed_state_since_for_tests(0, 1_765_400_000);
    });
    assert_eq!(rig.waiting()[0].state_since_unix_s, Some(1_765_400_000));
}

#[test]
fn the_counts_follow_the_connected_servers_summaries() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    let counts = |rig: &Rig| {
        (
            rig.attention.count(&rig.sessions),
            rig.attention.working_count(&rig.sessions),
            rig.attention.done_count(&rig.sessions),
        )
    };
    assert_eq!(counts(&rig), (1, 1, 1));
    expect_mock_sessions_repository().seed_agents_for_tests(
        SEEDED_HERDR_ID,
        Some(AgentSummary {
            total: 5,
            working: 3,
            done: 2,
            ..AgentSummary::default()
        }),
    );
    rig.poll();
    assert_eq!(counts(&rig), (0, 3, 2));
    rig.sessions.connection.disconnect();
    assert_eq!(counts(&rig), (0, 0, 0));
}

fn save_server(host: &str, port: u16) {
    expect_saved_servers()
        .save(SavedServer {
            host: host.to_string(),
            port,
            trust_mode: TrustMode::System,
            label: format!("{host} label"),
            last_used_ms: epoch_millis(),
            read_only: false,
            has_credential: false,
            token_name: None,
            fingerprint: None,
        })
        .expect("the mock store never fails");
}

fn see(endpoint: &str, sessions: Vec<Session>, ago_ms: i64) {
    use_last_seen().expect("provided").record_seen(
        endpoint,
        SeenServer {
            glimpses: Vec::new(),
            seen_at_ms: epoch_millis() - ago_ms,
            page: Some(Arc::new(PageSnapshot {
                sessions,
                info: None,
                read_only: false,
            })),
        },
    );
}

#[test]
fn elsewhere_lists_other_servers_last_seen_waiting_and_no_others() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    let live = "mock.example:7777";
    for host in [
        "mock.example",
        "busy.example",
        "calm.example",
        "new.example",
    ] {
        save_server(host, 7777);
    }
    let sessions = expect_mock_sessions_repository().snapshot();
    let quiet = sessions
        .iter()
        .filter(|session| session.id != SEEDED_HERDR_ID)
        .cloned()
        .collect();
    see("busy.example:7777", sessions.clone(), 2 * 3_600_000 + 1_000);
    see("calm.example:7777", quiet, 0);
    see(live, sessions.clone(), 0);
    let found = |rig: &Rig| -> Vec<(String, u32, String)> {
        rig.attention
            .elsewhere()
            .into_iter()
            .map(|at| (at.label, at.blocked, at.age))
            .collect()
    };
    let busy = |age: &str| [("busy.example label".to_string(), 1, age.to_string())];
    assert_eq!(found(&rig), busy("2h ago"));
    see("busy.example:7777", sessions, 5_000);
    assert_eq!(found(&rig), busy("just now"));
}

#[test]
fn another_server_with_the_same_session_id_inherits_nothing() {
    let _g = serial();
    let rig = serving(vec![at(7, 9), at(8, 9)]);
    let (seventh, eighth) = (rig.waiting().remove(0), rig.waiting().remove(1));
    rig.attention.load_preview(&seventh);
    rig.pump_until("the pane lines", |rig| {
        rig.waiting()[0].preview != PanePreview::Unread
    });
    rig.attention.reply(&seventh, QuickReply::ONE);
    rig.pump_until("the reply taken", |rig| {
        rig.attention.reply_taken(&seventh.peek_request())
    });
    refuse_pane_writes_for_tests(true);
    rig.attention.reply(&eighth, QuickReply::ONE);
    rig.pump_until("the failure", |rig| {
        rig.attention.reply_failed(&eighth.peek_request())
    });

    expect_mock_sessions_repository().refuse_agents_for_tests(true);
    rig.dial("mock.example");
    assert_eq!(places(&rig), [(7, 9), (8, 9)], "a redial keeps them");

    rig.dial("other.example");
    rig.poll();
    assert!(!places(&rig).contains(&(7, 9)), "{:?}", places(&rig));
    assert!(!rig.attention.reply_taken(&seventh.peek_request()));
    assert!(!rig.attention.reply_failed(&eighth.peek_request()));

    expect_mock_sessions_repository().refuse_agents_for_tests(false);
    rig.poll();
    let found = rig.waiting();
    assert_eq!(places(&rig), [(7, 9), (8, 9)], "its own rows");
    for agent in &found {
        assert_eq!(agent.preview, PanePreview::Unread);
        assert_eq!(agent.replies, REPLIES);
    }
}

const OTHER_HOST: &str = "other.example";

/// The other server, listing the same blocks under the same ids as the first one did.
fn switch_to_a_twin(rig: &Rig) {
    rig.dial(OTHER_HOST);
    rig.poll();
    assert_eq!(places(rig), [(7, 9)], "the twin's own rows");
}

/// The twin shows its block as nobody has read or answered it, and was written nothing.
fn assert_twin_untouched(rig: &Rig, agent: &WaitingAgent) {
    let request = agent.peek_request();
    assert!(!rig.attention.reply_taken(&request), "taken");
    assert!(!rig.attention.reply_failed(&request), "failed");
    let twin = rig.waiting().remove(0);
    assert_eq!(twin.preview, PanePreview::Unread, "lines");
    assert_eq!(twin.replies, REPLIES);
    assert!(verbs("write_to_pane").is_empty(), "a write went out");
    assert!(app_toasts().pending_untracked().is_empty());
}

#[test]
fn a_write_answered_after_a_switch_marks_nothing_on_the_new_server() {
    let _g = serial();
    for refused in [false, true] {
        let rig = serving(vec![at(7, 9)]);
        let agent = rig.waiting().remove(0);
        let release = hold_next_pane_write_for_tests();
        rig.attention.reply(&agent, QuickReply::ONE);
        rig.pump_until("the held write", |_| verbs("write_to_pane").len() == 1);

        switch_to_a_twin(&rig);
        clear_verb_log_for_tests();
        refuse_pane_writes_for_tests(refused);
        release.send(()).expect("the write is still out");
        rig.pump_for(Duration::from_millis(100));
        assert_twin_untouched(&rig, &agent);
    }
}

#[test]
fn a_reply_queued_behind_a_held_write_never_reaches_the_new_server() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let agent = rig.waiting().remove(0);
    let release = hold_next_pane_write_for_tests();
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.attention.reply(&agent, QuickReply::TWO);
    rig.pump_until("the held write", |_| verbs("write_to_pane").len() == 1);

    switch_to_a_twin(&rig);
    clear_verb_log_for_tests();
    let reads = expect_mock_sessions_repository().agent_reads_for_tests();
    release.send(()).expect("the write is still out");
    rig.pump_for(Duration::from_millis(150));
    assert_twin_untouched(&rig, &agent);
    assert_eq!(
        expect_mock_sessions_repository().agent_reads_for_tests(),
        reads,
        "the new server is not even asked"
    );
}

#[test]
fn a_reply_tapped_just_before_a_switch_never_reaches_the_new_server() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let agent = rig.waiting().remove(0);
    let reads = expect_mock_sessions_repository().agent_reads_for_tests();
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.dial(OTHER_HOST);
    rig.pump_for(Duration::from_millis(150));
    assert_eq!(
        expect_mock_sessions_repository().agent_reads_for_tests(),
        reads
    );
    rig.poll();
    assert_twin_untouched(&rig, &agent);
}

#[test]
fn a_check_answered_after_a_switch_neither_writes_nor_says_anything() {
    let _g = serial();
    for stands in [true, false] {
        let rig = serving(vec![at(7, 9)]);
        let agent = rig.waiting().remove(0);
        let repository = expect_mock_sessions_repository();
        if !stands {
            serve(vec![at(7, 10)]);
        }
        let reads = repository.agent_reads_for_tests();
        let release = repository.hold_next_agents_for_tests();
        rig.attention.reply(&agent, QuickReply::ONE);
        rig.pump_until("the check", |_| repository.agent_reads_for_tests() > reads);
        rig.pump_for(Duration::from_millis(50));

        serve(vec![at(7, 9)]);
        switch_to_a_twin(&rig);
        release.send(()).expect("the check is still out");
        rig.pump_for(Duration::from_millis(100));
        assert_twin_untouched(&rig, &agent);
    }
}

#[test]
fn pane_lines_read_before_a_switch_are_not_shown_on_the_new_server() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    let agent = rig.waiting().remove(0);
    let release = hold_next_pane_read_for_tests();
    rig.attention.load_preview(&agent);
    rig.pump_until("the held read", |_| verbs("pane_text_in").len() == 1);

    switch_to_a_twin(&rig);
    release.send(()).expect("the read is still out");
    rig.pump_for(Duration::from_millis(100));
    assert_twin_untouched(&rig, &agent);

    rig.attention.load_preview(&rig.waiting()[0]);
    rig.pump_until("the twin's own lines", |rig| {
        rig.waiting()[0].preview != PanePreview::Unread
    });
}

#[test]
fn rows_fetched_before_a_switch_are_not_listed_on_the_new_server() {
    let _g = serial();
    let rig = serving(vec![at(7, 9)]);
    serve(vec![at(8, 11)]);
    let repository = expect_mock_sessions_repository();
    let release = repository.hold_next_agents_for_tests();
    let reads = repository.agent_reads_for_tests();
    rig.poll();
    assert_eq!(repository.agent_reads_for_tests(), reads + 1, "held");

    rig.dial(OTHER_HOST);
    assert!(rig.waiting().is_empty(), "{:?}", places(&rig));
    release.send(()).expect("the fetch is still out");
    rig.pump_for(Duration::from_millis(100));
    assert!(rig.waiting().is_empty(), "{:?}", places(&rig));
    assert_eq!(repository.agent_reads_for_tests(), reads + 1);

    serve(vec![at(7, 9)]);
    rig.poll();
    assert_eq!(places(&rig), [(7, 9)], "its own fetch is not blocked");
}
