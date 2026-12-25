//! Overview, the map on the `/sessions` route while the workbench is on: a pan/zoom canvas
//! holding one region per server, and the filter and zoom controls the page bar shows.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use frust::authoring::text::TextOverflow;
use frust::authoring::{PaintScene, Point, Rect, Role, Size, Vec2};
use frust::{
    AnyView, ConstrainedBox, CrossAxisAlignment, EdgeInsets, GestureDetector, Get, GetUntracked,
    NavigatorController, Owner, Padding, PanZoomController, PanZoomTransform, PopResult, RwSignal,
    Set, SizedBox, View, any, canvas, column, container, icons, pan_zoom, row, semantics,
    spawn_local, stack, text, wrap,
};
use frust_glyph::{MenuEntry, menu_item, menu_item_danger, show_glyph_menu};

use crate::AppState;
use crate::connection::ConnectionController;
use crate::features::connect::domain::entities::epoch_millis;
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ProFeature;
use crate::features::servers::di::{expect_servers_controller, strip_gate};
use crate::features::sessions::di::{SessionsController, ShellSessions};
use crate::features::terminal::di::discard_parked_terminal;
use crate::routes::app_nav;
use crate::ui::backend_mark::backend_mark;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::workbench::navigator::source::NavigatorSource;
use crate::workbench::session_info::{InfoAnchor, KILL_LABEL, RENAME_LABEL, SESSION_INFO_LABEL};
use crate::workbench::shell::{WorkbenchUi, resume_target};
use crate::workbench::stage::AnchorProbe;
use crate::workbench::stage::tab_bar::MENU_DETACH;

use super::model::{
    MapAction, MapAttached, MapInput, MapLive, MapTarget, RegionState, Scope, ServerRegion,
    SessionCard, ZoomLevel, build, scope_choices,
};
use super::thumb::{THUMB_W, ThumbHandlers, tab_thumb};

/// The server filter's spoken name; the choice in effect follows it.
pub const SERVER_FILTER_LABEL: &str = "Server filter";
pub const ZOOM_OUT_LABEL: &str = "Zoom out";
pub const ZOOM_IN_LABEL: &str = "Zoom in";
pub const UNLOCK_CAPTION: &str = "tap to unlock";
pub const NO_SNAPSHOT_CAPTION: &str = "no snapshot yet";
pub const HINT: &str = "tap a tab to open it \u{b7} long-press for tab and session actions \u{b7} \
                        pinch out on the stage to come back here";
const REGION_WIDTH: f64 = 960.0;
const CARD_MAX_COLUMNS: usize = 3;
const GAP: f64 = 8.0;
const CARD_PAD: f64 = 12.0;
const REGION_PAD: f64 = 16.0;
const FILTER_MAX_WIDTH: f64 = 240.0;
const CANVAS_MARGIN: f64 = 32.0;
const DOT_STEP: f64 = 24.0;
const SWITCH_WAIT: Duration = Duration::from_secs(30);
const SWITCH_POLL: Duration = Duration::from_millis(50);

pub type OpenTab = Rc<dyn Fn(&str, u32)>;

/// What the map needs from the sessions page and the app, as handles and closures so the view
/// names no feature presentation type.
#[derive(Clone)]
pub struct MapEnv {
    pub sessions: Arc<SessionsController>,
    pub connection: Arc<ConnectionController>,
    pub overlays: NavigatorController<AppState>,
    pub open_tab: OpenTab,
    pub attach: Rc<dyn Fn(&str)>,
    pub rename: Rc<dyn Fn(&str)>,
    pub kill: Rc<dyn Fn(&str)>,
    /// Opens the new-session dialog with its multiplexer choice.
    pub new_session: Rc<dyn Fn()>,
}

#[derive(Clone)]
struct MapUi {
    scope: RwSignal<Scope>,
    zoom: RwSignal<ZoomLevel>,
    canvas: PanZoomController,
    placed: Rc<Cell<bool>>,
}

thread_local! {
    static UI: RefCell<Option<MapUi>> = const { RefCell::new(None) };
}

fn in_root_owner<T>(make: impl FnOnce() -> T) -> T {
    let Some(mut owner) = Owner::current() else {
        return make();
    };
    while let Some(parent) = owner.parent() {
        owner = parent;
    }
    owner.with(make)
}

