//! The Connect screen and its add-server mode (`/?mode=add`). The layout half is shared
//! with the cold-start splash, so the splash's last frame is the route's first.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use clean_signals_frust::use_controller;
use frust::authoring::text::TextAlign;
use frust::{
    Align, Alignment, AnyView, Component, CrossAxisAlignment, EdgeInsets, Either, EitherOf4, Get,
    GetUntracked, Padding, SizedBox, Theme, View, WindowMetrics, any, column, component, icons,
    safe_area, scaffold, scroll_view, stack, text, use_context,
};
use frust_glyph::{TitlePosition, app_bar};

use super::controller::{ConnectController, ConnectMode, unlock_screen_at_launch};
use super::widgets::connecting::connecting_screen;
use super::widgets::credential_dialogs::{
    confirm_credential_reset, credential_offer_prompt, handle_saved_row_delete,
};
use super::widgets::cta::connect_button;
use super::widgets::fields::{server_url_field, token_field};
use super::widgets::getting_started::open_getting_started;
pub use super::widgets::layout::connect_layout;
use super::widgets::layout::{CONNECT_CLAMP_WIDTH, clamped_layout};
use super::widgets::pro_gate::{gated_keyring_unlock, gated_saved_row_tap, server_limit_prompt};
use super::widgets::qr_affordance::{qr_block, qr_scan_action};
use super::widgets::tablet::{Wiring, tablet_layout, tablet_pieces, tablet_screen};
use super::widgets::trust::{certificate_row, open_certificate_sheet, remember_row};
use super::widgets::unlock::{
    UnlockActions, UnlockGate, UnlockStatus, unlock_layout, unlock_pieces, unlock_screen,
};
use super::widgets::{Live, connect_pieces, connect_pieces_with};
use crate::AppState;
use crate::connection::{ConnectionController, expect_connection_controller};
use crate::failure::AppFailure;
use crate::features::connect::di::{
    expect_credential_service, expect_keyring, expect_saved_servers,
};
use crate::features::connect::domain::entities::SavedServer;
use crate::features::pro::di::expect_pro_controller;
use crate::features::pro::domain::entities::ServerLimitVerdict;
use crate::features::pro::presentation::controller::ProController;
use crate::features::pro::presentation::{UpgradeContext, show_upgrade_sheet};
use crate::features::settings::di::expect_auth_tokens_repository;
use crate::responsive::Responsive;
use crate::routes::{ADD_SERVER_LOCATION, APP_SETTINGS_ROUTE, Nav, app_nav};
use crate::ui::backdrop::page_backdrop;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::ui::topbar::{BACK_LABEL, bar_icon};

pub const ADD_SERVER_TITLE: &str = "Add a server";
pub const ADD_SERVER_HEADING: &str = "Connect to another server";
pub const ADD_SERVER_SUBTITLE: &str = "It joins the keyring and becomes the active server.";

pub fn connect_page(overlays: frust::NavigatorController<AppState>) -> impl View<AppState> {
    component(ConnectScreen {
        overlays,
        mode: ConnectMode::Home,
        prefill: None,
    })
}

/// `prefill` names a saved endpoint whose row seeds the form.
pub fn add_server_page(
    overlays: frust::NavigatorController<AppState>,
    prefill: Option<String>,
) -> impl View<AppState> {
    component(ConnectScreen {
        overlays,
        mode: ConnectMode::Add,
        prefill,
    })
}

pub type SplashLayout<S> = Box<dyn FnOnce(Vec<AnyView<S>>) -> AnyView<S>>;

/// Reads the size class once per build, exactly as [`ConnectScreen`]'s `build` does, so
/// the overlay's last frame is the route's first on every class.
pub fn splash_assembly<S: 'static>(
    theme: &frust::Theme,
    saved: &[SavedServer],
) -> (Vec<AnyView<S>>, SplashLayout<S>) {
    let rule = Responsive::of(use_context::<WindowMetrics>());
    if unlock_screen_at_launch(saved) {
        let (tablet, wide_clamp) = (rule.is_tablet(), rule.wide_clamp);
        return (
            unlock_pieces(theme, saved, tablet, &UnlockStatus::idle(), None),
            Box::new(move |pieces| unlock_layout(pieces, tablet, wide_clamp)),
        );
    }
    if rule.is_tablet() {
        let full = rule.is_full();
        let assemble_theme = theme.clone();
        return (
            tablet_pieces(theme, &Wiring::default(), saved, ConnectMode::Home),
            Box::new(move |pieces| tablet_layout(&assemble_theme, full, pieces)),
        );
    }
    (connect_pieces(theme), Box::new(connect_layout::<S>))
}

