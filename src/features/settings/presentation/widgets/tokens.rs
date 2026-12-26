//! The token list — filter, scope segments, two-line rows with a ⋯ menu — shared by the tokens
//! page and the Tablet card; the workbench detail lists them in a table. A minted token's secret is shown once, through [`secret_reveal_sheet`],
//! and never persisted. A read-only session's guard toasts rather than mints or revokes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::authoring::{Rect, Size};
use frust::{
    Align, Alignment, AnyView, Axis, ButtonStyle, CrossAxisAlignment, EdgeInsets, Either, FlexView,
    GestureDetector, Get, GetUntracked, NavigatorController, Padding, PopResult, RwSignal, Set,
    SizedBox, View, any, button, column, container, divider, flexible, icons, inflexible,
    safe_area, scroll_view, text, text_input,
};
use frust_glyph::{
    BadgeVariant, MenuEntry, TableAlign, TableWidth, badge, glyph_card, glyph_dialog, glyph_table,
    menu_item, menu_item_danger, menu_separator, segmented_control, show_glyph_dialog,
    table_column, table_text, table_view, toggle,
};

use crate::AppState;
use crate::features::settings::domain::entities::{AuthToken, MintedToken, TokenScope};
use crate::features::settings::presentation::controller::{ScopeFilter, TokenRow};
use crate::features::settings::presentation::pages::{self, SettingsState, TokenFrame};
use crate::features::settings::presentation::scramble::{self, ScramblePose};
use crate::ui::anchor::AnchorProbe;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;
use crate::ui::toasts::app_toasts;
use crate::ui::topbar::icon_button;

use super::pickers::PICK_TITLE_GAP;
use super::rows::{
    DETAIL_PAD_TOP, HAIRLINE, PANEL_RADIUS, RADIUS_FULL, ROW_LINE_GAP, ROW_PAD_X,
    SCROLL_PAD_BOTTOM, SETTINGS_CLAMP_WIDTH, centered_row, group_label, stretch_column,
};

/// A row is 60px, its hairline included.
const ROW_HEIGHT: f64 = 60.0;
/// The tokens panel's side inset, `padding:22px 24px`.
pub(in super::super) const TOKENS_PAD_X: f64 = 24.0;
const TOKENS_GAP: f64 = spacing::XL;
const TOKENS_PAD_BOTTOM: f64 = spacing::SHEET;
const TOKEN_LINE_GAP: f64 = spacing::TIGHT;
const META_GAP: f64 = spacing::XS;
/// `.token-scope{padding:2px 7px}`.
const CHIP_PAD_X: f64 = 7.0;
const CHIP_PAD_Y: f64 = spacing::MICRO;
/// The ⋯ press target, and the mark inside it.
const MORE_BOX: f64 = 44.0;
const MORE_MARK: f64 = 18.0;
const FILTER_TOP: f64 = spacing::LG;
const FILTER_GAP: f64 = spacing::BASE;
const STATUS_PAD: f64 = spacing::HERO;
const DIALOG_FIELD_GAP: f64 = spacing::XL;

pub const FILTER_PLACEHOLDER: &str = "filter tokens";
pub const NO_MATCH_LABEL: &str = "no tokens match";
pub const THIS_DEVICE_TAG: &str = "this device";
const META_SEPARATOR: &str = "\u{b7}";
const NO_TOKENS_LABEL: &str = "no tokens";
pub const NEW_TOKEN_ACTION: &str = "+ new token";
const TOKENS_LOADING: &str = "loading\u{2026}";
const TOKENS_FAILED: &str = "couldn't load tokens";
const MENU_COPY_NAME: &str = "Copy name";
const MENU_REVOKE: &str = "Revoke\u{2026}";
const CREATE_TOKEN_TITLE: &str = "New token";
const NAME_FIELD_LABEL: &str = "NAME";
pub const READ_ONLY_SUB_LINE: &str = "Can watch, can't type or change anything";
const DIALOG_CANCEL_LABEL: &str = "Cancel";
const DIALOG_SUBMIT_LABEL: &str = "Save";
pub(super) const READ_ONLY_TOGGLE_LABEL: &str = "read-only";
pub(super) const SECRET_REVEAL_TITLE: &str = "token secret";
const COPY_SECRET_LABEL: &str = "Copy secret";
const SECRET_DONE_LABEL: &str = "Done";
const SECRET_CAPTION: &str =
    "This is the only time this secret is shown. Copy it now — it can't be viewed again.";
