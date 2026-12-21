//! The navigator's rows: sections, session, tab and agent rows, and what a press on each does.

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, Rect, SemanticsCtx, Size, Widget, build_child, rebuild_child,
    route_event_single, teardown_child,
};
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, GetUntracked, NavigatorController, Padding, PopResult,
    Set, SizedBox, View, any, icons, row, text,
};
use frust_glyph::{
    BadgeVariant, MenuEntry, avatar, menu_item, menu_item_danger, menu_separator, section_header,
    show_glyph_menu, status_dot,
};

use crate::AppState;
use crate::connection::CAP_ATTACH_VIEW_ONLY;
use crate::features::sessions::di::NavigatorActions;
use crate::features::sessions::domain::entities::SessionBackend;
use crate::features::terminal::di::{TerminalCommand, run_terminal_command};
use crate::routes::Nav;
use crate::ui::agent_marks::{count_pills, status_dot as agent_dot};
use crate::ui::backend_mark::backend_mark;
use crate::ui::list_row::{SelectedTone, list_row};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;
use crate::workbench::mode::{StageMode, mode_of};
use crate::workbench::shell::WorkbenchUi;

use super::source::NavigatorSource;

use super::model::{AgentRow, NavRow, NavSection, SessionRow, TabRow};

pub const SAVED_CAPTION: &str = "saved";
pub const ONE_SESSION_CAPTION: &str = "one session";
pub const MENU_INFO: &str = "Info";
pub const MENU_VIEW_ONLY: &str = "Attach view only";
pub const MENU_RENAME: &str = "Rename";
pub const MENU_KILL: &str = "Kill";
const TAB_INDENT: f64 = 20.0;
const MORE_BOX: f64 = 28.0;
const MORE_MARK: f64 = 16.0;
const MARK: f64 = 14.0;
const LETTER_TILE: f64 = 20.0;
const PILL_GAP: f64 = 4.0;

/// What a row press needs: the session actions, the stage's navigator and which session the
/// terminal holds.
pub struct RowCtx {
    pub actions: NavigatorActions,
    pub nav: Nav,
    pub attached: Option<String>,
    pub read_only: bool,
    pub colors: Palette,
}

impl RowCtx {
    fn attached_to(&self, id: &str) -> bool {
        self.attached.as_deref() == Some(id)
    }
}

pub fn new_session_label(backend: SessionBackend) -> String {
    format!("New {} session", backend.label())
}

pub fn session_actions_label(name: &str) -> String {
    format!("{name} actions")
}

pub fn section(section: &NavSection, ctx: &Rc<RowCtx>) -> Vec<AnyView<AppState>> {
    let backend = section.backend;
    let mut header = section_header::<AppState>(section.label)
        .leading(backend_mark::<AppState>(backend.into(), MARK))
        .padding_x(spacing::SM);
    if section.can_create && !ctx.read_only {
        let actions = ctx.actions.clone();
        header = header.trailing(
            icon_button(
                icons::ADD,
                new_session_label(backend),
                move |state: &mut AppState| actions.open_create_dialog(state, backend),
            )
            .ink(ctx.colors.amber)
            .icon_size(MORE_MARK)
            .box_size(Size::new(MORE_BOX, MORE_BOX))
            .radius(active_theme().shape.small),
        );
    } else if !section.can_create && backend == SessionBackend::Herdr {
        header = header.trailing(caption(ONE_SESSION_CAPTION, ctx));
    }
    let mut views = vec![any(header)];
    for nav_row in &section.rows {
        views.push(match nav_row {
            NavRow::Session(session) => session_row(session, false, ctx),
            NavRow::Saved(session) => session_row(session, true, ctx),
            NavRow::Tab(tab) => tab_row(tab, ctx),
            NavRow::NewTab { .. } => new_tab_row(),
        });
    }
    views
}

fn caption(label: &str, ctx: &RowCtx) -> impl View<AppState> + use<> {
    let theme = active_theme();
    text(label).style(inked(&theme.type_scale.label_small, ctx.colors.fg_dim))
}

fn letter_tile(session: &SessionRow, saved: bool, ctx: &RowCtx) -> impl View<AppState> + use<> {
    let tile = avatar(session.initial.clone()).size(LETTER_TILE);
    if saved {
        tile.foreground(ctx.colors.fg_faintest)
    } else {
        tile.accent(ctx.colors.success)
    }
}

