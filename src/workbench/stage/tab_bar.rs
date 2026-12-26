//! The 44 px top bar: the sidebar toggle, the session switcher while the sidebar is hidden, the
//! space switcher, the tab chips with "+", the needs-you pill, search and one menu for the session
//! and the pane. Commands run through the registry.

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::text::{FontWeight, TextOverflow};
use frust::authoring::{Rect, Size};
use frust::{
    AnyView, ConstrainedBox, CrossAxisAlignment, EdgeInsets, GestureDetector, GetUntracked,
    IconSource, Padding, PopResult, SizedBox, View, any, column, container, divider, icon, icons,
    row, scroll_view, semantics, text,
};
use frust_glyph::{
    BadgeVariant, MenuEntry, menu_header, menu_item, menu_item_danger, menu_separator,
    show_glyph_menu, status_dot, tab_chip, tab_chips,
};

use crate::AppState;
use crate::features::attention::di::needs_you_pill;
use crate::features::sessions::di::NavigatorActions;
use crate::features::settings::domain::entities::RailState;
use crate::features::terminal::di::{
    TerminalChrome, TerminalCommand, open_create_space_dialog, open_rename_space_dialog,
    run_terminal_command, switch_space,
};
use crate::ui::agent_marks::status_dot as agent_dot;
use crate::ui::backend_header::backend_header;
use crate::ui::feedback;
use crate::ui::list_row::list_row;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::popover::{SheetHandle, show_popover};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

use super::super::commands::{CommandContext, CommandId, Runner, command};
use super::super::navigator::source::NavigatorSource;
use super::super::session_info::InfoAnchor;
use super::super::shell::{hold_popover, is_current_source};
use super::super::sidebar::view::{SidebarActions, live_actions, live_model, session_row};
use super::{AnchorProbe, StageEnv};

pub const HIDE_SIDEBAR_LABEL: &str = "Hide sidebar";
pub const SHOW_SIDEBAR_LABEL: &str = "Show sidebar";
pub const NEW_TAB_LABEL: &str = "New tab";
pub const SEARCH_LABEL: &str = "Go to session, tab or pane";
pub const ACTIONS_LABEL: &str = "Session and pane actions";
pub const NEW_SPACE: &str = "New space";
pub const RENAME_SPACE: &str = "Rename space";
pub const MENU_CLIENTS: &str = "Clients";
pub const MENU_RENAME: &str = "Rename";
pub const MENU_DETACH: &str = "Detach";
pub const MENU_KILL: &str = "Kill session";
pub const MENU_RENAME_TAB: &str = "Rename tab";
pub const MENU_KEY_BAR: &str = "Key bar";
const BAR_HEIGHT: f64 = 44.0;
const TOOL_BOX: f64 = 44.0;
const TOOL_MARK: f64 = 17.0;
const SIDEBAR_MARK: f64 = 18.0;
const SWITCHER_HEIGHT: f64 = 32.0;
const SWITCHER_RADIUS: f64 = 8.0;
const SWITCHER_NAME_WIDTH: f64 = 140.0;
const SWITCHER_SIZE: f32 = 13.0;
/// The sidebar's own header height.
const SWITCHER_HEADER_HEIGHT: f64 = 28.0;
const CHEVRON_SIZE: f64 = 10.0;
const ROW_HEIGHT: f64 = 44.0;

const SIDEBAR_ICON: IconSource = IconSource {
    d: "M 3 4 H 21 V 6 H 3 Z M 3 18 H 21 V 20 H 3 Z M 3 6 H 5 V 18 H 3 Z \
        M 19 6 H 21 V 18 H 19 Z M 8.2 6 H 10 V 18 H 8.2 Z",
    design: 24.0,
};

const CHEVRON_DOWN: IconSource = IconSource {
    d: "M 12 15.4 L 6 9.4 L 7.4 8 L 12 12.6 L 16.6 8 L 18 9.4 Z",
    design: 24.0,
};

/// The pane section's rows, the destructive one last.
const PANE_ROWS: [(CommandId, &str); 6] = [
    (CommandId::SplitRight, "Split right"),
    (CommandId::SplitDown, "Split down"),
    (CommandId::ZoomPane, "Zoom"),
    (CommandId::FloatPane, "Float"),
    (CommandId::NextPane, "Next pane"),
    (CommandId::ClosePane, "Close pane"),
];

/// What a menu row does when chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarAction {
    Run(CommandId),
    Kill,
}

