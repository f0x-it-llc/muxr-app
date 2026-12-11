//! The persistence port for the switcher's last-seen snapshots.

use super::entities::{LastSeen, SeenServer};

/// Sessions kept per server; the rest are dropped whole.
pub const LAST_SEEN_MAX_SESSIONS: usize = 40;

/// Encoded bytes kept per server; a record over it sheds trailing sessions whole.
pub const LAST_SEEN_MAX_BYTES: usize = 16 * 1024;

/// What each server last showed, kept across launches. Never terminal content, a token or a credential.
/// Writes may complete in the background; a failure is logged, never raised.
pub trait LastSeenStore: Send + Sync {
    /// Whatever decodes; a corrupt or foreign entry is skipped, so a damaged store loads empty.
    fn load(&self) -> LastSeen;

    /// A glimpse-only entry (no page state) has nothing to store and is ignored.
    fn save(&self, endpoint: &str, seen: &SeenServer);

    /// Removing an absent endpoint succeeds.
    fn remove(&self, endpoint: &str);

    fn clear(&self);
}
