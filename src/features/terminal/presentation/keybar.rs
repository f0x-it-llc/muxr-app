//! The band and press helpers the phone's key rail and the workbench's key bar share.

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult, InputEvent,
    LayoutCtx, PaintCtx, PaintScene, Point, SemanticsCtx, Size, View, Widget, WindowInsets,
    build_child, rebuild_child, route_event_single, teardown_child,
};
use frust::{EdgeInsets, Padding};

use super::widgets::card::CardInk;

const SEPARATOR_W: f64 = 1.0;
pub(super) const PRESS_SCALE: f64 = 0.92;

/// The soft keyboard's height: a band pads its foot by it, which keeps the grid above the keyboard.
pub(super) fn keyboard_inset() -> f64 {
    frust::use_context::<WindowInsets>()
        .map(|insets| insets.view_insets.bottom)
        .unwrap_or(0.0)
}

/// The key band's surface: head ink, one top hairline, and the keyboard's inset under `content`.
pub(super) fn band_backdrop<State: 'static, Content: View<State>>(
    ink: &CardInk,
    pad_x: f64,
    pad_y: f64,
    content: Content,
) -> impl View<State> + use<State, Content> {
    band_backdrop_over(ink, pad_x, pad_y, 0.0, content)
}

/// [`band_backdrop`] for a band that stands `lap` px above the window's foot already: the inset
/// pads only what the chrome beneath it does not cover, so the band meets the keyboard's top edge.
pub(super) fn band_backdrop_over<State: 'static, Content: View<State>>(
    ink: &CardInk,
    pad_x: f64,
    pad_y: f64,
    lap: f64,
    content: Content,
) -> impl View<State> + use<State, Content> {
    BarBackdropView {
        fill: ink.head,
        hairline: ink.card_border,
        child: Padding(
            EdgeInsets {
                left: pad_x,
                top: pad_y,
                right: pad_x,
                bottom: pad_y + (keyboard_inset() - lap).max(0.0),
            },
            content,
        ),
    }
}

/// Hand-rolled: `frust::container` strokes a full rounded border, not one square top edge.
struct BarBackdropView<V> {
    fill: Color,
    hairline: Color,
    child: V,
}

struct BarBackdropWidget {
    fill: Color,
    hairline: Color,
    child: ChildPod,
}

impl<State: 'static, V: View<State>> View<State> for BarBackdropView<V> {
    type Element = BarBackdropWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> BarBackdropWidget {
        BarBackdropWidget {
            fill: self.fill,
            hairline: self.hairline,
            child: build_child(&self.child, ctx),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut BarBackdropWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let mut flags = rebuild_child(&prev.child, &self.child, &mut element.child, ctx);
        if prev.fill != self.fill || prev.hairline != self.hairline {
            element.fill = self.fill;
            element.hairline = self.hairline;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut BarBackdropWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for BarBackdropWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        bc.constrain(size)
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let size = ctx.size();
        if self.fill != Color::TRANSPARENT {
            scene.fill_rect(origin, size, self.fill);
        }
        if self.hairline != Color::TRANSPARENT {
            scene.fill_rect(origin, Size::new(size.width, SEPARATOR_W), self.hairline);
        }
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        // A decorative container still routes, or every cap under it is unreachable.
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }
}

pub(super) fn inside(position: Point, size: Size) -> bool {
    position.x >= 0.0 && position.y >= 0.0 && position.x < size.width && position.y < size.height
}
