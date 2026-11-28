use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::Poll;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clean_signals::ControllerCore;
use frust::{Get, GetUntracked, RwSignal, Set, Update, WithUntracked};
use tokio::sync::{Notify, broadcast};

use crate::connection::{CAP_HOST_VITALS, ConnectionController};
use crate::failure::AppFailure;
use crate::features::monitor::di::SharedMonitorRepository;
use crate::features::monitor::domain::repositories::MonitorWatch;
use crate::net::wake::WakeReason;

const INBOX_CAPACITY: usize = 64;

pub const STALE_TICK: Duration = Duration::from_secs(1);

/// The server aligns each stream to its own sampling ticks, so spacing can exceed the interval by a tick.
pub fn stale_after(interval_ms: u32) -> Duration {
    Duration::from_millis(2 * u64::from(interval_ms) + 2_000)
}

pub type Task = Pin<Box<dyn Future<Output = ()>>>;
type SleepFn = Arc<dyn Fn(Duration) -> Task + Send + Sync>;
type WakesFn = Arc<dyn Fn() -> broadcast::Receiver<WakeReason> + Send + Sync>;
type Permit = Arc<dyn Fn() -> bool + Send + Sync>;
pub(super) type Sink<I> = Box<dyn Fn(I) + Send>;
type NowFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Where the controllers' delayed and background work runs; a suite swaps in a manual clock.
#[derive(Clone)]
pub struct Scheduler {
    spawn: fn(Task),
    pub(super) sleep: SleepFn,
    wakes: WakesFn,
    now: NowFn,
}

impl Scheduler {
    pub fn ui() -> Self {
        Self::new(
            frust::spawn_local,
            |delay| Box::pin(clean_signals::time::sleep(delay)),
            crate::net::wake::subscribe,
        )
    }

    pub fn new(
        spawn: fn(Task),
        sleep: impl Fn(Duration) -> Task + Send + Sync + 'static,
        wakes: impl Fn() -> broadcast::Receiver<WakeReason> + Send + Sync + 'static,
    ) -> Self {
        Self {
            spawn,
            sleep: Arc::new(sleep),
            wakes: Arc::new(wakes),
            now: Arc::new(now_unix_ms),
        }
    }

    /// Swaps the phone clock the stale age is measured on.
    pub fn with_now(mut self, now: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.now = Arc::new(now);
        self
    }

    pub(super) fn run(&self, task: impl Future<Output = ()> + 'static) {
        (self.spawn)(Box::pin(task));
    }
}

#[derive(Clone)]
pub struct MonitorEnv {
    pub(super) repository: SharedMonitorRepository,
    connection: Arc<ConnectionController>,
    permitted: Permit,
    pub(super) scheduler: Scheduler,
}

impl MonitorEnv {
    pub fn new(
        repository: SharedMonitorRepository,
        connection: Arc<ConnectionController>,
        permitted: impl Fn() -> bool + Send + Sync + 'static,
        scheduler: Scheduler,
    ) -> Self {
        Self {
            repository,
            connection,
            permitted: Arc::new(permitted),
            scheduler,
        }
    }

    pub(super) fn permitted(&self) -> bool {
        (self.permitted)()
    }

    pub(super) fn gate(&self) -> Gate {
        self.connection
            .server_info
            .try_with_untracked(|info| match info {
                None => Gate::Disconnected,
                Some(info) if info.supports(CAP_HOST_VITALS) => Gate::Open,
                Some(_) => Gate::Unsupported,
            })
            .unwrap_or(Gate::Disconnected)
    }

    pub(super) fn epoch(&self) -> Option<u64> {
        self.connection.connection_epoch.try_get_untracked()
    }

    pub(super) fn now_ms(&self) -> i64 {
        (self.scheduler.now)()
    }

    pub(super) fn track_epoch(&self) {
        let _ = self.connection.connection_epoch.try_get();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Live,
    Stale { since_unix_ms: i64 },
    Disabled,
    Unsupported,
    Disconnected,
}

impl Link {
    pub fn is_stale(self) -> bool {
        matches!(self, Link::Stale { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gate {
    Disconnected,
    Unsupported,
    Open,
}

impl Gate {
    pub(super) fn link(self) -> Link {
        match self {
            Gate::Disconnected => Link::Disconnected,
            Gate::Unsupported => Link::Unsupported,
            Gate::Open => Link::Live,
        }
    }
}

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Read-compare-then-write, so an unchanged value never wakes a rebuild.
pub(super) fn put<T: PartialEq + Send + Sync + 'static>(signal: RwSignal<T>, value: T) {
    if signal.try_with_untracked(|current| *current != value) == Some(true) {
        let _ = signal.try_set(value);
    }
}

fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

struct Inbox<I> {
    queue: Mutex<VecDeque<I>>,
    ready: Notify,
    closed: AtomicBool,
}

impl<I> Inbox<I> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(VecDeque::new()),
            ready: Notify::new(),
            closed: AtomicBool::new(false),
        })
    }

