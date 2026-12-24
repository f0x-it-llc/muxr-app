use std::collections::HashMap;

use crate::agents::AgentStatus;
use crate::features::servers::domain::entities::{FaceKind, LastSeen, ServerFace};
use crate::features::sessions::domain::entities::{Session, SessionAgent, SessionBackend};

const LINE_CHARS: usize = 80;
const PROMPT_LINES: usize = 3;
const PREVIEW_LINES: usize = 4;
const NEEDS_YOU: &str = "needs you";
const YES_NO_PROMPTS: [&str; 3] = ["[y/n]", "(y/n)", "(yes/no)"];

/// A pane of any session, attached or not.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PeekRequest {
    pub session: String,
    pub pane: u32,
    /// The block a reply is offered for; `None` for a pane nobody blocks in.
    pub change_seq: Option<u64>,
}

impl PeekRequest {
    /// Whether `agent` is still in the very block this was offered for.
    pub fn is_block_of(&self, agent: &SessionAgent) -> bool {
        agent.pane_id == self.pane
            && agent.status == AgentStatus::Blocked
            && Some(agent.change_seq) == self.change_seq
    }

    /// Whether `agent` is in this block, or is a row from before it: neither says the block ended.
    pub fn is_or_precedes(&self, agent: &SessionAgent) -> bool {
        self.is_block_of(agent)
            || (agent.pane_id == self.pane
                && self.change_seq.is_some_and(|seq| agent.change_seq < seq))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peek {
    pub request: PeekRequest,
    pub quick_replies: Vec<QuickReply>,
}

/// An answer sent to a waiting agent's pane as raw bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickReply {
    pub label: &'static str,
    pub bytes: &'static [u8],
}

impl QuickReply {
    pub const ONE: QuickReply = QuickReply {
        label: "1",
        bytes: b"1",
    };
    pub const TWO: QuickReply = QuickReply {
        label: "2",
        bytes: b"2",
    };
    pub const THREE: QuickReply = QuickReply {
        label: "3",
        bytes: b"3",
    };
    pub const YES: QuickReply = QuickReply {
        label: "y",
        bytes: b"y",
    };
    pub const NO: QuickReply = QuickReply {
        label: "n",
        bytes: b"n",
    };
    pub const ESC: QuickReply = QuickReply {
        label: "esc",
        bytes: b"\x1b",
    };

