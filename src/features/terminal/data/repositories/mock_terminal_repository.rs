//! In-memory [`TerminalRepository`] for headless suites and the desktop preview. Creates are only
//! recorded; selection, focus and the pane verbs move the store. The `*_for_tests` seams are
//! process-global, so only a serialized suite may use them.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;

use crate::agents::PREVIEW_AGENT_MARKS;
use crate::failure::AppFailure;
use crate::features::terminal::domain::entities::{
    AgentEntry, AgentEventEntry, AgentMark, PaneEntry, PaneText, Space, SplitDirection, TabEntry,
    TermLine,
};
use crate::features::terminal::domain::repositories::{
    AgentSink, Created, TerminalRepository, WatchEnd, WatchHandle,
};

const MOCK_LATENCY: Duration = Duration::from_millis(20);

static TEST_TABS: Mutex<Vec<TabEntry>> = Mutex::new(Vec::new());

pub fn add_test_tab(key: &str) {
    let mut tabs = lock_test_tabs();
    // Past the selected space's seeded tabs, so an appended index or id collides with nothing.
    let index = seed_tabs_forgekit().len() as u32 + tabs.len() as u32 + 1;
    tabs.push(test_tab(index, key));
}

pub const TEST_FLOATING_PANE_ID: u32 = 99;
pub const TEST_FLOATING_PANE_TITLE: &str = "ed@devbox float";

static TEST_FLOATING_OVERLAY: Mutex<Option<bool>> = Mutex::new(None);

pub fn seed_test_floating_overlay(visible: Option<bool>) {
    *TEST_FLOATING_OVERLAY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = visible;
}

static TEST_UNION_FULLSCREEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// zellij's union shape: every client-active pane carries the flag while the tab is fullscreen.
pub fn seed_test_union_fullscreen(pane_ids: &[u32]) {
    *TEST_UNION_FULLSCREEN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = pane_ids.to_vec();
}

static TEST_UNION_FOCUS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// A relay that does not know this client's focus passes every layer's and client's focus through.
pub fn seed_test_union_focus(pane_ids: &[u32]) {
    *TEST_UNION_FOCUS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = pane_ids.to_vec();
}

static HOLD_PRE_TOGGLE_TABS: AtomicBool = AtomicBool::new(false);
static PRE_TOGGLE_TABS: Mutex<Option<Vec<TabEntry>>> = Mutex::new(None);

/// While held, every `list_tabs` answers the layout as it stood before the latest fullscreen toggle.
pub fn hold_pre_toggle_tab_lists_for_tests(held: bool) {
    HOLD_PRE_TOGGLE_TABS.store(held, Ordering::SeqCst);
    if !held {
        *lock_pre_toggle_tabs() = None;
    }
}

fn lock_pre_toggle_tabs() -> std::sync::MutexGuard<'static, Option<Vec<TabEntry>>> {
    PRE_TOGGLE_TABS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn clear_test_tabs() {
    lock_test_tabs().clear();
    seed_test_floating_overlay(None);
    seed_test_union_fullscreen(&[]);
    seed_test_union_focus(&[]);
    hold_pre_toggle_tab_lists_for_tests(false);
}

fn lock_test_tabs() -> std::sync::MutexGuard<'static, Vec<TabEntry>> {
    TEST_TABS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn test_tab(index: u32, key: &str) -> TabEntry {
    TabEntry {
        index,
        tab_id: u64::from(index),
        key: key.to_string(),
        label: key.to_string(),
        pane_title: format!("ed@{key}: ~"),
        pane_name: format!("ed@{key}"),
        pane_path: "/home/ed".to_string(),
        panes: seed_panes(index, &format!("ed@{key}"), "/home/ed"),
        active: false,
        has_bell: false,
        floating_panes_visible: false,
        fullscreen_active: false,
    }
}

/// `None` answers [`default_agents_for_preview`]; [`clear_test_agents`] stores an empty `Some`.
static TEST_AGENTS: Mutex<Option<Vec<AgentEntry>>> = Mutex::new(None);

static FAIL_NEXT_LIST_AGENTS: AtomicBool = AtomicBool::new(false);

static DELAY_NEXT_LIST_AGENTS_MS: AtomicU64 = AtomicU64::new(0);

pub fn fail_next_list_agents_for_tests() {
    FAIL_NEXT_LIST_AGENTS.store(true, Ordering::SeqCst);
}

/// Its answer is snapshotted before the wait.
pub fn delay_next_list_agents_for_tests(by: Duration) {
    let millis = u64::try_from(by.as_millis()).unwrap_or(u64::MAX);
    DELAY_NEXT_LIST_AGENTS_MS.store(millis, Ordering::SeqCst);
}

pub fn default_agents_for_preview() -> Vec<AgentEntry> {
    let details = [
        (
            "reviewer",
            ("forgekit", "lumen", 2, 20),
            "Waiting for approval to run the migration",
            "~/api",
            4,
        ),
        (
            "planner",
            ("forgekit", "harbor", 3, 30),
            "Finished the refactor plan",
            "~/src",
            3,
        ),
        (
            "scout",
            ("forgekit", "devbox", 4, 40),
            "Reading the build logs",
            "/home/ed",
            2,
        ),
        (
            "notes",
            ("zelli_mobile", "logs", 101, 10),
            "Idle since the last summary",
            "~/logs",
            1,
        ),
    ];
    PREVIEW_AGENT_MARKS
        .iter()
        .zip(details)
        .map(
            |(
                &(status, kind),
                (name, (space, tab_key, tab_id, pane_id), summary, cwd, change_seq),
            )| {
                AgentEntry {
                    pane_id,
                    tab_id,
                    tab_key: tab_key.to_string(),
                    space_id: Some(space.to_string()),
                    space_name: Some(space.to_string()),
                    tab_name: tab_key.to_string(),
                    kind: kind.to_string(),
                    name: Some(name.to_string()),
                    display_kind: None,
                    status,
                    title: Some(format!("{kind} \u{b7} {name}")),
                    summary: Some(summary.to_string()),
                    cwd: Some(cwd.to_string()),
                    focused: false,
                    change_seq,
                    state_since_unix_s: None,
                }
            },
        )
        .collect()
}

pub fn seed_agents(agents: Vec<AgentEntry>) {
    *lock_test_agents() = Some(agents);
}

pub fn clear_test_agents() {
    *lock_test_agents() = Some(Vec::new());
}

fn lock_test_agents() -> std::sync::MutexGuard<'static, Option<Vec<AgentEntry>>> {
    TEST_AGENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn resolved_agents() -> Vec<AgentEntry> {
    lock_test_agents()
        .clone()
        .unwrap_or_else(default_agents_for_preview)
}

