//! The workbench's settings details that are not a page of their own: the scrolling column every
//! detail but the token table sits in, and the behaviour section's refresh choices and switches.

use frust::{
    Align, Alignment, AnyView, Axis, CrossAxisAlignment, EdgeInsets, FlexView, Padding,
    ScrollController, any, inflexible, scroll_view, text,
};
use frust_glyph::segmented_control;

use crate::features::settings::domain::entities::PollPrefs;
use crate::features::settings::presentation::app_pages::AppSettingsState;
use crate::ui::palette::{Palette, active_theme, inked};

use super::misc::{bell_notifications_row, touch_feedback_row};
use super::rows::{
    DETAIL_PAD_TOP, DETAIL_PAD_X, ROW_PAD_X, ROW_PAD_Y, SCROLL_PAD_BOTTOM, group_label,
};

const REFRESH_LABEL: &str = "layout refresh";
const REFRESH_CAPTION: &str = "how often the session list is polled";

/// The rows pad themselves by [`ROW_PAD_X`], so the column adds only the rest of the pane inset.
pub(in super::super) fn scrolled<S: 'static>(
    rows: Vec<AnyView<S>>,
    controller: Option<ScrollController>,
) -> AnyView<S> // erasure: one return type for the detail
{
    let column = FlexView::new(Axis::Vertical, rows.into_iter().map(inflexible).collect())
        .cross_axis(CrossAxisAlignment::Stretch);
    let view = scroll_view(Padding(
        EdgeInsets {
            left: DETAIL_PAD_X - ROW_PAD_X,
            top: DETAIL_PAD_TOP,
            right: DETAIL_PAD_X - ROW_PAD_X,
            bottom: SCROLL_PAD_BOTTOM,
        },
        column,
    ));
    match controller {
        Some(controller) => any(view.controller(controller)),
        None => any(view),
    }
}

/// The refresh choices as one segmented control, then the bell and touch rows, then `extra`.
pub(in super::super) fn behaviour_rows(
    poll: &PollPrefs,
    extra: Vec<AnyView<AppSettingsState>>,
    colors: &Palette,
) -> Vec<AnyView<AppSettingsState>> {
    let theme = active_theme();
    let labels = PollPrefs::REFRESH_CHOICES_SECS
        .iter()
        .map(|secs| format!("{secs}s"))
        .collect();
    let selected = PollPrefs::REFRESH_CHOICES_SECS
        .iter()
        .position(|secs| *secs == poll.layout_refresh_secs)
        .unwrap_or(0);
    let refresh = Padding(
        EdgeInsets::symmetric(ROW_PAD_X, ROW_PAD_Y),
        Align(
            Alignment::new(-1.0, 0.0),
            segmented_control(
                labels,
                selected,
                |state: &mut AppSettingsState, index: usize| state.actions.set_refresh(index),
            ),
        ),
    );
    let mut rows = vec![
        any(group_label(REFRESH_LABEL, colors)),
        any(refresh),
        any(Padding(
            EdgeInsets::symmetric(ROW_PAD_X, 0.0),
            text(REFRESH_CAPTION).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        )),
        any(group_label("bell", colors)),
        bell_notifications_row(
            poll.bell_notifications,
            colors,
            |state: &mut AppSettingsState| state.actions.toggle_bell(),
        ),
        touch_feedback_row(
            poll.touch_feedback,
            colors,
            |state: &mut AppSettingsState| state.actions.toggle_touch_feedback(),
        ),
    ];
    rows.extend(extra);
    rows
}
