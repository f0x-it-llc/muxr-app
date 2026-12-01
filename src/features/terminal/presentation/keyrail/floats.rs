//! The surfaces floating over the terminal's bottom edge: the echo pill, the ctrl chord chips, the
//! alternate screen's editor row and the mux panel. Each is an overlay slot the band owns, so none
//! takes layout height; a floated pod publishes no semantics, so the owner publishes the buttons.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use frust::accesskit;
use frust::authoring::text::{TextContext, TextLayout, TextStyle};
use frust::authoring::{
    Action, BoxConstraints, Brush, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult,
    InputEvent, Key, KeyEvent, LayoutCtx, Modifiers, NamedKey, OverlayAlign, OverlayInput,
    OverlayPlacement, OverlaySide, OverlaySlot, PaintCtx, PaintScene, Point, PointerPhase, Rect,
    Role, RoundedRect, SemanticsCtx, Shape, Size, View, Widget, build_child,
    mark_pending_result_flush, rebuild_child, route_event_single, teardown_child,
};
use frust::input::TOUCH_SLOP;
use frust::{AnyView, FrameTime, GetUntracked, any};

use crate::ui::paint::{HAIRLINE, RADIUS_FULL};
use crate::ui::spacing;

use super::super::term::{
    Echo, InputSeam, LatchState, Modifier, ModifierLatch, RailKey, echo_label,
};
use super::band::typed;
use super::mux_panel::{PANEL_MARGIN, fire};
use super::{Covered, KeyRail};

