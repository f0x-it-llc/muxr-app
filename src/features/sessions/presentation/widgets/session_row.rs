//! A session as one 52 px row of a backend group. On the phone a tap attaches and the agents and
//! info buttons open their own overlays; on Tablet a tap selects and the row has no info button.
//! A long-press opens the info sheet in both.

use frust::authoring::text::{FontWeight, TextOverflow};
use frust::authoring::{Color, Size};
use frust::icons::{INFO, NOTIFICATIONS};
use frust::{
    Align, Alignment, ConstrainedBox, EdgeInsets, Either, FlexChild, FlexView, GestureDetector,
    Padding, SizedBox, View, colored_box, container, flexible, icon, inflexible, text,
};
use frust_glyph::{BadgeVariant, avatar};

use crate::features::sessions::domain::entities::{Session, SessionStatus};
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::super::pages::{self, SessionsState};
use super::backend_group::{BUTTON_BOX, BUTTON_PAD_RIGHT, BUTTON_RADIUS, agents_button, amber_dot};
use super::{active_theme, centered_row, h_gap};

/// Design constants (Penpot 12 · Cockpit `group` rows and `infoBtn`).
const CENTER_LEFT: Alignment = Alignment { x: -1.0, y: 0.0 };
const ROW_HEIGHT: f64 = 52.0;
const ROW_PAD_LEFT: f64 = spacing::LG;
const AVATAR_SIZE: f64 = 26.0;
const AVATAR_GAP: f64 = spacing::MD;
const NAME_SIZE: f32 = 12.5;
/// Leaves the inline words and the trailing controls their room on a phone-width row.
const NAME_MAX_WIDTH: f64 = 150.0;
const WORD_GAP: f64 = spacing::MD;
const DOT_SIZE: f64 = 6.0;
const DOT_GAP: f64 = spacing::TIGHT;
const INFO_GAP: f64 = spacing::TIGHT;
const INFO_ICON: f64 = 18.0;
const SELECTED_BAR: f64 = 2.0;
const SELECTED_WASH_ALPHA: f32 = 0.08;
const BELL_ICON: f64 = 14.0;

const INFO_LABEL: &str = "Info";
const THIS_DEVICE: &str = "this device";
const SAVED: &str = "saved";

/// What a row's tap does: attach (phone) or select (Tablet's master column).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::features::sessions::presentation) enum RowMode {
    Attach,
    Select { selected: bool },
}

/// The list's mode, carrying the Tablet selection the rows and roll-ups compare against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::features::sessions::presentation) enum ListMode<'a> {
    Phone,
    Tablet { selected: Option<&'a str> },
}

impl ListMode<'_> {
    pub(super) fn row(self, id: &str) -> RowMode {
        match self {
            ListMode::Phone => RowMode::Attach,
            ListMode::Tablet { selected } => RowMode::Select {
                selected: selected == Some(id),
            },
        }
    }
}

pub(in crate::features::sessions::presentation) fn session_row(
    session: &Session,
    mode: RowMode,
    colors: &Palette,
) -> impl View<SessionsState> {
    let theme = active_theme();
    let live = session.status.is_live();
    let mut name_style = inked(
        &theme.type_scale.body_small,
        if live { colors.fg } else { colors.fg_dim },
    );
    name_style.size = NAME_SIZE;
    name_style.weight = FontWeight::MEDIUM;
    let name = text(session.name.clone())
        .style(name_style)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let mut lead = vec![
        inflexible(avatar_tile(session, colors)),
        h_gap(AVATAR_GAP),
        inflexible(ConstrainedBox().max_width(NAME_MAX_WIDTH).child(name)),
    ];
    lead.extend(inline_words(session, colors));
    lead.push(flexible(1, SizedBox::<SessionsState>(None, None)));

    let pad_left = match mode {
        RowMode::Attach => ROW_PAD_LEFT,
        RowMode::Select { .. } => ROW_PAD_LEFT - SELECTED_BAR,
    };
    let tap_id = session.id.clone();
    let press_id = session.id.clone();
    let body = GestureDetector(
        SizedBox::<SessionsState>(None, Some(ROW_HEIGHT)).child(Padding(
            EdgeInsets {
                left: pad_left,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            },
            Align(CENTER_LEFT, centered_row(lead)),
        )),
    )
    .on_tap(move |state: &mut SessionsState| tap_row(state, mode, &tap_id))
    .on_long_press(move |state: &mut SessionsState| pages::open_info_sheet(state, &press_id));
    let mut parts = vec![flexible(1, body)];
    if let Some(agents) = session.agents.as_ref().filter(|a| live && !a.is_empty()) {
        let agents_id = session.id.clone();
        parts.push(inflexible(agents_button(
            agents,
            colors,
            move |state: &mut SessionsState| match mode {
                RowMode::Attach => pages::open_agents(state, &agents_id),
                RowMode::Select { .. } => pages::select(state, &agents_id),
            },
        )));
    }
    match mode {
        RowMode::Attach => {
            let info_id = session.id.clone();
            let info = icon_button(INFO, INFO_LABEL, move |state: &mut SessionsState| {
                pages::open_info_sheet(state, &info_id)
            })
            .ink(colors.fg_dim)
            .icon_size(INFO_ICON)
            .box_size(Size::new(BUTTON_BOX, BUTTON_BOX))
            .radius(BUTTON_RADIUS);
            parts.extend([h_gap(INFO_GAP), inflexible(info), h_gap(BUTTON_PAD_RIGHT)]);
            Either::Left(centered_row(parts))
        }
        RowMode::Select { selected } => {
            parts.push(h_gap(BUTTON_PAD_RIGHT));
            Either::Right(selectable(centered_row(parts), selected, colors))
        }
    }
}

