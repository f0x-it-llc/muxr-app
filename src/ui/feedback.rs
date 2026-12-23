//! The one gate for screen haptics. The settings feature publishes its two switches here, so a
//! caller never reads preferences itself.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use frust::HapticFeedback;

static TOUCH: AtomicBool = AtomicBool::new(true);
static BELL: AtomicBool = AtomicBool::new(true);

thread_local! {
    /// Per-thread, so one test's record is not another's.
    static RECORDED: RefCell<Option<Vec<HapticFeedback>>> = const { RefCell::new(None) };
}

pub fn set_feedback(touch: bool, bell: bool) {
    TOUCH.store(touch, Ordering::Relaxed);
    BELL.store(bell, Ordering::Relaxed);
}

/// A selection moving: a key or a tab change.
pub fn tick() {
    fire(&TOUCH, HapticFeedback::Selection);
}

pub fn confirm() {
    fire(&TOUCH, HapticFeedback::Light);
}

pub fn attention() {
    fire(&TOUCH, HapticFeedback::Warning);
}

/// A terminal bell, gated by the bell switch rather than the touch one.
pub fn bell() {
    fire(&BELL, HapticFeedback::Warning);
}

/// Records this thread's effects instead of performing them; calling again clears the record.
pub fn use_recording_feedback_for_tests() {
    RECORDED.with_borrow_mut(|record| *record = Some(Vec::new()));
}

pub fn recorded_feedback_for_tests() -> Vec<HapticFeedback> {
    RECORDED.with_borrow(|record| record.clone().unwrap_or_default())
}

fn fire(gate: &AtomicBool, effect: HapticFeedback) {
    if !gate.load(Ordering::Relaxed) {
        return;
    }
    let recorded = RECORDED.with_borrow_mut(|record| {
        record
            .as_mut()
            .map(|effects| effects.push(effect))
            .is_some()
    });
    if !recorded {
        frust::perform_haptic(effect);
    }
}