struct ConnectScreen {
    overlays: frust::NavigatorController<AppState>,
    mode: ConnectMode,
    prefill: Option<String>,
}

/// Raised on the first build, seen open, then seen closed: a still-refused install then
/// pops the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenGate {
    Clear,
    Pending,
    Raised(usize),
    Showing(usize),
}

pub struct ConnectState {
    controller: Arc<ConnectController>,
    app_nav: Nav,
    overlays: frust::NavigatorController<AppState>,
    pro: Arc<ProController>,
    /// Held so `build` can watch `connected`'s true-to-false edge and scrub the token.
    connection: Arc<ConnectionController>,
    /// Seeded at mount, so an already-connected screen does not clear on its first build.
    was_connected: bool,
    /// `Rc<Cell<bool>>`: the permission check's completion runs off this handler's borrow.
    qr_permission_pending: Rc<Cell<bool>>,
    prefill: Option<String>,
    open_gate: OpenGate,
    unlock_gate: UnlockGate,
}

impl ConnectState {
    /// A prefilled row is judged as itself, a blank form as a server not yet named.
    fn add_blocked(&self) -> bool {
        let saved = self.controller.saved.get_untracked();
        let verdict = match &self.prefill {
            Some(endpoint) => self.pro.verdict_for(&saved, endpoint),
            None => self.pro.new_server_verdict(&saved),
        };
        matches!(verdict, ServerLimitVerdict::Blocked { .. })
    }

    fn step_open_gate(&mut self, depth: usize) {
        self.open_gate = match self.open_gate {
            OpenGate::Pending => {
                show_upgrade_sheet(
                    &self.overlays,
                    Arc::clone(&self.pro),
                    UpgradeContext {
                        on_unlocked: Rc::new(|| {}),
                        server_limit: None,
                    },
                );
                OpenGate::Raised(depth)
            }
            OpenGate::Raised(mark) if depth > mark => OpenGate::Showing(mark),
            OpenGate::Showing(mark) if depth <= mark => {
                if self.add_blocked() {
                    self.app_nav.pop();
                }
                OpenGate::Clear
            }
            other => other,
        };
    }
}

impl Component for ConnectScreen {
    type State = ConnectState;

    fn init(&self) -> ConnectState {
        // Resolved here, where a reactive owner is live; a press handler cannot.
        let repository = expect_saved_servers();
        let credentials = expect_credential_service();
        let tokens = expect_auth_tokens_repository();
        let pro = expect_pro_controller();
        let keyring = expect_keyring();
        let connection = expect_connection_controller();
        let was_connected = connection.connected.get_untracked();
        let mode = self.mode;
        let controller = use_controller::<ConnectController, AppFailure>({
            let connection = Arc::clone(&connection);
            let pro = Arc::clone(&pro);
            move || {
                let controller = ConnectController::new(
                    repository,
                    credentials,
                    tokens,
                    connection,
                    pro,
                    keyring,
                );
                match mode {
                    ConnectMode::Home => controller,
                    ConnectMode::Add => controller.in_add_mode(),
                }
            }
        });
        // `/` only: the add-server page saves through itself, leaving `/`'s saver installed.
        if mode == ConnectMode::Home {
            connection.set_credential_saver(controller.credential_saver());
        }
        if let Some(endpoint) = &self.prefill {
            let row = controller
                .saved_row_index(endpoint)
                .and_then(|index| controller.saved_row(index));
            match row {
                Some(server) => controller.prefill(&server),
                None => controller.set_url(endpoint.clone()),
            }
        }

        let mut state = ConnectState {
            controller,
            app_nav: app_nav(),
            overlays: self.overlays.clone(),
            pro,
            connection,
            was_connected,
            qr_permission_pending: Rc::new(Cell::new(false)),
            prefill: self.prefill.clone(),
            open_gate: OpenGate::Clear,
            unlock_gate: UnlockGate::default(),
        };
        if mode == ConnectMode::Add && state.add_blocked() {
            state.open_gate = OpenGate::Pending;
        }
        state
    }

