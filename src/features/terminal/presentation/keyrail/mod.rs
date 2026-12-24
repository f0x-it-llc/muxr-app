//! The phone's key rail: esc / ctrl / alt / tab with swipe-up alternates, a slot for the arrow
//! nub, the context and mux keys, and the rows floating over the terminal above them. Like the tablet bar, its slot is always mounted.

mod band;
mod floats;
mod icons;
mod key;
mod nub;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use frust::{
    Either, Get, GetUntracked, RwSignal, Set, SizedBox, View, container, safe_area, semantics,
    spawn_local,
};

use crate::ui::palette::active_theme;
use crate::ui::{feedback, spacing};

use super::chrome::dimmed;
use super::widgets::card::CardInk;

use super::pages::Actions;
use super::term::{Emission, InputSeam, echo_label};
use super::widgets::session_sheet::show_session_sheet;

pub use floats::{
    CHIP_HEIGHT, CHORD_CHIP_MIN_WIDTH, ECHO_TIMEOUT, EDITOR_CHIP_MIN_WIDTH, PILL_HEIGHT, PILL_LIFT,
    ROW_LIFT,
};
pub(crate) use icons::{FLOAT_PANE, MUX_PANES, NEXT_PANE, SPLIT_DOWN, SPLIT_RIGHT};
pub(crate) use key::{KeyView, Press};
pub(crate) use nub::nub_with_strip;
pub use nub::{
    DEAD_ZONE, FAR_REACH, FAST_REPEAT, FIRST_REPEAT, HOLD, NUB_HINT, PAGING_KEYS, SLOW_REPEAT,
    STRIP_HINT, repeat_interval,
};

pub const KEY_SIZE: f64 = 44.0;
const CAPSULE_PAD: f64 = 3.0;
pub const GROUP_HEIGHT: f64 = KEY_SIZE + 2.0 * CAPSULE_PAD;
const PAD_Y: f64 = 7.0;
const PAD_X: f64 = spacing::SM;
/// The band without the keyboard inset under it.
pub const RAIL_HEIGHT: f64 = GROUP_HEIGHT + 2.0 * PAD_Y;
pub const NUB_SLOT: f64 = GROUP_HEIGHT;
const KEY_GAP: f64 = spacing::MICRO;
const CAPSULE_RADIUS: f64 = 14.0;
const KEY_RADIUS: f64 = 11.0;
const LABEL_SIZE: f32 = 13.0;
const CORNER_SIZE: f32 = 9.0;
const CORNER_RIGHT: f64 = 7.0;
const CORNER_TOP: f64 = 5.0;
const CORNER_ALPHA: f32 = 0.6;
const LATCH_BORDER: f64 = 1.5;
const UNDERLINE_W: f64 = 16.0;
const UNDERLINE_H: f64 = 2.0;
const UNDERLINE_LIFT: f64 = 5.0;
const CONTEXT_GLYPH: f32 = 13.0;
const CONTEXT_LABEL: f32 = 9.0;
const MUX_ICON: f64 = 20.0;
pub const SWIPE_THRESHOLD: f64 = 18.0;
pub const POP_WIDTH: f64 = 64.0;
pub const POP_HEIGHT: f64 = 90.0;
const POP_RADIUS: f64 = 14.0;
const POP_GLYPH: f32 = 20.0;
const POP_NAME: f32 = 10.0;
const POP_SHADOW_BLUR: f64 = 8.0;
const POP_SHADOW_DROP: f64 = 4.0;
const POP_SHADOW_ALPHA: f32 = 0.4;

const _: () = assert!(RAIL_HEIGHT == 64.0 && GROUP_HEIGHT == 50.0);

/// Touch feedback for a key press the seam accepted.
pub(crate) fn tick_sent(emission: Option<&Emission>) {
    if emission.is_some() {
        feedback::tick();
    }
}

/// The keys a swipe up can lift; the context key only on the alternate screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RailSlot {
    Esc,
    Ctrl,
    Alt,
    Tab,
    Context,
}

/// The latest echo a rail press left; `seq` tells two identical labels in a row apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EchoNote {
    pub label: String,
    pub seq: u64,
}

