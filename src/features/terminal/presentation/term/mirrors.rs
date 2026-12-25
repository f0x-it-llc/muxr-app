//! How a read-only mirror looks on the stage: quieter than the attach, and for the first moments
//! a session shows one, saying that a tap types there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use frust::FrameTime;

use crate::features::terminal::di::{
    AttachedViewEvent, AttachedViewSubscription, subscribe_attached_view,
};

pub const WATCHING_HINT: &str = "watching \u{b7} tap to type here";
pub const MIRROR_OPACITY: f32 = 0.85;
pub const HINT_HOLD: Duration = Duration::from_secs(4);
pub const HINT_FADE: Duration = Duration::from_millis(300);

thread_local! {
    static ATTACHED: RefCell<String> = const { RefCell::new(String::new()) };
    /// When each session first showed a mirror.
    static SHOWN: RefCell<HashMap<String, FrameTime>> = RefCell::new(HashMap::new());
    static WATCH: RefCell<Option<AttachedViewSubscription>> = const { RefCell::new(None) };
}

/// Keeps track of the attached session from now on. Call before the page first publishes.
pub(super) fn follow_attached_session() {
    WATCH.with(|watch| {
        watch.borrow_mut().get_or_insert_with(|| {
            subscribe_attached_view(|event| {
                if let AttachedViewEvent::Attached(view) = event {
                    ATTACHED.with(|attached| *attached.borrow_mut() = view.session_id);
                }
            })
        });
    });
}

/// The hint on a mirror painted at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hint {
    pub alpha: f32,
    /// How long it still holds as it is; zero while it fades.
    pub holds_for: Duration,
}

/// `None` once the attached session has had its hint. The first call for a session starts it.
pub(super) fn hint_at(now: FrameTime) -> Option<Hint> {
    let session = ATTACHED.with(|attached| attached.borrow().clone());
    let since = SHOWN.with(|shown| *shown.borrow_mut().entry(session).or_insert(now));
    hint_aged(now.saturating_sub(since))
}

fn hint_aged(age: Duration) -> Option<Hint> {
    let holds_for = HINT_HOLD.saturating_sub(age);
    let faded = age.saturating_sub(HINT_HOLD).as_secs_f32() / HINT_FADE.as_secs_f32();
    (faded < 1.0).then_some(Hint {
        alpha: 1.0 - faded,
        holds_for,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> FrameTime {
        FrameTime::from_nanos(secs * 1_000_000_000)
    }

    fn attached(session: &str) {
        ATTACHED.with(|attached| *attached.borrow_mut() = session.to_string());
    }

    #[test]
    fn each_session_has_its_hint_once() {
        attached("herdr:one");
        assert_eq!(hint_at(at(1)).map(|hint| hint.alpha), Some(1.0));
        assert!(hint_at(at(6)).is_none());

        attached("herdr:two");
        assert!(hint_at(at(7)).is_some(), "another session");

        attached("herdr:one");
        assert!(hint_at(at(8)).is_none(), "not again");
    }

    #[test]
    fn the_hint_holds_and_then_fades_out() {
        let held = hint_aged(Duration::from_secs(1)).expect("held");
        assert_eq!((held.alpha, held.holds_for), (1.0, Duration::from_secs(3)));
        let fading = hint_aged(HINT_HOLD + HINT_FADE / 2).expect("fading");
        assert!(fading.alpha > 0.4 && fading.alpha < 0.6);
        assert_eq!(fading.holds_for, Duration::ZERO);
        assert!(hint_aged(HINT_HOLD + HINT_FADE).is_none());
    }
}
