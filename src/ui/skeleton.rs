//! Loading placeholder rows over `frust_glyph::skeleton`, announced as one "Loading" status.

use frust::authoring::Role;
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, any, column, semantics,
};
use frust_glyph::skeleton;

use crate::ui::spacing;

/// The resting height of `ui::list_row`.
const ROW_HEIGHT: f64 = 34.0;
const LINE_GAP: f64 = 4.0;
const TITLE_HEIGHT: f64 = 14.0;
const SUB_HEIGHT: f64 = 10.0;
const TITLE_WIDTHS: [f64; 4] = [90.0, 120.0, 70.0, 110.0];
const SUB_WIDTHS: [f64; 4] = [170.0, 140.0, 160.0, 120.0];
const LABEL: &str = "Loading";

pub fn skeleton_rows<S: 'static>(count: usize) -> impl View<S> {
    let rows: Vec<AnyView<S>> = (0..count).map(skeleton_row).collect();
    semantics(
        column()
            .children(rows)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
    .role(Role::Status)
    .label(LABEL)
    .merged(true)
}

fn skeleton_row<S: 'static>(index: usize) -> AnyView<S> {
    let lines = column()
        .child(skeleton(
            TITLE_WIDTHS[index % TITLE_WIDTHS.len()],
            TITLE_HEIGHT,
        ))
        .child(Padding(
            EdgeInsets {
                left: 0.0,
                top: LINE_GAP,
                right: 0.0,
                bottom: 0.0,
            },
            skeleton(SUB_WIDTHS[index % SUB_WIDTHS.len()], SUB_HEIGHT),
        ))
        .cross_axis(CrossAxisAlignment::Start);
    any(SizedBox::<S>(None, Some(ROW_HEIGHT)).child(Padding(
        EdgeInsets {
            left: spacing::MD,
            top: (ROW_HEIGHT - TITLE_HEIGHT - LINE_GAP - SUB_HEIGHT) / 2.0,
            right: spacing::MD,
            bottom: 0.0,
        },
        lines,
    )))
}
