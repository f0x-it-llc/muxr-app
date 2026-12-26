//! The overlay host's root page, and the shell page the bar-bearing routes hang off.

use frust::{AnyView, Get, Location, NavigatorController, Stack, View, any, icons, navigator};
use frust_glyph::{BannerVariant, TitleDirection, TitlePosition, app_bar, banner_spec};

use crate::AppState;
use crate::connection::ConnectionController;
use crate::features::monitor::presentation::pages::open_monitor_menu;
use crate::features::servers::di::expect_servers_controller;
use crate::features::servers::presentation::controller::{ReconnectBanner, update_notice_text};
use crate::features::sessions::di::request_goto;
use crate::features::sessions::presentation::widgets::{
    dialing_host, server_title, shell_responsive, shell_window_metrics,
};
use crate::features::settings::presentation::token_pages::open_new_token;
use crate::features::terminal::di::announce_arrangement_swap;
use crate::features::terminal::presentation::pages::{
    open_session_sheet, open_terminal_menu, phone_needs_you_pill, phone_title,
};
use crate::features::terminal::presentation::widgets::attention_host::PILL_ROOM;
use crate::features::terminal::presentation::widgets::status::phone_title_row;
use crate::responsive::Responsive;
use crate::routes::{
    BarAction, BarDirection, BarLeading, BarTitle, CONNECT_LOCATION, Nav, SETTINGS_ROUTE, app_nav,
    route_transition,
};
use crate::ui::palette::{Palette, active_theme};
use crate::ui::topbar::{BACK_LABEL, bar_icon, brand_leading};
use crate::workbench::presentation::workbench_prefs;
use crate::workbench::shell::{Arrangement, WorkbenchUi, workbench_page};

const SETTINGS_LABEL: &str = "Settings";
const GOTO_LABEL: &str = "Go to";
const TERMINAL_MENU_LABEL: &str = "Terminal menu";
const NEW_TOKEN_LABEL: &str = "New token";
const MONITOR_MENU_LABEL: &str = "Monitor menu";

/// Toasts mount above this host; `Stack` reconciles positionally, so the navigator keeps index 0.
pub fn root_view(
    controller: &NavigatorController<AppState>,
    initial: impl Fn() -> AnyView<AppState> + 'static,
    overlay: Option<AnyView<AppState>>,
) -> AnyView<AppState> // erasure: keep accumulator into Vec<AnyView>
{
    let mut children = vec![any(
        navigator(controller, initial).root_route(Location::parse(CONNECT_LOCATION))
    )];
    children.extend(overlay);
    any(Stack(children))
}

/// Placed once and retained, so everything route-dependent derives here per rebuild. A back
/// press on the inner root falls through to the outer navigator, leaving the shell.
pub(crate) fn shell_page(
    inner: &NavigatorController<AppState>,
    overlays: &NavigatorController<AppState>,
    connection: &ConnectionController,
) -> AnyView<AppState> // erasure: one return type for the host-wrapped shell
{
    let rule = shell_responsive();
    let nav = app_nav();
    // A phone window never reads the preference store.
    let prefs = rule.is_tablet().then(workbench_prefs);
    let workbench_on = rule.is_tablet();
    carry_across_arrangements(&nav, rule, workbench_on);
    let switcher = expect_servers_controller();
    switcher.set_phone_shell(!rule.is_tablet());
    if let Some(prefs) = prefs {
        return any(workbench_page(
            inner,
            &nav,
            rule,
            prefs,
            shell_window_metrics(),
        ));
    }
    let bar = shell_bar(&nav, rule, overlays, connection);
    let landing = nav.clone();
    let mut pages = navigator(inner, move || landing.landing_page()).transition(route_transition());
    if let Some(route) = nav.landing_route() {
        pages = pages.root_route(route);
    }
    any(frust::scaffold(nav.route_observer().observe(pages)).app_bar_opt(bar))
}

/// A change of class moves the transient surfaces; a change of what hosts the pages (the workbench
/// frame or the phone's bare scaffold) mounts a fresh inner navigator, which
/// starts on its root alone, so the pages the old one held are queued back onto it. The shell page
/// stays placed and the outer navigator sees nothing.
fn carry_across_arrangements(nav: &Nav, rule: Responsive, workbench: bool) {
    let now = Arrangement {
        class: rule.class,
        workbench,
    };
    let ui = WorkbenchUi::ensure();
    let held = nav.inner_pages_above_root();
    if let Some(before) = ui.observe_arrangement(now, nav.placement())
        && before != now
    {
        announce_arrangement_swap();
        nav.restore_inner_pages(&held);
    }
}

