//! The workbench's settings arrangement: a 240 px section list beside the selected section's
//! detail, composed from the app's own list row. The selected section is the route, so a tap
//! navigates.

use std::rc::Rc;

use frust::{
    Align, Alignment, AnyView, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, any,
    column, row, scroll_view, shortcuts, stack, text,
};
use frust_glyph::section_header;

use crate::routes::{
    APP_SETTINGS_ROUTE, Nav, SETTINGS_ROUTE, TOKENS_ROUTE, settings_section_location,
};
use crate::ui::list_row::list_row;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::rows::{DETAIL_HEADER_TOP, HAIRLINE, ROW_GAP, ROW_PAD_X, page_tone, rounded_fill};

const HEADER_HEIGHT: f64 = 56.0;
/// The scaffold's own back row, above the header in the one-pane detail.
const BACK_ROW_HEIGHT: f64 = 44.0;
const LIST_WIDTH: f64 = 240.0;
const LIST_PAD_X: f64 = spacing::MD;
const LIST_PAD_Y: f64 = spacing::MD;
const LIST_ROW_GAP: f64 = 2.0;
const LIST_ROW_HEIGHT: f64 = 38.0;
const LIST_ROW_TITLE_SIZE: f32 = 12.5;
const BACK_LABEL: &str = "\u{2039} Back";
const TITLE_SIZE: f32 = 20.0;
const SUBTITLE_SIZE: f32 = 11.5;
const FOOT_BUTTON_HEIGHT: f64 = 40.0;
const APP_GROUP: &str = "app";
/// `/settings`' sub page under the connection section.
pub(in crate::features::settings) const MULTIPLEXERS_KEY: &str = "multiplexers";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::features::settings) enum Section {
    Terminal,
    Appearance,
    Spacing,
    Behaviour,
    Pro,
    SavedServers,
    About,
    Connection,
    Tokens,
    Lock,
}

impl Section {
    /// Every section, in the order the lists show them.
    pub(in crate::features::settings) const ALL: [Section; 10] = [
        Section::Terminal,
        Section::Appearance,
        Section::Spacing,
        Section::Behaviour,
        Section::Pro,
        Section::SavedServers,
        Section::About,
        Section::Connection,
        Section::Tokens,
        Section::Lock,
    ];
    const APP: [Section; 7] = [
        Section::Terminal,
        Section::Appearance,
        Section::Spacing,
        Section::Behaviour,
        Section::Pro,
        Section::SavedServers,
        Section::About,
    ];
    const SERVER: [Section; 3] = [Section::Connection, Section::Tokens, Section::Lock];

