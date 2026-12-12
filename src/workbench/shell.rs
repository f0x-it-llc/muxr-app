//! The workbench frame `shell_page` mounts on a tablet: a strip and a navigator column beside a
//! stage hosting the inner navigator, whose pages read the stage's own size. Which columns show
//! follows the rail state for the window's orientation, read at layout, not at build.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult, InputEvent,
    LayoutCtx, PaintCtx, PaintScene, Point, SemanticsCtx, Size, View, Widget, build_child,
    rebuild_child, route_event_single, teardown_child,
};
use frust::{
    Component, CrossAxisAlignment, GetUntracked, NavigatorController, Owner, RwSignal, Set,
    SizedBox, WindowInsets, WindowMetrics, column, component, navigator, provide_context, row,
    safe_area, semantics, shortcuts, spawn_local,
};

use crate::AppState;
use crate::features::servers::di::{ServersSwitcherController, expect_servers_controller};
use crate::features::sessions::di::{
    close_info_sheet, request_info_sheet_reopen, take_info_sheet_reopen,
};
use crate::features::settings::di::expect_preferences_repository;
use crate::features::settings::domain::entities::{Orientation, RailState, WorkbenchPrefs};
use crate::features::terminal::di::discard_parked_terminal;
use crate::features::terminal::domain::feed::LinkStatus;
use crate::responsive::{Responsive, SizeClass};
use crate::routes::{Nav, stage_transition};
use crate::ui::palette::{Palette, active_theme};

use super::commands::{COMMANDS, Group, Runner};
use super::mode::mode_of;
use super::navigator::source::NavigatorSource;
use super::navigator::view::navigator_view;
use super::presentation::workbench_prefs_handle;
use super::stage::{StageEnv, bars, server_facts, session_chrome};
use super::state::{
    corner_clearance, effective_rail, navigator_width, stage_insets, stage_metrics, strip_width,
    without_bars,
};
use super::strip::strip_view;

pub const STRIP_LABEL: &str = "Servers and modes";
pub const NAVIGATOR_LABEL: &str = "Navigator";

/// What the commands that open a later surface ask for. Nothing renders from it yet: the
/// palette, the sessions filter and the inspector read these when they land.
#[derive(Clone, Copy)]
pub struct WorkbenchUi {
    pub palette_open: RwSignal<bool>,
    /// Bumped by each request, so a repeat request is seen.
    pub filter_focus_requests: RwSignal<u64>,
    pub inspector_open: RwSignal<bool>,
    /// Set once a workbench chord has fired: evidence of a hardware keyboard, which nothing else
    /// reports, so the status line's shortcut hint waits for it.
    pub chord_fired: RwSignal<bool>,
    /// Bumped once each time the mounted terminal loses its pane: the navigator opens on that
    /// session's tabs to pick another.
    pub reveal_navigator_requests: RwSignal<u64>,
    pane_gone_seen: RwSignal<bool>,
    /// A sheet a Compact page opens once on its next build: what a transient Tablet surface
    /// becomes when the window crosses the size-class line.
    pub reopen_as_sheet: RwSignal<Option<SheetKind>>,
    /// What the last `shell_page` build mounted and under which shell placement, so the next one
    /// can tell a change from a repeat.
    last_arrangement: RwSignal<Option<(u64, Arrangement)>>,
}

/// The sheet a docked Tablet panel becomes on Compact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetKind {
    SessionInfo,
    Process,
}

/// What `shell_page` mounted: the window's size class and whether that was the workbench frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrangement {
    pub class: SizeClass,
    pub workbench: bool,
}

thread_local! {
    static UI: RefCell<Option<WorkbenchUi>> = const { RefCell::new(None) };
}