pub fn tab_bar(env: &StageEnv<'_>, chrome: &TerminalChrome) -> impl View<AppState> + use<> {
    let hidden = env.rail == RailState::Hidden;
    let mut bar = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(sidebar_toggle(env));
    if hidden {
        bar = bar
            .child(session_switcher(env, chrome))
            .child(SizedBox::<AppState>(Some(spacing::SM), None));
    }
    if let Some(space) = chrome.spaces.iter().find(|space| space.selected) {
        bar = bar
            .child(space_switcher(env, chrome, &space.name))
            .child(SizedBox::<AppState>(Some(spacing::SM), None));
    }
    bar = bar.flex(1, chips(env, chrome));
    if hidden {
        let anchor = Rc::new(Cell::new(Rect::ZERO));
        let (at, open) = (Rc::clone(&anchor), Rc::clone(&env.open_needs_you));
        if let Some(pill) = needs_you_pill(env.waiting, true, move |state: &mut AppState| {
            open(state, at.get())
        }) {
            bar = bar.child(AnchorProbe {
                child: pill,
                anchor,
            });
        }
    }
    bar.child(search_button(env))
        .child(actions_button(env, chrome))
        .child(SizedBox::<AppState>(Some(spacing::SM), None))
}

/// The bar with no session attached: only what works without one.
pub fn empty_tab_bar(env: &StageEnv<'_>) -> impl View<AppState> + use<> {
    row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(sidebar_toggle(env))
        .flex(1, SizedBox::<AppState>(Some(0.0), Some(0.0)))
        .child(search_button(env))
        .child(SizedBox::<AppState>(Some(spacing::SM), None))
}

pub(super) fn sidebar_toggle(env: &StageEnv<'_>) -> impl View<AppState> + use<> {
    let label = if env.rail == RailState::Hidden {
        SHOW_SIDEBAR_LABEL
    } else {
        HIDE_SIDEBAR_LABEL
    };
    let runner = Rc::clone(env.runner);
    icon_button(SIDEBAR_ICON, label, move |_state: &mut AppState| {
        runner.run(CommandId::ToggleSidebar);
    })
    .ink(env.colors.fg_dim)
    .icon_size(SIDEBAR_MARK)
    .box_size(Size::new(TOOL_BOX, BAR_HEIGHT))
}

/// The session's name, or the attached id's name part before the terminal reports one.
fn session_name(chrome: &TerminalChrome) -> String {
    chrome.crumbs.first().cloned().unwrap_or_else(|| {
        let view = NavigatorSource::current().and_then(|source| source.attached.get_untracked());
        view.map_or_else(String::new, |view| match view.session_id.split_once(':') {
            Some((_, name)) => name.to_string(),
            None => view.session_id,
        })
    })
}

/// A `name` and a chevron that opens a popover below itself.
fn switcher_button<F: Fn(&mut AppState, Rect) + 'static>(
    colors: &Palette,
    name: &str,
    label: String,
    on_open: F,
) -> impl View<AppState> + use<F> {
    let theme = active_theme();
    let style = inked(&theme.type_scale.label_medium, colors.fg)
        .with_size(SWITCHER_SIZE)
        .with_weight(FontWeight::MEDIUM);
    let face = row::<AppState>()
        .child(
            ConstrainedBox().max_width(SWITCHER_NAME_WIDTH).child(
                text(name.to_string())
                    .style(style)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            ),
        )
        .child(SizedBox::<AppState>(Some(spacing::SM), None))
        .child(icon(CHEVRON_DOWN).size(CHEVRON_SIZE).color(colors.fg_muted))
        .cross_axis(CrossAxisAlignment::Center);
    let chip = container(
        SizedBox::<AppState>(None, Some(SWITCHER_HEIGHT))
            .child(Padding(EdgeInsets::symmetric(spacing::MD, 0.0), face)),
    )
    .fill(colors.raised)
    .radius(SWITCHER_RADIUS);
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let at = Rc::clone(&anchor);
    let press = GestureDetector(Padding(
        EdgeInsets::symmetric(0.0, (BAR_HEIGHT - SWITCHER_HEIGHT) / 2.0),
        chip,
    ))
    .on_tap(move |state: &mut AppState| on_open(state, at.get()));
    AnchorProbe {
        child: semantics(press).button().label(label),
        anchor,
    }
}

fn session_switcher(env: &StageEnv<'_>, chrome: &TerminalChrome) -> impl View<AppState> + use<> {
    let name = session_name(chrome);
    let label = format!("Session {name} on {}. Switch session", env.server);
    let actions = Rc::new(live_actions(env.nav, env.inner, env.source));
    let source = Rc::clone(env.source);
    switcher_button(env.colors, &name, label, move |state, anchor| {
        open_sessions(state, anchor, &source, &actions);
    })
}

