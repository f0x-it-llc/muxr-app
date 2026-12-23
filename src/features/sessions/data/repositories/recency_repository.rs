//! The [`RecencyRepository`] over `frust-shared-preferences`.
//!
//! One string-list key per server holds `<opened_at_ms>|<session id>` entries, oldest first; bad entries are skipped.

use frust::spawn_blocking;
use frust_shared_preferences::{PrefsError, SharedPreferences};
use sha2::{Digest, Sha256};

use crate::features::sessions::domain::entities::SessionRecency;
use crate::features::sessions::domain::repositories::RecencyRepository;

const KEY_PREFIX: &str = "pref_session_recency_";

/// Oldest entries are dropped past this.
const MAX_ENTRIES: usize = 50;

pub(super) fn recency_key(endpoint: &str) -> String {
    let digest = Sha256::digest(endpoint.as_bytes());
    let hash: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    format!("{KEY_PREFIX}{hash}")
}

pub(super) fn encode(entries: &[SessionRecency]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| format!("{}|{}", entry.opened_at_ms, entry.session_id))
        .collect()
}

pub(super) fn decode(values: &[String]) -> Vec<SessionRecency> {
    let mut out = Vec::new();
    for value in values {
        // The timestamp never contains `|`, so split from the left.
        let Some((opened_at, id)) = value.split_once('|') else {
            continue;
        };
        if let Ok(opened_at_ms) = opened_at.parse()
            && !id.is_empty()
        {
            push_newest(&mut out, id, opened_at_ms);
        }
    }
    out
}

/// `entries` with `session_id` moved to the newest end, capped at [`MAX_ENTRIES`].
pub(super) fn push_newest(entries: &mut Vec<SessionRecency>, session_id: &str, opened_at_ms: u64) {
    remove(entries, session_id);
    entries.push(SessionRecency {
        session_id: session_id.to_string(),
        opened_at_ms,
    });
    if entries.len() > MAX_ENTRIES {
        entries.drain(..entries.len() - MAX_ENTRIES);
    }
}

pub(super) fn remove(entries: &mut Vec<SessionRecency>, session_id: &str) {
    entries.retain(|entry| entry.session_id != session_id);
}

pub(super) fn rename(entries: &mut Vec<SessionRecency>, from: &str, to: &str) {
    let time_of = |id: &str| {
        entries
            .iter()
            .find(|entry| entry.session_id == id)
            .map(|entry| entry.opened_at_ms)
    };
    let Some(moved) = time_of(from) else {
        return;
    };
    let opened_at_ms = time_of(to).map_or(moved, |own| own.max(moved));
    remove(entries, to);
    for entry in entries.iter_mut().filter(|entry| entry.session_id == from) {
        entry.session_id = to.to_string();
        entry.opened_at_ms = opened_at_ms;
    }
}

/// One store access at a time, granted in request order, so a later write never lands first.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn read(store: &SharedPreferences, key: &str) -> Vec<SessionRecency> {
    store
        .get_string_list(key)
        .map(|values| decode(&values))
        .unwrap_or_default()
}

pub struct PrefsRecencyRepository {
    store: SharedPreferences,
}

impl PrefsRecencyRepository {
    pub fn standard() -> Result<Self, PrefsError> {
        Ok(Self {
            store: SharedPreferences::standard()?,
        })
    }

    // Write failures are logged, not surfaced.
    async fn write(
        &self,
        job: impl FnOnce(&SharedPreferences) -> Result<(), PrefsError> + Send + 'static,
    ) {
        let _turn = TURN.lock().await;
        let store = self.store.clone();
        match spawn_blocking(move || job(&store)).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => log::warn!("sessions: failed to persist recency: {err}"),
            Err(err) => log::warn!("sessions: the recency write did not finish: {err}"),
        }
    }

    async fn update(
        &self,
        endpoint: &str,
        change: impl FnOnce(&mut Vec<SessionRecency>) + Send + 'static,
    ) {
        let key = recency_key(endpoint);
        self.write(move |store| {
            let mut entries = read(store, &key);
            change(&mut entries);
            store.set_string_list(&key, encode(&entries))
        })
        .await;
    }
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
impl RecencyRepository for PrefsRecencyRepository {
    async fn load(&self, endpoint: &str) -> Vec<SessionRecency> {
        let _turn = TURN.lock().await;
        let store = self.store.clone();
        let key = recency_key(endpoint);
        spawn_blocking(move || read(&store, &key))
            .await
            .unwrap_or_default()
    }

