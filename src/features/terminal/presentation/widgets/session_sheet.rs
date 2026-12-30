//! The session sheet: spaces, tabs, the current tab's pane map and the pane actions.
//! A root overlay page that can outlive the terminal, so every read and press checks it is alive.

use std::cell::Cell;
use std::sync::Arc;

use frust::authoring::Color;
use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    AnyView, CrossAxisAlignment, GestureDetector, Get, GetUntracked, IconSource, RwSignal, Set,
    SizedBox, WindowMetrics, any, column, container, icon, icons, row, semantics, spawn_local,
    text, use_context,
};
use frust_glyph::{
    BadgeVariant, SelectionTone, TabChip as ChipItem, TabChipsView, section_header, status_dot,
    tab_chip, tab_chips,
};

use crate::AppState;
use crate::connection::host_of;
use crate::features::sessions::di::NavigatorActions;
use crate::features::sessions::domain::entities::{PaneRect, PaneSummary, SessionClient};
use crate::features::terminal::domain::entities::{
    AgentStatus, PaneEntry, SplitDirection, TabChip,
};
use crate::responsive::Responsive;
use crate::ui::agent_marks::{self, status_tone};
use crate::ui::feedback;
use crate::ui::list_row::list_row;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;

use super::super::keyrail::MUX_PANES;
use super::super::pages::Actions;
use super::session_sheet_more::{clients_page, more_page};
use super::util::{sized, stretch_column};

const CHIP_HEIGHT: f64 = 44.0;
const PANE_ROW_HEIGHT: f64 = 52.0;
const MAP_HEIGHT: f64 = 150.0;
const MORE_ROW_HEIGHT: f64 = 48.0;
const CELL_HEIGHT: f64 = 60.0;
const CELL_RADIUS: f64 = 12.0;
const CELL_ICON: f64 = 18.0;
const CELL_WORD: f32 = 11.0;
const TRAILING_SIZE: f32 = 12.0;

const SPACE_TITLE: &str = "Space";
const TABS_TITLE: &str = "Tabs";
const ACTIONS_TITLE: &str = "Actions";
const ADD_SPACE_CHIP: &str = "+ space";
const BELL_LABEL: &str = "bell";
const SPLIT_RIGHT_WORD: &str = "split right";
const SPLIT_DOWN_WORD: &str = "split down";
const ZOOM_WORD: &str = "zoom";
const NEW_PANE_WORD: &str = "new pane";
const NEW_TAB_WORD: &str = "new tab";
const MORE_ROW: &str = "More: float, rename, detach, close, kill";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SheetPage {
    Main,
    More,
    Clients,
}

/// What one open sheet holds: its handle, the page it shows and the clients fetched at open.
#[derive(Clone)]
pub(super) struct SheetView {
    pub sheet: SheetHandle,
    pub page: RwSignal<SheetPage>,
    pub clients: RwSignal<Option<Vec<SessionClient>>>,
    /// The overlay depth under the sheet, which a dialog it opens sits on.
    pub depth: usize,
}

/// A dialog the sheet opened and that may still be up.
#[derive(Clone, Copy)]
struct SheetDialog {
    /// Which terminal it belongs to; a remount of the page keeps its controller.
    owner: usize,
    depth: usize,
    seen: bool,
}

thread_local! {
    static DIALOG: Cell<Option<SheetDialog>> = const { Cell::new(None) };
}

fn owner_of(actions: &Actions) -> usize {
    Arc::as_ptr(&actions.controller) as usize
}

/// Closes what the sheet's dialog left over the terminal once the window is no longer Compact.
/// The terminal page calls this from every build.
pub(crate) fn close_dialogs_off_compact(actions: &Actions, tablet: bool) {
    let Some(dialog) = DIALOG.get() else {
        return;
    };
    let depth = actions.overlays.depth();
    let up = depth > dialog.depth;
    if dialog.owner != owner_of(actions) || (!up && dialog.seen) {
        DIALOG.set(None);
    } else if up && tablet {
        DIALOG.set(None);
        let overlays = actions.overlays.clone();
        spawn_local(async move {
            for _ in dialog.depth..depth {
                overlays.pop();
            }
        });
    } else if up {
        DIALOG.set(Some(SheetDialog {
            seen: true,
            ..dialog
        }));
    }
}

pub(super) struct PaneFacts {
    pub id: u32,
    pub is_plugin: bool,
    pub title: String,
    pub cwd: String,
    pub agent: Option<AgentStatus>,
    pub selected: bool,
    /// The pane's place in the tab's tiled area; `None` for a floating or plugin pane.
    pub rect: Option<PaneRect>,
}

