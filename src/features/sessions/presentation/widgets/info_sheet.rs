//! The session info sheet: what a session is (counts, tabs and a pane map) over its actions. It re-reads
//! the session by id on every build, so it follows the poll and closes once the session is gone.
//! Every action closes through [`SheetHandle::close_then`]: what it opens lands after the exit.

use frust::GetUntracked;
use frust::authoring::text::{FontWeight, TextOverflow, TextStyle};
use frust::authoring::{Color, DashPattern};
use frust::icons::CHEVRON_RIGHT;
use frust::{
    Align, Alignment, BorderStyle, ButtonStyle, Component, CrossAxisAlignment, EdgeInsets, Either,
    GestureDetector, Padding, SizedBox, TextAlign, View, WindowMetrics, button, colored_box,
    column, component, container, divider, icon, row, semantics, text, use_context, wrap,
};
use frust_glyph::{BadgeVariant, avatar, badge};

use crate::agents::{AgentStatus, AgentSummary};
use crate::features::sessions::di::track_info_sheet;
use crate::features::sessions::domain::entities::{
    Session, SessionBackend, TabSummary, ThirdMetric,
};
use crate::ui::agent_marks::count_pills;
use crate::ui::backend_mark::{MarkKind, backend_mark};
use crate::ui::feedback;
use crate::ui::paint::{DASH_OFF, DASH_ON, HAIRLINE, RADIUS_FULL};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;

use super::super::pages::Actions;
use super::manage_sheet::Access;
use super::pane_map::{CHIP_HEIGHT, pane_map, tab_chip};

/// Design constants (Penpot 12 · Cockpit `infoSheet`, `stats`, `tabChips`).
const AVATAR_SIZE: f64 = 36.0;
const HEAD_GAP: f64 = spacing::BASE;
const NAME_SIZE: f32 = 15.0;
const META_SIZE: f32 = 10.0;
const MARK_SIZE: f64 = 12.0;
const MARK_GAP: f64 = spacing::XS;
const STAT_HEIGHT: f64 = 58.0;
const STAT_RADIUS: f64 = 10.0;
const STAT_GAP: f64 = spacing::XS;
const STAT_PAD_X: f64 = spacing::BASE;
const STAT_PAD_TOP: f64 = 9.0;
const STAT_VALUE_SIZE: f32 = 18.0;
const STAT_VALUE_HEIGHT: f64 = 24.0;
const STAT_LABEL_SIZE: f32 = 9.5;
const BELL_DOT: f64 = 8.0;
const CHIP_GAP: f64 = spacing::XS;
const MAP_HEIGHT: f64 = 150.0;
const MAP_GAP: f64 = spacing::MD;
const NOT_RUNNING_HEIGHT: f64 = CHIP_HEIGHT + MAP_GAP + MAP_HEIGHT;
const NOT_RUNNING_PAD: f64 = spacing::HERO;
const NOT_RUNNING_RADIUS: f64 = 10.0;
const FOOT_TEXT_SIZE: f32 = 11.0;
const CLIENT_DOT: f64 = 6.0;
const CHEVRON_SIZE: f64 = 14.0;
const SECTION_GAP: f64 = spacing::SM;
const BLOCK_GAP: f64 = spacing::XL;
const HEAD_TO_STATS: f64 = spacing::SHEET;
const BUTTON_GAP: f64 = spacing::SM;
/// `ui::sheet`'s body gutter on each side: the map spans the width between them.
const SHEET_GUTTER: f64 = spacing::XXL;
/// The phone frame's content width, for a mount with no published window metrics.
const FALLBACK_WIDTH: f64 = 362.0;
const CENTER_LEFT: Alignment = Alignment { x: -1.0, y: 0.0 };

const LAYOUT_LABEL: &str = "LAYOUT";
const CLIENTS_LABEL: &str = "CLIENTS";
const AGENTS_LABEL: &str = "AGENTS";
const SHOW_AGENTS: &str = "Show agents";
const NOT_RUNNING: &str = "Not running. The layout comes back when you attach.";
const THIS_DEVICE: &str = "this device";
const SAVED_FOOT: &str = "none while the session is saved";
const UNREPORTED_FOOT: &str = "not reported";
const RINGING: &str = "ringing";
const EN_DASH: &str = "\u{2013}";
const ATTACH: &str = "Attach";
const ATTACH_VIEW_ONLY: &str = "Attach (view only)";
const VIEW_ONLY: &str = "View only";
const RENAME: &str = "Rename\u{2026}";
const KILL: &str = "Kill\u{2026}";