struct MockWatch {
    id: u64,
    sink: AgentSink,
    live: Arc<AtomicBool>,
    ended: Arc<AtomicU8>,
}

static NEXT_WATCH_DOWN: AtomicBool = AtomicBool::new(false);

/// A newer subscription replaces this one, dropping the older sink.
static AGENT_WATCH: Mutex<Option<MockWatch>> = Mutex::new(None);

/// A stale handle's stop never clears a newer subscription.
static NEXT_WATCH_ID: AtomicU64 = AtomicU64::new(1);

static AGENT_WATCH_OPENS: AtomicUsize = AtomicUsize::new(0);

static AGENT_WATCH_STOPS: AtomicUsize = AtomicUsize::new(0);

fn lock_agent_watch() -> std::sync::MutexGuard<'static, Option<MockWatch>> {
    AGENT_WATCH
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Delivering counts as the stream being live again; `false` when none is open.
pub fn push_agent_event_for_tests(event: AgentEventEntry) -> bool {
    let watch = lock_agent_watch();
    let Some(watch) = watch.as_ref() else {
        return false;
    };
    watch.live.store(true, Ordering::Release);
    (watch.sink)(event);
    true
}

pub fn drop_agent_stream_for_tests() {
    if let Some(watch) = lock_agent_watch().as_ref() {
        watch.live.store(false, Ordering::Release);
    }
}

pub fn end_agent_stream_for_tests(end: WatchEnd) {
    if let Some(watch) = lock_agent_watch().take() {
        watch.live.store(false, Ordering::Release);
        end.store(&watch.ended);
    }
}

pub fn open_next_agent_watch_down_for_tests() {
    NEXT_WATCH_DOWN.store(true, Ordering::SeqCst);
}

pub fn agent_watch_open_for_tests() -> bool {
    lock_agent_watch().is_some()
}

pub fn agent_watch_opens_for_tests() -> usize {
    AGENT_WATCH_OPENS.load(Ordering::SeqCst)
}

pub fn agent_watch_stops_for_tests() -> usize {
    AGENT_WATCH_STOPS.load(Ordering::SeqCst)
}

fn mark_agents(mut tabs: Vec<TabEntry>) -> Vec<TabEntry> {
    let agents = resolved_agents();
    if agents.is_empty() {
        return tabs;
    }
    for tab in &mut tabs {
        for pane in &mut tab.panes {
            pane.agent = agents
                .iter()
                .find(|a| a.pane_id == pane.id && a.tab_id == tab.tab_id)
                .map(|a| AgentMark {
                    kind: a.kind.clone(),
                    name: a.name.clone(),
                    status: a.status,
                    state_since_unix_s: a.state_since_unix_s,
                });
        }
    }
    tabs
}

/// Keyed by terminal pane id; an unseeded pane reads as blank.
static TEST_PANE_TEXT: Mutex<Option<HashMap<u32, PaneText>>> = Mutex::new(None);

/// What the pane shows in full; `pane_text` cuts it to its `max_lines` the way the server does.
pub fn seed_pane_text_for_tests(pane_id: u32, text: PaneText) {
    lock_test_pane_text()
        .get_or_insert_with(HashMap::new)
        .insert(pane_id, text);
}

pub fn clear_pane_text_for_tests() {
    *lock_test_pane_text() = None;
}

fn lock_test_pane_text() -> std::sync::MutexGuard<'static, Option<HashMap<u32, PaneText>>> {
    TEST_PANE_TEXT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The server's line cap: 0 asks for 40, anything else is clamped to 1..=200.
fn pane_text_cap(max_lines: u32) -> usize {
    match max_lines {
        0 => 40,
        n => n.clamp(1, 200) as usize,
    }
}

static REFUSE_PANE_WRITES: AtomicBool = AtomicBool::new(false);
static PANE_TEXT_IN_CALLS: AtomicUsize = AtomicUsize::new(0);

/// Makes `write_to_pane` answer a refused ack (`ok: false`) until cleared.
pub fn refuse_pane_writes_for_tests(refuse: bool) {
    REFUSE_PANE_WRITES.store(refuse, Ordering::SeqCst);
}

type Holds = Mutex<VecDeque<oneshot::Receiver<()>>>;

static HELD_PANE_WRITES: Holds = Mutex::new(VecDeque::new());
static HELD_PANE_READS: Holds = Mutex::new(VecDeque::new());

fn hold_next(queue: &Holds) -> oneshot::Sender<()> {
    let (release, held) = oneshot::channel();
    let mut queue = queue.lock().unwrap_or_else(|p| p.into_inner());
    queue.push_back(held);
    release
}

async fn wait_out_hold(queue: &Holds) {
    let held = queue.lock().unwrap_or_else(|p| p.into_inner()).pop_front();
    if let Some(held) = held {
        let _ = held.await;
    }
}

/// The next `write_to_pane` is logged, then answers once the sender is used or dropped.
pub fn hold_next_pane_write_for_tests() -> oneshot::Sender<()> {
    hold_next(&HELD_PANE_WRITES)
}

/// The next `pane_text_in` is logged, then answers once the sender is used or dropped.
pub fn hold_next_pane_read_for_tests() -> oneshot::Sender<()> {
    hold_next(&HELD_PANE_READS)
}

/// How many `pane_text_in` reads were made since the last clear.
pub fn pane_text_in_calls_for_tests() -> usize {
    PANE_TEXT_IN_CALLS.load(Ordering::SeqCst)
}

pub fn clear_pane_text_in_calls_for_tests() {
    PANE_TEXT_IN_CALLS.store(0, Ordering::SeqCst);
}

const VERB_LOG_CAP: usize = 64;

/// Capped at [`VERB_LOG_CAP`]; the oldest verb drops first.
static VERB_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn verb_log_for_tests() -> Vec<String> {
    lock_verb_log().clone()
}

pub fn clear_verb_log_for_tests() {
    lock_verb_log().clear();
}

fn lock_verb_log() -> std::sync::MutexGuard<'static, Vec<String>> {
    VERB_LOG
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn log_verb(verb: &str, target: impl std::fmt::Display) {
    let mut log = lock_verb_log();
    if log.len() >= VERB_LOG_CAP {
        log.remove(0);
    }
    log.push(format!("{verb}:{target}"));
}

pub struct MockTerminalRepository {
    spaces: Mutex<Vec<Space>>,
    tabs_by_space: Mutex<HashMap<String, Vec<TabEntry>>>,
}

impl MockTerminalRepository {
    pub fn seeded() -> Self {
        Self {
            spaces: Mutex::new(seed_spaces()),
            tabs_by_space: Mutex::new(seed_tabs_by_space()),
        }
    }

    pub fn select_space(&self, id: &str) {
        for space in self.lock().iter_mut() {
            space.selected = space.id == id;
        }
    }

