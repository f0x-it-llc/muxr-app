use std::cell::RefCell;
use std::rc::Rc;

use frust::{
    CrossAxisAlignment, EdgeInsets, NavigatorController, Padding, PopResult, View, column,
    request_repaint, safe_area,
};
use frust_glyph::{GlyphSheetHandle, glyph_sheet, show_glyph_sheet};

pub use super::SheetHandle;

pub const SCRIM_ALPHA: f32 = 0.6;
const PANEL_PAD: f64 = 20.0;

pub fn show_sheet<State: 'static, V: View<State>>(
    nav: &NavigatorController<State>,
    build_body: impl Fn(&SheetHandle) -> V + 'static,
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
            glyph_sheet(sheet_content(build_body(&body_sheet))).on_close({
                let sheet = close_then_sheet.clone();
                move || sheet.run_pending()
            })
        },
        move |_state: &mut State, _result: PopResult| sheet.mark_closed(),
    );
    *glyph_handle.borrow_mut() = Some(handle);
}

fn sheet_content<State: 'static, V: View<State>>(body: V) -> impl View<State> {
    safe_area(Padding(
        EdgeInsets {
            left: PANEL_PAD,
            top: 0.0,
            right: PANEL_PAD,
            bottom: PANEL_PAD,
        },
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