impl WorkbenchUi {
    /// The one per app instance, kept under the root owner so it outlives the frame that asked.
    pub fn ensure() -> WorkbenchUi {
        UI.with(|cell| {
            if let Some(ui) = *cell.borrow()
                && ui.palette_open.try_get_untracked().is_some()
            {
                return ui;
            }
            let ui = in_root_owner(|| WorkbenchUi {
                palette_open: RwSignal::new(false),
                filter_focus_requests: RwSignal::new(0),
                inspector_open: RwSignal::new(false),
                chord_fired: RwSignal::new(false),
                reveal_navigator_requests: RwSignal::new(0),
                pane_gone_seen: RwSignal::new(false),
                reopen_as_sheet: RwSignal::new(None),
                last_arrangement: RwSignal::new(None),
            });
            *cell.borrow_mut() = Some(ui);
            ui
        })
    }

    /// Records what this build mounts and answers the arrangement the previous build of the same
    /// shell `placement` mounted: `None` on a placement's first build, which also drops any
    /// terminal parked by an earlier shell. Calls [`Self::on_class_change`] when the class moved.
    pub fn observe_arrangement(&self, now: Arrangement, placement: u64) -> Option<Arrangement> {
        let last = self.last_arrangement.get_untracked();
        if last.map(|(_, arrangement)| arrangement) != Some(now)
            || last.map(|(id, _)| id) != Some(placement)
        {
            self.last_arrangement.set(Some((placement, now)));
        }
        let Some((id, before)) = last else {
            discard_parked_terminal();
            return None;
        };
        if id != placement {
            discard_parked_terminal();
            return None;
        }
        if before.class != now.class {
            self.on_class_change(before.class, now.class);
        }
        Some(before)
    }

    /// The window crossed the size-class line: each transient surface takes its other form.
    /// Nothing here navigates.
    pub fn on_class_change(&self, from: SizeClass, to: SizeClass) {
        debug_assert_ne!(from, to);
        match to {
            SizeClass::Compact => {
                if self.palette_open.get_untracked() {
                    self.palette_open.set(false);
                }
                if self.inspector_open.get_untracked() {
                    self.inspector_open.set(false);
                    request_info_sheet_reopen();
                }
                self.close_rail_peek();
                self.close_drawer();
            }
            SizeClass::Tablet => {
                // The docked inspector takes the sheet's place; with the workbench off the
                // phone's sheet stays as it is.
                if workbench_prefs_handle().get_untracked().enabled && close_info_sheet() {
                    self.inspector_open.set(true);
                }
                // A sheet that was never opened is dropped: a docked panel takes its place.
                if take_info_sheet_reopen() {
                    self.inspector_open.set(true);
                }
                if self.reopen_as_sheet.get_untracked() == Some(SheetKind::Process) {
                    self.dock_process();
                }
                if self.reopen_as_sheet.get_untracked().is_some() {
                    self.reopen_as_sheet.set(None);
                }
            }
        }
    }

    /// Raises [`Self::reveal_navigator_requests`] on the edge into a gone pane, a tick later: a
    /// build must not write a signal another build reads.
    pub fn note_pane_gone(&self, gone: bool) {
        if self.pane_gone_seen.get_untracked() == gone {
            return;
        }
        self.pane_gone_seen.set(gone);
        if gone {
            let requests = self.reveal_navigator_requests;
            spawn_local(async move { requests.set(requests.get_untracked() + 1) });
        }
    }

    /// Taken once: the next Compact page build asks and gets it, the build after gets nothing.
    pub fn take_reopen_as_sheet(&self) -> Option<SheetKind> {
        let kind = self.reopen_as_sheet.get_untracked()?;
        self.reopen_as_sheet.set(None);
        Some(kind)
    }

    /// The rail peek arrives in a later phase, which fills this in.
    fn close_rail_peek(&self) {}

    /// The drawer arrives in a later phase, which fills this in.
    fn close_drawer(&self) {}

    /// The docked process panel arrives in a later phase, which fills this in.
    fn dock_process(&self) {}
}

fn in_root_owner<T>(make: impl FnOnce() -> T) -> T {
    let Some(mut owner) = Owner::current() else {
        return make();
    };
    while let Some(parent) = owner.parent() {
        owner = parent;
    }
    owner.with(make)
}

