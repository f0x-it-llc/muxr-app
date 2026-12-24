use std::cell::RefCell;
use std::rc::Rc;

use frust::{
    ConstrainedBox, CrossAxisAlignment, EdgeInsets, NavigatorController, Padding, PopResult,
    SizedBox, View, WindowMetrics, column, request_repaint, safe_area, scroll_view, use_context,
};
use frust_glyph::{GlyphSheetHandle, glyph_sheet, show_glyph_sheet};

pub use super::SheetHandle;

pub const SCRIM_ALPHA: f32 = 0.6;
const PANEL_PAD: f64 = 20.0;
/// Glyph's drag-handle strip above the content, which its sheet does not count against the status bar.
const HANDLE_STRIP: f64 = 44.0;

pub fn show_sheet<State: 'static, V: View<State>>(
    nav: &NavigatorController<State>,
    build_body: impl Fn(&SheetHandle) -> V + 'static,
) {
    show_padded(nav, move |sheet| sheet_content(build_body(sheet)));
}

/// [`show_sheet`] for a body of any height: the sheet is as tall as the body, and the body scrolls
/// once it outgrows the room between the status bar and the keyboard.
pub fn show_scroll_sheet<State: 'static, V: View<State>>(
    nav: &NavigatorController<State>,
    build_body: impl Fn(&SheetHandle) -> V + 'static,
) {
    show_padded(nav, move |sheet| scroll_content(build_body(sheet)));
}

fn show_padded<State: 'static, V: View<State>>(
    nav: &NavigatorController<State>,
    build_content: impl Fn(&SheetHandle) -> V + 'static,
) {
    let glyph_handle: Rc<RefCell<Option<GlyphSheetHandle>>> = Rc::new(RefCell::new(None));
    let close_cell = Rc::clone(&glyph_handle);
    let sheet = SheetHandle::new(move || {
        if let Some(handle) = close_cell.borrow().as_ref() {
            handle.close();
            // The handle only bumps a cell the sheet reads in paint: on a still screen no frame
            // comes, the close goes unseen and the sheet stays up behind an already-closed guard.
            request_repaint();
        }
    });
    let body_sheet = sheet.clone();
    let close_then_sheet = sheet.clone();
    let handle = show_glyph_sheet(
        nav,
        move || {
            glyph_sheet(build_content(&body_sheet)).on_close({
                let sheet = close_then_sheet.clone();
                move || sheet.run_pending()
            })
        },
        move |_state: &mut State, _result: PopResult| sheet.mark_closed(),
    );
    *glyph_handle.borrow_mut() = Some(handle);
}

const PANEL_INSETS: EdgeInsets = EdgeInsets {
    left: PANEL_PAD,
    top: 0.0,
    right: PANEL_PAD,
    bottom: PANEL_PAD,
};

fn scroll_content<State: 'static, V: View<State>>(body: V) -> impl View<State> {
    let room = use_context::<WindowMetrics>().map_or(f64::INFINITY, |metrics| {
        (metrics.size.height - metrics.insets.view_padding.top - HANDLE_STRIP).max(0.0)
    });
    let scroller =
        SizedBox::<State>(Some(f64::INFINITY), None).child(scroll_view(body).shrink_wrap(true));
    let padded = safe_area(Padding(PANEL_INSETS, scroller))
        .top(false)
        .left(false)
        .right(false)
        .keyboard(true);
    ConstrainedBox().max_height(room).child(padded)
}

fn sheet_content<State: 'static, V: View<State>>(body: V) -> impl View<State> {
    safe_area(Padding(
        PANEL_INSETS,
        column().child(body).cross_axis(CrossAxisAlignment::Stretch),
    ))
    .top(false)
    .left(false)
    .right(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scrim_alpha_transcription_stays_legal() {
        assert!((0.0..=1.0).contains(&SCRIM_ALPHA));
    }
}