    pub(in crate::features::settings) fn title(self) -> &'static str {
        match self {
            Section::Terminal => "terminal",
            Section::Appearance => "appearance",
            Section::Spacing => "size and spacing",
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
            Section::Terminal => "font and cursor in the attached terminal",
            Section::Appearance => "the app's theme, dark or light",
            Section::Spacing => "space between and inside panes",
            Section::Behaviour => "how often the layout refreshes, and bell alerts",
            Section::Pro => "your plan and purchases on this device",
            Section::SavedServers => "servers kept on this device",
            Section::About => "version, getting started and licences",
            Section::Connection => "the connected server and how this device reaches it",
            Section::Tokens => "who can connect to this server",
            Section::Lock => "forget this server or lock the keyring and leave",
        }
    }

    pub(in crate::features::settings) fn location(self) -> String {
        let section = |route, key| settings_section_location(route, key);
        match self {
            Section::Terminal => section(APP_SETTINGS_ROUTE, "terminal"),
            Section::Appearance => section(APP_SETTINGS_ROUTE, "appearance"),
            Section::Spacing => section(APP_SETTINGS_ROUTE, "spacing"),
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
            Some("appearance") => (Section::Appearance, true),
            Some("spacing") => (Section::Spacing, true),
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
            Some("connection") | Some(MULTIPLEXERS_KEY) => (Section::Connection, true),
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
}

pub(in super::super) fn two_pane<S: 'static>(
    pane: &Pane<'_>,
    nav: &Nav,
    header: AnyView<S>,
    detail: AnyView<S>,
    foot: Option<AnyView<S>>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    // A Full window pins the lock action at the list's foot, so the entry leaves the list.
    let footed = pane.full && foot.is_some();
    let mut sections: Vec<(Section, String)> = Section::APP
        .iter()
        .map(|section| (*section, APP_GROUP.to_string()))
        .collect();
    if let Some(label) = pane.server_label {
        let group = format!("server \u{b7} {label}");
        sections.extend(
            Section::SERVER
                .iter()
                .filter(|section| !(footed && **section == Section::Lock))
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
    let order: Vec<Section> = sections.iter().map(|(section, _)| *section).collect();
    let count = order.len();

    let (full, current) = (pane.full, pane.selected);
    let (pusher, popper) = (nav.clone(), nav.clone());
    let on_select: Rc<dyn Fn(usize)> = Rc::new(move |index: usize| {
        let Some(section) = order.get(index).copied() else {
            return;
        };
        if full {
            if section != current {
                pusher.switch_section(&section.location());
            }
        } else {
            pusher.push(&section.location());
        }
    });
    let list = section_list::<S>(&sections, shown, &on_select);
    let list_shown = pane.full || !pane.detail_open;
    let body = if pane.full {
        any(row::<S>()
            .cross_axis(CrossAxisAlignment::Stretch)
            .child(SizedBox::<S>(Some(LIST_WIDTH), None).child(list))
            .child(rounded_fill(
                SizedBox::<S>(Some(HAIRLINE), None),
                colors.hairline,
                0.0,
            ))
            .flex(
                1,
                column::<S>()
                    .cross_axis(CrossAxisAlignment::Stretch)
                    .child(header)
                    .flex(1, detail),
            ))
    } else if pane.detail_open {
        any(column::<S>()
            .cross_axis(CrossAxisAlignment::Stretch)
            .child(back_row::<S>(move || popper.pop(), colors))
            .child(header)
            .flex(1, detail))
    } else {
        list
    };
    let foot = foot.filter(|_| footed).map(list_foot);
    let page = page_tone(stack().child(body).children(foot), colors);
    let mut keys = shortcuts(page);
    if list_shown && count > 0 {
        let last = count - 1;
        let moves = [
            ("Up", shown.map_or(last, |at| at.saturating_sub(1))),
            ("Down", shown.map_or(0, |at| (at + 1).min(last))),
            ("Home", 0),
            ("End", last),
        ];
        for (chord, target) in moves {
            let select = Rc::clone(&on_select);
            keys = keys.on(chord, "settings section", move |_: &mut S| {
                if shown != Some(target) {
                    select(target);
                }
            });
        }
    } else if !list_shown {
        let back = nav.clone();
        keys = keys.on("Escape", "back to the settings list", move |_: &mut S| {
            back.pop()
        });
    }
    keys
}

/// The grouped section list: a caption per group and one row per section, the selected one
/// filled.
fn section_list<S: 'static>(
    sections: &[(Section, String)],
    selected: Option<usize>,
    on_select: &Rc<dyn Fn(usize)>,
) -> AnyView<S> {
    let mut list = column::<S>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .gap(LIST_ROW_GAP);
    let mut group: Option<&str> = None;
    for (index, (section, caption)) in sections.iter().enumerate() {
        if group != Some(caption.as_str()) {
            group = Some(caption.as_str());
            list = list.child(section_header::<S>(caption.as_str()));
        }
        let select = Rc::clone(on_select);
        list = list.child(
            list_row::<S>(section.title())
                .selected(selected == Some(index))
                .height(LIST_ROW_HEIGHT)
                .title_size(LIST_ROW_TITLE_SIZE)
                .on_press(move |_: &mut S| select(index)),
        );
    }
    any(scroll_view(Padding(
        EdgeInsets::symmetric(LIST_PAD_X, LIST_PAD_Y),
        list,
    )))
}

/// A detail's back row, above the header.
pub(in super::super) fn back_row<S: 'static>(
    back: impl Fn() + 'static,
    colors: &Palette,
) -> AnyView<S> {
    any(SizedBox::<S>(None, Some(BACK_ROW_HEIGHT)).child(Padding(
        EdgeInsets::symmetric(spacing::XS, 0.0),
        list_row::<S>(BACK_LABEL)
            .height(BACK_ROW_HEIGHT)
            .title_ink(colors.amber)
            .on_press(move |_: &mut S| back()),
    )))
}

/// The detail header: the title and its subtitle on one baseline, inside the detail inset.
pub(in super::super) fn header_row<S: 'static>(
    title: &str,
    subtitle: &str,
    pad_x: f64,
    colors: &Palette,
) -> AnyView<S> // erasure: keep accumulator into Vec<AnyView>
{
    let theme = active_theme();
    let line = row::<S>()
        .cross_axis(CrossAxisAlignment::Baseline)
        .gap(ROW_GAP)
        .child(text(title.to_string()).style(
            inked(&theme.type_scale.title_large_emphasized, colors.fg).with_size(TITLE_SIZE),
        ))
        .flex(
            1,
            text(subtitle.to_string())
                .style(inked(&theme.type_scale.body_small, colors.fg_dim).with_size(SUBTITLE_SIZE)),
        );
    any(SizedBox::<S>(None, Some(HEADER_HEIGHT)).child(Align(
        Alignment::new(-1.0, -1.0),
        Padding(
            EdgeInsets {
                left: pad_x,
                top: DETAIL_HEADER_TOP,
                right: pad_x,
                bottom: 0.0,
            },
            line,
        ),
    )))
}

/// The lock action pinned at the list's foot, over the scaffold's list column.
pub(in super::super) fn list_foot<S: 'static>(action: AnyView<S>) -> AnyView<S> {
    any(Align(
        Alignment::new(-1.0, 1.0),
        SizedBox::<S>(Some(LIST_WIDTH), None).child(Padding(
            EdgeInsets::all(ROW_PAD_X),
            SizedBox::<S>(None, Some(FOOT_BUTTON_HEIGHT)).child(action),
        )),
    ))
}
