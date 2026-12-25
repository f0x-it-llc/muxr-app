//! The workbench's key bar, two pages of keys built from the phone rail's parts (`KeyView`, the
//! nub with its paging strip, the seam's latch and byte tables), so a key sends what the rail's
//! does. A page too wide for its stage scrolls. Like the other bars its slot is always mounted.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use frust::authoring::text::{FontWeight, TextStyle};
use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, PointerPhase, SemanticsCtx, Size, Toggled, Widget, build_child,
    rebuild_child, route_event_single, teardown_child,
};
use frust::{
    Align, Alignment, AnyView, Axis, Color, CrossAxisAlignment, EdgeInsets, Either, FlexView,
    GestureDetector, Get, GetUntracked, IconSource, Padding, RwSignal, ScrollAxis, Set, SizedBox,
    Theme, View, WindowMetrics, any, colored_box, column, container, flexible, icon, icons,
    inflexible, item_strip, semantics, text, use_context,
};

use crate::features::attention::di::{
    AttentionController, QuickReply, WaitingAgent, reply_arm_window_ms,
};
use crate::ui::feedback;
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
const ANSWER_LABEL: &str = "answer";
/// The main page's numbered caps, the empty ones included; see [`keyed`].
const MAIN_CAPS: usize = 10;
const ANSWER_SIZE: f32 = 11.0;
const ANSWER_FILL_ALPHA: f32 = 0.12;
const ANSWER_BORDER_ALPHA: f32 = 0.5;
const LATCHED_SUB: &str = "latched";
pub const EXIT_IMMERSIVE_KEY: &str = "Exit immersive mode";
pub const MORE_KEY: &str = "More keys";
pub const BACK_KEY: &str = "Back to main keys";
const PASTE_KEY: &str = "Paste";
/// The strip keys of the entries that are not numbered as caps.
const NUB_ID: usize = usize::MAX;
const SEPARATOR_ID: usize = usize::MAX - 1;
const TURN_ID: usize = usize::MAX - 2;
const LABEL_ID: usize = usize::MAX - 3;
/// The band without the keyboard's inset under it.
pub const BAR_HEIGHT: f64 = NUB_SLOT + 2.0 * BAND_PAD_Y;

/// The second page's control shortcuts, `(letter, word)`: each sends Ctrl and that letter.
const SHORTCUTS: [(char, &str); 7] = [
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
    /// The user's key-bar toggle.
    pub toggled_on: bool,
    /// `false` while the page has no pane to type into.
    pub available: bool,
    /// What lies beneath the page, in px, which the keyboard covers first: the home inset.
    pub lap: f64,
}

/// The agent waiting in the pane on screen, whose replies end the main page.
pub struct Answers {
    pub attention: Arc<AttentionController>,
    pub agent: WaitingAgent,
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
            Look::Once => Some(LATCHED_SUB),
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
    answer: bool,
}

impl Cap {
    fn new(name: &'static str, main: impl Into<String>) -> Self {
        Self {
            name,
            main: main.into(),
            sub: None,
            look: Look::Rest,
            latch: false,
            answer: false,
        }
    }

    fn sub(mut self, sub: &'static str) -> Self {
        self.sub = Some(sub);
        self
    }

    fn answer(mut self) -> Self {
        self.answer = true;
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

    /// The width a latch key takes at its widest, so a latch never moves a key off the page.
    fn widest(&self) -> f64 {
        let latched = LATCHED_SUB.chars().count() as f64 * SUB_ADVANCE + 2.0 * CAP_PAD_X;
        if self.latch {
            self.width().max(latched)
        } else {
            self.width()
        }
    }
}

/// What a cap's place in the row holds.
#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Key,
    /// A reply key, deaf to a press that began before it was armed.
    Answer,
    /// Nothing to see or press; it keeps a number, and any focus, for the cap that left it.
    Empty,
}

/// Every cap's wrapper, one widget type, so a number can pass between a key and a reply key.
struct CapView<State: 'static> {
    slot: Slot,
    key: AnyView<State>,
}

struct CapWidget {
    slot: Slot,
    key: ChildPod,
    /// When this widget became a reply key.
    since: Option<Instant>,
    /// The `since` the press under way found armed.
    armed_press: Option<Instant>,
}

