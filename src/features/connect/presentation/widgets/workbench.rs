//! Connect under the tablet workbench: a connect-mode strip, the saved servers and orientation
//! on the left, the connect card on the right. Pieces are generic over the state so the splash
//! assembles the same arrangement; `Wiring` is empty there and every piece only paints.

use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::text::{FontWeight, LineHeight};
use frust::{
    Align, Alignment, AnyView, CrossAxisAlignment, EdgeInsets, NavigatorController, Padding,
    SizedBox, Stack, Theme, View, WindowMetrics, any, colored_box, container, icons, inflexible,
    row, safe_area, scroll_view, text, use_context,
};
use frust_glyph::{RailItem, glyph_rail, rail_item};

use super::super::controller::ConnectMode;
use super::badge::SUBTITLE;
use super::cta::connect_block;
use super::getting_started::getting_started_row;
use super::keyring_dock::mono;
use super::layout::{clamp, gapped};
use super::mark::workbench_mark;
use super::qr_affordance::qr_block;
use super::saved::workbench_saved_card;
use super::trust::certificate_row;
use super::workbench_form::{remember_check, token_group, url_group};
use super::{Live, block_column, centered_row, h_gap, v_gap};
use crate::AppState;
use crate::features::connect::domain::entities::{SavedServer, epoch_millis};
use crate::features::servers::di::{STRIP_WIDTH, connect_strip_faces, strip_tile};
use crate::features::servers::domain::entities::FaceKind;
use crate::features::settings::di::{SharedPreferencesRepository, workbench_prefs};
use crate::routes::{APP_SETTINGS_ROUTE, Nav};
use crate::ui::backdrop::page_backdrop;
use crate::ui::dot_grid::dot_grid;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;

pub const ADD_SERVER_LABEL: &str = "Add server";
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
pub const CONNECT_LABEL: &str = "Connect \u{2192}";

const LEFT_WIDTH: f64 = 420.0;
const CARD_WIDTH: f64 = 470.0;
const COLUMN_GAP: f64 = 40.0;
const MIN_CARD_WIDTH: f64 = 340.0;
const CARD_PAD: f64 = 22.0;
const CARD_GAP: f64 = 16.0;
const CARD_RADIUS: f64 = 16.0;
const MARK_CELL: f64 = 16.0;
const MARK_GAP: f64 = 5.0;
const MARK_RADIUS: f64 = 3.0;
const STRIP_MARK: f64 = 20.0;
const STRIP_MARK_GAP: f64 = 3.0;
const STRIP_MARK_RADIUS: f64 = 2.0;
const STRIP_MARK_SLOT: f64 = 40.0;
const HEADLINE_TEXT: f32 = 28.0;
const HEADLINE_LINE: f32 = 36.0;
const BODY_TEXT: f32 = 12.5;
const BODY_LINE: f32 = 20.0;
const TITLE_TEXT: f32 = 16.0;
const HINT_TEXT: f32 = 12.0;
const ACTION_HEIGHT: f64 = 48.0;
const DOT_ALPHA: f32 = 0.06;
const SIDE_PAD: f64 = 48.0;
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

pub fn workbench_screen<S: 'static>(
    theme: &Theme,
    wiring: &Wiring,
    saved: &[SavedServer],
    mode: ConnectMode,
    full: bool,
) -> impl View<S> + use<S> {
    let pieces = workbench_pieces(theme, wiring, saved, mode);
    Stack(vec![
        any(page_backdrop::<S>()),
        workbench_layout(theme, full, pieces),
    ])
}

pub const PIECE_COUNT: usize = 5;

/// Strip, headline, saved servers, getting started, connect card: the splash's stagger order.
pub fn workbench_pieces<S: 'static>(
    theme: &Theme,
    wiring: &Wiring,
    saved: &[SavedServer],
    mode: ConnectMode,
) -> Vec<AnyView<S>> // erasure: keep accumulator into Vec<AnyView>
{
    let colors = Palette::from_theme(theme);
    vec![
        any(connect_strip(&colors, wiring, saved, mode)),
        any(headline_block(theme, &colors)),
        any(workbench_saved_card(theme, &colors, saved, wiring.live)),
        any(getting_started_row(theme, &colors, wiring.overlays)),
        any(connect_card(theme, &colors, wiring.live, mode)),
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
                .cross_axis(CrossAxisAlignment::Center),
        );
        any(Align(CENTER_TOP, pair))
    } else {
        any(clamp(gapped(
            vec![headline, saved, guide, card],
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
    let edge = colored_box::<S>().size(HAIRLINE, 0.0).fill(colors.rule);
    // The well and the strip run under the home indicator; the strip keeps its items above it.
    any(safe_area(
        row()
            .child(strip)
            .child(edge)
            .flex(1, stage)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
    .bottom(false))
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

/// Height the home indicator claims at the bottom; zero elsewhere.
fn bottom_inset() -> f64 {
    use_context::<WindowMetrics>().map_or(0.0, |metrics| metrics.insets.padding().bottom)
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
        .leading(strip_mark(colors))
        .trailing(settings_rail(wiring.nav));
    container(Padding(
        EdgeInsets {
            left: 0.0,
            top: corner_top(),
            right: 0.0,
            bottom: bottom_inset(),
        },
        SizedBox::<S>(Some(f64::from(STRIP_WIDTH)), None).child(rail),
    ))
    .fill(colors.base)
}

fn strip_mark<S: 'static>(colors: &Palette) -> impl View<S> + use<S> {
    SizedBox::<S>(Some(f64::from(STRIP_WIDTH)), Some(STRIP_MARK_SLOT)).child(Align(
        Alignment::CENTER,
        SizedBox::<S>(Some(STRIP_MARK), Some(STRIP_MARK)).child(workbench_mark::<S>(
            colors,
            (STRIP_MARK - STRIP_MARK_GAP) / 2.0,
            STRIP_MARK_GAP,
            STRIP_MARK_RADIUS,
        )),
    ))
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
    let title = |ink| {
        mono(theme, HEADLINE_TEXT, ink)
            .with_weight(FontWeight::BOLD)
            .with_line_height(LineHeight::Absolute(HEADLINE_LINE))
    };
    let body =
        mono(theme, BODY_TEXT, colors.fg_muted).with_line_height(LineHeight::Absolute(BODY_LINE));
    let mark = centered_row::<S>(vec![inflexible(workbench_mark::<S>(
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
