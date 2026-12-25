//! The anchor probe: where a widget was last painted, for a menu or popover to open against.

use std::cell::Cell;
use std::rc::Rc;

use frust::View;
use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, Rect, SemanticsCtx, Size, Widget, build_child, rebuild_child,
    route_event_single, teardown_child,
};

/// A Glyph menu anchors in window space, and only paint learns where a widget landed.
pub struct AnchorProbe<V> {
    pub child: V,
    pub anchor: Rc<Cell<Rect>>,
}

pub struct AnchorProbeWidget {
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
    use frust::{EdgeInsets, Padding, SizedBox};
    use frust_core::{DiscardScene, FrameTime, RenderRoot};

    #[test]
    fn the_probe_reports_its_childs_painted_rect_and_keeps_it_across_a_rebuild() {
        let probed = |anchor: &Rc<Cell<Rect>>| {
            Padding(
                EdgeInsets::symmetric(10.0, 20.0),
                AnchorProbe {
                    child: SizedBox::<()>(Some(30.0), Some(40.0)),
                    anchor: Rc::clone(anchor),
                },
            )
        };
        let painted = Rect::new(10.0, 20.0, 40.0, 60.0);
        let first = Rc::new(Cell::new(Rect::ZERO));
        let mut root = RenderRoot::new();
        root.rebuild(&mut |_: &mut ()| probed(&first), &mut ());
        root.layout(Size::new(200.0, 200.0));
        assert_eq!(first.get(), Rect::ZERO, "only paint knows the rect");
        root.paint(&mut DiscardScene, FrameTime::ZERO);
        assert_eq!(first.get(), painted);

        let second = Rc::new(Cell::new(Rect::ZERO));
        root.rebuild(&mut |_: &mut ()| probed(&second), &mut ());
        assert_eq!(second.get(), painted, "carried over before the next paint");
    }
}
