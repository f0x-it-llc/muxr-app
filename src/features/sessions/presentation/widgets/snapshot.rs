//! A server's last [`PageSnapshot`] as a picture: [`sessions_snapshot`] draws its bar and server
//! strip inside [`Inert`], which forwards no events. Needs no state value, controller or poll;
//! assumes a heartbeat at rest.

use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, SemanticsCtx, Size, Widget, build_child, rebuild_child, teardown_child,
};
use frust::{Axis, CrossAxisAlignment, FlexView, SizedBox, View, flexible, icons, inflexible};
use frust_glyph::{TitleDirection, TitlePosition, app_bar};

use crate::connection::ServerInfo;
use crate::features::servers::domain::entities::PageSnapshot;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::topbar::{bar_icon, brand_leading};

use super::super::heartbeat::HeartbeatVisual;
use super::super::pages::SessionsState;
use super::server_strip::server_strip;
use super::{host_of, page_tone};

const FALLBACK_TITLE: &str = "muxrd";
const SETTINGS_LABEL: &str = "Settings";

/// Snapshots built in this process: what a suite reads to prove a closed stage builds none.
static BUILT: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn built() -> usize {
    BUILT.load(Ordering::Relaxed)
}

pub fn sessions_snapshot<S: 'static>(page: &PageSnapshot) -> impl View<S> {
    BUILT.fetch_add(1, Ordering::Relaxed);
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let title = page
        .info
        .as_ref()
        .map_or(FALLBACK_TITLE.to_string(), |info| {
            host_of(&info.endpoint).to_string()
        });
    let bar = app_bar::<SessionsState>(title)
        .title_direction(TitleDirection::Forward)
        .title_position(TitlePosition::Center)
        .leading(brand_leading())
        .actions(vec![bar_icon(
            icons::SETTINGS,
            SETTINGS_LABEL,
            |_: &mut SessionsState| {},
        )]);
    let body = body(page, &colors);
    let screen = FlexView::new(Axis::Vertical, vec![inflexible(bar), flexible(1, body)])
        .cross_axis(CrossAxisAlignment::Stretch);
    Inert {
        child: screen,
        state: PhantomData,
    }
}

fn body<'a>(page: &'a PageSnapshot, colors: &'a Palette) -> impl View<SessionsState> + use<'a> {
    let strip = server_strip(
        page.info.as_ref(),
        at_rest(page.info.as_ref()),
        page.read_only,
        colors,
    );
    let rows = vec![
        inflexible(strip),
        flexible(1, SizedBox::<SessionsState>(None, None)),
    ];
    page_tone(
        FlexView::new(Axis::Vertical, rows).cross_axis(CrossAxisAlignment::Stretch),
        colors,
    )
}

fn at_rest(info: Option<&ServerInfo>) -> HeartbeatVisual {
    HeartbeatVisual {
        ring: None,
        latency_ms: info.map_or(0, |info| info.latency_ms),
        rolling: false,
    }
}

/// Lays out, paints and describes `child`, and answers no input; `state` ties the view to the host state.
struct Inert<V, S> {
    child: V,
    state: PhantomData<fn(&mut S)>,
}

struct InertWidget {
    child: ChildPod,
}

impl<V: View<SessionsState>, S: 'static> View<S> for Inert<V, S> {
    type Element = InertWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> InertWidget {
        InertWidget {
            child: build_child(&self.child, ctx),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut InertWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
    }

    fn teardown(&self, element: &mut InertWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for InertWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        self.child.layout_child(ctx, bc)
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, _ctx: &mut EventCtx, _event: &InputEvent) -> EventResult {
        EventResult::Ignored
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::sessions::domain::entities::{
        LayoutSummary, Session, SessionBackend, SessionStatus, ThirdMetric,
    };
    use frust::AnyView;
    use frust_core::{InputEvent, PointerButton, PointerEvent, PointerPhase, RenderRoot};
    use kurbo::{Point, Size};

    fn session(name: &str) -> Session {
        Session {
            id: name.to_string(),
            name: name.to_string(),
            status: SessionStatus::Running,
            backend: SessionBackend::Zellij,
            age_secs: 0,
            has_bell: false,
            is_current: false,
            layout: LayoutSummary {
                tabs: 1,
                panes: 1,
                third: ThirdMetric::Clients(0),
                preview: Vec::new(),
                tabs_detail: Vec::new(),
                space: None,
            },
            agents: None,
        }
    }

    fn page(names: &[&str]) -> PageSnapshot {
        PageSnapshot {
            sessions: names.iter().map(|name| session(name)).collect(),
            info: None,
            read_only: false,
        }
    }

    fn mounted(page: &PageSnapshot, size: Size) -> RenderRoot<(), AnyView<()>> {
        let mut root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
        let mut logic = |_: &mut ()| AnyView::new(sessions_snapshot::<()>(page));
        root.rebuild(&mut logic, &mut ());
        let mut tcx = frust_text::TextContext::new();
        let tcx_any: &mut dyn std::any::Any = &mut tcx;
        root.layout_with_text(size, tcx_any);
        root
    }

    fn values(root: &RenderRoot<(), AnyView<()>>) -> Vec<String> {
        root.semantics()
            .nodes
            .iter()
            .filter_map(|(_, node)| node.value().map(str::to_string))
            .collect()
    }

    #[test]
    fn the_snapshot_prints_the_bar_over_the_server_strip() {
        let root = mounted(&page(&["alpha"]), Size::new(1024.0, 720.0));
        let values = values(&root);
        for wanted in ["muxr", "not connected"] {
            assert!(values.iter().any(|v| v == wanted), "{wanted}: {values:?}");
        }
    }

    #[test]
    fn a_tap_on_the_snapshot_is_ignored_wherever_it_lands() {
        let size = Size::new(1024.0, 720.0);
        let mut root = mounted(&page(&["alpha"]), size);
        let mut tap = |x: f64, y: f64| {
            let mut redraw = false;
            for phase in [PointerPhase::Down, PointerPhase::Up] {
                let event = InputEvent::Pointer(PointerEvent {
                    phase,
                    position: Point::new(x, y),
                    button: PointerButton::Primary,
                });
                redraw |= root.event(&mut (), &event).needs_redraw;
            }
            redraw
        };
        for y in (20..size.height as i32).step_by(40) {
            assert!(!tap(200.0, f64::from(y)), "a tap at y={y} reached a widget");
            assert!(!tap(370.0, f64::from(y)), "a tap at y={y} reached a widget");
        }
    }
}
