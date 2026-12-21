//! The workbench's settings arrangement: a 240 px section list beside the selected section's
//! detail, composed from the app's own list row. The selected section is the route, so a tap
//! navigates.

use std::rc::Rc;

use frust::{
    Align, Alignment, AnyView, ButtonStyle, CrossAxisAlignment, EdgeInsets, Padding, SizedBox,
    View, any, button, column, flexible, inflexible, row, scroll_view, stack, text,
};
use frust_glyph::section_header;

use crate::routes::{
    APP_SETTINGS_ROUTE, Nav, SETTINGS_ROUTE, TOKENS_ROUTE, settings_section_location,
};
use crate::ui::list_row::{SelectedTone, list_row};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::rows::{
    DETAIL_HEADER_TOP, HAIRLINE, ROW_GAP, ROW_PAD_X, centered_row, page_tone, rounded_fill,
};

/// The detail header, which is the stage's top bar while a settings route shows.
pub const HEADER_HEIGHT: f64 = 56.0;
/// The scaffold's own back row, above the header in the one-pane detail.
pub const BACK_ROW_HEIGHT: f64 = 44.0;
const LIST_WIDTH: f64 = 240.0;
const LIST_TITLE_SIZE: f32 = 15.0;
const LIST_PAD_X: f64 = spacing::MD;
const LIST_PAD_Y: f64 = spacing::MD;
const LIST_ROW_GAP: f64 = 2.0;
const LIST_ROW_HEIGHT: f64 = 38.0;
const LIST_ROW_TITLE_SIZE: f32 = 12.5;
const BACK_LABEL: &str = "\u{2039} Back";
const TITLE_SIZE: f32 = 20.0;
const SUBTITLE_SIZE: f32 = 11.5;
const FOOT_BUTTON_HEIGHT: f64 = 40.0;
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

    let (full, current) = (pane.full, pane.selected);
    let (pusher, popper) = (nav.clone(), nav.clone());
    let on_select: Rc<dyn Fn(usize)> = Rc::new(move |index: usize| {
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
    });
    let list = section_list::<S>(&sections, shown, &on_select);
    let list_column = column::<S>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .child(list_header::<S>(pane.navigator.clone(), colors))
        .flex(1, list);
    let body = if pane.full {
        any(row::<S>()
            .cross_axis(CrossAxisAlignment::Stretch)
            .child(SizedBox::<S>(Some(LIST_WIDTH), None).child(list_column))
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
        any(list_column)
    };
    let foot = foot.filter(|_| footed).map(list_foot);
    page_tone(stack().child(body).children(foot), colors)
}

/// The grouped section list: a caption per group and one row per section, the selected one
/// washed in the accent.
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
                .tone(SelectedTone::Accent)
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

/// The one-pane detail's back row, above the header.
fn back_row<S: 'static>(back: impl Fn() + 'static, colors: &Palette) -> AnyView<S> {
    any(SizedBox::<S>(None, Some(BACK_ROW_HEIGHT)).child(Padding(
        EdgeInsets::symmetric(spacing::XS, 0.0),
        list_row::<S>(BACK_LABEL)
            .height(BACK_ROW_HEIGHT)
            .title_ink(colors.amber)
            .on_press(move |_: &mut S| back()),
    )))
}

/// `settings`, led by `Show navigator` while the rail has the navigator tucked away.
fn list_header<S: 'static>(navigator: Option<Rc<dyn Fn()>>, colors: &Palette) -> AnyView<S> {
    let theme = active_theme();
    let leading = navigator.map(|reveal| {
        any(button(SHOW_NAVIGATOR, move |_: &mut S| reveal())
            .style(ButtonStyle::Secondary)
            .small())
    });
    let mut cells: Vec<_> = leading.map(inflexible).into_iter().collect();
    cells.push(flexible(
        1,
        text(LIST_TITLE).style(
            inked(&theme.type_scale.title_large_emphasized, colors.fg).with_size(LIST_TITLE_SIZE),
        ),
    ));
    any(SizedBox::<S>(None, Some(HEADER_HEIGHT)).child(Align(
        Alignment::new(-1.0, 0.0),
        Padding(
            EdgeInsets::symmetric(ROW_PAD_X, 0.0),
            centered_row(cells).gap(ROW_GAP),
        ),
    )))
}

/// The detail header: the title and its subtitle on one baseline, inside the detail inset. It is
/// [`HEADER_HEIGHT`] tall, which the workbench reserves for its cards.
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
