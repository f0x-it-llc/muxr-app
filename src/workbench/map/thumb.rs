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
