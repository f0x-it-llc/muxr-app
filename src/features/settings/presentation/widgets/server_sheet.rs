//! One saved server's actions, as a bottom sheet over app settings: switch, delete its
//! credential, forget it. Page-agnostic: a row borrow plus the three callbacks.

use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::icons::DELETE;
use frust::{
    AnyView, Axis, ButtonStyle, CrossAxisAlignment, Either, FlexView, IconData, SizedBox, View,
    any, button, inflexible, text,
};

use crate::AppState;
use crate::features::connect::domain::entities::{SavedServer, epoch_millis};
use crate::ui::action_icons::{KEY, row_mark};
use crate::ui::list_row::{ListRowView, list_row};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::groups::tls_posture;
use super::rows::stretch_column;

const HEADER_GAP: f64 = spacing::SM;
const SECTION_GAP: f64 = spacing::XL;
const ROW_HEIGHT: f64 = 52.0;
const TITLE_SIZE: f32 = 15.0;

pub const SWITCH_LABEL: &str = "Switch to this server";
pub const SHEET_DELETE_CREDENTIAL_LABEL: &str = "Delete saved credential";
pub const SHEET_FORGET_LABEL: &str = "Forget server";
pub const SAVED_CREDENTIAL_LABEL: &str = "saved credential";
pub const DELETE_LABEL: &str = "delete";
pub const FORGET_SERVER_LABEL: &str = "forget server";
pub const SHEET_FOOTNOTE: &str =
    "Tokens and server details open from server settings once connected.";

pub(in super::super) type SheetAction = Rc<dyn Fn(&mut AppState)>;

pub(in super::super) struct ServerSheetActions {
    pub on_switch: SheetAction,
    pub on_delete_credential: SheetAction,
    pub on_forget: SheetAction,
}

/// `endpoint · trust posture · last used`.
fn sheet_meta(server: &SavedServer) -> String {
    let (posture, _) = tls_posture(server.trust_mode);
    format!(
        "{} \u{b7} {posture} \u{b7} {}",
        server.endpoint(),
        server.last_used_label(epoch_millis())
    )
}

/// `server` is `None` once the row left the store, so the closing sheet has nothing to act on.
pub(in super::super) fn server_sheet(
    server: Option<&SavedServer>,
    colors: &Palette,
    actions: &ServerSheetActions,
) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let Some(server) = server else {
        return Either::Left(
            text(SHEET_FOOTNOTE).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        );
    };
    let header = text(server.label.clone())
        .style(inked(&theme.type_scale.title_small_emphasized, colors.fg))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);

    let on_switch = Rc::clone(&actions.on_switch);
    let switch = button(SWITCH_LABEL, move |state: &mut AppState| on_switch(state))
        .style(ButtonStyle::Primary);

    let credential = server.has_credential.then(|| {
        sheet_row(
            SHEET_DELETE_CREDENTIAL_LABEL,
            KEY,
            false,
            &actions.on_delete_credential,
        )
    });
    let forget =
        sheet_row(SHEET_FORGET_LABEL, DELETE, true, &actions.on_forget).title_ink(colors.error);
    let rows: Vec<ListRowView<AppState>> = credential.into_iter().chain([forget]).collect();

    let mut body: Vec<AnyView<AppState>> = vec![
        any(header),
        any(text(sheet_meta(server))
            .style(inked(&theme.type_scale.label_small, colors.fg_dim))
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis)),
        any(SizedBox::<AppState>(None, Some(SECTION_GAP - HEADER_GAP))),
        any(switch),
    ];
    body.push(any(stretch_column(rows)));
    body.push(any(SizedBox::<AppState>(
        None,
        Some(SECTION_GAP - HEADER_GAP),
    )));
    body.push(any(
        text(SHEET_FOOTNOTE).style(inked(&theme.type_scale.label_small, colors.fg_dim))
    ));
    Either::Right(
        FlexView::new(Axis::Vertical, body.into_iter().map(inflexible).collect())
            .cross_axis(CrossAxisAlignment::Stretch)
            .gap(HEADER_GAP),
    )
}

fn sheet_row(
    label: &'static str,
    mark: impl Into<IconData>,
    danger: bool,
    action: &SheetAction,
) -> ListRowView<AppState> {
    let action = Rc::clone(action);
    list_row(label)
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .leading(row_mark(mark, danger))
        .on_press(move |state: &mut AppState| action(state))
}
