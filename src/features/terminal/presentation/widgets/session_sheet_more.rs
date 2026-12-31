//! The session sheet's "More" page and the clients list behind it.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use frust::{AnyView, GetUntracked, IconData, Set, any, icons, row, spawn_local, text};
use frust_glyph::{BadgeVariant, badge};

use crate::AppState;
use crate::features::sessions::di::kill_session;
use crate::features::sessions::domain::entities::SessionClient;
use crate::routes::PageMark;
use crate::ui::action_icons::row_mark;
use crate::ui::dialogs::confirm_dialog;
use crate::ui::list_row::{ListRowView, list_row};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::recency::age_label;
use crate::ui::spacing;
use crate::ui::toasts::app_toasts;
use crate::ui::topbar::{BACK_LABEL, icon_button};

use super::super::controller::NO_PANE_TOAST;
use super::super::keyrail::{FLOAT_PANE, NEXT_PANE};
use super::super::pages::{Actions, is_top_mount};
use super::session_sheet::{SheetFacts, SheetPage, SheetView, heading, then_dialog};
use super::util::{sized, stretch_column};

const ROW_HEIGHT: f64 = 48.0;
const BACK_BOX: f64 = 44.0;
const TITLE_SIZE: f32 = 17.0;

const MORE_TITLE: &str = "More";
const CLIENTS_TITLE: &str = "Clients";
const FLOAT_ROW: &str = "Float";
const NEXT_PANE_ROW: &str = "Next pane";
const RENAME_PANE_ROW: &str = "Rename pane";
const CLOSE_PANE_ROW: &str = "Close pane";
const RENAME_TAB_ROW: &str = "Rename tab";
const RENAME_SPACE_ROW: &str = "Rename space";
const CLIENTS_ROW: &str = "Clients";
const IMMERSIVE_ROW: &str = "Immersive mode";
const RENAME_SESSION_ROW: &str = "Rename session";
const DETACH_ROW: &str = "Detach";
const KILL_ROW: &str = "Kill session";

const KILL_TITLE: &str = "Kill session?";
const KILL_MESSAGE: &str = "Any attached client is disconnected immediately.";
const KILL_CONFIRM: &str = "Kill";

const THIS_DEVICE: &str = "this device";
const OTHER_DEVICE: &str = "other device";
const VIEW_ONLY_TAG: &str = "view only";
const NO_CLIENTS: &str = "No clients reported";

pub(super) fn more_page(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
) -> AnyView<AppState> {
    let colors = Palette::from_theme(&active_theme());
    let mut parts = vec![page_header(MORE_TITLE, SheetPage::Main, view, &colors)];
    pane_section(facts, actions, view, &mut parts);
    if !facts.read_only {
        tab_section(facts, actions, view, &mut parts);
        space_section(facts, actions, view, &mut parts);
    }
    session_section(facts, actions, view, &colors, &mut parts);
    any(stretch_column(parts).gap(spacing::TIGHT))
}

fn page_header(
    title: &'static str,
    back_to: SheetPage,
    view: &SheetView,
    colors: &Palette,
) -> AnyView<AppState> {
    let theme = active_theme();
    let page = view.page;
    let back = icon_button(
        icons::CHEVRON_LEFT,
        BACK_LABEL,
        move |_app: &mut AppState| {
            let _ = page.try_set(back_to);
        },
    )
    .ink(colors.fg_muted)
    .box_size(frust::authoring::Size::new(BACK_BOX, BACK_BOX));
    any(row()
        .child(back)
        .child(text(title).style(sized(&theme.type_scale.title_medium, TITLE_SIZE, colors.fg)))
        .gap(spacing::SM)
        .cross_axis(frust::CrossAxisAlignment::Center))
}

/// A row that runs `fire` while the terminal behind the sheet is still there.
fn action_row(
    label: &'static str,
    mark: impl Into<IconData>,
    actions: &Actions,
    view: &SheetView,
    fire: impl Fn(&Actions, &SheetView) + 'static,
) -> ListRowView<AppState> {
    marked_row(label, mark, false, actions, view, fire)
}