    async fn touch(&self, endpoint: &str, session_id: &str, now_ms: u64) {
        let id = session_id.to_string();
        self.update(endpoint, move |entries| push_newest(entries, &id, now_ms))
            .await;
    }

    async fn forget(&self, endpoint: &str, session_id: &str) {
        let id = session_id.to_string();
        self.update(endpoint, move |entries| remove(entries, &id))
            .await;
    }

    async fn rename(&self, endpoint: &str, from: &str, to: &str) {
        let (from, to) = (from.to_string(), to.to_string());
        self.update(endpoint, move |entries| rename(entries, &from, &to))
            .await;
    }

    async fn remove(&self, endpoint: &str) {
        let key = recency_key(endpoint);
        self.write(move |store| store.remove(&key)).await;
    }

    async fn clear(&self) {
        self.write(|store| {
            store
                .keys()
                .iter()
                .filter(|key| key.starts_with(KEY_PREFIX))
                .try_for_each(|key| store.remove(key))
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, opened_at_ms: u64) -> SessionRecency {
        SessionRecency {
            session_id: id.to_string(),
            opened_at_ms,
        }
    }

    #[test]
    fn encode_then_decode_round_trips_ids_holding_the_separator() {
        let entries = vec![entry("dev", 1), entry("api|server 2", u64::MAX)];
        assert_eq!(decode(&encode(&entries)), entries);
    }

    #[test]
    fn corrupt_entries_are_skipped() {
        let values: Vec<String> = ["", "junk", "x|dev", "-1|dev", "7|", "|ops", "9|ops"]
            .map(String::from)
            .to_vec();
        assert_eq!(decode(&values), vec![entry("ops", 9)]);
    }

    #[test]
    fn a_repeated_id_moves_to_the_newest_end() {
        let mut entries = vec![entry("a", 1), entry("b", 2)];
        push_newest(&mut entries, "a", 3);
        assert_eq!(entries, vec![entry("b", 2), entry("a", 3)]);
    }

    #[test]
    fn a_rename_keeps_the_place_and_the_newer_of_two_times() {
        let mut entries = vec![entry("a", 1), entry("b", 2)];
        rename(&mut entries, "a", "c");
        assert_eq!(entries, vec![entry("c", 1), entry("b", 2)]);
        rename(&mut entries, "c", "b");
        assert_eq!(entries, vec![entry("b", 2)]);
        rename(&mut entries, "gone", "d");
        assert_eq!(entries, vec![entry("b", 2)]);
    }

    #[test]
    fn a_purge_wins_over_a_touch_already_waiting_its_turn() {
        frust_reactive::ReactiveRuntime::init(std::sync::Arc::new(|| {}));
        let prefs = SharedPreferences::in_memory();
        prefs.set_string("unrelated", "kept").unwrap();
        let store = PrefsRecencyRepository {
            store: prefs.clone(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a current-thread runtime");
        runtime.block_on(async {
            store.touch("b:1", "dev", 1).await;
            tokio::join!(store.touch("a:1", "dev", 2), store.remove("a:1"));
            assert!(store.load("a:1").await.is_empty());
            assert_eq!(store.load("b:1").await, [entry("dev", 1)]);
            tokio::join!(store.touch("a:1", "dev", 3), store.clear());
            assert!(store.load("a:1").await.is_empty());
            assert!(store.load("b:1").await.is_empty());
        });
        assert_eq!(prefs.keys(), ["unrelated"]);
    }

    #[test]
    fn the_cap_drops_the_oldest_entries() {
        let mut entries = Vec::new();
        for i in 0..=MAX_ENTRIES as u64 {
            push_newest(&mut entries, &format!("s{i}"), i);
        }
        assert_eq!(entries.len(), MAX_ENTRIES);
        assert_eq!(entries[0], entry("s1", 1));
    }

    #[test]
    fn each_endpoint_has_its_own_prefixed_key() {
        let a = recency_key("a.example:7777");
        assert!(a.starts_with(KEY_PREFIX));
        assert_eq!(a, recency_key("a.example:7777"));
        assert_ne!(a, recency_key("a.example:7778"));
    }
}
