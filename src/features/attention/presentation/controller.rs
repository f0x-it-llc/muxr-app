//! Which agents wait for the user, over every session of the connected server: the polled
//! session's rows plus one fetch per other session whose list summary reports a block.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use frust::{Get, GetUntracked, RwSignal, Update, spawn_local};

use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::{CAP_PANE_TEXT, ServerInfo};
use crate::features::attention::di::reply_failure_window_ms;
use crate::features::attention::domain::entities::{
    PanePreview, PeekRequest, QuickReply, WaitingAgent, WaitingElsewhere, blocked_agents,
    quick_replies, waiting_elsewhere,
};
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::servers::di::{LastSeenHandle, ServersSwitcherController};
use crate::features::sessions::di::{SessionsController, ShellSessions};
use crate::features::sessions::domain::entities::{Session, SessionAgent, SessionBackend};
use crate::features::terminal::di::{FOCUS_MOVED_TOAST, SharedTerminalRepository};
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

/// A session's own rows, else those fetched for it while its summary still reports a block.
fn merge_rows(
    sessions: &[Session],
    own: Option<(String, Vec<SessionAgent>)>,
    others: Rows,
    injected: Rows,
) -> Rows {
    let mut rows: Rows = own.into_iter().collect();
    for (id, found) in others {
        let blocking = sessions.iter().any(|session| {
            session.id == id && session.agents.as_ref().is_some_and(|a| a.has_blocked())
        });
        if blocking {
            rows.entry(id).or_insert(found);
        }
    }
    for (id, extra) in injected {
        rows.entry(id).or_default().extend(extra);
    }
    rows
}

pub struct AttentionController {
    terminal: SharedTerminalRepository,
    servers: Option<(LastSeenHandle, Arc<ServersSwitcherController>)>,
    /// The list last asked about, re-read before a reply is written.
    list: Mutex<Weak<SessionsController>>,
    others: RwSignal<Rows>,
    injected: RwSignal<Rows>,
    /// By agent key, with the change the pane was read at.
    lines: RwSignal<HashMap<String, (u64, Vec<String>)>>,
    /// Panes whose last write failed, with the failure that hides their replies for a while.
    failed: RwSignal<HashMap<PeekRequest, u64>>,
    failures: AtomicU64,
    fetched: Mutex<HashMap<String, AgentSummary>>,
    in_flight: Mutex<HashSet<String>>,
    reading: Mutex<HashSet<String>>,
}

