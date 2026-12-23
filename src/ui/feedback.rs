//! The one gate for screen haptics. The settings feature publishes its two switches here, so a
//! caller never reads preferences itself.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::LocalKey;

use frust::HapticFeedback;

static TOUCH: AtomicBool = AtomicBool::new(true);
static BELL: AtomicBool = AtomicBool::new(true);

thread_local! {
    /// Per-thread, as are the switches a recording thread reads, so one test never affects another.
    static RECORDED: RefCell<Option<Vec<HapticFeedback>>> = const { RefCell::new(None) };
    static THREAD_TOUCH: Cell<bool> = const { Cell::new(true) };
    static THREAD_BELL: Cell<bool> = const { Cell::new(true) };
}

pub fn set_feedback(touch: bool, bell: bool) {
    TOUCH.store(touch, Ordering::Relaxed);
    BELL.store(bell, Ordering::Relaxed);
    THREAD_TOUCH.set(touch);
    THREAD_BELL.set(bell);
}

/// A selection moving: a key or a tab change.
pub fn tick() {
    fire(&TOUCH, &THREAD_TOUCH, HapticFeedback::Selection);
}

pub fn confirm() {
    fire(&TOUCH, &THREAD_TOUCH, HapticFeedback::Light);
}

pub fn attention() {
    fire(&TOUCH, &THREAD_TOUCH, HapticFeedback::Warning);
}

/// A terminal bell, gated by the bell switch rather than the touch one.
pub fn bell() {
    fire(&BELL, &THREAD_BELL, HapticFeedback::Warning);
}

/// Records this thread's effects instead of performing them; calling again clears the record.
pub fn use_recording_feedback_for_tests() {
    RECORDED.with_borrow_mut(|record| *record = Some(Vec::new()));
}

pub fn recorded_feedback_for_tests() -> Vec<HapticFeedback> {
    RECORDED.with_borrow(|record| record.clone().unwrap_or_default())
}

fn fire(gate: &AtomicBool, thread_gate: &'static LocalKey<Cell<bool>>, effect: HapticFeedback) {
    let recording = RECORDED.with_borrow_mut(|record| {
        let Some(effects) = record.as_mut() else {
            return false;
        };
        if thread_gate.get() {
            effects.push(effect);
        }
        true
    });
    if !recording && gate.load(Ordering::Relaxed) {
        frust::perform_haptic(effect);
    }
}
