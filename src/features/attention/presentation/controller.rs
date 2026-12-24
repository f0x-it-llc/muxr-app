//! Which agents wait for the user, over every session of the connected server: the polled
//! session's rows plus, on each list update, one fetch per other session whose summary reports a
//! block.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use frust::{Get, GetUntracked, RwSignal, Set, Update, WithUntracked, spawn_local};

use crate::agents::{AgentStatus, AgentSummary};
use crate::connection::{CAP_PANE_TEXT, ConnectionController, ServerInfo};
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
type Pane = (String, u32);

fn pane_of(request: &PeekRequest) -> Pane {
    (request.session.clone(), request.pane)
}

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

/// The server the caches belong to, and how many servers they have belonged to.
#[derive(Default)]
struct Scope {
    endpoint: Option<String>,
    serial: u64,
}

fn reset<T: Default + PartialEq + Send + Sync + 'static>(signal: &RwSignal<T>) {
    if signal.try_with_untracked(|held| *held != T::default()) == Some(true) {
        signal.set(T::default());
    }
}

pub struct AttentionController {
    connection: Option<Arc<ConnectionController>>,
    scope: Mutex<Scope>,
    terminal: SharedTerminalRepository,
    servers: Option<(LastSeenHandle, Arc<ServersSwitcherController>)>,
    /// The list last asked about; a reply asks the server through it.
    list: Mutex<Weak<SessionsController>>,
    others: RwSignal<Rows>,
    injected: RwSignal<Rows>,
    /// By agent key, with the change the pane was read at.
    lines: RwSignal<HashMap<String, (u64, Vec<String>)>>,
    /// Panes whose last write failed, with the failure that hides their replies for a while.
    failed: RwSignal<HashMap<Pane, u64>>,
    /// Blocks a reply was written for.
    taken: RwSignal<HashSet<PeekRequest>>,
    turns: Mutex<HashMap<Pane, Weak<tokio::sync::Mutex<()>>>>,
    failures: AtomicU64,
    /// The list stamp each other session was last fetched at.
    fetched: Mutex<HashMap<String, u64>>,
    in_flight: Mutex<HashSet<String>>,
    reading: Mutex<HashSet<String>>,
}