/// [`action_row`] in the danger colour, mark and label alike.
fn danger_row(
    label: &'static str,
    mark: impl Into<IconData>,
    actions: &Actions,
    view: &SheetView,
    fire: impl Fn(&Actions, &SheetView) + 'static,
) -> ListRowView<AppState> {
    let error = Palette::from_theme(&active_theme()).error;
    marked_row(label, mark, true, actions, view, fire).title_ink(error)
}

fn marked_row(
    label: &'static str,
    mark: impl Into<IconData>,
    danger: bool,
    actions: &Actions,
    view: &SheetView,
    fire: impl Fn(&Actions, &SheetView) + 'static,
) -> ListRowView<AppState> {
    let (actions, view) = (actions.clone(), view.clone());
    list_row(label)
        .height(ROW_HEIGHT)
        .leading(row_mark(mark, danger))
        .on_press(move |_app: &mut AppState| {
            if actions.controller.signals_alive() {
                fire(&actions, &view);
            }
        })
}

fn pane_section(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
    parts: &mut Vec<AnyView<AppState>>,
) {
    let mut rows = Vec::new();
    if !facts.read_only && !facts.pane_attached {
        rows.push(any(action_row(
            FLOAT_ROW,
            FLOAT_PANE,
            actions,
            view,
            |actions, view| {
                view.sheet.close();
                let controller = Arc::clone(&actions.controller);
                spawn_local(async move {
                    controller.toggle_focused_pane_floating().await;
                });
            },
        )));
    }
    if facts.panes.iter().filter(|pane| !pane.is_plugin).count() > 1 {
        rows.push(any(action_row(
            NEXT_PANE_ROW,
            NEXT_PANE,
            actions,
            view,
            |actions, _view| {
                let controller = Arc::clone(&actions.controller);
                spawn_local(async move {
                    controller.focus_next_pane().await;
                });
            },
        )));
    }
    if !facts.read_only {
        rows.push(any(action_row(
            RENAME_PANE_ROW,
            icons::EDIT,
            actions,
            view,
            |actions, view| match actions.controller.pane_in_front() {
                Some(pane) => then_dialog(actions, view, move |actions| {
                    actions.open_rename_pane_dialog(pane.id, pane.is_plugin, &pane.title);
                }),
                None => app_toasts().show(NO_PANE_TOAST),
            },
        )));
        rows.push(any(danger_row(
            CLOSE_PANE_ROW,
            icons::CLOSE,
            actions,
            view,
            |actions, view| {
                view.sheet.close();
                let controller = Arc::clone(&actions.controller);
                spawn_local(async move {
                    controller.close_focused_pane().await;
                });
            },
        )));
    }
    if rows.is_empty() {
        return;
    }
    let title = match facts.front_pane() {
        Some(pane) => format!("Pane \u{b7} {}", pane.title),
        None => "Pane".to_string(),
    };
    parts.push(any(heading(title)));
    parts.extend(rows);
}

fn tab_section(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
    parts: &mut Vec<AnyView<AppState>>,
) {
    let (Some(name), Some(tab_id)) = (facts.current_tab_name(), facts.tab_id) else {
        return;
    };
    parts.push(any(heading(format!("Tab \u{b7} {name}"))));
    let name = name.to_string();
    parts.push(any(action_row(
        RENAME_TAB_ROW,
        icons::EDIT,
        actions,
        view,
        move |actions, view| {
            let name = name.clone();
            then_dialog(actions, view, move |actions| {
                actions.open_rename_tab_dialog(tab_id, &name);
            });
        },
    )));
}

fn space_section(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
    parts: &mut Vec<AnyView<AppState>>,
) {
    let Some((id, name, _)) = facts.spaces.iter().find(|(_, _, selected)| *selected) else {
        return;
    };
    if !facts.has_spaces {
        return;
    }
    parts.push(any(heading(format!("Space \u{b7} {name}"))));
    let (id, name) = (id.clone(), name.clone());
    parts.push(any(action_row(
        RENAME_SPACE_ROW,
        icons::EDIT,
        actions,
        view,
        move |actions, view| {
            let (id, name) = (id.clone(), name.clone());
            then_dialog(actions, view, move |actions| {
                actions.open_rename_space_dialog(&id, &name);
            });
        },
    )));
}