impl MapUi {
    fn ensure() -> MapUi {
        UI.with(|cell| {
            if let Some(ui) = cell.borrow().as_ref()
                && ui.zoom.try_get_untracked().is_some()
            {
                return ui.clone();
            }
            let ui = in_root_owner(|| MapUi {
                scope: RwSignal::new(Scope::default()),
                zoom: RwSignal::new(ZoomLevel::default()),
                canvas: PanZoomController::new(),
                placed: Rc::new(Cell::new(false)),
            });
            *cell.borrow_mut() = Some(ui.clone());
            ui
        })
    }

    /// Puts the canvas at the default zoom once it has laid out; a command recorded before then
    /// is lost to the widget's attach.
    fn place(&self) {
        if !self.placed.get() && self.canvas.viewport_size().width > 0.0 {
            self.placed.set(true);
            self.canvas.jump_to(
                ZoomLevel::default().scale(),
                Vec2::new(CANVAS_MARGIN, CANVAS_MARGIN),
            );
        }
    }

    /// Moves to `level`, keeping the content point at the viewport's centre where it was.
    fn zoom_to(&self, level: ZoomLevel) {
        let now = self.canvas.transform();
        let centre = self.canvas.viewport_size().to_vec2() / 2.0;
        let target = level.scale();
        let ratio = if now.scale > 0.0 {
            target / now.scale
        } else {
            1.0
        };
        let offset = centre - (centre - now.offset) * ratio;
        self.canvas.jump_to(target, offset);
        self.zoom.set(level);
    }

    /// Filters to `scope` and returns to the top: panning is unbounded, so the regions left could
    /// otherwise be out of view.
    fn show(&self, scope: Scope) {
        self.scope.set(scope);
        self.canvas.jump_to(
            self.canvas.transform().scale,
            Vec2::new(CANVAS_MARGIN, CANVAS_MARGIN),
        );
    }
}

/// Where the canvas stands, for tests that aim a press at what the semantics tree reports.
pub fn canvas_transform_for_tests() -> Option<PanZoomTransform> {
    UI.with(|cell| cell.borrow().as_ref().map(|ui| ui.canvas.transform()))
}

/// The session on the stage, or else the one the pages go back to.
fn attached_on_map(
    sessions: &Arc<SessionsController>,
    connection: &Arc<ConnectionController>,
) -> Option<MapAttached> {
    let mounted = NavigatorSource::current().and_then(|source| source.attached.get());
    if let Some(view) = mounted {
        return Some(MapAttached {
            tab: view
                .tabs
                .iter()
                .find(|tab| tab.is_active)
                .map(|tab| tab.index),
            session_id: view.session_id,
        });
    }
    let shell = ShellSessions {
        controller: Arc::clone(sessions),
        connection: Arc::clone(connection),
    };
    resume_target(&shell).map(|target| MapAttached {
        session_id: target.session,
        tab: None,
    })
}

/// Overview's summary and its trailing controls, the server filter and zoom, for the page bar.
pub(crate) fn page_controls(shell: &ShellSessions) -> (String, AnyView<AppState>) {
    let ui = MapUi::ensure();
    let colors = Palette::from_theme(&active_theme());
    let faces = expect_servers_controller().strip_faces();
    let info = shell.connection.server_info.get();
    let sessions = shell.controller.sessions.get();
    let scope = ui.scope.get();
    let input = MapInput {
        live: info.as_ref().map(|info| MapLive {
            info,
            sessions: &sessions,
            agents_of: None,
            agents: &[],
        }),
        attached: None,
        faces: &faces,
        scope: &scope,
        servers_blocked: false,
        now_ms: epoch_millis(),
    };
    let regions = build(&input);
    let cards = regions.iter().map(|region| region.sessions.len()).sum();
    let summary = summary(cards, regions.len());
    let filter = server_filter(&ui, scope.resolved(&faces), scope_choices(&input), &colors);
    let controls = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(filter)
        .child(SizedBox::<AppState>(Some(8.0), None))
        .child(zoom_controls(&ui, &colors));
    (summary, any(controls))
}

/// `8 sessions on 2 servers`.
fn summary(sessions: usize, servers: usize) -> String {
    let plural = |count: usize, noun: &str| match count {
        1 => format!("1 {noun}"),
        _ => format!("{count} {noun}s"),
    };
    format!(
        "{} on {}",
        plural(sessions, "session"),
        plural(servers, "server")
    )
}

