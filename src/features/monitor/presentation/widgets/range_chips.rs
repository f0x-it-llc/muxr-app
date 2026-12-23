//! A row of single-select pill chips, one selected; each publishes its selected state.
//! Page-agnostic: labels and the selected index in, the requested index out.

use std::rc::Rc;

use frust::authoring::{
    Action, BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent,
    LayoutCtx, PaintCtx, PaintScene, Point, Role, SemanticsCtx, Size, View, Widget, build_child,
    rebuild_child, teardown_child,
};
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, GestureDetector, Padding, any, container, row, text,
};

use crate::ui::paint::{HAIRLINE, RADIUS_FULL};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

const CHIP_PAD_X: f64 = spacing::MD;
const CHIP_PAD_Y: f64 = spacing::TIGHT;
const CHIP_GAP: f64 = spacing::SM;

pub fn range_chips<S: 'static>(
    labels: &[&str],
    selected: usize,
    on_select: Rc<dyn Fn(usize)>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let chips: Vec<AnyView<S>> = labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let on_select = Rc::clone(&on_select);
            any(range_chip(label, index == selected, colors, move || {
                on_select(index)
            }))
        })
        .collect();
    row()
        .children(chips)
        .gap(CHIP_GAP)
        .cross_axis(CrossAxisAlignment::Center)
}

fn range_chip<S: 'static>(
    label: &str,
    selected: bool,
    colors: &Palette,
    on_tap: impl Fn() + 'static,
) -> SelectableView<S> {
    let (ink, fill, edge) = if selected {
        (colors.on_selected, colors.selected, colors.selected_border)
    } else {
        (colors.fg_dim, colors.raised, colors.outline)
    };
    let theme = active_theme();
    let pill = container(Padding(
        EdgeInsets::symmetric(CHIP_PAD_X, CHIP_PAD_Y),
        text(label.to_string()).style(inked(&theme.type_scale.body_small, ink)),
    ))
    .fill(fill)
    .border(edge, HAIRLINE)
    .radius(RADIUS_FULL);
    SelectableView {
        child: any(GestureDetector(pill).on_tap(move |_: &mut S| on_tap())),
        label: label.to_string(),
        selected,
    }
}

/// One tappable leaf node carrying the chip's label and selected state.
pub struct SelectableView<S: 'static> {
    child: AnyView<S>,
    label: String,
    selected: bool,
}

pub struct SelectableWidget {
    child: ChildPod,
    label: String,
    selected: bool,
}

impl<S: 'static> View<S> for SelectableView<S> {
    type Element = SelectableWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> SelectableWidget {
        SelectableWidget {
            child: build_child(&self.child, ctx),
            label: self.label.clone(),
            selected: self.selected,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut SelectableWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        let mut flags = rebuild_child(&prev.child, &self.child, &mut element.child, ctx);
        if prev.label != self.label || prev.selected != self.selected {
            element.label = self.label.clone();
            element.selected = self.selected;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut SelectableWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for SelectableWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        bc.constrain(size)
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        self.child.event_child(ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        ctx.push_node(Role::RadioButton, |node| {
            node.set_label(self.label.as_str());
            node.set_selected(self.selected);
            node.add_action(Action::Click);
        });
    }
}
