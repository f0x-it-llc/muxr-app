//! The workbench's key bar (frame 07), built from the phone rail's parts (`KeyView`, the nub with
//! its paging strip, the seam's latch and byte tables) on one horizontally scrolling band, so a key
//! sends what the rail's does. Like the other bars its slot is always mounted.

use std::rc::Rc;

use frust::authoring::Toggled;
use frust::authoring::text::{FontWeight, TextStyle};
use frust::{
    Align, Alignment, AnyView, Axis, Color, CrossAxisAlignment, EdgeInsets, Either, FlexView,
    GestureDetector, Get, GetUntracked, IconSource, Padding, RwSignal, ScrollAxis, Set, SizedBox,
    Theme, View, any, colored_box, column, container, flexible, icon, icons, inflexible,
    item_strip, semantics, text,
};

use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme};

use super::keybar::{band_backdrop_over, keyboard_inset};
use super::keyrail::{KeyRail, KeyView, NUB_SLOT, Press, nub_with_strip, tick_sent};
use super::term::chip::system_clipboard_source;
use super::term::{BarKey, InputSeam, LatchState, Modifier, RailKey};
use super::widgets::card::CardInk;

pub const CAP_HEIGHT: f64 = 42.0;
pub const CAP_MIN_WIDTH: f64 = 46.0;
const CAP_RADIUS: f64 = 9.0;
const CAP_PAD_X: f64 = 10.0;
const MAIN_SIZE: f32 = 12.5;
const SUB_SIZE: f32 = 9.0;
const MAIN_ADVANCE: f64 = 0.6 * MAIN_SIZE as f64;
const SUB_ADVANCE: f64 = 0.6 * SUB_SIZE as f64;
const BAND_PAD_X: f64 = 10.0;
const BAND_PAD_Y: f64 = 3.0;
const KEY_GAP: f64 = 6.0;
const SEPARATOR_HEIGHT: f64 = 28.0;
const SEPARATOR_MARGIN: f64 = 4.0;
const HIDE_ICON: f64 = 18.0;
pub const EXIT_IMMERSIVE_KEY: &str = "Exit immersive mode";
/// The band without the keyboard's inset under it.
pub const BAR_HEIGHT: f64 = NUB_SLOT + 2.0 * BAND_PAD_Y;

/// The window's foot under the page that the keyboard already covers: the status line's 28 px
/// (pinned by a stage test against the real status line) plus the home inset the caller adds.
pub const STAGE_FOOT: f64 = 28.0;

/// The control shortcuts, `(letter, word)`: each sends Ctrl and that letter.
pub const SHORTCUTS: [(char, &str); 8] = [
    ('c', "stop"),
    ('d', "exit"),
    ('r', "hist"),
    ('l', "clear"),
    ('z', "bg"),
    ('a', "home"),
    ('e', "end"),
    ('w', "word"),
];

/// A keyboard with a chevron under it, outline only.
const HIDE_KEYBOARD: IconSource = IconSource {
    d: "M 4 5 H 20 Q 22 5 22 7 V 15 Q 22 17 20 17 H 4 Q 2 17 2 15 V 7 Q 2 5 4 5 Z \
        M 4 7 V 15 H 20 V 7 Z M 7 12 H 17 V 13.6 H 7 Z M 9 18.4 L 12 21 L 15 18.4 L \
        14 17.6 L 12 19.4 L 10 17.6 Z",
    design: 24.0,
};

/// What the host knows about the page the bar stands under.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarSpec {
    /// The status line's key-bar toggle.
    pub toggled_on: bool,
    /// `false` while the page has no pane to type into.
    pub available: bool,
    /// Chrome beneath the page, in px; see [`STAGE_FOOT`].
    pub lap: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Rest,
    Once,
    Locked,
    On,
}

impl Look {
    fn of(state: LatchState) -> Self {
        match state {
            LatchState::Off => Look::Rest,
            LatchState::Once => Look::Once,
            LatchState::Locked => Look::Locked,
        }
    }

    fn toggled(self) -> Toggled {
        match self {
            Look::Rest => Toggled::False,
            Look::Once | Look::On => Toggled::True,
            Look::Locked => Toggled::Mixed,
        }
    }

    fn sub(self) -> Option<&'static str> {
        match self {
            Look::Once => Some("latched"),
            Look::Locked => Some("locked"),
            _ => None,
        }
    }
}

struct Cap {
    name: &'static str,
    main: String,
    sub: Option<&'static str>,
    look: Look,
    latch: bool,
    danger: bool,
}

impl Cap {
    fn new(name: &'static str, main: impl Into<String>) -> Self {
        Self {
            name,
            main: main.into(),
            sub: None,
            look: Look::Rest,
            latch: false,
            danger: false,
        }
    }

    fn sub(mut self, sub: &'static str) -> Self {
        self.sub = Some(sub);
        self
    }