/// The body the sessions route shows in place of its master-detail.
pub fn map_body<S: 'static>(env: MapEnv) -> AnyView<S> {
    let ui = MapUi::ensure();
    ui.place();
    let colors = Palette::from_theme(&active_theme());
    let faces = expect_servers_controller().strip_faces();
    let info = env.connection.server_info.get();
    let sessions = env.sessions.sessions.get();
    let agents = env.sessions.agents.get();
    let agents_of = env.sessions.agents_of.get();
    let attached = attached_on_map(&env.sessions, &env.connection);
    let scope = ui.scope.get();
    let input = MapInput {
        live: info.as_ref().map(|info| MapLive {
            info,
            sessions: &sessions,
            agents_of: agents_of.as_deref(),
            agents: &agents,
        }),
        attached: attached.as_ref(),
        faces: &faces,
        scope: &scope,
        servers_blocked: !expect_pro_controller().can_use(ProFeature::MultipleServers),
        now_ms: epoch_millis(),
    };
    let regions = build(&input);
    let env = Rc::new(env);
    let regions: Vec<AnyView<S>> = regions
        .iter()
        .map(|region| region_view(region, &env, &colors))
        .collect();
    let mut content = column::<S>().cross_axis(CrossAxisAlignment::Start);
    for region in regions {
        content = content
            .child(region)
            .child(SizedBox::<S>(None, Some(CANVAS_MARGIN)));
    }
    let surface = pan_zoom(content)
        .min_scale(ZoomLevel::MIN.scale())
        .max_scale(ZoomLevel::MAX.scale())
        .controller(ui.canvas.clone())
        .on_transform({
            let zoom = ui.zoom;
            move |_state: &mut S, transform: PanZoomTransform| {
                zoom.set(ZoomLevel::nearest(transform.scale * 100.0));
            }
        });
    let body = stack().child(dotted_ground::<S>(&colors)).child(surface);
    let hint = Padding(
        EdgeInsets::symmetric(16.0, 8.0),
        text(HINT).style(inked(
            &active_theme().type_scale.label_small,
            colors.fg_faintest,
        )),
    );
    any(column::<S>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .flex(1, body)
        .child(hint))
}

fn dotted_ground<S: 'static>(colors: &Palette) -> impl View<S> + use<S> {
    let dot = colors.rule;
    canvas::<S, _>(move |scene: &mut dyn PaintScene, size: Size, _ctx| {
        let mut y = DOT_STEP / 2.0;
        while y < size.height {
            let mut x = DOT_STEP / 2.0;
            while x < size.width {
                scene.fill_rounded_rect(Point::new(x, y), Size::new(2.0, 2.0), 1.0, dot);
                x += DOT_STEP;
            }
            y += DOT_STEP;
        }
    })
    .on_hit(|_, _| false)
}

/// The one dropdown that says which servers the map shows, over a menu of every choice.
fn server_filter(
    ui: &MapUi,
    scope: Scope,
    choices: Vec<(Scope, String)>,
    colors: &Palette,
) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let current = choices
        .iter()
        .find(|(choice, _)| *choice == scope)
        .map_or_else(String::new, |(_, name)| name.clone());
    let style = inked(&theme.type_scale.label_medium, colors.fg);
    let face = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(
            ConstrainedBox().max_width(FILTER_MAX_WIDTH).child(
                text(current.clone())
                    .style(style)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            ),
        )
        .child(SizedBox::<AppState>(Some(6.0), None))
        .child(text("\u{25be}").style(inked(&theme.type_scale.label_medium, colors.fg_dim)));
    let anchor = Rc::new(Cell::new(Rect::ZERO));
    let press = {
        let (ui, at) = (ui.clone(), Rc::clone(&anchor));
        GestureDetector(
            container(Padding(EdgeInsets::symmetric(12.0, 6.0), face))
                .border(colors.hairline_strong, 1.0)
                .radius(8.0),
        )
        .on_tap(move |state: &mut AppState| {
            open_filter_menu(&ui, &state.overlays, at.get(), &choices, &scope);
        })
    };
    AnchorProbe {
        child: semantics(press)
            .label(format!("{SERVER_FILTER_LABEL}: {current}"))
            .role(Role::Button),
        anchor,
    }
}