    pub fn accessibility_label(&self) -> String {
        format!("Send {}", self.label)
    }
}

/// The replies an agent takes: none unless it is blocked, the credential is read-write and its
/// backend has not refused a write.
pub fn quick_replies(
    status: AgentStatus,
    backend: Option<SessionBackend>,
    read_write: bool,
    refused: &[SessionBackend],
) -> Vec<QuickReply> {
    let accepts = backend.is_none_or(|backend| !refused.contains(&backend));
    if status == AgentStatus::Blocked && read_write && accepts {
        vec![QuickReply::ONE, QuickReply::TWO, QuickReply::ESC]
    } else {
        Vec::new()
    }
}

/// The replies that fit what the pane asks: y and n for a yes/no prompt, else the numbered choices.
pub fn replies_for(preview_lines: &[String]) -> Vec<QuickReply> {
    let asks_yes_no = preview_lines
        .iter()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(PROMPT_LINES)
        .any(|line| {
            let line = line.to_ascii_lowercase();
            YES_NO_PROMPTS.iter().any(|prompt| line.contains(prompt))
        });
    if asks_yes_no {
        vec![QuickReply::YES, QuickReply::NO]
    } else {
        vec![
            QuickReply::ONE,
            QuickReply::TWO,
            QuickReply::THREE,
            QuickReply::ESC,
        ]
    }
}

fn compact_age(secs: u64) -> String {
    match secs {
        0..60 => "now".to_string(),
        60..3_600 => format!("{}m", secs / 60),
        3_600..86_400 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// How long an agent has been in its state; `None` for an unknown stamp or one in the future.
pub fn waiting_for(state_since_unix_s: Option<u64>, now_unix_s: u64) -> Option<String> {
    let since = state_since_unix_s.filter(|since| *since != 0)?;
    now_unix_s.checked_sub(since).map(compact_age)
}

/// What another saved server showed waiting when it was last seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingElsewhere {
    pub endpoint: String,
    pub label: String,
    pub blocked: u32,
    pub age: String,
}

impl WaitingElsewhere {
    pub fn line(&self) -> String {
        format!("{} waiting \u{b7} as of {}", self.blocked, self.age)
    }

    pub fn accessibility_label(&self) -> String {
        format!("Switch to {}", self.label)
    }
}

/// `2 agents need you`, the spoken form of a count.
pub fn need_you_label(count: usize) -> String {
    match count {
        1 => "1 agent needs you".to_string(),
        _ => format!("{count} agents need you"),
    }
}

/// Never the live server, nor one the keyring still locks.
pub fn waiting_elsewhere(
    faces: &[ServerFace],
    seen: &LastSeen,
    now_ms: i64,
) -> Vec<WaitingElsewhere> {
    faces
        .iter()
        .filter(|face| !matches!(face.kind, FaceKind::Live | FaceKind::Locked))
        .filter_map(|face| {
            let seen = seen.get(&face.endpoint)?;
            let blocked = seen
                .page
                .as_ref()?
                .sessions
                .iter()
                .filter_map(|session| session.agents.as_ref())
                .map(|agents| agents.blocked)
                .sum();
            let secs = now_ms.saturating_sub(seen.seen_at_ms).max(0).unsigned_abs() / 1_000;
            (blocked > 0).then(|| WaitingElsewhere {
                endpoint: face.endpoint.clone(),
                label: face.label.clone(),
                blocked,
                age: if secs < 60 {
                    "just now".to_string()
                } else {
                    format!("{} ago", compact_age(secs))
                },
            })
        })
        .collect()
}

/// What is known of a waiting pane's last lines.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PanePreview {
    /// The server cannot serve pane text.
    #[default]
    Unsupported,
    /// Not read since the agent last changed.
    Unread,
    /// Empty when the read failed.
    Lines(Vec<String>),
}

/// A blocked agent of one of the connected server's live sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingAgent {
    pub key: String,
    pub session_id: String,
    pub session_name: String,
    pub backend: SessionBackend,
    pub space_id: Option<String>,
    pub tab: Option<u32>,
    pub tab_name: String,
    pub pane_id: u32,
    pub kind: String,
    pub agent_name: Option<String>,
    pub summary: Option<String>,
    /// Stamps the state the agent is in: it grows with every change.
    pub change_seq: u64,
    pub state_since_unix_s: Option<u64>,
    pub preview: PanePreview,
    pub replies: Vec<QuickReply>,
}

impl WaitingAgent {
    fn new(session: &Session, agent: &SessionAgent) -> WaitingAgent {
        WaitingAgent {
            key: agent_key(&session.id, agent),
            session_id: session.id.clone(),
            session_name: session.name.clone(),
            backend: session.backend,
            space_id: agent.space_id.clone(),
            tab: agent.tab_position,
            tab_name: agent.tab_name.clone(),
            pane_id: agent.pane_id,
            kind: agent.kind.clone(),
            agent_name: agent.name.clone(),
            summary: agent.summary.clone(),
            change_seq: agent.change_seq,
            state_since_unix_s: agent.state_since_unix_s,
            preview: PanePreview::default(),
            replies: Vec::new(),
        }
    }

    pub fn peek_request(&self) -> PeekRequest {
        PeekRequest {
            session: self.session_id.clone(),
            pane: self.pane_id,
            change_seq: Some(self.change_seq),
        }
    }

    /// The [`replies_for`] what the pane shows; none while the agent takes no replies.
    pub fn answers(&self) -> Vec<QuickReply> {
        match &self.preview {
            _ if self.replies.is_empty() => Vec::new(),
            PanePreview::Lines(lines) => replies_for(lines),
            PanePreview::Unsupported | PanePreview::Unread => replies_for(&[]),
        }
    }

    /// The pane's last line, else the agent's summary; nothing while the pane is still unread.
    pub fn line(&self) -> Option<String> {
        match &self.preview {
            PanePreview::Unsupported => self.summary_line(),
            PanePreview::Unread => None,
            PanePreview::Lines(lines) => last_line(lines).or_else(|| self.summary_line()),
        }
    }