/// How long a note stays up after the last one.
pub const ECHO_TIMEOUT: Duration = Duration::from_secs(2);
pub const PILL_HEIGHT: f64 = 22.0;
/// The pill's gap above the band, or above a row when one is up.
pub const PILL_LIFT: f64 = spacing::XS;
pub const CHIP_HEIGHT: f64 = 44.0;
/// A row's gap above the band.
pub const ROW_LIFT: f64 = spacing::SM;
pub const CHORD_CHIP_MIN_WIDTH: f64 = 64.0;
pub const EDITOR_CHIP_MIN_WIDTH: f64 = 58.0;
pub(super) const PILL_TEXT: f32 = 10.0;
pub(super) const CHORD_LETTER: f32 = 15.0;
pub(super) const EDITOR_LETTER: f32 = 14.0;
pub(super) const CHIP_WORD: f32 = 11.0;
pub(super) const EDITOR_WASH: f32 = 0.12;
pub(super) const EDITOR_BORDER: f32 = 0.3;
pub(super) const PRESS_WASH: f32 = 0.12;
const PILL_PAD_X: f64 = spacing::MD;
const ROW_PAD_X: f64 = spacing::SM;
const CHIP_GAP: f64 = spacing::XS;
const CHIP_PAD_X: f64 = spacing::MD;
const FACE_GAP: f64 = spacing::XS;
const CHIP_RADIUS: f64 = 12.0;
const PATH_TOLERANCE: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sends {
    Chord(char),
    Typed(&'static str),
    /// Typed, then Enter.
    Line(&'static str),
}

/// One chip: the face it draws, the word beside it and the name a screen reader speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FloatKey {
    face: &'static str,
    word: &'static str,
    name: &'static str,
    sends: Sends,
}

const fn chord(face: &'static str, word: &'static str, name: &'static str, ch: char) -> FloatKey {
    FloatKey {
        face,
        word,
        name,
        sends: Sends::Chord(ch),
    }
}

pub(super) const CHORD_KEYS: [FloatKey; 8] = [
    chord("C", "stop", "Control C, stop", 'c'),
    chord("D", "exit", "Control D, exit", 'd'),
    chord("R", "find", "Control R, find", 'r'),
    chord("L", "clear", "Control L, clear", 'l'),
    chord("Z", "bg", "Control Z, background", 'z'),
    chord("A", "home", "Control A, home", 'a'),
    chord("E", "end", "Control E, end", 'e'),
    chord("W", "word", "Control W, word", 'w'),
];

pub(super) const EDITOR_KEYS: [FloatKey; 7] = [
    FloatKey {
        face: ":w",
        word: "save",
        name: "Save",
        sends: Sends::Line(":w"),
    },
    FloatKey {
        face: "/",
        word: "find",
        name: "Find",
        sends: Sends::Typed("/"),
    },
    FloatKey {
        face: "u",
        word: "undo",
        name: "Undo",
        sends: Sends::Typed("u"),
    },
    chord("^D", "\u{bd} pg", "Half page down", 'd'),
    chord("^U", "\u{bd} pg", "Half page up", 'u'),
    FloatKey {
        face: "gg",
        word: "top",
        name: "Top",
        sends: Sends::Typed("gg"),
    },
    FloatKey {
        face: "G",
        word: "end",
        name: "End",
        sends: Sends::Typed("G"),
    },
];

impl FloatKey {
    /// Typed text goes through the soft keyboard's path, so an armed latch applies to it too.
    fn send(self, seam: &InputSeam, rail: &KeyRail) {
        let text = match self.sends {
            Sends::Chord(ch) => {
                rail.note_sent(seam.press_rail_key(RailKey::Chord(ch)).as_ref());
                return;
            }
            Sends::Typed(text) | Sends::Line(text) => text,
        };
        if seam.read_only() {
            return;
        }
        let mut buffer = [0u8; 4];
        for ch in text.chars() {
            seam.absorb(&typed(ch.encode_utf8(&mut buffer)));
        }
        if matches!(self.sends, Sends::Line(_)) {
            seam.absorb(&InputEvent::Key(KeyEvent {
                key: Key::Named(NamedKey::Enter),
                modifiers: Modifiers::default(),
                repeat: false,
            }));
        }
        rail.note_echo(format!("sent {}", self.face));
    }
}

/// What the owner and its pods share: the pill's shaped label and the chips' window rects.
#[derive(Default)]
pub(super) struct Shared {
    pill: RefCell<Option<Rc<TextLayout>>>,
    chips: RefCell<Vec<Rect>>,
}

/// A sticky label stays while its latch is armed; ctrl wins over alt.
fn sticky_label(latch: ModifierLatch) -> Option<String> {
    [(Modifier::Ctrl, latch.ctrl), (Modifier::Alt, latch.alt)]
        .into_iter()
        .find(|(_, state)| *state != LatchState::Off)
        .map(|(modifier, state)| echo_label(Echo::Latch(modifier, state)))
}

fn later(at: FrameTime, by: Duration) -> FrameTime {
    FrameTime::from_nanos(at.as_nanos().saturating_add(by.as_nanos() as u64))
}

fn above(align: OverlayAlign, offset: f64) -> OverlayPlacement {
    OverlayPlacement::on(OverlaySide::Top)
        .align(align)
        .offset(offset)
        .flip(false)
        .clamp(false)
        .padding(0.0)
}

fn stroke_rounded(scene: &mut dyn PaintScene, at: Point, size: Size, radius: f64, ink: Color) {
    let inset = HAIRLINE / 2.0;
    let radius = radius.min(size.height / 2.0);
    let path = RoundedRect::new(
        inset,
        inset,
        size.width - inset,
        size.height - inset,
        radius - inset,
    )
    .to_path(PATH_TOLERANCE);
    scene.stroke_path(at, &path, HAIRLINE, &Brush::Solid(ink));
}

fn bounds(rect: &Rect) -> accesskit::Rect {
    accesskit::Rect {
        x0: rect.x0,
        y0: rect.y0,
        x1: rect.x1,
        y1: rect.y1,
    }
}

fn draw(scene: &mut dyn PaintScene, layout: &TextLayout, at: Point) {
    for run in layout.to_scene_runs(at) {
        scene.draw_glyph_run(run);
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct RowLook {
    pub fill: Color,
    /// Laid over `fill`, which stays opaque: the row sits over live terminal text.
    pub wash: Option<Color>,
    pub border: Color,
    pub press: Color,
    pub letter: TextStyle,
    pub word: TextStyle,
    pub min_width: f64,
}

#[derive(Clone, PartialEq)]
pub(super) struct PillLook {
    pub fill: Color,
    pub border: Color,
    pub text: TextStyle,
}

/// Wraps the band. Every float is drawn only from paint, so a note, a timeout or a sheet opening
/// over the page needs no rebuild.
pub(super) struct FloatsView<State: 'static> {
    child: AnyView<State>,
    keys: &'static [FloatKey],
    row: Option<AnyView<State>>,
    panel: Option<AnyView<State>>,
    pill: AnyView<State>,
    pill_text: TextStyle,
    seam: InputSeam,
    rail: KeyRail,
}

pub(super) fn floats<State: 'static>(
    child: impl View<State>,
    seam: &InputSeam,
    rail: &KeyRail,
    row: Option<(&'static [FloatKey], RowLook)>,
    panel: Option<AnyView<State>>,
    pill: PillLook,
) -> FloatsView<State> {
    let keys = row.as_ref().map_or(&[][..], |(keys, _)| *keys);
    let row = row.map(|(keys, look)| {
        any(RowView {
            keys,
            look,
            seam: seam.clone(),
            rail: rail.clone(),
        })
    });
    FloatsView {
        child: any(child),
        keys,
        row,
        panel,
        pill: any(PillView {
            fill: pill.fill,
            border: pill.border,
            shared: Rc::clone(&rail.floats),
        }),
        pill_text: pill.text,
        seam: seam.clone(),
        rail: rail.clone(),
    }
}

/// What one of the owner's semantics slots stands for.
#[derive(Clone, Copy)]
enum Published {
    Chip(FloatKey),
    Panel(usize),
}

pub(super) struct FloatsWidget<State: 'static> {
    child: ChildPod,
    row: OverlaySlot<State>,
    panel: OverlaySlot<State>,
    pill: OverlaySlot<State>,
    keys: &'static [FloatKey],
    /// The targets behind this widget's semantics slots, in push order.
    published: RefCell<Vec<Published>>,
    pill_text: TextStyle,
    shaped: Vec<(String, Rc<TextLayout>)>,
    seen: u64,
    until: Option<FrameTime>,
    row_up: bool,
    panel_up: bool,
    /// A sheet or dialog covered the open panel: the next housekeeping pass closes it.
    close_owed: bool,
    seam: InputSeam,
    rail: KeyRail,
}

impl<State: 'static> FloatsWidget<State> {
    /// The latest note and the sticky label: either may be the pill's next text.
    fn wanted(&self) -> [Option<String>; 2] {
        [
            self.rail.echo.get_untracked().map(|note| note.label),
            sticky_label(self.seam.latch()),
        ]
    }

    fn shaped(&self) -> bool {
        self.wanted()
            .iter()
            .flatten()
            .all(|text| self.shaped.iter().any(|(held, _)| held == text))
    }

    fn shape(&mut self, ctx: &mut LayoutCtx) {
        let wanted = self.wanted();
        self.shaped
            .retain(|(held, _)| wanted.iter().flatten().any(|text| text == held));
        for text in wanted.into_iter().flatten() {
            if self.shaped.iter().any(|(held, _)| *held == text) {
                continue;
            }
            let layout = ctx
                .text_context::<TextContext>()
                .layout(&text, &self.pill_text, None);
            self.shaped.push((text, Rc::new(layout)));
        }
    }

    /// Notes are read here, untracked: a fast nub repeat writes many a second, none rebuilds.
    fn pill_text(&mut self, now: FrameTime) -> Option<String> {
        let note = self.rail.echo.get_untracked();
        if let Some(note) = &note
            && note.seq != self.seen
        {
            self.seen = note.seq;
            self.until = Some(later(now, ECHO_TIMEOUT));
        }
        match (self.until, note) {
            (Some(until), Some(note)) if now < until => Some(note.label),
            _ => sticky_label(self.seam.latch()),
        }
    }

    fn click(&self, ctx: &mut EventCtx, event: &InputEvent) -> Option<EventResult> {
        let InputEvent::Semantics(action) = event else {
            return None;
        };
        let slot = ctx.semantics_slot()?;
        let published = self.published.borrow().get(usize::from(slot)).copied();
        if action.action != Action::Click {
            return Some(EventResult::Ignored);
        }
        match published {
            Some(Published::Chip(key)) => key.send(&self.seam, &self.rail),
            Some(Published::Panel(index)) => {
                let target = self
                    .rail
                    .panel
                    .hits
                    .borrow()
                    .get(index)
                    .map(|(t, _)| t.clone());
                match target {
                    Some(target) => fire(&self.rail, &target),
                    None => return Some(EventResult::Ignored),
                }
            }
            None => return Some(EventResult::Ignored),
        }
        ctx.request_redraw();
        Some(EventResult::Handled)
    }
}

