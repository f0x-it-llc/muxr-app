//! The arrow nub: drag for repeating arrows, hold for the floating Home / PgUp / PgDn / End / Del
//! strip. The repeat is timed on the paint clock and sent on the next housekeeping pass, so no
//! byte leaves from paint; nine child buttons carry the same keys for a screen reader.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use frust::authoring::text::FontWeight;
use frust::authoring::{
    Action, BezPath, BoxConstraints, Brush, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx,
    EventResult, InputEvent, LayoutCtx, PaintCtx, PaintScene, Point, PointerPhase, Rect, Role,
    RoundedRect, SemanticsAction, SemanticsCtx, Shape, Size, Vec2, View, Widget, build_child,
    mark_pending_result_flush, rebuild_child, teardown_child,
};
use frust::{
    AnyView, FrameTime, OverlayBand, OverlayInput, OverlayPlacement, OverlaySide, Theme, any,
    overlay_portal, text,
};

use crate::ui::feedback;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;

use super::super::term::{BarKey, InputSeam};
use super::key::cap_ime_state;
use super::{KeyRail, NUB_SLOT, POP_SHADOW_ALPHA};

/// How far the finger travels before a drag picks a direction.
pub const DEAD_ZONE: f64 = 10.0;
pub const FIRST_REPEAT: Duration = Duration::from_millis(350);
/// The repeat interval just past the dead zone…
pub const SLOW_REPEAT: Duration = Duration::from_millis(120);
/// …shortening to this at [`FAR_REACH`] or farther.
pub const FAST_REPEAT: Duration = Duration::from_millis(35);
pub const FAR_REACH: f64 = 60.0;
pub const HOLD: Duration = Duration::from_millis(500);

pub const NUB_HINT: &str = "drag for arrows \u{b7} hold for paging keys";
pub const STRIP_HINT: &str = "slide to pick \u{b7} release to send";

const ARROW_KEYS: [BarKey; 4] = [BarKey::Up, BarKey::Down, BarKey::Left, BarKey::Right];
pub const PAGING_KEYS: [BarKey; 5] = [
    BarKey::Home,
    BarKey::PageUp,
    BarKey::PageDown,
    BarKey::End,
    BarKey::Del,
];

const BORDER: f64 = 1.5;
const HELD_BORDER: f64 = 2.0;
const THUMB: f64 = 9.0;
const THUMB_TRAVEL: f64 = 6.0;
const CHEVRON_STROKE: f64 = 2.0;
const CHEVRON_INSET: f64 = 8.0;
const CHEVRON_DEPTH: f64 = 3.0;
const CHEVRON_HALF: f64 = 4.0;
const PATH_TOLERANCE: f64 = 0.1;

/// The strip's gap above the band's top edge.
pub(crate) const STRIP_LIFT: f64 = 10.0;
const STRIP_PAD: f64 = 8.0;
const STRIP_RADIUS: f64 = 16.0;
const CELL_WIDTH: f64 = 46.0;
const CELL_HEIGHT: f64 = 44.0;
const CELL_RADIUS: f64 = 10.0;
const CELL_GAP: f64 = 4.0;
const HINT_GAP: f64 = 6.0;
const STRIP_SHADOW_BLUR: f64 = 10.0;
const STRIP_SHADOW_DROP: f64 = 4.0;

/// Linear in the distance from the Down point, between the slow and fast intervals.
pub fn repeat_interval(reach: f64) -> Duration {
    let t = ((reach - DEAD_ZONE) / (FAR_REACH - DEAD_ZONE)).clamp(0.0, 1.0);
    SLOW_REPEAT.mul_f64(1.0 - t) + FAST_REPEAT.mul_f64(t)
}

fn later(at: FrameTime, by: Duration) -> FrameTime {
    FrameTime::from_nanos(at.as_nanos().saturating_add(by.as_nanos() as u64))
}

/// The dominant axis picks the arrow; there are no diagonals.
fn heading(offset: Vec2) -> BarKey {
    match (
        offset.x.abs() >= offset.y.abs(),
        offset.x >= 0.0,
        offset.y >= 0.0,
    ) {
        (true, true, _) => BarKey::Right,
        (true, false, _) => BarKey::Left,
        (false, _, true) => BarKey::Down,
        (false, _, false) => BarKey::Up,
    }
}