/// The sidebar's session groups in a popover.
fn open_sessions(
    state: &mut AppState,
    anchor: Rect,
    source: &Rc<NavigatorSource>,
    actions: &Rc<SidebarActions<AppState>>,
) {
    let (source, actions) = (Rc::clone(source), Rc::clone(actions));
    let popover = show_popover(&state.overlays, anchor, move |popover| {
        if !is_current_source(&source) {
            return any(SizedBox::<AppState>(Some(0.0), Some(0.0)));
        }
        let colors = Palette::from_theme(&active_theme());
        let actions = closing_actions(popover, &actions);
        let mut rows: Vec<AnyView<AppState>> = Vec::new();
        for group in live_model(&source).iter().flat_map(|model| &model.groups) {
            rows.push(any(backend_header(
                group.backend.into(),
                SWITCHER_HEADER_HEIGHT,
                spacing::MD,
                &colors,
            )));
            for entry in &group.entries {
                rows.push(any(session_row(entry, &actions, &colors)));
            }
        }
        any(scroll_view(
            column::<AppState>()
                .children(rows)
                .cross_axis(CrossAxisAlignment::Stretch),
        )
        .shrink_wrap(true))
    });
    hold_popover(move || {
        popover.close();
    });
}

/// The sidebar's actions for a row inside `popover`: an attach closes it. A held row does nothing,
/// as a sheet opened over a leaving popover would be popped in its place.
fn closing_actions(
    popover: &SheetHandle,
    base: &Rc<SidebarActions<AppState>>,
) -> SidebarActions<AppState> {
    let (attach, popover) = (Rc::clone(&base.attach), popover.clone());
    SidebarActions {
        open_server_menu: Rc::clone(&base.open_server_menu),
        open_session_info: Rc::new(|_: &mut AppState, _, _: &str| {}),
        attach: Rc::new(move |state: &mut AppState, id: &str| {
            attach(state, id);
            popover.close();
        }),
        open_new_session: Rc::clone(&base.open_new_session),
        open_settings: Rc::clone(&base.open_settings),
        open_monitor: Rc::clone(&base.open_monitor),
        open_agent: Rc::clone(&base.open_agent),
        switch_server: Rc::clone(&base.switch_server),
    }
}

fn space_switcher(
    env: &StageEnv<'_>,
    chrome: &TerminalChrome,
    selected: &str,
) -> impl View<AppState> + use<> {
    let label = format!("Space {selected}. Switch space");
    let spaces: Vec<(String, String, bool)> = chrome
        .spaces
        .iter()
        .map(|space| (space.id.clone(), space.name.clone(), space.selected))
        .collect();
    let read_only = chrome.read_only;
    switcher_button(env.colors, selected, label, move |state, anchor| {
        let spaces = spaces.clone();
        show_popover(&state.overlays, anchor, move |popover| {
            space_rows(popover, &spaces, read_only)
        });
    })
}

