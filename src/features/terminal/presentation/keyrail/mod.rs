//! The phone's key rail: esc / ctrl / alt / tab with swipe-up alternates, a slot for the arrow
//! nub, the context and mux keys, and the rows and mux panel floating over the terminal above
//! them. Like the tablet bar, its slot is always mounted.

mod band;
mod floats;
mod icons;
mod key;
mod mux_panel;
mod nub;

use std::cell::Cell;
use std::rc::Rc;

use frust::{Either, Get, GetUntracked, RwSignal, Set, SizedBox, View};

use crate::ui::{feedback, spacing};

use super::pages::Actions;
use super::term::{Emission, InputSeam, echo_label};

pub use floats::{
    CHIP_HEIGHT, CHORD_CHIP_MIN_WIDTH, ECHO_TIMEOUT, EDITOR_CHIP_MIN_WIDTH, PILL_HEIGHT, PILL_LIFT,
    ROW_LIFT,
};
pub use icons::{
    BACK_TAB_MARK, FLOAT_PANE, MUX_PANES, NEXT_PANE, SHIFT_MARK, SPLIT_DOWN, SPLIT_RIGHT,
};
pub(crate) use key::{KeyView, Press};
pub use mux_panel::{CELL_HEIGHT, PANEL_COLUMNS, PANEL_MARGIN, TAB_CHIP_HEIGHT};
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
    pub mux_open: RwSignal<bool>,
    pub echo: RwSignal<Option<EchoNote>>,
    lifted: Rc<Cell<Option<RailSlot>>>,
    paging: Rc<nub::Paging>,
    /// The editor row's toggle, cleared off the alternate screen; a toggle bumps `editor_turns`.
    editor: Rc<Cell<bool>>,
    editor_turns: RwSignal<u64>,
    floats: Rc<floats::Shared>,
    /// The attached session's verbs; without them the mux key opens no panel.
    mux: Option<Actions>,
    panel: Rc<mux_panel::PanelShared>,
}

impl KeyRail {
    pub fn new() -> Self {
        Self {
            mux_open: RwSignal::new(false),
            echo: RwSignal::new(None),
            lifted: Rc::new(Cell::new(None)),
            paging: Rc::new(nub::Paging::default()),
            editor: Rc::new(Cell::new(false)),
            editor_turns: RwSignal::new(0),
            floats: Rc::default(),
            mux: None,
            panel: Rc::default(),
        }
    }

    pub fn with_mux(mut self, actions: Actions) -> Self {
        self.mux = Some(actions);
        self
    }

    fn close_mux(&self) {
        if self.mux_open.get_untracked() {
            self.mux_open.set(false);
        }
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

/// Reads `seam.revision` and `mux_open` tracked. The host's build must also read the session's
/// `generation`, which is what keeps the context key on the alternate screen's lane.
pub fn key_rail<State: 'static>(
    active: bool,
    seam: &InputSeam,
    rail: &KeyRail,
) -> impl View<State> + use<State> {
    // Read before the early-out, so the subscriptions exist while the rail is hidden.
    let _revision = seam.revision.get();
    let _editor_turns = rail.editor_turns.get();
    let mux_open = rail.mux_open.get();
    if !active {
        rail.close_mux();
        return Either::Left(SizedBox::<State>(None, Some(0.0)));
    }
    Either::Right(band::band(seam, rail, mux_open))
}
