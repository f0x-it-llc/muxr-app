//! The [`GroupCollapseRepository`] over `frust-shared-preferences`, plus an in-memory double.
//!
//! One string-list key holds `<endpoint>|<backend label>` entries, oldest first. Unknown labels and malformed
//! entries are ignored on load, and the list is capped so it cannot grow without bound.

use std::sync::Mutex;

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

    // Persists via `spawn_blocking`; write failures are logged, not surfaced.
    fn save(&self, endpoint: &str, collapsed: &[SessionBackend]) {
        let store = self.store.clone();
        let endpoint = endpoint.to_owned();
        let collapsed = collapsed.to_vec();
        spawn_blocking(move || {
            let existing = store
                .get_string_list(KEY_COLLAPSED_GROUPS)
                .unwrap_or_default();
            let updated = replace_entries(&existing, &endpoint, &collapsed);
            if let Err(err) = store.set_string_list(KEY_COLLAPSED_GROUPS, updated) {
                log::warn!("cockpit: failed to persist collapsed groups: {err}");
            }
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