impl AttentionController {
    /// Call under the owner that should keep the signals alive.
    pub fn new(
        connection: Option<Arc<ConnectionController>>,
        terminal: SharedTerminalRepository,
        servers: Option<(LastSeenHandle, Arc<ServersSwitcherController>)>,
    ) -> AttentionController {
        AttentionController {
            connection,
            scope: Mutex::new(Scope::default()),
            terminal,
            servers,
            list: Mutex::new(Weak::new()),
            others: RwSignal::new(HashMap::new()),
            injected: RwSignal::new(HashMap::new()),
            lines: RwSignal::new(HashMap::new()),
            failed: RwSignal::new(HashMap::new()),
            taken: RwSignal::new(HashSet::new()),
            turns: Mutex::new(HashMap::new()),
            failures: AtomicU64::new(0),
            fetched: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashSet::new()),
            reading: Mutex::new(HashSet::new()),
        }
    }

    /// The serial of the connected server, dropping what is cached of any other: a session id
    /// says nothing about which server it came from. An answer that outlives its serial is
    /// dropped too. Without a connection the caches stay, for a redial of the same server.
    fn scope(&self) -> u64 {
        let connection = self.connection.as_ref();
        let info = connection.and_then(|c| c.server_info.try_get_untracked().flatten());
        let serial = {
            let mut scope = lock(&self.scope);
            let Some(info) = info.filter(|i| scope.endpoint.as_ref() != Some(&i.endpoint)) else {
                return scope.serial;
            };
            scope.endpoint = Some(info.endpoint);
            scope.serial += 1;
            scope.serial
        };
        lock(&self.fetched).clear();
        lock(&self.in_flight).clear();
        lock(&self.reading).clear();
        lock(&self.turns).clear();
        reset(&self.others);
        reset(&self.lines);
        reset(&self.failed);
        reset(&self.taken);
        serial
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
        self.scope();
        let pane_text = info.supports(CAP_PANE_TEXT);
        let (lines, failed, taken) = (self.lines.get(), self.failed.get(), self.taken.get());
        let mut found = blocked_agents(&controller.sessions.get(), &self.rows(controller));
        for agent in &mut found {
            let request = agent.peek_request();
            agent.replies = quick_replies(
                AgentStatus::Blocked,
                Some(agent.backend),
                !info.is_read_only
                    && !failed.contains_key(&pane_of(&request))
                    && !taken.contains(&request),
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

    /// [`Self::rows`] outside a build; `None` once either owner is gone.
    fn rows_untracked(&self, controller: &SessionsController) -> Option<Rows> {
        let own = controller.agents_of.try_get_untracked()?;
        Some(merge_rows(
            &controller.sessions.try_get_untracked()?,
            own.zip(controller.agents.try_get_untracked()),
            self.others.try_get_untracked()?,
            self.injected.try_get_untracked()?,
        ))
    }

    /// Asks the server whether the block `request` was offered for still stands.
    async fn still_blocked(&self, request: &PeekRequest) -> bool {
        let Some(controller) = lock(&self.list).upgrade() else {
            return false;
        };
        let Some(mut rows) = controller.list_agents_of(&request.session).await else {
            return false;
        };
        let injected = self.injected.try_get_untracked().unwrap_or_default();
        rows.extend(injected.get(&request.session).cloned().unwrap_or_default());
        rows.iter().any(|agent| request.is_block_of(agent))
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

    /// Fetches the agents of each other session whose summary reports a block, once per update of
    /// the list; at most one fetch per session is out at a time.
    fn sync_others(self: &Arc<Self>, controller: &Arc<SessionsController>) {
        let scope = self.scope();
        let (Some(attached), Some(sessions)) = (
            controller.agents_of.try_get_untracked(),
            controller.sessions.try_get_untracked(),
        ) else {
            return;
        };
        let blocking: HashSet<String> = sessions
            .into_iter()
            .filter(|session| session.status.is_live())
            .filter(|session| session.agents.as_ref().is_some_and(|a| a.has_blocked()))
            .map(|session| session.id)
            .collect();
        self.forget_gone(controller, &blocking);
        let stamp = controller.list_stamp();
        for id in blocking {
            if Some(&id) == attached.as_ref()
                || lock(&self.fetched).get(&id) == Some(&stamp)
                || !lock(&self.in_flight).insert(id.clone())
            {
                continue;
            }
            lock(&self.fetched).insert(id.clone(), stamp);
            FETCHES.fetch_add(1, Ordering::SeqCst);
            let (this, controller) = (Arc::clone(self), Arc::clone(controller));
            spawn_local(async move {
                let rows = controller.list_agents_of(&id).await;
                if this.scope() != scope {
                    return;
                }
                lock(&this.in_flight).remove(&id);
                if let Some(rows) = rows {
                    this.keep_rows(id, rows);
                }
                this.sync_others(&controller);
            });
        }
    }

    fn keep_rows(&self, id: String, rows: Vec<SessionAgent>) {
        let news = self
            .others
            .try_with_untracked(|map| map.get(&id) != Some(&rows));
        if news == Some(true) {
            self.others.update(|map| {
                map.insert(id, rows);
            });
        }
    }

    /// Drops what is held for sessions that no longer block and for blocks that left the list; a
    /// session whose rows are not known yet, or are older than the reply, keeps its taken replies.
    fn forget_gone(&self, controller: &SessionsController, blocking: &HashSet<String>) {
        lock(&self.fetched).retain(|id, _| blocking.contains(id));
        let calm = |map: &Rows| map.keys().any(|id| !blocking.contains(id));
        if self.others.try_with_untracked(calm) == Some(true) {
            self.others
                .update(|map| map.retain(|id, _| blocking.contains(id)));
        }
        let Some(rows) = self.rows_untracked(controller) else {
            return;
        };
        let listed = |request: &PeekRequest| match rows.get(&request.session) {
            Some(rows) => rows.iter().any(|agent| request.is_or_precedes(agent)),
            None => blocking.contains(&request.session),
        };
        let stale = |taken: &HashSet<PeekRequest>| !taken.iter().all(listed);
        if self.taken.try_with_untracked(stale) == Some(true) {
            self.taken.update(|taken| taken.retain(listed));
        }
    }

    /// Reads the last lines of a [`PanePreview::Unread`] pane, once per change of the agent; a
    /// surface asks only for the agents it shows.
    pub fn load_preview(self: &Arc<Self>, agent: &WaitingAgent) {
        let scope = self.scope();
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
            if this.scope() != scope {
                return;
            }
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
        let scope = self.scope();
        spawn_local(async move {
            this.send_in(scope, request, Some(backend), reply).await;
        });
    }

    /// Writes `reply` to the pane if the server still reports the block it was offered for, at
    /// most once per block; a failed write hides that pane's replies for a while and says why
    /// once. True when the write was taken.
    pub async fn send(
        self: &Arc<Self>,
        request: PeekRequest,
        backend: Option<SessionBackend>,
        reply: QuickReply,
    ) -> bool {
        self.send_in(self.scope(), request, backend, reply).await
    }

    /// [`Self::send`] for a block of the server `scope` names; nothing is written to another.
    async fn send_in(
        self: &Arc<Self>,
        scope: u64,
        request: PeekRequest,
        backend: Option<SessionBackend>,
        reply: QuickReply,
    ) -> bool {
        let turn = self.turn(pane_of(&request));
        let _mine = turn.lock().await;
        let taken = |taken: &HashSet<PeekRequest>| taken.contains(&request);
        if self.scope() != scope || self.taken.try_with_untracked(taken) != Some(false) {
            return false;
        }
        let blocked = self.still_blocked(&request).await;
        if self.scope() != scope {
            return false;
        }
        if !blocked {
            app_toasts().show(FOCUS_MOVED_TOAST);
            return false;
        }
        let (session, bytes) = (request.session.clone(), reply.bytes.to_vec());
        let sent = self
            .terminal
            .write_to_pane(session, request.pane, false, bytes)
            .await
            .is_ok();
        if self.scope() != scope {
            return sent;
        }
        if sent {
            self.taken.try_update(|taken| taken.insert(request));
        } else {
            self.note_failed(pane_of(&request), backend);
        }
        sent
    }

    /// Replies to one pane go one after the other: the second sees what became of the first.
    fn turn(&self, pane: Pane) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = lock(&self.turns);
        turns.retain(|_, turn| turn.strong_count() > 0);
        turns.get(&pane).and_then(Weak::upgrade).unwrap_or_else(|| {
            let turn = Arc::default();
            turns.insert(pane, Arc::downgrade(&turn));
            turn
        })
    }

    /// Whether that very block was already answered. Tracked.
    pub fn reply_taken(&self, request: &PeekRequest) -> bool {
        self.scope();
        self.taken.get().contains(request)
    }

    /// Whether that pane's replies are hidden after a failed write. Tracked.
    pub fn reply_failed(&self, request: &PeekRequest) -> bool {
        self.scope();
        self.failed.get().contains_key(&pane_of(request))
    }

    fn note_failed(self: &Arc<Self>, pane: Pane, backend: Option<SessionBackend>) {
        let generation = self.failures.fetch_add(1, Ordering::SeqCst);
        let news = self
            .failed
            .try_update(|failed| failed.insert(pane.clone(), generation).is_none());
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
            if current.is_some_and(|failed| failed.get(&pane) == Some(&generation)) {
                this.failed.update(|failed| {
                    failed.remove(&pane);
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
