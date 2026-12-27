//! The sidebar column drawn from a [`SidebarModel`]: a fixed server row and Settings foot around
//! the scrolling list. [`live_model`] and [`live_actions`] wire it to the frame's shared poller.

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::text::FontWeight;
use frust::authoring::{
    BoxConstraints, BuildCtx, ChangeFlags, ChildPod, EventCtx, EventResult, InputEvent, LayoutCtx,
    PaintCtx, PaintScene, Point, Rect, SemanticsCtx, Size, Widget, build_child, rebuild_child,
    route_event_single, teardown_child,
};
use frust::icons::{ADD, SETTINGS};
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, GestureDetector, Get, GetUntracked, IconSource,
    MainAxisAlignment, NavigatorController, Padding, SizedBox, View, any, colored_box, column,
    container, icon, row, scroll_view, semantics, text,
};

use crate::AppState;
use crate::agents::AgentStatus;
use crate::connection::host_of;
use crate::features::attention::di::{WaitingAgent, expect_attention_controller, needs_you_rows};
use crate::features::monitor::di::expect_vitals_summary;
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::servers::di::{expect_servers_controller, strip_gate, use_servers_controller};
use crate::features::sessions::di::{
    NavigatorActions, ShellSessions, note_session_opened, waiting_location,
};
use crate::features::sessions::domain::entities::SessionBackend;
use crate::features::terminal::di::{TerminalCommand, run_terminal_command};
use crate::routes::Nav;
use crate::ui::agent_marks::status_glyph;
use crate::ui::backend_header::{GROUP_INDENT, backend_header};
use crate::ui::feedback;
use crate::ui::list_row::list_row;
use crate::ui::notice::{NoticeSpec, NoticeTone, notice};
use crate::ui::paint::RADIUS_FULL;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::workbench::mode::{StageMode, mode_of};
use crate::workbench::navigator::source::NavigatorSource;
use crate::workbench::server_menu::{ServerMenuActions, go_to, monitor_allowed, open_server_menu};
use crate::workbench::session_info::InfoAnchor;
use crate::workbench::shell::WorkbenchUi;

use super::model::{
    LinkState, NoticeKind, NoticeTarget, SessionEntry, SidebarInputs, SidebarModel, SidebarNotice,
};

pub const SIDEBAR_WIDTH: f64 = 248.0;
pub const SESSIONS_TITLE: &str = "SESSIONS";
pub const NEW_SESSION: &str = "New session";
pub const SETTINGS_LABEL: &str = "Settings";
pub const NONE_YET: &str = "None yet.";
pub const LOADING: &str = "Loading sessions\u{2026}";
pub const BELL_LABEL: &str = "Bell";

const SERVER_HEIGHT: f64 = 56.0;
const SERVER_SIZE: f32 = 15.0;
const HEADER_HEIGHT: f64 = 28.0;
const HEADER_SIZE: f32 = 10.0;
const HEADER_TRACKING: f32 = 1.2;
const ROW_HEIGHT: f64 = 44.0;
const TITLE_SIZE: f32 = 13.0;
const TAG_SIZE: f32 = 10.0;
const WORKING_SIZE: f32 = 11.0;
const DOT: f64 = 8.0;
const BELL_DOT: f64 = 6.0;
const CHEVRON_SIZE: f64 = 12.0;
const ADD_SIZE: f64 = 14.0;
const GEAR_SIZE: f64 = 16.0;
const ROW_GAP: f64 = 2.0;
const SECTION_GAP: f64 = 10.0;
const HAIRLINE: f64 = 1.0;

/// Two chevrons pointing apart, on a 24-unit box.
const SWITCH_MARK: IconSource = IconSource {
    d: "M 7.2 9.2 L 12 4.4 L 16.8 9.2 L 15.2 10.8 L 12 7.6 L 8.8 10.8 Z \
        M 8.8 13.2 L 12 16.4 L 15.2 13.2 L 16.8 14.8 L 12 19.6 L 7.2 14.8 Z",
    design: 24.0,
};

type Press<S> = Rc<dyn Fn(&mut S)>;
type Anchored<S> = Rc<dyn Fn(&mut S, Rect)>;
type AnchoredSession<S> = Rc<dyn Fn(&mut S, Rect, &str)>;
type Named<S> = Rc<dyn Fn(&mut S, &str)>;
type Waiting<S> = Rc<dyn Fn(&mut S, &WaitingAgent)>;

