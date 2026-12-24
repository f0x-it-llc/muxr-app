//! The `/sessions` screen's widget clusters, page-coupled by design: each reads the page's state
//! type or calls its `pages::*` action shims.
//! Amber is brand/CTA and the Tablet selection wash, never a health signal: liveness is `success`.

mod agents_dialog;
mod backend_group;
mod detail;
mod home_list;
mod info_sheet;
mod list;
mod new_session_dialog;
mod notice_slot;
mod pane_map;
mod server_sheet;
mod server_strip;
mod session_row;
mod snapshot;
mod switcher_fab;
mod vitals_strip;

use frust::View;
use frust::{Axis, CrossAxisAlignment, FlexChild, FlexView, SizedBox, container, inflexible};

use crate::ui::palette::Palette;

use super::pages::SessionsState;

pub(crate) use server_sheet::{dialing_host, server_title};
pub(crate) use server_strip::host_of;
pub(crate) use snapshot::{built as snapshots_built, sessions_snapshot};
pub(crate) use switcher_fab::{shell_responsive, shell_window_metrics, switcher_fab};
pub use vitals_strip::{
    DISMISS_LABEL, LiveVitals, STALE_SUFFIX, TEASER_TEXT, TEASER_VALUE, VITALS_LABEL,
    live_vitals_strip, vitals_teaser,
};

pub(in crate::features::sessions::presentation) use crate::ui::palette::active_theme;
pub(in crate::features::sessions::presentation) use agents_dialog::open_agents_dialog;
pub(in crate::features::sessions::presentation) use backend_group::available_backends;
pub(in crate::features::sessions::presentation) use detail::detail_pane;
pub(in crate::features::sessions::presentation) use home_list::{
    HomeList, NeedsYou, home_band, home_column, home_pieces,
};
pub(in crate::features::sessions::presentation) use info_sheet::{mutable, open_info_sheet};
pub(in crate::features::sessions::presentation) use list::{
    header_band, master_detail, tablet_list, tablet_list_pieces,
};
pub(in crate::features::sessions::presentation) use new_session_dialog::{
    BackendChoice, open_new_session_dialog, open_new_session_dialog_for,
};
pub(in crate::features::sessions::presentation) use notice_slot::{home_notice, notice_slot};
pub(in crate::features::sessions::presentation) use server_sheet::phone_gate;
pub(in crate::features::sessions::presentation) use server_strip::{DOT, server_strip};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::features::sessions::presentation) enum LoadPhase {
    Loading,
    Failed,
    Loaded,
}

impl LoadPhase {
    pub(in crate::features::sessions::presentation) fn of(loaded: bool, settled: bool) -> Self {
        match (loaded, settled) {
            (true, _) => LoadPhase::Loaded,
            (false, true) => LoadPhase::Failed,
            (false, false) => LoadPhase::Loading,
        }
    }
}

/// Page tone behind `body`: `--bg-base`, so cards show an edge against the shell's surface clear colour.
pub(in crate::features::sessions::presentation) fn page_tone<V: View<SessionsState>>(
    body: V,
    colors: &Palette,
) -> impl View<SessionsState> + use<V> {
    container(body).fill(colors.base)
}

pub(super) fn h_gap(gap: f64) -> FlexChild<SessionsState> {
    inflexible(SizedBox::<SessionsState>(Some(gap), None))
}

pub(super) fn centered_row(children: Vec<FlexChild<SessionsState>>) -> FlexView<SessionsState> {
    FlexView::new(Axis::Horizontal, children).cross_axis(CrossAxisAlignment::Center)
}

pub(super) fn gapped_column<V: View<SessionsState>>(
    views: Vec<V>,
    gap: f64,
) -> FlexView<SessionsState> {
    let children = views.into_iter().map(inflexible).collect();
    FlexView::new(Axis::Vertical, children)
        .gap(gap)
        .cross_axis(CrossAxisAlignment::Stretch)
}
