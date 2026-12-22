//! A filled page well with a regular grid of dots. It takes whatever space it is offered and
//! handles no input, so it sits under a body in a `Stack`.

use std::marker::PhantomData;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, Color, LayoutCtx, PaintCtx, PaintScene, Point, Size,
    View, Widget,
};

pub const DOT_PITCH: f64 = 22.0;
pub const DOT_SIZE: f64 = 1.0;

/// Larger than any viewport, so `constrain` always clamps to the maximum.
const INTRINSIC: f64 = 1.0e7;

pub fn dot_grid<S: 'static>(fill: Color, dot: Color) -> DotGridView<S> {
    DotGridView {
        fill,
        dot,
        state: PhantomData,
    }
}

pub struct DotGridView<S: 'static> {
    fill: Color,
    dot: Color,
    state: PhantomData<fn() -> S>,
}

pub struct DotGridWidget {
    fill: Color,
    dot: Color,
}

impl<S: 'static> View<S> for DotGridView<S> {
    type Element = DotGridWidget;

    fn build(&self, _ctx: &mut BuildCtx<'_>) -> DotGridWidget {
        DotGridWidget {
            fill: self.fill,
            dot: self.dot,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut DotGridWidget,
        _ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        if prev.fill == self.fill && prev.dot == self.dot {
            return ChangeFlags::NONE;
        }
        element.fill = self.fill;
        element.dot = self.dot;
        ChangeFlags::PAINT
    }
}

impl Widget for DotGridWidget {
    fn layout(&mut self, _ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        bc.constrain(Size::new(INTRINSIC, INTRINSIC))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let (origin, size) = (ctx.origin(), ctx.size());
        scene.fill_rect(origin, size, self.fill);
        let mut y = DOT_PITCH / 2.0;
        while y + DOT_SIZE <= size.height {
            let mut x = DOT_PITCH / 2.0;
            while x + DOT_SIZE <= size.width {
                let at = Point::new(origin.x + x, origin.y + y);
                scene.fill_rect(at, Size::new(DOT_SIZE, DOT_SIZE), self.dot);
                x += DOT_PITCH;
            }
            y += DOT_PITCH;
        }
    }
}