/// What the sidebar asks of its host. An anchor is the pressed row's window rect.
pub struct SidebarActions<S> {
    pub open_server_menu: Anchored<S>,
    pub open_session_info: AnchoredSession<S>,
    pub attach: Named<S>,
    pub open_new_session: Press<S>,
    pub open_settings: Press<S>,
    pub open_monitor: Press<S>,
    pub open_agent: Waiting<S>,
    pub switch_server: Named<S>,
}

pub fn sidebar<S: 'static>(
    model: &SidebarModel,
    actions: &SidebarActions<S>,
) -> impl View<S> + use<S> {
    let colors = Palette::from_theme(&active_theme());
    let server_anchor = Rc::new(Cell::new(Rect::ZERO));

    let mut list: Vec<AnyView<S>> = Vec::new();
    if let Some(spec) = &model.notice {
        list.push(any(Padding(
            bottom(spacing::SM),
            notice(notice_spec(spec, actions, &server_anchor)),
        )));
    }
    let on_open = Rc::clone(&actions.open_agent);
    let on_switch = Rc::clone(&actions.switch_server);
    if let Some(waiting) = needs_you_rows(
        &model.needs_you,
        &model.elsewhere,
        move |state: &mut S, agent: &WaitingAgent| {
            feedback::tick();
            on_open(state, agent);
        },
        move |state: &mut S, endpoint: &str| on_switch(state, endpoint),
    ) {
        list.push(any(Padding(bottom(SECTION_GAP), waiting)));
    }
    // Each group's header names its multiplexer; the section header stands only over no sessions.
    if model.is_empty() {
        list.push(any(section_header(&colors)));
        list.push(any(empty_line(model.loaded, &colors)));
    }
    for group in &model.groups {
        list.push(any(backend_header(
            group.backend.into(),
            HEADER_HEIGHT,
            spacing::MD,
            &colors,
        )));
        for entry in &group.entries {
            list.push(any(session_row(entry, actions, &colors)));
        }
    }
    if model.can_create {
        let on_new = Rc::clone(&actions.open_new_session);
        list.push(any(list_row(NEW_SESSION)
            .leading(icon(ADD).size(ADD_SIZE).color(colors.fg_muted))
            .title_ink(colors.fg_muted)
            .height(ROW_HEIGHT)
            .title_size(TITLE_SIZE)
            .on_press(move |state: &mut S| on_new(state))));
    }

    let body = column::<S>()
        .child(server_row(model, actions, server_anchor, &colors))
        .flex(
            1,
            scroll_view(Padding(
                EdgeInsets::symmetric(spacing::SM, spacing::XS),
                column::<S>()
                    .children(list)
                    .gap(ROW_GAP)
                    .cross_axis(CrossAxisAlignment::Stretch),
            )),
        )
        .child(foot(actions, &colors))
        .cross_axis(CrossAxisAlignment::Stretch);
    SizedBox::<S>(Some(SIDEBAR_WIDTH), None).child(container(body).fill(colors.surface))
}

/// The column before a server is known: the list still loading above the Settings foot.
pub fn sidebar_pending<S: 'static>(actions: &SidebarActions<S>) -> impl View<S> + use<S> {
    let colors = Palette::from_theme(&active_theme());
    let list = column::<S>()
        .child(section_header(&colors))
        .child(empty_line(false, &colors))
        .cross_axis(CrossAxisAlignment::Stretch);
    let body = column::<S>()
        .flex(
            1,
            Padding(EdgeInsets::symmetric(spacing::SM, spacing::XS), list),
        )
        .child(foot(actions, &colors))
        .cross_axis(CrossAxisAlignment::Stretch);
    SizedBox::<S>(Some(SIDEBAR_WIDTH), None).child(container(body).fill(colors.surface))
}

fn foot<S: 'static>(actions: &SidebarActions<S>, colors: &Palette) -> impl View<S> + use<S> {
    let on_settings = Rc::clone(&actions.open_settings);
    let settings = list_row(SETTINGS_LABEL)
        .leading(icon(SETTINGS).size(GEAR_SIZE).color(colors.fg_muted))
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .on_press(move |state: &mut S| on_settings(state));
    column::<S>()
        .child(SizedBox::<S>(None, Some(HAIRLINE)).child(colored_box::<S>().fill(colors.hairline)))
        .child(Padding(EdgeInsets::all(spacing::SM), settings))
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn bottom(gap: f64) -> EdgeInsets {
    EdgeInsets {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: gap,
    }
}