fn open_filter_menu(
    ui: &MapUi,
    overlays: &NavigatorController<AppState>,
    anchor: Rect,
    choices: &[(Scope, String)],
    current: &Scope,
) {
    let entries: Vec<MenuEntry> = choices
        .iter()
        .map(|(choice, name)| {
            let entry = menu_item(name.clone());
            if choice == current {
                entry.icon(icons::CHECK)
            } else {
                entry
            }
        })
        .collect();
    let scopes: Vec<Scope> = choices.iter().map(|(choice, _)| choice.clone()).collect();
    let ui = ui.clone();
    show_glyph_menu(
        overlays,
        anchor,
        move || entries.clone(),
        move |_state: &mut AppState, result: PopResult| {
            if let Some(scope) = result.take::<usize>().and_then(|at| scopes.get(at)) {
                ui.show(scope.clone());
            }
        },
    );
}

fn zoom_controls(ui: &MapUi, colors: &Palette) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let level = ui.zoom.get();
    let step = |label: &'static str, glyph: &'static str, enabled: bool, target: ZoomLevel| {
        let ui = ui.clone();
        let tone = if enabled {
            colors.fg
        } else {
            colors.fg_faintest
        };
        let press = GestureDetector(Padding(
            EdgeInsets::symmetric(10.0, 6.0),
            text(glyph).style(inked(&theme.type_scale.title_small, tone)),
        ))
        .on_tap(move |_state: &mut AppState| {
            if enabled {
                ui.zoom_to(target);
            }
        });
        semantics(press).label(label).role(Role::Button)
    };
    row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(step(
            ZOOM_OUT_LABEL,
            "\u{2212}",
            level.can_zoom_out(),
            level.zoomed_out(),
        ))
        .child(text(level.label()).style(inked(&theme.type_scale.label_medium, colors.fg_dim)))
        .child(step(
            ZOOM_IN_LABEL,
            "+",
            level.can_zoom_in(),
            level.zoomed_in(),
        ))
}

fn region_view<S: 'static>(
    region: &ServerRegion,
    env: &Rc<MapEnv>,
    colors: &Palette,
) -> AnyView<S> {
    let theme = active_theme();
    let legend =
        text(region.title.clone()).style(inked(&theme.type_scale.label_small, colors.fg_dim));
    let mut cards = wrap::<S>().spacing(14.0).run_spacing(14.0);
    for card in &region.sessions {
        cards = cards.child(card_view(card, env, colors));
    }
    let body: AnyView<S> = match (&region.state, &region.action) {
        (RegionState::Locked, Some(unlock)) => {
            let (env, target) = (Rc::clone(env), unlock.clone());
            let tile = column::<S>()
                .cross_axis(CrossAxisAlignment::Start)
                .child(
                    text(NO_SNAPSHOT_CAPTION)
                        .style(inked(&theme.type_scale.body_small, colors.fg_faintest)),
                )
                .child(
                    text(UNLOCK_CAPTION).style(inked(&theme.type_scale.body_small, colors.amber)),
                );
            let press = GestureDetector(tile).on_tap(move |_state: &mut S| run(&env, &target));
            any(semantics(press)
                .label(format!("Unlock {}", region.title))
                .role(Role::Button))
        }
        (RegionState::Never | RegionState::Failed, _) => any(text(NO_SNAPSHOT_CAPTION)
            .style(inked(&theme.type_scale.body_small, colors.fg_faintest))),
        _ => any(cards),
    };
    let framed = container(Padding(
        EdgeInsets::all(REGION_PAD),
        column::<S>()
            .cross_axis(CrossAxisAlignment::Start)
            .child(legend)
            .child(SizedBox::<S>(None, Some(10.0)))
            .child(body),
    ))
    .border(colors.rule, 1.0)
    .radius(16.0);
    any(
        semantics(SizedBox::<S>(Some(REGION_WIDTH), None).child(framed))
            .label(region.title.clone()),
    )
}

fn card_width(tabs: usize) -> f64 {
    let columns = tabs.clamp(1, CARD_MAX_COLUMNS) as f64;
    columns * THUMB_W + (columns - 1.0) * GAP + 2.0 * CARD_PAD
}

