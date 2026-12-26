//! The getting-started orientation: the form's footer buttons, the tablet card, the workbench
//! row and the dialog they raise.

use std::rc::Rc;

use frust::authoring::DashPattern;
use frust::authoring::text::FontWeight;
use frust::{
    Align, Alignment, BorderStyle, ButtonStyle, MainAxisAlignment, PopResult, SizedBox, Theme,
    View, button, colored_box, column, flexible, inflexible, rich_text, span, stack, text,
};
use frust_glyph::{glyph_card, glyph_dialog, show_glyph_dialog};

use super::keyring_dock::{mono, press_target};
use super::{Live, block_column, centered_row, h_gap};
use crate::AppState;
use crate::links::open_external;
use crate::ui::paint::{DASH_OFF, DASH_ON, HAIRLINE};
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;

/// Also what `tests/connect.rs` addresses the button by.
pub const INFO_LABEL: &str = "Getting started";
pub const APP_SETTINGS_LABEL: &str = "App settings";
/// Also how the tests tell the pushed page apart from the button that raised it.
pub const GETTING_STARTED_TITLE: &str = "Getting started with Muxr";
pub const GETTING_STARTED_BODY: &str = concat!(
    "Muxr is the mobile client for muxrd, a small open-source server you run on ",
    "your own machine beside zellij, herdr, tmux or rex. Install muxrd there, pair this app ",
    "with it, and connect. The setup guide at muxr.app/docs.html walks through ",
    "every step.",
);
const CLOSE_LABEL: &str = "Close";
pub const OPEN_GUIDE_LABEL: &str = "Open guide";
pub const DOCS_URL: &str = "https://muxr.app/docs.html";

const LINK_HEIGHT: f64 = 44.0;

/// The form's foot: text buttons to the orientation dialog and the app settings. The splash
/// passes no actions and they only paint.
pub(super) fn footer<S: 'static>(live: Option<&Live>, with_help: bool) -> impl View<S> + use<S> {
    let link = |label: &'static str, press: Option<Rc<dyn Fn()>>| {
        Align(
            Alignment::CENTER,
            SizedBox::<S>(None, Some(LINK_HEIGHT)).child(
                button(label, move |_state: &mut S| {
                    if let Some(press) = &press {
                        press();
                    }
                })
                .style(ButtonStyle::Ghost)
                .label_alignment(Alignment::CENTER),
            ),
        )
    };
    let mut items = Vec::new();
    if with_help {
        let press = live.map(|live| Rc::clone(&live.on_getting_started));
        items.push(flexible(1, link(INFO_LABEL, press)));
    }
    let press = live.map(|live| Rc::clone(&live.on_app_settings));
    items.push(flexible(1, link(APP_SETTINGS_LABEL, press)));
    centered_row::<S>(items)
}

/// One wrapping rich text, so the backend names break at word boundaries inside the column.
pub(crate) fn tablet_headline<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> {
    let style = &theme.type_scale.headline_small;
    let run = |copy: &str, ink| {
        span(copy)
            .family(style.family.clone())
            .weight(style.weight)
            .size(style.size)
            .color(ink)
    };
    block_column::<S, _>((
        text("attach to a").style(inked(style, colors.fg)),
        rich_text([
            run("herdr", colors.amber),
            run(",", colors.fg),
            run(" tmux", colors.amber),
            run(",", colors.fg),
            run(" rex", colors.amber),
            run(" or", colors.fg),
            run(" zellij", colors.amber),
            run(" session", colors.fg),
        ]),
    ))
}

pub(crate) fn getting_started_card<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> {
    glyph_card::<S>()
        .desc(
            text(GETTING_STARTED_BODY).style(inked(&theme.type_scale.body_small, colors.fg_muted)),
        )
        .footer(Align(
            Alignment::TOP_LEFT,
            button(OPEN_GUIDE_LABEL, |_state: &mut S| open_external(DOCS_URL))
                .style(ButtonStyle::Secondary)
                .small(),
        ))
}

pub const GETTING_STARTED_HINT: &str = "pair a server in three steps";
pub const GETTING_STARTED_CUE: &str = "open guide \u{2192}";

const ROW_HEIGHT: f64 = 60.0;
const ROW_RADIUS: f64 = 12.0;
const CUE_MARK_TEXT: f32 = 13.0;
const SUB_TEXT: f32 = 11.0;
const CUE_TEXT: f32 = 12.0;

/// The workbench's inline entry to the orientation dialog, reachable on both width bands; the splash passes no overlays and the row only paints.
pub(crate) fn getting_started_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    overlays: Option<&frust::NavigatorController<AppState>>,
) -> impl View<S> + use<S> {
    let on_press = overlays.cloned().map(|overlays| {
        Rc::new(move |_state: &mut S| open_getting_started(&overlays)) as Rc<dyn Fn(&mut S)>
    });
    let outline = colored_box::<S>()
        .size(f64::INFINITY, ROW_HEIGHT)
        .radius(ROW_RADIUS)
        .border(colors.hairline_strong, HAIRLINE)
        .border_style(BorderStyle::Dashed(DashPattern::new(DASH_ON, DASH_OFF)));
    let background = press_target(
        outline,
        INFO_LABEL.to_string(),
        ROW_RADIUS,
        colors.fg_muted,
        on_press,
    );
    let mark = mono(theme, CUE_MARK_TEXT, colors.amber).with_weight(FontWeight::BOLD);
    let title = mono(theme, CUE_MARK_TEXT, colors.fg).with_weight(FontWeight::BOLD);
    let copy = column()
        .children((
            text(INFO_LABEL).style(title),
            text(GETTING_STARTED_HINT).style(mono(theme, SUB_TEXT, colors.fg_muted)),
        ))
        .gap(spacing::MICRO)
        .main_axis(MainAxisAlignment::Center);
    let content = centered_row::<S>(vec![
        inflexible(h_gap::<S>(spacing::LG)),
        inflexible(text("?").style(mark)),
        inflexible(h_gap::<S>(spacing::BASE)),
        flexible(1, copy),
        inflexible(text(GETTING_STARTED_CUE).style(mono(theme, CUE_TEXT, colors.fg_muted))),
        inflexible(h_gap::<S>(spacing::LG)),
    ]);
    stack()
        .child(background)
        .child(SizedBox::<S>(None, Some(ROW_HEIGHT)).child(content))
}

pub fn open_getting_started(overlays: &frust::NavigatorController<AppState>) {
    let page_nav = overlays.clone();
    show_glyph_dialog(
        overlays,
        move || {
            let close_nav = page_nav.clone();
            let guide_nav = page_nav.clone();
            glyph_dialog()
                .title(GETTING_STARTED_TITLE)
                .body(GETTING_STARTED_BODY)
                .action(
                    button(CLOSE_LABEL, move |_state: &mut AppState| {
                        close_nav.pop();
                    })
                    .style(ButtonStyle::Ghost)
                    .small(),
                )
                .action(
                    button(OPEN_GUIDE_LABEL, move |_state: &mut AppState| {
                        open_external(DOCS_URL);
                        guide_nav.pop();
                    })
                    .style(ButtonStyle::Primary)
                    .small(),
                )
        },
        |_state: &mut AppState, _result: PopResult| {},
    );
}
