//! The rail's moving parts: the animated column, the overlay form (peek and drawer) that follows
//! the finger, and the back token that lets a Back press close the overlay before anything else.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::ui::list_row::list_row;
use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult, InputEvent,
    LayoutCtx, PaintCtx, PaintScene, Point, SemanticsCtx, Size, View, Widget, build_child,
    rebuild_child, route_event_single, teardown_child,
};
use frust::motion::animated_size;
use frust::{
    CrossAxisAlignment, EdgePanEdge, EdgePanEnd, EdgePanUpdate, Get, NavigatorController,
    PopResult, Set, SizedBox, column, container, edge_pan, icon, icons, safe_area, stack,
};
use frust_glyph::{GlyphDockMode, GlyphDockSide, glyph_docked};

use crate::AppState;
use crate::features::settings::domain::entities::Orientation;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;

use super::commands::{CommandId, Runner};
use super::shell::WorkbenchUi;
use super::state::{EDGE_ZONE, OVERLAY_WIDTH, settles_open};

const HANDLE_WIDTH: f64 = 5.0;
const HANDLE_HEIGHT: f64 = 72.0;
const HANDLE_ALPHA: f32 = 0.45;
pub const OVERLAY_LABEL: &str = "Rail";
pub const EXIT_IMMERSIVE_LABEL: &str = "Exit immersive";
pub const EXIT_FOCUS_LABEL: &str = "Exit focus";
const EXIT_ICON_SIZE: f64 = 20.0;

thread_local! {
    static BACK: RefCell<Option<NavigatorController<AppState>>> = const { RefCell::new(None) };
    static BACK_TICKET: Cell<u64> = const { Cell::new(0) };
}

/// The navigator whose only job is to hold a page while the overlay is open: back arbitration ranks
/// the last-wired navigator first, so a press pops this page, and that closes the overlay.
pub fn back_navigator() -> NavigatorController<AppState> {
    BACK.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(NavigatorController::new)
            .clone()
    })
}

/// Called as the overlay opens.
pub(super) fn hold_back(ui: WorkbenchUi) {
    let nav = back_navigator();
    let ticket = BACK_TICKET.with(|t| {
        t.set(t.get() + 1);
        t.get()
    });
    if !nav.is_mounted() {
        return;
    }
    nav.push_for_result(
        || SizedBox::<AppState>(Some(0.0), Some(0.0)),
        move |_state: &mut AppState, _result: PopResult| {
            // Only a press of Back reaches here with the ticket unchanged: closing by hand moves it.
            if BACK_TICKET.with(Cell::get) == ticket {
                ui.overlay_open.set(false);
            }
        },
    );
}

/// Called as the overlay closes by hand.
pub(super) fn release_back() {
    BACK_TICKET.with(|t| t.set(t.get() + 1));
    let nav = back_navigator();
    if nav.depth() > 1 {
        nav.pop();
    }
}

/// Where the frame mounts [`back_navigator`]: zero size, never seen.
pub fn back_host() -> impl View<AppState> {
    let nav = back_navigator();
    SizedBox::<AppState>(Some(0.0), Some(0.0)).child(frust::navigator(&nav, || {
        SizedBox::<AppState>(Some(0.0), Some(0.0))
    }))
}

/// What the overlay needs of the frame that hosts it.
pub struct OverlayEnv<'a> {
    pub ui: WorkbenchUi,
    /// The rail is out of the layout, so there is an overlay form to open.
    pub available: bool,
    /// A swipe from the edge may open it.
    pub edge: bool,
    /// The Full band draws a handle hint where the swipe starts.
    pub handle: bool,
    pub colors: &'a Palette,
}

/// The panel's foot while immersive or focused: the sidebar above, the way out below. The press
/// runs `exit`, the command the palette runs, then closes the overlay.
pub fn with_exit_row<P: View<AppState>>(
    panel: P,
    exit: CommandId,
    runner: &Rc<Runner>,
    colors: &Palette,
) -> impl View<AppState> + use<P> {
    let runner = Rc::clone(runner);
    let label = if exit == CommandId::Focus {
        EXIT_FOCUS_LABEL
    } else {
        EXIT_IMMERSIVE_LABEL
    };
    let row = list_row::<AppState>(label)
        .leading(
            icon(icons::FULLSCREEN_EXIT)
                .size(EXIT_ICON_SIZE)
                .color(colors.fg),
        )
        .on_press(move |_state: &mut AppState| {
            runner.run(exit);
            runner.ui().close_overlay();
        });
    column::<AppState>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .flex(1, panel)
        .child(container(safe_area(row).top(false).left(false).right(false)).fill(colors.surface))
}