    fn build(&self, state: &mut ConnectState) -> impl View<ConnectState> {
        let rule = Responsive::of(use_context::<WindowMetrics>());
        let theme = active_theme();
        let mode = state.controller.mode();

        if state.open_gate != OpenGate::Clear {
            let depth = state.overlays.depth();
            state.step_open_gate(depth);
        }

        // A Disconnect can flip `connected` while this screen stays mounted underneath. The
        // add page keeps its form: its own switch drops the old connection mid-dial.
        let connected = state.connection.connected.get();
        if mode == ConnectMode::Home && state.was_connected && !connected {
            state.controller.clear_token();
            // A stashed pairing's pin belonged to the session that just ended.
            state.controller.clear_pending_pairing();
            state.unlock_gate.reopen();
        }
        state.was_connected = connected;

        let live = Live {
            controller: Arc::clone(&state.controller),
            on_connect: {
                let controller = Arc::clone(&state.controller);
                let overlays = state.overlays.clone();
                let nav = state.app_nav.clone();
                let pro = Arc::clone(&state.pro);
                Rc::new(move || {
                    let prompt = credential_offer_prompt(&controller, &overlays, &nav);
                    let gate = server_limit_prompt(&controller, &overlays, &nav, &pro);
                    controller.connect(&nav, prompt, gate);
                })
            },
            on_connect_pinned: {
                let controller = Arc::clone(&state.controller);
                let overlays = state.overlays.clone();
                let nav = state.app_nav.clone();
                let pro = Arc::clone(&state.pro);
                Rc::new(move || {
                    let gate = server_limit_prompt(&controller, &overlays, &nav, &pro);
                    controller.connect_from_pairing(&nav, gate);
                })
            },
            on_saved_tap: {
                let controller = Arc::clone(&state.controller);
                let overlays = state.overlays.clone();
                let nav = state.app_nav.clone();
                let pro = Arc::clone(&state.pro);
                Rc::new(move |index| gated_saved_row_tap(&controller, &overlays, &nav, &pro, index))
            },
            on_saved_delete: {
                let controller = Arc::clone(&state.controller);
                let overlays = state.overlays.clone();
                Rc::new(move |index| handle_saved_row_delete(&controller, &overlays, index))
            },
            on_unlock: {
                let controller = Arc::clone(&state.controller);
                let overlays = state.overlays.clone();
                let nav = state.app_nav.clone();
                let pro = Arc::clone(&state.pro);
                Rc::new(move || gated_keyring_unlock(&controller, &overlays, &nav, &pro))
            },
            on_reset_credentials: {
                let controller = Arc::clone(&state.controller);
                let overlays = state.overlays.clone();
                Rc::new(move || confirm_credential_reset(&controller, &overlays))
            },
            on_scan: qr_scan_action(
                &state.overlays,
                &state.controller,
                &state.qr_permission_pending,
                &state.pro,
            ),
            on_certificate: {
                let controller = Arc::clone(&state.controller);
                let overlays = state.overlays.clone();
                Rc::new(move || open_certificate_sheet(&overlays, &controller))
            },
            on_getting_started: {
                let overlays = state.overlays.clone();
                Rc::new(move || open_getting_started(&overlays))
            },
            on_app_settings: {
                let nav = state.app_nav.clone();
                Rc::new(move || nav.push(APP_SETTINGS_ROUTE))
            },
            on_back: {
                let nav = state.app_nav.clone();
                Rc::new(move || nav.pop())
            },
        };

        // Ahead of the list read: it re-reads a list that moved behind this page.
        let dock = state.controller.dock_state();
        // The one tracked read of the list, so the splash can hand the builder its own snapshot.
        let saved = state.controller.saved.get();
        // Asked every build, so the gate's answer tracks the controller under the connecting screen.
        let unlock = mode == ConnectMode::Home
            && state
                .unlock_gate
                .shows(&state.controller, &saved, connected);
        if let Some(view) = state.controller.connecting_view() {
            let controller = Arc::clone(&state.controller);
            return Either::Left(connecting_screen(
                &theme,
                &view,
                rule.wide_clamp || rule.is_tablet(),
                Rc::new(move || controller.cancel()),
            ));
        }
        if unlock {
            let status = UnlockStatus {
                state: dock,
                canceled: state.controller.unlock_canceled(),
                busy: state.controller.busy(),
            };
            let actions = UnlockActions {
                on_unlock: Rc::clone(&live.on_unlock),
                on_add: {
                    let nav = state.app_nav.clone();
                    Rc::new(move || nav.push(ADD_SERVER_LOCATION))
                },
                on_token: state.unlock_gate.dismiss_action(),
                on_reset: Rc::clone(&live.on_reset_credentials),
            };
            return Either::Right(EitherOf4::D(unlock_screen(
                &theme,
                &saved,
                rule.is_tablet(),
                rule.wide_clamp,
                &status,
                &actions,
            )));
        }
        if mode == ConnectMode::Add && !rule.is_tablet() {
            let content = add_server_layout(add_server_pieces(&theme, &live), rule.wide_clamp);
            return Either::Right(EitherOf4::A(
                stack()
                    .child(page_backdrop::<ConnectState>())
                    .child(scaffold(content).app_bar(add_server_bar())),
            ));
        }
        if rule.is_tablet() {
            let wiring = Wiring {
                live: Some(&live),
                overlays: Some(&state.overlays),
            };
            return Either::Right(EitherOf4::B(tablet_screen(
                &theme,
                &wiring,
                &saved,
                mode,
                rule.is_full(),
            )));
        }
        let content = clamped_layout(connect_pieces_with(&theme, Some(&live)), rule.wide_clamp);

        Either::Right(EitherOf4::C(
            stack()
                .child(page_backdrop::<ConnectState>())
                .child(scroll_view(content)),
        ))
    }
}

