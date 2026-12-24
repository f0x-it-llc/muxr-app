//! Which agents wait for the user, over every session of the connected server: the polled
//! session's rows plus one fetch per other session whose list summary reports a block.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use frust::{Get, GetUntracked, RwSignal, Update, WithUntracked, spawn_local};

use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::CAP_PANE_TEXT;
use crate::features::attention::domain::entities::{
    PanePreview, PeekRequest, QuickReply, WaitingAgent, blocked_agents, quick_replies,
};
use crate::features::sessions::di::{SessionsController, ShellSessions};
use crate::features::sessions::domain::entities::{SessionAgent, SessionBackend};
use crate::features::terminal::di::SharedTerminalRepository;
use crate::ui::toasts::app_toasts;

const PANE_LINES: u32 = 8;

static FETCHES: AtomicUsize = AtomicUsize::new(0);

/// How many other-session agent fetches were made.
pub fn fetches_for_tests() -> usize {
    FETCHES.load(Ordering::SeqCst)
}

type Rows = HashMap<String, Vec<SessionAgent>>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct AttentionController {
    terminal: SharedTerminalRepository,
    others: RwSignal<Rows>,
    injected: RwSignal<Rows>,
    /// By agent key, with the change the pane was read at.
    lines: RwSignal<HashMap<String, (u64, Vec<String>)>>,
    /// Backends that refused a write: no quick replies for them for the rest of the session.
    refused: RwSignal<Vec<SessionBackend>>,
    fetched: Mutex<HashMap<String, AgentSummary>>,
    in_flight: Mutex<HashSet<String>>,
    reading: Mutex<HashSet<String>>,
}