    /// The session and the agent's name, else its tab's, else its kind.
    pub fn title(&self) -> String {
        let named = [self.agent_name.as_deref(), Some(self.tab_name.as_str())]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|name| !name.is_empty())
            .unwrap_or(&self.kind);
        format!("{} \u{b7} {named}", self.session_name)
    }

    pub fn open_label(&self) -> String {
        format!("Open {}", self.title())
    }

    /// The agent's own summary, else `needs you`.
    pub fn ask(&self) -> String {
        self.summary_line().unwrap_or_else(|| NEEDS_YOU.to_string())
    }

    /// The last lines of a read pane, trailing blank ones left out; empty for any other preview.
    pub fn preview_tail(&self) -> &[String] {
        let PanePreview::Lines(lines) = &self.preview else {
            return &[];
        };
        let end = lines
            .iter()
            .rposition(|line| !line.trim().is_empty())
            .map_or(0, |last| last + 1);
        &lines[end.saturating_sub(PREVIEW_LINES)..end]
    }

    fn summary_line(&self) -> Option<String> {
        self.summary
            .as_deref()
            .and_then(|summary| summary.lines().map(str::trim).find(|line| !line.is_empty()))
            .map(clip)
    }
}

pub fn agent_key(session_id: &str, agent: &SessionAgent) -> String {
    format!(
        "{session_id}#{}#{}#{}",
        agent.space_id.as_deref().unwrap_or(""),
        agent.tab_position.map_or(-1, i64::from),
        agent.pane_id
    )
}

/// Every blocked agent of the live sessions in `rows`, oldest block first.
pub fn blocked_agents(
    sessions: &[Session],
    rows: &HashMap<String, Vec<SessionAgent>>,
) -> Vec<WaitingAgent> {
    let mut found: Vec<WaitingAgent> = sessions
        .iter()
        .filter(|session| session.status.is_live())
        .flat_map(|session| {
            rows.get(&session.id)
                .into_iter()
                .flatten()
                .filter(|agent| agent.status == AgentStatus::Blocked)
                .map(|agent| WaitingAgent::new(session, agent))
        })
        .collect();
    found.sort_by_key(|found| found.change_seq);
    found
}

fn clip(line: &str) -> String {
    if line.chars().count() <= LINE_CHARS {
        return line.to_string();
    }
    let head: String = line.chars().take(LINE_CHARS - 1).collect();
    format!("{head}\u{2026}")
}