/// The actions under the session's facts.
#[derive(Clone, Copy)]
enum Offer {
    /// Attach, rename and kill.
    All { read_only: bool },
    /// Attach alone, as a watcher too where `view_only`: the phone's manage sheet has the rest.
    AttachOnly { view_only: bool },
}

pub(in crate::features::sessions::presentation) fn open_info_sheet(
    actions: &Actions,
    id: &str,
    read_only: bool,
) {
    open_with(actions, id, Offer::All { read_only });
}

pub(in crate::features::sessions::presentation) fn open_phone_info_sheet(
    actions: &Actions,
    id: &str,
    access: Access,
) {
    let view_only = access.view_only;
    open_with(actions, id, Offer::AttachOnly { view_only });
}

fn open_with(actions: &Actions, id: &str, offer: Offer) {
    let (actions, id) = (actions.clone(), id.to_string());
    show_scroll_sheet(&actions.overlays.clone(), move |sheet| {
        // So a Compact -> Tablet change can close it: the root overlay host outlives the swap.
        track_info_sheet(sheet.clone(), &id);
        component(InfoSheet {
            actions: actions.clone(),
            sheet: sheet.clone(),
            id: id.clone(),
            offer,
        })
    });
}

struct InfoSheet {
    actions: Actions,
    sheet: SheetHandle,
    id: String,
    offer: Offer,
}

struct InfoSheetState {
    /// The tab chip the user picked; `None` shows the focused tab.
    chosen: Option<u32>,
    /// Kept on screen while the sheet leaves after its session vanished.
    last: Option<Session>,
}

impl Component for InfoSheet {
    type State = InfoSheetState;

    fn init(&self) -> InfoSheetState {
        InfoSheetState {
            chosen: None,
            last: session_now(&self.actions, &self.id),
        }
    }

    fn build(&self, state: &mut InfoSheetState) -> impl View<InfoSheetState> {
        match session_now(&self.actions, &self.id) {
            Some(session) => state.last = Some(session),
            None => {
                self.sheet.close();
            }
        }
        let width = use_context::<WindowMetrics>().map_or(FALLBACK_WIDTH, |metrics| {
            (metrics.size.width - 2.0 * SHEET_GUTTER).max(0.0)
        });
        match &state.last {
            Some(session) => Either::Left(self.body(session, state.chosen, width)),
            None => Either::Right(SizedBox::<InfoSheetState>(None, None)),
        }
    }
}

/// The session by id; `None` once it is gone, or once the page whose controller this is was
/// unmounted (a window crossing the size-class line), which a sheet then leaves for.
pub(super) fn session_now(actions: &Actions, id: &str) -> Option<Session> {
    let sessions = actions.controller.sessions.try_get_untracked()?;
    sessions.into_iter().find(|session| session.id == id)
}

impl InfoSheet {
    fn body(
        &self,
        session: &Session,
        chosen: Option<u32>,
        width: f64,
    ) -> impl View<InfoSheetState> + use<> {
        let colors = Palette::from_theme(&active_theme());
        column::<InfoSheetState>()
            .child(header(session, &colors))
            .child(SizedBox::<InfoSheetState>(None, Some(HEAD_TO_STATS)))
            .child(stats(session, &colors))
            .child(SizedBox::<InfoSheetState>(None, Some(BLOCK_GAP)))
            .child(layout_block(session, chosen, width, &colors))
            .child(SizedBox::<InfoSheetState>(None, Some(BLOCK_GAP)))
            .child(footer(session, self.agents_tap(), &colors))
            .child(SizedBox::<InfoSheetState>(None, Some(BLOCK_GAP)))
            .child(divider(colors.rule))
            .child(SizedBox::<InfoSheetState>(None, Some(BLOCK_GAP)))
            .child(self.actions_block(session))
            .cross_axis(CrossAxisAlignment::Stretch)
    }

