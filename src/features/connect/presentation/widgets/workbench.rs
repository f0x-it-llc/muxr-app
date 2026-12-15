//! Connect under the tablet workbench: a connect-mode strip, the saved servers and orientation
//! on the left, the connect card on the right. Pieces are generic over the state so the splash
//! assembles the same arrangement; `Wiring` is empty there and every piece only paints.

use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::text::TextAlign;
use frust::{
    Align, Alignment, AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, NavigatorController,
    Padding, SizedBox, Stack, Theme, View, WindowMetrics, any, button, colored_box, container,
    flexible, icons, inflexible, rich_text, row, safe_area, scroll_view, span, text, use_context,
};
use frust_glyph::{RailItem, glyph_rail, rail_item};

use super::super::controller::ConnectMode;
use super::fields::{server_url_field, token_field};
use super::getting_started::getting_started_row;
use super::layout::{clamp, gapped};
use super::pairing::{pairing_banner, pairing_chrome};
use super::saved::workbench_saved_card;
use super::trust::remember_row;
use super::{Live, block_column, centered_row, h_gap, v_gap};
use crate::AppState;
use crate::features::connect::domain::entities::{SavedServer, epoch_millis};
use crate::features::servers::di::{STRIP_WIDTH, connect_strip_faces, strip_tile};
use crate::features::servers::domain::entities::FaceKind;
use crate::features::settings::di::{SharedPreferencesRepository, workbench_prefs};
use crate::routes::{APP_SETTINGS_ROUTE, Nav};
use crate::ui::backdrop::page_backdrop;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;

pub const ADD_SERVER_LABEL: &str = "Add server";
pub const SETTINGS_LABEL: &str = "Settings";
pub const HEADLINE_LEAD: &str = "Your terminal sessions,";
pub const BODY: &str = "Attach to zellij, herdr, tmux and rex sessions through muxrd on your own machine, and watch the agents running in them.";
pub const CARD_TITLE: &str = "Connect to server";
pub const CARD_TITLE_ADD: &str = "Connect to another server";
pub const QR_HINT: &str = "or pair with a QR code";
pub const URL_HINT: &str =
    "host:port. A bare host uses :443 under Public domain (CA) and :50051 under Trust anyway.";
pub const BIOMETRIC_CAPTION: &str = "Biometrics unlock remembered credentials";
pub const CONNECT_LABEL: &str = "Connect \u{2192}";

const LEFT_WIDTH: f64 = 420.0;
const CARD_WIDTH: f64 = 470.0;
const COLUMN_GAP: f64 = 40.0;
const MIN_CARD_WIDTH: f64 = 340.0;
const CARD_PAD: f64 = 22.0;
const CARD_GAP: f64 = 16.0;
const SIDE_PAD: f64 = 48.0;
const ACTION_HEIGHT: f64 = 48.0;
const RAIL_PAD: f64 = 8.0;
const ITEM_PITCH: f64 = 48.0;
const HEADLINE_GAP: f64 = 12.0;
const CENTER_TOP: Alignment = Alignment { x: 0.0, y: -1.0 };

/// What a piece may act on; the splash passes nothing and the pieces only paint.
#[derive(Default)]
pub struct Wiring<'a> {
    pub live: Option<&'a Live>,
    pub nav: Option<&'a Nav>,
    pub overlays: Option<&'a NavigatorController<AppState>>,
}

/// The Connect arrangement follows the workbench preference on a Tablet window.
pub fn workbench_connect_on(tablet: bool) -> bool {
    tablet && use_context::<SharedPreferencesRepository>().is_some() && workbench_prefs().enabled
}

/// The amber run of the headline; it names no device, since none can be told apart.
pub const HEADLINE_RUN: &str = "on this device.";

pub fn workbench_screen<S: 'static, Q: View<S>>(
    theme: &Theme,
    wiring: &Wiring,
    saved: &[SavedServer],
    mode: ConnectMode,
    full: bool,
    qr: Q,
) -> impl View<S> + use<S, Q> {
    let pieces = workbench_pieces(theme, wiring, saved, mode, qr);
    Stack(vec![
        any(page_backdrop::<S>()),
        workbench_layout(theme, full, pieces),
    ])
}

pub const PIECE_COUNT: usize = 5;

