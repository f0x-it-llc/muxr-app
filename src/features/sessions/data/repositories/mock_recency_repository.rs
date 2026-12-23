//! In-memory [`RecencyRepository`] sharing the real keys and encoding, for tests and the
//! no-preferences fallback.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::recency_repository::{decode, encode, push_newest, recency_key, remove};
use crate::features::sessions::domain::entities::SessionRecency;
use crate::features::sessions::domain::repositories::RecencyRepository;

#[derive(Default)]
pub struct MockRecencyRepository {
    values: Mutex<HashMap<String, Vec<String>>>,
}

impl MockRecencyRepository {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores `values` for `endpoint` as they are, so a test can plant a corrupt value.
    pub fn set_raw(&self, endpoint: &str, values: Vec<String>) {
        self.lock().insert(recency_key(endpoint), values);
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
        self.lock()
            .get(&recency_key(endpoint))
            .map(|values| decode(values))
            .unwrap_or_default()
    }

    async fn touch(&self, endpoint: &str, session_id: &str, now_ms: u64) {
        self.update(endpoint, |entries| push_newest(entries, session_id, now_ms));
    }

    async fn forget(&self, endpoint: &str, session_id: &str) {
        self.update(endpoint, |entries| remove(entries, session_id));
    }
}