const SECRET_ALREADY_DISMISSED: &str = "This secret has already been dismissed.";
/// Duplicated, since a feature never imports a sibling's `presentation`.
const COPIED_TOAST: &str = "Copied to clipboard";
const COPY_FAILED_TOAST: &str = "Couldn't copy to clipboard";

/// A row's ⋯ menu, in its on-screen order (a separator sits between the two).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenMenu {
    CopyName,
    Revoke,
}

impl TokenMenu {
    pub fn index(self) -> usize {
        match self {
            TokenMenu::CopyName => 0,
            TokenMenu::Revoke => 2,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        [TokenMenu::CopyName, TokenMenu::Revoke]
            .into_iter()
            .find(|entry| entry.index() == index)
    }
}

pub(in super::super) fn token_menu() -> Vec<MenuEntry> {
    vec![
        menu_item(MENU_COPY_NAME),
        menu_separator(),
        menu_item_danger(MENU_REVOKE),
    ]
}

pub type CopySink = Rc<dyn Fn(&str)>;

thread_local! {
    static COPY_NAME_SINK: RefCell<Option<CopySink>> = const { RefCell::new(None) };
}

/// Diverts Copy name and Copy secret from the system clipboard; `None` restores it.
pub fn set_copy_name_sink_for_tests(sink: Option<CopySink>) {
    COPY_NAME_SINK.with(|cell| *cell.borrow_mut() = sink);
}

/// A name is not a secret, so it takes the plain clipboard write.
pub(in super::super) fn copy_token_name(name: &str) {
    let sink = COPY_NAME_SINK.with(|cell| cell.borrow().clone());
    let copied = match sink {
        Some(sink) => {
            sink(name);
            true
        }
        None => frust_clipboard::Clipboard::set_text(name).is_ok(),
    };
    app_toasts().show(if copied {
        COPIED_TOAST
    } else {
        COPY_FAILED_TOAST
    });
}

fn copy_secret(secret: &str) {
    let sink = COPY_NAME_SINK.with(|cell| cell.borrow().clone());
    let copied = match sink {
        Some(sink) => {
            sink(secret);
            true
        }
        None => frust_clipboard::Clipboard::set_text_sensitive(secret).is_ok(),
    };
    app_toasts().show(if copied {
        COPIED_TOAST
    } else {
        COPY_FAILED_TOAST
    });
}

pub fn token_actions_label(name: &str) -> String {
    format!("{name} actions")
}

fn name_line(name: String, this_device: bool, ink: frust::Color) -> impl View<SettingsState> {
    let theme = active_theme();
    let mut parts = vec![
        flexible(
            1,
            text(name)
                .style(inked(&theme.type_scale.label_large, ink))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .loose(),
    ];
    if this_device {
        parts.push(inflexible(badge(THIS_DEVICE_TAG, BadgeVariant::Neutral)));
    }
    centered_row(parts).gap(spacing::SM)
}

fn meta_line(token: &AuthToken, colors: &Palette) -> impl View<SettingsState> {
    let theme = active_theme();
    let style = |ink| inked(&theme.type_scale.label_small, ink);
    let scope_ink = match token.scope {
        TokenScope::ReadOnly => colors.cyan,
        TokenScope::ReadWrite => colors.fg_dim,
    };
    centered_row(vec![
        inflexible(text(token.scope.label()).style(style(scope_ink))),
        inflexible(text(META_SEPARATOR).style(style(colors.fg_dim))),
        inflexible(text(token.created_label()).style(style(colors.fg_dim))),
    ])
    .gap(META_GAP)
}

fn token_item(row: &TokenRow, colors: &Palette) -> AnyView<SettingsState> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let name = row.token.name.clone();
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let at = Rc::clone(&anchor);
    let more = icon_button(
        icons::MORE_HORIZ,
        token_actions_label(&name),
        move |state: &mut SettingsState| pages::open_token_menu(state, &name, at.get()),
    )
    .ink(colors.fg_dim)
    .icon_size(MORE_MARK)
    .box_size(Size::new(MORE_BOX, MORE_BOX))
    .radius(theme.shape.small);
    any(token_row(
        name_line(row.token.name.clone(), row.this_device, colors.fg),
        meta_line(&row.token, colors),
        AnchorProbe {
            child: more,
            anchor,
        },
        None,
        colors,
    ))
}

/// `token` is the scramble's own snapshot. The ⋯ stays as a handlerless stand-in, so the row
/// neither jumps when the animation starts nor offers a second revoke.
fn scrambling_token_item(
    token: &AuthToken,
    this_device: bool,
    pose: &ScramblePose,
    colors: &Palette,
) -> AnyView<SettingsState> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let ink = if pose.glitching {
        colors.error
    } else {
        colors.fg
    };
    let more = icon_button(
        icons::MORE_HORIZ,
        token_actions_label(&token.name),
        |_state: &mut SettingsState| {},
    )
    .ink(colors.fg_faintest)
    .icon_size(MORE_MARK)
    .box_size(Size::new(MORE_BOX, MORE_BOX))
    .radius(theme.shape.small);
    // The ticker rides inside the row it drives, so the scroller's paint
    // culling can never leave one running without the other.
    let ticker = pose.running.then(scramble::frame_ticker);
    let row = token_row(
        name_line(pose.display.clone(), this_device, ink),
        meta_line(token, colors),
        more,
        ticker,
        colors,
    );
    any(scramble::collapsing(pose.ratio, row))
}