/// Strip, headline, saved servers, getting started, connect card: the splash's stagger order.
pub fn workbench_pieces<S: 'static, Q: View<S>>(
    theme: &Theme,
    wiring: &Wiring,
    saved: &[SavedServer],
    mode: ConnectMode,
    qr: Q,
) -> Vec<AnyView<S>> // erasure: keep accumulator into Vec<AnyView>
{
    let colors = Palette::from_theme(theme);
    vec![
        any(connect_strip(&colors, wiring, saved, mode)),
        any(headline_block(theme, &colors)),
        any(workbench_saved_card(theme, &colors, saved, wiring.live)),
        any(getting_started_row(theme, &colors, wiring.overlays)),
        any(connect_card(theme, &colors, wiring.live, mode, qr)),
    ]
}

/// Lays the pieces out as [`workbench_screen`] does; the left column folds above the card when collapsed.
pub fn workbench_layout<S: 'static>(
    theme: &Theme,
    full: bool,
    pieces: Vec<AnyView<S>>,
) -> AnyView<S> // erasure: keep stored view table/registry
{
    let colors = Palette::from_theme(theme);
    let Ok([strip, headline, saved, guide, card]) = <[AnyView<S>; PIECE_COUNT]>::try_from(pieces)
    else {
        unreachable!("`workbench_pieces` yields exactly `PIECE_COUNT` pieces");
    };
    let top = corner_top();
    let pair_width = if full { pair_width() } else { None };
    let body = if let Some(width) = pair_width {
        let left = gapped(vec![headline, saved, guide], spacing::XXL);
        let pair = SizedBox::<S>(Some(width), None).child(
            row()
                .flex(LEFT_WIDTH as u32, left)
                .child(h_gap::<S>(COLUMN_GAP))
                .flex(CARD_WIDTH as u32, card)
                .cross_axis(CrossAxisAlignment::Start),
        );
        any(Align(CENTER_TOP, pair))
    } else {
        any(clamp(gapped(
            vec![headline, saved, guide, card],
            spacing::XXL,
        )))
    };
    let body = scroll_view(Padding(
        EdgeInsets {
            left: SIDE_PAD,
            top: spacing::HERO + top,
            right: SIDE_PAD,
            bottom: spacing::HERO,
        },
        body,
    ));
    let edge = colored_box::<S>().size(HAIRLINE, 0.0).fill(colors.rule);
    any(safe_area(
        row()
            .child(strip)
            .child(edge)
            .flex(1, body)
            .cross_axis(CrossAxisAlignment::Stretch),
    ))
}

/// Width of the two-column pair: the design width when the body has room, shrunk in proportion
/// to what it has otherwise, `None` once the card column would fall under [`MIN_CARD_WIDTH`].
fn pair_width() -> Option<f64> {
    let design = LEFT_WIDTH + COLUMN_GAP + CARD_WIDTH;
    let Some(metrics) = use_context::<WindowMetrics>() else {
        return Some(design);
    };
    let pad = metrics.insets.padding();
    let body = metrics.size.width
        - f64::from(STRIP_WIDTH)
        - HAIRLINE
        - 2.0 * SIDE_PAD
        - pad.left
        - pad.right;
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

fn connect_strip<S: 'static>(
    colors: &Palette,
    wiring: &Wiring,
    saved: &[SavedServer],
    mode: ConnectMode,
) -> impl View<S> + use<S> {
    let faces = connect_strip_faces(saved);
    let now_ms = epoch_millis();
    let mut items: Vec<RailItem<S>> = faces
        .iter()
        .map(|face| strip_tile(face, 0, now_ms, colors))
        .collect();
    let add_index = items.len();
    items.push(rail_item(ADD_SERVER_LABEL).icon(icons::ADD));
    let live = wiring
        .live
        .map(|live| (Arc::clone(&live.controller), Rc::clone(&live.on_saved_tap)));
    let nav = wiring.nav.cloned();
    let on_select = move |_state: &mut S, index: usize| {
        let Some(face) = faces.get(index) else {
            if let Some((controller, _)) = &live
                && mode == ConnectMode::Home
            {
                controller.set_url(String::new());
                controller.clear_token();
            }
            return;
        };
        if face.kind == FaceKind::Live
            && mode == ConnectMode::Add
            && let Some(nav) = &nav
        {
            nav.pop();
            return;
        }
        if let Some((controller, on_saved_tap)) = &live
            && !controller.biometrics_available()
            && let Some(row) = controller.saved_row_index(&face.endpoint)
        {
            on_saved_tap(row);
        }
    };
    let rail = glyph_rail(items)
        .selected(Some(add_index))
        .on_select(on_select)
        .trailing(settings_rail(wiring.nav));
    container(Padding(
        EdgeInsets {
            left: 0.0,
            top: corner_top(),
            right: 0.0,
            bottom: 0.0,
        },
        SizedBox::<S>(Some(f64::from(STRIP_WIDTH)), None).child(rail),
    ))
    .fill(colors.base)
}