impl<State: 'static> View<State> for FloatsView<State> {
    type Element = FloatsWidget<State>;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> FloatsWidget<State> {
        let mut row = OverlaySlot::new();
        row.set_placement(above(OverlayAlign::Start, ROW_LIFT));
        row.rebuild(None, self.row.as_ref(), ctx);
        let mut panel = OverlaySlot::new();
        panel.set_placement(above(OverlayAlign::Start, 0.0));
        panel.rebuild(None, self.panel.as_ref(), ctx);
        let mut pill = OverlaySlot::new();
        pill.set_input(OverlayInput::Transparent);
        pill.set_placement(above(OverlayAlign::Center, PILL_LIFT));
        pill.rebuild(None, Some(&self.pill), ctx);
        FloatsWidget {
            child: build_child(&self.child, ctx),
            row,
            panel,
            pill,
            keys: self.keys,
            published: RefCell::new(Vec::new()),
            pill_text: self.pill_text.clone(),
            shaped: Vec::new(),
            // A note left before this mount is not the pill's to show.
            seen: self.rail.echo.get_untracked().map_or(0, |note| note.seq),
            until: None,
            row_up: false,
            panel_up: false,
            close_owed: false,
            seam: self.seam.clone(),
            rail: self.rail.clone(),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut FloatsWidget<State>,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.seam = self.seam.clone();
        element.rail = self.rail.clone();
        element.keys = self.keys;
        let mut flags = element
            .row
            .rebuild(prev.row.as_ref(), self.row.as_ref(), ctx)
            | element
                .panel
                .rebuild(prev.panel.as_ref(), self.panel.as_ref(), ctx)
            | element
                .pill
                .rebuild(Some(&prev.pill), Some(&self.pill), ctx)
            | rebuild_child(&prev.child, &self.child, &mut element.child, ctx);
        if prev.pill_text != self.pill_text {
            element.pill_text = self.pill_text.clone();
            element.shaped.clear();
        }
        // A press that noted rebuilt the band: shape its label now rather than a frame late.
        if !element.shaped() {
            flags |= ChangeFlags::LAYOUT;
        }
        flags | ChangeFlags::PAINT
    }

    fn teardown(&self, element: &mut FloatsWidget<State>, ctx: &mut BuildCtx<'_>) {
        element.row.rebuild(self.row.as_ref(), None, ctx);
        element.panel.rebuild(self.panel.as_ref(), None, ctx);
        element.pill.rebuild(Some(&self.pill), None, ctx);
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl<State: 'static> Widget for FloatsWidget<State> {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        self.shape(ctx);
        self.row.layout(ctx);
        self.panel.layout(ctx);
        self.pill.layout(ctx);
        bc.constrain(size)
    }

    /// Registers nothing while the page is covered or read-only: unregistered, a float is neither
    /// painted nor hit-tested.
    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.child.paint_child(ctx, scene);
        let now = ctx.frame_time();
        let text = self.pill_text(now);
        if let Some(until) = self.until
            && now < until
        {
            ctx.request_frame_paced_at(until.saturating_sub(now));
        }
        self.row_up = false;
        self.panel_up = false;
        if (self.rail.covered)() || self.seam.read_only() {
            if self.panel.is_open() && !self.close_owed {
                self.close_owed = true;
                mark_pending_result_flush();
            }
            return;
        }
        let size = ctx.size();
        if self.row.is_open() {
            self.row.paint(ctx, size);
            self.row_up = true;
        }
        if self.panel.is_open() {
            self.panel.paint(ctx, size);
            self.panel_up = true;
        }
        let Some(text) = text else {
            return;
        };
        let Some(layout) = self
            .shaped
            .iter()
            .find(|(held, _)| *held == text)
            .map(|(_, layout)| Rc::clone(layout))
        else {
            ctx.request_layout();
            return;
        };
        *self.rail.floats.pill.borrow_mut() = Some(layout);
        let lift = if self.panel_up {
            PILL_LIFT + self.rail.panel.height.get() + PANEL_MARGIN
        } else if self.row_up {
            PILL_LIFT + CHIP_HEIGHT + ROW_LIFT
        } else {
            PILL_LIFT
        };
        self.pill.set_placement(above(OverlayAlign::Center, lift));
        self.pill.paint(ctx, size);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        if matches!(event, InputEvent::Housekeeping) && std::mem::take(&mut self.close_owed) {
            self.rail.close_mux();
        }
        if let Some(result) = self.panel.event_ambient(ctx, event) {
            return result;
        }
        if let Some(result) = self.row.event_ambient(ctx, event) {
            return result;
        }
        if let Some(result) = self.click(ctx, event) {
            return result;
        }
        route_event_single(&mut self.child, ctx, event)
    }

    /// The chips' buttons, at the rects the row last floated them to.
    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
        let mut published = self.published.borrow_mut();
        published.clear();
        if self.panel_up {
            for (index, (target, rect)) in self.rail.panel.hits.borrow().iter().enumerate() {
                ctx.push_node(Role::Button, |node| {
                    node.set_label(target.label());
                    node.add_action(Action::Click);
                    if let Some(selected) = target.selected() {
                        node.set_selected(selected);
                    }
                    node.set_bounds(bounds(rect));
                });
                published.push(Published::Panel(index));
            }
        }
        if !self.row_up {
            return;
        }
        let rects = self.rail.floats.chips.borrow();
        for (key, rect) in self.keys.iter().zip(rects.iter()) {
            ctx.push_node(Role::Button, |node| {
                node.set_label(key.name);
                node.add_action(Action::Click);
                node.set_bounds(bounds(rect));
            });
            published.push(Published::Chip(*key));
        }
    }

    frust::authoring::visit_children!(child);
}

