//! In-memory [`LastSeenStore`] for headless suites; a poisoned lock is recovered.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::features::servers::domain::entities::{LastSeen, SeenServer};
use crate::features::servers::domain::repositories::LastSeenStore;

#[derive(Default)]
pub struct MockLastSeenStore {
    seen: Mutex<LastSeen>,
    saves: AtomicUsize,
}

impl MockLastSeenStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn guard(&self) -> MutexGuard<'_, LastSeen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What a relaunch would load.
    pub fn stored(&self) -> LastSeen {
        self.guard().clone()
    }

    /// How many `save` calls with page state arrived.
    pub fn saves(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }
}

impl LastSeenStore for MockLastSeenStore {
    fn load(&self) -> LastSeen {
        self.stored()
    }

    fn save(&self, endpoint: &str, seen: &SeenServer) {
        if seen.page.is_none() {
            return;
        }
        self.saves.fetch_add(1, Ordering::SeqCst);
        self.guard().insert(endpoint.to_string(), seen.clone());
    }

    fn remove(&self, endpoint: &str) {
        self.guard().remove(endpoint);
    }

    fn clear(&self) {
        self.guard().clear();
    }
}