pub(super) struct SheetFacts {
    pub session_name: String,
    pub backend: &'static str,
    pub host: Option<String>,
    pub clients: Option<Vec<SessionClient>>,
    pub has_spaces: bool,
    /// `(id, name, selected)`.
    pub spaces: Vec<(String, String, bool)>,
    pub tabs: Vec<TabChip>,
    pub tab_keys: Vec<String>,
    pub current_tab: Option<usize>,
    pub tab_id: Option<u64>,
    pub panes: Vec<PaneFacts>,
    pub read_only: bool,
    pub pane_attached: bool,
    pub can_split: bool,
}

impl SheetFacts {
    /// Tracked reads: a layout poll, an agent event or a capability change rebuilds the sheet.
    fn read(actions: &Actions, view: &SheetView) -> Self {
        let controller = &actions.controller;
        let session = controller.session_id().unwrap_or_default();
        let tabs = controller.tabs.get();
        let active = controller.active_tab.get();
        let current_tab = tabs.iter().position(|tab| tab.key == active);
        let front = controller.pane_in_front();
        let panes = current_tab.map_or_else(Vec::new, |at| {
            let rects = tiled_rects(&tabs[at].panes);
            tabs[at]
                .panes
                .iter()
                .zip(rects)
                .map(|(pane, rect)| pane_facts(pane, front.as_ref(), rect))
                .collect()
        });
        let server = actions.connection.server_info.get();
        SheetFacts {
            session_name: controller
                .session_name
                .get()
                .unwrap_or_else(|| session.clone()),
            backend: backend_name(&session),
            host: server
                .as_ref()
                .map(|info| host_of(&info.endpoint).to_string()),
            clients: view.clients.try_get().flatten(),
            has_spaces: controller.has_spaces(),
            spaces: controller
                .spaces
                .get()
                .into_iter()
                .map(|space| (space.id, space.name, space.selected))
                .collect(),
            tabs: controller.tab_chips(),
            tab_keys: tabs.iter().map(|tab| tab.key.clone()).collect(),
            current_tab,
            tab_id: current_tab.map(|at| tabs[at].tab_id),
            panes,
            read_only: actions.read_only(),
            pane_attached: controller.is_pane_attached(),
            can_split: controller.can_split(server.as_ref()),
        }
    }

    pub fn current_tab_name(&self) -> Option<&str> {
        self.current_tab
            .and_then(|at| self.tabs.get(at))
            .map(|tab| tab.name.as_str())
    }

    pub fn front_pane(&self) -> Option<&PaneFacts> {
        self.panes.iter().find(|pane| pane.selected)
    }

    fn sub_line(&self) -> String {
        let mut parts = vec![self.backend.to_string()];
        parts.extend(self.host.clone());
        parts.extend(self.clients.as_ref().map(|clients| match clients.len() {
            1 => "1 client".to_string(),
            n => format!("{n} clients"),
        }));
        parts.join(" \u{b7} ")
    }
}

/// Each tiled pane's place as fractions of the box the tiled panes cover together.
fn tiled_rects(panes: &[PaneEntry]) -> Vec<Option<PaneRect>> {
    let tiled =
        |pane: &&PaneEntry| !pane.is_plugin && !pane.floating && pane.rows > 0 && pane.cols > 0;
    let edge = |pick: fn(&PaneEntry) -> u64, max: bool| {
        let ends = panes.iter().filter(tiled).map(pick);
        if max { ends.max() } else { ends.min() }.unwrap_or(0)
    };
    let (left, top) = (
        edge(|p| u64::from(p.x), false),
        edge(|p| u64::from(p.y), false),
    );
    let right = edge(|p| u64::from(p.x) + u64::from(p.cols), true);
    let bottom = edge(|p| u64::from(p.y) + u64::from(p.rows), true);
    let (width, height) = ((right - left) as f32, (bottom - top) as f32);
    panes
        .iter()
        .map(|pane| {
            (tiled(&pane) && width > 0.0 && height > 0.0).then(|| PaneRect {
                x: (u64::from(pane.x) - left) as f32 / width,
                y: (u64::from(pane.y) - top) as f32 / height,
                w: pane.cols as f32 / width,
                h: pane.rows as f32 / height,
            })
        })
        .collect()
}