fn space_rows(
    popover: &SheetHandle,
    spaces: &[(String, String, bool)],
    read_only: bool,
) -> impl View<AppState> + use<> {
    let colors = Palette::from_theme(&active_theme());
    let then = |name: &str, run: Rc<dyn Fn()>| {
        let popover = popover.clone();
        list_row(name.to_string())
            .height(ROW_HEIGHT)
            .on_press(move |_: &mut AppState| {
                let run = Rc::clone(&run);
                popover.close_then(move || run());
            })
    };
    let rows: Vec<_> = spaces
        .iter()
        .map(|(id, name, selected)| {
            let (id, selected) = (id.clone(), *selected);
            then(
                name,
                Rc::new(move || {
                    if !selected {
                        feedback::tick();
                        switch_space(&id);
                    }
                }),
            )
            .selected(selected)
        })
        .collect();
    let mut mutations = Vec::new();
    if !read_only {
        mutations.push(then(
            NEW_SPACE,
            Rc::new(|| {
                open_create_space_dialog();
            }),
        ));
        if let Some((id, name, _)) = spaces.iter().find(|(_, _, selected)| *selected) {
            let (id, name) = (id.clone(), name.clone());
            mutations.push(then(
                RENAME_SPACE,
                Rc::new(move || {
                    open_rename_space_dialog(&id, &name);
                }),
            ));
        }
    }
    let rule = (!mutations.is_empty()).then(|| {
        Padding(
            EdgeInsets::symmetric(spacing::SM, spacing::XS),
            divider(colors.rule),
        )
    });
    scroll_view(
        column::<AppState>()
            .children(rows)
            .children(rule)
            .children(mutations)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
    .shrink_wrap(true)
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

fn search_button(env: &StageEnv<'_>) -> impl View<AppState> + use<> {
    let runner = Rc::clone(env.runner);
    icon_button(icons::SEARCH, SEARCH_LABEL, move |_state: &mut AppState| {
        runner.run(CommandId::GoToAnything);
    })
    .ink(env.colors.fg_dim)
    .icon_size(TOOL_MARK)
    .box_size(Size::new(TOOL_BOX, BAR_HEIGHT))
}

/// The menu's rows that may run now, a header ahead of each section; `None` marks a row that is
/// not chosen. A choice answers with the row's position here.
pub fn menu_entries(
    runner: &Runner,
    ctx: &CommandContext,
    session: &str,
    pane: Option<&str>,
    can_kill: bool,
) -> Vec<(Option<BarAction>, MenuEntry)> {
    let entry = |id: CommandId, label: &str, danger: bool| {
        if !runner.enabled_in(id, ctx) {
            return None;
        }
        let entry = if danger {
            menu_item_danger(label)
        } else {
            menu_item(label)
        };
        let chord = command(id)
            .and_then(|command| command.chord)
            .and_then(|chord| frust::Chord::parse(chord).ok());
        let entry = match chord {
            Some(chord) => entry.shortcut(chord.display()),
            None => entry,
        };
        Some((Some(BarAction::Run(id)), entry))
    };
    let mut rows = vec![(None, menu_header(format!("SESSION \u{b7} {session}")))];
    rows.extend(entry(CommandId::Inspector, MENU_CLIENTS, false));
    rows.extend(entry(CommandId::RenameSession, MENU_RENAME, false));
    rows.extend(entry(CommandId::Detach, MENU_DETACH, false));
    if can_kill {
        rows.push((Some(BarAction::Kill), menu_item_danger(MENU_KILL)));
    }
    let title = match pane {
        Some(pane) => format!("PANE \u{b7} {pane}"),
        None => "PANE".to_string(),
    };
    rows.push((None, menu_header(title)));
    rows.extend(
        PANE_ROWS
            .iter()
            .filter_map(|&(id, label)| entry(id, label, id == CommandId::ClosePane)),
    );
    rows.push((None, menu_separator()));
    rows.extend(entry(CommandId::RenameTab, MENU_RENAME_TAB, false));
    rows.extend(entry(CommandId::Immersive, "Immersive", false));
    rows.extend(entry(CommandId::ToggleKeyBar, MENU_KEY_BAR, false));
    rows
}

/// The attached view's title for the pane at the one-based `ordinal` of its active tab.
fn pane_title(ordinal: Option<usize>) -> Option<String> {
    let view = NavigatorSource::current()?.attached.get_untracked()?;
    let tab = view.tabs.into_iter().find(|tab| tab.is_active)?;
    tab.pane_titles.into_iter().nth(ordinal?.checked_sub(1)?)
}

fn actions_button(env: &StageEnv<'_>, chrome: &TerminalChrome) -> impl View<AppState> + use<> {
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let at = Rc::clone(&anchor);
    let runner = Rc::clone(env.runner);
    let kill = Rc::new(live_kill(env));
    let session = session_name(chrome);
    let ordinal = chrome.pane_ordinal;
    // A backend with spaces refuses a kill.
    let killable = !chrome.read_only && chrome.spaces.is_empty();
    let button = icon_button(
        icons::MORE_HORIZ,
        ACTIONS_LABEL,
        move |state: &mut AppState| {
            let rows = menu_entries(
                &runner,
                &runner.context(),
                &session,
                pane_title(ordinal).as_deref(),
                killable,
            );
            open_menu(state, at.get(), rows, &runner, &kill);
        },
    )
    .ink(env.colors.fg_dim)
    .icon_size(TOOL_MARK)
    .box_size(Size::new(TOOL_BOX, BAR_HEIGHT));
    AnchorProbe {
        child: button,
        anchor,
    }
}

/// The sidebar's kill confirmation for the attached session.
fn live_kill(env: &StageEnv<'_>) -> impl Fn(&mut AppState) + 'static {
    let actions = NavigatorActions::new(env.inner, env.source.sessions().controller);
    let source = Rc::clone(env.source);
    // The menu that calls this can outlive the frame.
    move |state: &mut AppState| {
        if is_current_source(&source)
            && let Some(view) = source.attached.get_untracked()
        {
            actions.open_kill_dialog(state, &view.session_id);
        }
    }
}

fn open_menu(
    state: &mut AppState,
    anchor: Rect,
    rows: Vec<(Option<BarAction>, MenuEntry)>,
    runner: &Rc<Runner>,
    kill: &Rc<impl Fn(&mut AppState) + 'static>,
) {
    let (actions, entries): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let (runner, kill) = (Rc::clone(runner), Rc::clone(kill));
    show_glyph_menu(
        &state.overlays,
        anchor,
        move || entries.clone(),
        move |state: &mut AppState, result: PopResult| {
            let chosen = result.take::<usize>();
            match chosen.and_then(|at| actions.get(at).copied().flatten()) {
                Some(BarAction::Run(CommandId::Inspector)) => {
                    runner.show_session_info(InfoAnchor::Button(anchor));
                }
                Some(BarAction::Run(id)) => {
                    runner.run(id);
                }
                Some(BarAction::Kill) => kill(state),
                None => {}
            }
        },
    );
}
