//! In-memory [`RecencyRepository`] sharing the real keys and encoding, for tests and the
//! no-preferences fallback.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

use super::recency_repository::{decode, encode, push_newest, recency_key, remove, rename};
use crate::features::sessions::domain::entities::SessionRecency;
use crate::features::sessions::domain::repositories::RecencyRepository;

#[derive(Default)]
pub struct MockRecencyRepository {
    values: Mutex<HashMap<String, Vec<String>>>,
    held_load: Mutex<Option<Arc<Notify>>>,
}

impl MockRecencyRepository {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores `values` for `endpoint` as they are, so a test can plant a corrupt value.
    pub fn set_raw(&self, endpoint: &str, values: Vec<String>) {
        self.lock().insert(recency_key(endpoint), values);
    }

    /// The next load reads the store at once but answers only when the returned handle is notified.
    pub fn hold_next_load(&self) -> Arc<Notify> {
        let release = Arc::new(Notify::new());
        *self.held() = Some(Arc::clone(&release));
        release
    }

    fn held(&self) -> MutexGuard<'_, Option<Arc<Notify>>> {
        self.held_load
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Vec<String>>> {
        self.values.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, endpoint: &str, change: impl FnOnce(&mut Vec<SessionRecency>)) {
        let mut values = self.lock();
        let stored = values.entry(recency_key(endpoint)).or_default();
        let mut entries = decode(stored);
        change(&mut entries);
        *stored = encode(&entries);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl RecencyRepository for MockRecencyRepository {
    async fn load(&self, endpoint: &str) -> Vec<SessionRecency> {
        let entries = self
            .lock()
            .get(&recency_key(endpoint))
            .map(|values| decode(values))
            .unwrap_or_default();
        let held = self.held().take();
        if let Some(release) = held {
            release.notified().await;
        }
        entries
    }

    async fn touch(&self, endpoint: &str, session_id: &str, now_ms: u64) {
        self.update(endpoint, |entries| push_newest(entries, session_id, now_ms));
    }

    async fn forget(&self, endpoint: &str, session_id: &str) {
        self.update(endpoint, |entries| remove(entries, session_id));
    }

    async fn rename(&self, endpoint: &str, from: &str, to: &str) {
        self.update(endpoint, |entries| rename(entries, from, to));
    }

    async fn remove(&self, endpoint: &str) {
        self.lock().remove(&recency_key(endpoint));
    }

    async fn clear(&self) {
        self.lock().clear();
    }
}
