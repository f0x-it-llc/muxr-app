//! The 40 px tab bar: the rail button, the breadcrumb while the navigator is not expanded, the
//! tab chips with "+", a view-only tag, and the tools. Every tool runs a registry command, so a
//! tool whose command is not enabled dims and does nothing.

use std::cell::Cell;
use std::rc::Rc;

use frust::Get;
use frust::authoring::{Rect, Role, Size};
use frust::{
    CrossAxisAlignment, EdgeInsets, GestureDetector, IconSource, Padding, PopResult, SizedBox,
    View, any, container, icons, row, semantics, text,
};
use frust_glyph::{
    BadgeVariant, MenuEntry, glyph_kbd_for, menu_item, show_glyph_menu, status_dot, tab_chip,
    tab_chips, tag, tooltip,
};

use crate::AppState;
use crate::features::settings::domain::entities::RailState;
use crate::features::terminal::di::{TerminalChrome, TerminalCommand, run_terminal_command};
use crate::ui::agent_marks::status_dot as agent_dot;
use crate::ui::feedback;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::super::commands::{CommandContext, CommandId, Runner, command};
use super::{AnchorProbe, StageEnv};

pub const COLLAPSE_LABEL: &str = "Collapse navigator";
pub const SHOW_RAIL_LABEL: &str = "Show rail";
pub const NEW_TAB_LABEL: &str = "New tab";
pub const MORE_LABEL: &str = "More pane actions";
pub const VIEW_ONLY_TAG: &str = "view only";
pub const GO_TO_HINT: &str = "go to\u{2026}";
pub const MENU_RENAME_TAB: &str = "Rename tab";
const BAR_HEIGHT: f64 = 40.0;
const RAIL_BUTTON_WIDTH: f64 = 44.0;
const TOOL_BOX: f64 = 36.0;
const TOOL_MARK: f64 = 16.0;
const CRUMB_SEPARATOR: &str = "\u{203a}";

/// Menu rows after the folded tools: id, the row's label.
const MENU: [(CommandId, &str); 7] = [
    (CommandId::FloatPane, "Float pane"),
    (CommandId::NextPane, "Next pane"),
    (CommandId::ClosePane, "Close pane"),
    (CommandId::RenameTab, MENU_RENAME_TAB),
    (CommandId::Detach, "Detach session"),
    (CommandId::RenameSession, "Rename session"),
    (CommandId::Immersive, "Immersive"),
];

const FOLDED: [(CommandId, &str); 3] = [
    (CommandId::SplitRight, "Split right"),
    (CommandId::SplitDown, "Split down"),
    (CommandId::ZoomPane, "Zoom pane"),
];

pub fn tab_bar(env: &StageEnv<'_>, chrome: &TerminalChrome) -> impl View<AppState> + use<> {
    let compact = super::is_compact(env.stage_width);
    let mut bar = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(rail_button(env));
    if env.rail != RailState::Expanded {
        bar = bar.child(crumb(env, chrome));
    }
    bar = bar.flex(1, chips(env, chrome));
    if chrome.read_only {
        bar = bar
            .child(tag::<AppState>(VIEW_ONLY_TAG))
            .child(SizedBox::<AppState>(Some(spacing::SM), None));
    }
    for tool_view in tools(env, compact) {
        bar = bar.child(tool_view);
    }
    bar.child(go_to(env, compact))
        .child(SizedBox::<AppState>(Some(spacing::SM), None))
}

fn rail_button(env: &StageEnv<'_>) -> impl View<AppState> + use<> {
    let expanded = env.rail == RailState::Expanded;
    let (mark, label) = if expanded {
        (icons::CHEVRON_LEFT, COLLAPSE_LABEL)
    } else {
        (icons::CHEVRON_RIGHT, SHOW_RAIL_LABEL)
    };
    let runner = Rc::clone(env.runner);
    SizedBox::<AppState>(Some(RAIL_BUTTON_WIDTH), Some(BAR_HEIGHT)).child(
        icon_button(mark, label, move |_state: &mut AppState| {
            runner.run(CommandId::ToggleNavigator);
        })
        .ink(env.colors.fg_dim)
        .icon_size(18.0)
        .box_size(Size::new(RAIL_BUTTON_WIDTH, BAR_HEIGHT)),
    )
}