fn last_line(lines: &[String]) -> Option<String> {
    lines
        .iter()
        .rev()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())
        .map(clip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::sessions::domain::entities::{LayoutSummary, SessionStatus, ThirdMetric};

    fn agent(pane: u32, seq: u64, status: AgentStatus) -> SessionAgent {
        SessionAgent {
            pane_id: pane,
            tab_position: Some(0),
            space_id: None,
            space_name: None,
            tab_name: "work".to_string(),
            kind: "claude".to_string(),
            name: None,
            display_kind: None,
            status,
            title: None,
            summary: Some("\n  waiting for approval  \nmore".to_string()),
            change_seq: seq,
            state_since_unix_s: None,
        }
    }

    fn session(id: &str, status: SessionStatus) -> Session {
        Session {
            id: id.to_string(),
            name: id.to_string(),
            status,
            backend: SessionBackend::Herdr,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: 0,
                panes: 0,
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: Vec::new(),
                space: None,
            },
            agents: None,
        }
    }

    #[test]
    fn only_blocked_agents_of_live_sessions_wait_oldest_first() {
        let sessions = [
            session("a", SessionStatus::Running),
            session("b", SessionStatus::Running),
            session("gone", SessionStatus::Resurrectible),
        ];
        let blocked = |pane, seq| agent(pane, seq, AgentStatus::Blocked);
        let rows = HashMap::from([
            (
                "a".to_string(),
                vec![blocked(1, 9), agent(2, 1, AgentStatus::Working)],
            ),
            ("b".to_string(), vec![blocked(3, 4)]),
            ("gone".to_string(), vec![blocked(4, 2)]),
        ]);
        let found = blocked_agents(&sessions, &rows);
        let panes: Vec<u32> = found.iter().map(|found| found.pane_id).collect();
        assert_eq!(panes, [3, 1]);
        assert_eq!(found[0].key, "b##0#3");
    }

    #[test]
    fn the_pane_line_is_the_last_non_empty_one_cut_to_80() {
        let lines = ["a".to_string(), "b".repeat(100), "  ".to_string()];
        let line = last_line(&lines).unwrap();
        assert_eq!(line.chars().count(), 80);
        assert!(last_line(&["".to_string()]).is_none());
    }

    #[test]
    fn a_blank_or_unservable_pane_falls_back_to_the_summary_and_an_unread_one_shows_nothing() {
        let session = session("s", SessionStatus::Running);
        let mut waiting = WaitingAgent::new(&session, &agent(1, 1, AgentStatus::Blocked));
        assert_eq!(waiting.line().as_deref(), Some("waiting for approval"));
        waiting.preview = PanePreview::Unread;
        assert_eq!(waiting.line(), None);
        waiting.preview = PanePreview::Lines(vec![" ".to_string()]);
        assert_eq!(waiting.line().as_deref(), Some("waiting for approval"));
        waiting.preview = PanePreview::Lines(vec!["yes or no?".to_string()]);
        assert_eq!(waiting.line().as_deref(), Some("yes or no?"));
    }

    #[test]
    fn replies_need_a_block_read_write_and_an_accepting_backend() {
        let herdr = Some(SessionBackend::Herdr);
        let (blocked, working) = (AgentStatus::Blocked, AgentStatus::Working);
        let all = [QuickReply::ONE, QuickReply::TWO, QuickReply::ESC];
        assert_eq!(quick_replies(blocked, herdr, true, &[]), all);
        assert_eq!(quick_replies(blocked, None, true, &[]), all);
        assert_eq!(
            quick_replies(blocked, herdr, true, &[SessionBackend::Tmux]),
            all
        );
        assert!(quick_replies(blocked, herdr, true, &[SessionBackend::Herdr]).is_empty());
        assert!(quick_replies(blocked, herdr, false, &[]).is_empty());
        assert!(quick_replies(working, herdr, true, &[]).is_empty());
    }

    #[test]
    fn a_title_names_the_agent_then_its_tab_then_its_kind() {
        let session = session("herdr", SessionStatus::Running);
        let mut waiting = WaitingAgent::new(&session, &agent(1, 1, AgentStatus::Blocked));
        assert_eq!(waiting.title(), "herdr \u{b7} work");
        waiting.agent_name = Some("reviewer".to_string());
        assert_eq!(waiting.title(), "herdr \u{b7} reviewer");
        assert_eq!(waiting.open_label(), "Open herdr \u{b7} reviewer");
        waiting.agent_name = Some(" ".to_string());
        waiting.tab_name.clear();
        assert_eq!(waiting.title(), "herdr \u{b7} claude");
    }

    #[test]
    fn an_agent_without_a_summary_just_needs_you() {
        let session = session("s", SessionStatus::Running);
        let mut waiting = WaitingAgent::new(&session, &agent(1, 1, AgentStatus::Blocked));
        assert_eq!(waiting.ask(), "waiting for approval");
        waiting.summary = Some(" \n".to_string());
        assert_eq!(waiting.ask(), "needs you");
    }

    #[test]
    fn the_preview_tail_is_the_last_four_lines_without_trailing_blanks() {
        let session = session("s", SessionStatus::Running);
        let mut waiting = WaitingAgent::new(&session, &agent(1, 1, AgentStatus::Blocked));
        assert!(waiting.preview_tail().is_empty());
        let lines = |of: &[&str]| PanePreview::Lines(of.iter().map(|l| l.to_string()).collect());
        waiting.preview = lines(&["a", "b", "", "c", "d", " ", ""]);
        assert_eq!(waiting.preview_tail(), ["b", "", "c", "d"]);
        waiting.preview = lines(&["only"]);
        assert_eq!(waiting.preview_tail(), ["only"]);
        waiting.preview = lines(&["", " "]);
        assert!(waiting.preview_tail().is_empty());
    }

    #[test]
    fn spoken_labels_agree_with_their_counts() {
        assert_eq!(need_you_label(1), "1 agent needs you");
        assert_eq!(need_you_label(2), "2 agents need you");
        assert_eq!(QuickReply::ESC.accessibility_label(), "Send esc");
        let elsewhere = WaitingElsewhere {
            endpoint: "studio:7777".to_string(),
            label: "studio".to_string(),
            blocked: 2,
            age: "2h ago".to_string(),
        };
        assert_eq!(elsewhere.line(), "2 waiting \u{b7} as of 2h ago");
        assert_eq!(elsewhere.accessibility_label(), "Switch to studio");
    }
}