struct PillView {
    fill: Color,
    border: Color,
    shared: Rc<Shared>,
}

struct PillWidget {
    fill: Color,
    border: Color,
    shared: Rc<Shared>,
}

impl<State: 'static> View<State> for PillView {
    type Element = PillWidget;

    fn build(&self, _ctx: &mut BuildCtx<'_>) -> PillWidget {
        PillWidget {
            fill: self.fill,
            border: self.border,
            shared: Rc::clone(&self.shared),
        }
    }

    fn rebuild(
        &self,
        _prev: &Self,
        element: &mut PillWidget,
        _ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.fill = self.fill;
        element.border = self.border;
        element.shared = Rc::clone(&self.shared);
        ChangeFlags::PAINT
    }
}

impl Widget for PillWidget {
    /// The band's full width, so the owner centres it with no relayout per label.
    fn layout(&mut self, _ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let width = bc.max().width;
        bc.constrain(Size::new(
            if width.is_finite() { width } else { 0.0 },
            PILL_HEIGHT,
        ))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let label = self.shared.pill.borrow();
        let Some(label) = label.as_ref() else {
            return;
        };
        let origin = ctx.origin();
        let text = label.size();
        let pill = Size::new(text.width + 2.0 * PILL_PAD_X, PILL_HEIGHT);
        let at = Point::new(origin.x + (ctx.size().width - pill.width) / 2.0, origin.y);
        scene.fill_rounded_rect(at, pill, RADIUS_FULL, self.fill);
        stroke_rounded(scene, at, pill, RADIUS_FULL, self.border);
        draw(
            scene,
            label,
            Point::new(at.x + PILL_PAD_X, at.y + (PILL_HEIGHT - text.height) / 2.0),
        );
    }