    /// Choosing an action closes the sheet first, then runs it.
    fn actions_block(&self, session: &Session) -> impl View<InfoSheetState> + use<> {
        match self.offer {
            Offer::All { read_only } => Either::Left(self.all_actions(session, read_only)),
            Offer::AttachOnly { view_only } => Either::Right(self.attach_row(view_only)),
        }
    }

    fn all_actions(&self, session: &Session, read_only: bool) -> impl View<InfoSheetState> + use<> {
        let label = if read_only { ATTACH_VIEW_ONLY } else { ATTACH };
        let attach = self.closing_button(label, ButtonStyle::Primary, Actions::attach);
        let mut block = column::<InfoSheetState>()
            .child(attach)
            .gap(BUTTON_GAP)
            .cross_axis(CrossAxisAlignment::Stretch);
        if mutable(session, read_only) {
            let rename =
                self.closing_button(RENAME, ButtonStyle::Secondary, Actions::open_rename_dialog);
            let kill = self.closing_button(KILL, ButtonStyle::Danger, Actions::open_kill_dialog);
            block = block.child(row().flex(1, rename).flex(1, kill).gap(STAT_GAP));
        }
        block
    }

    fn attach_row(&self, view_only: bool) -> impl View<InfoSheetState> + use<> {
        let mut actions = row::<InfoSheetState>().gap(BUTTON_GAP);
        if view_only {
            let watch =
                self.closing_button(VIEW_ONLY, ButtonStyle::Secondary, Actions::attach_view_only);
            actions = actions.flex(1, watch);
        }
        actions.flex(
            1,
            self.closing_button(ATTACH, ButtonStyle::Primary, Actions::attach),
        )
    }

    fn agents_tap(&self) -> impl Fn(&mut InfoSheetState) + 'static {
        let (actions, sheet, id) = (self.actions.clone(), self.sheet.clone(), self.id.clone());
        let open: fn(&Actions, &str) = match self.offer {
            Offer::All { .. } => Actions::open_agents_dialog,
            Offer::AttachOnly { .. } => Actions::open_agents_list,
        };
        move |_state: &mut InfoSheetState| {
            let (actions, id) = (actions.clone(), id.clone());
            sheet.close_then(move || open(&actions, &id));
        }
    }

    fn closing_button(
        &self,
        label: &'static str,
        style: ButtonStyle,
        then: fn(&Actions, &str),
    ) -> impl View<InfoSheetState> + use<> {
        let (actions, sheet, id) = (self.actions.clone(), self.sheet.clone(), self.id.clone());
        let ticks = matches!(self.offer, Offer::AttachOnly { .. });
        button(label, move |_state: &mut InfoSheetState| {
            let (actions, id) = (actions.clone(), id.clone());
            if sheet.close_then(move || then(&actions, &id)) && ticks {
                feedback::tick();
            }
        })
        .style(style)
    }
}

/// The server refuses rename and kill for herdr, and a read-only token may not change anything.
pub(in crate::features::sessions::presentation) fn mutable(
    session: &Session,
    read_only: bool,
) -> bool {
    !read_only && session.backend != SessionBackend::Herdr
}

fn sized_style(base: &TextStyle, ink: Color, size: f32, weight: FontWeight) -> TextStyle {
    let mut style = inked(base, ink);
    style.size = size;
    style.weight = weight;
    style
}

fn section_label(label: &'static str, colors: &Palette) -> impl View<InfoSheetState> + use<> {
    let theme = active_theme();
    text(label).style(inked(&theme.type_scale.label_small, colors.fg_dim))
}

fn meta_line(session: &Session) -> String {
    let backend = session.backend.label();
    if session.status.is_live() {
        format!("{backend} \u{b7} started {}", session.age_label())
    } else {
        format!("{backend} \u{b7} saved")
    }
}

