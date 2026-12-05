//! The Tablet detail pane: the selected session's header and actions over its cards, overview and the
//! layout (tab chips over a tappable pane map) on the left, then clients and the tabs-to-panes tree, or
//! the agents. Rename and kill follow the info sheet: absent for herdr and under a read-only credential.

use std::cell::RefCell;
use std::rc::Rc;

use frust::authoring::text::TextOverflow;
use frust::icons::PANE_MARK;
use frust::{
    Align, Alignment, AnyView, ButtonStyle, ContainerView, CrossAxisAlignment, EdgeInsets, Either,
    FlexChild, FlexView, GestureDetector, Padding, SizedBox, View, WindowMetrics, any, button,
    colored_box, column, container, divider, flexible, icon, inflexible, row, scroll_view, text,
    use_context, wrap,
};
use frust_glyph::{BadgeVariant, badge, empty_state, glyph_card, skeleton, stat_card, tag};

use crate::agents::{AgentStatus, AgentSummary};
use crate::features::sessions::domain::entities::{
    PaneSummary, Session, SessionAgent, SessionBackend, TabSummary, ThirdMetric,
};
use crate::ui::agent_marks::{TILE_SIZE, count_pills, kind_tile, status_dot, status_tone};
use crate::ui::paint::{HAIRLINE, RADIUS_FULL};
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;

use super::super::pages::{self, SessionsState};
use super::pane_map::{PaneTap, tab_chip, tappable_pane_map};
use super::session_row::{bell_mark, status_variant};
use super::{LoadPhase, active_theme, centered_row, gapped_column, h_gap};

const BODY_PAD: f64 = spacing::XXL;
const GRID_GAP: f64 = spacing::LG;
const HEAD_PAD_X: f64 = spacing::XXL;
const HEAD_PAD_Y: f64 = spacing::SM;
const HEAD_GAP: f64 = spacing::MD;
const CHIP_GAP: f64 = spacing::SM;
const STAT_GAP: f64 = spacing::SM;
/// Design constants (Penpot 12 · Cockpit tablet detail): the 510 and 289 px columns, a 401 px map in an
/// 834 px window.
const LEFT_FLEX: u32 = 5;
const RIGHT_FLEX: u32 = 3;
const MAP_MIN_HEIGHT: f64 = 300.0;
const MAP_HEIGHT_SHARE: f64 = 0.48;
const MAP_GAP: f64 = spacing::BASE;
const CLIENT_DOT: f64 = 6.0;
const TAB_PAD_X: f64 = spacing::MD;
const TAB_PAD_Y: f64 = spacing::SM;
const PILL_GAP: f64 = spacing::XS;
const PILL_PAD_X: f64 = spacing::MD;
const PILL_PAD_Y: f64 = spacing::XS;
const PANE_ICON: f64 = 14.0;
/// Pane pills per row: Flex has no wrap, so the focused tab's pills fill fixed-width rows.
const PILLS_PER_ROW_FULL: usize = 3;
const PILLS_PER_ROW_COLLAPSED: usize = 2;
const SKELETON_TITLE: f64 = 18.0;
const SKELETON_STATS: f64 = 44.0;
const SKELETON_ROW: f64 = 38.0;

const AGENT_ROW_HEIGHT: f64 = 52.0;
const AGENT_ROW_RADIUS: f64 = 10.0;
const AGENT_LOCATION_WIDTH: f64 = 160.0;
const AGENT_GAP: f64 = spacing::XS;
const AGENTS_LABEL: &str = "AI AGENTS";
const LOCATION_SEP: &str = " \u{203a} ";

const SELECT_TITLE: &str = "Select a session";
const SELECT_DESC: &str = "Its layout and tabs show here. Attach from the header.";
const EMPTY_TITLE: &str = "No sessions";
const EMPTY_DESC: &str = "Create one on the left to start working on this server.";
const SEP: &str = " \u{b7} ";
const RESURRECT_TITLE: &str = "saved, not running";
const RESURRECT_DESC: &str = "This session is kept by the server but has no live panes. \
                              Attaching resurrects it with its saved tabs; the layout preview \
                              appears once it runs.";
