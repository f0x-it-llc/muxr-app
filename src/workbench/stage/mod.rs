//! The bar above the page: the tab bar while the stage shows the session, reading the mounted
//! terminal only through `terminal::di` (immersive hides it), and the page bar over every page.

pub mod page_bar;
pub mod tab_bar;

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, Rect, SemanticsCtx, Size, Widget, build_child, rebuild_child,
    route_event_single, teardown_child,
};
use frust::{AnyView, Get, GetUntracked, NavigatorController, SizedBox, View, any, container};

use crate::AppState;
use crate::connection::{CAP_PANE_STREAMS, host_of};
use crate::features::settings::domain::entities::{RailState, WorkbenchPrefs};
use crate::features::terminal::di::{TerminalChrome, terminal_chrome};
use crate::routes::Nav;
use crate::ui::palette::Palette;

use super::commands::Runner;
use super::mode::StageMode;
use super::navigator::source::NavigatorSource;
use super::state::TAB_BAR_HEIGHT;

/// The mounted terminal's chrome while the stage shows the session. Tracked: a terminal mounting
/// or leaving wakes the reader through the navigator's attached view, the rest through the
/// terminal's own signals.
pub fn session_chrome(mode: Option<StageMode>) -> Option<TerminalChrome> {
    if mode != Some(StageMode::Session) {
        return None;
    }
    if let Some(source) = NavigatorSource::current() {
        let _ = source.attached.get();
    }
    terminal_chrome()
}

/// The server's label; empty before it has reported.
pub fn server_label(source: &NavigatorSource) -> String {
    match source.sessions().connection.server_info.get() {
        Some(info) => host_of(&info.endpoint).to_string(),
        None => String::new(),
    }
}

/// The attached tab's pane count while the stage mirrors its panes: a pane-attached session, a
/// server with pane streams and the preference on. `None` otherwise.
pub fn mirrored_panes(pane_attached: bool, prefs: WorkbenchPrefs) -> Option<usize> {
    if !(pane_attached && prefs.enabled && prefs.show_all_panes) {
        return None;
    }
    let source = NavigatorSource::current()?;
    let server = source.sessions().connection.server_info.get_untracked()?;
    if !server.supports(CAP_PANE_STREAMS) {
        return None;
    }
    let view = source.attached.get_untracked()?;
    let tab = view.tabs.iter().find(|tab| tab.is_active)?;
    Some(tab.pane_titles.len())
}

/// A press handler that opens something anchored to the pressed control's window rect.
pub type OpenAnchored = Rc<dyn Fn(&mut AppState, Rect)>;

pub struct StageEnv<'a> {
    pub nav: &'a Nav,
    pub runner: &'a Rc<Runner>,
    pub colors: &'a Palette,
    /// The rail state of the window's current orientation.
    pub rail: RailState,
    pub server: &'a str,
    pub inner: &'a NavigatorController<AppState>,
    pub source: &'a Rc<NavigatorSource>,
    /// Agents that need the user; counted only while the sidebar is hidden.
    pub waiting: usize,
    /// Opens the waiting agents anchored to the pill's window rect.
    pub open_needs_you: OpenAnchored,
    /// The stage is wide enough that `/sessions` shows the map rather than the phone's list.
    pub mapped: bool,
}

fn none() -> AnyView<AppState> {
    any(SizedBox::<AppState>(Some(0.0), Some(0.0)))
}

/// A bar of exactly `height`, filled with `fill` across the stage.
fn banded(
    height: f64,
    fill: frust::authoring::Color,
    content: impl View<AppState>,
) -> AnyView<AppState> {
    any(SizedBox::<AppState>(None, Some(height)).child(container(content).fill(fill).expand()))
}

/// `page` is the page on the stage, if one is; `chrome` the mounted terminal's otherwise.
pub fn bars(
    env: &StageEnv<'_>,
    page: Option<StageMode>,
    chrome: Option<&TerminalChrome>,
) -> AnyView<AppState> {
    if let Some(page) = page {
        return banded(
            f64::from(TAB_BAR_HEIGHT),
            env.colors.bar,
            page_bar::page_bar(env, page),
        );
    }
    let Some(chrome) = chrome.filter(|chrome| !chrome.immersive) else {
        return none();
    };
    banded(
        f64::from(TAB_BAR_HEIGHT),
        env.colors.bar,
        tab_bar::tab_bar(env, chrome),
    )
}

/// A Glyph menu anchors in window space, and only paint learns where a widget landed.
pub(super) struct AnchorProbe<V> {
    pub child: V,
    pub anchor: Rc<Cell<Rect>>,
}

pub(super) struct AnchorProbeWidget {
    child: ChildPod,
    anchor: Rc<Cell<Rect>>,
}

impl<State: 'static, V: View<State>> View<State> for AnchorProbe<V> {
    type Element = AnchorProbeWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> AnchorProbeWidget {
        AnchorProbeWidget {
            child: build_child(&self.child, ctx),
            anchor: Rc::clone(&self.anchor),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut AnchorProbeWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        // A press can land before the next paint: carry the last rect over.
        self.anchor.set(element.anchor.get());
        element.anchor = Rc::clone(&self.anchor);
        rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
    }

    fn teardown(&self, element: &mut AnchorProbeWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for AnchorProbeWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.anchor
            .set(Rect::from_origin_size(ctx.origin(), self.child.size()));
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }
}