/// A fullscreen terminal gets no bar: `app_bar_opt(None)` hands the body the bar's band.
fn shell_bar(
    nav: &Nav,
    rule: Responsive,
    overlays: &NavigatorController<AppState>,
    connection: &ConnectionController,
) -> Option<impl View<AppState>> {
    let state = nav.bar();
    let meta = state.meta?;
    if state.fullscreen {
        return None;
    }

    let direction = match state.direction {
        BarDirection::Forward => TitleDirection::Forward,
        BarDirection::Back => TitleDirection::Back,
    };
    // A cached switch keeps its page on screen while offline: the title names that server.
    let switcher = expect_servers_controller();
    let mut title = meta.resolve_title(connection);
    if meta.title == BarTitle::ConnectedHost
        && let Some(host) = switcher.offline_host()
    {
        title = host;
    }
    // Read on every build so its timer starts with the connect; the reconnect banner owns the slot.
    // The phone's Sessions page shows both itself.
    let notice = switcher.observe_update_notice();
    if !rule.is_tablet() && nav.on_sessions() {
        let host = dialing_host(&switcher, connection).unwrap_or(title);
        return Some(
            app_bar::<AppState>("")
                .title_direction(direction)
                .title_position(TitlePosition::Center)
                .leading(server_title(overlays, nav, host))
                .actions(vec![bar_icon(
                    icons::SEARCH,
                    GOTO_LABEL,
                    |_: &mut AppState| request_goto(),
                )]),
        );
    }
    let banner = switcher
        .banner
        .get()
        .map(|state| {
            let variant = match state {
                ReconnectBanner::Connected => BannerVariant::Success,
                ReconnectBanner::Connecting { .. } | ReconnectBanner::Failed { .. } => {
                    BannerVariant::Warning
                }
            };
            banner_spec(state.text(), variant)
        })
        .or_else(|| {
            notice.map(|version| banner_spec(update_notice_text(&version), BannerVariant::Warning))
        });
    // The phone's terminal bar is its title button: no fixed title and no menu.
    let phone_terminal = !rule.is_tablet() && meta.action == Some(BarAction::TerminalMenu);
    if phone_terminal {
        let back = {
            let nav = nav.clone();
            bar_icon(
                icons::CHEVRON_LEFT,
                BACK_LABEL,
                move |_state: &mut AppState| nav.pop(),
            )
        };
        let pill = phone_needs_you_pill();
        let taken = if pill.is_some() { PILL_ROOM } else { 0.0 };
        let name = phone_title().map(|title| {
            phone_title_row(&title, shell_window_metrics(), taken, open_session_sheet)
        });
        let leading = frust::row()
            .child(back)
            .children(name)
            .cross_axis(frust::CrossAxisAlignment::Center);
        return Some(
            app_bar::<AppState>("")
                .banner(banner)
                .title_direction(direction)
                .title_position(TitlePosition::Center)
                .leading(leading)
                .actions(pill.into_iter().collect::<Vec<_>>()),
        );
    }
    let mut bar = app_bar::<AppState>(title)
        .banner(banner)
        .title_direction(direction)
        .title_position(TitlePosition::Center);
    bar = match meta.leading {
        BarLeading::Brand => bar.leading(brand_leading()),
        BarLeading::Back => {
            let nav = nav.clone();
            bar.leading(bar_icon(
                icons::CHEVRON_LEFT,
                BACK_LABEL,
                move |_state: &mut AppState| nav.pop(),
            ))
        }
    };
    let actions = match meta.action {
        Some(BarAction::Settings) => {
            let nav = nav.clone();
            vec![bar_icon(
                icons::SETTINGS,
                SETTINGS_LABEL,
                move |_state: &mut AppState| nav.push(SETTINGS_ROUTE),
            )]
        }
        Some(BarAction::TerminalMenu) => vec![bar_icon(
            icons::MORE_VERT,
            TERMINAL_MENU_LABEL,
            open_terminal_menu,
        )],
        Some(BarAction::MonitorMenu) => vec![bar_icon(
            icons::MORE_VERT,
            MONITOR_MENU_LABEL,
            open_monitor_menu,
        )],
        // Dimmed on a read-only session, whose tap only toasts why.
        Some(BarAction::NewToken) => {
            let colors = Palette::from_theme(&active_theme());
            let ink = if connection.is_read_only.get() {
                colors.fg_faintest
            } else {
                colors.amber
            };
            vec![bar_icon(icons::ADD, NEW_TOKEN_LABEL, open_new_token).ink(ink)]
        }
        None => Vec::new(),
    };
    Some(bar.actions(actions))
}