    fn latched(mut self, look: Look) -> Self {
        self.look = look;
        self.latch = true;
        self.sub = self.sub.or(look.sub());
        self
    }

    fn width(&self) -> f64 {
        let main = self.main.chars().count() as f64 * MAIN_ADVANCE;
        let sub = self
            .sub
            .map_or(0.0, |s| s.chars().count() as f64 * SUB_ADVANCE);
        (main.max(sub) + 2.0 * CAP_PAD_X).max(CAP_MIN_WIDTH)
    }
}

struct Kit<'a> {
    theme: Theme,
    colors: Palette,
    seam: &'a InputSeam,
    keyboard_down: bool,
}

impl Kit<'_> {
    fn style(&self, size: f32, weight: FontWeight, color: Color) -> TextStyle {
        self.theme
            .type_scale
            .label_large
            .clone()
            .with_size(size)
            .with_weight(weight)
            .with_color(color)
    }

    /// Fill, border and ink.
    fn inks(&self, look: Look, danger: bool) -> (Color, Color, Color) {
        let colors = &self.colors;
        match look {
            Look::Rest if danger => (colors.raised, colors.error.with_alpha(0.35), colors.error),
            Look::Rest => (colors.raised, colors.outline, colors.fg),
            Look::Once | Look::On => (colors.selected, colors.on_selected, colors.on_selected),
            Look::Locked => (colors.on_selected, colors.on_selected, colors.surface),
        }
    }

    fn face<State: 'static>(&self, cap: &Cap) -> AnyView<State> {
        let (fill, border, ink) = self.inks(cap.look, cap.danger);
        let sub_ink = match cap.look {
            Look::Rest => self.colors.fg_muted,
            _ => ink,
        };
        let mut lines = column()
            .child(text(cap.main.clone()).style(self.style(MAIN_SIZE, FontWeight::MEDIUM, ink)))
            .cross_axis(CrossAxisAlignment::Center);
        if let Some(sub) = cap.sub {
            lines =
                lines.child(text(sub).style(self.style(SUB_SIZE, FontWeight::REGULAR, sub_ink)));
        }
        any(container(Align(Alignment::CENTER, lines))
            .fill(fill)
            .border(border, HAIRLINE)
            .radius(CAP_RADIUS))
    }

    fn key<State: 'static>(&self, cap: Cap, tap: Press) -> AnyView<State> {
        let face = self.face(&cap);
        let width = cap.width();
        let key = KeyView {
            name: cap.name,
            toggled: cap.latch.then(|| cap.look.toggled()),
            expanded: None,
            face,
            seam: self.seam.clone(),
            keyboard_down: self.keyboard_down,
            tap,
            lift: None,
            swipe: None,
        };
        any(SizedBox::<State>(Some(width), Some(CAP_HEIGHT)).child(key))
    }

    fn separator<State: 'static>(&self) -> AnyView<State> {
        any(Padding(
            EdgeInsets::symmetric(SEPARATOR_MARGIN, 0.0),
            colored_box::<State>()
                .size(HAIRLINE, SEPARATOR_HEIGHT)
                .fill(self.colors.outline),
        ))
    }

    fn bar_key(&self, key: BarKey) -> Press {
        let seam = self.seam.clone();
        Rc::new(move || {
            tick_sent(seam.press_bar_key(key).as_ref());
        })
    }

    fn latch(&self, modifier: Modifier) -> Press {
        let seam = self.seam.clone();
        Rc::new(move || {
            tick_sent(seam.cycle_latch(modifier).as_ref());
        })
    }

    fn chord(&self, letter: char) -> Press {
        let seam = self.seam.clone();
        Rc::new(move || {
            tick_sent(seam.press_rail_key(RailKey::Chord(letter)).as_ref());
        })
    }

    fn paste(&self) -> Press {
        let seam = self.seam.clone();
        let source = system_clipboard_source();
        Rc::new(move || {
            if let Some(clip) = source() {
                tick_sent(seam.paste(&clip).as_ref());
            }
        })
    }

    /// Never claims focus: an unclaimed press blurs the grid, which is what closes the keyboard.
    fn hide_keyboard<State: 'static>(&self) -> AnyView<State> {
        self.icon_key(
            HIDE_KEYBOARD,
            "Hide keyboard",
            Rc::new(|_state: &mut State| {}),
        )
    }

    fn icon_key<State: 'static>(
        &self,
        glyph: IconSource,
        label: &'static str,
        tap: ExitPress<State>,
    ) -> AnyView<State> {
        let face = container(Align(
            Alignment::CENTER,
            icon(glyph).size(HIDE_ICON).color(self.colors.fg_muted),
        ))
        .fill(self.colors.raised)
        .border(self.colors.outline, HAIRLINE)
        .radius(CAP_RADIUS);
        let button = SizedBox::<State>(Some(CAP_MIN_WIDTH), Some(CAP_HEIGHT))
            .child(GestureDetector::<State, _>(face).on_tap(move |state: &mut State| tap(state)));
        any(semantics(button).label(label).button())
    }
}

