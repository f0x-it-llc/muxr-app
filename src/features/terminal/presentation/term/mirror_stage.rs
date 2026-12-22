//! The workbench stage with mirrors on: the tab's panes at their remote rects, the attach's grid in
//! the attached one, read-only tiles in the rest. Zoomed, or too small for all at the smallest type,
//! the attached pane takes the whole box and the children stay mounted: focus and watch carry on.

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
    /// Exactly one is attached.
    pub panes: Vec<StagePane>,
    pub gap: PaneGap,
    pub family: FontFamily,
    /// The smallest and largest type the font-size preference allows.
    pub font_px: (u32, u32),
    /// The chosen type size, which a pane shown alone takes.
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

    /// Every pane at its proportional frame, all at the size `fit` found.
    fn layout_panes(
        &mut self,
        ctx: &mut LayoutCtx,
        frames: &[PixelRect],
        boxes: &[(AreaCells, PixelRect)],
        (font_size, (width, height)): (f32, (f64, f64)),
    ) {
        let spec = &self.spec;
        let attached = spec.panes.iter().position(|pane| pane.attached);
        let cell = CellGeometry {
            font_size,
            width,
            height,
            cols: 1,
            rows: 1,
        };
        let interactive = attached.map(|at| {
            let (at, inner) = boxes[at];
            let grid = CellGeometry {
                cols: fitting(inner.width, width, at.cols),
                rows: fitting(inner.height, height, at.rows),
                ..cell
            };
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
                    pane.at,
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
        let frames: Vec<PixelRect> = spec
            .panes
            .iter()
            .map(|pane| proportional_frame(spec.area, pane.at, (size.width, size.height)))
            .collect();
        let boxes: Vec<(AreaCells, PixelRect)> = spec
            .panes
            .iter()
            .zip(&frames)
            .map(|(pane, frame)| (pane.at, content_box(*frame, spec.gap)))
            .collect();
        let fit = (!spec.solo)
            .then(|| {
                fit_font(&boxes, spec.font_px, |px| {
                    measure_cell(ctx, px, &spec.family)
                })
            })
            .flatten();
        self.alone = fit.is_none();
        match fit {
            Some(fit) => self.layout_panes(ctx, &frames, &boxes, fit),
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
}