    fn semantics(&self, _ctx: &mut SemanticsCtx) {}
}

struct RowView {
    keys: &'static [FloatKey],
    look: RowLook,
    seam: InputSeam,
    rail: KeyRail,
}

#[derive(Clone, Copy)]
struct Press {
    start: Point,
    from: f64,
    chip: Option<usize>,
    scrolling: bool,
}

struct RowWidget {
    keys: &'static [FloatKey],
    look: RowLook,
    seam: InputSeam,
    rail: KeyRail,
    faces: Vec<(TextLayout, TextLayout)>,
    widths: Vec<f64>,
    scroll: f64,
    reach: f64,
    press: Option<Press>,
}

impl RowWidget {
    /// In the row's own space, scrolled.
    fn chip(&self, index: usize) -> Rect {
        let x = ROW_PAD_X - self.scroll
            + self.widths[..index].iter().sum::<f64>()
            + CHIP_GAP * index as f64;
        Rect::new(x, 0.0, x + self.widths[index], CHIP_HEIGHT)
    }

    fn chip_at(&self, at: Point) -> Option<usize> {
        (0..self.widths.len()).find(|index| self.chip(*index).contains(at))
    }
}

impl<State: 'static> View<State> for RowView {
    type Element = RowWidget;

    fn build(&self, _ctx: &mut BuildCtx<'_>) -> RowWidget {
        RowWidget {
            keys: self.keys,
            look: self.look.clone(),
            seam: self.seam.clone(),
            rail: self.rail.clone(),
            faces: Vec::new(),
            widths: Vec::new(),
            scroll: 0.0,
            reach: 0.0,
            press: None,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut RowWidget,
        _ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.seam = self.seam.clone();
        element.rail = self.rail.clone();
        if std::ptr::eq(prev.keys, self.keys) && prev.look == self.look {
            return ChangeFlags::NONE;
        }
        element.keys = self.keys;
        element.look = self.look.clone();
        element.faces.clear();
        element.widths.clear();
        element.scroll = 0.0;
        element.press = None;
        ChangeFlags::LAYOUT | ChangeFlags::PAINT
    }
}

