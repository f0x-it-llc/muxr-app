use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use frust::{provide_context, use_context};

use crate::connection::ConnectionController;
use crate::features::servers::di::{use_last_seen, use_servers_controller};
use crate::features::sessions::di::use_mock_sessions_for_tests;
use crate::features::terminal::di::{expect_terminal_repository, use_mock_terminal_for_tests};

pub use crate::features::attention::domain::entities::{
    PanePreview, Peek, PeekRequest, QuickReply, WaitingAgent, WaitingElsewhere, agent_key,
    need_you_label, quick_replies, replies_for, waiting_for,
};
pub use crate::features::attention::presentation::controller::{
    AttentionController, fetches_for_tests,
};
pub use crate::features::attention::presentation::widgets::answer_row::answer_row;
pub use crate::features::attention::presentation::widgets::card::{CardActions, needs_you_card};
pub use crate::features::attention::presentation::widgets::pill::needs_you_pill;
pub use crate::features::attention::presentation::widgets::rows::needs_you_rows;
pub use crate::features::attention::presentation::widgets::sheet::needs_you_body;

static REPLY_FAILURE_MS: AtomicU64 = AtomicU64::new(10_000);

/// How long a failed write hides its pane's replies.
pub fn reply_failure_window_ms() -> u64 {
    REPLY_FAILURE_MS.load(Ordering::Relaxed)
}

pub fn set_reply_failure_window_for_tests(ms: u64) {
    REPLY_FAILURE_MS.store(ms, Ordering::Relaxed);
}

static REPLY_ARM_MS: AtomicU64 = AtomicU64::new(300);

/// A press on a reply key that began sooner than this after the key appeared is ignored.
pub fn reply_arm_window_ms() -> u64 {
    REPLY_ARM_MS.load(Ordering::Relaxed)
}

pub fn set_reply_arm_window_for_tests(ms: u64) {
    REPLY_ARM_MS.store(ms, Ordering::Relaxed);
}

/// Attention has no backend of its own, so this mocks the two it reads through. Must run before
/// their `provide`.
pub fn use_mock_attention_for_tests() {
    use_mock_sessions_for_tests();
    use_mock_terminal_for_tests();
}

/// Needs `terminal::di::provide` and the connection first, and `servers` for the other servers' counts.
pub fn provide() {
    provide_context(Arc::new(AttentionController::new(
        use_context::<Arc<ConnectionController>>(),
        expect_terminal_repository(),
        use_last_seen().zip(use_servers_controller()),
    )));
}

/// Panics before `provide` has run.
pub fn expect_attention_controller() -> Arc<AttentionController> {
    use_context::<Arc<AttentionController>>().expect(
        "expect_attention_controller: features::attention::di::provide() must run first \
         (MuxrApp::init calls it)",
    )
}