/// A press on the page's own state, as leaving immersive is.
pub type ExitPress<State> = Rc<dyn Fn(&mut State)>;

/// Reads `seam.revision` and `fn_row` tracked. Hidden, it keeps only the keyboard's inset so the
/// grid stays above the keyboard; a read-only seam never shows it. `exit` is the immersive page's
/// way out, pinned at the trailing end.
pub fn workbench_key_bar<State: 'static>(
    spec: BarSpec,
    fn_row: RwSignal<bool>,
    seam: &InputSeam,
    rail: &KeyRail,
    exit: Option<ExitPress<State>>,
) -> impl View<State> + use<State> {
    let _revision = seam.revision.get();
    let fn_open = fn_row.get();
    let keyboard_up = keyboard_inset() > 0.0;
    let shown = spec.available && !seam.read_only() && (keyboard_up || spec.toggled_on);
    if !shown {
        return Either::Left(SizedBox::<State>(
            None,
            Some((keyboard_inset() - spec.lap).max(0.0)),
        ));
    }

    let theme = active_theme();
    let kit = Kit {
        colors: Palette::from_theme(&theme),
        theme,
        seam,
        keyboard_down: !keyboard_up,
    };
    let latch = seam.latch();
    let mut items: Vec<AnyView<State>> = Vec::with_capacity(32);
    items.push(kit.key(Cap::new("Escape", "esc"), kit.bar_key(BarKey::Esc)));
    items.push(kit.key(
        Cap::new("Control", "ctrl").latched(Look::of(latch.ctrl)),
        kit.latch(Modifier::Ctrl),
    ));
    items.push(kit.key(
        Cap::new("Alt", "alt").latched(Look::of(latch.alt)),
        kit.latch(Modifier::Alt),
    ));
    items.push(kit.key(Cap::new("Tab", "tab"), kit.bar_key(BarKey::Tab)));
    items.push(kit.key(
        Cap::new("Shift", "shift").latched(if latch.shift { Look::Once } else { Look::Rest }),
        kit.latch(Modifier::Shift),
    ));
    items.push(kit.separator());
    items.push(nub_with_strip(
        seam,
        rail,
        &kit.theme,
        BAND_PAD_Y,
        kit.keyboard_down,
    ));
    items.push(kit.separator());

    let toggle = Rc::new(move || {
        crate::ui::feedback::tick();
        fn_row.set(!fn_row.get_untracked());
    });
    let fn_look = if fn_open { Look::On } else { Look::Rest };
    items.push(kit.key(Cap::new("Function keys", "fn").latched(fn_look), toggle));
    if fn_open {
        for n in 1..=12u8 {
            let name: &'static str = FN_NAMES[usize::from(n) - 1];
            items.push(kit.key(Cap::new(name, format!("F{n}")), kit.bar_key(BarKey::F(n))));
        }
    } else {
        for (letter, word) in SHORTCUTS {
            let label = format!("^{}", letter.to_ascii_uppercase());
            let cap = Cap::new(shortcut_name(letter), label).sub(word);
            items.push(kit.key(cap, kit.chord(letter)));
        }
    }
    items.push(kit.separator());
    items.push(kit.key(Cap::new("Paste", "paste"), kit.paste()));

    let strip = item_strip(items.into_iter().enumerate())
        .axis(ScrollAxis::Horizontal)
        .gap(KEY_GAP)
        .hug_cross(true);
    let mut line = vec![flexible(1, strip)];
    if let Some(exit) = exit {
        line.push(inflexible(SizedBox::<State>(Some(KEY_GAP), None)));
        line.push(inflexible(kit.icon_key(
            icons::FULLSCREEN_EXIT,
            EXIT_IMMERSIVE_KEY,
            exit,
        )));
    }
    if keyboard_up {
        line.push(inflexible(SizedBox::<State>(Some(KEY_GAP), None)));
        line.push(inflexible(kit.hide_keyboard()));
    }
    let row = FlexView::new(Axis::Horizontal, line).cross_axis(CrossAxisAlignment::Center);
    let ink = CardInk::from_theme(&kit.theme);
    Either::Right(band_backdrop_over(
        &ink, BAND_PAD_X, BAND_PAD_Y, spec.lap, row,
    ))
}

const FN_NAMES: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

fn shortcut_name(letter: char) -> &'static str {
    match letter {
        'c' => "Control C, stop",
        'd' => "Control D, exit",
        'r' => "Control R, history",
        'l' => "Control L, clear",
        'z' => "Control Z, background",
        'a' => "Control A, line start",
        'e' => "Control E, line end",
        _ => "Control W, delete word",
    }
}