fn session_row(session: &SessionRow, saved: bool, ctx: &Rc<RowCtx>) -> AnyView<AppState> {
    let id = session.id.clone();
    let mut trailing = row::<AppState>().cross_axis(CrossAxisAlignment::Center);
    if let Some(agents) = &session.agents {
        for pill in count_pills::<AppState>(agents) {
            trailing = trailing
                .child(pill)
                .child(SizedBox::<AppState>(Some(PILL_GAP), None));
        }
    }
    if session.has_bell {
        trailing = trailing.child(status_dot(BadgeVariant::Warning));
    }
    trailing = trailing.child(session_menu_button(session, ctx));
    let press_ctx = Rc::clone(ctx);
    let mut view = list_row::<AppState>(session.name.clone())
        .leading(letter_tile(session, saved, ctx))
        .trailing(trailing)
        .selected(session.is_attached)
        .dim(saved)
        .on_press(move |state: &mut AppState| press_session(state, &press_ctx, &id));
    if saved {
        view = view.meta(SAVED_CAPTION);
    }
    any(view)
}

fn press_session(state: &mut AppState, ctx: &RowCtx, id: &str) {
    let on_it = mode_of(&ctx.nav.route_observer().path()) == Some(StageMode::Session);
    if ctx.attached_to(id) && on_it {
        return;
    }
    ctx.actions.attach(state, id);
}

fn tab_row(tab: &TabRow, ctx: &Rc<RowCtx>) -> AnyView<AppState> {
    let attached = ctx.attached_to(&tab.session_id);
    let theme = active_theme();
    let shown = if attached { tab.index } else { tab.index + 1 };
    let meta = match tab.agent {
        Some(status) => status.label().to_string(),
        None if tab.panes == 1 => "1 pane".to_string(),
        None => format!("{} panes", tab.panes),
    };
    let mut trailing = row::<AppState>().cross_axis(CrossAxisAlignment::Center);
    if tab.has_bell {
        trailing = trailing.child(status_dot(BadgeVariant::Warning));
    }
    if attached && !ctx.read_only {
        trailing = trailing.child(tab_menu_button(tab, ctx));
    }
    let press_ctx = Rc::clone(ctx);
    let (session_id, index) = (tab.session_id.clone(), tab.index);
    let lead =
        text(shown.to_string()).style(inked(&theme.type_scale.label_small, ctx.colors.fg_dim));
    let view = list_row::<AppState>(tab.name.clone())
        .leading(lead)
        .meta(meta)
        .trailing(trailing)
        .selected(tab.is_active)
        .tone(SelectedTone::Accent)
        .nested(true)
        .dim(true)
        .on_press(move |state: &mut AppState| {
            if press_ctx.attached_to(&session_id)
                && run_terminal_command(TerminalCommand::GoToTab(index as usize))
            {
                return;
            }
            let position = tab_position_of(index, press_ctx.attached_to(&session_id));
            press_ctx.actions.attach_tab(state, &session_id, position);
        });
    any(Padding(
        EdgeInsets {
            left: TAB_INDENT,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        },
        view,
    ))
}

fn tab_position_of(index: u32, attached: bool) -> u32 {
    if attached {
        index.saturating_sub(1)
    } else {
        index
    }
}

fn new_tab_row() -> AnyView<AppState> {
    let label = super::model::NEW_TAB_LABEL;
    let view =
        list_row::<AppState>(label)
            .nested(true)
            .dim(true)
            .on_press(|_state: &mut AppState| {
                run_terminal_command(TerminalCommand::NewTab);
            });
    any(Padding(
        EdgeInsets {
            left: TAB_INDENT,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
        },
        view,
    ))
}

pub fn agent_row(agent: &AgentRow, ctx: &Rc<RowCtx>) -> AnyView<AppState> {
    let press_ctx = Rc::clone(ctx);
    let (id, pane, tab) = (agent.session_id.clone(), agent.pane_id, agent.tab_position);
    let mut view = list_row::<AppState>(agent.name.clone())
        .leading(agent_dot::<AppState>(agent.status))
        .sub(agent.place.clone())
        .on_press(move |state: &mut AppState| {
            if press_ctx.attached_to(&id)
                && let Some(tab) = tab
                && run_terminal_command(TerminalCommand::FocusPane { tab, pane })
            {
                return;
            }
            press_ctx.actions.attach_agent(state, &id, pane);
        });
    let meta = match &agent.in_state {
        Some(since) => format!("{} {since}", agent.status.label()),
        None => agent.status.label().to_string(),
    };
    view = view.meta(meta);
    any(view)
}

#[derive(Clone, Copy)]
enum SessionChoice {
    Info,
    ViewOnly,
    Rename,
    Kill,
}

fn session_menu_button(session: &SessionRow, ctx: &Rc<RowCtx>) -> impl View<AppState> + use<> {
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let at = Rc::clone(&anchor);
    let (id, read_only) = (session.id.clone(), ctx.read_only);
    let can_watch = can_attach_view_only(read_only);
    let actions = ctx.actions.clone();
    let button = icon_button(
        icons::MORE_HORIZ,
        session_actions_label(&session.name),
        move |state: &mut AppState| {
            open_session_menu(state, &actions, &id, (read_only, can_watch), at.get());
        },
    )
    .ink(ctx.colors.fg_dim)
    .icon_size(MORE_MARK)
    .box_size(Size::new(MORE_BOX, MORE_BOX))
    .radius(active_theme().shape.small);
    AnchorProbe {
        child: button,
        anchor,
    }
}

