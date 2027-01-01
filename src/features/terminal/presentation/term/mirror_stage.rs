//! The workbench stage with mirrors on: each pane over its share of the stage, the attach's grid in
//! the attached one, read-only tiles in the rest. Zoomed, lone or short of room, the attached pane
//! takes the whole box and the children stay mounted: focus and watch carry on.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use frust::authoring::text::{FontFamily, TextContext, TextLayout};
use frust::authoring::{
    AnyView, BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult,
    InputEvent, LayoutCtx, PaintCtx, PaintScene, Point, Role, SemanticsCtx, Size, View, Widget,
    build_child, rebuild_child, rebuild_children, route_event, teardown_child, visit_children,
};

use super::super::pane_marks::{
    AreaCells, PaneGap, PaneMark, PixelRect, content_box, placed_mark, proportional_frame,
};
use super::geometry::{CellGeometry, MAX_CELLS_PER_AXIS, measure_cell, solve_cell_geometry};
use super::mirrors::{MIRROR_OPACITY, WATCHING_HINT, follow_attached_session, hint_at};
use super::pinch::PinchIntentTracker;
use super::style::CellStyle;
use super::widget::{GridPin, TerminalGridView};
use crate::features::terminal::domain::entities::AgentMark;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::spacing;

pub const NOT_SHOWN: &str = "not shown";

const NOT_SHOWN_SIZE: f32 = 12.0;

const PILL_HEIGHT: f64 = 32.0;
const PILL_PAD: f64 = spacing::MD;
const PILL_MARGIN: f64 = spacing::SM;
const PILL_TEXT_SIZE: f32 = 11.5;
const PILL_ALPHA: f32 = 0.92;

/// An attached pane whose share of the stage holds fewer cells than this shows alone.
const SHARE_MIN_COLS: u16 = 10;
const SHARE_MIN_ROWS: u16 = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct StagePane {
    pub pane_id: u32,
    pub at: AreaCells,
    pub attached: bool,
    pub title: String,
    pub agent: Option<AgentMark>,
}

#[derive(Clone, PartialEq)]
pub struct StageSpec {
    /// The tab's area in cells: a rect over it is the pane's share of the tab.
    pub area: (u32, u32),
    /// Exactly one is attached.
    pub panes: Vec<StagePane>,
    /// Pixels between neighbouring frames.
    pub separation: f64,
    /// Between each frame and its content.
    pub inset: PaneGap,
    pub family: FontFamily,
    /// The chosen type size.
    pub font_size: f32,
    /// Show the attached pane alone: it is zoomed here or fullscreen on the server.
    pub solo: bool,
}

/// What a layout decides and the grids and marks read; held by the page across builds.
#[derive(Clone, Default)]
pub struct StageSeam {
    interactive: Rc<Cell<Option<CellGeometry>>>,
    mirrors: Rc<Cell<Option<CellGeometry>>>,
    pub marks: Rc<RefCell<Vec<PaneMark>>>,
    /// By pane id, so a rebuilt tile still knows where it was last painted.
    origins: Rc<RefCell<HashMap<u32, Rc<Cell<Point>>>>>,
    /// By pane id, so a tile rebuilt mid-gesture keeps the scale its pinch has reached.
    pinches: Rc<RefCell<HashMap<u32, Rc<RefCell<PinchIntentTracker>>>>>,
    _session: FollowsSession,
}

#[derive(Clone)]
struct FollowsSession;

impl Default for FollowsSession {
    fn default() -> Self {
        follow_attached_session();
        FollowsSession
    }
}

impl StageSeam {
    pub fn tile_origin(&self, pane_id: u32) -> Rc<Cell<Point>> {
        Rc::clone(self.origins.borrow_mut().entry(pane_id).or_default())
    }

    pub fn tile_pinch(&self, pane_id: u32) -> Rc<RefCell<PinchIntentTracker>> {
        Rc::clone(self.pinches.borrow_mut().entry(pane_id).or_default())
    }

    pub fn interactive_pin(&self) -> GridPin {
        GridPin {
            cell: Rc::clone(&self.interactive),
            mirror: false,
        }
    }

    pub fn mirror_pin(&self) -> GridPin {
        GridPin {
            cell: Rc::clone(&self.mirrors),
            mirror: true,
        }
    }
}