fn add_server_pieces(theme: &Theme, live: &Live) -> Vec<AnyView<ConnectState>> // erasure: keep accumulator into Vec<AnyView>
{
    let colors = Palette::from_theme(theme);
    vec![
        any(add_server_heading(theme, &colors)),
        any(qr_block(theme, &colors, Some(live))),
        any(server_url_field(theme, &colors, Some(live))),
        any(token_field(theme, &colors, Some(live))),
        any(remember_row(&colors, Some(live))),
        any(certificate_row(&colors, Some(live))),
        any(connect_button(theme, &colors, Some(live))),
    ]
}

/// The phone's page bar, as the shell draws it for its own routes.
fn add_server_bar() -> impl View<ConnectState> + use<> {
    app_bar::<ConnectState>(ADD_SERVER_TITLE)
        .title_position(TitlePosition::Leading)
        .leading(bar_icon(
            icons::CHEVRON_LEFT,
            BACK_LABEL,
            |state: &mut ConnectState| state.app_nav.pop(),
        ))
}

/// The form under [`add_server_bar`]. Not [`clamped_layout`]: the bar already covers the top
/// inset, which a scaffold leaves in place for its body.
fn add_server_layout(
    pieces: Vec<AnyView<ConnectState>>, // erasure: keep accumulator into Vec<AnyView>
    wide_clamp: bool,
) -> impl View<ConnectState> {
    let mut form = column().cross_axis(CrossAxisAlignment::Stretch);
    for (index, piece) in pieces.into_iter().enumerate() {
        if index > 0 {
            form = form.child(SizedBox::<ConnectState>(None, Some(spacing::SHEET)));
        }
        form = form.child(piece);
    }
    let layer = safe_area(Padding(
        EdgeInsets::symmetric(spacing::SHEET, spacing::SHEET),
        form,
    ))
    .top(false);
    let clamped = if wide_clamp {
        Either::Right(Align(
            Alignment { x: 0.0, y: -1.0 },
            SizedBox::<ConnectState>(Some(CONNECT_CLAMP_WIDTH), None).child(layer),
        ))
    } else {
        Either::Left(layer)
    };
    scroll_view(clamped)
}

fn add_server_heading(theme: &Theme, colors: &Palette) -> impl View<ConnectState> + use<> {
    column()
        .child(Align(
            Alignment::CENTER,
            text(ADD_SERVER_HEADING).style(inked(&theme.type_scale.title_medium, colors.fg)),
        ))
        .child(SizedBox::<ConnectState>(None, Some(spacing::XS)))
        .child(
            text(ADD_SERVER_SUBTITLE)
                .style(inked(&theme.type_scale.body_small, colors.fg_muted))
                .align(TextAlign::Center),
        )
        .cross_axis(CrossAxisAlignment::Stretch)
}