/// The one mode Connect has: Settings, opening the app settings as the gear used to.
fn settings_rail<S: 'static>(nav: Option<&Nav>) -> impl View<S> + use<S> {
    let nav = nav.cloned();
    let height = ITEM_PITCH + 2.0 * RAIL_PAD;
    SizedBox::<S>(Some(f64::from(STRIP_WIDTH)), Some(height)).child(
        glyph_rail(vec![rail_item(SETTINGS_LABEL).icon(icons::SETTINGS)]).on_select(
            move |_state: &mut S, _index| {
                if let Some(nav) = &nav {
                    nav.push(APP_SETTINGS_ROUTE);
                }
            },
        ),
    )
}

fn headline_block<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> + use<S> {
    let style = &theme.type_scale.headline_small;
    let run = |copy: String, ink| {
        span(copy)
            .family(style.family.clone())
            .weight(style.weight)
            .size(style.size)
            .color(ink)
    };
    block_column::<S, _>((
        super::mark::connect_mark::<S>(theme, colors),
        v_gap::<S>(HEADLINE_GAP),
        rich_text([
            run(format!("{HEADLINE_LEAD} "), colors.fg),
            run(HEADLINE_RUN.to_string(), colors.amber),
        ]),
        v_gap::<S>(HEADLINE_GAP),
        text(BODY).style(inked(&theme.type_scale.body_small, colors.fg_muted)),
    ))
}

fn connect_card<S: 'static, Q: View<S>>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
    mode: ConnectMode,
    qr: Q,
) -> impl View<S> + use<S, Q> {
    let title = if mode == ConnectMode::Add {
        CARD_TITLE_ADD
    } else {
        CARD_TITLE
    };
    let title_row = centered_row::<S>(vec![
        flexible(
            1,
            text(title).style(inked(&theme.type_scale.title_medium, colors.fg)),
        ),
        inflexible(text(QR_HINT).style(inked(&theme.type_scale.label_small, colors.fg_muted))),
    ]);
    let hint = text(URL_HINT)
        .style(inked(&theme.type_scale.label_small, colors.fg_dim))
        .align(TextAlign::Start);
    let caption =
        text(BIOMETRIC_CAPTION).style(inked(&theme.type_scale.label_small, colors.fg_dim));
    let pieces: Vec<AnyView<S>> = vec![
        any(title_row),
        any(server_url_field(theme, colors, live)),
        any(hint),
        any(token_field(theme, colors, live)),
        any(remember_row(theme, colors, live)),
        any(caption),
        any(card_actions(theme, colors, live, qr)),
    ];
    container(Padding(EdgeInsets::all(CARD_PAD), gapped(pieces, CARD_GAP)))
        .fill(colors.surface)
        .radius(theme.shape.large)
        .border(colors.rule, HAIRLINE)
}

/// The QR button and `Connect →` side by side; a stashed pairing's pinned CTA rides above them.
fn card_actions<S: 'static, Q: View<S>>(
    theme: &Theme,
    colors: &Palette,
    live: Option<&Live>,
    qr: Q,
) -> impl View<S> + use<S, Q> {
    let busy = live.is_some_and(|live| live.controller.busy());
    let on_connect = live.map(|live| Rc::clone(&live.on_connect));
    let connect = SizedBox::<S>(None, Some(ACTION_HEIGHT)).child(
        button(CONNECT_LABEL, move |_state: &mut S| {
            if let Some(on_connect) = &on_connect {
                on_connect();
            }
        })
        .style(ButtonStyle::Primary)
        .label_alignment(Alignment::CENTER)
        .loading(busy),
    );
    let actions = centered_row::<S>(vec![
        flexible(1, SizedBox::<S>(None, Some(ACTION_HEIGHT)).child(qr)),
        inflexible(h_gap::<S>(spacing::MD)),
        flexible(1, connect),
    ]);
    let pinned = pairing_chrome(live).map(|pairing| {
        let on_connect_pinned = live.map(|live| Rc::clone(&live.on_connect_pinned));
        block_column::<S, _>((
            pairing_banner(theme, colors, pairing),
            v_gap::<S>(spacing::MD),
            SizedBox::<S>(None, Some(ACTION_HEIGHT)).child(
                button(pairing.connect_label(), move |_state: &mut S| {
                    if let Some(on_connect_pinned) = &on_connect_pinned {
                        on_connect_pinned();
                    }
                })
                .label_alignment(Alignment::CENTER)
                .loading(busy),
            ),
            v_gap::<S>(spacing::MD),
        ))
    });
    block_column::<S, _>((pinned, actions))
}
