//! The [`GroupCollapseRepository`] over `frust-shared-preferences`, plus an in-memory double.
//!
//! One capped string-list key holds `<endpoint>|<backend label>` entries, oldest first; bad entries are skipped.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use frust::spawn_blocking;
use frust_shared_preferences::{PrefsError, SharedPreferences};

use crate::features::sessions::domain::entities::SessionBackend;
use crate::features::sessions::domain::repositories::GroupCollapseRepository;

const KEY_COLLAPSED_GROUPS: &str = "cockpit_collapsed_groups";

/// Oldest entries are dropped past this.
const MAX_ENTRIES: usize = 200;

const ALL_BACKENDS: [SessionBackend; 4] = [
    SessionBackend::Zellij,
    SessionBackend::Herdr,
    SessionBackend::Tmux,
    SessionBackend::Rex,
];

fn encode_entry(endpoint: &str, backend: SessionBackend) -> String {
    format!("{endpoint}|{}", backend.label())
}

fn backend_from_label(label: &str) -> Option<SessionBackend> {
    ALL_BACKENDS.into_iter().find(|b| b.label() == label)
}

/// The collapsed backends stored for `endpoint`, in storage order and without duplicates.
fn decode_entries(entries: &[String], endpoint: &str) -> Vec<SessionBackend> {
    let mut out = Vec::new();
    for entry in entries {
        // The label never contains `|`, so split from the right.
        let Some((entry_endpoint, label)) = entry.rsplit_once('|') else {
            continue;
        };
        if entry_endpoint != endpoint {
            continue;
        }
        if let Some(backend) = backend_from_label(label)
            && !out.contains(&backend)
        {
            out.push(backend);
        }
    }
    out
}