/// A read-write credential on a server that honours `AttachReq.view_only`.
fn can_attach_view_only(read_only: bool) -> bool {
    !read_only
        && NavigatorSource::current().is_some_and(|source| {
            source
                .sessions()
                .connection
                .server_info
                .get_untracked()
                .is_some_and(|info| info.supports(CAP_ATTACH_VIEW_ONLY))
        })
}

fn session_menu(read_only: bool, can_watch: bool) -> (Vec<MenuEntry>, Vec<Option<SessionChoice>>) {
    let mut entries = vec![menu_item(MENU_INFO)];
    let mut choices = vec![Some(SessionChoice::Info)];
    if can_watch {
        entries.push(menu_item(MENU_VIEW_ONLY));
        choices.push(Some(SessionChoice::ViewOnly));
    }
    if !read_only {
        entries.push(menu_item(MENU_RENAME));
        choices.push(Some(SessionChoice::Rename));
        entries.push(menu_separator());
        choices.push(None);
        entries.push(menu_item_danger(MENU_KILL));
        choices.push(Some(SessionChoice::Kill));
    }
    (entries, choices)
}

fn open_session_menu(
    state: &mut AppState,
    actions: &NavigatorActions,
    id: &str,
    (read_only, can_watch): (bool, bool),
    anchor: Rect,
) {
    let (actions, id) = (actions.clone(), id.to_string());
    show_glyph_menu(
        &state.overlays,
        anchor,
        move || session_menu(read_only, can_watch).0,
        move |state: &mut AppState, result: PopResult| {
            let Some(index) = result.take::<usize>() else {
                return;
            };
            match session_menu(read_only, can_watch)
                .1
                .get(index)
                .copied()
                .flatten()
            {
                Some(SessionChoice::Info) => open_info(&id),
                Some(SessionChoice::ViewOnly) => actions.attach_view_only(state, &id),
                Some(SessionChoice::Rename) => actions.open_rename_dialog(state, &id),
                Some(SessionChoice::Kill) => actions.open_kill_dialog(state, &id),
                None => {}
            }
        },
    );
}

/// The navigator column exists only inside the workbench frame, where Info docks the inspector on
/// `id` instead of opening the phone's sheet.
fn open_info(id: &str) {
    let ui = WorkbenchUi::ensure();
    ui.inspected.set(Some(id.to_string()));
    ui.inspector_open.set(true);
}

fn tab_menu_button(tab: &TabRow, ctx: &Rc<RowCtx>) -> impl View<AppState> + use<> {
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let at = Rc::clone(&anchor);
    let number = tab.index as usize;
    let button = icon_button(
        icons::MORE_HORIZ,
        format!("{} tab actions", tab.name),
        move |state: &mut AppState| open_tab_menu(&state.overlays, number, at.get()),
    )
    .ink(ctx.colors.fg_dim)
    .icon_size(MORE_MARK)
    .box_size(Size::new(MORE_BOX, MORE_BOX))
    .radius(active_theme().shape.small);
    AnchorProbe {
        child: button,
        anchor,
    }
}

fn open_tab_menu(overlays: &NavigatorController<AppState>, number: usize, anchor: Rect) {
    show_glyph_menu(
        overlays,
        anchor,
        || vec![menu_item(MENU_RENAME)],
        move |_state: &mut AppState, result: PopResult| {
            if result.take::<usize>() == Some(0) {
                run_terminal_command(TerminalCommand::RenameTab(number));
            }
        },
    );
}

/// A Glyph menu anchors in window space, and only paint learns where a widget landed.
struct AnchorProbe<V> {
    child: V,
    anchor: Rc<Cell<Rect>>,
}

struct AnchorProbeWidget {
    child: ChildPod,
    anchor: Rc<Cell<Rect>>,
}

impl<State: 'static, V: View<State>> View<State> for AnchorProbe<V> {
    type Element = AnchorProbeWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> AnchorProbeWidget {
        AnchorProbeWidget {
            child: build_child(&self.child, ctx),
            anchor: Rc::clone(&self.anchor),
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut AnchorProbeWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        // A press can land before the next paint: carry the last rect over.
        self.anchor.set(element.anchor.get());
        element.anchor = Rc::clone(&self.anchor);
        rebuild_child(&prev.child, &self.child, &mut element.child, ctx)
    }

    fn teardown(&self, element: &mut AnchorProbeWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.child, &mut element.child, ctx);
    }
}

impl Widget for AnchorProbeWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = self.child.layout_child(ctx, bc);
        self.child.set_origin(Point::ZERO);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        self.anchor
            .set(Rect::from_origin_size(ctx.origin(), self.child.size()));
        self.child.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.child, ctx, event)
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        self.child.semantics_child(ctx);
    }
}
