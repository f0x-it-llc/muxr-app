//! A session as one 52 px row of a backend group: a tap attaches and a long-press opens the info
//! sheet, both off everything left of the agents and info buttons, which open their own overlays.

use frust::authoring::text::{FontWeight, TextOverflow};
use frust::authoring::{Color, Size};
use frust::icons::INFO;
use frust::{
    ConstrainedBox, EdgeInsets, FlexChild, GestureDetector, Padding, SizedBox, View, flexible,
    inflexible, text,
};
use frust_glyph::avatar;

use crate::features::sessions::domain::entities::Session;
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::super::pages::{self, SessionsState};
use super::backend_group::{BUTTON_BOX, BUTTON_PAD_RIGHT, BUTTON_RADIUS, agents_button, amber_dot};
use super::session_card::bell_mark;
use super::{active_theme, centered_row, h_gap};

/// Design constants (Penpot 12 · Cockpit `group` rows and `infoBtn`).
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

const INFO_LABEL: &str = "Info";
const THIS_DEVICE: &str = "this device";
const SAVED: &str = "saved";

pub(in crate::features::sessions::presentation) fn session_row(
    session: &Session,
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

    let tap_id = session.id.clone();
    let press_id = session.id.clone();
    let info_id = session.id.clone();
    let body = GestureDetector(
        SizedBox::<SessionsState>(None, Some(ROW_HEIGHT)).child(Padding(
            EdgeInsets {
                left: ROW_PAD_LEFT,
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
            },
            centered_row(lead),
        )),
    )
    .on_tap(move |state: &mut SessionsState| pages::attach(state, &tap_id))
    .on_long_press(move |state: &mut SessionsState| pages::open_info_sheet(state, &press_id));
    let info = icon_button(INFO, INFO_LABEL, move |state: &mut SessionsState| {
        pages::open_info_sheet(state, &info_id)
    })
    .ink(colors.fg_dim)
    .icon_size(INFO_ICON)
    .box_size(Size::new(BUTTON_BOX, BUTTON_BOX))
    .radius(BUTTON_RADIUS);
    let mut parts = vec![flexible(1, body)];
    if let Some(agents) = session.agents.as_ref().filter(|a| live && !a.is_empty()) {
        let agents_id = session.id.clone();
        parts.push(inflexible(agents_button(
            agents,
            colors,
            move |state: &mut SessionsState| pages::open_agents(state, &agents_id),
        )));
    }
    parts.extend([h_gap(INFO_GAP), inflexible(info), h_gap(BUTTON_PAD_RIGHT)]);
    centered_row(parts)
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