const THIS_DEVICE: &str = "this device";
const SAVED_CLIENTS: &str = "none while the session is saved";
const UNREPORTED_CLIENTS: &str = "not reported";

thread_local! {
    /// The tab chip last picked, with the session it was picked in.
    static CHOSEN_TAB: RefCell<Option<(String, u32)>> = const { RefCell::new(None) };
}

/// `agents` is the controller's rows with the session they were read for: a detail draws only its own
/// session's rows, and renders any other as a session whose agents are not loaded.
pub(in crate::features::sessions::presentation) fn detail_pane(
    sessions: &[Session],
    agents: (Option<&str>, &[SessionAgent]),
    selected: Option<&str>,
    phase: LoadPhase,
    read_only: bool,
    full: bool,
    colors: &Palette,
) -> ContainerView<SessionsState> {
    let state = pane_state(phase, sessions.len(), selected_index(sessions, selected));
    let shown = match state {
        PaneState::Selected(index) => Some(sessions[index].id.as_str()),
        _ => None,
    };
    let chosen = chosen_tab(shown);
    let body = match state {
        PaneState::Loading => Either::Left(loading_body(full)),
        PaneState::Empty => Either::Right(hint(EMPTY_TITLE, EMPTY_DESC)),
        PaneState::Selected(index) => {
            let session = &sessions[index];
            let rows = own_agents(agents, &session.id);
            return selected_detail(session, rows, chosen, read_only, full, colors);
        }
        PaneState::NoSelection => Either::Right(hint(SELECT_TITLE, SELECT_DESC)),
    };
    container(body).fill(colors.base)
}

/// The chip picked for the shown session; a pick made under another selection is dropped, so every
/// selection opens on its focused tab.
fn chosen_tab(shown: Option<&str>) -> Option<u32> {
    CHOSEN_TAB.with(|cell| {
        let mut chosen = cell.borrow_mut();
        match (chosen.as_ref(), shown) {
            (Some((id, index)), Some(shown)) if id == shown => Some(*index),
            _ => {
                *chosen = None;
                None
            }
        }
    })
}

fn choose_tab(id: &str, index: u32) {
    CHOSEN_TAB.with(|cell| *cell.borrow_mut() = Some((id.to_string(), index)));
}