/// `content` with the rail's overlay form over its leading edge: a swipe from the edge pulls it
/// out under the finger, a scrim tap closes it and a swipe back inside it closes it too.
pub fn overlay_frame<C: View<AppState>, P: View<AppState>>(
    content: C,
    panel: P,
    env: &OverlayEnv<'_>,
) -> impl View<AppState> + use<C, P> {
    let ui = env.ui;
    let open = env.available && ui.overlay_open.get();
    let progress = if env.available {
        ui.overlay_progress.get()
    } else {
        None
    };
    let shown = env.handle && !open && progress.is_none();
    let amber = env.colors.amber.components;
    let hint = HandleHint {
        show: shown,
        color: Color::new([amber[0], amber[1], amber[2], HANDLE_ALPHA]),
    };
    let opener = edge_pan(stack::<AppState>().child(content).child(hint))
        .edge(EdgePanEdge::Leading)
        .zone(EDGE_ZONE)
        .extent(OVERLAY_WIDTH as f32)
        .enabled(env.edge && !open)
        .on_update(move |_state: &mut AppState, update: EdgePanUpdate| {
            ui.overlay_progress.set(Some(f64::from(update.progress)));
        })
        .on_end(move |_state: &mut AppState, end: EdgePanEnd| {
            ui.finish_pan(settles_open(end.progress, end.velocity));
        })
        .on_cancel(move |_state: &mut AppState| ui.finish_pan(false));
    let closer = edge_pan(panel)
        .edge(EdgePanEdge::Trailing)
        .zone(OVERLAY_WIDTH as f32)
        .extent(OVERLAY_WIDTH as f32)
        .enabled(open)
        .on_update(move |_state: &mut AppState, update: EdgePanUpdate| {
            ui.overlay_progress
                .set(Some(1.0 - f64::from(update.progress)));
        })
        .on_end(move |_state: &mut AppState, end: EdgePanEnd| {
            ui.finish_pan(settles_open(1.0 - end.progress, -end.velocity));
        })
        .on_cancel(move |_state: &mut AppState| ui.finish_pan(true));
    glyph_docked(opener, closer)
        .side(GlyphDockSide::Leading)
        .mode(GlyphDockMode::Overlay)
        .width(OVERLAY_WIDTH)
        .open(open)
        .progress(progress)
        .scrim(true)
        .divider(false)
        .on_request_close(move |_state: &mut AppState| ui.close_overlay())
        .semantics_label(OVERLAY_LABEL)
}

/// A column that animates between widths: `animated_size` hands it the extent and it lays its
/// child out at the full width, so the content is revealed by the clip and never reflows.
pub fn animated_column<V: View<AppState>>(
    child: V,
    full: f64,
    target: f64,
    colors: &Palette,
    orientation: &Rc<Cell<Orientation>>,
) -> impl View<AppState> + use<V> {
    animated_size(rail_column(child, full, colors, orientation)).width(target)
}

/// A column of fixed width, for the overlay's panel.
pub fn rail_column<V: View<AppState>>(
    child: V,
    full: f64,
    colors: &Palette,
    orientation: &Rc<Cell<Orientation>>,
) -> RailColumnView<V> {
    RailColumnView {
        child,
        full,
        fill: colors.surface,
        rule: colors.hairline,
        orientation: Rc::clone(orientation),
    }
}

/// A tight width from the parent is the extent to show; otherwise the column is `full` wide. A zero
/// extent hides it from paint, input and the accessibility tree. It stands at the leading edge, so
/// its content starts below the top-leading window control. A hairline rules its trailing edge,
/// over the content's last pixel.
pub struct RailColumnView<V> {
    child: V,
    full: f64,
    fill: Color,
    rule: Color,
    /// Written at layout with the window's orientation, for the commands that act on the rail.
    orientation: Rc<Cell<Orientation>>,
}

pub struct RailColumnWidget {
    child: ChildPod,
    full: f64,
    fill: Color,
    rule: Color,
    shown: bool,
    orientation: Rc<Cell<Orientation>>,
}