/// Whole cells of `cell` px that fit `px`, at least one and at most an axis's ceiling.
fn fitting(px: f64, cell: f64) -> u16 {
    let fit = ((px + 0.01) / cell).floor();
    fit.clamp(1.0, f64::from(MAX_CELLS_PER_AXIS)) as u16
}

/// The unit square: a frame in it is a share of the whole.
const UNIT: (f64, f64) = (1.0, 1.0);

/// Each pane's share of its tab, in fractions of the stage.
struct Shares {
    area: (u32, u32),
    /// In spec order.
    panes: Vec<(u32, PixelRect)>,
}

impl Shares {
    /// The shares `spec` states, or `held` while they differ from it by cell rounding alone.
    fn of(spec: &StageSpec, held: Option<Shares>) -> Self {
        let next = Shares {
            area: spec.area,
            panes: spec
                .panes
                .iter()
                .map(|pane| {
                    let share = proportional_frame(spec.area, pane.at, UNIT);
                    (pane.pane_id, share)
                })
                .collect(),
        };
        let kept = held.and_then(|held| {
            let panes = held.matching(&next)?;
            Some(Shares { panes, ..held })
        });
        kept.unwrap_or(next)
    }

    /// This one's panes in `next`'s order, if both can be roundings of the same split.
    fn matching(&self, next: &Shares) -> Option<Vec<(u32, PixelRect)>> {
        if self.panes.len() != next.panes.len() {
            return None;
        }
        // An edge is whole cells of its area, so it is off by less than one of them.
        let slack = |a: u32, b: u32| 1.0 / f64::from(a.min(b).max(1)) + 1e-9;
        let across = slack(self.area.0, next.area.0);
        let down = slack(self.area.1, next.area.1);
        next.panes
            .iter()
            .map(|(id, new)| {
                let (_, old) = self.panes.iter().find(|(held, _)| held == id)?;
                let near = (old.x - new.x).abs() <= across
                    && (old.x + old.width - new.x - new.width).abs() <= across
                    && (old.y - new.y).abs() <= down
                    && (old.y + old.height - new.y - new.height).abs() <= down;
                near.then_some((*id, *old))
            })
            .collect()
    }
}

/// Where a layout puts every pane, in the chosen type.
#[derive(Clone, Debug, PartialEq)]
struct Arrangement {
    /// One cell's (width, height).
    cell: (f64, f64),
    /// In spec order.
    frames: Vec<PixelRect>,
    /// The attached grid's (cols, rows) and the box they are drawn in.
    grid: Option<((u16, u16), PixelRect)>,
}

/// A share's frame on `stage`: an edge with a neighbour gives up half the `separation`, one on the
/// stage's own border none.
fn separated_frame(share: PixelRect, stage: (f64, f64), separation: f64) -> PixelRect {
    const ON_BORDER: f64 = 1e-6;
    let span = |from: f64, len: f64, px: f64| {
        let to = from + len;
        let cut = |shared: bool| if shared { separation / 2.0 } else { 0.0 };
        let start = from * px + cut(from > ON_BORDER);
        let end = to * px - cut(to < 1.0 - ON_BORDER);
        (start, (end - start).max(0.0))
    };
    let (x, width) = span(share.x, share.width, stage.0);
    let (y, height) = span(share.y, share.height, stage.1);
    PixelRect {
        x,
        y,
        width,
        height,
    }
}

/// Every pane at its share of `stage` in the chosen type; `None` if the attached one's is too small.
fn arrange_shares(
    spec: &StageSpec,
    shares: &Shares,
    stage: (f64, f64),
    mut measure: impl FnMut(f32) -> (f64, f64),
) -> Option<Arrangement> {
    let cell = measure(spec.font_size);
    let frames: Vec<PixelRect> = shares
        .panes
        .iter()
        .map(|(_, share)| separated_frame(*share, stage, spec.separation))
        .collect();
    let grid = attached_grid(spec, &frames, cell);
    if grid.is_some_and(|((cols, rows), _)| cols < SHARE_MIN_COLS || rows < SHARE_MIN_ROWS) {
        return None;
    }
    Some(Arrangement { cell, frames, grid })
}