/// The status a roll-up is tinted by: blocked, then done, working, idle.
fn most_urgent(summary: &AgentSummary) -> AgentStatus {
    [
        (AgentStatus::Blocked, summary.blocked),
        (AgentStatus::Done, summary.done),
        (AgentStatus::Working, summary.working),
        (AgentStatus::Idle, summary.idle),
    ]
    .into_iter()
    .find(|&(_, count)| count > 0)
    .map_or(AgentStatus::Unknown, |(status, _)| status)
}

fn status_badge(session: &Session) -> (&'static str, BadgeVariant) {
    let live = session.status.is_live();
    match session.agents.as_ref().filter(|a| live && !a.is_empty()) {
        Some(agents) => {
            let status = most_urgent(agents);
            let variant = match status {
                AgentStatus::Blocked => BadgeVariant::Warning,
                AgentStatus::Done => BadgeVariant::Info,
                AgentStatus::Working => BadgeVariant::Success,
                AgentStatus::Idle | AgentStatus::Unknown => BadgeVariant::Neutral,
            };
            (status.label(), variant)
        }
        None if live => ("running", BadgeVariant::Success),
        None => ("saved", BadgeVariant::Neutral),
    }
}

fn header(session: &Session, colors: &Palette) -> impl View<InfoSheetState> + use<> {
    let theme = active_theme();
    let (avatar_bg, avatar_ink) = if session.status.is_live() {
        (colors.success_faint, colors.success)
    } else {
        (colors.raised, colors.fg_muted)
    };
    let name = text(session.name.clone())
        .style(sized_style(
            &theme.type_scale.body_small,
            colors.fg,
            NAME_SIZE,
            FontWeight::BOLD,
        ))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let meta = text(meta_line(session))
        .style(sized_style(
            &theme.type_scale.label_small,
            colors.fg_dim,
            META_SIZE,
            FontWeight::REGULAR,
        ))
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let meta_row = row::<InfoSheetState>()
        .child(backend_mark::<InfoSheetState>(
            MarkKind::from(session.backend),
            MARK_SIZE,
        ))
        .flex(1, meta)
        .gap(MARK_GAP)
        .cross_axis(CrossAxisAlignment::Center);
    let names = column::<InfoSheetState>()
        .child(name)
        .child(meta_row)
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Stretch);
    let (word, variant) = status_badge(session);
    row::<InfoSheetState>()
        .child(
            avatar(session.initial())
                .size(AVATAR_SIZE)
                .background(avatar_bg)
                .foreground(avatar_ink)
                .border_color(Color::TRANSPARENT),
        )
        .flex(1, names)
        .child(badge(word, variant))
        .gap(HEAD_GAP)
        .cross_axis(CrossAxisAlignment::Center)
}

fn third_stat(third: ThirdMetric) -> (&'static str, u32) {
    match third {
        ThirdMetric::Clients(n) => ("clients", n),
        ThirdMetric::Spaces(n) => ("spaces", n),
        ThirdMetric::TabsSaved(n) => ("tabs saved", n),
    }
}

fn stats(session: &Session, colors: &Palette) -> impl View<InfoSheetState> + use<> {
    let layout = &session.layout;
    let live = session.status.is_live();
    let count = |n: u32| {
        if live {
            n.to_string()
        } else {
            EN_DASH.to_string()
        }
    };
    let (third_label, third_value) = third_stat(layout.third);
    let bell = if session.has_bell { RINGING } else { EN_DASH };
    row::<InfoSheetState>()
        .flex(1, stat_tile("tabs", count(layout.tabs), false, colors))
        .flex(1, stat_tile("panes", count(layout.panes), false, colors))
        .flex(
            1,
            stat_tile(third_label, third_value.to_string(), false, colors),
        )
        .flex(
            1,
            stat_tile("bell", bell.to_string(), session.has_bell, colors),
        )
        .gap(STAT_GAP)
}