fn gap<S: 'static>(width: f64) -> impl View<S> {
    SizedBox::<S>(Some(width), None)
}

fn server_row<S: 'static>(
    model: &SidebarModel,
    actions: &SidebarActions<S>,
    anchor: Rc<Cell<Rect>>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let tone = match model.server.link {
        LinkState::Connected => colors.success,
        LinkState::Reconnecting => colors.warning,
        LinkState::Offline => colors.error,
    };
    let title = text(model.server.label.clone())
        .style(
            inked(&theme.type_scale.title_small, colors.fg)
                .with_size(SERVER_SIZE)
                .with_weight(FontWeight::BOLD),
        )
        .max_lines(1);
    let face = row::<S>()
        .child(
            colored_box::<S>()
                .size(DOT, DOT)
                .radius(RADIUS_FULL)
                .fill(tone),
        )
        .child(gap(SECTION_GAP))
        .flex(1, title)
        .child(gap(SECTION_GAP))
        .child(icon(SWITCH_MARK).size(CHEVRON_SIZE).color(colors.fg_muted))
        .cross_axis(CrossAxisAlignment::Center);
    let (open, at) = (Rc::clone(&actions.open_server_menu), Rc::clone(&anchor));
    let press = GestureDetector(
        SizedBox::<S>(None, Some(SERVER_HEIGHT))
            .child(Padding(EdgeInsets::symmetric(spacing::BASE, 0.0), face)),
    )
    .on_tap(move |state: &mut S| open(state, at.get()));
    Padding(
        EdgeInsets {
            left: spacing::SM,
            top: spacing::SM,
            right: spacing::SM,
            bottom: spacing::TIGHT,
        },
        AnchorProbe {
            child: semantics(press)
                .button()
                .label(model.server.accessibility_label()),
            anchor,
        },
    )
}

fn notice_spec<S: 'static>(
    spec: &SidebarNotice,
    actions: &SidebarActions<S>,
    server_anchor: &Rc<Cell<Rect>>,
) -> NoticeSpec<S> {
    let tone = match spec.kind {
        NoticeKind::Link => NoticeTone::Link,
        NoticeKind::Security | NoticeKind::Health => NoticeTone::Danger,
        NoticeKind::Access => NoticeTone::Info,
        NoticeKind::Update => NoticeTone::Neutral,
    };
    let mut shown = NoticeSpec::new(tone, spec.title.clone());
    if let Some(detail) = &spec.detail {
        shown = shown.detail(detail.clone());
    }
    let Some((label, target)) = spec.action else {
        return shown;
    };
    let press: Press<S> = match target {
        NoticeTarget::Servers => {
            let (open, at) = (
                Rc::clone(&actions.open_server_menu),
                Rc::clone(server_anchor),
            );
            Rc::new(move |state: &mut S| open(state, at.get()))
        }
        NoticeTarget::Settings => Rc::clone(&actions.open_settings),
        NoticeTarget::Monitor => Rc::clone(&actions.open_monitor),
    };
    shown.action(label, move |state: &mut S| press(state))
}

fn section_header<S: 'static>(colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let title = text(SESSIONS_TITLE)
        .style(inked(&theme.type_scale.label_small, colors.fg_dim).with_size(HEADER_SIZE))
        .weight(FontWeight::MEDIUM)
        .letter_spacing(HEADER_TRACKING)
        .heading(2);
    SizedBox::<S>(None, Some(HEADER_HEIGHT)).child(Padding(
        EdgeInsets::symmetric(spacing::MD, 0.0),
        column::<S>()
            .child(title)
            .main_axis(MainAxisAlignment::Center),
    ))
}

fn empty_line<S: 'static>(loaded: bool, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let line = if loaded { NONE_YET } else { LOADING };
    Padding(
        EdgeInsets::symmetric(spacing::MD, spacing::SM),
        text(line).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
    )
}