fn pane_facts(pane: &PaneEntry, front: Option<&PaneEntry>, rect: Option<PaneRect>) -> PaneFacts {
    PaneFacts {
        id: pane.id,
        is_plugin: pane.is_plugin,
        title: pane.title.clone(),
        cwd: pane.cwd.clone(),
        agent: pane.agent.as_ref().map(|agent| agent.status),
        selected: front.is_some_and(|f| f.id == pane.id && f.is_plugin == pane.is_plugin),
        rect,
    }
}

/// Read off the id's `<backend>:<name>` convention; a bare id is zellij's.
fn backend_name(session: &str) -> &'static str {
    match session.split_once(':').map(|(backend, _)| backend) {
        Some("herdr") => "herdr",
        Some("rex") => "rex",
        Some("tmux") => "tmux",
        _ => "zellij",
    }
}

/// The last two components of a working directory; a shorter path is shown whole.
fn cwd_tail(cwd: &str) -> String {
    let parts: Vec<&str> = cwd.split('/').filter(|part| !part.is_empty()).collect();
    match parts.as_slice() {
        [.., parent, last] if parts.len() > 2 => format!("\u{2026}/{parent}/{last}"),
        _ => cwd.to_string(),
    }
}

/// Opens the sheet over the terminal behind `actions`, refreshing the layout without waiting.
pub(crate) fn show_session_sheet(actions: &Actions) {
    let page = RwSignal::new(SheetPage::Main);
    let clients: RwSignal<Option<Vec<SessionClient>>> = RwSignal::new(None);
    let body_actions = actions.clone();
    let depth = actions.overlays.depth();
    DIALOG.set(None);
    show_scroll_sheet(&actions.overlays, move |sheet| {
        let view = SheetView {
            sheet: sheet.clone(),
            page,
            clients,
            depth,
        };
        sheet_page(&body_actions, &view)
    });
    if let Some(id) = actions.controller.session_id() {
        let sessions = Arc::clone(&actions.sessions);
        spawn_local(async move {
            match sessions.list_clients(id).await {
                Ok(list) => {
                    let _ = clients.try_set(Some(list));
                }
                Err(failure) => log::debug!("session sheet: list_clients failed: {failure}"),
            }
        });
    }
    let controller = Arc::clone(&actions.controller);
    spawn_local(async move { controller.reload_tabs().await });
}

fn sheet_page(actions: &Actions, view: &SheetView) -> AnyView<AppState> {
    if !actions.controller.signals_alive() {
        return any(stretch_column(Vec::new()));
    }
    // The other window class has the workbench frame instead.
    if Responsive::of(use_context::<WindowMetrics>()).is_tablet() {
        view.sheet.close();
    }
    let facts = SheetFacts::read(actions, view);
    match view.page.try_get().unwrap_or(SheetPage::Main) {
        SheetPage::Main => session_sheet_body(&facts, actions, view),
        SheetPage::More => more_page(&facts, actions, view),
        SheetPage::Clients => clients_page(&facts, view),
    }
}

fn session_sheet_body(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
) -> AnyView<AppState> {
    let colors = Palette::from_theme(&active_theme());
    let mut parts = vec![any(header(facts, &colors))];
    if facts.has_spaces {
        parts.push(any(flush_heading(SPACE_TITLE)));
        parts.push(space_row(facts, actions, view));
    }
    parts.push(any(flush_heading(TABS_TITLE)));
    parts.push(tab_row(facts, actions));
    if let Some(tab) = facts.current_tab_name() {
        parts.push(any(flush_heading(format!("Panes in {tab}"))));
        parts.extend(pane_section(facts, actions, view, &colors));
    }
    let cells = action_cells(facts, actions, view, &colors);
    if !cells.is_empty() {
        parts.push(any(flush_heading(ACTIONS_TITLE)));
        let mut grid = row().gap(spacing::SM);
        for cell in cells {
            grid = grid.flex(1, cell);
        }
        parts.push(any(grid));
    }
    let page = view.page;
    parts.push(any(list_row(MORE_ROW)
        .height(MORE_ROW_HEIGHT)
        .dim(true)
        .trailing(icon(icons::CHEVRON_RIGHT).color(colors.fg_dim))
        .on_press(move |_app: &mut AppState| {
            let _ = page.try_set(SheetPage::More);
        })));
    any(stretch_column(parts).gap(spacing::SM))
}

pub(super) fn heading(title: impl Into<String>) -> impl frust::View<AppState> {
    section_header(title).padding_x(spacing::MD)
}