/// A ringing bell reads as a dot, everything else as its value.
fn stat_tile(
    label: &'static str,
    value: String,
    dot: bool,
    colors: &Palette,
) -> impl View<InfoSheetState> + use<> {
    let theme = active_theme();
    let shown = if dot {
        Either::Left(
            colored_box::<InfoSheetState>()
                .size(BELL_DOT, BELL_DOT)
                .radius(RADIUS_FULL)
                .fill(colors.warning),
        )
    } else {
        Either::Right(text(value.clone()).style(sized_style(
            &theme.type_scale.body_small,
            colors.fg,
            STAT_VALUE_SIZE,
            FontWeight::BOLD,
        )))
    };
    let lines = column::<InfoSheetState>()
        .child(
            SizedBox::<InfoSheetState>(None, Some(STAT_VALUE_HEIGHT))
                .child(Align(CENTER_LEFT, shown)),
        )
        .child(text(label).style(sized_style(
            &theme.type_scale.label_small,
            colors.fg_dim,
            STAT_LABEL_SIZE,
            FontWeight::MEDIUM,
        )))
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Start);
    let tile = container(
        SizedBox::<InfoSheetState>(None, Some(STAT_HEIGHT)).child(Padding(
            EdgeInsets {
                left: STAT_PAD_X,
                top: STAT_PAD_TOP,
                right: STAT_PAD_X,
                bottom: 0.0,
            },
            Align(Alignment::TOP_LEFT, lines),
        )),
    )
    .fill(colors.base)
    .border(colors.rule, HAIRLINE)
    .radius(STAT_RADIUS);
    semantics(tile).label(label).value(value).merged(true)
}

fn shown_tab(tabs: &[TabSummary], chosen: Option<u32>) -> Option<&TabSummary> {
    chosen
        .and_then(|index| tabs.iter().find(|tab| tab.index == index))
        .or_else(|| tabs.iter().find(|tab| tab.focused))
        .or_else(|| tabs.first())
}

fn layout_block(
    session: &Session,
    chosen: Option<u32>,
    width: f64,
    colors: &Palette,
) -> impl View<InfoSheetState> + use<> {
    let block = column::<InfoSheetState>()
        .child(section_label(LAYOUT_LABEL, colors))
        .gap(SECTION_GAP)
        .cross_axis(CrossAxisAlignment::Stretch);
    if !session.status.is_live() {
        return Either::Left(block.child(not_running(colors)));
    }
    let tabs = &session.layout.tabs_detail;
    let shown = shown_tab(tabs, chosen);
    let mut chips = wrap::<InfoSheetState>()
        .spacing(CHIP_GAP)
        .run_spacing(CHIP_GAP);
    for tab in tabs {
        let on = shown.is_some_and(|shown| shown.index == tab.index);
        let index = tab.index;
        let choose = move |state: &mut InfoSheetState| state.chosen = Some(index);
        chips = chips.child(tab_chip(tab, on, choose, colors));
    }
    let panes = shown.map_or(&[][..], |tab| tab.panes.as_slice());
    let map = column::<InfoSheetState>()
        .child(chips)
        .child(pane_map::<InfoSheetState>(panes, width, MAP_HEIGHT, colors))
        .gap(MAP_GAP)
        .cross_axis(CrossAxisAlignment::Start);
    Either::Right(block.child(map))
}

fn not_running(colors: &Palette) -> impl View<InfoSheetState> + use<> {
    let theme = active_theme();
    let sentence = text(NOT_RUNNING)
        .style(inked(&theme.type_scale.body_small, colors.fg_dim))
        .align(TextAlign::Center);
    SizedBox::<InfoSheetState>(None, Some(NOT_RUNNING_HEIGHT)).child(
        container(Padding(
            EdgeInsets::symmetric(NOT_RUNNING_PAD, 0.0),
            Align(Alignment::CENTER, sentence),
        ))
        .border(colors.outline, HAIRLINE)
        .border_style(BorderStyle::Dashed(DashPattern::new(DASH_ON, DASH_OFF)))
        .radius(NOT_RUNNING_RADIUS),
    )
}

