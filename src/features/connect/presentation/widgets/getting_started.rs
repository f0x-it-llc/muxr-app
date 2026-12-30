//! The getting-started orientation: the form's footer buttons and the phone sheet they raise, and
//! the tablet row with its dialog.

use std::rc::Rc;

use frust::authoring::DashPattern;
use frust::authoring::text::{FontWeight, LineHeight};
use frust::{
    Align, Alignment, Axis, BorderStyle, ButtonStyle, CrossAxisAlignment, FlexView,
    MainAxisAlignment, PopResult, SizedBox, Theme, View, WrapAlignment, button, colored_box,
    column, flexible, inflexible, stack, text, wrap,
};
use frust_glyph::{glyph_dialog, show_glyph_dialog};

use super::cta::{PHONE_ACTION_HEIGHT, PHONE_ACTION_RADIUS, faced};
use super::keyring_dock::{mono, press_target};
use super::{Live, centered_row, h_gap};
use crate::AppState;
use crate::links::open_external;
use crate::ui::paint::{DASH_OFF, DASH_ON, HAIRLINE};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;

/// The tablet row's label and the phone sheet's title.
pub const INFO_LABEL: &str = "Getting started";
pub const FOOT_INFO_LABEL: &str = "New here? Getting started";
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
pub const SETUP_GUIDE_LABEL: &str = "Open the setup guide";
pub const DOCS_URL: &str = "https://muxr.app/docs.html";
pub const STEPS: [(&str, &str); 3] = [
    (
        "Install muxrd",
        "A small open-source server that runs on your own machine beside zellij, tmux, herdr or rex.",
    ),
    (
        "Show the pairing code",
        "Run muxrctl on that machine and open Pair.",
    ),
    (
        "Scan it here",
        "The address and a login token fill in by themselves.",
    ),
];

const LINK_HEIGHT: f64 = 44.0;
const LINK_TEXT: f32 = 13.0;

/// The form's foot: links to the orientation and the app settings. The splash passes no actions
/// and they only paint.
pub(super) fn footer<S: 'static>(live: Option<&Live>) -> impl View<S> + use<S> {
    let help = live.map(|live| Rc::clone(&live.on_getting_started));
    let settings = live.map(|live| Rc::clone(&live.on_app_settings));
    // Wraps: the two links do not share one row on the narrowest phones.
    wrap()
        .alignment(WrapAlignment::Center)
        .spacing(spacing::XS)
        .child(foot_link::<S>(FOOT_INFO_LABEL, help))
        .child(foot_link::<S>(APP_SETTINGS_LABEL, settings))
}

/// The add-server page's foot, which has a back button and so no way to the app settings.
pub(crate) fn getting_started_foot<S: 'static>(live: &Live) -> impl View<S> + use<S> {
    let help = Rc::clone(&live.on_getting_started);
    Align(
        Alignment::CENTER,
        foot_link::<S>(FOOT_INFO_LABEL, Some(help)),
    )
}

fn foot_link<S: 'static>(
    label: &'static str,
    press: Option<Rc<dyn Fn()>>,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let ink = Palette::from_theme(&theme).fg_muted;
    SizedBox::<S>(None, Some(LINK_HEIGHT)).child(
        button(label, move |_state: &mut S| {
            if let Some(press) = &press {
                press();
            }
        })
        .style(ButtonStyle::Ghost)
        .label_style(mono(&theme, LINK_TEXT, ink))
        .label_alignment(Alignment::CENTER),
    )
}

pub const GETTING_STARTED_HINT: &str = "pair a server in three steps";
pub const GETTING_STARTED_CUE: &str = "open guide \u{2192}";

const ROW_HEIGHT: f64 = 60.0;
const ROW_RADIUS: f64 = 12.0;
const CUE_MARK_TEXT: f32 = 13.0;
const SUB_TEXT: f32 = 11.0;
const CUE_TEXT: f32 = 12.0;

/// The tablet's inline entry to the orientation dialog, reachable on both width bands; the splash passes no overlays and the row only paints.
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

const SHEET_GAP: f64 = 18.0;
const SHEET_TITLE_TEXT: f32 = 18.0;
const STEP_MARK: f64 = 28.0;
const STEP_NUMBER_TEXT: f32 = 13.0;
const STEP_TITLE_TEXT: f32 = 14.0;
const STEP_TEXT: f32 = 12.5;
const STEP_LINE: f32 = 19.0;
const GUIDE_TEXT: f32 = 15.0;
const CLOSE_HEIGHT: f64 = 48.0;

/// The phone's orientation: three steps in a bottom sheet.
pub(crate) fn open_getting_started_sheet(overlays: &frust::NavigatorController<AppState>) {
    show_scroll_sheet(overlays, |sheet| sheet_body(sheet.clone()));
}

fn sheet_body(sheet: SheetHandle) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let bold = |size, ink| mono(&theme, size, ink).with_weight(FontWeight::BOLD);
    let title = text(INFO_LABEL).style(bold(SHEET_TITLE_TEXT, colors.fg));
    let [install, pair, scan] = STEPS;
    let guide_sheet = sheet.clone();
    let guide = faced(
        button(SETUP_GUIDE_LABEL, move |_state: &mut AppState| {
            open_external(DOCS_URL);
            guide_sheet.close();
        })
        .style(ButtonStyle::Primary)
        .label_alignment(Alignment::CENTER),
        Some((
            bold(GUIDE_TEXT, theme.scheme().on_primary),
            PHONE_ACTION_RADIUS,
        )),
    );
    let close = faced(
        button(CLOSE_LABEL, move |_state: &mut AppState| {
            sheet.close();
        })
        .style(ButtonStyle::Ghost)
        .label_alignment(Alignment::CENTER),
        Some((bold(STEP_TITLE_TEXT, colors.fg_muted), PHONE_ACTION_RADIUS)),
    );
    column()
        .children((
            title,
            step(&theme, &colors, "1", install),
            step(&theme, &colors, "2", pair),
            step(&theme, &colors, "3", scan),
            SizedBox::<AppState>(None, Some(PHONE_ACTION_HEIGHT)).child(guide),
            SizedBox::<AppState>(None, Some(CLOSE_HEIGHT)).child(close),
        ))
        .gap(SHEET_GAP)
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn step(
    theme: &Theme,
    colors: &Palette,
    number: &'static str,
    (title, line): (&'static str, &'static str),
) -> impl View<AppState> + use<> {
    let ring = colored_box::<AppState>()
        .size(STEP_MARK, STEP_MARK)
        .radius(STEP_MARK / 2.0)
        .border(colors.hairline_strong, HAIRLINE);
    let digit = text(number).style(mono(theme, STEP_NUMBER_TEXT, colors.fg));
    let mark = SizedBox::<AppState>(Some(STEP_MARK), Some(STEP_MARK))
        .child(stack().child(ring).child(Align(Alignment::CENTER, digit)));
    let title_style = mono(theme, STEP_TITLE_TEXT, colors.fg).with_weight(FontWeight::BOLD);
    let line_style =
        mono(theme, STEP_TEXT, colors.fg_muted).with_line_height(LineHeight::Absolute(STEP_LINE));
    let copy = column()
        .children((text(title).style(title_style), text(line).style(line_style)))
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Stretch);
    FlexView::new(Axis::Horizontal, vec![inflexible(mark), flexible(1, copy)])
        .gap(spacing::LG)
        .cross_axis(CrossAxisAlignment::Start)
}