fn token_row(
    name_line: impl View<SettingsState>,
    meta: impl View<SettingsState>,
    more: impl View<SettingsState>,
    tail: Option<AnyView<SettingsState>>,
    colors: &Palette,
) -> impl View<SettingsState> {
    let lines = column()
        .child(name_line)
        .child(meta)
        .gap(TOKEN_LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    let line = centered_row(vec![flexible(1, lines), inflexible(more)]).gap(spacing::TIGHT);
    // erasure: keep accumulator into Vec<AnyView>
    let mut parts = vec![
        any(
            SizedBox::<SettingsState>(None, Some(ROW_HEIGHT - HAIRLINE)).child(Padding(
                EdgeInsets {
                    left: ROW_PAD_X,
                    top: 0.0,
                    right: spacing::TIGHT,
                    bottom: 0.0,
                },
                line,
            )),
        ),
        any(divider(colors.rule)),
    ];
    parts.extend(tail);
    stretch_column(parts)
}

/// Hand-composed: `glyph::badge` has no cyan/info variant for the read-only scope.
fn scope_chip(scope: TokenScope, colors: &Palette) -> impl View<SettingsState> {
    let theme = active_theme();
    let (fill, ink, border) = match scope {
        TokenScope::ReadWrite => (colors.raised, colors.fg_muted, Some(colors.outline)),
        TokenScope::ReadOnly => (colors.cyan_faint, colors.cyan, None),
    };
    let mut chip = container(Padding(
        EdgeInsets::symmetric(CHIP_PAD_X, CHIP_PAD_Y),
        text(scope.label()).style(inked(&theme.type_scale.label_small, ink)),
    ))
    .fill(fill)
    .radius(RADIUS_FULL);
    if let Some(border) = border {
        chip = chip.border(border, HAIRLINE);
    }
    chip
}

/// A token whose refresh already removed it keeps its scramble row at its old index (clamped),
/// orphans in ascending index, so nothing under it jumps while the collapse plays out.
fn token_rows(frame: &TokenFrame, colors: &Palette) -> Vec<AnyView<SettingsState>> {
    let animating = |name: &str| {
        frame
            .showing
            .iter()
            .find(|(entry, _)| entry.token.name == name)
    };
    let mut rows: Vec<AnyView<SettingsState>> = frame
        .view
        .rows
        .iter()
        .map(|row| match animating(&row.token.name) {
            Some((entry, pose)) => {
                scrambling_token_item(&entry.token, row.this_device, pose, colors)
            }
            None => token_item(row, colors),
        })
        .collect();

    let mut orphans: Vec<_> = frame
        .showing
        .iter()
        .filter(|(entry, _)| {
            !frame
                .view
                .rows
                .iter()
                .any(|row| row.token.name == entry.token.name)
        })
        .collect();
    orphans.sort_by_key(|(entry, _)| entry.index);
    for (entry, pose) in orphans {
        let at = entry.index.min(rows.len());
        let this_device = frame.device_token.as_deref() == Some(entry.token.name.as_str());
        rows.insert(
            at,
            scrambling_token_item(&entry.token, this_device, pose, colors),
        );
    }
    rows
}

/// The filter field and the scope segments, which stay above the rows.
fn token_list_header(frame: &TokenFrame) -> Vec<AnyView<SettingsState>> {
    let field = text_input(frame.query.clone(), pages::set_token_query)
        .placeholder(FILTER_PLACEHOLDER)
        .submit_on_enter(false);
    let labels = ScopeFilter::SEGMENTS
        .iter()
        .zip(frame.view.counts)
        .map(|(segment, count)| format!("{} {count}", segment.label()))
        .collect();
    let segments = segmented_control(
        labels,
        frame.segment.index(),
        |state: &mut SettingsState, index: usize| {
            if let Some(segment) = ScopeFilter::SEGMENTS.get(index) {
                pages::set_token_segment(state, *segment);
            }
        },
    );
    vec![any(Padding(
        EdgeInsets {
            left: ROW_PAD_X,
            top: FILTER_TOP,
            right: ROW_PAD_X,
            bottom: FILTER_GAP,
        },
        stretch_column((field, Align(Alignment::new(-1.0, 0.0), segments))).gap(FILTER_GAP),
    ))]
}

/// The list's load state, its empty filter result, or its `<shown> of <total>` count.
fn token_list_status(frame: &TokenFrame, colors: &Palette) -> Option<AnyView<SettingsState>> {
    let line = if frame.failed {
        TOKENS_FAILED.to_string()
    } else if !frame.loaded {
        TOKENS_LOADING.to_string()
    } else if frame.view.rows.is_empty() && frame.showing.is_empty() {
        if frame.view.total == 0 {
            NO_TOKENS_LABEL.to_string()
        } else {
            NO_MATCH_LABEL.to_string()
        }
    } else if frame.view.narrowed {
        format!("{} of {} tokens", frame.view.rows.len(), frame.view.total)
    } else {
        return None;
    };
    let theme = active_theme();
    Some(any(Padding(
        EdgeInsets::symmetric(ROW_PAD_X, STATUS_PAD),
        Align(
            Alignment::CENTER,
            text(line).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        ),
    )))
}

fn token_list_body(frame: &TokenFrame, colors: &Palette) -> Vec<AnyView<SettingsState>> {
    let mut body = token_rows(frame, colors);
    body.extend(token_list_status(frame, colors));
    body
}

/// The page: the filter stays put while the rows scroll beneath it. The shell's bar consumes the
/// top inset, so the safe area skips its top edge.
pub(in super::super) fn tokens_phone_page(
    frame: &TokenFrame,
    wide_clamp: bool,
    colors: &Palette,
) -> impl View<SettingsState> + use<> {
    let rows = scroll_view(Padding(
        EdgeInsets {
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: SCROLL_PAD_BOTTOM,
        },
        FlexView::new(
            Axis::Vertical,
            token_list_body(frame, colors)
                .into_iter()
                .map(inflexible)
                .collect(),
        )
        .cross_axis(CrossAxisAlignment::Stretch),
    ));
    let mut children: Vec<_> = token_list_header(frame)
        .into_iter()
        .map(inflexible)
        .collect();
    children.push(flexible(1, rows));
    let page =
        safe_area(FlexView::new(Axis::Vertical, children).cross_axis(CrossAxisAlignment::Stretch))
            .top(false);
    if wide_clamp {
        Either::Left(Align(
            Alignment::CENTER,
            SizedBox::<SettingsState>(Some(SETTINGS_CLAMP_WIDTH), None).child(page),
        ))
    } else {
        Either::Right(page)
    }
}

/// The Full-band card: `auth tokens · <n>` with `+ new token`, then the whole list, scrolling
/// with the page.
pub(in super::super) fn tokens_card(
    frame: &TokenFrame,
    read_only: bool,
    colors: &Palette,
) -> AnyView<SettingsState> {
    note_token_window(true);
    let theme = active_theme();
    let title = if frame.loaded && !frame.failed {
        format!("auth tokens \u{b7} {}", frame.view.total)
    } else {
        "auth tokens".to_string()
    };
    let ink = if read_only {
        colors.fg_faintest
    } else {
        colors.amber
    };
    let new_token = GestureDetector(Padding(
        EdgeInsets {
            left: spacing::SM,
            top: spacing::SM,
            right: ROW_PAD_X,
            bottom: spacing::SM,
        },
        text(NEW_TOKEN_ACTION).style(inked(&theme.type_scale.label_small, ink)),
    ))
    .on_tap(pages::open_create_token_dialog);
    let header = centered_row(vec![
        flexible(1, group_label(&title, colors)),
        inflexible(new_token),
    ]);
    let mut list = token_list_header(frame);
    list.extend(token_list_body(frame, colors));
    any(glyph_card::<SettingsState>().title(header).desc(
        FlexView::new(Axis::Vertical, list.into_iter().map(inflexible).collect())
            .cross_axis(CrossAxisAlignment::Stretch),
    ))
}

const COLUMN_NAME: &str = "name";
const COLUMN_SCOPE: &str = "scope";
const COLUMN_CREATED: &str = "created";
const COLUMN_ACTIONS: &str = "actions";
const COPY_NAME_LABEL: &str = "copy name";
const REVOKE_LABEL: &str = "revoke\u{2026}";
const SCOPE_COLUMN_WIDTH: f64 = 110.0;
const CREATED_COLUMN_WIDTH: f64 = 120.0;
const ACTIONS_COLUMN_WIDTH: f64 = 210.0;
const DOCKED_PAD: f64 = spacing::XL;

struct TableToken {
    name: String,
    this_device: bool,
    scope: TokenScope,
    created: String,
}

/// The tokens as a table: name (with `this device`), scope, created, then copy and revoke.
fn tokens_table(frame: &TokenFrame, colors: &Palette) -> AnyView<SettingsState> {
    let theme = active_theme();
    let rows: Vec<TableToken> = frame
        .view
        .rows
        .iter()
        .map(|row| TableToken {
            name: row.token.name.clone(),
            this_device: row.this_device,
            scope: row.token.scope,
            created: row.token.created_label(),
        })
        .collect();
    let columns = vec![
        table_column(COLUMN_NAME).width(TableWidth::Flex(3.0)),
        table_column(COLUMN_SCOPE).width(TableWidth::Fixed(SCOPE_COLUMN_WIDTH)),
        table_column(COLUMN_CREATED).width(TableWidth::Fixed(CREATED_COLUMN_WIDTH)),
        table_column(COLUMN_ACTIONS)
            .width(TableWidth::Fixed(ACTIONS_COLUMN_WIDTH))
            .align(TableAlign::End),
    ];
    let count = rows.len();
    let palette = *colors;
    let empty = token_list_status(frame, colors).unwrap_or_else(|| {
        any(text(NO_TOKENS_LABEL).style(inked(&theme.type_scale.label_small, colors.fg_dim)))
    });
    any(
        glyph_table::<SettingsState>(columns, count, move |row, column| {
            let token = &rows[row];
            match column {
                0 => {
                    let mut cells = vec![flexible(
                        1,
                        text(token.name.clone())
                            .style(inked(&active_theme().type_scale.body_small, palette.fg))
                            .max_lines(1)
                            .overflow(TextOverflow::Ellipsis),
                    )];
                    if token.this_device {
                        cells.push(inflexible(badge(THIS_DEVICE_TAG, BadgeVariant::Accent)));
                    }
                    table_view(centered_row(cells).gap(spacing::SM))
                }
                1 => table_view(scope_chip(token.scope, &palette)),
                2 => table_text(token.created.clone()).muted(true),
                _ => {
                    let (copying, revoking) = (token.name.clone(), token.name.clone());
                    table_view(centered_row(vec![
                        inflexible(
                            button(COPY_NAME_LABEL, move |_state: &mut SettingsState| {
                                copy_token_name(&copying)
                            })
                            .style(ButtonStyle::Ghost)
                            .small(),
                        ),
                        inflexible(
                            button(REVOKE_LABEL, move |state: &mut SettingsState| {
                                pages::open_revoke_dialog(state, &revoking)
                            })
                            .style(ButtonStyle::Danger)
                            .small(),
                        ),
                    ]))
                }
            }
        })
        .row_height(ROW_HEIGHT)
        .empty(empty),
    )
}

/// The create result, docked under the header: the secret once, a copy and a done.
fn docked_secret(minted: &MintedToken, colors: &Palette) -> AnyView<SettingsState> {
    let theme = active_theme();
    let secret = minted.token.to_string();
    let secret_copy = secret.clone();
    let scope = minted.scope;
    let head = centered_row(vec![
        flexible(
            1,
            text(format!("Created {}", minted.name))
                .style(inked(&theme.type_scale.label_large, colors.fg)),
        ),
        inflexible(scope_chip(scope, colors)),
    ])
    .gap(spacing::SM);
    let actions = centered_row(vec![
        inflexible(
            button(COPY_SECRET_LABEL, move |_state: &mut SettingsState| {
                copy_secret(&secret_copy)
            })
            .style(ButtonStyle::Primary)
            .small(),
        ),
        inflexible(
            button(SECRET_DONE_LABEL, |state: &mut SettingsState| {
                pages::dismiss_secret(state)
            })
            .style(ButtonStyle::Ghost)
            .small(),
        ),
    ])
    .gap(spacing::SM);
    any(Padding(
        EdgeInsets::all(0.0),
        glyph_card::<SettingsState>().desc(
            stretch_column((
                head,
                text(SECRET_REVEAL_TITLE.to_uppercase())
                    .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
                container(Padding(
                    EdgeInsets::all(DOCKED_PAD),
                    text(secret).style(inked(&theme.type_scale.title_small, colors.fg)),
                ))
                .fill(colors.raised)
                .radius(theme.shape.small),
                text(SECRET_CAPTION).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
                actions,
            ))
            .gap(spacing::SM),
        ),
    ))
}

/// The detail: the docked create result, the filter with `+ new token` beside it, the scope
/// segments, then the table in its rounded panel filling the rest.
pub(in super::super) fn tokens_detail(
    frame: &TokenFrame,
    minted: Option<&MintedToken>,
    read_only: bool,
    colors: &Palette,
) -> AnyView<SettingsState> {
    note_token_window(true);
    let mut children: Vec<_> = Vec::new(); // erasure: keep accumulator into Vec<AnyView>
    children.extend(minted.map(|minted| inflexible(docked_secret(minted, colors))));
    children.push(inflexible(stage_filter(frame, read_only)));
    children.push(flexible(
        1,
        container(tokens_table(frame, colors))
            .border(colors.rule, HAIRLINE)
            .radius(PANEL_RADIUS),
    ));
    any(Padding(
        EdgeInsets {
            left: TOKENS_PAD_X,
            top: DETAIL_PAD_TOP,
            right: TOKENS_PAD_X,
            bottom: TOKENS_PAD_BOTTOM,
        },
        FlexView::new(Axis::Vertical, children)
            .cross_axis(CrossAxisAlignment::Stretch)
            .gap(TOKENS_GAP),
    ))
}

/// The filter field and its `+ new token`, then the scope segments; a read-only session shows
/// the button quiet and the press toasts.
fn stage_filter(frame: &TokenFrame, read_only: bool) -> AnyView<SettingsState> {
    let field = text_input(frame.query.clone(), pages::set_token_query)
        .placeholder(FILTER_PLACEHOLDER)
        .submit_on_enter(false);
    let style = if read_only {
        ButtonStyle::Ghost
    } else {
        ButtonStyle::Primary
    };
    let new_token = button(NEW_TOKEN_ACTION, pages::open_create_token_dialog).style(style);
    let labels = ScopeFilter::SEGMENTS
        .iter()
        .zip(frame.view.counts)
        .map(|(segment, count)| format!("{} {count}", segment.label()))
        .collect();
    let segments = segmented_control(
        labels,
        frame.segment.index(),
        |state: &mut SettingsState, index: usize| {
            if let Some(segment) = ScopeFilter::SEGMENTS.get(index) {
                pages::set_token_segment(state, *segment);
            }
        },
    );
    any(stretch_column((
        centered_row(vec![flexible(1, field), inflexible(new_token)]).gap(spacing::MD),
        Align(Alignment::new(-1.0, 0.0), segments),
    ))
    .gap(spacing::MD))
}

thread_local! {
    static TABLET_WINDOW: Cell<bool> = const { Cell::new(false) };
}

/// Set by each build of a token list: a press cannot read the window's size class, which picks
/// the new-token form's surface.
pub(in super::super) fn note_token_window(tablet: bool) {
    TABLET_WINDOW.with(|cell| cell.set(tablet));
}

type SubmitToken = Rc<dyn Fn(&mut AppState, String, bool)>;

/// A dialog on a tablet, a bottom sheet on a phone. `on_submit` gets the trimmed, non-empty
/// name; every other dismissal closes without a callback.
pub(in super::super) fn open_create_token_dialog(
    overlays: &NavigatorController<AppState>,
    on_submit: impl Fn(&mut AppState, String, bool) + 'static,
) {
    let on_submit: SubmitToken = Rc::new(on_submit);
    if TABLET_WINDOW.with(Cell::get) {
        show_token_dialog(overlays, on_submit);
    } else {
        show_token_sheet(overlays, on_submit);
    }
}

fn show_token_dialog(overlays: &NavigatorController<AppState>, on_submit: SubmitToken) {
    let name = RwSignal::new(String::new());
    let read_only = RwSignal::new(false);
    let page_nav = overlays.clone();
    show_glyph_dialog(
        overlays,
        move || {
            let submit_nav = page_nav.clone();
            let cancel_nav = page_nav.clone();
            let submit: Rc<dyn Fn(&mut AppState)> = Rc::new(move |_state: &mut AppState| {
                submit_create_token(
                    &submit_nav,
                    &name.get_untracked(),
                    read_only.get_untracked(),
                )
            });
            let can_submit = create_token_submittable(&name.get());
            glyph_dialog()
                .title(CREATE_TOKEN_TITLE)
                .content(new_token_fields(name, read_only, Rc::clone(&submit)))
                .action(cancel_button(move || cancel_nav.pop()))
                .action(save_button(can_submit, submit))
        },
        move |state: &mut AppState, result: PopResult| {
            if let Some((typed, read_only)) = result.take::<(String, bool)>() {
                on_submit(state, typed, read_only);
            }
        },
    );
}

fn show_token_sheet(overlays: &NavigatorController<AppState>, on_submit: SubmitToken) {
    let name = RwSignal::new(String::new());
    let read_only = RwSignal::new(false);
    // A second Enter can arrive before the pop is applied, and must not mint again.
    let sent = Rc::new(Cell::new(false));
    let page_nav = overlays.clone();
    show_scroll_sheet(overlays, move |sheet: &SheetHandle| {
        let theme = active_theme();
        let colors = Palette::from_theme(&theme);
        let submit: Rc<dyn Fn(&mut AppState)> = {
            let nav = page_nav.clone();
            let sent = Rc::clone(&sent);
            let on_submit = Rc::clone(&on_submit);
            Rc::new(move |state: &mut AppState| {
                let typed = name.get_untracked();
                let typed = typed.trim();
                if typed.is_empty() || sent.replace(true) {
                    return;
                }
                // Popped at once, not closed: a fast mint would push the secret over a sheet
                // still animating out.
                nav.pop();
                on_submit(state, typed.to_string(), read_only.get_untracked());
            })
        };
        let cancel = sheet.clone();
        let can_submit = create_token_submittable(&name.get());
        stretch_column((
            text(CREATE_TOKEN_TITLE)
                .style(inked(&theme.type_scale.title_small_emphasized, colors.fg)),
            SizedBox::<AppState>(None, Some(PICK_TITLE_GAP)),
            new_token_fields(name, read_only, Rc::clone(&submit)),
            SizedBox::<AppState>(None, Some(DIALOG_FIELD_GAP)),
            centered_row(vec![
                flexible(1, cancel_button(move || _ = cancel.close())),
                flexible(1, save_button(can_submit, submit)),
            ])
            .gap(spacing::SM),
        ))
    });
}

/// The name field, then the read-only switch over what it means.
fn new_token_fields(
    name: RwSignal<String>,
    read_only: RwSignal<bool>,
    submit: Rc<dyn Fn(&mut AppState)>,
) -> impl View<AppState> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let field = text_input(name.get(), move |_state: &mut AppState, next: String| {
        name.set(next)
    })
    .on_submit(move |state: &mut AppState, typed: String| {
        name.set(typed);
        submit(state);
    });
    let toggle = dialog_read_only_row(read_only.get(), &colors, move |_state: &mut AppState| {
        read_only.set(!read_only.get_untracked())
    });
    column()
        .child(text(NAME_FIELD_LABEL).style(inked(&theme.type_scale.label_small, colors.fg_dim)))
        .child(SizedBox::<AppState>(None, Some(spacing::TIGHT)))
        .child(field)
        .child(SizedBox::<AppState>(None, Some(DIALOG_FIELD_GAP)))
        .child(toggle)
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn cancel_button(on_cancel: impl Fn() + 'static) -> impl View<AppState> {
    button(DIALOG_CANCEL_LABEL, move |_state: &mut AppState| {
        on_cancel()
    })
    .style(ButtonStyle::Ghost)
    .small()
}

fn save_button(can_submit: bool, submit: Rc<dyn Fn(&mut AppState)>) -> impl View<AppState> {
    button(DIALOG_SUBMIT_LABEL, move |state: &mut AppState| {
        submit(state)
    })
    .style(if can_submit {
        ButtonStyle::Primary
    } else {
        ButtonStyle::Ghost
    })
    .small()
}

fn create_token_submittable(text: &str) -> bool {
    !text.trim().is_empty()
}

fn submit_create_token(nav: &NavigatorController<AppState>, typed: &str, read_only: bool) {
    let name = typed.trim();
    if name.is_empty() {
        return;
    }
    nav.pop_with_result(PopResult::of((name.to_string(), read_only)));
}

/// No outer `GestureDetector`: it and the toggle both capture the pointer on `Down`.
fn dialog_read_only_row(
    on: bool,
    colors: &Palette,
    on_toggle: impl Fn(&mut AppState) + 'static,
) -> impl View<AppState> {
    let theme = active_theme();
    let toggle_view = toggle::<AppState, _>(on, move |state: &mut AppState, _requested: bool| {
        on_toggle(state)
    })
    .label(READ_ONLY_TOGGLE_LABEL);
    let lines = column()
        .child(text(READ_ONLY_TOGGLE_LABEL).style(inked(&theme.type_scale.label_large, colors.fg)))
        .child(text(READ_ONLY_SUB_LINE).style(inked(&theme.type_scale.label_small, colors.fg_dim)))
        .gap(TOKEN_LINE_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    centered_row(vec![flexible(1, lines), inflexible(toggle_view)]).gap(spacing::SM)
}

/// `minted` is `None` only when the pending secret was cleared before this body re-ran.
pub(in super::super) fn secret_reveal_sheet<D>(
    minted: Option<&MintedToken>,
    colors: &Palette,
    on_done: D,
) -> impl View<AppState> + use<D>
where
    D: Fn(&mut AppState) + 'static,
{
    let theme = active_theme();
    let Some(minted) = minted else {
        return Either::Left(
            text(SECRET_ALREADY_DISMISSED)
                .style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        );
    };
    // The rendered secret is a plain `String` outside `Zeroizing`'s scrub-on-drop for the rest
    // of this build call: the shaped glyph run and the clipboard write both need one.
    let secret = minted.token.to_string();
    let secret_copy = secret.clone();
    Either::Right(stretch_column((
        text(SECRET_REVEAL_TITLE).style(inked(&theme.type_scale.title_small_emphasized, colors.fg)),
        SizedBox::<AppState>(None, Some(PICK_TITLE_GAP)),
        text(minted.name.clone()).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        SizedBox::<AppState>(None, Some(ROW_LINE_GAP)),
        container(Padding(
            EdgeInsets::all(ROW_PAD_X),
            text(secret).style(inked(&theme.type_scale.title_small, colors.fg)),
        ))
        .fill(colors.raised)
        .radius(theme.shape.small),
        SizedBox::<AppState>(None, Some(DIALOG_FIELD_GAP)),
        button(COPY_SECRET_LABEL, move |_state: &mut AppState| {
            copy_secret(&secret_copy)
        })
        .style(ButtonStyle::Primary)
        .small(),
        SizedBox::<AppState>(None, Some(TOKEN_LINE_GAP)),
        text(SECRET_CAPTION).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        SizedBox::<AppState>(None, Some(DIALOG_FIELD_GAP)),
        button(SECRET_DONE_LABEL, move |state: &mut AppState| {
            on_done(state)
        })
        .style(ButtonStyle::Ghost)
        .small(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_index_decodes_to_the_entry_it_names() {
        let entries = token_menu();
        for choice in [TokenMenu::CopyName, TokenMenu::Revoke] {
            assert!(matches!(entries[choice.index()], MenuEntry::Item(_)));
            assert_eq!(TokenMenu::from_index(choice.index()), Some(choice));
        }
        assert_eq!(
            TokenMenu::from_index(1),
            None,
            "the separator chooses nothing"
        );
    }
}