/// No app bar, FAB or card-switcher stage: the frame replaces all three.
pub(crate) fn workbench_page(
    inner: &NavigatorController<AppState>,
    nav: &Nav,
    rule: Responsive,
    prefs: WorkbenchPrefs,
    window: Option<WindowMetrics>,
) -> impl View<AppState> {
    let switcher = expect_servers_controller();
    if switcher.open.get_untracked() {
        switcher.close_stage();
    }
    switcher.set_strip_mounted(true);
    let landing = nav.clone();
    let mut pages = navigator(inner, move || landing.landing_page()).transition(stage_transition());
    if let Some(route) = nav.landing_route() {
        pages = pages.root_route(route);
    }
    let scaffold = frust::scaffold(nav.route_observer().observe(pages));
    // Before the stage: a `/sessions` page mounting this frame finds the poller to reuse.
    let source = NavigatorSource::ensure();

    // Tracked: a terminal mounting, leaving or going immersive re-lays the columns.
    let chrome = session_chrome(mode_of(&nav.route_observer().path()));
    let immersive = chrome.as_ref().is_some_and(|chrome| chrome.immersive);
    let rails = [Orientation::Landscape, Orientation::Portrait].map(|orientation| {
        if immersive {
            RailState::Hidden
        } else {
            effective_rail(prefs.rail, orientation, rule.band)
        }
    });
    // The window's orientation picks the rail the columns lay out by, as `RailColumnWidget` does.
    let index = window.map_or(0, |window| {
        match Orientation::of(window.size.width, window.size.height) {
            Orientation::Landscape => 0,
            Orientation::Portrait => 1,
        }
    });
    let bars_shown = chrome.as_ref().is_some_and(|chrome| !chrome.immersive);
    let metrics = window.map(|window| {
        let stage = stage_metrics(window, rails[index]);
        if bars_shown {
            without_bars(stage)
        } else {
            stage
        }
    });
    let colors = Palette::from_theme(&active_theme());
    let orientation = Rc::new(Cell::new(Orientation::Landscape));
    let ui = WorkbenchUi::ensure();
    ui.note_pane_gone(
        chrome
            .as_ref()
            .is_some_and(|chrome| chrome.link == Some(LinkStatus::PaneGone)),
    );
    let runner = Rc::new(Runner::new(
        nav.clone(),
        ui,
        workbench_prefs_handle(),
        expect_preferences_repository(),
        Rc::clone(&orientation),
    ));
    let (server, latency_ms) = server_facts(&source);
    let env = StageEnv {
        nav,
        runner: &runner,
        colors: &colors,
        rail: rails[index],
        stage_width: metrics.map(|metrics| metrics.size.width),
        server: &server,
        latency_ms,
    };
    let bars = bars(&env, chrome.as_ref());
    let page = column::<AppState>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .child(bars.top)
        .flex(1, scaffold)
        .child(bars.bottom);
    let stage = StageView {
        child: page,
        metrics,
        leading_hidden: rails.map(|rail| strip_width(rail) == 0.0),
        fill: if chrome.is_some() && !immersive {
            colors.void
        } else {
            colors.page
        },
    };
    let frame = safe_area(
        row()
            .child(rail_column(
                strip_view(nav),
                rails.map(strip_width),
                true,
                &colors,
                &orientation,
            ))
            .child(rail_column(
                semantics(navigator_view(nav, inner, &source)).label(NAVIGATOR_LABEL),
                rails.map(navigator_width),
                false,
                &colors,
                &orientation,
            ))
            .flex(1, stage)
            .child(component(SourceLifetime(source, switcher)))
            .cross_axis(CrossAxisAlignment::Stretch),
    )
    .bottom(false)
    .right(false);
    bind_commands(frame, &runner)
}