/// The attached pane's cells and content box, given its frame.
fn attached_grid(
    spec: &StageSpec,
    frames: &[PixelRect],
    cell: (f64, f64),
) -> Option<((u16, u16), PixelRect)> {
    let (_, frame) = spec
        .panes
        .iter()
        .zip(frames)
        .find(|(pane, _)| pane.attached)?;
    let inner = content_box(*frame, spec.inset);
    Some((box_cells(inner, cell), inner))
}

/// The whole (cols, rows) a content box holds.
fn box_cells(inner: PixelRect, (width, height): (f64, f64)) -> (u16, u16) {
    (fitting(inner.width, width), fitting(inner.height, height))
}

pub struct MirrorStageView<State: 'static> {
    /// The interactive surface, one tile per other pane in spec order, then the marks.
    pub children: Vec<AnyView<State>>,
    pub spec: StageSpec,
    pub seam: StageSeam,
    /// Told that a layout moved the cells, so the page rebuilds and forwards the resize.
    pub on_sized: Rc<dyn Fn()>,
}

pub struct MirrorStageWidget {
    children: Vec<ChildPod>,
    spec: StageSpec,
    seam: StageSeam,
    on_sized: Rc<dyn Fn()>,
    /// The (attached, mirror) cells this widget last told of. A fresh stage has told of none,
    /// even where the seam still holds what an earlier one decided.
    told: Option<Cells>,
    /// The last layout showed the attached pane alone.
    alone: bool,
    /// The shares the panes were last laid out by.
    shares: Option<Shares>,
}

/// The attached grid's cells and the mirrors' (`None` while they are not shown).
type Cells = (Option<CellGeometry>, Option<CellGeometry>);