impl<State: 'static> View<State> for CapView<State> {
    type Element = CapWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> CapWidget {
        CapWidget {
            slot: self.slot,
            key: build_child(&self.key, ctx),
            since: (self.slot == Slot::Answer).then(Instant::now),
            armed_press: None,
        }
    }

    fn rebuild(&self, prev: &Self, element: &mut CapWidget, ctx: &mut BuildCtx<'_>) -> ChangeFlags {
        let mut flags = rebuild_child(&prev.key, &self.key, &mut element.key, ctx);
        if element.slot != self.slot {
            element.slot = self.slot;
            element.since = (self.slot == Slot::Answer).then(Instant::now);
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut CapWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.key, &mut element.key, ctx);
    }
}

impl CapWidget {
    fn armed(&self) -> Option<Instant> {
        let window = Duration::from_millis(reply_arm_window_ms());
        self.since.filter(|since| since.elapsed() >= window)
    }

    /// Whether the press under way may count. A reply key takes only one that began once it was
    /// armed, so not one that began on the key this widget was before.
    fn counts(&self) -> bool {
        self.since.is_none() || self.armed_press == self.since
    }
}

impl Widget for CapWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.key.layout_child(ctx, bc);
        self.key.set_origin(Point::ZERO);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        if self.slot != Slot::Empty {
            self.key.paint_child(ctx, scene);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        if let InputEvent::Pointer(pointer) = event {
            match pointer.phase {
                PointerPhase::Down => self.armed_press = self.armed(),
                PointerPhase::Up if !self.counts() => {
                    let mut cancel = *pointer;
                    cancel.phase = PointerPhase::Cancel;
                    return route_event_single(&mut self.key, ctx, &InputEvent::Pointer(cancel));
                }
                _ => {}
            }
        }
        route_event_single(&mut self.key, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        if self.slot != Slot::Empty {
            self.key.semantics_child(ctx);
        }
    }
}

