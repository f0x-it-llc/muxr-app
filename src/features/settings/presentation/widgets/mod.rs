//! The settings screens' widget clusters, re-exported flat for `pages` and `app_pages`. Amber
//! marks brand, CTA and selection state only, never health; every mark is a `frust::icons`
//! vector or a single-font-safe text mark, never an emoji.

mod appearance_detail;
mod cards;
mod font_picker;
mod groups;
mod identity;
mod misc;
mod pickers;
mod pro;
mod rows;
mod saved_servers;
mod sections;
mod server_sheet;
mod theme_row;
mod tokens;
mod two_pane;

pub(super) use appearance_detail::{TerminalDetail, TerminalLayout, terminal_rows};
pub(super) use cards::{CardColumn, ServerCards, card_grid, server_tablet_scroller};
pub(super) use font_picker::{
    FONT_META_BUILT_IN, FONT_META_DOWNLOADED, FontPicker, FontRow, font_picker_sheet,
};
pub use groups::{THEME_CREDITS_LABEL, THEME_LABEL};
pub(super) use groups::{
    about_rows, app_settings_rows, appearance_rows, forget_server_row, poll_rows,
    saved_credential_row, tokens_row,
};
pub(super) use identity::identity_card;
pub(super) use misc::{DISCONNECT_COPY, DISCONNECT_LABEL, disconnect_button, lock_button};
pub(super) use pickers::{Picker, PickerKind, picker_sheet};
pub(super) use pro::pro_rows;
pub use pro::{PLAN_LABEL, PRO_GROUP_LABEL, PRO_TAG_LABEL};
pub(super) use rows::{
    DETAIL_PAD_X, ROW_PAD_X, RowAction, RowHost, group_label, page_tone, phone_scroller,
};
pub use saved_servers::{CONNECTED_META, CREDENTIAL_CHIP, SERVERS_GROUP_LABEL, THIS_SERVER_CHIP};
pub(super) use saved_servers::{no_saved_servers_row, saved_server_item};
pub(super) use sections::{behaviour_rows, scrolled};
pub use server_sheet::{
    DELETE_LABEL, FORGET_SERVER_LABEL, SAVED_CREDENTIAL_LABEL, SHEET_FOOTNOTE, SWITCH_LABEL,
};
pub(super) use server_sheet::{ServerSheetActions, SheetAction, server_sheet};
pub use theme_row::{CURRENT_THEME_VALUE, DARK_TAB, LIGHT_TAB};
pub(super) use theme_row::{ThemeRow, family_header, theme_row, theme_tabs};
pub use tokens::{
    FILTER_PLACEHOLDER, NEW_TOKEN_ACTION, NO_MATCH_LABEL, THIS_DEVICE_PREFIX, TokenMenu,
    set_copy_name_sink_for_tests, token_actions_label,
};
pub(super) use tokens::{
    TOKENS_PAD_X, copy_token_name, open_create_token_dialog, secret_reveal_sheet, token_menu,
    tokens_card, tokens_detail, tokens_phone_page,
};
pub use two_pane::{BACK_ROW_HEIGHT, HEADER_HEIGHT};
pub(super) use two_pane::{Pane, Section, header_row, two_pane};