impl<State: 'static> View<State> for MirrorStageView<State> {
    type Element = MirrorStageWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> MirrorStageWidget {
        MirrorStageWidget {
            children: self
                .children
                .iter()
                .map(|view| build_child(view, ctx))
                .collect(),
            spec: self.spec.clone(),
            seam: self.seam.clone(),
            on_sized: Rc::clone(&self.on_sized),
            told: None,
            alone: false,
            shares: None,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut MirrorStageWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let mut flags = rebuild_children(
            &prev.children,
            &self.children,
            &mut element.children,
            ctx,
            |view| view,
            |_| None,
        );
        element.on_sized = Rc::clone(&self.on_sized);
        if element.spec != self.spec {
            element.spec = self.spec.clone();
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut MirrorStageWidget, ctx: &mut BuildCtx<'_>) {
        for (view, pod) in self.children.iter().zip(element.children.iter_mut()) {
            teardown_child(view, pod, ctx);
        }
    }
}

impl MirrorStageWidget {
    /// Whether the cells differ from what was last told, per grid kind; tells the page if so.
    fn tell(&mut self, (grid, mirror): Cells) -> (bool, bool) {
        self.seam.interactive.set(grid);
        self.seam.mirrors.set(mirror);
        let moved = self.told.is_none_or(|(told, _)| told != grid);
        let retyped = self.told.is_none_or(|(_, told)| told != mirror);
        self.told = Some((grid, mirror));
        if moved || retyped {
            (self.on_sized)();
        }
        (moved, retyped)
    }

    /// Every pane in its arranged frame, all at the arranged type size.
    fn layout_panes(&mut self, ctx: &mut LayoutCtx, arranged: &Arrangement) {
        let spec = &self.spec;
        let frames = &arranged.frames;
        let (width, height) = arranged.cell;
        let cell = CellGeometry {
            font_size: spec.font_size,
            width,
            height,
            cols: 1,
            rows: 1,
        };
        let interactive = arranged.grid.map(|((cols, rows), inner)| {
            let grid = CellGeometry { cols, rows, ..cell };
            (grid, inner)
        });
        *self.seam.marks.borrow_mut() = spec
            .panes
            .iter()
            .zip(frames)
            .map(|(pane, frame)| {
                let (cols, rows) = box_cells(content_box(*frame, spec.inset), arranged.cell);
                let at = AreaCells {
                    cols: u32::from(cols),
                    rows: u32::from(rows),
                    ..pane.at
                };
                placed_mark(
                    pane.pane_id,
                    *frame,
                    spec.inset,
                    at,
                    pane.attached,
                    pane.agent.clone(),
                    &pane.title,
                )
            })
            .collect();
        let (moved, retyped) = self.tell((interactive.map(|(grid, _)| grid), Some(cell)));

        let Some((_, rest)) = self.children.split_last_mut() else {
            return;
        };
        let Some((surface, tiles)) = rest.split_first_mut() else {
            return;
        };
        if let Some((_, inner)) = interactive {
            place_surface(ctx, surface, inner, moved);
        }
        let others = self
            .spec
            .panes
            .iter()
            .zip(frames)
            .filter(|(pane, _)| !pane.attached);
        for (tile, (_, frame)) in tiles.iter_mut().zip(others) {
            if retyped {
                tile.mark_layout_dirty();
            }
            let room = Size::new(frame.width, frame.height);
            tile.layout_child(ctx, &BoxConstraints::tight(room));
            tile.set_origin(Point::new(frame.x, frame.y));
        }
    }

    /// The attached pane over the whole box at the chosen type size, as the single grid solves it.
    fn layout_alone(&mut self, ctx: &mut LayoutCtx, size: Size) {
        let spec = &self.spec;
        let whole = PixelRect {
            x: 0.0,
            y: 0.0,
            width: size.width,
            height: size.height,
        };
        let inner = content_box(whole, spec.inset);
        let grid =
            solve_cell_geometry(Size::new(inner.width, inner.height), spec.font_size, |px| {
                measure_cell(ctx, px, &spec.family)
            });
        // The frame hugs the grid, as it does where no mirror was ever up.
        let frame = PixelRect {
            width: grid.grid_width() + spec.inset.side * 2.0,
            height: grid.grid_height() + spec.inset.top + spec.inset.bottom,
            ..whole
        };
        let at = AreaCells {
            x: 0,
            y: 0,
            cols: u32::from(grid.cols),
            rows: u32::from(grid.rows),
        };
        *self.seam.marks.borrow_mut() = spec
            .panes
            .iter()
            .filter(|pane| pane.attached)
            .map(|pane| {
                placed_mark(
                    pane.pane_id,
                    frame,
                    spec.inset,
                    at,
                    true,
                    pane.agent.clone(),
                    &pane.title,
                )
            })
            .collect();
        let (moved, retyped) = self.tell((Some(grid), None));

        let Some((_, rest)) = self.children.split_last_mut() else {
            return;
        };
        let Some((surface, tiles)) = rest.split_first_mut() else {
            return;
        };
        place_surface(ctx, surface, inner, moved);
        // No box, so nothing of a mirror takes a touch.
        for tile in tiles {
            if retyped {
                tile.mark_layout_dirty();
            }
            tile.layout_child(ctx, &BoxConstraints::tight(Size::ZERO));
            tile.set_origin(Point::ZERO);
        }
    }

    /// Which children draw and read out: only the surface and the marks while alone.
    fn shown(&self) -> impl Fn(usize) -> bool + use<> {
        let (alone, last) = (self.alone, self.children.len().saturating_sub(1));
        move |at| !alone || at == 0 || at == last
    }
}

fn place_surface(ctx: &mut LayoutCtx, surface: &mut ChildPod, inner: PixelRect, moved: bool) {
    if moved {
        surface.mark_layout_dirty();
    }
    let room = Size::new(inner.width, inner.height);
    surface.layout_child(ctx, &BoxConstraints::loose(room));
    surface.set_origin(Point::new(inner.x, inner.y));
}

impl Widget for MirrorStageWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = bc.max();
        let spec = &self.spec;
        let stage = (size.width, size.height);
        let lone = matches!(spec.panes.as_slice(), [only] if only.attached);
        let arranged = if spec.solo || lone {
            None
        } else {
            let measure = |px| measure_cell(ctx, px, &spec.family);
            let shares = Shares::of(spec, self.shares.take());
            let arranged = arrange_shares(spec, &shares, stage, measure);
            self.shares = Some(shares);
            arranged
        };
        self.alone = arranged.is_none();
        match arranged {
            Some(arranged) => self.layout_panes(ctx, &arranged),
            None => self.layout_alone(ctx, size),
        }

        if let Some(marks) = self.children.last_mut() {
            marks.mark_layout_dirty();
            marks.layout_child(ctx, &BoxConstraints::loose(size));
            marks.set_origin(Point::ZERO);
        }
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let shown = self.shown();
        for (at, pod) in self.children.iter_mut().enumerate() {
            if shown(at) {
                pod.paint_child(ctx, scene);
            }
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event(&mut self.children, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        let shown = self.shown();
        for (at, pod) in self.children.iter().enumerate() {
            if shown(at) {
                pod.semantics_child(ctx);
            }
        }
    }

    fn hit_test_self(&self) -> bool {
        false
    }

    visit_children!(children);
}

/// What the frame of a pane beside the attach holds.
pub enum TileBody {
    /// A read-only grid over the pane's mirror.
    Mirror(Box<TerminalGridView>),
    /// Mirrored, but it holds no content yet.
    Waiting,
    /// Over the server's cap.
    NotShown,
}

pub struct PaneTileView {
    pub body: TileBody,
    pub inset: PaneGap,
    /// The stage well behind a mirror smaller than its box.
    pub fill: Color,
    pub ink: Color,
    /// The tile's window origin, recorded at paint: the base of a menu's anchor.
    pub origin: Rc<Cell<Point>>,
}

pub struct PaneTileWidget {
    grid: Option<ChildPod>,
    not_shown: bool,
    inset: PaneGap,
    placeholder: Option<TextLayout>,
    hint: Option<TextLayout>,
    hinting: bool,
    pill: PillInk,
    fill: Color,
    ink: Color,
    origin: Rc<Cell<Point>>,
}

#[derive(Clone, Copy, PartialEq)]
struct PillInk {
    fill: Color,
    border: Color,
    text: Color,
}

impl PillInk {
    fn current() -> PillInk {
        let colors = Palette::from_theme(&active_theme());
        PillInk {
            fill: colors.surface.with_alpha(PILL_ALPHA),
            border: colors.hairline_strong,
            text: colors.fg_muted,
        }
    }
}

impl PaneTileView {
    fn grid(&self) -> Option<&TerminalGridView> {
        match &self.body {
            TileBody::Mirror(grid) => Some(grid),
            TileBody::Waiting | TileBody::NotShown => None,
        }
    }
}

impl<State: 'static> View<State> for PaneTileView {
    type Element = PaneTileWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> PaneTileWidget {
        PaneTileWidget {
            grid: self.grid().map(|grid| build_child::<State, _>(grid, ctx)),
            not_shown: matches!(self.body, TileBody::NotShown),
            inset: self.inset,
            placeholder: None,
            hint: None,
            hinting: false,
            pill: PillInk::current(),
            fill: self.fill,
            ink: self.ink,
            origin: Rc::clone(&self.origin),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut PaneTileWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let mut flags = ChangeFlags::NONE;
        match (prev.grid(), self.grid(), element.grid.as_mut()) {
            (Some(before), Some(after), Some(pod)) => {
                flags |= rebuild_child::<State, _>(before, after, pod, ctx);
            }
            (before, after, _) => {
                if let (Some(before), Some(pod)) = (before, element.grid.as_mut()) {
                    teardown_child::<State, _>(before, pod, ctx);
                }
                element.grid = after.map(|grid| build_child::<State, _>(grid, ctx));
                if before.is_some() != after.is_some() {
                    flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
                }
            }
        }
        let not_shown = matches!(self.body, TileBody::NotShown);
        if element.not_shown != not_shown || element.fill != self.fill || element.ink != self.ink {
            element.not_shown = not_shown;
            element.fill = self.fill;
            element.ink = self.ink;
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        if element.inset != self.inset {
            element.inset = self.inset;
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        element.origin = Rc::clone(&self.origin);
        let pill = PillInk::current();
        if element.pill != pill {
            element.pill = pill;
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut PaneTileWidget, ctx: &mut BuildCtx<'_>) {
        if let (Some(grid), Some(pod)) = (self.grid(), element.grid.as_mut()) {
            teardown_child::<State, _>(grid, pod, ctx);
        }
    }
}

impl PaneTileWidget {
    fn inner(&self, size: Size) -> PixelRect {
        let frame = PixelRect {
            x: 0.0,
            y: 0.0,
            width: size.width,
            height: size.height,
        };
        content_box(frame, self.inset)
    }

    /// The pill at the top trailing corner of `inner`, while the session still has its hint.
    fn paint_hint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene, inner: PixelRect) {
        self.hinting = false;
        let Some(text) = &self.hint else {
            return;
        };
        let width = text.size().width + PILL_PAD * 2.0;
        if width + PILL_MARGIN * 2.0 > inner.width || PILL_HEIGHT > inner.height {
            return;
        }
        let Some(hint) = hint_at(ctx.frame_time()) else {
            return;
        };
        self.hinting = true;
        let origin = ctx.origin();
        let at = Point::new(
            origin.x + inner.x + inner.width - width - PILL_MARGIN,
            origin.y + inner.y + PILL_MARGIN,
        );
        let size = Size::new(width, PILL_HEIGHT);
        scene.push_layer(at, size, hint.alpha);
        scene.fill_rounded_rect(at, size, PILL_HEIGHT / 2.0, self.pill.border);
        scene.fill_rounded_rect(
            Point::new(at.x + HAIRLINE, at.y + HAIRLINE),
            Size::new(width - HAIRLINE * 2.0, PILL_HEIGHT - HAIRLINE * 2.0),
            PILL_HEIGHT / 2.0 - HAIRLINE,
            self.pill.fill,
        );
        let text_at = Point::new(
            at.x + PILL_PAD,
            at.y + (PILL_HEIGHT - text.size().height) / 2.0,
        );
        for run in text.to_scene_runs(text_at) {
            scene.draw_glyph_run(run);
        }
        scene.pop_layer();
        if hint.holds_for.is_zero() {
            ctx.request_frame();
        } else {
            ctx.request_frame_paced_at(hint.holds_for);
        }
    }
}

impl Widget for PaneTileWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = bc.max();
        let inner = self.inner(size);
        if let Some(grid) = self.grid.as_mut() {
            let room = Size::new(inner.width, inner.height);
            grid.layout_child(ctx, &BoxConstraints::loose(room));
            grid.set_origin(Point::new(inner.x, inner.y));
        }
        self.placeholder = self.not_shown.then(|| {
            let style =
                CellStyle::default().text_style(NOT_SHOWN_SIZE, self.ink, &FontFamily::default());
            ctx.text_context::<TextContext>()
                .layout(NOT_SHOWN, &style, None)
        });
        self.hint = (!self.not_shown).then(|| {
            let style = CellStyle::default().text_style(
                PILL_TEXT_SIZE,
                self.pill.text,
                &FontFamily::default(),
            );
            ctx.text_context::<TextContext>()
                .layout(WATCHING_HINT, &style, None)
        });
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        self.origin.set(origin);
        let inner = self.inner(ctx.size());
        let at = Point::new(origin.x + inner.x, origin.y + inner.y);
        let mirrored = !self.not_shown;
        if mirrored {
            scene.push_layer(origin, ctx.size(), MIRROR_OPACITY);
        }
        scene.fill_rect(at, Size::new(inner.width, inner.height), self.fill);
        if let Some(grid) = self.grid.as_mut() {
            grid.paint_child(ctx, scene);
        }
        if let Some(text) = &self.placeholder {
            let size = text.size();
            let at = Point::new(
                at.x + (inner.width - size.width).max(0.0) / 2.0,
                at.y + (inner.height - size.height).max(0.0) / 2.0,
            );
            for run in text.to_scene_runs(at) {
                scene.draw_glyph_run(run);
            }
        }
        if mirrored {
            scene.pop_layer();
            self.paint_hint(ctx, scene, inner);
        }
    }

    /// Nothing reaches the mirror: the gesture detector around the tile owns every touch.
    fn event(&mut self, _ctx: &mut EventCtx, _event: &InputEvent) -> EventResult {
        EventResult::Ignored
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        if let Some(grid) = &self.grid {
            grid.semantics_child(ctx);
        }
        if self.not_shown {
            ctx.push_node(Role::Label, |node| node.set_label(NOT_SHOWN));
        }
        if self.hinting {
            ctx.push_node(Role::Status, |node| node.set_label(WATCHING_HINT));
        }
    }

    fn visit_children(&self, visitor: &mut dyn FnMut(&ChildPod)) {
        if let Some(grid) = &self.grid {
            visitor(grid);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(size: f32) -> (f64, f64) {
        (f64::from(size) * 0.5, f64::from(size))
    }

    #[test]
    fn cells_are_whole_and_never_fall_below_one_or_past_the_axis_ceiling() {
        assert_eq!(fitting(1000.0, 7.0), 142);
        assert_eq!(fitting(70.0, 7.0), 10);
        assert_eq!(fitting(0.0, 7.0), 1);
        assert_eq!(fitting(1e9, 7.0), MAX_CELLS_PER_AXIS);
    }

    type Cells4 = (u32, u32, u32, u32);

    /// Panes 1.. at `(x, y, cols, rows)`, the first attached.
    fn spec(area: (u32, u32), rects: &[Cells4]) -> StageSpec {
        StageSpec {
            area,
            panes: rects
                .iter()
                .zip(1..)
                .map(|(&(x, y, cols, rows), pane_id)| StagePane {
                    pane_id,
                    at: AreaCells { x, y, cols, rows },
                    attached: pane_id == 1,
                    title: String::new(),
                    agent: None,
                })
                .collect(),
            separation: 0.0,
            inset: PaneGap::of(12),
            family: FontFamily::default(),
            font_size: 14.0,
            solo: false,
        }
    }

    /// Two columns split at `split`, the right one split again half way down, floored to `area`.
    fn split_at(split: f64, area: (u32, u32)) -> StageSpec {
        let left = (split * f64::from(area.0)).floor() as u32;
        let top = area.1 / 2;
        let rects = [
            (0, 0, left, area.1),
            (left, 0, area.0 - left, top),
            (left, top, area.0 - left, area.1 - top),
        ];
        spec(area, &rects)
    }

    const STAGE: (f64, f64) = (1000.0, 700.0);

    #[test]
    fn shares_take_the_whole_stage_and_never_the_echoed_cells() {
        for area in [(20, 10), (100, 40), (304, 86)] {
            let (half, top) = (area.0 / 2, area.1 / 2);
            let rects = [
                (0, 0, half, top),
                (half, 0, half, top),
                (0, top, area.0, top),
            ];
            let spec = spec(area, &rects);
            let arranged =
                arrange_shares(&spec, &Shares::of(&spec, None), STAGE, face).expect("room");
            // (500 - 24) / 7 and (350 - 20) / 14.
            assert_eq!(arranged.grid.expect("attached").0, (68, 23), "{area:?}");
            let lower = arranged.frames[2];
            assert!((lower.width - STAGE.0).abs() < 1e-6);
            assert!((lower.y + lower.height - STAGE.1).abs() < 1e-6);
        }
    }

    #[test]
    fn echoed_areas_never_move_the_attachs_cells_whatever_the_split() {
        for step in 0..400 {
            let split = 0.25 + f64::from(step) * 0.0012;
            let separation = f64::from(step % 17) * 2.0;
            let split_at = |split, area| StageSpec {
                separation,
                ..split_at(split, area)
            };
            let mut spec = split_at(split, (120, 40));
            let mut shares = Shares::of(&spec, None);
            let first = arrange_shares(&spec, &shares, STAGE, face).expect("room");
            for _ in 0..4 {
                let (cols, rows) = arrange_shares(&spec, &shares, STAGE, face)
                    .and_then(|arranged| arranged.grid)
                    .expect("room")
                    .0;
                let area = (f64::from(cols) / split).round() as u32;
                spec = split_at(split, (area, u32::from(rows)));
                shares = Shares::of(&spec, Some(shares));
                let again = arrange_shares(&spec, &shares, STAGE, face).expect("room");
                assert_eq!(again, first, "split {split}");
            }
        }
    }

    #[test]
    fn a_moved_divider_or_another_pane_replaces_the_held_shares() {
        let first = split_at(0.5, (200, 80));
        let held = || Some(Shares::of(&first, None));
        assert_eq!(
            Shares::of(&split_at(0.52, (200, 80)), held()).panes[0]
                .1
                .width,
            0.52
        );
        let mut other = first.clone();
        other.panes[2].pane_id = 9;
        assert_eq!(Shares::of(&other, held()).panes[2].0, 9);
        let mut swapped = first.clone();
        swapped.panes.swap(0, 2);
        let ids: Vec<u32> = Shares::of(&swapped, held())
            .panes
            .iter()
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(ids, [3, 2, 1], "in the layout's order");
    }

    #[test]
    fn a_share_under_the_minimum_leaves_the_attached_pane_alone() {
        let arranged = |stage| {
            let spec = split_at(0.5, (100, 40));
            arrange_shares(&spec, &Shares::of(&spec, None), stage, face)
        };
        // Ten columns of 7 px and the inset either side, in half the width.
        assert!(arranged((188.0, 700.0)).is_some());
        assert!(arranged((186.0, 700.0)).is_none());
        // Five rows of 14 px and the inset above and below.
        assert!(arranged((1000.0, 90.0)).is_some());
        assert!(arranged((1000.0, 89.0)).is_none());
    }

    #[test]
    fn the_minimum_is_judged_after_the_separation() {
        let arranged = |stage| {
            let mut spec = split_at(0.5, (100, 40));
            spec.separation = 32.0;
            arrange_shares(&spec, &Shares::of(&spec, None), stage, face)
        };
        // Half the separation comes off the one shared edge of the half: 94 + 16.
        assert!(arranged((220.0, 700.0)).is_some());
        assert!(arranged((218.0, 700.0)).is_none());
        // Its top and bottom are the stage's own.
        assert!(arranged((1000.0, 90.0)).is_some());
        assert!(arranged((1000.0, 89.0)).is_none());
    }

    fn frames(separation: f64, area: (u32, u32), rects: &[Cells4]) -> Vec<PixelRect> {
        let mut spec = spec(area, rects);
        spec.separation = separation;
        arrange_shares(&spec, &Shares::of(&spec, None), STAGE, face)
            .expect("room")
            .frames
    }

    /// The pixels between two frames, across and down; negative where their spans overlap.
    fn between(a: PixelRect, b: PixelRect) -> (f64, f64) {
        (
            (b.x - a.x - a.width).max(a.x - b.x - b.width),
            (b.y - a.y - a.height).max(a.y - b.y - b.height),
        )
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "{a} != {b}");
    }

    #[test]
    fn two_panes_stand_the_separation_apart_and_flush_with_the_stage() {
        for separation in [0.0, 12.0, 32.0] {
            let pair = frames(separation, (100, 40), &[(0, 0, 50, 40), (50, 0, 50, 40)]);
            near(between(pair[0], pair[1]).0, separation);
            near(pair[0].width, pair[1].width);
            near(pair[0].x, 0.0);
            near(pair[1].x + pair[1].width, STAGE.0);
            for frame in &pair {
                near(frame.y, 0.0);
                near(frame.height, STAGE.1);
            }

            let pair = frames(separation, (100, 40), &[(0, 0, 100, 20), (0, 20, 100, 20)]);
            near(between(pair[0], pair[1]).1, separation);
            near(pair[0].height, pair[1].height);
            near(pair[0].y, 0.0);
            near(pair[1].y + pair[1].height, STAGE.1);
            for frame in &pair {
                near(frame.x, 0.0);
                near(frame.width, STAGE.0);
            }
        }
    }

    #[test]
    fn three_panes_stand_twelve_apart_pairwise_and_none_overlaps() {
        // Thirds, so the shares meet the stage's border in floating point.
        let rects = [(0, 0, 33, 41), (33, 0, 66, 13), (33, 13, 66, 28)];
        let three = frames(12.0, (99, 41), &rects);
        near(between(three[0], three[1]).0, 12.0);
        near(between(three[0], three[2]).0, 12.0);
        near(between(three[1], three[2]).1, 12.0);
        near(three[1].x + three[1].width, STAGE.0);
        near(three[2].y + three[2].height, STAGE.1);
        near(three[0].height, STAGE.1);
    }

    #[test]
    fn a_share_narrower_than_the_separation_has_no_width_rather_than_a_negative_one() {
        let rects = [(0, 0, 60, 40), (60, 0, 1, 40), (61, 0, 39, 40)];
        let three = frames(32.0, (100, 40), &rects);
        assert_eq!(three[1].width, 0.0);
        near(between(three[0], three[2]).0, 42.0);
    }

    #[test]
    fn a_narrow_attached_pane_keeps_its_neighbours_down_to_ten_columns() {
        // The attached pane is 15 of the area's 120 columns, an eighth of the stage.
        let rects = [(0, 0, 15, 40), (15, 0, 45, 40), (60, 0, 60, 40)];
        let spec = spec((120, 40), &rects);
        let arranged =
            |width| arrange_shares(&spec, &Shares::of(&spec, None), (width, 700.0), face);
        let shown = arranged(1260.0).expect("room");
        assert_eq!(shown.grid.expect("attached").0.0, 19);
        assert_eq!(shown.frames.len(), 3);
        assert!(arranged(744.0).is_none(), "nine columns");
    }
}
