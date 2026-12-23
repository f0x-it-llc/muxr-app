//! The scriptable pane stream feed: it records each watch and delivers only what a test pushes.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::features::terminal::domain::pane_feed::{
    PaneStream, PaneStreamEvent, PaneStreamFeed, PaneWatch,
};

/// Clones share one script.
#[derive(Clone, Default)]
pub struct MockPaneStreamFeed {
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    watches: Vec<PaneWatch>,
    streams: Vec<Slot>,
}

#[derive(Default)]
struct Slot {
    queued: VecDeque<PaneStreamEvent>,
    ended: bool,
    dropped: bool,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl MockPaneStreamFeed {
    /// Every watch asked for, oldest first.
    pub fn watches(&self) -> Vec<PaneWatch> {
        lock(&self.state).watches.clone()
    }

    pub fn open_streams(&self) -> usize {
        lock(&self.state)
            .streams
            .iter()
            .filter(|slot| !slot.dropped && !slot.ended)
            .count()
    }

    /// Reaches the newest stream unless it was dropped or has ended.
    pub fn push(&self, event: PaneStreamEvent) {
        let mut state = lock(&self.state);
        let Some(slot) = state.streams.last_mut() else {
            return;
        };
        if slot.dropped || slot.ended {
            return;
        }
        slot.ended = matches!(event, PaneStreamEvent::Ended(_));
        slot.queued.push_back(event);
    }
}

impl PaneStreamFeed for MockPaneStreamFeed {
    fn watch(&self, watch: PaneWatch) -> Box<dyn PaneStream> {
        let mut state = lock(&self.state);
        state.watches.push(watch);
        state.streams.push(Slot::default());
        Box::new(MockPaneStream {
            state: Arc::clone(&self.state),
            index: state.streams.len() - 1,
        })
    }
}

struct MockPaneStream {
    state: Arc<Mutex<State>>,
    index: usize,
}

impl PaneStream for MockPaneStream {
    fn drain(&mut self, sink: &mut dyn FnMut(PaneStreamEvent)) -> usize {
        let queued = std::mem::take(&mut lock(&self.state).streams[self.index].queued);
        let count = queued.len();
        queued.into_iter().for_each(sink);
        count
    }
}

impl Drop for MockPaneStream {
    fn drop(&mut self) {
        lock(&self.state).streams[self.index].dropped = true;
    }
}