/// One entry of the row.
struct Item<State: 'static> {
    /// The strip key of an entry that is not a cap; see [`keyed`].
    fixed: Option<usize>,
    name: &'static str,
    width: f64,
    view: AnyView<State>,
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
    fn inks(&self, look: Look, answer: bool) -> (Color, Color, Color) {
        let colors = &self.colors;
        match look {
            Look::Rest if answer => (
                colors.warning.with_alpha(ANSWER_FILL_ALPHA),
                colors.warning.with_alpha(ANSWER_BORDER_ALPHA),
                colors.warning,
            ),
            Look::Rest => (colors.raised, colors.outline, colors.fg),
            Look::Once | Look::On => (colors.selected, colors.on_selected, colors.on_selected),
            Look::Locked => (colors.on_selected, colors.on_selected, colors.surface),
        }
    }

    fn face<State: 'static>(&self, cap: &Cap) -> AnyView<State> {
        let (fill, border, ink) = self.inks(cap.look, cap.answer);
        let sub_ink = match cap.look {
            Look::Rest => self.colors.fg_muted,
            _ => ink,
        };
        let weight = if cap.answer {
            FontWeight::BOLD
        } else {
            FontWeight::MEDIUM
        };
        let mut lines = column()
            .child(text(cap.main.clone()).style(self.style(MAIN_SIZE, weight, ink)))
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

    fn key<State: 'static>(&self, cap: Cap, tap: Press) -> Item<State> {
        let face = self.face(&cap);
        let toggled = cap.latch.then(|| cap.look.toggled());
        let slot = if cap.answer { Slot::Answer } else { Slot::Key };
        let mut item = self.cap_item(cap.name, cap.width(), slot, toggled, face, tap);
        item.width = cap.widest();
        item
    }

    fn cap_item<State: 'static>(
        &self,
        name: &'static str,
        width: f64,
        slot: Slot,
        toggled: Option<Toggled>,
        face: AnyView<State>,
        tap: Press,
    ) -> Item<State> {
        let key = KeyView {
            name,
            toggled,
            expanded: None,
            face,
            seam: self.seam.clone(),
            keyboard_down: self.keyboard_down,
            tap,
            lift: None,
            swipe: None,
        };
        Item {
            fixed: None,
            name,
            width,
            view: any(
                SizedBox::<State>(Some(width), Some(CAP_HEIGHT)).child(CapView {
                    slot,
                    key: any(key),
                }),
            ),
        }
    }

    fn empty<State: 'static>(&self) -> Item<State> {
        let face = any(SizedBox::<State>(Some(0.0), Some(0.0)));
        self.cap_item("", 0.0, Slot::Empty, None, face, Rc::new(|| {}))
    }

    /// The keys between the two pages. Both share one item, so the pressed key stays focused.
    fn turn<State: 'static>(&self, more: RwSignal<bool>) -> Item<State> {
        let back = more.get_untracked();
        let tap: Press = Rc::new(move || {
            feedback::tick();
            more.set(!more.get_untracked());
        });
        let mut item = if back {
            let face = container(Align(
                Alignment::CENTER,
                icon(icons::CHEVRON_LEFT)
                    .size(HIDE_ICON)
                    .color(self.colors.fg_muted),
            ))
            .fill(self.colors.raised)
            .border(self.colors.outline, HAIRLINE)
            .radius(CAP_RADIUS);
            self.cap_item(BACK_KEY, CAP_MIN_WIDTH, Slot::Key, None, any(face), tap)
        } else {
            self.key(Cap::new(MORE_KEY, "more"), tap)
        };
        item.fixed = Some(TURN_ID);
        item
    }

    fn separator<State: 'static>(&self) -> Item<State> {
        Item {
            fixed: Some(SEPARATOR_ID),
            name: "",
            width: HAIRLINE + 2.0 * SEPARATOR_MARGIN,
            view: any(Padding(
                EdgeInsets::symmetric(SEPARATOR_MARGIN, 0.0),
                colored_box::<State>()
                    .size(HAIRLINE, SEPARATOR_HEIGHT)
                    .fill(self.colors.outline),
            )),
        }
    }

    fn answer_label<State: 'static>(&self) -> Item<State> {
        let style = self.style(ANSWER_SIZE, FontWeight::REGULAR, self.colors.warning);
        let width = ANSWER_LABEL.chars().count() as f64 * 0.6 * f64::from(ANSWER_SIZE);
        let word = Align(Alignment::CENTER, text(ANSWER_LABEL).style(style));
        Item {
            fixed: Some(LABEL_ID),
            name: "",
            width,
            view: any(SizedBox::<State>(Some(width), Some(CAP_HEIGHT)).child(word)),
        }
    }

    /// A separator, the label and the reply keys; nothing for an agent that takes none.
    fn answer_keys<State: 'static>(&self, answers: Answers) -> Vec<Item<State>> {
        let replies = answers.agent.answers();
        if replies.is_empty() {
            return Vec::new();
        }
        let mut items = vec![self.separator(), self.answer_label()];
        for reply in replies {
            let (attention, agent) = (Arc::clone(&answers.attention), answers.agent.clone());
            let tap: Press = Rc::new(move || {
                feedback::confirm();
                attention.reply(&agent, reply);
            });
            let cap = Cap::new(reply_name(reply), reply.label).answer();
            items.push(self.key(cap, tap));
        }
        items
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
            Rc::new(|_state: &mut State| feedback::tick()),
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