impl AttentionController {
    /// Call under the owner that should keep the signals alive.
    pub fn new(terminal: SharedTerminalRepository) -> AttentionController {
        AttentionController {
            terminal,
            others: RwSignal::new(HashMap::new()),
            injected: RwSignal::new(HashMap::new()),
            lines: RwSignal::new(HashMap::new()),
            refused: RwSignal::new(Vec::new()),
            fetched: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashSet::new()),
            reading: Mutex::new(HashSet::new()),
        }
    }

    /// Adds rows to a listed session as if the server had reported them.
    pub fn inject_for_tests(&self, session_id: &str, rows: Vec<SessionAgent>) {
        self.injected.update(|map| {
            map.insert(session_id.to_string(), rows);
        });
    }

    /// Every waiting agent, oldest block first; none while the server is out of reach. Tracked,
    /// so a surface calling this and [`Self::refresh`] in its build follows the sessions poll.
    pub fn waiting(&self, sessions: &ShellSessions) -> Vec<WaitingAgent> {
        let ShellSessions {
            controller,
            connection,
        } = sessions;
        let (info, connected) = (connection.server_info.get(), connection.connected.get());
        let (Some(info), false) = (info, !connected || controller.is_offline()) else {
            return Vec::new();
        };
        let pane_text = info.supports(CAP_PANE_TEXT);
        let (lines, refused) = (self.lines.get(), self.refused());
        let mut found = blocked_agents(&controller.sessions.get(), &self.rows(controller));
        for agent in &mut found {
            agent.replies = quick_replies(
                AgentStatus::Blocked,
                Some(agent.backend),
                !info.is_read_only,
                &refused,
            );
            agent.preview = match lines.get(&agent.key) {
                _ if !pane_text => PanePreview::Unsupported,
                Some((seq, lines)) if *seq == agent.change_seq => PanePreview::Lines(lines.clone()),
                _ => PanePreview::Unread,
            };
        }
        found
    }

    fn rows(&self, controller: &SessionsController) -> Rows {
        let sessions = controller.sessions.get();
        let mut rows = Rows::new();
        if let Some(of) = controller.agents_of.get() {
            rows.insert(of, controller.agents.get());
        }
        for (id, found) in self.others.get() {
            let blocking = sessions.iter().any(|session| {
                session.id == id && session.agents.as_ref().is_some_and(|a| a.has_blocked())
            });
            if blocking {
                rows.entry(id).or_insert(found);
            }
        }
        for (id, extra) in self.injected.get() {
            rows.entry(id).or_default().extend(extra);
        }
        rows
    }

    /// Brings the other sessions' agents up to date with the list. Runs in a task, so a build
    /// may call it.
    pub fn refresh(self: &Arc<Self>, controller: &Arc<SessionsController>) {
        let (this, controller) = (Arc::clone(self), Arc::clone(controller));
        spawn_local(async move { this.sync_others(&controller) });
    }

    /// Fetches the agents of each other session whose summary reports a block and differs from
    /// the one last fetched for; at most one fetch per session is out at a time.
    fn sync_others(self: &Arc<Self>, controller: &Arc<SessionsController>) {
        let (Some(attached), Some(sessions)) = (
            controller.agents_of.try_get_untracked(),
            controller.sessions.try_get_untracked(),
        ) else {
            return;
        };
        let wanted: Vec<(String, AgentSummary)> = sessions
            .iter()
            .filter(|session| session.status.is_live() && Some(&session.id) != attached.as_ref())
            .filter_map(|session| {
                let summary = session.agents.clone().filter(AgentSummary::has_blocked)?;
                Some((session.id.clone(), summary))
            })
            .collect();
        lock(&self.fetched).retain(|id, _| wanted.iter().any(|(wanted, _)| wanted == id));
        for (id, summary) in wanted {
            if lock(&self.fetched).get(&id) == Some(&summary)
                || !lock(&self.in_flight).insert(id.clone())
            {
                continue;
            }
            FETCHES.fetch_add(1, Ordering::SeqCst);
            let (this, controller) = (Arc::clone(self), Arc::clone(controller));
            spawn_local(async move {
                let rows = controller.list_agents_of(&id).await;
                lock(&this.in_flight).remove(&id);
                if let Some(rows) = rows {
                    lock(&this.fetched).insert(id.clone(), summary);
                    this.others.update(|map| {
                        map.insert(id, rows);
                    });
                    this.sync_others(&controller);
                }
            });
        }
    }

    /// Reads the last lines of a [`PanePreview::Unread`] pane, once per change of the agent; a
    /// surface asks only for the agents it shows.
    pub fn load_preview(self: &Arc<Self>, agent: &WaitingAgent) {
        let seq = agent.change_seq;
        let marker = format!("{}@{seq}", agent.key);
        if agent.preview != PanePreview::Unread || !lock(&self.reading).insert(marker.clone()) {
            return;
        }
        let (this, key, request) = (Arc::clone(self), agent.key.clone(), agent.peek_request());
        spawn_local(async move {
            let answer = this
                .terminal
                .pane_text_in(request.session, request.pane, false, PANE_LINES)
                .await;
            let lines = answer.map(|read| read.lines).unwrap_or_default();
            lock(&this.reading).remove(&marker);
            this.lines.update(|map| {
                map.insert(key, (seq, lines));
            });
        });
    }

    /// Sends one of the replies the agent offers; any other is dropped.
    pub fn reply(self: &Arc<Self>, agent: &WaitingAgent, reply: QuickReply) {
        if !agent.replies.contains(&reply) {
            return;
        }
        let (this, request, backend) = (Arc::clone(self), agent.peek_request(), agent.backend);
        spawn_local(async move {
            this.send(request, Some(backend), reply).await;
        });
    }

    /// Writes `reply` to the pane; a refusal takes the replies away for that backend everywhere
    /// and says why once. True when the write was taken.
    pub async fn send(
        &self,
        request: PeekRequest,
        backend: Option<SessionBackend>,
        reply: QuickReply,
    ) -> bool {
        let sent = self
            .terminal
            .write_to_pane(request.session, request.pane, false, reply.bytes.to_vec())
            .await
            .is_ok();
        if !sent && let Some(backend) = backend {
            self.note_refused(backend);
        }
        sent
    }

    /// The backends that refused a write. Tracked.
    pub fn refused(&self) -> Vec<SessionBackend> {
        self.refused.get()
    }

    fn note_refused(&self, backend: SessionBackend) {
        let news = self
            .refused
            .try_with_untracked(|refused| !refused.contains(&backend));
        if news != Some(true) {
            return;
        }
        self.refused.update(|refused| refused.push(backend));
        app_toasts().show(format!(
            "{} takes no quick replies; open the pane to answer",
            backend.label()
        ));
    }
}
