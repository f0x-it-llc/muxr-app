//! One tab's thumbnail on the map: its panes drawn from the rect fractions, with the tab's name,
//! agent mark and bell beneath.

use std::rc::Rc;

use frust::authoring::{PaintScene, Point, Role, Size};
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, GestureDetector, Padding, SizedBox, any, canvas,
    column, container, row, semantics, text,
};

use crate::features::sessions::domain::entities::PaneRect;
use crate::ui::agent_marks::status_dot;
use crate::ui::palette::{Palette, active_theme, inked};

use super::model::TabThumb;

pub const THUMB_W: f64 = 132.0;
pub const THUMB_H: f64 = 86.0;
pub const HERE_TAG: &str = "here";
pub const BELL_MARK: &str = "\u{2022} bell";
const INSET: f64 = 4.0;
const PANE_GAP: f64 = 3.0;
const BOX_RADIUS: f64 = 8.0;
const PANE_RADIUS: f64 = 3.0;

/// What a thumbnail answers to for accessibility: its session, then its tab.
pub fn thumb_label(session: &str, thumb: &TabThumb) -> String {
    format!("{session} {}", thumb.name)
}

/// Each pane's rectangle inside the thumbnail's drawing area, in logical px.
pub fn pane_boxes(panes: &[PaneRect], area: Size) -> Vec<(Point, Size)> {
    let inner = Size::new(
        (area.width - 2.0 * INSET).max(0.0),
        (area.height - 2.0 * INSET).max(0.0),
    );
    panes
        .iter()
        .map(|pane| {
            let origin = Point::new(
                INSET + f64::from(pane.x) * inner.width + PANE_GAP / 2.0,
                INSET + f64::from(pane.y) * inner.height + PANE_GAP / 2.0,
            );
            let size = Size::new(
                (f64::from(pane.w) * inner.width - PANE_GAP).max(1.0),
                (f64::from(pane.h) * inner.height - PANE_GAP).max(1.0),
            );
            (origin, size)
        })
        .collect()
}

pub struct ThumbHandlers {
    pub open: Rc<dyn Fn()>,
    pub hold: Rc<dyn Fn(Point)>,
}

pub fn tab_thumb<S: 'static>(
    session: &str,
    thumb: &TabThumb,
    colors: &Palette,
    handlers: ThumbHandlers,
) -> AnyView<S> {
    let theme = active_theme();
    let panes = thumb.panes.clone();
    let pane_fill = if thumb.is_here {
        colors.selected
    } else {
        colors.raised
    };
    let drawing = canvas::<S, _>(move |scene: &mut dyn PaintScene, size: Size, _ctx| {
        for (origin, pane) in pane_boxes(&panes, size) {
            scene.fill_rounded_rect(origin, pane, PANE_RADIUS, pane_fill);
        }
    })
    .on_hit(|_, _| false)
    .size(Size::new(THUMB_W, THUMB_H));
    let border = if thumb.is_here {
        colors.on_selected
    } else {
        colors.rule
    };
    let frame = container(SizedBox::<S>(Some(THUMB_W), Some(THUMB_H)).child(drawing))
        .fill(colors.void)
        .border(border, 1.0)
        .radius(BOX_RADIUS);
    let small = &theme.type_scale.label_small;
    let mut caption = row::<S>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(text(format!("{}", thumb.index + 1)).style(inked(small, colors.fg_faintest)))
        .child(SizedBox::<S>(Some(4.0), None))
        .child(text(thumb.name.clone()).style(inked(small, colors.fg_dim)));
    if let Some(mark) = thumb.mark {
        caption = caption
            .child(SizedBox::<S>(Some(4.0), None))
            .child(status_dot::<S>(mark));
    }
    if thumb.is_here {
        caption = caption
            .child(SizedBox::<S>(Some(4.0), None))
            .child(text(HERE_TAG).style(inked(small, colors.on_selected)));
    }
    if thumb.bell {
        caption = caption
            .child(SizedBox::<S>(Some(4.0), None))
            .child(text(BELL_MARK).style(inked(small, colors.warning)));
    }
    let body = column::<S>()
        .cross_axis(CrossAxisAlignment::Start)
        .child(frame)
        .child(Padding(EdgeInsets::symmetric(0.0, 4.0), caption));
    let (open, hold) = (handlers.open, handlers.hold);
    let press = GestureDetector(body)
        .on_tap(move |_state: &mut S| open())
        .on_long_press_end(move |_state: &mut S, details| hold(details.global_position));
    any(semantics(press)
        .label(thumb_label(session, thumb))
        .role(Role::Button)
        .merged(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::any::Any;

    use frust::Color;
    use frust_core::{FrameTime, RenderRoot};
    use frust_text::TextContext;

    use crate::workbench::map::model::MapTarget;

    #[test]
    fn a_pane_fills_its_fraction_of_the_drawing_area_less_the_gap() {
        let half = PaneRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        };
        let boxes = pane_boxes(&[half], Size::new(THUMB_W, THUMB_H));
        let (origin, size) = boxes[0];
        assert!((origin.x - (INSET + PANE_GAP / 2.0)).abs() < 1e-9);
        assert!((size.width - ((THUMB_W - 2.0 * INSET) / 2.0 - PANE_GAP)).abs() < 1e-9);
        assert!((size.height - (THUMB_H - 2.0 * INSET - PANE_GAP)).abs() < 1e-9);
    }

    #[derive(Default)]
    struct PaneFills(Vec<Color>);

    impl PaintScene for PaneFills {
        fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
        fn draw_text(&mut self, _origin: Point, _text: &str) {}
        fn fill_rounded_rect(&mut self, _origin: Point, _size: Size, radius: f64, color: Color) {
            if radius == PANE_RADIUS {
                self.0.push(color);
            }
        }
    }

    fn pane_fills(is_here: bool, colors: &Palette) -> Vec<Color> {
        let thumb = TabThumb {
            index: 0,
            name: "main".to_string(),
            panes: vec![PaneRect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            }],
            mark: None,
            bell: false,
            is_here,
            target: MapTarget::OpenTab {
                session: "dev".to_string(),
                tab: 0,
            },
            actions: Vec::new(),
        };
        let mut root = RenderRoot::new();
        root.rebuild(
            &mut |_: &mut ()| {
                let handlers = ThumbHandlers {
                    open: Rc::new(|| {}),
                    hold: Rc::new(|_| {}),
                };
                tab_thumb::<()>("dev", &thumb, colors, handlers)
            },
            &mut (),
        );
        let mut tcx = TextContext::new();
        root.layout_with_text(Size::new(300.0, 200.0), &mut tcx as &mut dyn Any);
        let mut scene = PaneFills::default();
        root.paint(&mut scene, FrameTime::ZERO);
        scene.0
    }

    #[test]
    fn the_current_tabs_panes_are_filled_apart_from_another_tabs() {
        let owner = reactive_graph::owner::Owner::new();
        owner.set();
        for id in ["muxr-dark", "muxr-light"] {
            let theme = crate::ui::themes::theme_for(id, frust_glyph::baseline());
            frust::provide_context(theme.clone());
            let colors = Palette::from_theme(&theme);
            assert_eq!(pane_fills(true, &colors), [colors.selected], "{id}");
            assert_eq!(pane_fills(false, &colors), [colors.raised], "{id}");
            assert_ne!(colors.selected, colors.raised, "{id}");
        }
    }

    #[test]
    fn a_zero_sized_area_still_yields_positive_panes() {
        let pane = PaneRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        let (_, size) = pane_boxes(&[pane], Size::ZERO)[0];
        assert!(size.width >= 1.0 && size.height >= 1.0);
    }
}
