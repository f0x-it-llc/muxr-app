//! The workbench's settings arrangement: a 240 px section list beside the selected section's
//! detail, on Glyph's two-pane scaffold. The selected section is the route, so a tap navigates.

use std::rc::Rc;

use frust::{
    Align, Alignment, AnyView, ButtonStyle, EdgeInsets, Padding, SizedBox, View, any, button,
    divider, flexible, inflexible, text,
};
use frust_glyph::{glyph_two_pane, pane_section};

use crate::responsive::FULL_BAND_MIN_WIDTH_PX;
use crate::routes::{
    APP_SETTINGS_ROUTE, Nav, SETTINGS_ROUTE, TOKENS_ROUTE, settings_section_location,
};
use crate::ui::palette::{Palette, active_theme, inked};

use super::rows::{
    HAIRLINE, ROW_GAP, ROW_LINE_GAP, ROW_PAD_X, centered_row, page_tone, stretch_column,
};

/// The detail header, which is the stage's top bar while a settings route shows.
pub const HEADER_HEIGHT: f64 = 56.0;
/// The scaffold's own back row, above the header in the one-pane detail.
pub const BACK_ROW_HEIGHT: f64 = 44.0;
const LIST_WIDTH: f64 = 240.0;
const LIST_TITLE: &str = "settings";
/// The list header's leading button while the workbench rail's navigator is not out.
pub const SHOW_NAVIGATOR: &str = "Show navigator";
const APP_GROUP: &str = "app";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Section {
    Terminal,
    Behaviour,
    Pro,
    SavedServers,
    About,
    Connection,
    Tokens,
    Lock,
}

impl Section {
    const APP: [Section; 5] = [
        Section::Terminal,
        Section::Behaviour,
        Section::Pro,
        Section::SavedServers,
        Section::About,
    ];
    const SERVER: [Section; 3] = [Section::Connection, Section::Tokens, Section::Lock];

    pub(in super::super) fn title(self) -> &'static str {
        match self {
            Section::Terminal => "terminal & appearance",
            Section::Behaviour => "behaviour",
            Section::Pro => "muxr pro",
            Section::SavedServers => "saved servers",
            Section::About => "about",
            Section::Connection => "connection",
            Section::Tokens => "auth tokens",
            Section::Lock => "lock & disconnect",
        }
    }

    pub(in super::super) fn subtitle(self) -> &'static str {
        match self {
            Section::Terminal => "changes apply to the app and the attached terminal at once",
            Section::Behaviour => "how often the layout refreshes, and bell alerts",
            Section::Pro => "your plan and purchases on this device",
            Section::SavedServers => "servers kept on this device",
            Section::About => "version, getting started and licences",
            Section::Connection => "the connected server and how this device reaches it",
            Section::Tokens => "who can connect to this server",
            Section::Lock => "forget this server or lock the keyring and leave",
        }
    }

    pub(in super::super) fn location(self) -> String {
        let section = |route, key| settings_section_location(route, key);
        match self {
            Section::Terminal => section(APP_SETTINGS_ROUTE, "terminal"),
            Section::Behaviour => section(APP_SETTINGS_ROUTE, "behaviour"),
            Section::Pro => section(APP_SETTINGS_ROUTE, "pro"),
            Section::SavedServers => section(APP_SETTINGS_ROUTE, "servers"),
            Section::About => section(APP_SETTINGS_ROUTE, "about"),
            Section::Connection => section(SETTINGS_ROUTE, "connection"),
            Section::Tokens => TOKENS_ROUTE.to_string(),
            Section::Lock => section(SETTINGS_ROUTE, "lock"),
        }
    }

    /// The section `/settings/app` shows for its `section` key, and whether the key named it. A
    /// bare route opens the first section, which a one-pane window answers with the list.
    pub(in super::super) fn of_app(key: Option<&str>) -> (Section, bool) {
        match key {
            Some("terminal") => (Section::Terminal, true),
            Some("behaviour") => (Section::Behaviour, true),
            Some("pro") => (Section::Pro, true),
            Some("servers") => (Section::SavedServers, true),
            Some("about") => (Section::About, true),
            _ => (Section::Terminal, false),
        }
    }

    /// The same for `/settings`.
    pub(in super::super) fn of_server(key: Option<&str>) -> (Section, bool) {
        match key {
            Some("connection") => (Section::Connection, true),
            Some("lock") => (Section::Lock, true),
            _ => (Section::Connection, false),
        }
    }
}