fn card_view<S: 'static>(card: &SessionCard, env: &Rc<MapEnv>, colors: &Palette) -> AnyView<S> {
    let theme = active_theme();
    let mut head = row::<S>().cross_axis(CrossAxisAlignment::Center);
    if let Some(backend) = card.backend {
        head = head
            .child(backend_mark::<S>(backend.into(), 14.0))
            .child(SizedBox::<S>(Some(6.0), None));
    }
    head = head
        .child(text(card.name.clone()).style(inked(&theme.type_scale.label_medium, colors.fg)))
        .child(SizedBox::<S>(Some(8.0), None))
        .child(
            text(card.subtitle.clone()).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        );
    let open = {
        let (env, target) = (Rc::clone(env), card.target.clone());
        GestureDetector(head).on_tap(move |_state: &mut S| run(&env, &target))
    };
    let open = {
        let hold = card_hold(card, env);
        open.on_long_press_end(move |_state: &mut S, details| hold(details.global_position))
    };
    let mut body = column::<S>()
        .cross_axis(CrossAxisAlignment::Start)
        .child(
            semantics(open)
                .label(card.name.clone())
                .role(Role::Button)
                .merged(true),
        )
        .child(SizedBox::<S>(None, Some(GAP)));
    if let Some(caption) = &card.caption {
        body = body.child(
            text(caption.clone()).style(inked(&theme.type_scale.label_small, colors.fg_faintest)),
        );
    }
    let mut thumbs = wrap::<S>().spacing(GAP).run_spacing(GAP);
    for thumb in &card.tabs {
        let (open_env, target) = (Rc::clone(env), thumb.target.clone());
        let hold_env = Rc::clone(env);
        let target_for_menu = thumb.target.clone();
        thumbs = thumbs.child(tab_thumb::<S>(
            &card.name,
            thumb,
            colors,
            ThumbHandlers {
                open: Rc::new(move || run(&open_env, &target)),
                hold: Rc::new(move |at| {
                    open_menu(&hold_env, at, tab_entries(), &target_for_menu, None);
                }),
            },
        ));
    }
    body = body.child(thumbs);
    let fill = if card.is_attached {
        colors.selected
    } else {
        colors.surface
    };
    let width = card_width(card.tabs.len());
    any(SizedBox::<S>(Some(width), None).child(
        container(Padding(EdgeInsets::all(CARD_PAD), body))
            .fill(fill)
            .border(colors.rule, 1.0)
            .radius(12.0),
    ))
}