impl<State: 'static, V: View<State>> View<State> for RailColumnView<V> {
    type Element = RailColumnWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> RailColumnWidget {
        RailColumnWidget {
            child: build_child(&self.child, ctx),
            full: self.full,
            fill: self.fill,
            rule: self.rule,
            shown: false,
            orientation: Rc::clone(&self.orientation),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut RailColumnWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let mut flags = rebuild_child(&prev.child, &self.child, &mut element.child, ctx);
        element.orientation = Rc::clone(&self.orientation);
        if prev.full != self.full {
            element.full = self.full;
            flags |= ChangeFlags::LAYOUT;
        }
        if prev.fill != self.fill || prev.rule != self.rule {
            element.fill = self.fill;
            element.rule = self.rule;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut RailColumnWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for RailColumnWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let window = ctx.window_size();
        self.orientation
            .set(Orientation::of(window.width, window.height));
        let tight = bc.max().width.is_finite() && bc.min().width >= bc.max().width;
        let width = if tight { bc.max().width } else { self.full };
        self.shown = width > 0.0;
        let height = if bc.max().height.is_finite() {
            bc.max().height
        } else {
            bc.min().height
        };
        let top = ctx.window_insets().corner_insets.top_left.height.max(0.0);
        let bottom = ctx.window_insets().padding().bottom;
        let content = if self.shown {
            Size::new(self.full, (height - top - bottom).max(0.0))
        } else {
            Size::ZERO
        };
        let insets = ctx.window_insets().consuming(false, false, false, true);
        let child = &mut self.child;
        ctx.with_window_insets(insets, |ctx| {
            child.layout_child(ctx, &BoxConstraints::tight(content));
        });
        self.child.set_origin(Point::new(0.0, top));
        bc.constrain(Size::new(width, height))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        if !self.shown {
            return;
        }
        scene.fill_rect(ctx.origin(), ctx.size(), self.fill);
        let insets = ctx.window_insets().consuming(false, false, false, true);
        let child = &mut self.child;
        ctx.with_window_insets(insets, |ctx| child.paint_child(ctx, scene));
        let size = ctx.size();
        let edge = Point::new(ctx.origin().x + size.width - HAIRLINE, ctx.origin().y);
        scene.fill_rect(edge, Size::new(HAIRLINE, size.height), self.rule);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        if !self.shown {
            return EventResult::Ignored;
        }
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        if self.shown {
            self.child.semantics_child(ctx);
        }
    }

    fn hit_test_self(&self) -> bool {
        self.shown
    }

    fn visit_focus_children(&self, visitor: &mut dyn FnMut(&ChildPod)) {
        if self.shown {
            visitor(&self.child);
        }
    }

    frust::authoring::visit_children!(child);
}

/// The 5x72 pill at the left edge that says the rail can be swiped out. It takes no input.
struct HandleHint {
    show: bool,
    color: Color,
}

struct HandleWidget {
    show: bool,
    color: Color,
}

impl<State: 'static> View<State> for HandleHint {
    type Element = HandleWidget;

    fn build(&self, _ctx: &mut BuildCtx<'_>) -> HandleWidget {
        HandleWidget {
            show: self.show,
            color: self.color,
        }
    }

    fn rebuild(
        &self,
        _prev: &Self,
        element: &mut HandleWidget,
        _ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        if element.show == self.show && element.color == self.color {
            return ChangeFlags::NONE;
        }
        element.show = self.show;
        element.color = self.color;
        ChangeFlags::PAINT
    }

    fn teardown(&self, _element: &mut HandleWidget, _ctx: &mut BuildCtx<'_>) {}
}

impl Widget for HandleWidget {
    fn layout(&mut self, _ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let pick = |max: f64, min: f64| if max.is_finite() { max } else { min };
        bc.constrain(Size::new(
            pick(bc.max().width, bc.min().width),
            pick(bc.max().height, bc.min().height),
        ))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        if !self.show {
            return;
        }
        let origin = ctx.origin();
        let at = Point::new(
            origin.x,
            origin.y + (ctx.size().height - HANDLE_HEIGHT) / 2.0,
        );
        scene.fill_rounded_rect(
            at,
            Size::new(HANDLE_WIDTH, HANDLE_HEIGHT),
            HANDLE_WIDTH / 2.0,
            self.color,
        );
    }

    fn hit_test_self(&self) -> bool {
        false
    }
}