    fn push(&self, item: I) {
        {
            let mut queue = lock(&self.queue);
            if queue.len() >= INBOX_CAPACITY {
                queue.pop_front();
            }
            queue.push_back(item);
        }
        self.ready.notify_one();
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.ready.notify_one();
    }

    async fn next_batch(&self) -> Option<Vec<I>> {
        loop {
            let closed = self.closed.load(Ordering::SeqCst);
            let batch: Vec<I> = lock(&self.queue).drain(..).collect();
            if !batch.is_empty() {
                return Some(batch);
            }
            if closed {
                return None;
            }
            self.ready.notified().await;
        }
    }
}

struct InboxSender<I>(Arc<Inbox<I>>);

impl<I> Drop for InboxSender<I> {
    fn drop(&mut self) {
        self.0.close();
    }
}

fn sink_into<I: Send + 'static>(inbox: &Arc<Inbox<I>>) -> Sink<I> {
    let sender = InboxSender(Arc::clone(inbox));
    Box::new(move |item| sender.0.push(item))
}

type Opened<I> = Option<(MonitorWatch, Arc<Inbox<I>>)>;

pub(super) struct Stream<I> {
    generation: AtomicU64,
    seq: AtomicU64,
    open: Mutex<Opened<I>>,
}

impl<I> Stream<I> {
    fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            seq: AtomicU64::new(0),
            open: Mutex::new(None),
        }
    }

    pub(super) fn current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    pub(super) fn is_open(&self) -> bool {
        lock(&self.open).is_some()
    }

    pub(super) fn close(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        let ended = lock(&self.open).take();
        if let Some((watch, inbox)) = ended {
            drop(watch);
            inbox.close();
        }
    }
}

#[derive(Default)]
pub(super) struct EpochMark(Mutex<Option<u64>>);

impl EpochMark {
    /// The first look only records the epoch.
    pub(super) fn moved(&self, env: &MonitorEnv) -> bool {
        let Some(epoch) = env.epoch() else {
            return false;
        };
        let mut seen = lock(&self.0);
        let moved = seen.is_some_and(|seen| seen != epoch);
        *seen = Some(epoch);
        moved
    }

    pub(super) fn is_current(&self, env: &MonitorEnv) -> bool {
        *lock(&self.0) == env.epoch()
    }
}

/// What every monitor controller holds: its lifetime, environment, stream and server epoch.
pub(super) struct Base<I> {
    pub(super) core: ControllerCore<AppFailure>,
    pub(super) env: MonitorEnv,
    pub(super) stream: Stream<I>,
    pub(super) epoch: EpochMark,
    pub(super) disabled: AtomicBool,
    hooked: AtomicBool,
    cancel: Arc<Notify>,
}

impl<I> Base<I> {
    pub(super) fn new(env: MonitorEnv) -> Self {
        Self {
            core: ControllerCore::new(),
            env,
            stream: Stream::new(),
            epoch: EpochMark::default(),
            disabled: AtomicBool::new(false),
            hooked: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
        }
    }

    pub(super) fn is_disabled(&self) -> bool {
        self.disabled.load(Ordering::SeqCst)
    }

    /// Closes the stream and publishes why it may not run; `true` when the gate lets it.
    pub(super) fn admit(&self, link: RwSignal<Link>) -> bool {
        let gate = self.env.gate();
        if gate != Gate::Open {
            self.stream.close();
            put(link, gate.link());
            return false;
        }
        if self.is_disabled() {
            self.stream.close();
            put(link, Link::Disabled);
            return false;
        }
        if matches!(
            link.try_get_untracked(),
            Some(Link::Disconnected | Link::Unsupported | Link::Disabled)
        ) {
            put(link, Link::Live);
        }
        true
    }
}

pub(super) trait Streamed: Send + Sync + Sized + 'static {
    type Item: Send + 'static;

    fn base(&self) -> &Base<Self::Item>;
    fn quiet_limit(&self) -> Duration;
    fn is_stale(&self) -> bool;
    fn reconcile(self: &Arc<Self>);
    fn absorb(self: &Arc<Self>, generation: u64, items: Vec<Self::Item>);
    fn went_quiet(self: &Arc<Self>);

    /// Lifts a `Disabled` mark once, and reopens a stream that went stale.
    fn woken(self: &Arc<Self>) {
        let base = self.base();
        let lifted = base.disabled.swap(false, Ordering::SeqCst);
        let stale = self.is_stale() && base.stream.is_open();
        if stale {
            base.stream.close();
        }
        if lifted || stale {
            self.reconcile();
        }
    }
}