fn card_hold(card: &SessionCard, env: &Rc<MapEnv>) -> Rc<dyn Fn(Point)> {
    let (env, actions, target, id, live) = (
        Rc::clone(env),
        card.actions.clone(),
        card.target.clone(),
        card.id.clone(),
        card.live,
    );
    Rc::new(move |at| {
        let entries = card_entries(&actions, live);
        open_menu(&env, at, entries, &target, Some(&id));
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Act(MapAction),
    Info,
}

fn tab_entries() -> Vec<(Choice, MenuEntry)> {
    vec![(Choice::Act(MapAction::Open), menu_item("Open"))]
}

/// A card's long-press: Open, then Session info for a session of the connected server (the popover
/// reads its list), then whichever session actions the card allows.
fn card_entries(actions: &[MapAction], live: bool) -> Vec<(Choice, MenuEntry)> {
    let mut entries = tab_entries();
    if live {
        entries.push((Choice::Info, menu_item(SESSION_INFO_LABEL)));
    }
    for action in [MapAction::Rename, MapAction::Detach, MapAction::Kill] {
        if !actions.contains(&action) {
            continue;
        }
        let entry = match action {
            MapAction::Rename => menu_item(RENAME_LABEL),
            MapAction::Kill => menu_item_danger(KILL_LABEL),
            _ => menu_item(MENU_DETACH),
        };
        entries.push((Choice::Act(action), entry));
    }
    entries
}

fn open_menu(
    env: &Rc<MapEnv>,
    at: Point,
    entries: Vec<(Choice, MenuEntry)>,
    target: &MapTarget,
    session: Option<&str>,
) {
    let choices: Vec<Choice> = entries.iter().map(|(choice, _)| *choice).collect();
    let (env, target, session) = (Rc::clone(env), target.clone(), session.map(str::to_string));
    let anchor = Rect::from_origin_size(at, Size::new(1.0, 1.0));
    show_glyph_menu(
        &env.overlays.clone(),
        anchor,
        move || entries.iter().map(|(_, entry)| entry.clone()).collect(),
        move |_state: &mut AppState, result: PopResult| {
            let Some(choice) = result.take::<usize>().and_then(|i| choices.get(i).copied()) else {
                return;
            };
            match (choice, session.as_deref()) {
                (Choice::Act(MapAction::Open), _) => run(&env, &target),
                (Choice::Info, Some(id)) => {
                    WorkbenchUi::ensure()
                        .open_session_info(id.to_string(), InfoAnchor::Row(anchor));
                }
                (Choice::Act(MapAction::Rename), Some(id)) => (env.rename)(id),
                (Choice::Act(MapAction::Kill), Some(id)) => (env.kill)(id),
                (Choice::Act(MapAction::Detach), _) => detach(),
                _ => {}
            }
        },
    );
}

fn detach() {
    discard_parked_terminal();
    WorkbenchUi::ensure().forget_terminal();
    if let Some(source) = NavigatorSource::current() {
        source.follow_attached(None);
    }
}

/// Carries out what a tap on the map asked for.
fn run(env: &Rc<MapEnv>, target: &MapTarget) {
    match target {
        MapTarget::OpenTab { session, tab } => (env.open_tab)(session, *tab),
        MapTarget::SwitchOpen {
            endpoint,
            session,
            tab,
        } => {
            let (env_then, session, tab) = (Rc::clone(env), session.clone(), *tab);
            switch_then(env, endpoint, move || (env_then.open_tab)(&session, tab));
        }
        MapTarget::Resurrect {
            endpoint: None,
            session,
        } => (env.attach)(session),
        MapTarget::Resurrect {
            endpoint: Some(endpoint),
            session,
        } => {
            let (env_then, session) = (Rc::clone(env), session.clone());
            switch_then(env, endpoint, move || (env_then.attach)(&session));
        }
        MapTarget::Unlock { endpoint } => switch_then(env, endpoint, || {}),
        MapTarget::Paywall => {
            let gate = strip_gate(&env.overlays, &app_nav());
            (gate.paywall)(Rc::new(|| {}));
        }
    }
}

/// Runs the switcher's select path for `endpoint`, then `then` once that server is the live one.
fn switch_then(env: &Rc<MapEnv>, endpoint: &str, then: impl FnOnce() + 'static) {
    let switcher = expect_servers_controller();
    let gate = strip_gate(&env.overlays, &app_nav());
    switcher.select_endpoint(endpoint.to_string(), &gate);
    let (connection, sessions) = (Arc::clone(&env.connection), Arc::clone(&env.sessions));
    let endpoint = endpoint.to_string();
    spawn_local(async move {
        let deadline = Instant::now() + SWITCH_WAIT;
        loop {
            let landed = connection.connected.get_untracked()
                && connection
                    .server_info
                    .get_untracked()
                    .is_some_and(|info| info.endpoint == endpoint)
                && !sessions.is_offline();
            if landed {
                then();
                return;
            }
            if Instant::now() >= deadline {
                return;
            }
            clean_signals::time::sleep(SWITCH_POLL).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_is_as_wide_as_its_thumbnails_up_to_three_across() {
        assert!(card_width(1) < card_width(2));
        assert_eq!(card_width(3), card_width(9));
    }

    fn choices(entries: Vec<(Choice, MenuEntry)>) -> Vec<Choice> {
        entries.into_iter().map(|(choice, _)| choice).collect()
    }

    #[test]
    fn a_tab_menu_offers_open_only_and_a_card_menu_adds_its_session_actions_in_order() {
        let actions = [MapAction::Rename, MapAction::Kill, MapAction::Detach];
        assert_eq!(choices(tab_entries()), [Choice::Act(MapAction::Open)]);
        assert_eq!(
            choices(card_entries(&actions, true)),
            [
                Choice::Act(MapAction::Open),
                Choice::Info,
                Choice::Act(MapAction::Rename),
                Choice::Act(MapAction::Detach),
                Choice::Act(MapAction::Kill),
            ]
        );
        assert_eq!(
            choices(card_entries(&[], false)),
            [Choice::Act(MapAction::Open)]
        );
    }

    #[test]
    fn the_summary_counts_sessions_and_servers() {
        assert_eq!(summary(8, 2), "8 sessions on 2 servers");
        assert_eq!(summary(1, 1), "1 session on 1 server");
    }
}
