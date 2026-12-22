//! The workbench stage with mirrors on: the tab's panes at their remote rects, the attach's grid in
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
use super::style::CellStyle;
use super::widget::{GridPin, TerminalGridView};
use crate::features::terminal::domain::entities::AgentMark;

pub const NOT_SHOWN: &str = "not shown";

const NOT_SHOWN_SIZE: f32 = 12.0;

/// The largest type a layout is fitted with; a small tab may outgrow the preference's maximum.
pub const STAGE_FIT_MAX_PX: u32 = 36;

/// An attached pane whose share of the stage holds fewer cells than this shows alone.
const SHARE_MIN_COLS: u16 = 20;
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
    /// The tab's area in cells.
    pub area: (u32, u32),
    /// The area only echoes the attach's own size, so a rect means a share of the tab, not cells.
    pub area_follows_attach: bool,
    /// Exactly one is attached.
    pub panes: Vec<StagePane>,
    pub gap: PaneGap,
    pub family: FontFamily,
    /// The smallest and largest type a layout in the backend's own cells is fitted with.
    pub font_px: (u32, u32),
    /// The chosen type size, for a pane shown alone and for panes laid out by share.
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
}

impl StageSeam {
    pub fn tile_origin(&self, pane_id: u32) -> Rc<Cell<Point>> {
        Rc::clone(self.origins.borrow_mut().entry(pane_id).or_default())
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

/// Whole cells of `cell` px that fit `px`, at least one and at most `wanted`.
fn fitting(px: f64, cell: f64, wanted: u32) -> u16 {
    let fit = ((px + 0.01) / cell).floor();
    let wanted = wanted.clamp(1, u32::from(MAX_CELLS_PER_AXIS));
    fit.clamp(1.0, f64::from(wanted)) as u16
}

/// The largest whole size at which every pane's cells fit its box; `None` when none does.
fn fit_font(
    boxes: &[(AreaCells, PixelRect)],
    (min, max): (u32, u32),
    mut measure: impl FnMut(f32) -> (f64, f64),
) -> Option<(f32, (f64, f64))> {
    for size in (min..=max.max(min)).rev() {
        let size = size as f32;
        let (width, height) = measure(size);
        let fits = boxes.iter().all(|(at, inner)| {
            f64::from(at.cols) * width <= inner.width + 0.01
                && f64::from(at.rows) * height <= inner.height + 0.01
        });
        if fits {
            return Some((size, (width, height)));
        }
    }
    None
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

/// Where a layout puts every pane, and the one type size they share.
#[derive(Clone, Debug, PartialEq)]
struct Arrangement {
    font_size: f32,
    /// One cell's (width, height).
    cell: (f64, f64),
    /// In spec order.
    frames: Vec<PixelRect>,
    /// The attached grid's (cols, rows) and the box they are drawn in.
    grid: Option<((u16, u16), PixelRect)>,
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
        .map(|(_, share)| PixelRect {
            x: share.x * stage.0,
            y: share.y * stage.1,
            width: share.width * stage.0,
            height: share.height * stage.1,
        })
        .collect();
    let grid = attached_grid(spec, &frames, cell);
    if grid.is_some_and(|((cols, rows), _)| cols < SHARE_MIN_COLS || rows < SHARE_MIN_ROWS) {
        return None;
    }
    Some(Arrangement {
        font_size: spec.font_size,
        cell,
        frames,
        grid,
    })
}

/// Every pane in the largest type that fits them all, in the smallest box holding them, centred.
fn arrange_fitted(
    spec: &StageSpec,
    stage: (f64, f64),
    measure: impl FnMut(f32) -> (f64, f64),
) -> Option<Arrangement> {
    let boxes: Vec<(AreaCells, PixelRect)> = spec
        .panes
        .iter()
        .map(|pane| {
            let frame = proportional_frame(spec.area, pane.at, stage);
            (pane.at, content_box(frame, spec.gap))
        })
        .collect();
    let (font_size, cell) = fit_font(&boxes, spec.font_px, measure)?;
    let gap = spec.gap;
    let across = spec.panes.iter().map(|pane| (pane.at.x, pane.at.cols));
    let down = spec.panes.iter().map(|pane| (pane.at.y, pane.at.rows));
    let hugged = (
        hugging(stage.0, spec.area.0, cell.0, gap.side * 2.0, across),
        hugging(stage.1, spec.area.1, cell.1, gap.top + gap.bottom, down),
    );
    let origin = ((stage.0 - hugged.0) / 2.0, (stage.1 - hugged.1) / 2.0);
    let frames: Vec<PixelRect> = spec
        .panes
        .iter()
        .map(|pane| {
            let frame = proportional_frame(spec.area, pane.at, hugged);
            PixelRect {
                x: frame.x + origin.0,
                y: frame.y + origin.1,
                ..frame
            }
        })
        .collect();
    let grid = attached_grid(spec, &frames, cell);
    Some(Arrangement {
        font_size,
        cell,
        frames,
        grid,
    })
}

/// The shortest axis within `stage` whose share for each `(start, cells)` span holds it and `gap`.
fn hugging(
    stage: f64,
    area: u32,
    cell: f64,
    gap: f64,
    spans: impl Iterator<Item = (u32, u32)>,
) -> f64 {
    spans
        .filter(|(_, cells)| *cells > 0)
        .map(|(start, cells)| {
            let whole = f64::from(area.max(start.saturating_add(cells)));
            let cells = f64::from(cells);
            (cells * cell + gap) * whole / cells
        })
        .reduce(f64::max)
        .map_or(stage, |needed| needed.min(stage))
}

/// The attached pane's cells and content box, given its frame.
fn attached_grid(
    spec: &StageSpec,
    frames: &[PixelRect],
    cell: (f64, f64),
) -> Option<((u16, u16), PixelRect)> {
    let (pane, frame) = spec
        .panes
        .iter()
        .zip(frames)
        .find(|(pane, _)| pane.attached)?;
    let at = pane_cells(spec, pane, *frame, cell);
    let inner = content_box(*frame, spec.gap);
    let cols = fitting(inner.width, cell.0, at.cols);
    let rows = fitting(inner.height, cell.1, at.rows);
    Some(((cols, rows), inner))
}

/// The pane's cells: the layout's own, or what its frame holds where the layout states shares.
fn pane_cells(
    spec: &StageSpec,
    pane: &StagePane,
    frame: PixelRect,
    (width, height): (f64, f64),
) -> AreaCells {
    if !spec.area_follows_attach {
        return pane.at;
    }
    let inner = content_box(frame, spec.gap);
    let most = u32::from(MAX_CELLS_PER_AXIS);
    AreaCells {
        cols: u32::from(fitting(inner.width, width, most)),
        rows: u32::from(fitting(inner.height, height, most)),
        ..pane.at
    }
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
            font_size: arranged.font_size,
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
                placed_mark(
                    pane.pane_id,
                    *frame,
                    spec.gap,
                    pane_cells(spec, pane, *frame, arranged.cell),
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
        let inner = content_box(whole, spec.gap);
        let grid =
            solve_cell_geometry(Size::new(inner.width, inner.height), spec.font_size, |px| {
                measure_cell(ctx, px, &spec.family)
            });
        // The frame hugs the grid, as it does where no mirror was ever up.
        let frame = PixelRect {
            width: grid.grid_width() + spec.gap.side * 2.0,
            height: grid.grid_height() + spec.gap.top + spec.gap.bottom,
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
                    spec.gap,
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
            if spec.area_follows_attach {
                let shares = Shares::of(spec, self.shares.take());
                let arranged = arrange_shares(spec, &shares, stage, measure);
                self.shares = Some(shares);
                arranged
            } else {
                arrange_fitted(spec, stage, measure)
            }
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
    pub gap: PaneGap,
    /// The stage well behind a mirror smaller than its box.
    pub fill: Color,
    pub ink: Color,
    /// The tile's window origin, recorded at paint: the base of a menu's anchor.
    pub origin: Rc<Cell<Point>>,
}

pub struct PaneTileWidget {
    grid: Option<ChildPod>,
    not_shown: bool,
    placeholder: Option<TextLayout>,
    gap: PaneGap,
    fill: Color,
    ink: Color,
    origin: Rc<Cell<Point>>,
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
            placeholder: None,
            gap: self.gap,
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
        if element.not_shown != not_shown
            || element.gap != self.gap
            || element.fill != self.fill
            || element.ink != self.ink
        {
            element.not_shown = not_shown;
            element.gap = self.gap;
            element.fill = self.fill;
            element.ink = self.ink;
            flags |= ChangeFlags::LAYOUT | ChangeFlags::PAINT;
        }
        element.origin = Rc::clone(&self.origin);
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
        content_box(frame, self.gap)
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
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        self.origin.set(origin);
        let inner = self.inner(ctx.size());
        let at = Point::new(origin.x + inner.x, origin.y + inner.y);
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

    fn pane(cols: u32, rows: u32, width: f64, height: f64) -> (AreaCells, PixelRect) {
        let at = AreaCells {
            x: 0,
            y: 0,
            cols,
            rows,
        };
        let inner = PixelRect {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        (at, inner)
    }

    #[test]
    fn the_tightest_pane_sets_the_one_type_size_within_the_preference_bounds() {
        let roomy = pane(10, 10, 1000.0, 1000.0);
        let tight = pane(40, 10, 280.0, 1000.0);
        let size = |boxes: &[_]| fit_font(boxes, (10, 24), face).map(|(size, _)| size);
        assert_eq!(size(&[roomy, tight]), Some(14.0));
        assert_eq!(size(&[roomy]), Some(24.0));
        assert_eq!(size(&[pane(56, 10, 280.0, 100.0)]), Some(10.0));
        assert_eq!(size(&[roomy, pane(57, 10, 280.0, 100.0)]), None);
    }

    #[test]
    fn cells_never_exceed_the_pane_or_fall_below_one() {
        assert_eq!(fitting(1000.0, 7.0, 80), 80);
        assert_eq!(fitting(70.0, 7.0, 80), 10);
        assert_eq!(fitting(0.0, 7.0, 80), 1);
    }

    const GAP: PaneGap = PaneGap {
        side: 12.0,
        top: 12.0,
        bottom: 8.0,
    };

    type Cells4 = (u32, u32, u32, u32);

    /// Panes 1.. at `(x, y, cols, rows)`, the first attached.
    fn spec(area: (u32, u32), follows: bool, rects: &[Cells4]) -> StageSpec {
        StageSpec {
            area,
            area_follows_attach: follows,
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
            gap: GAP,
            family: FontFamily::default(),
            font_px: (10, STAGE_FIT_MAX_PX),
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
        spec(area, true, &rects)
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
            let spec = spec(area, true, &rects);
            let arranged =
                arrange_shares(&spec, &Shares::of(&spec, None), STAGE, face).expect("room");
            // (500 - 24) / 7 and (350 - 20) / 14.
            assert_eq!(arranged.grid.expect("attached").0, (68, 23), "{area:?}");
            assert_eq!(arranged.font_size, 14.0);
            let lower = arranged.frames[2];
            assert!((lower.width - STAGE.0).abs() < 1e-6);
            assert!((lower.y + lower.height - STAGE.1).abs() < 1e-6);
        }
    }

    #[test]
    fn echoed_areas_never_move_the_attachs_cells_whatever_the_split() {
        for step in 0..400 {
            let split = 0.25 + f64::from(step) * 0.0012;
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
        // Twenty columns of 7 px and the gap either side, in half the width.
        assert!(arranged((328.0, 700.0)).is_some());
        assert!(arranged((326.0, 700.0)).is_none());
        // Five rows of 14 px and the gap above and below.
        assert!(arranged((1000.0, 90.0)).is_some());
        assert!(arranged((1000.0, 89.0)).is_none());
    }

    #[test]
    fn fitted_frames_hug_their_cells_in_a_centred_box() {
        let quarters = [
            (0, 0, 40, 12),
            (40, 0, 40, 12),
            (0, 12, 40, 12),
            (40, 12, 40, 12),
        ];
        let arranged = arrange_fitted(&spec((80, 24), false, &quarters), STAGE, face);
        let arranged = arranged.expect("room");
        let (width, height) = arranged.cell;
        assert_eq!(arranged.font_size, 23.0);
        for frame in &arranged.frames {
            let inner = content_box(*frame, GAP);
            assert!((inner.width - 40.0 * width).abs() < 1.0, "{frame:?}");
            assert!((inner.height - 12.0 * height).abs() < 1.0, "{frame:?}");
        }
        assert_eq!(arranged.grid.expect("attached").0, (40, 12));
        let (first, last) = (arranged.frames[0], arranged.frames[3]);
        let right = STAGE.0 - last.x - last.width;
        let below = STAGE.1 - last.y - last.height;
        assert!((first.x - right).abs() < 1e-6 && (first.y - below).abs() < 1e-6);
        assert!(first.x > 0.0 && first.y > 0.0);
    }

    #[test]
    fn a_small_tab_grows_past_the_preference_up_to_the_stages_ceiling() {
        let size = |cols, rows| {
            let halves = [(0, 0, cols, rows), (cols, 0, cols, rows)];
            arrange_fitted(&spec((cols * 2, rows), false, &halves), STAGE, face)
                .map(|arranged| arranged.font_size)
        };
        assert_eq!(size(30, 20), Some(31.0));
        assert_eq!(size(10, 5), Some(STAGE_FIT_MAX_PX as f32));
        assert_eq!(size(96, 20), None, "too wide at the smallest type");
    }

    #[test]
    fn an_uneven_layout_keeps_every_pane_whole_in_its_hugged_box() {
        let rects = [(0, 0, 50, 40), (50, 0, 50, 15), (50, 15, 50, 25)];
        // The area is short of the panes' extent, which widens it to them.
        for area in [(100, 40), (90, 30)] {
            let arranged = arrange_fitted(&spec(area, false, &rects), STAGE, face).expect("room");
            for (frame, (_, _, cols, rows)) in arranged.frames.iter().zip(rects) {
                let inner = content_box(*frame, GAP);
                assert!(inner.width + 0.01 >= f64::from(cols) * arranged.cell.0);
                assert!(inner.height + 0.01 >= f64::from(rows) * arranged.cell.1);
            }
            assert_eq!(arranged.grid.expect("attached").0, (50, 40));
        }
    }
}