    pub fn spaces_snapshot(&self) -> Vec<Space> {
        self.lock().clone()
    }

    fn selected_space_id(&self) -> Option<String> {
        self.lock()
            .iter()
            .find(|space| space.selected)
            .map(|space| space.id.clone())
    }

    fn tabs_snapshot(&self) -> Vec<TabEntry> {
        let mut tabs = self
            .selected_space_id()
            .and_then(|id| self.lock_tabs().get(&id).cloned())
            .unwrap_or_default();
        tabs.extend(lock_test_tabs().iter().cloned());
        let overlay = *TEST_FLOATING_OVERLAY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(visible) = overlay
            && let Some(tab) = tabs.iter_mut().find(|tab| tab.key == "devbox")
        {
            tab.floating_panes_visible = visible;
            // Two tiled panes under the overlay, whatever the seed floated.
            for pane in &mut tab.panes {
                pane.floating = false;
            }
            tab.panes.push(PaneEntry {
                agent: None,
                id: TEST_FLOATING_PANE_ID,
                title: TEST_FLOATING_PANE_TITLE.to_string(),
                cwd: String::new(),
                focused: false,
                floating: true,
                exited: false,
                is_plugin: false,
                is_fullscreen: false,
                x: 0,
                y: 0,
                rows: 24,
                cols: 80,
            });
        }
        let union = TEST_UNION_FULLSCREEN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for tab in tabs.iter_mut().filter(|tab| tab.fullscreen_active) {
            for pane in &mut tab.panes {
                pane.is_fullscreen |= union.contains(&pane.id);
            }
        }
        let focus = TEST_UNION_FOCUS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        for pane in tabs.iter_mut().flat_map(|tab| tab.panes.iter_mut()) {
            pane.focused |= focus.contains(&pane.id);
        }
        mark_agents(tabs)
    }

    /// A poisoned lock is recovered, so a panicking test does not cascade into later calls.
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Space>> {
        self.spaces
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn lock_tabs(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<TabEntry>>> {
        self.tabs_by_space
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs `change` on the addressed pane's tab in the selected space; the overlay pane, which
    /// lives only in the snapshot, is acknowledged unchanged.
    fn with_pane_tab(
        &self,
        verb: &str,
        pane_id: u32,
        is_plugin: bool,
        change: impl FnOnce(&mut TabEntry),
    ) -> Result<(), AppFailure> {
        let overlaid = TEST_FLOATING_OVERLAY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some();
        if !(overlaid && pane_id == TEST_FLOATING_PANE_ID && !is_plugin) {
            let unknown = || AppFailure::Internal(format!("{verb}: no pane {pane_id}"));
            let addressed = |pane: &PaneEntry| pane.id == pane_id && pane.is_plugin == is_plugin;
            let space_id = self.selected_space_id().ok_or_else(unknown)?;
            let mut tabs_by_space = self.lock_tabs();
            let tab = tabs_by_space
                .get_mut(&space_id)
                .and_then(|tabs| tabs.iter_mut().find(|tab| tab.panes.iter().any(addressed)))
                .ok_or_else(unknown)?;
            change(tab);
        }
        log_verb(verb, pane_id);
        Ok(())
    }
}

impl Default for MockTerminalRepository {
    fn default() -> Self {
        Self::seeded()
    }
}

fn seed_spaces() -> Vec<Space> {
    [
        ("quill", false),
        ("zelli_mobile", false),
        ("forgekit", true),
    ]
    .into_iter()
    .map(|(name, selected)| Space {
        id: name.to_string(),
        name: name.to_string(),
        selected,
    })
    .collect()
}

/// Pane ids are `<tab index>0`/`<tab index>1`, unique only within their space: `focus_pane`
/// searches the selected space alone.
fn seed_tabs_forgekit() -> Vec<TabEntry> {
    let tab = |index: u32, key: &str, label: &str, title: &str, name: &str, path: &str| TabEntry {
        index,
        tab_id: u64::from(index),
        key: key.to_string(),
        label: label.to_string(),
        pane_title: title.to_string(),
        pane_name: name.to_string(),
        pane_path: path.to_string(),
        panes: seed_panes(index, name, path),
        active: key == "devbox",
        has_bell: false,
        floating_panes_visible: false,
        fullscreen_active: false,
    };
    let mut tabs = vec![
        tab(
            1,
            "btop",
            "btop",
            "ed@workbench: ~",
            "ed@workbench",
            "/home/ed",
        ),
        tab(
            2,
            "lumen",
            "lumen-api",
            "ed@lumen: ~/api",
            "ed@lumen",
            "~/api",
        ),
        tab(
            3,
            "harbor",
            "harbor",
            "ed@harbor: ~/src",
            "ed@harbor",
            "~/src",
        ),
        tab(
            4,
            "devbox",
            "devbox",
            "ed@devbox: ~",
            "ed@devbox",
            "/home/ed",
        ),
    ];
    tabs[2].has_bell = true;
    tabs[0].panes[1].exited = true;
    tabs[3].panes[1].floating = true;
    tabs[3].floating_panes_visible = true;
    tabs
}

fn seed_tabs_zelli_mobile() -> Vec<TabEntry> {
    let tab = |index: u32, key: &str, path: &str, active: bool| TabEntry {
        index,
        tab_id: u64::from(100 + index),
        key: key.to_string(),
        label: key.to_string(),
        pane_title: format!("ed@zelli: {path}"),
        pane_name: "ed@zelli".to_string(),
        pane_path: path.to_string(),
        panes: seed_panes(index, "ed@zelli", path),
        active,
        has_bell: false,
        floating_panes_visible: false,
        fullscreen_active: false,
    };
    vec![
        tab(1, "logs", "~/logs", true),
        tab(2, "worker", "~/worker", false),
    ]
}

fn seed_tabs_by_space() -> HashMap<String, Vec<TabEntry>> {
    HashMap::from([
        ("quill".to_string(), Vec::new()),
        ("zelli_mobile".to_string(), seed_tabs_zelli_mobile()),
        ("forgekit".to_string(), seed_tabs_forgekit()),
    ])
}

/// Disjoint halves of an 80x24 grid, so the content-tap hit test can resolve either pane.
fn seed_panes(index: u32, name: &str, path: &str) -> Vec<PaneEntry> {
    let pane = |id: u32, title: String, focused: bool, x: u32| PaneEntry {
        agent: None,
        id,
        title,
        cwd: path.to_string(),
        focused,
        floating: false,
        exited: false,
        is_plugin: false,
        is_fullscreen: false,
        x,
        y: 0,
        rows: 24,
        cols: 40,
    };
    vec![
        pane(index * 10, name.to_string(), true, 0),
        pane(index * 10 + 1, format!("{name} zsh"), false, 40),
    ]
}

fn seed_lines(key: &str) -> Option<Vec<TermLine>> {
    let lines = match key {
        "btop" => vec![
            TermLine::prompt("ed@workbench:~$ btop"),
            TermLine::output("cpu 12% \u{b7} mem 4.1/16gb \u{b7} net 1.2mb/s"),
            TermLine::comment("# live system monitor, refreshes every 2s"),
            TermLine::caret("ed@workbench:~$ "),
        ],
        "lumen" => vec![
            TermLine::prompt("ed@lumen:~/api$ cargo run --release"),
            TermLine::output("Compiling lumen-api v0.3.2"),
            TermLine::output("Finished release [optimized] in 12.4s"),
            TermLine::caret("ed@lumen:~/api$ "),
        ],
        "harbor" => vec![
            TermLine::prompt("ed@harbor:~/src$ go build ./..."),
            TermLine::output("ok  harbor/cmd/server  0.842s"),
            TermLine::comment("# no errors, 3 packages rebuilt"),
            TermLine::caret("ed@harbor:~/src$ "),
        ],
        "devbox" => vec![
            TermLine::prompt("ed@devbox:~$ systemctl status muxrd"),
            TermLine::output("Active: active (running) since Jul 04 10:31:23"),
            TermLine::comment("# staggered per-line reveal \u{2014} replays on tab switch"),
            TermLine::caret("ed@devbox:~$ "),
        ],
        _ => return None,
    };
    Some(lines)
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl TerminalRepository for MockTerminalRepository {
    async fn list_spaces(&self) -> Result<Vec<Space>, AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        Ok(self.spaces_snapshot())
    }

    async fn list_tabs(&self) -> Result<Vec<TabEntry>, AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        if HOLD_PRE_TOGGLE_TABS.load(Ordering::SeqCst)
            && let Some(tabs) = lock_pre_toggle_tabs().clone()
        {
            return Ok(tabs);
        }
        Ok(self.tabs_snapshot())
    }

    async fn list_tabs_in_space(&self, space_id: &str) -> Result<Vec<TabEntry>, AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        // Never touches selection or appends the test seam's tabs.
        if !self.lock().iter().any(|space| space.id == space_id) {
            return Err(AppFailure::Internal(format!(
                "list_tabs_in_space: no space {space_id}"
            )));
        }
        Ok(mark_agents(
            self.lock_tabs().get(space_id).cloned().unwrap_or_default(),
        ))
    }

    async fn list_agents(&self) -> Result<Vec<AgentEntry>, AppFailure> {
        let answer = resolved_agents();
        let delay = DELAY_NEXT_LIST_AGENTS_MS.swap(0, Ordering::SeqCst);
        clean_signals::time::sleep(MOCK_LATENCY + Duration::from_millis(delay)).await;
        if FAIL_NEXT_LIST_AGENTS.swap(false, Ordering::SeqCst) {
            return Err(AppFailure::Internal("list_agents: seeded failure".into()));
        }
        Ok(answer)
    }

    fn watch_agents(&self, sink: AgentSink) -> Result<WatchHandle, AppFailure> {
        let id = NEXT_WATCH_ID.fetch_add(1, Ordering::SeqCst);
        let down = NEXT_WATCH_DOWN.swap(false, Ordering::SeqCst);
        let live = Arc::new(AtomicBool::new(!down));
        let ended = Arc::new(AtomicU8::new(0));
        if !down {
            // The wire's first message is always the whole inventory.
            sink(AgentEventEntry::Snapshot(resolved_agents()));
        }
        *lock_agent_watch() = Some(MockWatch {
            id,
            sink,
            live: Arc::clone(&live),
            ended: Arc::clone(&ended),
        });
        AGENT_WATCH_OPENS.fetch_add(1, Ordering::SeqCst);
        Ok(WatchHandle::new(live, ended, move || {
            AGENT_WATCH_STOPS.fetch_add(1, Ordering::SeqCst);
            let mut watch = lock_agent_watch();
            if watch.as_ref().is_some_and(|watch| watch.id == id) {
                *watch = None;
            }
        }))
    }

    async fn tab_lines(&self, key: String) -> Result<Vec<TermLine>, AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        seed_lines(&key).ok_or_else(|| AppFailure::Internal(format!("tab_lines: no tab {key}")))
    }