pub(in crate::workbench) fn session_row<S: 'static>(
    entry: &SessionEntry,
    actions: &SidebarActions<S>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let mut marks: Vec<AnyView<S>> = Vec::new();
    if entry.working > 0 {
        marks.push(any(working_mark::<S>(entry.working, colors)));
        marks.push(any(gap::<S>(spacing::SM)));
    }
    if entry.bell {
        let dot = colored_box::<S>()
            .size(BELL_DOT, BELL_DOT)
            .radius(RADIUS_FULL)
            .fill(colors.warning);
        marks.push(any(semantics(dot).label(BELL_LABEL)));
        marks.push(any(gap::<S>(spacing::SM)));
    }
    if let Some(tag) = entry.tag {
        let tag_style = inked(&theme.type_scale.label_small, colors.fg_dim).with_size(TAG_SIZE);
        marks.push(any(text(tag).style(tag_style)));
    }
    let trailing = row::<S>()
        .children(marks)
        .cross_axis(CrossAxisAlignment::Center);

    let attach = Rc::clone(&actions.attach);
    let (held, held_id, held_at) = (
        Rc::clone(&actions.open_session_info),
        entry.id.clone(),
        Rc::clone(&anchor),
    );
    let (clicked, clicked_id, clicked_at) =
        (Rc::clone(&held), entry.id.clone(), Rc::clone(&anchor));
    let id = entry.id.clone();
    let mut view = list_row(entry.name.clone())
        .selected(entry.selected)
        .indent(GROUP_INDENT)
        .dim(entry.saved)
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .trailing(trailing)
        .on_press(move |state: &mut S| {
            feedback::tick();
            attach(state, &id);
        })
        .on_long_press(move |state: &mut S| held(state, held_at.get(), &held_id))
        .on_secondary_tap(move |state: &mut S, _| clicked(state, clicked_at.get(), &clicked_id));
    // A live row steps back from the selected one; a saved row stays dim.
    if !(entry.selected || entry.saved) {
        view = view.title_ink(colors.fg_muted);
    }
    AnchorProbe {
        child: view,
        anchor,
    }
}

fn working_label(count: u32) -> String {
    let noun = if count == 1 { "agent" } else { "agents" };
    format!("{count} {noun} working")
}

fn working_mark<S: 'static>(count: u32, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let mark = format!("{} {count}", status_glyph(AgentStatus::Working));
    // The design's working cyan: `status_tone` stays success everywhere else.
    let style = inked(&theme.type_scale.body_small, colors.cyan).with_size(WORKING_SIZE);
    semantics(text(mark).style(style))
        .merged(true)
        .label(working_label(count))
}

/// A popover anchors in window space, and only paint learns where a row landed.
struct AnchorProbe<V> {
    child: V,
    anchor: Rc<Cell<Rect>>,
}

struct AnchorProbeWidget {
    child: ChildPod,
    anchor: Rc<Cell<Rect>>,
}

impl<S: 'static, V: View<S>> View<S> for AnchorProbe<V> {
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

    frust::authoring::visit_children!(child);
}

/// The sidebar's model from the frame's shared source. Tracked; `None` while no server is known.
/// Call it where an owner is ambient.
pub fn live_model(source: &Rc<NavigatorSource>) -> Option<SidebarModel> {
    let sessions = source.sessions();
    let ShellSessions {
        controller,
        connection,
    } = &sessions;
    let info = connection.server_info.get();
    let connected = connection.connected.get();
    let connecting = connection.connecting.get();
    let switcher = use_servers_controller();
    let banner = switcher.as_ref().and_then(|servers| servers.banner.get());
    // A dial still inside the banner's delay stays silent, as the phone's notice does.
    let offline = switcher
        .as_ref()
        .and_then(|servers| servers.offline_host())
        .filter(|_| !connecting);
    let reconnecting = switcher
        .as_ref()
        .map_or(connecting, |servers| servers.reconnecting());
    let update = switcher
        .as_ref()
        .and_then(|servers| servers.observe_update_notice());
    let label = info
        .as_ref()
        .map(|info| host_of(&info.endpoint).to_string())
        .or_else(|| offline.clone())?;

    let feature = ProFeature::ServerMonitor;
    let vitals = expect_vitals_summary();
    let usable = vitals.available.get() && expect_pro_controller().can_use(feature);
    let health = usable.then(|| vitals.summary.get()).flatten();

    let attention = expect_attention_controller();
    attention.refresh(controller);
    let needs_you = attention.waiting(&sessions);

    let backends: Vec<SessionBackend> = info
        .iter()
        .flat_map(|info| &info.available_backends)
        .filter_map(|backend| {
            [
                SessionBackend::Zellij,
                SessionBackend::Herdr,
                SessionBackend::Tmux,
                SessionBackend::Rex,
            ]
            .into_iter()
            .find(|known| known.label() == backend.label())
        })
        .collect();
    let attached = source.attached.get();
    Some(SidebarModel::build(SidebarInputs {
        label: &label,
        connected,
        banner,
        offline,
        reconnecting,
        trust: info.as_ref().map(|info| info.trust_mode),
        read_only: info.as_ref().is_some_and(|info| info.is_read_only),
        health: health.as_ref(),
        update,
        backends: &backends,
        sessions: &controller.sessions.get(),
        loaded: controller.loaded.get(),
        attached: attached.as_ref().map(|view| view.session_id.as_str()),
        needs_you,
        elsewhere: attention.elsewhere(),
    }))
}