impl AttentionController {
    /// Call under the owner that should keep the signals alive.
    pub fn new(
        terminal: SharedTerminalRepository,
        servers: Option<(LastSeenHandle, Arc<ServersSwitcherController>)>,
    ) -> AttentionController {
        AttentionController {
            terminal,
            servers,
            list: Mutex::new(Weak::new()),
            others: RwSignal::new(HashMap::new()),
            injected: RwSignal::new(HashMap::new()),
            lines: RwSignal::new(HashMap::new()),
            failed: RwSignal::new(HashMap::new()),
            failures: AtomicU64::new(0),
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
        let controller = &sessions.controller;
        self.note_list(controller);
        let Some(info) = reachable(sessions) else {
            return Vec::new();
        };
        let pane_text = info.supports(CAP_PANE_TEXT);
        let (lines, failed) = (self.lines.get(), self.failed.get());
        let mut found = blocked_agents(&controller.sessions.get(), &self.rows(controller));
        for agent in &mut found {
            agent.replies = quick_replies(
                AgentStatus::Blocked,
                Some(agent.backend),
                !info.is_read_only && !failed.contains_key(&agent.peek_request()),
                &[],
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
        let own = controller.agents_of.get();
        merge_rows(
            &controller.sessions.get(),
            own.map(|of| (of, controller.agents.get())),
            self.others.get(),
            self.injected.get(),
        )
    }

    fn note_list(&self, controller: &Arc<SessionsController>) {
        *lock(&self.list) = Arc::downgrade(controller);
    }

    /// Whether the list, as it stands now, still has a blocked agent in that pane.
    fn still_blocked(&self, request: &PeekRequest) -> bool {
        let current = || {
            let controller = lock(&self.list).upgrade()?;
            let sessions = controller.sessions.try_get_untracked()?;
            let own = controller.agents_of.try_get_untracked()?;
            let rows = merge_rows(
                &sessions,
                own.zip(controller.agents.try_get_untracked()),
                self.others.try_get_untracked()?,
                self.injected.try_get_untracked()?,
            );
            Some(blocked_agents(&sessions, &rows))
        };
        current().is_some_and(|found| found.iter().any(|agent| agent.peek_request() == *request))
    }

    /// How many agents wait on the connected server. Tracked.
    pub fn count(&self, sessions: &ShellSessions) -> usize {
        self.waiting(sessions).len()
    }

    /// How many agents work on the connected server, by its session summaries. Tracked.
    pub fn working_count(&self, sessions: &ShellSessions) -> u32 {
        summed(sessions, |agents| agents.working)
    }

    /// How many agents are done on the connected server, by its session summaries. Tracked.
    pub fn done_count(&self, sessions: &ShellSessions) -> u32 {
        summed(sessions, |agents| agents.done)
    }

    /// The other saved servers that had agents waiting when last seen, in strip order; dials none.
    /// Tracked on the servers' faces.
    pub fn elsewhere(&self) -> Vec<WaitingElsewhere> {
        let Some((last_seen, servers)) = &self.servers else {
            return Vec::new();
        };
        waiting_elsewhere(
            &servers.strip_faces(),
            &last_seen.snapshot(),
            epoch_millis(),
        )
    }

    /// Brings the other sessions' agents up to date with the list. Runs in a task, so a build
    /// may call it.
    pub fn refresh(self: &Arc<Self>, controller: &Arc<SessionsController>) {
        self.note_list(controller);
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
        if !agent.replies.contains(&reply) && !agent.answers().contains(&reply) {
            return;
        }
        let (this, request, backend) = (Arc::clone(self), agent.peek_request(), agent.backend);
        spawn_local(async move {
            this.send(request, Some(backend), reply).await;
        });
    }

    /// Writes `reply` to the pane while its agent still waits; a failed write hides that pane's
    /// replies for a while and says why once. True when the write was taken.
    pub async fn send(
        self: &Arc<Self>,
        request: PeekRequest,
        backend: Option<SessionBackend>,
        reply: QuickReply,
    ) -> bool {
        if !self.still_blocked(&request) {
            app_toasts().show(FOCUS_MOVED_TOAST);
            return false;
        }
        let (session, bytes) = (request.session.clone(), reply.bytes.to_vec());
        let sent = self
            .terminal
            .write_to_pane(session, request.pane, false, bytes)
            .await
            .is_ok();
        if !sent {
            self.note_failed(request, backend);
        }
        sent
    }

    /// Whether that pane's replies are hidden after a failed write. Tracked.
    pub fn reply_failed(&self, request: &PeekRequest) -> bool {
        self.failed.get().contains_key(request)
    }

    fn note_failed(self: &Arc<Self>, request: PeekRequest, backend: Option<SessionBackend>) {
        let generation = self.failures.fetch_add(1, Ordering::SeqCst);
        let news = self
            .failed
            .try_update(|failed| failed.insert(request.clone(), generation).is_none());
        if news == Some(true)
            && let Some(backend) = backend
        {
            app_toasts().show(format!(
                "{} takes no quick replies; open the pane to answer",
                backend.label()
            ));
        }
        let (this, window) = (Arc::clone(self), reply_failure_window_ms());
        spawn_local(async move {
            clean_signals::time::sleep(Duration::from_millis(window)).await;
            let current = this.failed.try_get_untracked();
            if current.is_some_and(|failed| failed.get(&request) == Some(&generation)) {
                this.failed.update(|failed| {
                    failed.remove(&request);
                });
            }
        });
    }
}

/// The connected server; `None` while it is out of reach. Tracked.
fn reachable(sessions: &ShellSessions) -> Option<ServerInfo> {
    let connection = &sessions.connection;
    let (info, connected) = (connection.server_info.get(), connection.connected.get());
    info.filter(|_| connected && !sessions.controller.is_offline())
}

fn summed(sessions: &ShellSessions, pick: impl Fn(&AgentSummary) -> u32) -> u32 {
    if reachable(sessions).is_none() {
        return 0;
    }
    let listed = sessions.controller.sessions.get();
    listed
        .iter()
        .filter(|session| session.status.is_live())
        .filter_map(|session| session.agents.as_ref())
        .map(pick)
        .sum()
}