    async fn switch_space(&self, space_id: String) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        if !self.lock().iter().any(|space| space.id == space_id) {
            return Err(AppFailure::Internal(format!(
                "switch_space: no space {space_id}"
            )));
        }
        self.select_space(&space_id);
        log_verb("switch_space", &space_id);
        Ok(())
    }

    async fn go_to_tab(&self, tab_id: u64) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        // An unknown id is a bug: the sheet only addresses a tab it just drew.
        if !self.tabs_snapshot().iter().any(|tab| tab.tab_id == tab_id) {
            return Err(AppFailure::Internal(format!("go_to_tab: no tab {tab_id}")));
        }
        log_verb("go_to_tab", tab_id);
        Ok(())
    }

    async fn detach_session(&self, id: String) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        if id.trim().is_empty() {
            return Err(AppFailure::Internal(
                "detach_session called with a blank id".to_string(),
            ));
        }
        Ok(())
    }

    async fn focus_pane(&self, pane_id: u32, is_plugin: bool) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        // The overlay pane lives only in the snapshot: record the verb, change nothing.
        let overlaid = TEST_FLOATING_OVERLAY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some();
        if overlaid && pane_id == TEST_FLOATING_PANE_ID && !is_plugin {
            log_verb("focus_pane", pane_id);
            return Ok(());
        }
        // Scoped to the selected space, like every write this store performs.
        let addressed = |pane: &PaneEntry| pane.id == pane_id && pane.is_plugin == is_plugin;
        let Some(space_id) = self.selected_space_id() else {
            return Err(AppFailure::Internal(format!(
                "focus_pane: no pane {pane_id}"
            )));
        };
        let mut tabs_by_space = self.lock_tabs();
        let Some(tabs) = tabs_by_space.get_mut(&space_id) else {
            return Err(AppFailure::Internal(format!(
                "focus_pane: no pane {pane_id}"
            )));
        };
        let Some(tab) = tabs.iter_mut().find(|tab| tab.panes.iter().any(addressed)) else {
            return Err(AppFailure::Internal(format!(
                "focus_pane: no pane {pane_id}"
            )));
        };
        for pane in &mut tab.panes {
            let focused = addressed(pane);
            pane.focused = focused;
        }
        log_verb("focus_pane", pane_id);
        Ok(())
    }

    async fn toggle_pane_fullscreen(
        &self,
        pane_id: u32,
        is_plugin: bool,
    ) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        let unknown = || AppFailure::Internal(format!("toggle_pane_fullscreen: no pane {pane_id}"));
        let addressed = |pane: &PaneEntry| pane.id == pane_id && pane.is_plugin == is_plugin;
        if HOLD_PRE_TOGGLE_TABS.load(Ordering::SeqCst) {
            *lock_pre_toggle_tabs() = Some(self.tabs_snapshot());
        }
        let space_id = self.selected_space_id().ok_or_else(unknown)?;
        let mut tabs_by_space = self.lock_tabs();
        let tabs = tabs_by_space.get_mut(&space_id).ok_or_else(unknown)?;
        let tab = tabs
            .iter_mut()
            .find(|tab| tab.panes.iter().any(addressed))
            .ok_or_else(unknown)?;
        // zellij fullscreen is per tab: entering it clears every sibling's flag.
        for pane in &mut tab.panes {
            pane.is_fullscreen = addressed(pane) && !pane.is_fullscreen;
        }
        tab.fullscreen_active = tab.panes.iter().any(|pane| pane.is_fullscreen);
        log_verb("toggle_pane_fullscreen", format!("{pane_id}:{is_plugin}"));
        Ok(())
    }

    /// Only the verb is recorded: no pane is added, like every create this store answers.
    async fn split_pane(&self, direction: SplitDirection) -> Result<Created, AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        log_verb("split_pane", direction.label());
        Ok(Created::Followed(String::new()))
    }

    /// zellij hands focus to a remaining pane; the first one stands in for it here.
    async fn close_pane(&self, pane_id: u32, is_plugin: bool) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        self.with_pane_tab("close_pane", pane_id, is_plugin, |tab| {
            let closed = |pane: &PaneEntry| pane.id == pane_id && pane.is_plugin == is_plugin;
            let was_focused = tab.panes.iter().any(|pane| closed(pane) && pane.focused);
            tab.panes.retain(|pane| !closed(pane));
            if was_focused && let Some(first) = tab.panes.first_mut() {
                first.focused = true;
            }
        })
    }

    async fn toggle_pane_floating(&self, pane_id: u32, is_plugin: bool) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        self.with_pane_tab("toggle_pane_floating", pane_id, is_plugin, |tab| {
            for pane in &mut tab.panes {
                if pane.id == pane_id && pane.is_plugin == is_plugin {
                    pane.floating = !pane.floating;
                    tab.floating_panes_visible |= pane.floating;
                }
            }
        })
    }

    async fn pane_text(
        &self,
        pane_id: u32,
        is_plugin: bool,
        max_lines: u32,
    ) -> Result<PaneText, AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        if is_plugin {
            return Err(AppFailure::Network(
                "unsupported: a plugin pane has no text".to_string(),
            ));
        }
        Ok(seeded_pane_text(pane_id, max_lines))
    }

    async fn write_to_pane(
        &self,
        session: String,
        pane_id: u32,
        is_plugin: bool,
        data: Vec<u8>,
    ) -> Result<(), AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        let bytes: String = data.iter().map(|byte| format!("{byte:02x}")).collect();
        log_verb(
            "write_to_pane",
            format!("{session}:{pane_id}:{is_plugin}:{bytes}"),
        );
        wait_out_hold(&HELD_PANE_WRITES).await;
        if REFUSE_PANE_WRITES.load(Ordering::SeqCst) {
            return Err(AppFailure::Network(
                "unsupported: this backend takes no writes".to_string(),
            ));
        }
        Ok(())
    }

    async fn pane_text_in(
        &self,
        session: String,
        pane_id: u32,
        is_plugin: bool,
        max_lines: u32,
    ) -> Result<PaneText, AppFailure> {
        clean_signals::time::sleep(MOCK_LATENCY).await;
        PANE_TEXT_IN_CALLS.fetch_add(1, Ordering::SeqCst);
        log_verb("pane_text_in", format!("{session}:{pane_id}:{is_plugin}"));
        wait_out_hold(&HELD_PANE_READS).await;
        if is_plugin {
            return Err(AppFailure::Network(
                "unsupported: a plugin pane has no text".to_string(),
            ));
        }
        Ok(seeded_pane_text(pane_id, max_lines))
    }
}