/// The agents line is one button, its chevron at the right: it hands over to the agents dialog.
fn footer<F: Fn(&mut InfoSheetState) + 'static>(
    session: &Session,
    on_agents: F,
    colors: &Palette,
) -> impl View<InfoSheetState> + use<F> {
    let theme = active_theme();
    let live = session.status.is_live();
    let block = column::<InfoSheetState>()
        .gap(SECTION_GAP)
        .cross_axis(CrossAxisAlignment::Stretch);
    if let Some(agents) = session.agents.as_ref().filter(|a| live && !a.is_empty()) {
        let mut pills = wrap::<InfoSheetState>()
            .spacing(CHIP_GAP)
            .run_spacing(CHIP_GAP);
        for pill in count_pills::<InfoSheetState>(agents) {
            pills = pills.child(pill);
        }
        let line = row::<InfoSheetState>()
            .flex(1, pills)
            .child(icon(CHEVRON_RIGHT).size(CHEVRON_SIZE).color(colors.fg_dim))
            .gap(spacing::XS)
            .cross_axis(CrossAxisAlignment::Center);
        let line = semantics(GestureDetector(line).on_tap(on_agents))
            .button()
            .merged(false)
            .label(SHOW_AGENTS);
        return Either::Left(block.child(section_label(AGENTS_LABEL, colors)).child(line));
    }
    let style = |ink| {
        sized_style(
            &theme.type_scale.label_small,
            ink,
            FOOT_TEXT_SIZE,
            FontWeight::MEDIUM,
        )
    };
    let mut line = row::<InfoSheetState>()
        .gap(spacing::XS)
        .cross_axis(CrossAxisAlignment::Center);
    if session.is_current {
        line = line
            .child(
                colored_box::<InfoSheetState>()
                    .size(CLIENT_DOT, CLIENT_DOT)
                    .radius(RADIUS_FULL)
                    .fill(colors.on_selected),
            )
            .child(text(THIS_DEVICE).style(style(colors.on_selected)));
    }
    line = line.child(text(clients_line(session)).style(style(colors.fg_dim)));
    Either::Right(
        block
            .child(section_label(CLIENTS_LABEL, colors))
            .child(line),
    )
}

fn clients_line(session: &Session) -> String {
    match session.layout.third {
        ThirdMetric::Clients(n) => format!("{n} attached"),
        ThirdMetric::TabsSaved(_) => SAVED_FOOT.to_string(),
        ThirdMetric::Spaces(_) => UNREPORTED_FOOT.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::sessions::domain::entities::PaneSummary;

    #[test]
    fn the_most_urgent_status_wins_blocked_then_done_then_working_then_idle() {
        let summary = |blocked, done, working, idle| AgentSummary {
            total: blocked + done + working + idle,
            blocked,
            done,
            working,
            idle,
            ..AgentSummary::default()
        };
        assert_eq!(most_urgent(&summary(1, 1, 1, 1)), AgentStatus::Blocked);
        assert_eq!(most_urgent(&summary(0, 1, 3, 1)), AgentStatus::Done);
        assert_eq!(most_urgent(&summary(0, 0, 2, 5)), AgentStatus::Working);
        assert_eq!(most_urgent(&summary(0, 0, 0, 2)), AgentStatus::Idle);
        assert_eq!(most_urgent(&summary(0, 0, 0, 0)), AgentStatus::Unknown);
    }

    fn tab(index: u32, focused: bool) -> TabSummary {
        TabSummary {
            index,
            name: format!("t{index}"),
            focused,
            has_bell: false,
            panes: Vec::<PaneSummary>::new(),
        }
    }

    #[test]
    fn the_shown_tab_is_the_chosen_one_else_the_focused_one_else_the_first() {
        let tabs = [tab(0, false), tab(1, true), tab(2, false)];
        assert_eq!(shown_tab(&tabs, Some(2)).map(|t| t.index), Some(2));
        assert_eq!(shown_tab(&tabs, None).map(|t| t.index), Some(1));
        assert_eq!(shown_tab(&tabs, Some(9)).map(|t| t.index), Some(1));
        let unfocused = [tab(0, false), tab(1, false)];
        assert_eq!(shown_tab(&unfocused, None).map(|t| t.index), Some(0));
        assert!(shown_tab(&[], None).is_none());
    }

    #[test]
    fn each_third_metric_carries_its_own_label() {
        assert_eq!(third_stat(ThirdMetric::Clients(1)), ("clients", 1));
        assert_eq!(third_stat(ThirdMetric::Spaces(5)), ("spaces", 5));
        assert_eq!(third_stat(ThirdMetric::TabsSaved(2)), ("tabs saved", 2));
    }
}
