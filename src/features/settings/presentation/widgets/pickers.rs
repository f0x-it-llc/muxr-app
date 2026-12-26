//! The picker row face and the bleeding scroll band a picker sheet is built from, over `AppState`
//! because a sheet is a pushed page on the app's overlay host.

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult, InputEvent,
    LayoutCtx, PaintCtx, PaintScene, Point, SemanticsCtx, Size, View, Widget, build_child,
    rebuild_child, route_event_single, teardown_child,
};
use frust::{EdgeInsets, Padding, ViewSeq, scroll_view};

use crate::AppState;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;

use super::rows::{rounded_fill, stretch_column};

/// `.pick-row{padding:13px 4px}`.
pub(super) const PICK_PAD_X: f64 = spacing::TIGHT;
pub(super) const PICK_PAD_Y: f64 = 13.0;
/// `.pick-row.sel{margin:0 -20px}`; must equal `crate::ui::sheet`'s private `PANEL_PAD`.
pub(super) const PICK_BLEED: f64 = spacing::XXL;
/// `.sheet-toprow{margin-bottom:18px}` — the picker title to its first row.
pub(super) const PICK_TITLE_GAP: f64 = 18.0;
pub(super) const CHECK_SIZE: f64 = 13.0;

/// The one value still picked in a sheet of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(in super::super) enum PickerKind {
    FontFamily,
}

impl PickerKind {
    pub(in super::super) fn title(self) -> &'static str {
        match self {
            PickerKind::FontFamily => "font family",
        }
    }
}

/// The viewport is [`PICK_BLEED`] wider on each side and the content padded back in, so the
/// selected row's bleed lies inside the scroll clip.
pub(super) fn bleeding_scroll<M>(children: impl ViewSeq<AppState, M>) -> impl View<AppState> {
    WidenedView {
        child: scroll_view(Padding(
            EdgeInsets::symmetric(PICK_BLEED, 0.0),
            stretch_column(children),
        )),
        by: PICK_BLEED,
    }
}

/// Lays its child out `by` wider on each side, since frust's `Padding` clamps a negative
/// inset; reports its own unwidened width.
struct WidenedView<V> {
    child: V,
    by: f64,
}

struct WidenedWidget {
    child: ChildPod,
    by: f64,
}

impl<State: 'static, V: View<State>> View<State> for WidenedView<V> {
    type Element = WidenedWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> WidenedWidget {
        WidenedWidget {
            child: build_child(&self.child, ctx),
            by: self.by,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut WidenedWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.by = self.by;
        rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
    }

    fn teardown(&self, element: &mut WidenedWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for WidenedWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let width = bc.max().width;
        // An unbounded width has no edge to widen past.
        let by = if width.is_finite() { self.by } else { 0.0 };
        let wide = width + 2.0 * by;
        let child_bc = BoxConstraints::new(
            Size::new(wide, bc.min().height),
            Size::new(wide, bc.max().height),
        );
        let size = self.child.layout_child(ctx, &child_bc);
        self.child.set_origin(Point::new(-by, 0.0));
        bc.constrain(Size::new(width, size.height))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }
}

/// A picker row's face. A selected one is the neutral fill inside a one-px selection border,
/// bled to the sheet's edges: the sheet panel is as raised as the fill, so the border carries it.
pub(super) fn pick_face<S: 'static, V: View<S>>(
    row: V,
    selected: bool,
    ruled: bool,
    radius: f64,
    colors: &Palette,
) -> impl View<S> + use<S, V> {
    let (border, fill) = if selected {
        (colors.selected_border, colors.selected)
    } else {
        (Color::TRANSPARENT, Color::TRANSPARENT)
    };
    let face = rounded_fill(
        Padding(
            EdgeInsets::symmetric(PICK_PAD_X, PICK_PAD_Y - HAIRLINE),
            row,
        ),
        fill,
        radius - HAIRLINE,
    )
    .bleed(PICK_BLEED - HAIRLINE);
    let mut outer = rounded_fill(
        Padding(EdgeInsets::symmetric(0.0, HAIRLINE), face),
        border,
        radius,
    )
    .bleed(PICK_BLEED);
    if ruled {
        outer = outer.bottom_rule(colors.rule);
    }
    outer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::themes::theme_for;
    use frust::authoring::text::TextContext;
    use frust::{FrameTime, SizedBox, Theme};
    use frust_core::RenderRoot;
    use std::any::Any;

    #[derive(Default)]
    struct Fills(Vec<Color>);

    impl PaintScene for Fills {
        fn fill_rect(&mut self, _o: Point, _s: Size, c: Color) {
            self.0.push(c);
        }
        fn fill_rounded_rect(&mut self, _o: Point, _s: Size, _r: f64, c: Color) {
            self.0.push(c);
        }
        fn draw_text(&mut self, _o: Point, _t: &str) {}
    }

    fn face_fills(theme: &Theme, selected: bool) -> Vec<Color> {
        let colors = Palette::from_theme(theme);
        let mut root = RenderRoot::new();
        root.rebuild(
            &mut |_: &mut ()| {
                let row = SizedBox::<()>(None, Some(20.0));
                pick_face(row, selected, false, 8.0, &colors)
            },
            &mut (),
        );
        let mut tcx = TextContext::new();
        root.layout_with_text(Size::new(300.0, 100.0), &mut tcx as &mut dyn Any);
        let mut scene = Fills::default();
        root.paint(&mut scene, FrameTime::ZERO);
        scene.0
    }

    #[test]
    fn only_a_selected_pick_face_paints_and_in_the_neutral_roles() {
        let owner = reactive_graph::owner::Owner::new();
        owner.set();
        for id in ["muxr-dark", "muxr-light"] {
            let theme = theme_for(id, frust_glyph::baseline());
            let colors = Palette::from_theme(&theme);
            assert!(face_fills(&theme, false).is_empty(), "{id}");
            assert_eq!(
                face_fills(&theme, true),
                [colors.selected_border, colors.selected],
                "{id}"
            );
        }
    }

    #[test]
    fn the_font_picker_titles_itself_with_the_row_that_raised_it() {
        assert_eq!(PickerKind::FontFamily.title(), "font family");
    }

    #[test]
    fn the_selected_rows_bleed_is_the_sheets_own_gutter() {
        // Must equal `ui::sheet`'s private `PANEL_PAD`; `tests/settings.rs` checks the geometry.
        assert_eq!(PICK_BLEED, 20.0);
    }
}
