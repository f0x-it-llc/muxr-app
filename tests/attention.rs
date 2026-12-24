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
    fetches_for_tests,
};
use muxr::features::sessions::data::repositories::mock_sessions_repository::SEEDED_HERDR_ID;
use muxr::features::sessions::di::{
    SessionsController, ShellSessions, expect_mock_sessions_repository, expect_sessions_repository,
};
use muxr::features::sessions::domain::entities::{SessionAgent, SessionBackend};
use muxr::features::terminal::data::repositories::mock_terminal_repository::{
    clear_pane_text_for_tests, clear_verb_log_for_tests, refuse_pane_writes_for_tests,
    seed_pane_text_for_tests, verb_log_for_tests,
};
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
        let connection = provide_connection_controller();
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
    assert_eq!(fetches_for_tests() - before, 1, "an unchanged summary");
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
    let mut other = SessionAgent {
        pane_id: 7,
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
    };
    rig.attention
        .inject_for_tests(SEEDED_HERDR_ID, vec![other.clone()]);
    let found = rig.waiting();
    assert_eq!(found.len(), 2, "{found:?}");
    for (reply, wire) in REPLIES.into_iter().zip(["31", "32", "1b"]) {
        clear_verb_log_for_tests();
        rig.attention.reply(&found[1], reply);
        rig.pump_until("the write", |_| !verbs("write_to_pane").is_empty());
        assert_eq!(
            verbs("write_to_pane"),
            [format!("write_to_pane:{SEEDED_HERDR_ID}:7:false:{wire}")]
        );
    }
    other.status = AgentStatus::Working;
    rig.attention.inject_for_tests(SEEDED_HERDR_ID, vec![other]);
    assert_eq!(rig.waiting().len(), 1);
}

#[test]
fn a_refused_write_takes_the_backends_replies_away_and_says_why_once() {
    let _g = serial();
    let rig = Rig::new(with_pane_text);
    let before = app_toasts().pending_untracked().len();
    let agent = rig.waiting().remove(0);
    refuse_pane_writes_for_tests(true);
    rig.attention.reply(&agent, QuickReply::ONE);
    rig.attention.reply(&agent, QuickReply::ESC);
    rig.pump_until("both writes", |_| verbs("write_to_pane").len() == 2);
    rig.pump_for(Duration::from_millis(50));
    refuse_pane_writes_for_tests(false);
    assert_eq!(rig.attention.refused(), [SessionBackend::Herdr]);
    assert!(rig.waiting()[0].replies.is_empty());
    assert_eq!(app_toasts().pending_untracked().len() - before, 1);
}