fn session_section(
    facts: &SheetFacts,
    actions: &Actions,
    view: &SheetView,
    colors: &Palette,
    parts: &mut Vec<AnyView<AppState>>,
) {
    parts.push(any(heading(format!(
        "Session \u{b7} {}",
        facts.session_name
    ))));
    let mut clients = action_row(
        CLIENTS_ROW,
        icons::GROUP,
        actions,
        view,
        |_actions, view| {
            let _ = view.page.try_set(SheetPage::Clients);
        },
    );
    if let Some(list) = &facts.clients {
        let theme = active_theme();
        clients = clients.trailing(
            text(format!("{} attached", list.len()))
                .style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        );
    }
    parts.push(any(clients));
    parts.push(any(action_row(
        IMMERSIVE_ROW,
        icons::FULLSCREEN_EXPAND,
        actions,
        view,
        |actions, view| {
            view.sheet.close();
            actions.toggle_fullscreen();
        },
    )));
    if !facts.read_only {
        parts.push(any(action_row(
            RENAME_SESSION_ROW,
            icons::EDIT,
            actions,
            view,
            |actions, view| then_dialog(actions, view, Actions::open_rename_dialog),
        )));
    }
    parts.push(any(action_row(
        DETACH_ROW,
        icons::LOGOUT,
        actions,
        view,
        |actions, view| {
            view.sheet.close();
            actions.detach();
        },
    )));
    // herdr refuses a kill.
    if !facts.read_only && !facts.has_spaces {
        parts.push(any(danger_row(
            KILL_ROW,
            icons::DELETE,
            actions,
            view,
            |actions, view| then_dialog(actions, view, open_kill_dialog),
        )));
    }
}

/// Takes the killed session's page off, unless something was pushed over it or a detach is
/// already doing so.
fn leave_killed(actions: &Actions, mark: PageMark, depth: usize) {
    if is_top_mount(actions.id)
        && actions.overlays.depth() == depth
        && actions.app_nav.mark_top() == mark
        && actions.controller.claim_leave()
    {
        actions.app_nav.pop();
    }
}

/// A landed kill leaves the terminal; one that lands after the page left does nothing.
fn open_kill_dialog(actions: &Actions) {
    let confirmed = actions.clone();
    confirm_dialog(
        &actions.overlays,
        KILL_TITLE,
        KILL_MESSAGE,
        KILL_CONFIRM,
        move |_app: &mut AppState| {
            if !confirmed.controller.signals_alive() {
                return;
            }
            let Some(id) = confirmed.controller.session_id() else {
                return;
            };
            let actions = confirmed.clone();
            let endpoint = actions.connection.server_info.get_untracked();
            let endpoint = endpoint.map(|info| info.endpoint);
            // The dialog is off by now: this is the terminal with nothing over it.
            let mark = actions.app_nav.mark_top();
            let depth = actions.overlays.depth();
            spawn_local(async move {
                let outcome = kill_session(Arc::clone(&actions.sessions), endpoint, id).await;
                if !actions.controller.signals_alive() {
                    return;
                }
                match outcome {
                    Ok(()) => leave_killed(&actions, mark, depth),
                    Err(failure) => app_toasts().raise(&failure),
                }
            });
        },
    );
}

pub(super) fn clients_page(facts: &SheetFacts, view: &SheetView) -> AnyView<AppState> {
    let colors = Palette::from_theme(&active_theme());
    let mut parts = vec![page_header(CLIENTS_TITLE, SheetPage::More, view, &colors)];
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    match facts.clients.as_deref() {
        Some([]) | None => {
            let theme = active_theme();
            parts.push(any(
                text(NO_CLIENTS).style(inked(&theme.type_scale.body_small, colors.fg_dim))
            ));
        }
        Some(clients) => parts.extend(clients.iter().map(|client| client_row(client, now))),
    }
    any(stretch_column(parts).gap(spacing::TIGHT))
}

fn client_row(client: &SessionClient, now: u64) -> AnyView<AppState> {
    let label = if client.is_caller {
        THIS_DEVICE
    } else {
        OTHER_DEVICE
    };
    let age = age_label(Duration::from_secs(
        now.saturating_sub(client.attached_unix_s),
    ));
    let mut row = list_row(label)
        .height(ROW_HEIGHT)
        .sub(format!("attached {age}"));
    if client.read_only {
        row = row.trailing(badge(VIEW_ONLY_TAG, BadgeVariant::Info));
    }
    any(row)
}
