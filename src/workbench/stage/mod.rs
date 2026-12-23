//! The bars above and below the page while the stage shows the session: the tab bar and the status
//! line. Both read the mounted terminal only through `terminal::di`, so with none mounted neither
//! is built. Immersive hides them, and the frame hides the rail.

pub mod status_line;
pub mod tab_bar;

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, Rect, SemanticsCtx, Size, Widget, build_child, rebuild_child,
    route_event_single, teardown_child,
};
use frust::{AnyView, Get, GetUntracked, SizedBox, View, any, container};

use crate::AppState;
use crate::connection::{CAP_PANE_STREAMS, host_of};
use crate::features::settings::domain::entities::{RailState, WorkbenchPrefs};
use crate::features::terminal::di::{TerminalChrome, terminal_chrome};
use crate::routes::Nav;
use crate::ui::palette::Palette;

use super::commands::Runner;
use super::mode::StageMode;
use super::navigator::source::NavigatorSource;
use super::state::{STATUS_LINE_HEIGHT, TAB_BAR_HEIGHT};

/// Corner radius of the tab bar's controls and its go-to pill (design: 7).
pub const CONTROL_RADIUS: f64 = 7.0;

/// Below this stage width the split and zoom tools fold into the more menu.
pub const COMPACT_STAGE_WIDTH: f64 = 720.0;

pub fn is_compact(stage_width: Option<f64>) -> bool {
    stage_width.is_some_and(|width| width < COMPACT_STAGE_WIDTH)
}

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

/// The server's label and measured latency; empty and absent before it has reported.
pub fn server_facts(source: &NavigatorSource) -> (String, Option<u32>) {
    match source.sessions().connection.server_info.get() {
        Some(info) => (host_of(&info.endpoint).to_string(), Some(info.latency_ms)),
        None => (String::new(), None),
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

pub struct StageEnv<'a> {
    pub nav: &'a Nav,
    pub runner: &'a Rc<Runner>,
    pub colors: &'a Palette,
    /// The rail state of the window's current orientation.
    pub rail: RailState,
    pub stage_width: Option<f64>,
    pub server: &'a str,
    pub latency_ms: Option<u32>,
}

pub struct Bars {
    pub top: AnyView<AppState>,
    pub bottom: AnyView<AppState>,
}

/// Nothing to draw, so the column keeps its three slots whether or not the bars show.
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

pub fn bars(env: &StageEnv<'_>, chrome: Option<&TerminalChrome>) -> Bars {
    let Some(chrome) = chrome.filter(|chrome| !chrome.immersive) else {
        return Bars {
            top: none(),
            bottom: none(),
        };
    };
    Bars {
        top: banded(
            f64::from(TAB_BAR_HEIGHT),
            env.colors.bar,
            tab_bar::tab_bar(env, chrome),
        ),
        bottom: any(
            SizedBox::<AppState>(None, Some(f64::from(STATUS_LINE_HEIGHT)))
                .child(status_line::status_line(env, chrome)),
        ),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stage_under_720_is_compact() {
        assert!(is_compact(Some(719.0)));
        assert!(!is_compact(Some(720.0)));
        assert!(!is_compact(None));
    }
}
