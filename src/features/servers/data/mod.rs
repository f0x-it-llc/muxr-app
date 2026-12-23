//! Last-seen persistence: [`PrefsLastSeenStore`] on the device, [`MockLastSeenStore`] for headless suites.

pub mod mock_last_seen_store;
pub mod prefs_last_seen_store;

pub use mock_last_seen_store::MockLastSeenStore;
pub use prefs_last_seen_store::PrefsLastSeenStore;