fn unit(key: BarKey) -> Vec2 {
    match key {
        BarKey::Up => Vec2::new(0.0, -1.0),
        BarKey::Down => Vec2::new(0.0, 1.0),
        BarKey::Left => Vec2::new(-1.0, 0.0),
        _ => Vec2::new(1.0, 0.0),
    }
}

/// The strip's state, shared by the nub that drives it and the overlay that paints it.
#[derive(Default)]
pub(crate) struct Paging {
    open: Cell<bool>,
    lit: Cell<Option<usize>>,
    /// Window-space cell rects, recorded by the strip's last open paint.
    cells: RefCell<Vec<Rect>>,
}

impl Paging {
    pub(crate) fn is_open(&self) -> bool {
        self.open.get()
    }

    fn cell_at(&self, at: Point) -> Option<usize> {
        self.cells
            .borrow()
            .iter()
            .position(|cell| cell.contains(at))
    }

    fn close(&self) {
        self.open.set(false);
        self.lit.set(None);
        self.cells.borrow_mut().clear();
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct NubInk {
    pub raised: Color,
    pub outline: Color,
    pub muted: Color,
    pub amber: Color,
}

pub(crate) struct NubView {
    pub seam: InputSeam,
    pub rail: KeyRail,
    pub ink: NubInk,
    /// The soft keyboard is down and a press must leave it so.
    pub keyboard_down: bool,
}

#[derive(Clone, Copy)]
enum Gesture {
    Idle,
    /// Inside the dead zone, waiting out the hold; `since` is stamped by the first paint.
    Pressed {
        start: Point,
        since: Option<FrameTime>,
    },
    /// Past the dead zone at least once; `due` is the next repeat, stamped by paint.
    Steering {
        start: Point,
        heading: Option<BarKey>,
        reach: f64,
        due: Option<FrameTime>,
    },
    Paging,
}

pub(crate) struct NubWidget {
    seam: InputSeam,
    rail: KeyRail,
    ink: NubInk,
    keyboard_down: bool,
    gesture: Gesture,
    thumb: Vec2,
    /// A repeat paint found due, sent on the next housekeeping pass.
    owed: bool,
    /// The gesture's first arrow has been felt; its later ones stay silent.
    felt: bool,
    window_origin: Point,
}

impl NubWidget {
    /// `false` when the seam refused the key.
    fn send(&self, key: BarKey) -> bool {
        let emission = self.seam.press_bar_key(key);
        self.rail.note_sent(emission.as_ref());
        emission.is_some()
    }

    fn finish(&mut self) {
        self.gesture = Gesture::Idle;
        self.thumb = Vec2::ZERO;
        self.owed = false;
        self.felt = false;
        self.rail.paging.close();
    }

    fn steer(&mut self, offset: Vec2) {
        let Gesture::Steering {
            heading: current,
            reach,
            due,
            ..
        } = &mut self.gesture
        else {
            return;
        };
        *reach = offset.hypot();
        if *reach <= DEAD_ZONE {
            *current = None;
            *due = None;
            self.owed = false;
            return;
        }
        let next = heading(offset);
        if *current == Some(next) {
            return;
        }
        *current = Some(next);
        *due = None;
        self.owed = false;
        if self.send(next) && !std::mem::replace(&mut self.felt, true) {
            feedback::tick();
        }
    }

    fn pointer(&mut self, ctx: &mut EventCtx, phase: PointerPhase, at: Point) -> EventResult {
        match phase {
            PointerPhase::Down => {
                // Claim focus first, as every rail key does: a hand-off, not a session blur.
                self.seam.claim_focus();
                ctx.request_focus();
                ctx.publish_ime_state(cap_ime_state(&self.seam, self.keyboard_down));
                ctx.capture_pointer();
                self.finish();
                self.gesture = Gesture::Pressed {
                    start: at,
                    since: None,
                };
            }
            PointerPhase::Move => match self.gesture {
                Gesture::Idle => return EventResult::Ignored,
                Gesture::Paging => {
                    let paging = &self.rail.paging;
                    paging
                        .lit
                        .set(paging.cell_at(self.window_origin + at.to_vec2()));
                }
                Gesture::Pressed { start, .. } | Gesture::Steering { start, .. } => {
                    let offset = at - start;
                    if matches!(self.gesture, Gesture::Pressed { .. }) && offset.hypot() > DEAD_ZONE
                    {
                        self.gesture = Gesture::Steering {
                            start,
                            heading: None,
                            reach: 0.0,
                            due: None,
                        };
                    }
                    self.steer(offset);
                    let travel = offset.hypot();
                    self.thumb = if travel > THUMB_TRAVEL {
                        offset * (THUMB_TRAVEL / travel)
                    } else {
                        offset
                    };
                }
            },
            PointerPhase::Up => {
                match self.gesture {
                    Gesture::Idle => return EventResult::Ignored,
                    Gesture::Pressed { .. } => self.rail.note_echo(NUB_HINT),
                    Gesture::Paging => {
                        let picked = self.rail.paging.cell_at(self.window_origin + at.to_vec2());
                        if let Some(index) = picked
                            && self.send(PAGING_KEYS[index])
                        {
                            feedback::tick();
                        }
                    }
                    Gesture::Steering { .. } => {}
                }
                self.finish();
                ctx.publish_ime_state(cap_ime_state(&self.seam, self.keyboard_down));
            }
            // A cancelled gesture sends nothing more.
            PointerPhase::Cancel => self.finish(),
        }
        ctx.request_redraw();
        EventResult::Handled
    }

    /// A routed Click on one of the nine child buttons: slot 0 is the group itself.
    fn accessibility(&self, ctx: &mut EventCtx, action: &SemanticsAction) -> EventResult {
        let key = ctx
            .semantics_slot()
            .filter(|_| action.action == Action::Click)
            .and_then(|slot| slot.checked_sub(1))
            .and_then(|index| {
                ARROW_KEYS
                    .iter()
                    .chain(&PAGING_KEYS)
                    .nth(usize::from(index))
            });
        let Some(&key) = key else {
            return EventResult::Ignored;
        };
        if self.send(key) {
            feedback::tick();
        }
        ctx.request_redraw();
        EventResult::Handled
    }

    fn pay_repeat(&mut self, ctx: &mut EventCtx) {
        if !std::mem::take(&mut self.owed) {
            return;
        }
        if let Gesture::Steering {
            heading: Some(key), ..
        } = self.gesture
        {
            self.send(key);
            if ctx.has_focus() {
                ctx.publish_ime_state(cap_ime_state(&self.seam, self.keyboard_down));
            }
        }
    }

    /// Advances the hold and the repeat on the paint clock.
    fn tick(&mut self, ctx: &mut PaintCtx) {
        let now = ctx.input_time();
        match &mut self.gesture {
            Gesture::Pressed { since, .. } => {
                let held = now.saturating_sub(*since.get_or_insert(now));
                if held >= HOLD {
                    self.gesture = Gesture::Paging;
                    self.thumb = Vec2::ZERO;
                    self.rail.paging.open.set(true);
                } else {
                    ctx.request_frame_paced_at(HOLD - held);
                }
            }
            Gesture::Steering {
                heading: Some(_),
                reach,
                due,
                ..
            } => {
                let at = *due.get_or_insert(later(now, FIRST_REPEAT));
                if now >= at {
                    let interval = repeat_interval(*reach);
                    let next = later(at, interval);
                    *due = Some(if next > now {
                        next
                    } else {
                        later(now, interval)
                    });
                    self.owed = true;
                    mark_pending_result_flush();
                }
                if self.owed {
                    ctx.request_frame();
                } else if let Some(due) = due {
                    ctx.request_frame_paced_at(due.saturating_sub(now));
                }
            }
            _ => {}
        }
    }

    fn chevron(key: BarKey, diameter: f64) -> BezPath {
        let centre = Point::new(diameter / 2.0, diameter / 2.0);
        let toward = unit(key);
        let across = Vec2::new(-toward.y, toward.x);
        let tip = centre + toward * (diameter / 2.0 - CHEVRON_INSET);
        let base = tip - toward * CHEVRON_DEPTH;
        let mut path = BezPath::new();
        path.move_to(base + across * CHEVRON_HALF);
        path.line_to(tip);
        path.line_to(base - across * CHEVRON_HALF);
        path
    }
}

impl<State: 'static> View<State> for NubView {
    type Element = NubWidget;

    fn build(&self, _ctx: &mut BuildCtx<'_>) -> NubWidget {
        NubWidget {
            seam: self.seam.clone(),
            rail: self.rail.clone(),
            ink: self.ink,
            keyboard_down: self.keyboard_down,
            gesture: Gesture::Idle,
            thumb: Vec2::ZERO,
            owed: false,
            felt: false,
            window_origin: Point::ZERO,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut NubWidget,
        _ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.seam = self.seam.clone();
        element.rail = self.rail.clone();
        element.keyboard_down = self.keyboard_down;
        if prev.ink == self.ink {
            return ChangeFlags::NONE;
        }
        element.ink = self.ink;
        ChangeFlags::PAINT
    }

    fn teardown(&self, element: &mut NubWidget, _ctx: &mut BuildCtx<'_>) {
        // A rail hidden mid-gesture must leave no strip standing and no repeat owed.
        element.finish();
    }
}

impl Widget for NubWidget {
    fn layout(&mut self, _ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        bc.constrain(Size::new(NUB_SLOT, NUB_SLOT))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.window_origin = ctx.origin();
        self.tick(ctx);
        let size = ctx.size();
        let diameter = size.width.min(size.height);
        let corner = ctx.origin()
            + Vec2::new(
                (size.width - diameter) / 2.0,
                (size.height - diameter) / 2.0,
            );
        let ink = self.ink;
        scene.fill_rounded_rect(
            corner,
            Size::new(diameter, diameter),
            diameter / 2.0,
            ink.raised,
        );
        let (border, border_ink) = match self.gesture {
            Gesture::Paging => (HELD_BORDER, ink.amber),
            _ => (BORDER, ink.outline),
        };
        let inset = border / 2.0;
        let ring = RoundedRect::new(
            inset,
            inset,
            diameter - inset,
            diameter - inset,
            diameter / 2.0 - inset,
        )
        .to_path(PATH_TOLERANCE);
        scene.stroke_path(corner, &ring, border, &Brush::Solid(border_ink));
        let active = match self.gesture {
            Gesture::Steering { heading, .. } => heading,
            _ => None,
        };
        for key in ARROW_KEYS {
            let chevron_ink = if active == Some(key) {
                ink.amber
            } else {
                ink.muted
            };
            let path = Self::chevron(key, diameter);
            scene.stroke_path(corner, &path, CHEVRON_STROKE, &Brush::Solid(chevron_ink));
        }
        let centre = corner + Vec2::new(diameter / 2.0, diameter / 2.0) + self.thumb;
        scene.fill_rounded_rect(
            centre - Vec2::new(THUMB / 2.0, THUMB / 2.0),
            Size::new(THUMB, THUMB),
            THUMB / 2.0,
            ink.amber,
        );
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        match event {
            InputEvent::Pointer(pointer) => self.pointer(ctx, pointer.phase, pointer.position),
            InputEvent::Semantics(action) => self.accessibility(ctx, action),
            InputEvent::Housekeeping => {
                self.pay_repeat(ctx);
                EventResult::Ignored
            }
            // Focus-routed `Key`/`Ime` fold into the shared source exactly as the grid's do.
            _ if ctx.has_focus() && self.seam.absorb(event).is_some() => {
                ctx.publish_ime_state(cap_ime_state(&self.seam, self.keyboard_down));
                ctx.request_redraw();
                EventResult::Handled
            }
            _ => EventResult::Ignored,
        }
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        ctx.push_container(
            Role::Group,
            |node| node.set_label("Arrow and paging keys"),
            |ctx| {
                for key in ARROW_KEYS.iter().chain(&PAGING_KEYS) {
                    ctx.push_node(Role::Button, |node| {
                        node.set_label(key.name());
                        node.add_action(Action::Click);
                    });
                }
            },
        );
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct StripInk {
    pub panel: Color,
    pub outline: Color,
    pub shadow: Color,
    pub cell: Color,
    pub danger_border: Color,
    pub lit: Color,
}

/// Mounted for the rail's life and painted only while the strip is open. `labels` holds each
/// cell's resting label, then each cell's lit one.
pub(crate) struct StripView<State: 'static> {
    pub paging: Rc<Paging>,
    pub ink: StripInk,
    pub labels: Vec<AnyView<State>>,
    pub hint: AnyView<State>,
}

pub(crate) struct StripWidget {
    paging: Rc<Paging>,
    ink: StripInk,
    labels: Vec<ChildPod>,
    hint: ChildPod,
}

impl<State: 'static> View<State> for StripView<State> {
    type Element = StripWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> StripWidget {
        StripWidget {
            paging: Rc::clone(&self.paging),
            ink: self.ink,
            labels: self
                .labels
                .iter()
                .map(|label| build_child(label, ctx))
                .collect(),
            hint: build_child(&self.hint, ctx),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut StripWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.paging = Rc::clone(&self.paging);
        element.ink = self.ink;
        let mut flags = rebuild_child(&prev.hint, &self.hint, &mut element.hint, ctx);
        for ((before, after), pod) in prev
            .labels
            .iter()
            .zip(&self.labels)
            .zip(&mut element.labels)
        {
            flags |= rebuild_child(before, after, pod, ctx);
        }
        flags | ChangeFlags::PAINT
    }

    fn teardown(&self, element: &mut StripWidget, ctx: &mut BuildCtx<'_>) {
        for (label, pod) in self.labels.iter().zip(&mut element.labels) {
            teardown_child(label, pod, ctx);
        }
        teardown_child(&self.hint, &mut element.hint, ctx);
    }
}

impl StripWidget {
    fn cell_origin(index: usize) -> Point {
        Point::new(
            STRIP_PAD + index as f64 * (CELL_WIDTH + CELL_GAP),
            STRIP_PAD,
        )
    }

    fn stroke_box(scene: &mut dyn PaintScene, at: Point, size: Size, radius: f64, ink: Color) {
        let inset = HAIRLINE / 2.0;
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
}

impl Widget for StripWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let count = PAGING_KEYS.len() as f64;
        let width = 2.0 * STRIP_PAD + count * CELL_WIDTH + (count - 1.0) * CELL_GAP;
        let cell = Size::new(CELL_WIDTH, CELL_HEIGHT);
        for (index, pod) in self.labels.iter_mut().enumerate() {
            let label = pod.layout_child(ctx, &BoxConstraints::loose(cell));
            let at = Self::cell_origin(index % PAGING_KEYS.len());
            pod.set_origin(Point::new(
                at.x + (CELL_WIDTH - label.width) / 2.0,
                at.y + (CELL_HEIGHT - label.height) / 2.0,
            ));
        }
        let hint = self
            .hint
            .layout_child(ctx, &BoxConstraints::loose(Size::new(width, f64::INFINITY)));
        let hint_top = STRIP_PAD + CELL_HEIGHT + HINT_GAP;
        self.hint
            .set_origin(Point::new((width - hint.width) / 2.0, hint_top));
        bc.constrain(Size::new(width, hint_top + hint.height + STRIP_PAD))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        if !self.paging.is_open() {
            return;
        }
        let origin = ctx.origin();
        let size = ctx.size();
        let ink = self.ink;
        let dropped = Point::new(origin.x, origin.y + STRIP_SHADOW_DROP);
        scene.draw_shadow(dropped, size, STRIP_RADIUS, STRIP_SHADOW_BLUR, ink.shadow);
        scene.fill_rounded_rect(origin, size, STRIP_RADIUS, ink.panel);
        Self::stroke_box(scene, origin, size, STRIP_RADIUS, ink.outline);
        let lit = self.paging.lit.get();
        let cell = Size::new(CELL_WIDTH, CELL_HEIGHT);
        let mut cells = Vec::with_capacity(PAGING_KEYS.len());
        for (index, key) in PAGING_KEYS.iter().enumerate() {
            let at = origin + Self::cell_origin(index).to_vec2();
            cells.push(Rect::from_origin_size(at, cell));
            let pod = if lit == Some(index) {
                scene.fill_rounded_rect(at, cell, CELL_RADIUS, ink.lit);
                &mut self.labels[PAGING_KEYS.len() + index]
            } else {
                scene.fill_rounded_rect(at, cell, CELL_RADIUS, ink.cell);
                let border = if *key == BarKey::Del {
                    ink.danger_border
                } else {
                    ink.outline
                };
                Self::stroke_box(scene, at, cell, CELL_RADIUS, border);
                &mut self.labels[index]
            };
            pod.paint_child(ctx, scene);
        }
        *self.paging.cells.borrow_mut() = cells;
        self.hint.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        if event.is_broadcast() {
            for pod in self
                .labels
                .iter_mut()
                .chain(std::iter::once(&mut self.hint))
            {
                pod.event_child(ctx, event);
            }
        }
        EventResult::Ignored
    }

    fn semantics(&self, _ctx: &mut SemanticsCtx) {}
}

const STRIP_LABEL: f32 = 11.0;
const STRIP_HINT_SIZE: f32 = 9.5;
const STRIP_DANGER_ALPHA: f32 = 0.35;

/// The nub with its paging strip floating over the band's top edge, for a host that builds the
/// rest of its band itself. `band_pad_y` is the host band's vertical padding, so the strip clears
/// the band's top edge by [`STRIP_LIFT`] whatever band it stands on.
pub(crate) fn nub_with_strip<State: 'static>(
    seam: &InputSeam,
    rail: &KeyRail,
    theme: &Theme,
    band_pad_y: f64,
    keyboard_down: bool,
) -> AnyView<State> {
    let colors = Palette::from_theme(theme);
    let on_amber = theme.scheme().on_primary;
    let style = |size: f32, weight: FontWeight, color: Color| {
        theme
            .type_scale
            .label_large
            .clone()
            .with_size(size)
            .with_weight(weight)
            .with_color(color)
    };
    let nub = NubView {
        seam: seam.clone(),
        rail: rail.clone(),
        ink: NubInk {
            raised: colors.raised,
            outline: colors.outline,
            muted: colors.fg_muted,
            amber: colors.amber,
        },
        keyboard_down,
    };
    let label = |key: BarKey, weight: FontWeight, ink: Color| {
        any(text(key.label()).style(style(STRIP_LABEL, weight, ink)))
    };
    let rest: Vec<AnyView<State>> = PAGING_KEYS
        .iter()
        .map(|&key| {
            let ink = if key == BarKey::Del {
                colors.error
            } else {
                colors.fg
            };
            label(key, FontWeight::MEDIUM, ink)
        })
        .collect();
    let lit: Vec<AnyView<State>> = PAGING_KEYS
        .iter()
        .map(|&key| label(key, FontWeight::BOLD, on_amber))
        .collect();
    let strip = StripView {
        paging: Rc::clone(&rail.paging),
        ink: StripInk {
            panel: colors.raised,
            outline: colors.outline,
            shadow: Color::BLACK.with_alpha(POP_SHADOW_ALPHA),
            cell: colors.base,
            danger_border: colors.error.with_alpha(STRIP_DANGER_ALPHA),
            lit: colors.amber,
        },
        labels: rest.into_iter().chain(lit).collect(),
        hint: any(text(STRIP_HINT).style(style(
            STRIP_HINT_SIZE,
            FontWeight::REGULAR,
            colors.fg_muted,
        ))),
    };
    any(overlay_portal(nub)
        .overlay(Some(strip))
        .placement(
            OverlayPlacement::on(OverlaySide::Top)
                .offset(band_pad_y + STRIP_LIFT)
                .flip(false),
        )
        .band(OverlayBand::Floating)
        .input(OverlayInput::Transparent)
        .preserve_focus(true))
}