impl Widget for RowWidget {
    /// As wide as its chips, up to the window, which it then scrolls across.
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        if self.faces.len() != self.keys.len() {
            let text_ctx = ctx.text_context::<TextContext>();
            self.faces = self
                .keys
                .iter()
                .map(|key| {
                    (
                        text_ctx.layout(key.face, &self.look.letter, None),
                        text_ctx.layout(key.word, &self.look.word, None),
                    )
                })
                .collect();
            self.widths = self
                .faces
                .iter()
                .map(|(face, word)| {
                    let natural =
                        2.0 * CHIP_PAD_X + face.size().width + FACE_GAP + word.size().width;
                    natural.max(self.look.min_width)
                })
                .collect();
        }
        let count = self.widths.len() as f64;
        let content =
            2.0 * ROW_PAD_X + self.widths.iter().sum::<f64>() + CHIP_GAP * (count - 1.0).max(0.0);
        let room = bc.max().width;
        let width = if room.is_finite() {
            content.min(room)
        } else {
            content
        };
        self.reach = (content - width).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.reach);
        bc.constrain(Size::new(width, CHIP_HEIGHT))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let size = ctx.size();
        let look = &self.look;
        let pressed = self
            .press
            .filter(|press| !press.scrolling)
            .and_then(|press| press.chip);
        let mut rects = self.rail.floats.chips.borrow_mut();
        rects.clear();
        scene.push_clip(origin, size);
        for (index, (face, word)) in self.faces.iter().enumerate() {
            let chip = self.chip(index) + origin.to_vec2();
            let at = chip.origin();
            let extent = chip.size();
            // Unclipped: a chip scrolled out of view is still a button a screen reader can reach.
            rects.push(chip);
            scene.fill_rounded_rect(at, extent, CHIP_RADIUS, look.fill);
            if let Some(wash) = look.wash {
                scene.fill_rounded_rect(at, extent, CHIP_RADIUS, wash);
            }
            if pressed == Some(index) {
                scene.fill_rounded_rect(at, extent, CHIP_RADIUS, look.press);
            }
            stroke_rounded(scene, at, extent, CHIP_RADIUS, look.border);
            let face_size = face.size();
            let word_size = word.size();
            let inner = face_size.width + FACE_GAP + word_size.width;
            let left = at.x + (extent.width - inner) / 2.0;
            draw(
                scene,
                face,
                Point::new(left, at.y + (CHIP_HEIGHT - face_size.height) / 2.0),
            );
            draw(
                scene,
                word,
                Point::new(
                    left + face_size.width + FACE_GAP,
                    at.y + (CHIP_HEIGHT - word_size.height) / 2.0,
                ),
            );
        }
        scene.pop_clip();
    }

    /// Claims no focus: a floated press never blurs, so the keyboard stays with the terminal.
    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        let InputEvent::Pointer(pointer) = event else {
            return EventResult::Ignored;
        };
        let at = pointer.position;
        match pointer.phase {
            PointerPhase::Down => {
                self.press = Some(Press {
                    start: at,
                    from: self.scroll,
                    chip: self.chip_at(at),
                    scrolling: false,
                });
                ctx.capture_pointer();
            }
            PointerPhase::Move => {
                let Some(press) = &mut self.press else {
                    return EventResult::Ignored;
                };
                let dx = at.x - press.start.x;
                press.scrolling |= dx.abs() > TOUCH_SLOP;
                if press.scrolling {
                    self.scroll = (press.from - dx).clamp(0.0, self.reach);
                }
            }
            PointerPhase::Up => {
                let Some(press) = self.press.take() else {
                    return EventResult::Ignored;
                };
                if !press.scrolling
                    && let Some(index) = press.chip
                    && self.chip_at(at) == Some(index)
                {
                    self.keys[index].send(&self.seam, &self.rail);
                }
            }
            PointerPhase::Cancel => self.press = None,
        }
        ctx.request_redraw();
        EventResult::Handled
    }

    fn semantics(&self, _ctx: &mut SemanticsCtx) {}
}

/// Paints its overlay only while the page is uncovered: the pop and the paging strip.
pub(super) struct Uncovered<V> {
    pub child: V,
    pub covered: Covered,
}

pub(super) struct UncoveredWidget {
    child: ChildPod,
    covered: Covered,
}

impl<State: 'static, V: View<State>> View<State> for Uncovered<V> {
    type Element = UncoveredWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> UncoveredWidget {
        UncoveredWidget {
            child: build_child(&self.child, ctx),
            covered: Rc::clone(&self.covered),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut UncoveredWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.covered = Rc::clone(&self.covered);
        rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
    }

    fn teardown(&self, element: &mut UncoveredWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for UncoveredWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        if !(self.covered)() {
            self.child.paint_child(ctx, scene);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }

    frust::authoring::visit_children!(child);
}
