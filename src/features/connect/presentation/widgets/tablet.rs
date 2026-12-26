//! Connect on a tablet: the saved servers and orientation on the left, the connect card on the
//! right. Pieces are generic over the state so the splash
//! assembles the same arrangement; `Wiring` is empty there and every piece only paints.

use std::rc::Rc;

use frust::authoring::text::{FontWeight, LineHeight};
use frust::{
    Align, Alignment, AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, NavigatorController,
    Padding, SizedBox, Stack, Theme, View, WindowMetrics, any, button, container, inflexible, row,
    safe_area, scroll_view, text, use_context,
};

use super::super::controller::ConnectMode;
use super::badge::SUBTITLE;
use super::cta::connect_block;
use super::getting_started::getting_started_row;
use super::keyring_dock::mono;
use super::layout::{clamp, gapped};
use super::mark::tablet_mark;
use super::qr_affordance::qr_block;
use super::saved::tablet_saved_card;
use super::tablet_form::{remember_check, token_group, url_group};
use super::trust::certificate_row;
use super::{Live, block_column, centered_row, h_gap, v_gap};
use crate::AppState;
use crate::features::connect::domain::entities::SavedServer;
use crate::ui::backdrop::page_backdrop;
use crate::ui::dot_grid::dot_grid;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;
use crate::ui::topbar::BACK_LABEL;

pub const SETTINGS_LABEL: &str = "Settings";
pub const HEADLINE_LEAD: &str = "Your terminal sessions,";
pub const BODY: &str = "Attach to zellij, herdr, tmux and rex sessions through muxrd on your own machine, and watch the agents running in them.";
pub const CARD_TITLE: &str = "Connect to server";
pub const CARD_TITLE_ADD: &str = "Connect to another server";
pub const URL_HINT: &str =
    "host:port. A bare host uses :443 under Public domain (CA) and :50051 under Trust anyway.";
pub const BIOMETRIC_CAPTION: &str = if cfg!(target_os = "ios") {
    "Face ID unlocks it"
} else {
    "Biometrics unlock it"
};
pub const CONNECT_LABEL: &str = "Connect";

const LEFT_WIDTH: f64 = 420.0;
const CARD_WIDTH: f64 = 470.0;
const COLUMN_GAP: f64 = 40.0;
const MIN_CARD_WIDTH: f64 = 340.0;
const CARD_PAD: f64 = 24.0;
const CARD_GAP: f64 = 16.0;
const CARD_RADIUS: f64 = 20.0;
const MARK_CELL: f64 = 16.0;
const MARK_GAP: f64 = 5.0;
const MARK_RADIUS: f64 = 3.0;
const HEADLINE_TEXT: f32 = 28.0;
const HEADLINE_LINE: f32 = 36.0;
const BODY_TEXT: f32 = 12.5;
const BODY_LINE: f32 = 20.0;
const TITLE_TEXT: f32 = 16.0;
const HINT_TEXT: f32 = 12.0;
const ACTION_HEIGHT: f64 = 52.0;
const DOT_ALPHA: f32 = 0.06;
const SIDE_PAD: f64 = 48.0;
const SETTINGS_HEIGHT: f64 = 44.0;
const HEADLINE_GAP: f64 = 12.0;
const CENTER_TOP: Alignment = Alignment { x: 0.0, y: -1.0 };

/// What a piece may act on; the splash passes nothing and the pieces only paint.
#[derive(Default)]
pub struct Wiring<'a> {
    pub live: Option<&'a Live>,
    pub overlays: Option<&'a NavigatorController<AppState>>,
}

/// The amber run of the headline; it names no device, since none can be told apart.
pub const HEADLINE_RUN: &str = "on this device.";

pub fn tablet_screen<S: 'static>(
    theme: &Theme,
    wiring: &Wiring,
    saved: &[SavedServer],
    mode: ConnectMode,
    full: bool,
) -> impl View<S> + use<S> {
    let pieces = tablet_pieces(theme, wiring, saved, mode);
    Stack(vec![
        any(page_backdrop::<S>()),
        tablet_layout(theme, full, pieces),
    ])
}

pub const PIECE_COUNT: usize = 5;

/// Headline, saved servers, getting started, settings, connect card: the splash's stagger order.
pub fn tablet_pieces<S: 'static>(
    theme: &Theme,
    wiring: &Wiring,
    saved: &[SavedServer],
    mode: ConnectMode,
) -> Vec<AnyView<S>> // erasure: keep accumulator into Vec<AnyView>
{
    let colors = Palette::from_theme(theme);
    vec![
        any(headline_block(theme, &colors)),
        any(tablet_saved_card(theme, &colors, saved, wiring.live)),
        any(getting_started_row(theme, &colors, wiring.overlays)),
        any(foot_link(wiring.live, mode)),
        any(connect_card(theme, &colors, wiring.live, mode)),
    ]
}