/// What the arrangement draws around one section's detail.
pub(in super::super) struct Pane<'a> {
    /// The connected server's label; `None` leaves the server group out.
    pub server_label: Option<&'a str>,
    pub selected: Section,
    /// Whether a one-pane window shows the detail rather than the list.
    pub detail_open: bool,
    pub full: bool,
    /// Asks the workbench for its navigator; `Some` while the rail has it tucked away.
    pub navigator: Option<Rc<dyn Fn()>>,
}

pub(in super::super) fn two_pane<S: 'static>(
    pane: &Pane<'_>,
    nav: &Nav,
    header: AnyView<S>,
    detail: AnyView<S>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let mut sections: Vec<(Section, String)> = Section::APP
        .iter()
        .map(|section| (*section, APP_GROUP.to_string()))
        .collect();
    if let Some(label) = pane.server_label {
        let group = format!("server \u{b7} {label}");
        sections.extend(
            Section::SERVER
                .iter()
                .map(|section| (*section, group.clone())),
        );
    }
    let selected = sections
        .iter()
        .position(|(section, _)| *section == pane.selected);
    let shown = if pane.full || pane.detail_open {
        selected
    } else {
        None
    };
    let entries = sections
        .iter()
        .map(|(section, group)| pane_section(section.title()).group(group.clone()))
        .collect();
    let order: Vec<Section> = sections.iter().map(|(section, _)| *section).collect();

    let (full, current) = (pane.full, pane.selected);
    let (pusher, popper) = (nav.clone(), nav.clone());
    page_tone(
        glyph_two_pane(entries, detail)
            .selected(shown)
            .on_select(move |_state: &mut S, index: usize| {
                let Some(section) = order.get(index).copied() else {
                    return;
                };
                if full {
                    if section != current {
                        pusher.switch_leaf(&section.location());
                    }
                } else {
                    pusher.push(&section.location());
                }
            })
            .on_back(move |_state: &mut S| popper.pop())
            .list_width(LIST_WIDTH)
            .breakpoint(FULL_BAND_MIN_WIDTH_PX)
            .list_header(list_header::<S>(pane.navigator.clone(), colors))
            .detail_header(header),
        colors,
    )
}

/// `settings`, led by `Show navigator` while the rail has the navigator tucked away.
fn list_header<S: 'static>(navigator: Option<Rc<dyn Fn()>>, colors: &Palette) -> AnyView<S> {
    let leading = navigator.map(|reveal| {
        any(button(SHOW_NAVIGATOR, move |_: &mut S| reveal())
            .style(ButtonStyle::Secondary)
            .small())
    });
    header_bar(leading, LIST_TITLE, None, None, colors)
}

/// A fixed-height row with a hairline under it; the detail's carries the section's subtitle and
/// a trailing action.
pub(in super::super) fn header_row<S: 'static>(
    title: &str,
    subtitle: Option<&str>,
    trailing: Option<AnyView<S>>,
    colors: &Palette,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    header_bar(None, title, subtitle, trailing, colors)
}

fn header_bar<S: 'static>(
    leading: Option<AnyView<S>>,
    title: &str,
    subtitle: Option<&str>,
    trailing: Option<AnyView<S>>,
    colors: &Palette,
) -> AnyView<S> {
    let theme = active_theme();
    let mut lines = vec![frust::any(
        text(title.to_string()).style(inked(&theme.type_scale.label_large, colors.fg)),
    )];
    if let Some(subtitle) = subtitle {
        lines.push(frust::any(
            text(subtitle.to_string()).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        ));
    }
    let mut cells: Vec<_> = leading.map(inflexible).into_iter().collect();
    cells.push(flexible(1, stretch_column(lines).gap(ROW_LINE_GAP)));
    cells.extend(trailing.map(inflexible));
    frust::any(stretch_column((
        SizedBox::<S>(None, Some(HEADER_HEIGHT - HAIRLINE)).child(Align(
            Alignment::CENTER,
            Padding(
                EdgeInsets::symmetric(ROW_PAD_X, 0.0),
                centered_row(cells).gap(ROW_GAP),
            ),
        )),
        divider(colors.rule),
    )))
}