/// `server › session`: the navigator's header is gone, so the bar says where the tabs are.
pub fn crumb_text(server: &str, chrome: &TerminalChrome) -> String {
    match chrome.crumbs.first() {
        Some(session) => format!("{server} {CRUMB_SEPARATOR} {session}"),
        None => server.to_string(),
    }
}

fn crumb(env: &StageEnv<'_>, chrome: &TerminalChrome) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let line = crumb_text(env.server, chrome);
    Padding(
        EdgeInsets::symmetric(spacing::BASE, 0.0),
        semantics(text(line.clone()).style(inked(&theme.type_scale.label_medium, env.colors.fg)))
            .label(line),
    )
}

fn chips(env: &StageEnv<'_>, chrome: &TerminalChrome) -> impl View<AppState> + use<> {
    let items: Vec<_> = chrome
        .tabs
        .iter()
        .map(|chip| {
            let item = tab_chip::<AppState>(chip.name.clone()).closable(false);
            match (chip.worst_agent_status, chip.has_bell) {
                (Some(status), _) => {
                    item.status(semantics(agent_dot::<AppState>(status)).label(status.label()))
                }
                (None, true) => {
                    item.status(semantics(status_dot(BadgeVariant::Warning)).label("bell"))
                }
                (None, false) => item,
            }
        })
        .collect();
    let numbers: Vec<u32> = chrome.tabs.iter().map(|chip| chip.index).collect();
    let selected = chrome.tabs.iter().position(|chip| chip.active);
    let mut strip = tab_chips(items)
        .selected(selected)
        .show_index(true)
        .height(BAR_HEIGHT)
        .on_select(move |_state: &mut AppState, at: usize| {
            if let Some(number) = numbers.get(at) {
                if selected != Some(at) {
                    feedback::tick();
                }
                run_terminal_command(TerminalCommand::GoToTabIndex(*number));
            }
        });
    if !chrome.read_only {
        let runner = Rc::clone(env.runner);
        strip = strip.trailing_action(
            icon_button(icons::ADD, NEW_TAB_LABEL, move |_state: &mut AppState| {
                runner.run(CommandId::NewTab);
            })
            .ink(env.colors.fg_dim)
            .icon_size(14.0)
            .box_size(Size::new(TOOL_BOX, BAR_HEIGHT)),
        );
    }
    strip
}

fn tools(env: &StageEnv<'_>, compact: bool) -> Vec<frust::AnyView<AppState>> {
    let ctx = env.runner.context();
    let enabled = |id| env.runner.enabled_in(id, &ctx);
    let inspector = env.runner.ui().inspector_open.get();
    let mut views = Vec::new();
    if !compact {
        for (id, mark) in [
            (CommandId::SplitRight, icons::ARROW_FORWARD),
            (CommandId::SplitDown, icons::ARROW_DOWNWARD),
            (CommandId::ZoomPane, icons::FULLSCREEN_EXPAND),
        ] {
            views.push(any(tool(env, id, mark, enabled(id), false)));
        }
    }
    views.push(any(more_button(env, ctx, compact)));
    views.push(any(tool(
        env,
        CommandId::Inspector,
        icons::INFO,
        enabled(CommandId::Inspector),
        inspector,
    )));
    views
}

fn tool(
    env: &StageEnv<'_>,
    id: CommandId,
    mark: IconSource,
    enabled: bool,
    selected: bool,
) -> impl View<AppState> + use<> {
    let label = command(id).map_or("", |command| command.label);
    let runner = Rc::clone(env.runner);
    let (ink, fill) = tool_colors(env.colors, enabled, selected);
    tooltip(
        icon_button(mark, label, move |_state: &mut AppState| {
            if enabled {
                runner.run(id);
            }
        })
        .ink(ink)
        .fill(fill)
        .icon_size(TOOL_MARK)
        .box_size(Size::new(TOOL_BOX, TOOL_BOX))
        .radius(super::CONTROL_RADIUS),
        label,
    )
}