/// A main-page heading, on the left edge the chip rows and the title start at.
fn flush_heading(title: impl Into<String>) -> impl frust::View<AppState> {
    section_header(title).padding_x(0.0)
}

fn chip_row(items: Vec<ChipItem<AppState>>, selected: Option<usize>) -> TabChipsView<AppState> {
    tab_chips(items)
        .selected(selected)
        .height(CHIP_HEIGHT)
        .min_chip_width(CHIP_HEIGHT)
        .selection_tone(SelectionTone::Neutral)
}

fn header(facts: &SheetFacts, colors: &Palette) -> impl frust::View<AppState> + use<> {
    let theme = active_theme();
    column()
        .child(
            text(facts.session_name.clone())
                .style(
                    inked(&theme.type_scale.title_medium, colors.fg).with_weight(FontWeight::BOLD),
                )
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .child(
            text(facts.sub_line())
                .style(inked(&theme.type_scale.label_small, colors.fg_dim))
                .max_lines(1)
                .overflow(TextOverflow::Ellipsis),
        )
        .gap(spacing::TIGHT)
        .cross_axis(CrossAxisAlignment::Start)
}

fn space_row(facts: &SheetFacts, actions: &Actions, view: &SheetView) -> AnyView<AppState> {
    let mut items: Vec<_> = facts
        .spaces
        .iter()
        .map(|(_, name, _)| tab_chip::<AppState>(name.clone()).closable(false))
        .collect();
    if !facts.read_only {
        items.push(tab_chip::<AppState>(ADD_SPACE_CHIP).closable(false));
    }
    let ids: Vec<String> = facts.spaces.iter().map(|(id, _, _)| id.clone()).collect();
    let selected = facts.spaces.iter().position(|(_, _, selected)| *selected);
    let (actions, view) = (actions.clone(), view.clone());
    any(
        chip_row(items, selected).on_select(move |_app: &mut AppState, at: usize| {
            if !actions.controller.signals_alive() {
                return;
            }
            let Some(id) = ids.get(at).cloned() else {
                then_dialog(&actions, &view, Actions::open_create_space_dialog);
                return;
            };
            if selected != Some(at) {
                feedback::tick();
            }
            let controller = Arc::clone(&actions.controller);
            spawn_local(async move {
                if controller.is_pane_gone() {
                    controller.revive_in_space(id).await;
                } else {
                    controller.adopt_space(id).await;
                }
            });
        }),
    )
}

fn tab_row(facts: &SheetFacts, actions: &Actions) -> AnyView<AppState> {
    let items: Vec<_> = facts
        .tabs
        .iter()
        .map(|chip| {
            let item = tab_chip::<AppState>(chip.name.clone()).closable(false);
            match (chip.worst_agent_status, chip.has_bell) {
                (Some(status), _) => item.status(
                    semantics(agent_marks::status_dot::<AppState>(status)).label(status.label()),
                ),
                (None, true) => {
                    item.status(semantics(status_dot(BadgeVariant::Warning)).label(BELL_LABEL))
                }
                (None, false) => item,
            }
        })
        .collect();
    let keys = facts.tab_keys.clone();
    let selected = facts.current_tab;
    let actions = actions.clone();
    any(
        chip_row(items, selected).on_select(move |_app: &mut AppState, at: usize| {
            if !actions.controller.signals_alive() {
                return;
            }
            let Some(key) = keys.get(at).cloned() else {
                return;
            };
            if selected != Some(at) {
                feedback::tick();
            }
            go_to_tab(&actions, key);
        }),
    )
}

/// With no pane open a tab switch is dropped, so the tab's own pane is committed to revive.
fn go_to_tab(actions: &Actions, key: String) {
    let controller = Arc::clone(&actions.controller);
    let revive = controller.is_pane_gone().then(|| {
        let tabs = controller.tabs.get_untracked();
        let tab = tabs.into_iter().find(|tab| tab.key == key)?;
        let focused = tab.panes.iter().find(|pane| pane.focused);
        let pane = focused.or_else(|| tab.panes.first())?;
        Some((pane.id, pane.is_plugin))
    });
    spawn_local(async move {
        match revive.flatten() {
            Some((pane_id, is_plugin)) => {
                controller.commit_pane(key, pane_id, is_plugin).await;
            }
            None => {
                controller.switch_tab(key).await;
            }
        }
    });
}

/// The tab's panes at their places, each a button; a floating or plugin pane has no place and
/// keeps its row under the map. A tab with fewer than two placed panes is rows only.
fn pane_section(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
    colors: &Palette,
) -> Vec<AnyView<AppState>> {
    let Some(tab_key) = facts.current_tab.and_then(|at| facts.tab_keys.get(at)) else {
        return Vec::new();
    };
    let placed: Vec<PaneSummary> = facts
        .panes
        .iter()
        .filter(|pane| pane.rect.is_some())
        .map(|pane| PaneSummary {
            id: pane.id,
            title: pane.title.clone(),
            cwd: Some(cwd_tail(&pane.cwd)).filter(|cwd| !cwd.is_empty()),
            focused: pane.selected,
            floating: false,
            exited: false,
            rect: pane.rect,
        })
        .collect();
    if placed.len() < 2 {
        return pane_rows(facts, tab_key, actions, view, colors, false);
    }
    let (tapped, sheet, key) = (actions.clone(), view.sheet.clone(), tab_key.clone());
    let map = NavigatorActions::filling_pane_map::<AppState, _>(
        &placed,
        MAP_HEIGHT,
        move |_app: &mut AppState, pane| {
            if tapped.controller.signals_alive() {
                feedback::tick();
                tapped.commit_pane(&sheet, &key, pane, false);
            }
        },
        colors,
    );
    let mut parts = vec![any(map)];
    parts.extend(pane_rows(facts, tab_key, actions, view, colors, true));
    parts
}

/// One row per pane; `unplaced_only` keeps the panes the map does not draw.
fn pane_rows(
    facts: &SheetFacts,
    tab_key: &str,
    actions: &Actions,
    view: &SheetView,
    colors: &Palette,
    unplaced_only: bool,
) -> Vec<AnyView<AppState>> {
    facts
        .panes
        .iter()
        .filter(|pane| !(unplaced_only && pane.rect.is_some()))
        .map(|pane| {
            let (word, ink): (String, Color) = match pane.agent {
                Some(status) if status != AgentStatus::Unknown => {
                    (status.label().to_string(), status_tone(colors, status))
                }
                _ => (cwd_tail(&pane.cwd), colors.fg_dim),
            };
            let theme = active_theme();
            let trailing = text(word)
                .style(sized(&theme.type_scale.label_medium, TRAILING_SIZE, ink))
                .max_lines(1);
            let (actions, sheet) = (actions.clone(), view.sheet.clone());
            let (key, id, is_plugin) = (tab_key.to_string(), pane.id, pane.is_plugin);
            any(list_row(pane.title.clone())
                .height(PANE_ROW_HEIGHT)
                .selected(pane.selected)
                .trailing(trailing)
                .on_press(move |_app: &mut AppState| {
                    if actions.controller.signals_alive() {
                        actions.commit_pane(&sheet, &key, id, is_plugin);
                    }
                }))
        })
        .collect()
}

/// A cell the backend, the server or the credential would refuse is left out.
fn action_cells(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
    colors: &Palette,
) -> Vec<AnyView<AppState>> {
    let mut cells = Vec::new();
    if facts.read_only {
        return cells;
    }
    if !facts.can_split
        && let Some(tab_key) = facts.current_tab.and_then(|at| facts.tab_keys.get(at))
    {
        let tab_key = tab_key.clone();
        cells.push(cell(
            NEW_PANE_WORD,
            MUX_PANES,
            colors,
            actions,
            view,
            move |actions, view| {
                view.sheet.close();
                actions.new_pane_in_tab(&tab_key);
            },
        ));
    }
    if facts.can_split {
        for (word, mark, direction) in [
            (
                SPLIT_RIGHT_WORD,
                icons::ARROW_FORWARD,
                SplitDirection::Right,
            ),
            (SPLIT_DOWN_WORD, icons::ARROW_DOWNWARD, SplitDirection::Down),
        ] {
            cells.push(cell(
                word,
                mark,
                colors,
                actions,
                view,
                move |actions, view| {
                    view.sheet.close();
                    let controller = Arc::clone(&actions.controller);
                    spawn_local(async move {
                        controller.split(direction).await;
                    });
                },
            ));
        }
    }
    if !facts.pane_attached {
        cells.push(cell(
            ZOOM_WORD,
            icons::FULLSCREEN_EXPAND,
            colors,
            actions,
            view,
            |actions, view| {
                view.sheet.close();
                let controller = Arc::clone(&actions.controller);
                spawn_local(async move {
                    controller.zoom_focused_pane().await;
                });
            },
        ));
    }
    cells.push(cell(
        NEW_TAB_WORD,
        icons::ADD,
        colors,
        actions,
        view,
        |actions, view| then_dialog(actions, view, Actions::open_new_tab_dialog),
    ));
    cells
}

fn cell(
    word: &'static str,
    mark: IconSource,
    colors: &Palette,
    actions: &Actions,
    view: &SheetView,
    fire: impl Fn(&Actions, &SheetView) + 'static,
) -> AnyView<AppState> {
    let theme = active_theme();
    let face = column()
        .child(icon(mark).size(CELL_ICON).color(colors.fg))
        .child(
            text(word)
                .style(sized(&theme.type_scale.label_medium, CELL_WORD, colors.fg))
                .max_lines(1),
        )
        .gap(spacing::XS)
        .cross_axis(CrossAxisAlignment::Center);
    let boxed = container(
        SizedBox::<AppState>(Some(f64::INFINITY), Some(CELL_HEIGHT))
            .child(frust::Align(frust::Alignment::CENTER, face)),
    )
    .fill(colors.surface)
    .border(colors.hairline_strong, HAIRLINE)
    .radius(CELL_RADIUS);
    let (actions, view) = (actions.clone(), view.clone());
    any(
        semantics(GestureDetector(boxed).on_tap(move |_app: &mut AppState| {
            if actions.controller.signals_alive() {
                fire(&actions, &view);
            }
        }))
        .label(word)
        .button(),
    )
}

/// A dialog pushed over a leaving sheet would be popped in its place, so it opens once the sheet
/// is gone.
pub(super) fn then_dialog(
    actions: &Actions,
    view: &SheetView,
    open: impl FnOnce(&Actions) + 'static,
) {
    let actions = actions.clone();
    let depth = view.depth;
    view.sheet.close_then(move || {
        if actions.controller.signals_alive() {
            DIALOG.set(Some(SheetDialog {
                owner: owner_of(&actions),
                depth,
                seen: false,
            }));
            open(&actions);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backend_is_read_off_the_session_id() {
        assert_eq!(backend_name("herdr:work"), "herdr");
        assert_eq!(backend_name("rex:6f1c"), "rex");
        assert_eq!(backend_name("tmux:main"), "tmux");
        assert_eq!(backend_name("dev"), "zellij");
    }

    #[test]
    fn a_deep_working_directory_is_cut_to_its_tail() {
        assert_eq!(cwd_tail("/srv/apps/muxr/api"), "\u{2026}/muxr/api");
        assert_eq!(cwd_tail("/opt/demo"), "/opt/demo");
        assert_eq!(cwd_tail("~/api"), "~/api");
        assert_eq!(cwd_tail(""), "");
    }

    fn at(id: u32, x: u32, y: u32, cols: u32, rows: u32) -> PaneEntry {
        PaneEntry {
            id,
            title: String::new(),
            cwd: String::new(),
            focused: false,
            floating: false,
            exited: false,
            is_plugin: false,
            is_fullscreen: false,
            x,
            y,
            rows,
            cols,
            agent: None,
        }
    }

    #[test]
    fn tiled_panes_are_placed_as_fractions_of_the_box_they_cover() {
        // A status row above pushes the tiled area down: the box starts at the panes, not at 0.
        let left = at(1, 0, 1, 60, 40);
        let upper = at(2, 60, 1, 40, 10);
        let lower = at(3, 60, 11, 40, 30);
        let floating = PaneEntry {
            floating: true,
            ..at(4, 10, 10, 20, 10)
        };
        let plugin = PaneEntry {
            is_plugin: true,
            ..at(5, 0, 0, 100, 1)
        };
        let rects = tiled_rects(&[left, upper, lower, floating, plugin]);
        let rect = |x, y, w, h| Some(PaneRect { x, y, w, h });
        assert_eq!(rects[0], rect(0.0, 0.0, 0.6, 1.0));
        assert_eq!(rects[1], rect(0.6, 0.0, 0.4, 0.25));
        assert_eq!(rects[2], rect(0.6, 0.25, 0.4, 0.75));
        assert_eq!(rects[3..], [None, None]);
    }

    #[test]
    fn panes_without_geometry_have_no_place() {
        assert_eq!(
            tiled_rects(&[at(1, 0, 0, 0, 0), at(2, 0, 0, 0, 0)]),
            [None, None]
        );
        assert!(tiled_rects(&[]).is_empty());
    }
}