/// Kept by the host across builds. `lifted` and `paging` are cells, not signals: the pop and the
/// paging strip follow the finger on paint alone, so a gesture never rebuilds the screen.
#[derive(Clone)]
pub struct KeyRail {
    pub echo: RwSignal<Option<EchoNote>>,
    lifted: Rc<Cell<Option<RailSlot>>>,
    paging: Rc<nub::Paging>,
    /// The editor row's toggle, cleared off the alternate screen; a toggle bumps `editor_turns`.
    editor: Rc<Cell<bool>>,
    editor_turns: RwSignal<u64>,
    floats: Rc<floats::Shared>,
    /// The attached session's verbs; without them the mux key opens and switches nothing.
    session: Option<Actions>,
}

impl KeyRail {
    pub fn new() -> Self {
        Self {
            echo: RwSignal::new(None),
            lifted: Rc::new(Cell::new(None)),
            paging: Rc::new(nub::Paging::default()),
            editor: Rc::new(Cell::new(false)),
            editor_turns: RwSignal::new(0),
            floats: Rc::default(),
            session: None,
        }
    }

    pub fn with_session(mut self, actions: Actions) -> Self {
        self.session = Some(actions);
        self
    }

    fn open_sheet(&self) {
        if let Some(actions) = &self.session {
            show_session_sheet(actions);
        }
    }

    /// The mux key's sideways swipe: the next (left) or previous (right) tab, wrapping.
    fn swipe_tab(&self, left: bool) {
        let Some(actions) = &self.session else {
            return;
        };
        let controller = Arc::clone(&actions.controller);
        let tabs = controller.tabs.get_untracked();
        let count = tabs.len();
        if count < 2 {
            return;
        }
        let active = controller.active_tab.get_untracked();
        let at = tabs.iter().position(|tab| tab.key == active).unwrap_or(0);
        let next = &tabs[if left {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        }];
        feedback::tick();
        self.note_echo(format!("tab \u{b7} {}", next.label));
        let key = next.key.clone();
        spawn_local(async move {
            controller.switch_tab(key).await;
        });
    }

    fn toggle_editor_row(&self) {
        self.editor.set(!self.editor.get());
        self.editor_turns.set(self.editor_turns.get_untracked() + 1);
    }

    /// The key whose swipe-up pop is showing.
    pub fn lifted(&self) -> Option<RailSlot> {
        self.lifted.get()
    }

    /// Whether the nub's paging strip is up.
    pub fn paging_open(&self) -> bool {
        self.paging.is_open()
    }

    pub fn note_echo(&self, label: impl Into<String>) {
        let seq = self.echo.get_untracked().map_or(0, |note| note.seq) + 1;
        self.echo.set(Some(EchoNote {
            label: label.into(),
            seq,
        }));
    }

    fn note_sent(&self, emission: Option<&Emission>) {
        if let Some(echo) = emission.and_then(|emission| emission.echo) {
            self.note_echo(echo_label(echo));
        }
    }

    /// [`note_sent`](Self::note_sent) for a tapped key.
    fn key_sent(&self, emission: Option<&Emission>) {
        tick_sent(emission);
        self.note_sent(emission);
    }
}

impl Default for KeyRail {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads `seam.revision` tracked. The host's build must also read the session's
/// `generation`, which is what keeps the context key on the alternate screen's lane.
pub fn key_rail<State: 'static>(
    active: bool,
    seam: &InputSeam,
    rail: &KeyRail,
) -> impl View<State> + use<State> {
    // Read before the early-out, so the subscriptions exist while the rail is hidden.
    let _revision = seam.revision.get();
    let _editor_turns = rail.editor_turns.get();
    if !active {
        return Either::Left(SizedBox::<State>(None, Some(0.0)));
    }
    Either::Right(band::band(seam, rail))
}

const LOCKED_ALPHA: f32 = 0.4;

/// The rail a read-only session sees: mounted with or without the keyboard, faded and inert. With
/// the keyboard down it clears the home indicator itself.
pub(super) fn locked_key_rail<State: 'static>(
    seam: &InputSeam,
    rail: &KeyRail,
) -> impl View<State> + use<State> {
    let ink = CardInk::from_theme(&active_theme());
    let band = safe_area(key_rail(true, seam, rail))
        .top(false)
        .left(false)
        .right(false);
    semantics(dimmed(container(band).fill(ink.head), LOCKED_ALPHA, true)).disabled(true)
}