fn seeded_pane_text(pane_id: u32, max_lines: u32) -> PaneText {
    let mut text = lock_test_pane_text()
        .as_ref()
        .and_then(|seeded| seeded.get(&pane_id).cloned())
        .unwrap_or_default();
    let cap = pane_text_cap(max_lines);
    if text.lines.len() > cap {
        text.lines.drain(..text.lines.len() - cap);
        text.truncated = true;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::terminal::domain::entities::{AgentStatus, TermLineKind};

    fn block_on<T>(fut: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("a current-thread runtime")
            .block_on(fut)
    }

    #[test]
    fn seeded_agents_round_trip_and_mark_their_pane() {
        let repo = MockTerminalRepository::seeded();
        clear_test_agents();
        assert!(block_on(repo.list_agents()).expect("ok").is_empty());

        let tab = block_on(repo.list_tabs()).expect("tabs").remove(0);
        let agent = AgentEntry {
            pane_id: tab.panes[0].id,
            tab_id: tab.tab_id,
            tab_key: tab.key.clone(),
            space_id: None,
            space_name: None,
            tab_name: tab.label.clone(),
            kind: "claude".to_string(),
            name: None,
            display_kind: None,
            status: AgentStatus::Working,
            title: None,
            summary: None,
            cwd: None,
            focused: true,
            change_seq: 1,
            state_since_unix_s: None,
        };
        seed_agents(vec![agent.clone()]);
        assert_eq!(block_on(repo.list_agents()).expect("ok"), vec![agent]);
        let marked = block_on(repo.list_tabs()).expect("tabs").remove(0);
        let mark = marked.panes[0].agent.as_ref().expect("marked");
        assert_eq!(
            (mark.kind.as_str(), mark.status),
            ("claude", AgentStatus::Working)
        );
        assert!(marked.panes[1].agent.is_none());

        clear_test_agents();
        assert!(block_on(repo.list_agents()).expect("ok").is_empty());
    }

    fn watch_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn a_watch_opens_with_a_snapshot_delivers_pushes_and_stops_on_drop() {
        let _g = watch_lock();
        let repo = MockTerminalRepository::seeded();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = Arc::clone(&seen);
        let stops = agent_watch_stops_for_tests();
        let handle = repo
            .watch_agents(Box::new(move |event| {
                sink_seen.lock().expect("unpoisoned").push(event);
            }))
            .expect("the mock watches");
        assert!(agent_watch_open_for_tests() && handle.is_live());
        drop_agent_stream_for_tests();
        assert!(!handle.is_live(), "a lost stream reads not live");
        assert!(push_agent_event_for_tests(AgentEventEntry::Removed(7)));
        assert!(handle.is_live(), "a delivered event is a live stream again");
        let seen = seen.lock().expect("unpoisoned").clone();
        assert!(matches!(seen[0], AgentEventEntry::Snapshot(_)), "{seen:?}");
        assert_eq!(seen[1..], [AgentEventEntry::Removed(7)]);
        drop(handle);
        assert_eq!(agent_watch_stops_for_tests(), stops + 1);
        assert!(!agent_watch_open_for_tests());
        assert!(!push_agent_event_for_tests(AgentEventEntry::Removed(7)));
    }

    #[test]
    fn an_ended_watch_reports_its_end_and_a_down_open_waits_for_its_first_event() {
        let _g = watch_lock();
        let repo = MockTerminalRepository::seeded();
        let handle = repo
            .watch_agents(Box::new(|_| {}))
            .expect("the mock watches");
        end_agent_stream_for_tests(WatchEnd::EndedClean);
        assert!(!handle.is_live() && !agent_watch_open_for_tests());
        assert_eq!(handle.end(), WatchEnd::EndedClean);
        drop(handle);

        open_next_agent_watch_down_for_tests();
        let seen = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&seen);
        let handle = repo
            .watch_agents(Box::new(move |_| *counted.lock().expect("ok") += 1))
            .expect("the mock watches");
        assert!(!handle.is_live());
        assert_eq!(*seen.lock().expect("ok"), 0, "no snapshot yet");
        assert!(push_agent_event_for_tests(AgentEventEntry::Removed(1)));
        assert!(handle.is_live());
    }

    #[test]
    fn every_default_preview_agent_points_at_a_real_pane_and_its_tab_key() {
        let repo = MockTerminalRepository::seeded();
        let agents = default_agents_for_preview();
        let mut panes = std::collections::HashSet::new();
        for agent in &agents {
            let space = agent.space_id.clone().expect("a space");
            let tabs = block_on(repo.list_tabs_in_space(&space)).expect("tabs");
            let tab = tabs
                .iter()
                .find(|tab| tab.tab_id == agent.tab_id)
                .unwrap_or_else(|| panic!("{}: no tab {}", agent.display_name(), agent.tab_id));
            assert_eq!(tab.key, agent.tab_key, "{}", agent.display_name());
            assert!(
                tab.panes.iter().any(|pane| pane.id == agent.pane_id),
                "{}: no pane {}",
                agent.display_name(),
                agent.pane_id
            );
            assert!(
                panes.insert((space, agent.tab_id, agent.pane_id)),
                "one agent per pane"
            );
        }
        assert_eq!(agents.len(), 4);
    }

    #[test]
    fn the_seeded_spaces_are_the_mocks_pill_row() {
        let repo = MockTerminalRepository::seeded();
        let spaces = block_on(repo.list_spaces()).expect("the mock never fails to list");

        let names: Vec<&str> = spaces.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["quill", "zelli_mobile", "forgekit"]);
        let selected: Vec<&str> = spaces
            .iter()
            .filter(|s| s.selected)
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(selected, ["forgekit"], "exactly one `.pill.sel`");
    }

    #[test]
    fn the_seeded_tabs_are_the_mocks_four_with_devbox_active() {
        let repo = MockTerminalRepository::seeded();
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");

        let pills: Vec<String> = tabs.iter().map(TabEntry::pill_label).collect();
        assert_eq!(pills, ["1 btop", "2 lumen-api", "3 harbor", "4 devbox"]);
        let active: Vec<&str> = tabs
            .iter()
            .filter(|t| t.active)
            .map(|t| t.key.as_str())
            .collect();
        assert_eq!(active, ["devbox"]);

        let devbox = tabs.last().expect("four tabs");
        assert_eq!(devbox.pane_title, "ed@devbox: ~");
        assert_eq!(devbox.pane_name, "ed@devbox");
        assert_eq!(devbox.pane_path, "/home/ed");
    }

    #[test]
    fn the_active_tabs_lines_are_the_mocks_verbatim() {
        let repo = MockTerminalRepository::seeded();
        let lines = block_on(repo.tab_lines("devbox".to_string())).expect("devbox exists");

        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].kind, TermLineKind::Prompt);
        assert_eq!(lines[0].text, "ed@devbox:~$ systemctl status muxrd");
        assert_eq!(lines[1].kind, TermLineKind::Output);
        assert_eq!(
            lines[1].text,
            "Active: active (running) since Jul 04 10:31:23"
        );
        assert_eq!(lines[2].kind, TermLineKind::Comment);
        assert_eq!(
            lines[2].text,
            "# staggered per-line reveal \u{2014} replays on tab switch"
        );
        assert_eq!(lines[3].text, "ed@devbox:~$ ");
        assert!(
            lines[3].cursor,
            "only the trailing prompt carries the caret"
        );
        assert_eq!(
            lines.iter().filter(|l| l.cursor).count(),
            1,
            "one caret per tab"
        );
    }

    #[test]
    fn every_tab_has_lines_and_an_unknown_key_fails() {
        let repo = MockTerminalRepository::seeded();
        for key in ["btop", "lumen", "harbor", "devbox"] {
            let lines = block_on(repo.tab_lines(key.to_string()))
                .unwrap_or_else(|_| panic!("{key} has lines"));
            assert_eq!(lines.len(), 4, "{key}");
            assert!(
                lines.last().is_some_and(|l| l.cursor),
                "{key} ends in a caret"
            );
        }
        assert!(block_on(repo.tab_lines("nope".to_string())).is_err());
    }

    #[test]
    fn selecting_a_space_moves_the_selection_rather_than_adding_one() {
        let repo = MockTerminalRepository::seeded();
        repo.select_space("quill");

        let selected: Vec<String> = repo
            .spaces_snapshot()
            .into_iter()
            .filter(|s| s.selected)
            .map(|s| s.name)
            .collect();
        assert_eq!(selected, ["quill"]);
    }

    #[test]
    fn a_space_switch_writes_the_store_and_an_unknown_id_fails() {
        let repo = MockTerminalRepository::seeded();
        assert!(block_on(repo.switch_space("quill".to_string())).is_ok());

        let selected: Vec<String> = repo
            .spaces_snapshot()
            .into_iter()
            .filter(|s| s.selected)
            .map(|s| s.id)
            .collect();
        assert_eq!(selected, ["quill"], "the switch is the one write path");
        assert!(block_on(repo.switch_space("nope".to_string())).is_err());
    }

    #[test]
    fn a_tab_switch_succeeds_for_every_seeded_id_and_fails_for_no_other() {
        let repo = MockTerminalRepository::seeded();
        for tab_id in 1..=4 {
            assert!(block_on(repo.go_to_tab(tab_id)).is_ok(), "{tab_id}");
        }
        assert!(block_on(repo.go_to_tab(99)).is_err());
    }

    #[test]
    fn every_tab_carries_two_panes_with_exactly_one_focused() {
        let repo = MockTerminalRepository::seeded();
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");

        for tab in &tabs {
            assert_eq!(tab.panes.len(), 2, "{}", tab.key);
            let focused: Vec<u32> = tab
                .panes
                .iter()
                .filter(|pane| pane.focused)
                .map(|pane| pane.id)
                .collect();
            assert_eq!(focused, [tab.index * 10], "{}", tab.key);
            assert_eq!(tab.panes[0].title, tab.pane_name);
            assert_eq!(tab.panes[0].cwd, tab.pane_path);
        }
        let mut ids: Vec<u32> = tabs
            .iter()
            .flat_map(|t| t.panes.iter().map(|p| p.id))
            .collect();
        ids.sort_unstable();
        let unique = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), unique, "pane ids are unique");
    }

    #[test]
    fn a_pane_focus_succeeds_for_every_seeded_pane_and_fails_for_no_other() {
        let repo = MockTerminalRepository::seeded();
        for tab in block_on(repo.list_tabs()).expect("the mock never fails to list") {
            for pane in tab.panes {
                assert!(
                    block_on(repo.focus_pane(pane.id, pane.is_plugin)).is_ok(),
                    "{}",
                    pane.id
                );
            }
        }
        assert!(block_on(repo.focus_pane(999, false)).is_err());
        // The id namespaces are separate: a plugin pane with a terminal pane's id is unknown.
        assert!(block_on(repo.focus_pane(10, true)).is_err());
    }

    #[test]
    fn toggle_pane_fullscreen_flips_the_flag_and_a_second_call_restores_it() {
        let repo = MockTerminalRepository::seeded();
        assert!(block_on(repo.toggle_pane_fullscreen(11, false)).is_ok());
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");
        assert!(tabs[0].panes.iter().any(|p| p.id == 11 && p.is_fullscreen));

        assert!(block_on(repo.toggle_pane_fullscreen(11, false)).is_ok());
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");
        assert!(tabs[0].panes.iter().all(|p| !p.is_fullscreen));
    }

    #[test]
    fn toggle_pane_fullscreen_keeps_one_fullscreen_pane_per_tab() {
        let repo = MockTerminalRepository::seeded();
        assert!(block_on(repo.toggle_pane_fullscreen(10, false)).is_ok());
        assert!(block_on(repo.toggle_pane_fullscreen(11, false)).is_ok());
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");
        let fullscreen: Vec<u32> = tabs[0]
            .panes
            .iter()
            .filter(|p| p.is_fullscreen)
            .map(|p| p.id)
            .collect();
        assert_eq!(fullscreen, [11]);
    }

    #[test]
    fn toggle_pane_fullscreen_logs_the_verb_with_the_pane_and_plugin_flag() {
        let repo = MockTerminalRepository::seeded();
        clear_verb_log_for_tests();
        assert!(block_on(repo.toggle_pane_fullscreen(11, false)).is_ok());
        assert!(verb_log_for_tests().contains(&"toggle_pane_fullscreen:11:false".to_string()));
    }

    #[test]
    fn toggle_pane_fullscreen_on_an_unknown_pane_is_an_internal_error() {
        let repo = MockTerminalRepository::seeded();
        assert!(matches!(
            block_on(repo.toggle_pane_fullscreen(999, false)),
            Err(AppFailure::Internal(_))
        ));
        assert!(matches!(
            block_on(repo.toggle_pane_fullscreen(10, true)),
            Err(AppFailure::Internal(_))
        ));
    }

    #[test]
    fn the_pane_verbs_log_split_close_and_toggle_floating() {
        let repo = MockTerminalRepository::seeded();
        // Checked call by call: a parallel test may clear the shared log in between.
        let logged = |verb: &str| verb_log_for_tests().contains(&verb.to_string());
        assert_eq!(
            block_on(repo.split_pane(SplitDirection::Right)),
            Ok(Created::Followed(String::new()))
        );
        assert!(logged("split_pane:right"));
        assert!(block_on(repo.split_pane(SplitDirection::Down)).is_ok());
        assert!(logged("split_pane:down"));
        assert!(block_on(repo.toggle_pane_floating(11, false)).is_ok());
        assert!(logged("toggle_pane_floating:11"));
        assert!(block_on(repo.close_pane(10, false)).is_ok());
        assert!(logged("close_pane:10"));
    }

    #[test]
    fn closing_the_focused_pane_removes_it_and_focuses_a_survivor() {
        let repo = MockTerminalRepository::seeded();
        assert!(block_on(repo.close_pane(10, false)).is_ok());
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");
        let panes: Vec<(u32, bool)> = tabs[0]
            .panes
            .iter()
            .map(|pane| (pane.id, pane.focused))
            .collect();
        assert_eq!(panes, [(11, true)]);
        assert!(matches!(
            block_on(repo.close_pane(10, false)),
            Err(AppFailure::Internal(_))
        ));
    }

    #[test]
    fn toggle_pane_floating_flips_the_layer_and_shows_the_floating_panes() {
        let repo = MockTerminalRepository::seeded();
        assert!(block_on(repo.toggle_pane_floating(11, false)).is_ok());
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");
        assert!(tabs[0].panes.iter().any(|p| p.id == 11 && p.floating));
        assert!(tabs[0].floating_panes_visible);

        assert!(block_on(repo.toggle_pane_floating(11, false)).is_ok());
        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");
        assert!(tabs[0].panes.iter().all(|p| !p.floating));
        assert!(matches!(
            block_on(repo.toggle_pane_floating(999, false)),
            Err(AppFailure::Internal(_))
        ));
    }

    #[test]
    fn a_pane_focus_moves_the_focused_flag_so_a_later_list_agrees_with_it() {
        let repo = MockTerminalRepository::seeded();
        // Pane 11 is the first tab's unfocused second pane.
        assert!(block_on(repo.focus_pane(11, false)).is_ok());

        let tabs = block_on(repo.list_tabs()).expect("the mock never fails to list");
        let focused: Vec<u32> = tabs[0]
            .panes
            .iter()
            .filter(|pane| pane.focused)
            .map(|pane| pane.id)
            .collect();
        assert_eq!(
            focused,
            [11],
            "one focused pane per tab, and it is the one just addressed"
        );
        assert_eq!(
            tabs[1]
                .panes
                .iter()
                .filter(|pane| pane.focused)
                .map(|pane| pane.id)
                .collect::<Vec<u32>>(),
            [20],
            "…and no other tab's focus moved with it"
        );
    }

    #[test]
    fn the_seed_carries_one_bell_one_exited_pane_and_one_floating_pane() {
        let tabs = seed_tabs_forgekit();
        let bells: Vec<&str> = tabs
            .iter()
            .filter(|tab| tab.has_bell)
            .map(|tab| tab.key.as_str())
            .collect();
        assert_eq!(bells, ["harbor"]);
        let panes = || tabs.iter().flat_map(|tab| tab.panes.iter());
        assert_eq!(panes().filter(|pane| pane.exited).count(), 1);
        let floating: Vec<u32> = panes()
            .filter(|pane| pane.floating)
            .map(|pane| pane.id)
            .collect();
        assert_eq!(floating, [41], "under devbox, the tab the rail rests on");
    }

    #[test]
    fn an_appended_test_tab_is_shaped_exactly_like_a_seeded_one() {
        // Tests here run in parallel against process-global state, so the seam's effect on
        // `list_tabs` is covered by the serialized `tests/terminal_live.rs`.
        let appended = test_tab(5, "scratch");
        assert_eq!(appended.pill_label(), "5 scratch");
        assert_eq!(appended.tab_id, 5);
        assert!(
            !seed_tabs_forgekit()
                .iter()
                .any(|tab| tab.tab_id == appended.tab_id),
            "an appended tab's id collides with no seeded one"
        );
        assert_eq!(
            appended.panes.len(),
            seed_tabs_forgekit()[0].panes.len(),
            "…and it carries the same pane shape"
        );
    }

    #[test]
    fn detach_rejects_a_blank_id() {
        let repo = MockTerminalRepository::seeded();
        assert!(block_on(repo.detach_session("s-1".to_string())).is_ok());
        assert!(block_on(repo.detach_session("  ".to_string())).is_err());
    }

    #[test]
    fn list_tabs_in_space_answers_a_non_selected_spaces_own_snapshot() {
        let repo = MockTerminalRepository::seeded();
        let tabs = block_on(repo.list_tabs_in_space("zelli_mobile"))
            .expect("zelli_mobile is a seeded space");

        let keys: Vec<&str> = tabs.iter().map(|tab| tab.key.as_str()).collect();
        assert_eq!(keys, ["logs", "worker"]);
    }

    #[test]
    fn list_tabs_in_space_never_moves_selection_and_list_tabs_still_answers_the_selected_space() {
        let repo = MockTerminalRepository::seeded();
        assert!(
            block_on(repo.list_tabs_in_space("zelli_mobile")).is_ok(),
            "a read-only peek at another space"
        );

        let selected: Vec<String> = repo
            .spaces_snapshot()
            .into_iter()
            .filter(|space| space.selected)
            .map(|space| space.id)
            .collect();
        assert_eq!(
            selected,
            ["forgekit"],
            "the peek left the seeded selection untouched"
        );

        let pills: Vec<String> = block_on(repo.list_tabs())
            .expect("the mock never fails to list")
            .iter()
            .map(TabEntry::pill_label)
            .collect();
        assert_eq!(
            pills,
            ["1 btop", "2 lumen-api", "3 harbor", "4 devbox"],
            "list_tabs still answers the selected space (forgekit), unaffected by the peek"
        );
    }

    #[test]
    fn list_tabs_in_space_answers_an_empty_space_with_an_empty_snapshot() {
        let repo = MockTerminalRepository::seeded();
        assert_eq!(
            block_on(repo.list_tabs_in_space("quill")),
            Ok(Vec::new()),
            "a space with no tabs is a reachable answer, not a bug"
        );
    }

    #[test]
    fn list_tabs_in_space_fails_for_an_unknown_space_id() {
        let repo = MockTerminalRepository::seeded();
        assert!(matches!(
            block_on(repo.list_tabs_in_space("nope")),
            Err(AppFailure::Internal(_))
        ));
    }

    #[test]
    fn switch_space_still_moves_selection_the_way_list_tabs_in_space_never_does() {
        let repo = MockTerminalRepository::seeded();
        assert!(block_on(repo.switch_space("zelli_mobile".to_string())).is_ok());

        let selected: Vec<String> = repo
            .spaces_snapshot()
            .into_iter()
            .filter(|space| space.selected)
            .map(|space| space.id)
            .collect();
        assert_eq!(selected, ["zelli_mobile"]);

        let pills: Vec<String> = block_on(repo.list_tabs())
            .expect("the mock never fails to list")
            .iter()
            .map(TabEntry::pill_label)
            .collect();
        assert_eq!(
            pills,
            ["1 logs", "2 worker"],
            "list_tabs now answers the newly-selected space"
        );
    }

    #[test]
    fn a_named_session_write_and_read_are_logged_and_a_refusal_fails() {
        let repo = MockTerminalRepository::seeded();
        clear_verb_log_for_tests();
        clear_pane_text_in_calls_for_tests();
        refuse_pane_writes_for_tests(false);
        block_on(repo.write_to_pane("herdr:x".to_string(), 3, false, vec![0x1b])).expect("ok");
        assert!(verb_log_for_tests().contains(&"write_to_pane:herdr:x:3:false:1b".to_string()));
        refuse_pane_writes_for_tests(true);
        let refused = block_on(repo.write_to_pane("herdr:x".to_string(), 3, false, vec![0x31]));
        refuse_pane_writes_for_tests(false);
        assert!(refused.is_err());
        block_on(repo.pane_text_in("herdr:x".to_string(), 3, false, 40)).expect("blank");
        assert_eq!(pane_text_in_calls_for_tests(), 1);
        clear_pane_text_in_calls_for_tests();
    }

    #[test]
    fn seeded_pane_text_answers_its_last_lines_and_a_plugin_pane_is_refused() {
        let repo = MockTerminalRepository::seeded();
        clear_pane_text_for_tests();
        assert_eq!(
            block_on(repo.pane_text(7, false, 0)).expect("blank"),
            PaneText::default()
        );
        seed_pane_text_for_tests(
            7,
            PaneText {
                lines: vec!["one".into(), "two".into(), "three".into()],
                cols: 80,
                rows: 24,
                truncated: false,
            },
        );
        let text = block_on(repo.pane_text(7, false, 2)).expect("seeded");
        assert_eq!(text.lines, vec!["two", "three"]);
        assert_eq!((text.cols, text.rows, text.truncated), (80, 24, true));
        let whole = block_on(repo.pane_text(7, false, 0)).expect("seeded");
        assert_eq!((whole.lines.len(), whole.truncated), (3, false));
        assert!(matches!(
            block_on(repo.pane_text(7, true, 0)),
            Err(AppFailure::Network(_))
        ));
        clear_pane_text_for_tests();
    }
}