/// `existing` with `endpoint`'s entries replaced by `collapsed` (appended as the newest), capped at [`MAX_ENTRIES`].
fn replace_entries(
    existing: &[String],
    endpoint: &str,
    collapsed: &[SessionBackend],
) -> Vec<String> {
    let prefix = format!("{endpoint}|");
    let mut out: Vec<String> = existing
        .iter()
        .filter(|entry| {
            // Only well-formed entries of this endpoint are replaced; anything else is kept as it is.
            !(entry.starts_with(&prefix) && backend_from_label(&entry[prefix.len()..]).is_some())
        })
        .cloned()
        .collect();
    for backend in collapsed {
        let entry = encode_entry(endpoint, *backend);
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    if out.len() > MAX_ENTRIES {
        out.drain(..out.len() - MAX_ENTRIES);
    }
    out
}

/// Orders the blocking saves: each takes a ticket on the calling thread in toggle order, and the
/// read-modify-writes run one at a time, an endpoint's older ticket skipping once a newer one wrote.
#[derive(Default)]
struct SaveOrder {
    next: AtomicU64,
    written: Mutex<HashMap<String, u64>>,
}

impl SaveOrder {
    fn ticket(&self) -> u64 {
        self.next.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Whether the write ran: it is skipped when `endpoint` already holds a newer ticket's write.
    fn persist(
        &self,
        ticket: u64,
        endpoint: &str,
        collapsed: &[SessionBackend],
        read: impl FnOnce() -> Vec<String>,
        write: impl FnOnce(Vec<String>),
    ) -> bool {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.get(endpoint).is_some_and(|&newest| newest > ticket) {
            return false;
        }
        write(replace_entries(&read(), endpoint, collapsed));
        written.insert(endpoint.to_owned(), ticket);
        true
    }
}

static SAVES: LazyLock<SaveOrder> = LazyLock::new(SaveOrder::default);

pub struct PrefsGroupCollapseRepository {
    store: SharedPreferences,
}

impl PrefsGroupCollapseRepository {
    pub fn standard() -> Result<Self, PrefsError> {
        Ok(Self {
            store: SharedPreferences::standard()?,
        })
    }
}

impl GroupCollapseRepository for PrefsGroupCollapseRepository {
    fn load(&self, endpoint: &str) -> Vec<SessionBackend> {
        self.store
            .get_string_list(KEY_COLLAPSED_GROUPS)
            .map(|entries| decode_entries(&entries, endpoint))
            .unwrap_or_default()
    }

    // Persists via `spawn_blocking` in [`SaveOrder`]; write failures are logged, not surfaced.
    fn save(&self, endpoint: &str, collapsed: &[SessionBackend]) {
        let store = self.store.clone();
        let endpoint = endpoint.to_owned();
        let collapsed = collapsed.to_vec();
        let ticket = SAVES.ticket();
        spawn_blocking(move || {
            let read = || {
                store
                    .get_string_list(KEY_COLLAPSED_GROUPS)
                    .unwrap_or_default()
            };
            let write = |updated| {
                if let Err(err) = store.set_string_list(KEY_COLLAPSED_GROUPS, updated) {
                    log::warn!("cockpit: failed to persist collapsed groups: {err}");
                }
            };
            SAVES.persist(ticket, &endpoint, &collapsed, read, write);
        });
    }
}

/// In-memory double sharing the real encoding, for tests and the no-preferences fallback.
#[derive(Default)]
pub struct MockGroupCollapseRepository {
    entries: Mutex<Vec<String>>,
}

impl MockGroupCollapseRepository {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl GroupCollapseRepository for MockGroupCollapseRepository {
    fn load(&self, endpoint: &str) -> Vec<SessionBackend> {
        decode_entries(&self.lock(), endpoint)
    }

    fn save(&self, endpoint: &str, collapsed: &[SessionBackend]) {
        let mut guard = self.lock();
        let updated = replace_entries(&guard, endpoint, collapsed);
        *guard = updated;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "a.example:7777";
    const B: &str = "b.example:7777";

    #[test]
    fn save_then_load_round_trips() {
        let repo = MockGroupCollapseRepository::new();
        assert!(repo.load(A).is_empty());
        repo.save(A, &[SessionBackend::Tmux, SessionBackend::Herdr]);
        assert_eq!(
            repo.load(A),
            vec![SessionBackend::Tmux, SessionBackend::Herdr]
        );
    }

    #[test]
    fn endpoints_do_not_disturb_each_other() {
        let repo = MockGroupCollapseRepository::new();
        repo.save(A, &[SessionBackend::Zellij]);
        repo.save(B, &[SessionBackend::Rex]);
        repo.save(A, &[SessionBackend::Tmux]);
        assert_eq!(repo.load(A), vec![SessionBackend::Tmux]);
        assert_eq!(repo.load(B), vec![SessionBackend::Rex]);
    }

    #[test]
    fn saving_an_empty_set_removes_only_that_endpoint() {
        let repo = MockGroupCollapseRepository::new();
        repo.save(A, &[SessionBackend::Zellij]);
        repo.save(B, &[SessionBackend::Rex]);
        repo.save(A, &[]);
        assert!(repo.load(A).is_empty());
        assert_eq!(repo.load(B), vec![SessionBackend::Rex]);
    }

    #[test]
    fn malformed_and_unknown_entries_are_skipped() {
        let entries: Vec<String> = [
            "no-separator",
            "a.example:7777|screen",
            "a.example:7777|",
            "|tmux",
            "b.example:7777|tmux",
            "a.example:7777|herdr",
            "a.example:7777|herdr",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(decode_entries(&entries, A), vec![SessionBackend::Herdr]);
    }

    #[test]
    fn the_cap_drops_the_oldest_entries() {
        let existing: Vec<String> = (0..MAX_ENTRIES)
            .map(|i| format!("host{i}:1|tmux"))
            .collect();
        let updated = replace_entries(&existing, A, &[SessionBackend::Rex]);
        assert_eq!(updated.len(), MAX_ENTRIES);
        assert_eq!(updated[0], "host1:1|tmux", "the oldest entry was dropped");
        assert_eq!(updated.last().unwrap(), "a.example:7777|rex");
    }

    fn run(order: &SaveOrder, store: &Mutex<Vec<String>>, job: (u64, &str, &[SessionBackend])) {
        let (ticket, endpoint, collapsed) = job;
        let read = || store.lock().expect("store").clone();
        let write = |updated| *store.lock().expect("store") = updated;
        order.persist(ticket, endpoint, collapsed, read, write);
    }

    #[test]
    fn a_save_landing_after_a_newer_one_for_its_endpoint_never_overwrites_it() {
        let (order, store) = (SaveOrder::default(), Mutex::new(Vec::new()));
        let collapse = order.ticket();
        let expand = order.ticket();
        let other = order.ticket();
        run(&order, &store, (expand, A, &[]));
        run(&order, &store, (other, B, &[SessionBackend::Rex]));
        run(&order, &store, (collapse, A, &[SessionBackend::Tmux]));
        let entries = store.lock().expect("store").clone();
        assert!(
            decode_entries(&entries, A).is_empty(),
            "the last toggle won"
        );
        assert_eq!(decode_entries(&entries, B), vec![SessionBackend::Rex]);

        let late_b = order.ticket();
        run(&order, &store, (late_b, B, &[]));
        assert!(decode_entries(&store.lock().expect("store"), B).is_empty());
    }

    #[test]
    fn an_older_save_for_another_endpoint_still_writes() {
        let (order, store) = (SaveOrder::default(), Mutex::new(Vec::new()));
        let a = order.ticket();
        let b = order.ticket();
        run(&order, &store, (b, B, &[SessionBackend::Rex]));
        run(&order, &store, (a, A, &[SessionBackend::Zellij]));
        let entries = store.lock().expect("store").clone();
        assert_eq!(decode_entries(&entries, A), vec![SessionBackend::Zellij]);
        assert_eq!(decode_entries(&entries, B), vec![SessionBackend::Rex]);
    }

    #[test]
    fn replace_keeps_other_servers_and_garbage_untouched() {
        let existing: Vec<String> = ["b.example:7777|tmux", "junk", "a.example:7777|zellij"]
            .map(String::from)
            .to_vec();
        let updated = replace_entries(&existing, A, &[SessionBackend::Herdr]);
        assert_eq!(
            updated,
            vec!["b.example:7777|tmux", "junk", "a.example:7777|herdr"]
        );
    }
}