/// Every chord of the registry, global, so a focused widget that handles the key still wins.
/// Only this frame registers them: a phone, or the preference off, has none.
fn bind_commands<V: View<AppState>>(frame: V, runner: &Rc<Runner>) -> impl View<AppState> + use<V> {
    let mut bound = shortcuts(frame);
    for group in Group::ALL {
        bound = bound.group(group.name());
        for command in COMMANDS.iter().filter(|command| command.group == group) {
            let Some(chord) = command.chord else {
                continue;
            };
            let runner = Rc::clone(runner);
            let id = command.id;
            bound = bound.global(chord, command.label, move |_: &mut AppState| {
                let ui = runner.ui();
                if !ui.chord_fired.get_untracked() {
                    ui.chord_fired.set(true);
                }
                runner.run(id);
            });
        }
    }
    bound
}

/// Holds the frame's [`NavigatorSource`] for as long as the frame is mounted, disposing it with
/// the frame.
struct SourceLifetime(Rc<NavigatorSource>, Arc<ServersSwitcherController>);

struct SourceGuard(Rc<NavigatorSource>, Arc<ServersSwitcherController>);

impl Drop for SourceGuard {
    fn drop(&mut self) {
        self.0.dispose();
        self.1.set_strip_mounted(false);
    }
}

impl Component for SourceLifetime {
    type State = SourceGuard;

    fn init(&self) -> SourceGuard {
        SourceGuard(Rc::clone(&self.0), Arc::clone(&self.1))
    }

    fn build(&self, _state: &mut SourceGuard) -> impl View<SourceGuard> {
        SizedBox::<SourceGuard>(Some(0.0), Some(0.0))
    }
}

/// Hosts the stage under an owner of its own that provides the stage-sized [`WindowMetrics`], so
/// every page below reads that, while the frame above keeps the window's. Starts the content below
/// the window's top corners.
struct StageView<V> {
    child: V,
    metrics: Option<WindowMetrics>,
    /// `[landscape, portrait]`: no strip column stands at the top-leading corner.
    leading_hidden: [bool; 2],
    /// Painted under the page and through the bottom and trailing insets, which the frame leaves
    /// to its columns.
    fill: Color,
}

struct StageWidget {
    child: ChildPod,
    owner: Owner,
    leading_hidden: [bool; 2],
    fill: Color,
}

impl<State: 'static, V: View<State>> View<State> for StageView<V> {
    type Element = StageWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> StageWidget {
        let owner = Owner::new();
        let child = owner.with(|| {
            if let Some(metrics) = self.metrics {
                provide_context(metrics);
            }
            build_child(&self.child, ctx)
        });
        StageWidget {
            child,
            owner,
            leading_hidden: self.leading_hidden,
            fill: self.fill,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut StageWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let owner = element.owner.clone();
        let mut flags = owner.with(|| {
            if let Some(metrics) = self.metrics {
                provide_context(metrics);
            }
            rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
        });
        if prev.leading_hidden != self.leading_hidden {
            element.leading_hidden = self.leading_hidden;
            flags |= ChangeFlags::LAYOUT;
        }
        if prev.fill != self.fill {
            element.fill = self.fill;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut StageWidget, ctx: &mut BuildCtx<'_>) {
        let owner = element.owner.clone();
        owner.with(|| teardown_child(&self.child, &mut element.child, ctx));
        owner.cleanup();
    }
}

impl Widget for StageWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let window = ctx.window_size();
        let index = match Orientation::of(window.width, window.height) {
            Orientation::Landscape => 0,
            Orientation::Portrait => 1,
        };
        let insets = ctx.window_insets();
        let corners = insets.corner_insets;
        let top = corner_clearance(
            corners.top_left.height,
            corners.top_right.height,
            !self.leading_hidden[index],
        );
        let finite = |max: f64, min: f64| if max.is_finite() { max } else { min };
        let width = finite(bc.max().width, bc.min().width);
        let height = finite(bc.max().height, bc.min().height);
        let pad = insets.padding();
        let content = Size::new(
            (width - pad.right).max(0.0),
            (height - top - pad.bottom).max(0.0),
        );
        let child = &mut self.child;
        ctx.with_window_insets(stage_content_insets(insets), |ctx| {
            child.layout_child(ctx, &BoxConstraints::tight(content));
        });
        self.child.set_origin(Point::new(0.0, top));
        bc.constrain(Size::new(width, height))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        scene.fill_rect(ctx.origin(), ctx.size(), self.fill);
        let insets = stage_content_insets(ctx.window_insets());
        let child = &mut self.child;
        ctx.with_window_insets(insets, |ctx| child.paint_child(ctx, scene));
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }

    fn hit_test_self(&self) -> bool {
        false
    }

    frust::authoring::visit_children!(child);
}