fn tool_colors(
    colors: &Palette,
    enabled: bool,
    selected: bool,
) -> (frust::authoring::Color, frust::authoring::Color) {
    match (enabled, selected) {
        (false, _) => (colors.fg_faintest, frust::authoring::Color::TRANSPARENT),
        (true, true) => (colors.on_selected, colors.selected),
        (true, false) => (colors.fg_dim, frust::authoring::Color::TRANSPARENT),
    }
}

/// The menu rows that may run now, in order, each with the command it carries out.
pub fn more_entries(ctx: &CommandContext, compact: bool) -> Vec<(CommandId, MenuEntry)> {
    let folded: &[(CommandId, &str)] = if compact { &FOLDED } else { &[] };
    folded
        .iter()
        .chain(MENU.iter())
        .filter_map(|&(id, label)| {
            let command = command(id)?;
            (command.enabled)(ctx).then(|| {
                let entry = menu_item(label);
                match command
                    .chord
                    .and_then(|chord| frust::Chord::parse(chord).ok())
                {
                    Some(chord) => (id, entry.shortcut(chord.display())),
                    None => (id, entry),
                }
            })
        })
        .collect()
}

fn more_button(
    env: &StageEnv<'_>,
    ctx: CommandContext,
    compact: bool,
) -> impl View<AppState> + use<> {
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let at = Rc::clone(&anchor);
    let runner = Rc::clone(env.runner);
    let (ink, fill) = tool_colors(env.colors, true, false);
    let button = tooltip(
        icon_button(
            icons::MORE_HORIZ,
            MORE_LABEL,
            move |state: &mut AppState| {
                open_more_menu(state, &runner, ctx, compact, at.get());
            },
        )
        .ink(ink)
        .fill(fill)
        .icon_size(TOOL_MARK)
        .box_size(Size::new(TOOL_BOX, TOOL_BOX))
        .radius(super::CONTROL_RADIUS),
        MORE_LABEL,
    );
    AnchorProbe {
        child: button,
        anchor,
    }
}

fn open_more_menu(
    state: &mut AppState,
    runner: &Rc<Runner>,
    ctx: CommandContext,
    compact: bool,
    anchor: Rect,
) {
    if more_entries(&ctx, compact).is_empty() {
        return;
    }
    let runner = Rc::clone(runner);
    show_glyph_menu(
        &state.overlays,
        anchor,
        move || {
            more_entries(&ctx, compact)
                .into_iter()
                .map(|(_, entry)| entry)
                .collect()
        },
        move |_state: &mut AppState, result: PopResult| {
            let chosen = result.take::<usize>();
            let rows = more_entries(&ctx, compact);
            if let Some((id, _)) = chosen.and_then(|at| rows.get(at)) {
                runner.run(*id);
            }
        },
    );
}

fn go_to(env: &StageEnv<'_>, compact: bool) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let label = command(CommandId::GoToAnything).map_or("", |command| command.label);
    let mut content = row::<AppState>().cross_axis(CrossAxisAlignment::Center);
    if !compact {
        content = content
            .child(text(GO_TO_HINT).style(inked(&theme.type_scale.label_small, env.colors.fg_dim)))
            .child(SizedBox::<AppState>(Some(spacing::XS), None));
    }
    if let Some(chord) = command(CommandId::GoToAnything)
        .and_then(|command| command.chord)
        .and_then(|chord| frust::Chord::parse(chord).ok())
    {
        content = content.child(glyph_kbd_for(&chord));
    }
    let runner = Rc::clone(env.runner);
    let press = GestureDetector(
        container(Padding(EdgeInsets::symmetric(spacing::MD, 5.0), content))
            .border(env.colors.hairline_strong, 1.0)
            .radius(super::CONTROL_RADIUS),
    )
    .on_tap(move |_state: &mut AppState| {
        runner.run(CommandId::GoToAnything);
    });
    semantics(press).label(label).role(Role::Button)
}
