use crate::failure::AppFailure;
use crate::features::sessions::domain::entities::{
    CreateSessionParams, RenameRequest, Session, SessionAgent, SessionBackend, SessionClient,
    SessionRecency,
};

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
pub trait SessionsRepository {
    /// Sessions in the server's own display order, never re-sorted.
    async fn list_sessions(&self) -> Result<Vec<Session>, AppFailure>;

    async fn create_session(&self, params: CreateSessionParams) -> Result<Session, AppFailure>;

    async fn rename_session(&self, request: RenameRequest) -> Result<Session, AppFailure>;

    async fn kill_session(&self, id: String) -> Result<(), AppFailure>;

    /// Session `session_id`'s AI agents, most urgent first; none unless a backend reports them.
    async fn list_agents(&self, _session_id: String) -> Result<Vec<SessionAgent>, AppFailure> {
        Ok(Vec::new())
    }

    /// Session `session_id`'s terminal attaches; callers gate on `supports(CAP_SESSION_CLIENTS)`.
    async fn list_clients(&self, _session_id: String) -> Result<Vec<SessionClient>, AppFailure> {
        Err(AppFailure::Internal(
            "listing session clients is not supported by this repository".to_string(),
        ))
    }
}

/// Collapsed backend groups per server (`endpoint` is `host:port`); a failed load is empty.
pub trait GroupCollapseRepository: Send + Sync {
    fn load(&self, endpoint: &str) -> Vec<SessionBackend>;

    /// Replaces that server's collapsed set; other servers' entries are kept.
    fn save(&self, endpoint: &str, collapsed: &[SessionBackend]);
}

#[cfg_attr(not(target_arch = "wasm32"), clean_signals::async_trait)]
#[cfg_attr(target_arch = "wasm32", clean_signals::async_trait(?Send))]
pub trait RecencyRepository: Send + Sync {
    async fn load(&self, endpoint: &str) -> Vec<SessionRecency>;

    async fn touch(&self, endpoint: &str, session_id: &str, now_ms: u64);

    async fn forget(&self, endpoint: &str, session_id: &str);

    async fn rename(&self, endpoint: &str, from: &str, to: &str);

    async fn remove(&self, endpoint: &str);

    async fn clear(&self);
}