fn own_agents<'a>(agents: (Option<&str>, &'a [SessionAgent]), id: &str) -> &'a [SessionAgent] {
    match agents {
        (Some(of), rows) if of == id => rows,
        _ => &[],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaneState {
    Loading,
    Empty,
    Selected(usize),
    NoSelection,
}

/// Which state the pane draws: the load phase first, then an empty list, then whether the selection
/// still resolves. A failed first load behaves like a loaded one with an empty list.
fn pane_state(phase: LoadPhase, session_count: usize, selected: Option<usize>) -> PaneState {
    match phase {
        LoadPhase::Loading => PaneState::Loading,
        LoadPhase::Loaded if session_count == 0 => PaneState::Empty,
        LoadPhase::Failed | LoadPhase::Loaded => {
            selected.map_or(PaneState::NoSelection, PaneState::Selected)
        }
    }
}

fn selected_index(sessions: &[Session], selected: Option<&str>) -> Option<usize> {
    selected.and_then(|id| sessions.iter().position(|s| s.id == id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyKind {
    Resurrect,
    OverviewOnly,
    Full,
}

fn body_kind(live: bool, has_tabs: bool) -> BodyKind {
    if !live {
        BodyKind::Resurrect
    } else if !has_tabs {
        BodyKind::OverviewOnly
    } else {
        BodyKind::Full
    }
}

fn pills_per_row(full: bool) -> usize {
    if full {
        PILLS_PER_ROW_FULL
    } else {
        PILLS_PER_ROW_COLLAPSED
    }
}

fn hint(title: &str, desc: &str) -> impl View<SessionsState> {
    Align(
        Alignment::CENTER,
        empty_state(title, desc).glyph("\u{25e7}"),
    )
}

fn loading_body(full: bool) -> impl View<SessionsState> {
    let stretch = f64::INFINITY;
    let overview = glyph_card()
        .title(skeleton(stretch, SKELETON_TITLE))
        .desc(skeleton(stretch, SKELETON_STATS));
    let layout = glyph_card()
        .title(skeleton(stretch, SKELETON_TITLE))
        .desc(skeleton(stretch, MAP_MIN_HEIGHT));
    let rows = (0..3).map(|_| skeleton(stretch, SKELETON_ROW)).collect();
    let tree = glyph_card().desc(gapped_column(rows, spacing::SM));
    let left = vec![any(overview), any(layout)]; // erasure: keep accumulator into Vec<AnyView>
    let right = vec![any(tree)]; // erasure: keep accumulator into Vec<AnyView>
    body_scroller(columns(left, right, full))
}

fn selected_detail(
    session: &Session,
    agents: &[SessionAgent],
    chosen: Option<u32>,
    read_only: bool,
    full: bool,
    colors: &Palette,
) -> ContainerView<SessionsState> {
    let kind = body_kind(
        session.status.is_live(),
        !session.layout.tabs_detail.is_empty(),
    );
    let mut left = vec![any(overview_card(session, colors))]; // erasure: keep accumulator into Vec<AnyView>
    match kind {
        BodyKind::Resurrect => left.push(any(resurrect_card(session, colors))),
        BodyKind::OverviewOnly => {}
        BodyKind::Full => left.push(any(layout_card(session, chosen, map_height(), colors))),
    }
    let mut right = Vec::new(); // erasure: keep accumulator into Vec<AnyView>
    if kind != BodyKind::Resurrect && !agents.is_empty() {
        right.push(any(agents_section(&session.id, agents, colors)));
    } else {
        right.push(any(clients_card(session, colors)));
        if kind == BodyKind::Full {
            right.push(any(tree_card(session, full, colors)));
        }
    }
    container(
        column()
            .child(header(session, read_only, colors))
            .child(divider(colors.rule))
            .flex(1, body_scroller(columns(left, right, full)))
            .cross_axis(CrossAxisAlignment::Stretch),
    )
    .fill(colors.base)
}

/// Scales with the window's height, never below the design's floor.
fn map_height() -> f64 {
    use_context::<WindowMetrics>().map_or(MAP_MIN_HEIGHT, |metrics| {
        (metrics.size.height * MAP_HEIGHT_SHARE).max(MAP_MIN_HEIGHT)
    })
}

fn body_scroller(body: FlexView<SessionsState>) -> impl View<SessionsState> {
    scroll_view(Padding(EdgeInsets::all(BODY_PAD), body))
}

/// Two columns side by side on the full band; on the collapsed band the right one follows the left.
fn columns(
    left: Vec<AnyView<SessionsState>>,
    right: Vec<AnyView<SessionsState>>,
    full: bool,
) -> FlexView<SessionsState> {
    if !full {
        return gapped_column(left.into_iter().chain(right).collect(), GRID_GAP);
    }
    row()
        .flex(LEFT_FLEX, gapped_column(left, GRID_GAP))
        .flex(RIGHT_FLEX, gapped_column(right, GRID_GAP))
        .gap(GRID_GAP)
        .cross_axis(CrossAxisAlignment::Start)
}

fn header(session: &Session, read_only: bool, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let mut chips = vec![
        flexible(
            1,
            text(session.name.clone())
                .style(inked(&theme.type_scale.title_medium, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        ),
        inflexible(badge(
            session.status.label(),
            status_variant(session.status),
        )),
        inflexible(badge(session.backend.label(), BadgeVariant::Neutral)),
    ];
    if session.is_current {
        chips.push(inflexible(badge(
            "attached from this device",
            BadgeVariant::Accent,
        )));
    }
    if session.has_bell {
        chips.push(inflexible(badge("bell", BadgeVariant::Warning)));
    }
    let mut actions = vec![flexible(1, SizedBox::<SessionsState>(None, None))];
    if mutable(session, read_only) {
        actions.push(inflexible(mutation_button(
            "rename",
            ButtonStyle::Secondary,
            session,
            pages::open_rename,
        )));
        actions.push(h_gap(CHIP_GAP));
        actions.push(inflexible(mutation_button(
            "kill",
            ButtonStyle::Danger,
            session,
            pages::open_kill,
        )));
        actions.push(h_gap(CHIP_GAP));
    }
    actions.push(inflexible(attach_button(session)));
    container(Padding(
        EdgeInsets::symmetric(HEAD_PAD_X, HEAD_PAD_Y),
        gapped_column(
            vec![centered_row(chips).gap(CHIP_GAP), centered_row(actions)],
            HEAD_GAP,
        ),
    ))
    .fill(colors.surface)
}

/// The server refuses rename and kill for herdr, and a read-only token may not change anything.
fn mutable(session: &Session, read_only: bool) -> bool {
    !read_only && session.backend != SessionBackend::Herdr
}

fn mutation_button(
    label: &'static str,
    style: ButtonStyle,
    session: &Session,
    press: fn(&mut SessionsState, &str),
) -> impl View<SessionsState> {
    let id = session.id.clone();
    button(label, move |state: &mut SessionsState| press(state, &id)).style(style)
}

fn attach_button(session: &Session) -> impl View<SessionsState> {
    let label = if session.status.is_live() {
        "\u{2192} attach"
    } else {
        "\u{2192} attach to resurrect"
    };
    let id = session.id.clone();
    button(label, move |state: &mut SessionsState| {
        pages::attach(state, &id)
    })
}

fn card_title(title: impl Into<String>, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    text(title.into()).style(inked(&theme.type_scale.label_small, colors.fg_dim))
}

fn overview_card(session: &Session, colors: &Palette) -> impl View<SessionsState> {
    let layout = &session.layout;
    let (third_label, third_value) = third_stat(layout.third);
    let counts = row()
        .flex(1, stat_card("tabs", layout.tabs.to_string()))
        .flex(1, stat_card("panes", layout.panes.to_string()))
        .flex(1, stat_card(third_label, third_value.to_string()))
        .gap(STAT_GAP)
        .cross_axis(CrossAxisAlignment::Stretch);
    let stats = column()
        .child(counts)
        .child(stat_card("age", session.age_label()))
        .gap(STAT_GAP)
        .cross_axis(CrossAxisAlignment::Stretch);
    glyph_card()
        .title(card_title("overview", colors))
        .desc(stats)
}

fn third_stat(third: ThirdMetric) -> (&'static str, u32) {
    match third {
        ThirdMetric::Clients(n) => ("clients", n),
        ThirdMetric::Spaces(n) => ("spaces", n),
        ThirdMetric::TabsSaved(n) => ("tabs saved", n),
    }
}

fn resurrect_card(session: &Session, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let desc = column()
        .child(text(RESURRECT_DESC).style(inked(&theme.type_scale.body_small, colors.fg_muted)))
        .child(centered_row(vec![
            inflexible(attach_button(session)),
            flexible(1, SizedBox::<SessionsState>(None, None)),
        ]))
        .gap(spacing::BASE)
        .cross_axis(CrossAxisAlignment::Stretch);
    glyph_card()
        .title(card_title(RESURRECT_TITLE, colors))
        .desc(desc)
}

fn space_prefix(session: &Session) -> Option<String> {
    match (session.backend, &session.layout.space) {
        (SessionBackend::Herdr, Some(space)) => Some(space.clone()),
        _ => None,
    }
}

/// Tab chips over the chosen tab's pane map; a tile attaches straight to its pane.
fn layout_card(
    session: &Session,
    chosen: Option<u32>,
    map_height: f64,
    colors: &Palette,
) -> impl View<SessionsState> {
    let tabs = &session.layout.tabs_detail;
    let shown = chosen
        .and_then(|index| tabs.iter().find(|tab| tab.index == index))
        .or_else(|| session.layout.focused_tab())
        .or_else(|| tabs.first());
    let mut chips = wrap::<SessionsState>()
        .spacing(CHIP_GAP)
        .run_spacing(CHIP_GAP);
    for tab in tabs {
        let on = shown.is_some_and(|shown| shown.index == tab.index);
        let (id, index) = (session.id.clone(), tab.index);
        let choose = move |_state: &mut SessionsState| choose_tab(&id, index);
        chips = chips.child(tab_chip(tab, on, choose, colors));
    }
    let (tab, panes) = shown.map_or((0, &[][..]), |tab| (tab.index, tab.panes.as_slice()));
    let id = session.id.clone();
    let tap: PaneTap<SessionsState> =
        Rc::new(move |state: &mut SessionsState, pane| pages::attach_pane(state, &id, tab, pane));
    let title = match space_prefix(session) {
        Some(space) => format!("layout{SEP}space {space}"),
        None => "layout".to_string(),
    };
    let body = column()
        .child(chips)
        .child(tappable_pane_map(panes, map_height, tap, colors))
        .gap(MAP_GAP)
        .cross_axis(CrossAxisAlignment::Stretch);
    glyph_card().title(card_title(title, colors)).desc(body)
}

fn clients_card(session: &Session, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let line = match session.layout.third {
        ThirdMetric::Clients(n) => format!("{n} attached"),
        ThirdMetric::TabsSaved(_) => SAVED_CLIENTS.to_string(),
        ThirdMetric::Spaces(_) => UNREPORTED_CLIENTS.to_string(),
    };
    let mut lines = column()
        .gap(spacing::XS)
        .cross_axis(CrossAxisAlignment::Start);
    if session.is_current {
        let dot = colored_box::<SessionsState>()
            .size(CLIENT_DOT, CLIENT_DOT)
            .radius(RADIUS_FULL)
            .fill(colors.amber);
        let mark = text(THIS_DEVICE).style(inked(&theme.type_scale.label_large, colors.amber));
        lines = lines.child(centered_row(vec![inflexible(dot), inflexible(mark)]).gap(CHIP_GAP));
    }
    lines = lines.child(text(line).style(inked(&theme.type_scale.label_small, colors.fg_dim)));
    glyph_card()
        .title(card_title("clients", colors))
        .desc(lines)
}

fn tree_card(session: &Session, full: bool, colors: &Palette) -> impl View<SessionsState> {
    let title = match space_prefix(session) {
        Some(space) => format!("tabs \u{2192} panes{SEP}space {space}"),
        None => "tabs \u{2192} panes".to_string(),
    };
    let tabs = session
        .layout
        .tabs_detail
        .iter()
        .map(|tab| tab_rect(&session.id, tab, full, colors))
        .collect();
    glyph_card()
        .title(card_title(title, colors))
        .desc(gapped_column(tabs, spacing::SM))
}

fn tab_rect(id: &str, tab: &TabSummary, full: bool, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let position = (tab.index + 1).to_string();
    let index_variant = if tab.focused {
        BadgeVariant::Accent
    } else {
        BadgeVariant::Neutral
    };
    let mut head = vec![
        inflexible(badge(position, index_variant)),
        h_gap(CHIP_GAP),
        flexible(
            1,
            text(tab.name.clone())
                .style(inked(&theme.type_scale.label_large, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        ),
    ];
    if tab.has_bell && !tab.focused {
        head.push(inflexible(bell_mark(colors)));
        head.push(h_gap(CHIP_GAP));
    }
    head.push(inflexible(tab_badge(tab)));
    // erasure: keep accumulator into Vec<AnyView>
    let mut parts = vec![any(Padding(
        EdgeInsets::symmetric(TAB_PAD_X, TAB_PAD_Y),
        centered_row(head),
    ))];
    if tab.focused && !tab.panes.is_empty() {
        parts.push(any(divider(colors.rule)));
        parts.push(any(container(Padding(
            EdgeInsets::symmetric(TAB_PAD_X, TAB_PAD_Y),
            pane_pills(id, tab, full, colors),
        ))
        .fill(colors.base)));
    }
    container(gapped_column(parts, 0.0))
        .fill(colors.surface)
        .border(colors.outline, HAIRLINE)
        .radius(theme.shape.small)
}

fn tab_badge(tab: &TabSummary) -> impl View<SessionsState> {
    if tab.focused {
        badge("focused tab", BadgeVariant::Accent)
    } else if tab.has_bell {
        badge("bell", BadgeVariant::Warning)
    } else {
        badge(panes_count(tab.panes.len()), BadgeVariant::Neutral)
    }
}

fn panes_count(count: usize) -> String {
    if count == 1 {
        "1 pane".to_string()
    } else {
        format!("{count} panes")
    }
}

fn pane_pills(
    id: &str,
    tab: &TabSummary,
    full: bool,
    colors: &Palette,
) -> impl View<SessionsState> {
    let per_row = pills_per_row(full);
    let rows = tab
        .panes
        .chunks(per_row)
        .map(|chunk| {
            let mut cells: Vec<FlexChild<SessionsState>> = Vec::with_capacity(per_row);
            for slot in 0..per_row {
                cells.push(match chunk.get(slot) {
                    Some(pane) => flexible(1, pane_pill(id, tab.index, pane, colors)),
                    None => flexible(1, SizedBox::<SessionsState>(None, None)),
                });
            }
            centered_row(cells).gap(PILL_GAP)
        })
        .collect();
    gapped_column(rows, PILL_GAP)
}

/// `.pp`: pane mark, title, cwd, `float`; a tap attaches with the pane's `(tab, id)` target.
fn pane_pill(id: &str, tab: u32, pane: &PaneSummary, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let (fill, border, ink) = if pane.focused {
        (colors.amber_faint, colors.amber_border, colors.amber)
    } else {
        (colors.surface, colors.outline, colors.fg_muted)
    };
    let mut parts = vec![
        inflexible(icon(PANE_MARK).size(PANE_ICON).color(ink)),
        flexible(
            2,
            text(pane.title.clone())
                .style(inked(&theme.type_scale.label_small, ink))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        ),
    ];
    if let Some(cwd) = &pane.cwd {
        parts.push(flexible(
            1,
            text(cwd.clone())
                .style(inked(&theme.type_scale.label_small, colors.fg_dim))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        ));
    }
    if pane.floating {
        parts.push(inflexible(tag::<SessionsState>("float")));
    }
    let pill = container(Padding(
        EdgeInsets::symmetric(PILL_PAD_X, PILL_PAD_Y),
        centered_row(parts).gap(PILL_GAP),
    ))
    .fill(fill)
    .border(border, HAIRLINE)
    .radius(RADIUS_FULL);
    let id = id.to_string();
    let pane_id = pane.id;
    GestureDetector(pill)
        .on_tap(move |state: &mut SessionsState| pages::attach_pane(state, &id, tab, pane_id))
}

fn agents_section(id: &str, agents: &[SessionAgent], colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let summary = AgentSummary::from_statuses(
        agents
            .iter()
            .map(|agent| (agent.status, agent.kind.as_str())),
    );
    let mut head = vec![
        inflexible(
            text(format!("{AGENTS_LABEL}{SEP}{}", summary.total))
                .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        ),
        flexible(1, SizedBox::<SessionsState>(None, None)),
    ];
    for (index, pill) in count_pills::<SessionsState>(&summary)
        .into_iter()
        .enumerate()
    {
        if index > 0 {
            head.push(h_gap(CHIP_GAP));
        }
        head.push(inflexible(pill));
    }
    let rows = agents
        .iter()
        .map(|agent| agent_row(id, agent, colors))
        .collect();
    let parts = vec![any(centered_row(head)), any(gapped_column(rows, AGENT_GAP))]; // erasure: keep accumulator into Vec<AnyView>
    gapped_column(parts, HEAD_GAP)
}

fn agent_location(agent: &SessionAgent) -> String {
    let pane = format!("p{}", agent.pane_id);
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    if let Some(space) = agent.space_name.as_deref() {
        parts.push(space);
    }
    parts.push(&agent.tab_name);
    parts.push(&pane);
    parts.join(LOCATION_SEP)
}

/// One agent row; blocked rows wear the amber wash. A row the layout could not place (no tab
/// position) keeps the anatomy but takes no tap.
fn agent_row(id: &str, agent: &SessionAgent, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let (fill, border) = if agent.status == AgentStatus::Blocked {
        (colors.amber_wash, colors.warning)
    } else {
        (colors.base, colors.outline)
    };
    let one_line = |value: String, ink| {
        text(value)
            .style(inked(&theme.type_scale.label_small, ink))
            .max_lines(1)
            .overflow(TextOverflow::Ellipsis)
    };
    let headline = centered_row(vec![
        flexible(
            1,
            text(format!("{} \u{b7} {}", agent.display_name(), agent.kind))
                .style(inked(&theme.type_scale.label_large, colors.fg))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        ),
        inflexible(text(agent.status.label()).style(inked(
            &theme.type_scale.label_small,
            status_tone(colors, agent.status),
        ))),
    ])
    .gap(CHIP_GAP);
    let line = centered_row(vec![
        flexible(
            1,
            one_line(
                agent.subtitle().unwrap_or_default().to_string(),
                colors.fg_muted,
            ),
        ),
        inflexible(
            SizedBox::<SessionsState>(Some(AGENT_LOCATION_WIDTH), None)
                .child(one_line(agent_location(agent), colors.fg_dim)),
        ),
    ])
    .gap(CHIP_GAP);
    let content = centered_row(vec![
        inflexible(status_dot::<SessionsState>(agent.status)),
        inflexible(kind_tile::<SessionsState>(&agent.kind, TILE_SIZE)),
        flexible(
            1,
            column()
                .child(headline)
                .child(line)
                .gap(spacing::MICRO)
                .cross_axis(CrossAxisAlignment::Stretch),
        ),
    ])
    .gap(CHIP_GAP);
    let boxed = container(
        SizedBox::<SessionsState>(None, Some(AGENT_ROW_HEIGHT)).child(Padding(
            EdgeInsets::symmetric(PILL_PAD_X, PILL_PAD_Y),
            content,
        )),
    )
    .fill(fill)
    .radius(AGENT_ROW_RADIUS)
    .border(border, HAIRLINE);
    if agent.tab_position.is_none() {
        return Either::Right(boxed);
    }
    let (id, agent) = (id.to_string(), agent.clone());
    Either::Left(
        GestureDetector(boxed)
            .on_tap(move |state: &mut SessionsState| pages::attach_agent(state, &id, &agent)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agents_location_skips_a_missing_space() {
        let mut agent = SessionAgent {
            pane_id: 2,
            tab_position: Some(0),
            space_id: None,
            space_name: Some("api".to_string()),
            tab_name: "shell".to_string(),
            kind: "claude".to_string(),
            name: None,
            display_kind: None,
            status: AgentStatus::Idle,
            title: None,
            summary: None,
            change_seq: 0,
        };
        assert_eq!(agent_location(&agent), "api \u{203a} shell \u{203a} p2");
        agent.space_name = None;
        assert_eq!(agent_location(&agent), "shell \u{203a} p2");
    }

    #[test]
    fn a_detail_takes_only_the_rows_read_for_its_own_session() {
        let rows = [SessionAgent {
            pane_id: 1,
            tab_position: Some(0),
            space_id: None,
            space_name: None,
            tab_name: "work".to_string(),
            kind: "codex".to_string(),
            name: None,
            display_kind: None,
            status: AgentStatus::Working,
            title: None,
            summary: None,
            change_seq: 0,
        }];
        assert_eq!(own_agents((Some("herdr:a"), &rows), "herdr:a").len(), 1);
        assert!(own_agents((Some("tmux:ops"), &rows), "herdr:a").is_empty());
        assert!(own_agents((None, &rows), "herdr:a").is_empty());
    }

    #[test]
    fn a_tabs_pane_count_reads_in_the_singular_for_one() {
        assert_eq!(panes_count(1), "1 pane");
        assert_eq!(panes_count(3), "3 panes");
    }

    #[test]
    fn every_third_metric_splits_into_a_label_and_its_count() {
        assert_eq!(third_stat(ThirdMetric::Clients(2)), ("clients", 2));
        assert_eq!(third_stat(ThirdMetric::Spaces(5)), ("spaces", 5));
        assert_eq!(third_stat(ThirdMetric::TabsSaved(0)), ("tabs saved", 0));
    }

    #[test]
    fn the_pane_state_follows_phase_then_emptiness_then_selection() {
        assert_eq!(pane_state(LoadPhase::Loading, 0, None), PaneState::Loading);
        assert_eq!(
            pane_state(LoadPhase::Loading, 3, Some(1)),
            PaneState::Loading,
            "loading wins over a stale selection"
        );
        assert_eq!(pane_state(LoadPhase::Loaded, 0, None), PaneState::Empty);
        assert_eq!(
            pane_state(LoadPhase::Loaded, 3, None),
            PaneState::NoSelection
        );
        assert_eq!(
            pane_state(LoadPhase::Loaded, 3, Some(2)),
            PaneState::Selected(2)
        );
    }

    #[test]
    fn a_failed_first_load_asks_for_a_selection_rather_than_claiming_emptiness() {
        assert_eq!(
            pane_state(LoadPhase::Failed, 0, None),
            PaneState::NoSelection
        );
        assert_eq!(
            pane_state(LoadPhase::Failed, 2, Some(0)),
            PaneState::Selected(0)
        );
    }

    #[test]
    fn the_body_carries_the_cards_its_session_state_earns() {
        assert_eq!(body_kind(false, true), BodyKind::Resurrect);
        assert_eq!(body_kind(false, false), BodyKind::Resurrect);
        assert_eq!(body_kind(true, false), BodyKind::OverviewOnly);
        assert_eq!(body_kind(true, true), BodyKind::Full);
    }

    #[test]
    fn a_picked_tab_holds_for_its_session_and_drops_on_another_selection() {
        assert_eq!(chosen_tab(Some("zellij:a")), None);
        choose_tab("zellij:a", 2);
        assert_eq!(chosen_tab(Some("zellij:a")), Some(2));
        assert_eq!(chosen_tab(Some("zellij:b")), None);
        assert_eq!(chosen_tab(Some("zellij:a")), None, "dropped, not parked");
        choose_tab("zellij:a", 1);
        assert_eq!(chosen_tab(None), None);
        assert_eq!(chosen_tab(Some("zellij:a")), None);
    }

    #[test]
    fn the_full_band_fits_one_more_pill_per_row() {
        assert_eq!(pills_per_row(true), PILLS_PER_ROW_FULL);
        assert_eq!(pills_per_row(false), PILLS_PER_ROW_COLLAPSED);
    }
}