fn tap_row(state: &mut SessionsState, mode: RowMode, id: &str) {
    match mode {
        RowMode::Attach => pages::attach(state, id),
        RowMode::Select { .. } => pages::select(state, id),
    }
}

/// The amber wash and leading bar of the selected row; an unselected row keeps the bar's slot so
/// its content never shifts.
fn selectable(
    row: FlexView<SessionsState>,
    selected: bool,
    colors: &Palette,
) -> impl View<SessionsState> {
    let bar = if selected {
        colors.amber
    } else {
        Color::TRANSPARENT
    };
    let edge = colored_box::<SessionsState>()
        .size(SELECTED_BAR, ROW_HEIGHT)
        .fill(bar);
    let mut band = container(centered_row(vec![inflexible(edge), flexible(1, row)]));
    if selected {
        band = band.fill(colors.amber.with_alpha(SELECTED_WASH_ALPHA));
    }
    band
}

/// The initial on a green tile while running, a neutral one when resurrectible.
fn avatar_tile(session: &Session, colors: &Palette) -> impl View<SessionsState> {
    let (background, ink) = if session.status.is_live() {
        (colors.success_faint, colors.success)
    } else {
        (colors.raised, colors.fg_muted)
    };
    avatar(session.initial())
        .size(AVATAR_SIZE)
        .background(background)
        .foreground(ink)
        .border_color(Color::TRANSPARENT)
}

fn inline_words(session: &Session, colors: &Palette) -> Vec<FlexChild<SessionsState>> {
    let theme = active_theme();
    let word = |ink| {
        let mut style = inked(&theme.type_scale.label_small, ink);
        style.weight = FontWeight::MEDIUM;
        style
    };
    let mut words = Vec::new();
    if session.is_current {
        words.extend([
            h_gap(WORD_GAP),
            inflexible(amber_dot(DOT_SIZE, colors)),
            h_gap(DOT_GAP),
            inflexible(text(THIS_DEVICE).style(word(colors.amber))),
        ]);
    }
    if !session.status.is_live() {
        words.extend([
            h_gap(WORD_GAP),
            inflexible(text(SAVED).style(word(colors.fg_dim))),
        ]);
    }
    if session.has_bell {
        words.extend([h_gap(WORD_GAP), inflexible(bell_mark(colors))]);
    }
    words
}

pub(super) fn bell_mark(colors: &Palette) -> impl View<SessionsState> {
    icon(NOTIFICATIONS).size(BELL_ICON).color(colors.warning)
}

/// Never amber: a chip is not a selection.
pub(super) fn status_variant(status: SessionStatus) -> BadgeVariant {
    if status.is_live() {
        BadgeVariant::Success
    } else {
        BadgeVariant::Neutral
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liveness_is_success_and_never_the_brand_hue() {
        assert_eq!(
            status_variant(SessionStatus::Running),
            BadgeVariant::Success
        );
        assert_eq!(
            status_variant(SessionStatus::Resurrectible),
            BadgeVariant::Neutral
        );
    }

    #[test]
    fn only_the_tablet_rows_select_and_only_the_selected_id_is_marked() {
        assert_eq!(ListMode::Phone.row("a"), RowMode::Attach);
        let tablet = ListMode::Tablet {
            selected: Some("a"),
        };
        assert_eq!(tablet.row("a"), RowMode::Select { selected: true });
        assert_eq!(tablet.row("b"), RowMode::Select { selected: false });
        assert_eq!(
            ListMode::Tablet { selected: None }.row("a"),
            RowMode::Select { selected: false }
        );
    }
}