/// What the stage's page reads: the frame leaves the bottom and trailing insets unconsumed so its
/// columns can paint through them, and the stage keeps its content out of them by consuming them
/// here.
fn stage_content_insets(insets: WindowInsets) -> WindowInsets {
    stage_insets(insets.consuming(false, false, true, true))
}

fn rail_column<V: View<AppState>>(
    child: V,
    widths: [f64; 2],
    clears_corner: bool,
    colors: &Palette,
    orientation: &Rc<Cell<Orientation>>,
) -> RailColumnView<V> {
    RailColumnView {
        child,
        widths,
        clears_corner,
        fill: colors.surface,
        orientation: Rc::clone(orientation),
    }
}

/// `widths` is `[landscape, portrait]`; a zero width hides the column from paint, input and the
/// accessibility tree. The leading column starts its content below the top-leading window control.
struct RailColumnView<V> {
    child: V,
    widths: [f64; 2],
    clears_corner: bool,
    fill: Color,
    /// Written at layout with the window's orientation, for the commands that act on the rail.
    orientation: Rc<Cell<Orientation>>,
}

struct RailColumnWidget {
    child: ChildPod,
    widths: [f64; 2],
    clears_corner: bool,
    fill: Color,
    shown: bool,
    orientation: Rc<Cell<Orientation>>,
}

impl<State: 'static, V: View<State>> View<State> for RailColumnView<V> {
    type Element = RailColumnWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> RailColumnWidget {
        RailColumnWidget {
            child: build_child(&self.child, ctx),
            widths: self.widths,
            clears_corner: self.clears_corner,
            fill: self.fill,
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
        if prev.widths != self.widths || prev.clears_corner != self.clears_corner {
            element.widths = self.widths;
            element.clears_corner = self.clears_corner;
            flags |= ChangeFlags::LAYOUT;
        }
        if prev.fill != self.fill {
            element.fill = self.fill;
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
        let orientation = Orientation::of(window.width, window.height);
        self.orientation.set(orientation);
        let width = match orientation {
            Orientation::Landscape => self.widths[0],
            Orientation::Portrait => self.widths[1],
        };
        self.shown = width > 0.0;
        let height = if bc.max().height.is_finite() {
            bc.max().height
        } else {
            bc.min().height
        };
        let top = if self.clears_corner {
            ctx.window_insets().corner_insets.top_left.height.max(0.0)
        } else {
            0.0
        };
        let bottom = ctx.window_insets().padding().bottom;
        let content = if self.shown {
            Size::new(width, (height - top - bottom).max(0.0))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::settings::domain::entities::RailState;

    #[test]
    fn the_strip_shows_unless_the_rail_is_hidden() {
        assert_eq!(strip_width(RailState::Expanded), 56.0);
        assert_eq!(strip_width(RailState::Strip), 56.0);
        assert_eq!(strip_width(RailState::Hidden), 0.0);
    }

    #[test]
    fn the_navigator_column_shows_only_when_expanded() {
        assert_eq!(navigator_width(RailState::Expanded), 272.0);
        assert_eq!(navigator_width(RailState::Strip), 0.0);
        assert_eq!(navigator_width(RailState::Hidden), 0.0);
    }
}