pub(super) fn launch<C: Streamed>(
    controller: &Arc<C>,
    watch: impl FnOnce(Sink<C::Item>) -> MonitorWatch,
) -> u64 {
    let stream = &controller.base().stream;
    stream.close();
    let generation = stream.generation.load(Ordering::SeqCst);
    let inbox = Inbox::new();
    let handle = watch(sink_into(&inbox));
    *lock(&stream.open) = Some((handle, Arc::clone(&inbox)));
    arm_watchdog(controller, generation);
    let weak = Arc::downgrade(controller);
    controller.base().env.scheduler.run(async move {
        while let Some(batch) = inbox.next_batch().await {
            let Some(controller) = weak.upgrade() else {
                return;
            };
            let base = controller.base();
            if base.core.is_disposed() || !base.stream.current(generation) {
                return;
            }
            controller.absorb(generation, batch);
            if controller.base().stream.current(generation) {
                arm_watchdog(&controller, generation);
            }
        }
    });
    generation
}

fn arm_watchdog<C: Streamed>(controller: &Arc<C>, generation: u64) {
    let base = controller.base();
    let seq = base.stream.seq.fetch_add(1, Ordering::SeqCst) + 1;
    let quiet = (base.env.scheduler.sleep)(controller.quiet_limit());
    let weak = Arc::downgrade(controller);
    base.env.scheduler.run(async move {
        quiet.await;
        let Some(controller) = weak.upgrade() else {
            return;
        };
        let base = controller.base();
        if !base.core.is_disposed()
            && base.stream.current(generation)
            && base.stream.seq.load(Ordering::SeqCst) == seq
        {
            controller.went_quiet();
        }
    });
}

fn listen_for_wakes<C: Streamed>(controller: &Arc<C>) {
    let base = controller.base();
    let mut wakes = (base.env.scheduler.wakes)();
    let cancel = Arc::clone(&base.cancel);
    let weak: Weak<C> = Arc::downgrade(controller);
    base.env.scheduler.run(async move {
        while next_wake(&mut wakes, &cancel).await {
            let Some(controller) = weak.upgrade() else {
                return;
            };
            if controller.base().core.is_disposed() {
                return;
            }
            controller.woken();
        }
    });
}

/// Hooks dispose and the wake loop the first time a controller starts.
pub(super) fn hook_once<C: Streamed>(controller: &Arc<C>) {
    let base = controller.base();
    if base.hooked.swap(true, Ordering::SeqCst) {
        return;
    }
    let owner = Arc::downgrade(controller);
    let stop = Arc::clone(&base.cancel);
    base.core.on_dispose(move || {
        stop.notify_one();
        if let Some(controller) = owner.upgrade() {
            controller.base().stream.close();
        }
    });
    listen_for_wakes(controller);
}

async fn next_wake(wakes: &mut broadcast::Receiver<WakeReason>, cancel: &Notify) -> bool {
    let mut cancelled = pin!(cancel.notified());
    let mut woken = pin!(wakes.recv());
    poll_fn(|cx| {
        if cancelled.as_mut().poll(cx).is_ready() {
            return Poll::Ready(false);
        }
        woken
            .as_mut()
            .poll(cx)
            .map(|outcome| !matches!(outcome, Err(broadcast::error::RecvError::Closed)))
    })
    .await
}

pub(super) trait Aged: Streamed {
    fn ticking(&self) -> &AtomicBool;
    fn link_signal(&self) -> RwSignal<Link>;
    fn tick_signal(&self) -> RwSignal<u64>;
    fn go_stale(&self) -> Link;
}

/// A live link that went quiet reads stale from its last sample.
pub(super) fn quiet_stale<C: Aged>(controller: &Arc<C>) {
    let link = controller.link_signal();
    if link.try_get_untracked() == Some(Link::Live) {
        put(link, controller.go_stale());
        tick_while_stale(controller);
    }
}

/// While the link reads stale, rewrites it once a second so the age label advances.
pub(super) fn tick_while_stale<C: Aged>(controller: &Arc<C>) {
    if controller.ticking().swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(controller);
    let scheduler = controller.base().env.scheduler.clone();
    let sleep = Arc::clone(&scheduler.sleep);
    scheduler.run(async move {
        loop {
            sleep(STALE_TICK).await;
            let Some(controller) = weak.upgrade() else {
                return;
            };
            let core = &controller.base().core;
            let link = controller.link_signal();
            let current = link.try_get_untracked();
            let stale = current.is_some_and(Link::is_stale);
            if core.is_disposed() || !stale {
                controller.ticking().store(false, Ordering::SeqCst);
                let again =
                    !core.is_disposed() && link.try_get_untracked().is_some_and(Link::is_stale);
                if again && !controller.ticking().swap(true, Ordering::SeqCst) {
                    continue;
                }
                return;
            }
            let _ = controller.tick_signal().try_update(|ticks| *ticks += 1);
            if let Some(current) = current {
                let _ = link.try_set(current);
            }
        }
    });
}