/// The sidebar's actions inside the app: `inner` is the stage's navigator. Call it where an owner
/// is ambient.
pub fn live_actions(
    nav: &Nav,
    inner: &NavigatorController<AppState>,
    source: &Rc<NavigatorSource>,
) -> SidebarActions<AppState> {
    let ShellSessions {
        controller,
        connection,
    } = source.sessions();
    let actions = NavigatorActions::new(inner, controller);
    let (attach, create) = (actions.clone(), actions);
    let (attach_nav, attach_source) = (nav.clone(), Rc::clone(source));
    let (menu_nav, settings_nav, monitor_nav, agent_nav, switch_nav) = (
        nav.clone(),
        nav.clone(),
        nav.clone(),
        nav.clone(),
        nav.clone(),
    );
    let agent_link = connection;
    let switcher = expect_servers_controller();
    let pro = expect_pro_controller();
    let menu = ServerMenuActions::on_stage(nav);
    SidebarActions {
        open_server_menu: Rc::new(move |state: &mut AppState, anchor| {
            open_server_menu(state, &menu_nav, anchor, menu.clone());
        }),
        open_session_info: Rc::new(|_: &mut AppState, anchor, id: &str| {
            WorkbenchUi::ensure().open_session_info(id.to_string(), InfoAnchor::Row(anchor));
        }),
        attach: Rc::new(move |state: &mut AppState, id: &str| {
            // The session already on the stage is where the press would lead.
            let on_stage = mode_of(&attach_nav.route_observer().path()) == Some(StageMode::Session)
                && attach_source
                    .attached
                    .get_untracked()
                    .is_some_and(|view| view.session_id == id);
            if !on_stage {
                attach.attach(state, id);
            }
        }),
        open_new_session: Rc::new(move |state: &mut AppState| {
            create.open_new_session_dialog(state)
        }),
        open_settings: Rc::new(move |_: &mut AppState| go_to(&settings_nav, StageMode::Settings)),
        open_monitor: Rc::new(move |state: &mut AppState| {
            if monitor_allowed(&pro, &state.overlays) {
                go_to(&monitor_nav, StageMode::Monitor);
            }
        }),
        open_agent: Rc::new(move |_: &mut AppState, agent: &WaitingAgent| {
            let endpoint = agent_link.server_info.get_untracked();
            open_agent_pane(&agent_nav, endpoint.map(|info| info.endpoint), agent);
        }),
        switch_server: Rc::new(move |state: &mut AppState, endpoint: &str| {
            let gate = strip_gate(&state.overlays, &switch_nav);
            switcher.select_endpoint(endpoint.to_string(), &gate);
        }),
    }
}

/// Goes to an agent's pane and records the open of its session on `endpoint`.
pub(crate) fn open_agent_pane(nav: &Nav, endpoint: Option<String>, agent: &WaitingAgent) {
    if let Some(endpoint) = endpoint {
        note_session_opened(&endpoint, &agent.session_id);
    }
    open_waiting(nav, agent);
}

/// The waiting pane: focused in place when its session is already attached, else opened.
fn open_waiting(nav: &Nav, agent: &WaitingAgent) {
    let attached = NavigatorSource::current()
        .and_then(|source| source.attached.get_untracked())
        .is_some_and(|view| view.session_id == agent.session_id);
    if attached
        && let Some(tab) = agent.tab
        && run_terminal_command(TerminalCommand::FocusPane {
            tab,
            pane: agent.pane_id,
        })
    {
        return;
    }
    nav.open_terminal(&waiting_location(agent));
}