/// Lays the pieces out as [`tablet_screen`] does; the left column folds above the card when collapsed.
pub fn tablet_layout<S: 'static>(theme: &Theme, full: bool, pieces: Vec<AnyView<S>>) -> AnyView<S> // erasure: keep stored view table/registry
{
    let colors = Palette::from_theme(theme);
    let Ok([headline, saved, guide, settings, card]) =
        <[AnyView<S>; PIECE_COUNT]>::try_from(pieces)
    else {
        unreachable!("`tablet_pieces` yields exactly `PIECE_COUNT` pieces");
    };
    let top = corner_top();
    let pair_width = if full { pair_width() } else { None };
    let body = if let Some(width) = pair_width {
        let left = gapped(vec![headline, saved, guide, settings], spacing::XXL);
        let pair = SizedBox::<S>(Some(width), None).child(
            row()
                .flex(LEFT_WIDTH as u32, left)
                .child(h_gap::<S>(COLUMN_GAP))
                .flex(CARD_WIDTH as u32, card)
                .cross_axis(CrossAxisAlignment::Center),
        );
        any(Align(CENTER_TOP, pair))
    } else {
        any(clamp(gapped(
            vec![headline, saved, guide, settings, card],
            spacing::XXL,
        )))
    };
    // Shrink-wrapped so a short pair centres in the body and a tall one still scrolls.
    let body = scroll_view(Padding(
        EdgeInsets {
            left: SIDE_PAD,
            top: spacing::HERO + top,
            right: SIDE_PAD,
            bottom: spacing::HERO,
        },
        body,
    ))
    .shrink_wrap(true);
    let stage = Stack(vec![
        any(dot_grid::<S>(colors.well, colors.fg.with_alpha(DOT_ALPHA))),
        any(Align(Alignment::CENTER, body)),
    ]);
    // The well runs under the home indicator.
    any(safe_area(stage).bottom(false))
}

/// Width of the two-column pair: the design width when the body has room, shrunk in proportion
/// to what it has otherwise, `None` once the card column would fall under [`MIN_CARD_WIDTH`].
fn pair_width() -> Option<f64> {
    let design = LEFT_WIDTH + COLUMN_GAP + CARD_WIDTH;
    let Some(metrics) = use_context::<WindowMetrics>() else {
        return Some(design);
    };
    let pad = metrics.insets.padding();
    let body = metrics.size.width - 2.0 * SIDE_PAD - pad.left - pad.right;
    let width = body.min(design);
    let card = (width - COLUMN_GAP) * CARD_WIDTH / (LEFT_WIDTH + CARD_WIDTH);
    (card >= MIN_CARD_WIDTH).then_some(width)
}

/// Height the iPadOS window control claims at the top-left; zero elsewhere.
fn corner_top() -> f64 {
    use_context::<WindowMetrics>()
        .map(|metrics| metrics.insets.corner_insets.top_left)
        .map_or(0.0, |corner| corner.height)
}

/// The one route to app settings from a tablet with no server connected; on the add-server page,
/// reached from a connected frame that has its own settings, the way back instead.
fn foot_link<S: 'static>(live: Option<&Live>, mode: ConnectMode) -> impl View<S> + use<S> {
    let adding = mode == ConnectMode::Add;
    let on_press = live.map(|live| {
        if adding {
            Rc::clone(&live.on_back)
        } else {
            Rc::clone(&live.on_app_settings)
        }
    });
    let label = if adding { BACK_LABEL } else { SETTINGS_LABEL };
    Align(
        Alignment::CENTER,
        SizedBox::<S>(None, Some(SETTINGS_HEIGHT)).child(
            button(label, move |_state: &mut S| {
                if let Some(on_press) = &on_press {
                    on_press();
                }
            })
            .style(ButtonStyle::Ghost)
            .label_alignment(Alignment::CENTER),
        ),
    )
}

fn headline_block<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> + use<S> {
    let title = |ink| {
        mono(theme, HEADLINE_TEXT, ink)
            .with_weight(FontWeight::BOLD)
            .with_line_height(LineHeight::Absolute(HEADLINE_LINE))
    };
    let body =
        mono(theme, BODY_TEXT, colors.fg_muted).with_line_height(LineHeight::Absolute(BODY_LINE));
    let mark = centered_row::<S>(vec![inflexible(tablet_mark::<S>(
        colors,
        MARK_CELL,
        MARK_GAP,
        MARK_RADIUS,
    ))]);
    block_column::<S, _>((
        mark,
        v_gap::<S>(HEADLINE_GAP),
        text(HEADLINE_LEAD).style(title(colors.fg)),
        text(HEADLINE_RUN).style(title(colors.amber)),
        v_gap::<S>(HEADLINE_GAP),
        text(BODY).style(body),
    ))
}

fn connect_card<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
    mode: ConnectMode,
) -> impl View<S> + use<S> {
    let title = if mode == ConnectMode::Add {
        CARD_TITLE_ADD
    } else {
        CARD_TITLE
    };
    let heading = block_column::<S, _>((
        text(title).style(mono(theme, TITLE_TEXT, colors.fg).with_weight(FontWeight::BOLD)),
        v_gap::<S>(spacing::XS),
        text(SUBTITLE).style(mono(theme, HINT_TEXT, colors.fg_muted)),
    ));
    let pieces: Vec<AnyView<S>> = vec![
        any(heading),
        any(qr_block(theme, colors, live)),
        any(url_group(theme, colors, live)),
        any(token_group(theme, colors, live)),
        any(remember_check(theme, colors, live)),
        any(certificate_row(colors, live)),
        any(connect_block(
            theme,
            colors,
            live,
            CONNECT_LABEL,
            ACTION_HEIGHT,
        )),
    ];
    container(Padding(EdgeInsets::all(CARD_PAD), gapped(pieces, CARD_GAP)))
        .fill(colors.surface)
        .radius(CARD_RADIUS)
        .border(colors.hairline_strong, HAIRLINE)
}
