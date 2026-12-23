//! The anchored popover adapter: the free-content sibling of `sheet::show_sheet`, over the same
//! one-shot [`SheetHandle`].

use std::cell::RefCell;
use std::rc::Rc;

use frust::authoring::Rect;
use frust::{CrossAxisAlignment, NavigatorController, PopResult, View, column};
use frust_glyph::{
    GlyphPopoverHandle, OverlayAlign, OverlaySide, glyph_popover, show_glyph_popover,
};

pub use super::SheetHandle;

/// The panel's width cap, its padding included.
const MAX_WIDTH: f64 = 340.0;

/// Opens below `anchor`, a window-coordinate rect, leading edges flush. The body's gutter is the
/// Glyph panel's own padding; the body is stretched to the panel width inside it.
pub fn show_popover<State: 'static, V: View<State>>(
    nav: &NavigatorController<State>,
    anchor: Rect,
    build_body: impl Fn(&SheetHandle) -> V + 'static,
) -> SheetHandle {
    let glyph_handle: Rc<RefCell<Option<GlyphPopoverHandle>>> = Rc::new(RefCell::new(None));
    let close_cell = Rc::clone(&glyph_handle);
    let popover = SheetHandle::new(move || {
        if let Some(handle) = close_cell.borrow().as_ref() {
            handle.close();
        }
    });
    let body_popover = popover.clone();
    let close_then_popover = popover.clone();
    let result_popover = popover.clone();
    let handle = show_glyph_popover(
        nav,
        move || {
            let popover = close_then_popover.clone();
            glyph_popover(
                anchor,
                column()
                    .child(build_body(&body_popover))
                    .cross_axis(CrossAxisAlignment::Stretch),
            )
            .side(OverlaySide::Bottom)
            .align(OverlayAlign::Start)
            .max_width(MAX_WIDTH)
            .on_close(move || {
                popover.mark_closed();
                popover.run_pending();
            })
        },
        move |_state: &mut State, _result: PopResult| result_popover.mark_closed(),
    );
    *glyph_handle.borrow_mut() = Some(handle);
    popover
}