/// Reads `seam.revision`, `fn_row` and `more` tracked. Hidden, it keeps only the keyboard's inset
/// so the grid stays above the keyboard; a read-only seam never shows it. `more` picks the second
/// page, `answers` ends the main one and `exit` is the immersive page's way out, pinned at the
/// trailing end. A main page too wide for the window moves paste to the second.
pub fn workbench_key_bar<State: 'static>(
    spec: BarSpec,
    fn_row: RwSignal<bool>,
    more: RwSignal<bool>,
    seam: &InputSeam,
    rail: &KeyRail,
    answers: Option<Answers>,
    exit: Option<ExitPress<State>>,
) -> impl View<State> + use<State> {
    let _revision = seam.revision.get();
    let fn_open = fn_row.get();
    let second = more.get();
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
    let trailing = [exit.is_some(), keyboard_up]
        .into_iter()
        .filter(|shown| *shown)
        .count() as f64
        * (KEY_GAP + CAP_MIN_WIDTH);
    let mut main = main_page(&kit, rail, more, answers);
    let needed = main.iter().map(|item| item.width).sum::<f64>()
        + KEY_GAP * (main.len() - 1) as f64
        + trailing
        + 2.0 * BAND_PAD_X;
    let paste_moves =
        use_context::<WindowMetrics>().is_some_and(|window| needed > window.size.width);
    if paste_moves {
        main.retain(|item| item.name != PASTE_KEY);
    }
    let items = if second {
        second_page(&kit, fn_row, fn_open, more, paste_moves)
    } else {
        // The nub and the turn key are not numbered.
        let caps = main.iter().filter(|item| item.fixed.is_none()).count();
        main.extend((caps..MAIN_CAPS).map(|_| kit.empty()));
        main
    };

    let strip = item_strip(keyed(items))
        .axis(ScrollAxis::Horizontal)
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

fn main_page<State: 'static>(
    kit: &Kit<'_>,
    rail: &KeyRail,
    more: RwSignal<bool>,
    answers: Option<Answers>,
) -> Vec<Item<State>> {
    let latch = kit.seam.latch();
    let mut items = vec![kit.key(Cap::new("Escape", "esc"), kit.bar_key(BarKey::Esc))];
    items.push(kit.key(
        Cap::new("Control", "ctrl").latched(Look::of(latch.ctrl)),
        kit.latch(Modifier::Ctrl),
    ));
    items.push(kit.key(
        Cap::new("Alt", "alt").latched(Look::of(latch.alt)),
        kit.latch(Modifier::Alt),
    ));
    items.push(kit.key(Cap::new("Tab", "tab"), kit.bar_key(BarKey::Tab)));
    items.push(Item {
        fixed: Some(NUB_ID),
        name: "",
        width: NUB_SLOT,
        view: nub_with_strip(kit.seam, rail, &kit.theme, BAND_PAD_Y, kit.keyboard_down),
    });
    items.push(kit.key(Cap::new("Control C, stop", "^C"), kit.chord('c')));
    items.push(kit.key(Cap::new(PASTE_KEY, "paste"), kit.paste()));
    items.push(kit.turn(more));
    items.extend(answers.into_iter().flat_map(|a| kit.answer_keys(a)));
    items
}

fn second_page<State: 'static>(
    kit: &Kit<'_>,
    fn_row: RwSignal<bool>,
    fn_open: bool,
    more: RwSignal<bool>,
    paste: bool,
) -> Vec<Item<State>> {
    let mut items = vec![kit.turn(more)];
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
    let shift = if kit.seam.latch().shift {
        Look::Once
    } else {
        Look::Rest
    };
    items.push(kit.key(
        Cap::new("Shift", "shift").latched(shift),
        kit.latch(Modifier::Shift),
    ));
    let toggle: Press = Rc::new(move || {
        feedback::tick();
        fn_row.set(!fn_row.get_untracked());
    });
    let fn_look = if fn_open { Look::On } else { Look::Rest };
    items.push(kit.key(Cap::new("Function keys", "fn").latched(fn_look), toggle));
    if paste {
        items.push(kit.key(Cap::new(PASTE_KEY, "paste"), kit.paste()));
    }
    items
}

/// Numbers the caps in row order, so a cap's widget passes to whichever cap takes its number. The
/// pressed key holds the focus the keyboard stands on, and an answered key leaves the row. The gap
/// rides each shown item, so an empty one takes no width.
fn keyed<State: 'static>(items: Vec<Item<State>>) -> impl Iterator<Item = (usize, AnyView<State>)> {
    let mut caps = 0;
    items.into_iter().enumerate().map(move |(index, item)| {
        let key = item.fixed.unwrap_or_else(|| {
            caps += 1;
            caps
        });
        let left = if index > 0 && item.width > 0.0 {
            KEY_GAP
        } else {
            0.0
        };
        let gap = EdgeInsets {
            left,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        };
        (key, any(Padding(gap, item.view)))
    })
}

fn reply_name(reply: QuickReply) -> &'static str {
    match reply.label {
        "1" => "Send 1",
        "2" => "Send 2",
        "3" => "Send 3",
        "y" => "Send y",
        "n" => "Send n",
        _ => "Send esc",
    }
}

const FN_NAMES: [&str; 12] = [
    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

fn shortcut_name(letter: char) -> &'static str {
    match letter {
        'd' => "Control D, exit",
        'r' => "Control R, history",
        'l' => "Control L, clear",
        'z' => "Control Z, background",
        'a' => "Control A, line start",
        'e' => "Control E, line end",
        _ => "Control W, delete word",
    }
}
