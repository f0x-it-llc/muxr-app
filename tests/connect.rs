//! Headless tests for the real Connect screen, driven through `tests/support`.
//! `Harness` mounts a `Stack` of `connect_page` over a navigator and lays every frame out at `SURFACE`.
//! The placeholder-shaping tests at the bottom use a bare `TextContext`.

use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use frust::authoring::WindowInsets;
use frust::authoring::text::{FamilyName, FontFamily, GenericSlot, TextStyle};
use frust::{
    Align, Alignment, AnyView, Component, GetUntracked, NavigatorController, Set, SizedBox, Stack,
    WindowMetrics, any, navigator, provide_context,
};
use frust_core::accesskit::{Node, Rect, Role, Toggled};
use frust_core::{FrameTime, NamedKey, PaintScene, PointerPhase, RenderRoot};
use frust_scene::GlyphRun;
use frust_text::TextContext;
use kurbo::{Point, Size};
use peniko::Color;

use muxr::connection::{
    ConnectStep, ConnectTarget, ConnectionController, TrustMode, expect_connection_controller,
    fail_next_mock_dials_for_tests, hold_next_mock_dials_for_tests,
    hold_next_mock_reconnect_for_tests, step_next_mock_dial_for_tests,
};
use muxr::failure::AppFailure;
use muxr::features::connect::data::repositories::MockCredentialService;
use muxr::features::connect::data::repositories::mock_saved_servers::MockSavedServersRepository;
use muxr::features::connect::di::{
    KeyringHandle, expect_keyring, expect_saved_servers, mock_credentials,
};
use muxr::features::connect::domain::entities::{
    CredentialStatus, PairingPayload, SavedServer, StoreRequest, UnlockRequest, UnlockedCredential,
    UnlockedKeyring, epoch_millis,
};
use muxr::features::connect::domain::keyring::Keyring;
use muxr::features::connect::domain::repositories::{CredentialService, SavedServersRepository};
use muxr::features::connect::domain::use_cases::parse_pairing::parse_pairing_uri;
use muxr::features::connect::presentation::controller::{
    ConnectController, ConnectRetry, CredentialOffer, DockFailure, DockState, GatePrompt,
    MANUAL_RESET_MESSAGE, OfferPrompt, SAVED_LIST_UNAVAILABLE_MESSAGE, ServerLimitBlock,
    URL_ERROR_MESSAGE, VAULT_RESET_MESSAGE, set_biometrics_available_for_tests,
};
use muxr::features::connect::presentation::pages::{
    ADD_SERVER_HEADING, ADD_SERVER_SUBTITLE, ADD_SERVER_TITLE, add_server_page, connect_layout,
    connect_page, splash_assembly,
};
use muxr::features::connect::presentation::widgets::badge::{
    PHONE_LINE, PHONE_TITLE, SUBTITLE, heading,
};
use muxr::features::connect::presentation::widgets::cta::{
    CONNECT_LABEL as SPLASH_CONNECT_LABEL, PHONE_CONNECT_LABEL as CONNECT_LABEL,
};
use muxr::features::connect::presentation::widgets::fields::SCAN_TOKEN_LABEL;
use muxr::features::connect::presentation::widgets::fields::{
    PHONE_ADDRESS_LABEL, PHONE_TOKEN_LABEL, PHONE_TOKEN_PLACEHOLDER, SERVER_URL_PLACEHOLDER,
    TOKEN_PLACEHOLDER, field_text_style,
};
use muxr::features::connect::presentation::widgets::getting_started::GETTING_STARTED_BODY;
use muxr::features::connect::presentation::widgets::pairing::{
    PAIRED_CONNECT_LABEL, PAIRING_CAPTION, PINNED_CONNECT_LABEL, READ_ONLY_CHIP,
};
use muxr::features::connect::presentation::widgets::qr_sheet::{NO_CAMERA, qr_sheet_body};
use muxr::features::connect::presentation::widgets::saved::{NO_SAVED_SERVERS, PRO_TAG};
use muxr::features::connect::presentation::widgets::trust::trust_option_line;
use muxr::features::connect::presentation::widgets::unlock::{
    ADD_A_SERVER_LABEL, TOKEN_INSTEAD_LABEL, TOKEN_LABEL, UNLOCK_HEADLINE,
};
use muxr::features::connect::presentation::widgets::{Live, connect_pieces, phone_pieces};
use muxr::features::pro::data::repositories::MockEntitlementRepository;
use muxr::features::pro::di::{
    SharedEntitlementRepository, expect_pro_controller, mock_entitlement,
};
use muxr::features::pro::domain::entities::Entitlement;
use muxr::features::pro::presentation::RESTORE_LABEL;
use muxr::features::pro::presentation::controller::ProController;
use muxr::features::settings::data::repositories::MockAuthTokensRepository;
use muxr::links::set_link_opener_for_tests;
use muxr::routes::{app_nav, install_app_router};
use muxr::ui::palette::Palette;
use muxr::ui::toasts::app_toasts;
use muxr::{AppState, MuxrApp};

mod support;
use support::{
    EPSILON, RecScene, char_key, frame_sized, named_key, node_labels, pointer, serial,
    settle_sized, setup, tap,
};

const SURFACE: Size = Size::new(800.0, 1200.0);

const SCRIM_POINT: Point = Point::new(4.0, 4.0);

/// How many pump-and-settle rounds [`Harness::flush`] runs — comfortably more
/// than the paywall's spawn → store answer → staged close → completion-frame
/// chain needs (`tests/pro.rs`'s own count).
const FLUSH_ROUNDS: usize = 4;

const VALID_URL: &str = SERVER_URL_PLACEHOLDER;
const INVALID_URL: &str = "not-an-endpoint:not-a-port";

const SYSTEM_TRUST: &str = "Public domain (CA)";
const INSECURE_TRUST: &str = "Trust anyway";
const INSECURE_CHIP: &str = "insecure";

const QR_LABEL: &str = "Pair by QR code";
const PHONE_QR_LABEL: &str = "Scan the pairing QR code";
const INFO_LABEL: &str = "Getting started";
const PHONE_INFO_LABEL: &str = "New here? Getting started";
const SETUP_GUIDE_LABEL: &str = "Open the setup guide";
const STEP_TITLES: [&str; 3] = ["Install muxrd", "Show the pairing code", "Scan it here"];
const APP_SETTINGS_LABEL: &str = "App settings";
const APP_SETTINGS_ROUTE: &str = "/settings/app";
const GETTING_STARTED_TITLE: &str = "Getting started with Muxr";
const CLOSE_LABEL: &str = "Close";
const DOCS_URL: &str = "https://muxr.app/docs.html";

const LAYER_PAD_X: f64 = 20.0;
const SPLASH_PAD_X: f64 = 22.0;
const MIN_TAP_TARGET: f64 = 44.0;
const CONNECT_CLAMP_WIDTH: f64 = 520.0;

/// The seeded store's third row — pinned and read-only, so tapping it changes
/// *both* the URL and the trust mode away from their defaults.
const PINNED_ENDPOINT: &str = "herdr.internal:7443";

const UNKNOWN_URL: &str = "fresh.example:50051";
const UNKNOWN_HOST: &str = "fresh.example";

const CERTIFICATE_PREFIX: &str = "Certificate: ";
const PINNED_TRUST: &str = "Pinned certificate";
const CERTIFICATE_ROW: &str = "Certificate: Public domain (CA)";

fn certificate_row_of<S: 'static, V: frust::View<S>>(root: &RenderRoot<S, V>) -> String {
    support::node_labels(root)
        .into_iter()
        .find(|label| label.starts_with(CERTIFICATE_PREFIX))
        .expect("the form carries its certificate row")
}

type Logic = Box<dyn FnMut(&mut AppState) -> AnyView<AppState>>;

fn empty_base_page() -> AnyView<AppState> {
    any(Align(
        Alignment::CENTER,
        SizedBox::<AppState>(Some(0.0), Some(0.0)),
    ))
}

fn mount_with_metrics(metrics: Option<WindowMetrics>) -> Harness {
    support::mount_with_metrics(metrics, Harness::mount)
}

/// `mount` under `size`'s metrics, every frame then laid out at `size` too —
/// how the size-class cases see the structure a real window of that shape gets.
fn sized(size: Size, mount: impl FnOnce() -> Harness) -> Harness {
    let metrics = support::metrics_at(size.width, size.height);
    let mut harness = support::mount_with_metrics(Some(metrics), mount);
    harness.surface = size;
    harness.settle();
    harness
}

#[derive(Clone, Copy)]
enum Tier {
    Free,
    Pro,
}

impl Tier {
    fn entitlement(self) -> Entitlement {
        match self {
            Tier::Free => Entitlement::Free,
            Tier::Pro => Entitlement::Pro,
        }
    }
}

fn entitle(tier: Tier) {
    mock_entitlement()
        .expect("tests/support opted this process into the scriptable store")
        .set_entitlement(tier.entitlement());
    expect_pro_controller().entitlement.set(tier.entitlement());
}

struct Harness {
    nav: NavigatorController<AppState>,
    root: RenderRoot<AppState, AnyView<AppState>>,
    logic: Logic,
    state: AppState,
    tcx: TextContext,
    /// What every frame lays out at: [`SURFACE`] unless [`sized`] said otherwise.
    surface: Size,
}

impl Harness {
    fn mount() -> Self {
        Self::mount_seeded(|| {})
    }

    fn mount_seeded(seed: impl FnOnce()) -> Self {
        Self::mount_tiered(Tier::Pro, seed)
    }

    /// [`Harness::mount_seeded`] over an install entitled as `tier` — see
    /// [`Tier`] for why every case but the gate's own mounts entitled.
    fn mount_tiered(tier: Tier, seed: impl FnOnce()) -> Self {
        Self::mount_page(tier, seed, false)
    }

    fn mount_add_page(tier: Tier, seed: impl FnOnce()) -> Self {
        Self::mount_page(tier, seed, true)
    }

    fn mount_page(tier: Tier, seed: impl FnOnce(), add: bool) -> Self {
        let state = MuxrApp.init();
        entitle(tier);
        seed();
        let nav: NavigatorController<AppState> = NavigatorController::new();
        let _router = install_app_router(&nav, &nav, expect_connection_controller());
        let nav_for_navigator = nav.clone();
        let nav_for_screen = nav.clone();
        let logic: Logic = Box::new(move |_state: &mut AppState| {
            let screen = if add {
                any(add_server_page(nav_for_screen.clone(), None))
            } else {
                any(connect_page(nav_for_screen.clone()))
            };
            any(Stack(vec![
                screen,
                any(navigator(&nav_for_navigator, empty_base_page)),
            ]))
        });
        let mut harness = Harness {
            nav,
            root: RenderRoot::new(),
            logic,
            state,
            tcx: TextContext::new(),
            surface: SURFACE,
        };
        harness.settle();
        harness
    }

    fn settle(&mut self) -> RecScene {
        settle_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            self.surface,
        )
    }

    fn tap(&mut self, point: Point) {
        tap(&mut self.root, &mut self.state, point);
    }

    fn pump_until(&mut self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        let runtime =
            frust_reactive::ReactiveRuntime::get().expect("setup() installed the runtime");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done(self) {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            runtime.pump_local();
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.settle();
        }
    }

    fn flush(&mut self) {
        let runtime =
            frust_reactive::ReactiveRuntime::get().expect("setup() installed the runtime");
        for _ in 0..FLUSH_ROUNDS {
            runtime.pump_local();
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.settle();
        }
        self.root
            .event(&mut self.state, &pointer(PointerPhase::Move, SCRIM_POINT));
    }

    fn tap_node(&mut self, what: &str, pred: impl Fn(&Node) -> bool) {
        let point = self
            .center(&pred)
            .unwrap_or_else(|| panic!("nothing to tap for {what}"));
        self.tap(point);
        self.settle();
    }

    fn center(&self, pred: &impl Fn(&Node) -> bool) -> Option<Point> {
        self.root.semantics().nodes.iter().find_map(|(_, node)| {
            if !pred(node) {
                return None;
            }
            let bounds = node.bounds()?;
            Some(Point::new(
                (bounds.x0 + bounds.x1) / 2.0,
                (bounds.y0 + bounds.y1) / 2.0,
            ))
        })
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            self.root.event(&mut self.state, &char_key(&c.to_string()));
        }
        self.settle();
    }

    fn field_values(&self) -> Vec<String> {
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
            .filter_map(|(_, node)| node.value().map(str::to_string))
            .collect()
    }

    /// Whether the certificate row names `label` as the posture.
    fn trust_selected(&self, label: &str) -> bool {
        self.certificate_row() == format!("{CERTIFICATE_PREFIX}{label}")
    }

    fn certificate_row(&self) -> String {
        certificate_row_of(&self.root)
    }

    /// Opens the certificate sheet and picks `label`.
    fn choose_trust(&mut self, label: &str) {
        self.open_certificate_sheet();
        self.tap_node("the sheet's trust row", |node| {
            node.role() == Role::RadioButton && node.label() == Some(label)
        });
    }

    fn open_certificate_sheet(&mut self) {
        let row = self.certificate_row();
        self.tap_node("the certificate row", |node| {
            node.role() == Role::Button && node.label() == Some(&row)
        });
    }

    fn trust_rows(&self) -> Vec<String> {
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::RadioButton)
            .filter_map(|(_, node)| node.label().map(str::to_string))
            .collect()
    }

    fn shows_value(&self, value: &str) -> bool {
        self.root
            .semantics()
            .nodes
            .iter()
            .any(|(_, node)| node.value() == Some(value))
    }

    fn shows_chip(&self, label: &str) -> bool {
        self.root
            .semantics()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Status && node.label() == Some(label))
    }

    fn bounds(&self, what: &str, pred: impl Fn(&Node) -> bool) -> Rect {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| pred(node))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("no bounds for {what}"))
    }

    fn remember_on(&self) -> bool {
        self.root
            .semantics()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::CheckBox)
            .map(|(_, node)| node.toggled() == Some(Toggled::True))
            .expect("the remember toggle contributes a Switch node")
    }
}

fn type_url(harness: &mut Harness, url: &str) {
    harness.tap_node("the server URL field", |node| {
        node.role() == Role::TextInput
    });
    harness.type_text(url);
}

#[test]
fn typing_a_server_url_survives_the_rebuild_it_wakes() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    assert_eq!(
        harness.field_values(),
        vec![String::new(), String::new()],
        "both fields start empty"
    );

    type_url(&mut harness, VALID_URL);

    assert_eq!(
        harness.field_values(),
        vec![VALID_URL.to_string(), String::new()],
        "the URL landed on the controller's signal, and only that field changed"
    );
}

#[test]
fn the_token_field_masks_its_glyphs_but_stays_editable() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    harness.tap_node("the login token field", |node| {
        node.role() == Role::PasswordInput
    });
    harness.type_text("s3cr3t");

    let masked = harness
        .root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::PasswordInput)
        .and_then(|(_, node)| node.value().map(str::to_string))
        .expect("the token field contributes a PasswordInput node");
    assert_eq!(
        masked,
        "\u{2022}".repeat("s3cr3t".chars().count()),
        "the reported value is one mask bullet per typed character, not the \
         real text"
    );

    // …and the round trip still lands on the controller: retyping the same
    // masked field must not have silently made it read-only.
    assert_eq!(
        harness.field_values(),
        vec![String::new(), masked],
        "the live token field stays editable while obscured"
    );
}

#[test]
fn the_selector_offers_the_mocks_two_rows_and_flags_the_insecure_one() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();
    harness.open_certificate_sheet();

    assert_eq!(
        harness.trust_rows(),
        vec![SYSTEM_TRUST.to_string(), INSECURE_TRUST.to_string()],
        "the selector offers exactly the design's two rows, safest first — \
         `TrustMode::Pinned` is never hand-picked (see widgets::trust)"
    );
    assert!(
        harness.shows_chip(INSECURE_CHIP),
        "the posture that skips certificate validation carries its warn chip"
    );
}

#[test]
fn selecting_a_trust_mode_sticks() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    assert!(
        harness.trust_selected(SYSTEM_TRUST),
        "the form starts on the safe posture"
    );
    assert!(!harness.trust_selected(INSECURE_TRUST));

    harness.choose_trust(INSECURE_TRUST);

    // The row is a controlled component like the `Radio` it replaced — it
    // never self-selects, so the row reading as selected after a rebuild means
    // the controller's signal moved.
    assert!(harness.trust_selected(INSECURE_TRUST));
    assert!(
        !harness.trust_selected(SYSTEM_TRUST),
        "the selection is exclusive"
    );
    harness.open_certificate_sheet();
    assert!(
        harness.shows_chip(INSECURE_CHIP),
        "and the chip stays with the row it flags"
    );
}

#[test]
fn tapping_the_insecure_rows_own_warning_chip_still_selects_it() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    assert!(!harness.trust_selected(INSECURE_TRUST));

    harness.open_certificate_sheet();
    harness.tap_node("the insecure row's warning chip", |node| {
        node.role() == Role::Status && node.label() == Some(INSECURE_CHIP)
    });

    assert!(
        harness.trust_selected(INSECURE_TRUST),
        "a tap on the chip — outside the radio's own bounds, inside the \
         row's restored full-row press target — still selects the row"
    );
    assert!(
        !harness.trust_selected(SYSTEM_TRUST),
        "the selection is exclusive"
    );
    assert!(harness.trust_rows().is_empty(), "the pick closes the sheet");
}

#[test]
fn tapping_a_saved_server_refills_the_url_and_its_trust_mode() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, Harness::mount);

    harness.tap_node("the pinned saved-server row", saved_row_at(PINNED_ENDPOINT));

    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(PINNED_ENDPOINT),
        "the row filled the server-URL field"
    );
    assert!(
        !harness.trust_selected(SYSTEM_TRUST) && !harness.trust_selected(INSECURE_TRUST),
        "a pinned posture must not light a phantom selection"
    );
    assert!(
        harness.trust_selected(PINNED_TRUST),
        "…and says so instead: {:?}",
        harness.certificate_row()
    );
}

#[test]
fn switching_away_from_a_pinned_server_leaves_the_pinned_state() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, Harness::mount);

    harness.tap_node("the pinned saved-server row", saved_row_at(PINNED_ENDPOINT));
    harness.choose_trust(SYSTEM_TRUST);

    assert!(
        harness.trust_selected(SYSTEM_TRUST),
        "tapping a row out of the pinned state simply selects that row"
    );
    assert!(
        !harness.trust_selected(PINNED_TRUST),
        "and the row no longer names the pin"
    );
}

#[test]
fn the_cta_spans_the_layer_and_clears_the_minimum_tap_target() {
    let _g = serial();
    let _ambient = setup();
    let harness = Harness::mount();

    let cta = harness.bounds("the connect CTA", connect_cta);
    let layer = SURFACE.width - 2.0 * LAYER_PAD_X;
    assert!(
        (cta.width() - layer).abs() < 0.5,
        "the CTA spans {:.1}px of a {layer:.1}px layer",
        cta.width()
    );
    assert!(
        cta.height() >= MIN_TAP_TARGET,
        "the CTA is {:.1}px tall, under the {MIN_TAP_TARGET}px minimum",
        cta.height()
    );
    assert_qr_above_the_fields(&harness);
}

fn compact_wide() -> WindowMetrics {
    support::metrics_at(SURFACE.width, 390.0)
}

#[test]
fn wide_metrics_clamp_and_center_the_content_column() {
    let _g = serial();
    let _ambient = setup();
    let harness = mount_with_metrics(Some(compact_wide()));

    let cta = harness.bounds("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });
    let margin = (SURFACE.width - CONNECT_CLAMP_WIDTH) / 2.0;
    assert!(
        (cta.x0 - (margin + LAYER_PAD_X)).abs() < 0.5,
        "the layer centers within the surface: CTA left edge at {:.1}, expected {:.1}",
        cta.x0,
        margin + LAYER_PAD_X
    );
    assert!(
        (cta.width() - (CONNECT_CLAMP_WIDTH - 2.0 * LAYER_PAD_X)).abs() < 0.5,
        "the CTA spans the clamped layer, not the whole surface: {:.1}",
        cta.width()
    );
}

#[test]
fn narrow_metrics_leave_the_layout_unclamped_like_no_metrics_at_all() {
    let _g = serial();
    let _ambient = setup();
    let harness = mount_with_metrics(Some(support::metrics_at(400.0, SURFACE.height)));

    let cta = harness.bounds("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });
    let layer = SURFACE.width - 2.0 * LAYER_PAD_X;
    assert!(
        (cta.width() - layer).abs() < 0.5,
        "narrow metrics take the same unclamped branch as no metrics: {:.1}",
        cta.width()
    );
    assert!((cta.x0 - LAYER_PAD_X).abs() < 0.5, "{:?}", cta);
}

fn splash_cta_bounds() -> Rect {
    let theme = frust_glyph::baseline();
    let mut logic =
        move |_state: &mut ()| any(Stack(vec![connect_layout(connect_pieces::<()>(&theme))]));
    let mut root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
    let mut state = ();
    let mut tcx = TextContext::new();
    frame_sized(&mut root, &mut logic, &mut state, &mut tcx, SURFACE);
    root.semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::Button && node.label() == Some(SPLASH_CONNECT_LABEL))
        .and_then(|(_, node)| node.bounds())
        .expect("the splash's assembly paints the CTA")
}

#[test]
fn the_splash_assembly_clamps_to_the_live_screens_column() {
    let _g = serial();
    let _ambient = setup();
    let harness = mount_with_metrics(Some(compact_wide()));
    let live = harness.bounds("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });
    let splash = splash_cta_bounds();

    assert!(
        (splash.x0 + splash.x1 - live.x0 - live.x1).abs() < EPSILON,
        "the splash's assembly and the live screen share one centre line \
         on a wide window: splash {splash:?} vs live {live:?}"
    );
    let margin = (SURFACE.width - CONNECT_CLAMP_WIDTH) / 2.0;
    assert!(
        (splash.x0 - (margin + SPLASH_PAD_X)).abs() < EPSILON,
        "the splash's own copy is centered inside the clamp: {splash:?}"
    );

    provide_context(support::metrics_at(400.0, SURFACE.height));
    let narrow = splash_cta_bounds();
    assert!(
        (splash.y0 - narrow.y0).abs() < EPSILON,
        "clamping must not move the column vertically: wide {splash:?} vs \
         narrow {narrow:?}"
    );
}

#[test]
fn narrow_metrics_leave_the_splash_assembly_full_bleed_too() {
    let _g = serial();
    let _ambient = setup();
    provide_context(support::metrics_at(400.0, SURFACE.height));

    let splash = splash_cta_bounds();
    let layer = SURFACE.width - 2.0 * SPLASH_PAD_X;
    assert!(
        (splash.width() - layer).abs() < EPSILON && (splash.x0 - SPLASH_PAD_X).abs() < EPSILON,
        "narrow metrics leave the splash unclamped: {splash:?}"
    );
}

fn tablet_splash_bounds(size: Size, saved: &[SavedServer]) -> (Rect, Rect) {
    provide_context(support::metrics_at(size.width, size.height));
    let theme = frust_glyph::baseline();
    let saved = saved.to_vec();
    let mut logic = move |_state: &mut ()| {
        let (pieces, layout) = splash_assembly::<()>(&theme, &saved);
        any(Stack(vec![layout(pieces)]))
    };
    let mut root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
    let mut state = ();
    let mut tcx = TextContext::new();
    frame_sized(&mut root, &mut logic, &mut state, &mut tcx, size);
    let semantics = root.semantics();
    let find = |what: &str, pred: fn(&Node) -> bool| {
        semantics
            .nodes
            .iter()
            .find(|(_, node)| pred(node))
            .and_then(|(_, node)| node.bounds())
            .unwrap_or_else(|| panic!("the splash's Tablet assembly paints {what}"))
    };
    (
        find("the CTA", connect_cta),
        find("the saved header", saved_header),
    )
}

fn same_box(a: Rect, b: Rect) -> bool {
    (a.x0 - b.x0).abs() < EPSILON
        && (a.y0 - b.y0).abs() < EPSILON
        && (a.x1 - b.x1).abs() < EPSILON
        && (a.y1 - b.y1).abs() < EPSILON
}

#[test]
fn the_splash_assembly_follows_the_windows_size_class() {
    let _g = serial();
    let _ambient = setup();
    let theme = frust_glyph::baseline();
    provide_context(support::metrics_at(FULL_TABLET.width, FULL_TABLET.height));
    let (tablet, _) = splash_assembly::<()>(&theme, &[]);
    assert_eq!(
        tablet.len(),
        5,
        "headline, saved list, guide row, settings and card"
    );
    provide_context(compact_wide());
    let (phone, _) = splash_assembly::<()>(&theme, &[]);
    assert_eq!(
        phone.len(),
        8,
        "the phone column, one piece per stagger slot"
    );
}

#[test]
fn the_full_tablet_splash_assembles_the_two_column_screen_in_place() {
    let _g = serial();
    let _ambient = setup();
    let harness = sized(FULL_TABLET, Harness::mount);
    let live_cta = harness.bounds("the connect CTA", connect_cta);
    let live_header = harness.bounds("the saved header", saved_header);
    let saved = expect_saved_servers().list().expect("the mock lists");

    let (cta, header) = tablet_splash_bounds(FULL_TABLET, &saved);
    assert!(
        same_box(cta, live_cta),
        "the splash's CTA lands on the live screen's box: {cta:?} vs {live_cta:?}"
    );
    assert!(
        same_box(header, live_header),
        "…and its saved header too: {header:?} vs {live_header:?}"
    );
    assert!(
        header.x1 <= cta.x0,
        "the splash assembles the list in the left panel: {header:?} vs {cta:?}"
    );
}

#[test]
fn the_collapsed_tablet_splash_stacks_the_list_over_the_card_like_the_screen() {
    let _g = serial();
    let _ambient = setup();
    let harness = sized(COLLAPSED_TABLET, Harness::mount);
    let live_cta = harness.bounds("the connect CTA", connect_cta);
    let live_header = harness.bounds("the saved header", saved_header);
    let saved = expect_saved_servers().list().expect("the mock lists");

    let (cta, header) = tablet_splash_bounds(COLLAPSED_TABLET, &saved);
    assert!(
        same_box(cta, live_cta),
        "the splash's CTA lands on the live screen's box: {cta:?} vs {live_cta:?}"
    );
    assert!(
        same_box(header, live_header),
        "…and its saved header too: {header:?} vs {live_header:?}"
    );
    assert!(
        header.y1 <= cta.y0,
        "the collapsed band's folded order, list over the card: {header:?} vs {cta:?}"
    );
}

const BANNED_GLYPH: &str = "\u{25a3}";

#[test]
fn the_forms_one_mark_is_a_vector_rather_than_a_font_glyph() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    let row = harness.bounds("the certificate row", button_labelled(CERTIFICATE_ROW));
    let scene = harness.settle();

    assert_eq!(
        scene.paths.len(),
        1,
        "the only vector on the form is the certificate row's chevron: {:?}",
        scene.paths
    );
    let (origin, size) = scene.paths[0];
    assert!(
        origin.x >= row.x0 - 0.5
            && origin.y >= row.y0 - 0.5
            && origin.x + size.width <= row.x1 + 0.5
            && origin.y + size.height <= row.y1 + 0.5,
        "the chevron paints inside its own row: {:?} in {row:?}",
        scene.paths
    );
    assert!(
        size.width > 0.0 && size.height > 0.0,
        "…and it is a real shape, not a collapsed path: {origin:?}/{size:?}"
    );

    let values: Vec<String> = harness
        .root
        .semantics()
        .nodes
        .iter()
        .filter_map(|(_, node)| node.value().map(str::to_string))
        .collect();
    assert!(
        !values.iter().any(|v| v.contains(BANNED_GLYPH)),
        "no text run may carry {BANNED_GLYPH:?} any more: {values:?}"
    );
    let labels: Vec<String> = harness
        .root
        .semantics()
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .collect();
    assert!(
        !labels.iter().any(|l| l.contains(BANNED_GLYPH)),
        "…nor may any accessible name: {labels:?}"
    );
}

fn info_button(node: &Node) -> bool {
    node.role() == Role::Button && node.label() == Some(INFO_LABEL)
}

fn link_button(node: &Node) -> bool {
    node.role() == Role::Button && node.label() == Some(PHONE_INFO_LABEL)
}

#[test]
fn the_getting_started_affordance_sits_at_the_foot_of_the_form() {
    let _g = serial();
    let _ambient = setup();
    let harness = Harness::mount();

    let info = harness.bounds("the getting-started affordance", link_button);
    let cta = harness.bounds("the connect CTA", connect_cta);
    assert!(info.y0 >= cta.y1, "below the CTA: {info:?} vs {cta:?}");
    assert!(
        info.width() >= MIN_TAP_TARGET && info.height() >= MIN_TAP_TARGET,
        "clears the {MIN_TAP_TARGET}px platform minimum tap target: {info:?}"
    );
}

fn assert_guide_sheet(harness: &Harness) {
    assert!(shows_text(harness, INFO_LABEL), "the sheet's title");
    for title in STEP_TITLES {
        assert!(harness.shows_value(title), "{title:?}");
    }
    assert!(
        !shows_text(harness, GETTING_STARTED_TITLE),
        "not the dialog"
    );
    let guide = harness.bounds("the guide button", button_labelled(SETUP_GUIDE_LABEL));
    let close = harness.bounds("the close button", button_labelled(CLOSE_LABEL));
    assert!(guide.y1 <= close.y0, "{guide:?} over {close:?}");
    let below = harness.surface.height - close.y1;
    assert!(
        (0.0..=24.0).contains(&below),
        "anchored to the bottom edge: {close:?}"
    );
}

#[test]
fn the_phone_link_raises_the_three_step_sheet_on_both_pages_and_close_pops_it() {
    let _g = serial();
    let _ambient = setup();
    for add in [false, true] {
        let mut harness = sized(PHONE, move || {
            if add {
                Harness::mount_add_page(Tier::Pro, || {})
            } else {
                Harness::mount()
            }
        });
        let before = harness.nav.depth();
        assert!(!harness.shows_value(STEP_TITLES[0]), "add={add}");

        harness.tap_node("the getting-started link", link_button);
        harness.flush();
        assert_eq!(harness.nav.depth(), before + 1, "add={add}");
        assert_guide_sheet(&harness);

        harness.tap_node("the sheet's Close", button_labelled(CLOSE_LABEL));
        harness.pump_until("the sheet to leave", |h| h.nav.depth() == before);
    }
}

#[test]
fn the_phone_add_page_ends_on_the_getting_started_link_alone() {
    let _g = serial();
    let _ambient = setup();
    let harness = sized(PHONE, || Harness::mount_add_page(Tier::Pro, || {}));

    let link = harness.bounds("the getting-started link", link_button);
    let cta = harness.bounds("the connect CTA", connect_cta);
    assert!(link.y0 >= cta.y1, "{link:?} vs {cta:?}");
    assert!(PHONE.height - link.y1 < 8.0, "at the page's foot: {link:?}");
    assert!(link.height() >= MIN_TAP_TARGET, "{link:?}");
    assert_eq!(count(&harness, gear_button), 0, "the bar leads back");
}

#[test]
fn the_guide_action_hands_the_docs_url_to_the_link_opener_and_closes() {
    let _g = serial();
    let _ambient = setup();
    let opened: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&opened);
    set_link_opener_for_tests(move |url| {
        sink.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(url.to_string());
    });
    let mut harness = sized(PHONE, Harness::mount);
    let before = harness.nav.depth();

    harness.tap_node("the getting-started link", link_button);
    harness.flush();
    harness.tap_node(
        "the sheet's guide action",
        button_labelled(SETUP_GUIDE_LABEL),
    );
    harness.pump_until("the sheet to leave", |h| h.nav.depth() == before);

    assert_eq!(
        *opened.lock().unwrap_or_else(|e| e.into_inner()),
        vec![DOCS_URL.to_string()],
        "exactly one launch, of the setup guide"
    );
}

fn gear_button(node: &Node) -> bool {
    node.role() == Role::Button && node.label() == Some(APP_SETTINGS_LABEL)
}

fn top_path(harness: &Harness) -> Option<String> {
    harness
        .nav
        .route_stack()
        .current_route()
        .map(|location| location.path.clone())
}

#[test]
fn app_settings_sits_beside_getting_started_with_no_server_connected() {
    let _g = serial();
    let _ambient = setup();
    let harness = Harness::mount();
    assert!(!expect_connection_controller().connected.get_untracked());

    let settings = harness.bounds("the app-settings button", gear_button);
    let info = harness.bounds("the getting-started affordance", link_button);
    assert!(
        info.x1 <= settings.x0 && (settings.y0 - info.y0).abs() < 0.5,
        "one row, orientation first: {info:?} vs {settings:?}"
    );
    assert!(settings.height() >= MIN_TAP_TARGET, "{settings:?}");
}

#[test]
fn the_app_settings_gear_pushes_the_app_settings_route() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    harness.tap_node("the app-settings gear", gear_button);
    harness.settle();

    assert_eq!(
        top_path(&harness).as_deref(),
        Some(APP_SETTINGS_ROUTE),
        "the gear opens app settings with nothing connected"
    );
}

#[test]
fn an_invalid_url_shows_the_inline_line_and_never_toasts_or_navigates() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    type_url(&mut harness, INVALID_URL);
    // Anything the mount itself may have queued is not this assertion's
    // business (the queue only ever grows — see `ui::toasts`' queue policy).
    app_toasts().clear();

    harness.tap_node("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });

    assert!(
        app_toasts().pending_untracked().is_empty(),
        "a validation reject is the inline line, never a toast"
    );
    assert!(harness.shows_value(URL_ERROR_MESSAGE), "the inline line");
    assert!(
        !harness
            .root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() != Role::TextInput)
            .any(|(_, node)| node.value().is_some_and(|v| v.contains(INVALID_URL))),
        "…which never echoes what was typed (the field itself holds it, nothing else)"
    );
    assert_eq!(harness.nav.depth(), 1, "nothing was pushed");
    assert!(
        !expect_connection_controller().connected.get_untracked(),
        "and no connection was opened"
    );
}

#[test]
fn editing_the_url_clears_the_inline_line() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    type_url(&mut harness, INVALID_URL);
    harness.tap_node("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });
    assert!(harness.shows_value(URL_ERROR_MESSAGE));

    harness.tap_node("the server URL field", |node| {
        node.role() == Role::TextInput
    });
    harness.type_text("x");
    assert!(!harness.shows_value(URL_ERROR_MESSAGE), "an edit clears it");
}

#[test]
fn a_rejected_url_then_a_successful_connect_leaves_no_inline_line() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());
    creds.controller.set_url(INVALID_URL.to_string());
    creds
        .controller
        .connect(&app_nav(), Rc::new(|_offer: CredentialOffer| {}), ungated());
    assert!(creds.controller.invalid.get_untracked());
    assert_eq!(
        creds.controller.url_error.get_untracked().as_deref(),
        Some(URL_ERROR_MESSAGE)
    );

    // Written straight to the signal: `set_url` would clear the line itself,
    // and this case is about the dial clearing it.
    creds.controller.url.set(VALID_URL.to_string());
    creds
        .controller
        .connect(&app_nav(), Rc::new(|_offer: CredentialOffer| {}), ungated());

    assert!(creds.connection.connected.get_untracked(), "it dialed");
    assert!(!creds.controller.invalid.get_untracked());
    assert_eq!(creds.controller.url_error.get_untracked(), None);
}

#[test]
fn applying_a_scanned_payload_clears_a_rejected_url() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());
    creds.controller.set_url(INVALID_URL.to_string());
    creds
        .controller
        .connect(&app_nav(), Rc::new(|_offer: CredentialOffer| {}), ungated());
    assert!(creds.controller.url_error.get_untracked().is_some());

    creds
        .controller
        .apply_scanned_payload(scanned_payload(false));

    assert!(!creds.controller.invalid.get_untracked());
    assert_eq!(creds.controller.url_error.get_untracked(), None);
}

#[test]
fn a_valid_url_connects_and_lands_on_sessions() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    type_url(&mut harness, VALID_URL);
    app_toasts().clear();

    harness.tap_node("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });
    harness.tap_node("the offer's Not now action", |node| {
        node.role() == Role::Button && node.label() == Some(OFFER_NOT_NOW)
    });

    let connection = expect_connection_controller();
    assert!(
        connection.connected.get_untracked(),
        "the mock connection opened"
    );
    let info = connection
        .server_info
        .get_untracked()
        .expect("a connected controller carries its server facts");
    assert_eq!(
        info.endpoint, VALID_URL,
        "the form's own endpoint was dialed"
    );
    assert_eq!(
        info.tls_label, "System trust",
        "…under the form's own trust posture"
    );
    assert_eq!(harness.nav.depth(), 2, "and the screen pushed a page");
    assert!(
        app_toasts().pending_untracked().is_empty(),
        "a clean connect raises nothing"
    );
}

fn mock_target() -> ConnectTarget {
    ConnectTarget {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::NoVerification,
        label: "Mock rig".to_string(),
        offer_credential: false,
        token: zeroize::Zeroizing::new(String::new()),
        remember: false,
        fingerprint: None,
    }
}

#[test]
fn a_successful_connect_clears_the_login_token() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();
    let nav: NavigatorController<AppState> = NavigatorController::new();
    let _router = install_app_router(&nav, &nav, Arc::clone(&connection));
    let controller = controller_over(
        Arc::new(MockSavedServersRepository::with_servers(Vec::new())),
        Arc::new(MockCredentialService::new()),
        Arc::clone(&connection),
    );
    controller.set_url(VALID_URL.to_string());
    controller.set_token("s3cr3t".to_string());

    controller.connect(&app_nav(), Rc::new(|_offer| {}), ungated());

    assert!(
        connection.connected.get_untracked(),
        "the connect itself still went through"
    );
    assert_eq!(
        controller.token.get_untracked().as_str(),
        "",
        "the token is scrubbed the instant a connection opens with it"
    );
}

#[test]
fn a_disconnect_via_the_connection_controller_clears_the_login_token() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    harness.tap_node("the login token field", |node| {
        node.role() == Role::PasswordInput
    });
    harness.type_text("leftover");
    assert_ne!(
        harness.field_values()[1],
        String::new(),
        "the token landed before any connection was opened"
    );

    let connection = expect_connection_controller();
    connection.connect(mock_target());
    harness.settle();
    assert_ne!(
        harness.field_values()[1],
        String::new(),
        "connecting through the connection controller directly (never through \
         `ConnectController::connect`) must not, by itself, touch the token — \
         only the screen's own connect edge does that"
    );

    connection.disconnect();
    harness.settle();

    assert_eq!(
        harness.field_values()[1],
        String::new(),
        "the disconnect edge (`connection.connected` true→false) scrubs the \
         token even though `ConnectController::connect` never ran — \
         `ConnectScreen` stays mounted+reconciled under whatever covers it, \
         and its own `build` is what watches this edge"
    );
}

#[test]
fn set_token_then_clear_token_round_trips_to_an_empty_buffer() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();
    let controller = controller_over(
        Arc::new(MockSavedServersRepository::seeded()),
        Arc::new(MockCredentialService::new()),
        connection,
    );

    controller.set_token("s3cr3t".to_string());
    assert_eq!(controller.token.get_untracked().as_str(), "s3cr3t");

    controller.clear_token();
    assert_eq!(
        controller.token.get_untracked().as_str(),
        "",
        "clearing after setting leaves an empty buffer, not the old one"
    );
}

#[test]
fn remembering_a_new_server_offers_its_credential() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    assert!(harness.remember_on(), "the form starts remembering");
    type_url(&mut harness, UNKNOWN_URL);
    harness.tap_node("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });

    assert_eq!(
        expect_connection_controller()
            .credential_offer
            .get_untracked(),
        Some(UNKNOWN_HOST.to_string()),
        "a remembered, not-yet-saved rig offers its credential, labelled by its \
         own host"
    );
    assert!(
        offer_dialog_up(&harness),
        "…and the offer is asked here rather than carried to Sessions (see \
         the offer section below)"
    );
}

#[test]
fn toggling_remember_off_suppresses_the_credential_offer() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    harness.tap_node("the remember toggle", |node| node.role() == Role::CheckBox);
    assert!(
        !harness.remember_on(),
        "the toggle is a control, not art: the press moved the controller's \
         signal and the rebuild reflected it"
    );

    type_url(&mut harness, UNKNOWN_URL);
    harness.tap_node("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });

    assert!(
        expect_connection_controller().connected.get_untracked(),
        "the connect itself still went through"
    );
    assert_eq!(
        expect_connection_controller()
            .credential_offer
            .get_untracked(),
        None,
        "…but nothing was offered for saving"
    );
    assert!(
        !offer_dialog_up(&harness),
        "…so no dialog held the redirect: {:?}",
        node_labels(&harness.root)
    );
}

#[test]
fn the_qr_sheet_opens_and_dismisses() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    harness.tap_node("the QR affordance", |node| {
        node.role() == Role::Button && node.label() == Some(PHONE_QR_LABEL)
    });
    assert_eq!(
        harness.nav.depth(),
        2,
        "the sheet is pushed as its own page"
    );

    harness.tap(SCRIM_POINT);
    harness.settle();
    harness.settle();

    assert_eq!(harness.nav.depth(), 1, "a scrim tap dismisses it");
    assert!(
        !expect_connection_controller().connected.get_untracked(),
        "and the placeholder sheet connects nothing"
    );
}

#[test]
fn the_qr_sheet_also_dismisses_on_escape() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    harness.tap_node("the QR affordance", |node| {
        node.role() == Role::Button && node.label() == Some(PHONE_QR_LABEL)
    });
    harness.tap(Point::new(SURFACE.width / 2.0, SURFACE.height - 40.0));
    harness
        .root
        .event(&mut harness.state, &named_key(NamedKey::Escape));
    harness.settle();
    harness.settle();

    assert_eq!(harness.nav.depth(), 1);
}

fn scanned_payload(read_only: bool) -> PairingPayload {
    let ro = u8::from(read_only);
    let uri = format!(
        "muxr://pair?v=2&h=192.168.1.100&p=50051&t={PAIRED_TOKEN_B64}&ro={ro}&n=Home%20Rig\
         &tm=pin&fp={PAIRED_FINGERPRINT}"
    );
    parse_pairing_uri(&uri).expect("the fixture URI is a well-formed pairing code")
}

fn scanned_payload_ca(read_only: bool) -> PairingPayload {
    let ro = u8::from(read_only);
    let uri = format!(
        "muxr://pair?v=2&h=192.168.1.100&p=50051&t={PAIRED_TOKEN_B64}&ro={ro}&n=Home%20Rig&tm=ca"
    );
    parse_pairing_uri(&uri).expect("the fixture URI is a well-formed pairing code")
}

const PAIRED_ENDPOINT: &str = "192.168.1.100:50051";
const PAIRED_TOKEN_B64: &str = "czNjcjN0LXRva2Vu";
/// …and in the clear, which is what the form must end up holding.
const PAIRED_TOKEN: &str = "s3cr3t-token";
const PAIRED_FINGERPRINT: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

type FormLogic = Box<dyn FnMut(&mut ()) -> AnyView<()>>;

struct Form {
    root: RenderRoot<(), AnyView<()>>,
    logic: FormLogic,
    state: (),
    tcx: TextContext,
}

impl Form {
    fn mount(controller: &Arc<ConnectController>, on_connect_pinned: Rc<dyn Fn()>) -> Self {
        let theme = frust_glyph::baseline();
        let live = Live {
            controller: Arc::clone(controller),
            on_connect: Rc::new(|| {}),
            on_connect_pinned,
            on_saved_tap: Rc::new(|_index| {}),
            on_saved_delete: Rc::new(|_index| {}),
            on_unlock: Rc::new(|| {}),
            on_reset_credentials: Rc::new(|| {}),
            on_scan: Rc::new(|| {}),
            on_certificate: Rc::new(|| {}),
            on_getting_started: Rc::new(|| {}),
            on_app_settings: Rc::new(|| {}),
            on_back: Rc::new(|| {}),
        };
        let logic: FormLogic = Box::new(move |_state: &mut ()| {
            connect_layout(phone_pieces::<()>(&theme, PHONE_TITLE, PHONE_LINE, &live))
        });
        let mut form = Form {
            root: RenderRoot::new(),
            logic,
            state: (),
            tcx: TextContext::new(),
        };
        form.frame();
        form
    }

    /// One frame at [`SURFACE`].
    fn frame(&mut self) {
        frame_sized(
            &mut self.root,
            &mut self.logic,
            &mut self.state,
            &mut self.tcx,
            SURFACE,
        );
    }

    fn field_values(&self) -> Vec<String> {
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
            .filter_map(|(_, node)| node.value().map(str::to_string))
            .collect()
    }

    fn shows_value(&self, value: &str) -> bool {
        self.root
            .semantics()
            .nodes
            .iter()
            .any(|(_, node)| node.value() == Some(value))
    }

    fn chips(&self, label: &str) -> usize {
        self.root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| node.role() == Role::Status && node.label() == Some(label))
            .count()
    }

    fn button(&self, label: &str) -> Option<Point> {
        self.root.semantics().nodes.iter().find_map(|(_, node)| {
            if node.role() != Role::Button || node.label() != Some(label) {
                return None;
            }
            let bounds = node.bounds()?;
            Some(Point::new(
                (bounds.x0 + bounds.x1) / 2.0,
                (bounds.y0 + bounds.y1) / 2.0,
            ))
        })
    }

    /// Tap the button labelled `label` and render the frame after it.
    fn tap_button(&mut self, label: &str) {
        let point = self
            .button(label)
            .unwrap_or_else(|| panic!("no button labelled {label:?}"));
        tap(&mut self.root, &mut self.state, point);
        self.frame();
    }

    fn trust_selected(&self, label: &str) -> bool {
        certificate_row_of(&self.root) == format!("{CERTIFICATE_PREFIX}{label}")
    }
}

/// A controller over an **empty** saved-server store and the app-scoped
/// (mock-backed) connection — see [`Form`]'s note on why the store is empty.
fn pairing_controller() -> Arc<ConnectController> {
    let connection = muxr::connection::provide_connection_controller();
    controller_over(
        Arc::new(MockSavedServersRepository::with_servers(Vec::new())),
        Arc::new(MockCredentialService::new()),
        connection,
    )
}

fn ungated() -> GatePrompt {
    Rc::new(|block: ServerLimitBlock| {
        panic!(
            "the free-tier gate refused this connect, asking to forget {:?}",
            block
                .to_forget
                .iter()
                .map(SavedServer::endpoint)
                .collect::<Vec<String>>()
        )
    })
}

fn free_pro() -> Arc<ProController> {
    let repository = Arc::new(MockEntitlementRepository::free()) as SharedEntitlementRepository;
    Arc::new(ProController::new(repository))
}

fn controller_over(
    servers: Arc<MockSavedServersRepository>,
    credentials: Arc<MockCredentialService>,
    connection: Arc<ConnectionController>,
) -> Arc<ConnectController> {
    controller_with_tokens(
        servers,
        credentials,
        Arc::new(MockAuthTokensRepository::seeded()),
        connection,
        free_pro(),
    )
}

fn controller_with_tokens(
    servers: Arc<MockSavedServersRepository>,
    credentials: Arc<MockCredentialService>,
    tokens: Arc<MockAuthTokensRepository>,
    connection: Arc<ConnectionController>,
    pro: Arc<ProController>,
) -> Arc<ConnectController> {
    Arc::new(ConnectController::new(
        servers,
        credentials,
        tokens,
        connection,
        pro,
        KeyringHandle::new(),
    ))
}

#[test]
fn the_qr_sheet_shows_the_no_camera_state_off_device() {
    let _g = serial();
    let _ambient = setup();
    let mut state = MuxrApp.init();
    let controller = pairing_controller();
    let mut logic: Logic =
        Box::new(move |_state| any(qr_sheet_body(Rc::new(|| {}), Arc::clone(&controller))));
    let mut root: RenderRoot<AppState, AnyView<AppState>> = RenderRoot::new();
    let mut tcx = TextContext::new();
    let scene = frame_sized(&mut root, &mut logic, &mut state, &mut tcx, SURFACE);

    let values: Vec<String> = root
        .semantics()
        .nodes
        .iter()
        .filter_map(|(_, node)| node.value().map(str::to_string))
        .collect();
    assert!(
        values.iter().any(|value| value == NO_CAMERA),
        "the sheet explains why there is no viewfinder: {values:?}"
    );
    assert!(
        !root
            .semantics()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == Role::Button),
        "no retry is offered where retrying cannot change the answer"
    );
    // …and it still draws the scan-frame placeholder, as a vector.
    assert_eq!(
        scene.paths.len(),
        1,
        "the placeholder viewfinder's mark is the sheet's one vector: {:?}",
        scene.paths
    );
}

#[test]
fn a_scanned_payload_prefills_the_form_and_raises_the_pinned_cta() {
    let _g = serial();
    let _ambient = setup();
    let controller = pairing_controller();
    let mut form = Form::mount(&controller, Rc::new(|| {}));

    assert_eq!(
        form.button(PINNED_CONNECT_LABEL),
        None,
        "nothing scanned yet, so there is nothing to connect from"
    );

    controller.apply_scanned_payload(scanned_payload(true));
    form.frame();

    assert_eq!(
        form.field_values(),
        vec![
            PAIRED_ENDPOINT.to_string(),
            "\u{2022}".repeat(PAIRED_TOKEN.chars().count()),
        ],
        "the scan prefilled both fields — the token masked, like any other"
    );
    assert_eq!(
        controller.token.get_untracked().as_str(),
        PAIRED_TOKEN,
        "…and the real token is what landed behind the mask"
    );
    assert!(!form.trust_selected(SYSTEM_TRUST) && !form.trust_selected(INSECURE_TRUST));
    assert!(form.trust_selected(PINNED_TRUST), "the scanned pin shows");
    // The explicit action — a scan prefills, only this connects.
    assert!(
        form.button(PINNED_CONNECT_LABEL).is_some(),
        "the pinned CTA appears with the pairing"
    );
    assert!(form.shows_value(PAIRING_CAPTION));
    assert!(
        form.button(CONNECT_LABEL).is_some(),
        "…beside the ordinary CTA, which never goes away"
    );
    assert_eq!(
        form.chips(READ_ONLY_CHIP),
        1,
        "a ro=1 code surfaces its read-only chip on the form"
    );
}

#[test]
fn a_read_write_pairing_shows_no_read_only_chip() {
    let _g = serial();
    let _ambient = setup();
    let controller = pairing_controller();
    let mut form = Form::mount(&controller, Rc::new(|| {}));

    controller.apply_scanned_payload(scanned_payload(false));
    form.frame();

    assert!(form.button(PINNED_CONNECT_LABEL).is_some());
    assert_eq!(
        form.chips(READ_ONLY_CHIP),
        0,
        "the chip is a fact about the credential, not decoration on the banner"
    );
}

#[test]
fn the_pinned_cta_connects_with_the_codes_own_trust_and_token() {
    let _g = serial();
    let _ambient = setup();
    let _app = MuxrApp.init();
    let connection = expect_connection_controller();
    let nav_controller: NavigatorController<AppState> = NavigatorController::new();
    let _router = install_app_router(&nav_controller, &nav_controller, Arc::clone(&connection));

    let controller = controller_over(
        Arc::new(MockSavedServersRepository::with_servers(Vec::new())),
        Arc::new(MockCredentialService::new()),
        Arc::clone(&connection),
    );
    let pinned = {
        let controller = Arc::clone(&controller);
        Rc::new(move || controller.connect_from_pairing(&app_nav(), ungated()))
    };
    let mut form = Form::mount(&controller, pinned);

    controller.apply_scanned_payload(scanned_payload(false));
    form.frame();
    form.tap_button(PINNED_CONNECT_LABEL);

    assert!(
        connection.connected.get_untracked(),
        "the mock connection opened"
    );
    let info = connection
        .server_info
        .get_untracked()
        .expect("a connected controller carries its server facts");
    assert_eq!(
        info.endpoint, PAIRED_ENDPOINT,
        "the scanned endpoint was dialed"
    );
    assert_eq!(
        info.trust_mode,
        TrustMode::Pinned,
        "…under the posture the code pinned, not the selector's default"
    );
    assert_eq!(
        connection.credential_offer.get_untracked(),
        None,
        "the manual save offer must not fire for a scanned credential"
    );
    assert_eq!(
        controller.pending_pairing.get_untracked(),
        None,
        "a live session consumes the pairing"
    );
    assert_eq!(
        controller.token.get_untracked().as_str(),
        "",
        "…and the token's job ended with the connection it opened"
    );
    assert_eq!(
        form.button(PINNED_CONNECT_LABEL),
        None,
        "so the pinned CTA goes with it"
    );
}

#[test]
fn a_failed_pinned_connect_keeps_the_form_filled_and_the_cta_up() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();
    let nav_controller: NavigatorController<AppState> = NavigatorController::new();
    let _router = install_app_router(&nav_controller, &nav_controller, Arc::clone(&connection));
    connection.connecting.set(true);
    let controller = controller_over(
        Arc::new(MockSavedServersRepository::with_servers(Vec::new())),
        Arc::new(MockCredentialService::new()),
        Arc::clone(&connection),
    );
    let pinned = {
        let controller = Arc::clone(&controller);
        Rc::new(move || controller.connect_from_pairing(&app_nav(), ungated()))
    };
    let mut form = Form::mount(&controller, pinned);

    controller.apply_scanned_payload(scanned_payload(false));
    form.frame();
    form.tap_button(PINNED_CONNECT_LABEL);

    assert!(!connection.connected.get_untracked(), "nothing opened");
    assert_eq!(
        controller.token.get_untracked().as_str(),
        PAIRED_TOKEN,
        "the token survives a connect that did not happen"
    );
    assert!(
        controller.pending_pairing.get_untracked().is_some(),
        "…and so does the pairing"
    );
    assert!(
        form.button(PINNED_CONNECT_LABEL).is_some(),
        "so a retry is one tap"
    );
}

#[test]
fn editing_the_endpoint_away_from_the_scan_drops_the_pairing() {
    let _g = serial();
    let _ambient = setup();
    let controller = pairing_controller();
    let mut form = Form::mount(&controller, Rc::new(|| {}));

    controller.apply_scanned_payload(scanned_payload(false));
    form.frame();
    assert!(form.button(PINNED_CONNECT_LABEL).is_some());

    controller.set_url(PAIRED_ENDPOINT.to_string());
    form.frame();
    assert!(
        form.button(PINNED_CONNECT_LABEL).is_some(),
        "the pairing still names what the field says"
    );

    controller.set_url("other.example:50051".to_string());
    form.frame();

    assert_eq!(
        controller.pending_pairing.get_untracked(),
        None,
        "the pin belongs to the scanned address, not to whatever is typed next"
    );
    assert_eq!(
        form.button(PINNED_CONNECT_LABEL),
        None,
        "…so the CTA that would have used it is gone"
    );
    assert!(
        form.trust_selected(SYSTEM_TRUST),
        "and the posture falls back to the manual default rather than staying \
         pinned with no pin behind it"
    );
    assert!(!form.trust_selected(PINNED_TRUST));
}

#[test]
fn editing_the_token_drops_the_pairing_too() {
    // The pinned CTA sends the *payload's* token; a hand-typed one would make
    // the form say one thing and the button do another.
    let _g = serial();
    let _ambient = setup();
    let controller = pairing_controller();
    let mut form = Form::mount(&controller, Rc::new(|| {}));

    controller.apply_scanned_payload(scanned_payload(false));
    form.frame();
    assert!(form.button(PINNED_CONNECT_LABEL).is_some());

    controller.set_token("typed-by-hand".to_string());
    form.frame();

    assert_eq!(controller.pending_pairing.get_untracked(), None);
    assert_eq!(form.button(PINNED_CONNECT_LABEL), None);
    assert_eq!(
        form.field_values()[0],
        PAIRED_ENDPOINT,
        "only the pairing is dropped — the prefilled endpoint stays typed"
    );
}

#[test]
fn the_ordinary_cta_still_connects_while_a_matching_pairing_is_stashed() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();
    let controller = controller_over(
        Arc::new(MockSavedServersRepository::with_servers(Vec::new())),
        Arc::new(MockCredentialService::new()),
        connection,
    );

    controller.apply_scanned_payload(scanned_payload(false));
    let target = controller
        .validated_target()
        .expect("the prefilled endpoint is dialable");

    assert_eq!(target.trust_mode, TrustMode::Pinned);
    assert_eq!(target.fingerprint.as_deref(), Some(PAIRED_FINGERPRINT));
    assert!(
        !target.offer_credential,
        "a scanned credential's save is the pairing flow's own step, never the \
         manual offer"
    );
}

#[test]
fn choosing_a_trust_mode_by_hand_drops_the_pairing() {
    let _g = serial();
    let _ambient = setup();
    let controller = pairing_controller();
    let mut form = Form::mount(&controller, Rc::new(|| {}));

    controller.apply_scanned_payload(scanned_payload_ca(false));
    form.frame();
    assert!(form.button(PAIRED_CONNECT_LABEL).is_some());

    controller.select_trust_mode(TrustMode::NoVerification);
    form.frame();

    assert_eq!(
        controller.pending_pairing.get_untracked(),
        None,
        "a manual posture that disagrees with the pairing's own drops it"
    );
    assert_eq!(
        controller
            .validated_target()
            .expect("the prefilled endpoint is still dialable")
            .trust_mode,
        TrustMode::NoVerification,
        "…and the chosen posture is what a dial actually uses"
    );
    assert_eq!(
        controller.token.get_untracked().as_str(),
        PAIRED_TOKEN,
        "the scanned token stays typed even though the pairing itself is gone"
    );
    assert_eq!(
        form.button(PAIRED_CONNECT_LABEL),
        None,
        "the paired CTA goes with the pairing it depended on"
    );
}

#[test]
fn re_selecting_the_pairings_own_trust_keeps_it() {
    let _g = serial();
    let _ambient = setup();
    let controller = pairing_controller();
    let mut form = Form::mount(&controller, Rc::new(|| {}));

    controller.apply_scanned_payload(scanned_payload_ca(false));
    form.frame();
    assert!(form.button(PAIRED_CONNECT_LABEL).is_some());

    controller.select_trust_mode(TrustMode::System);
    form.frame();

    assert!(
        controller.pending_pairing.get_untracked().is_some(),
        "re-picking the pairing's own posture is not a manual override"
    );
    assert!(
        form.button(PAIRED_CONNECT_LABEL).is_some(),
        "…so the paired CTA stays up"
    );
}

/// The endpoint every credential case operates on — deliberately not one of the
/// seeded rows, so the fixture's own row is the only thing under test.
const CRED_ENDPOINT: &str = "cred.example:50051";
const CRED_TOKEN: &str = "stored-s3cr3t";
const DELETE_CRED_LABEL: &str = "Delete Cred rig";
const REMOVE_TITLE: &str = "Remove server?";
const REMOVE_CONFIRM: &str = "Remove";

fn credential_row(has_credential: bool, token_name: Option<&str>) -> SavedServer {
    SavedServer {
        host: "cred.example".to_string(),
        port: 50051,
        trust_mode: TrustMode::System,
        label: "Cred rig".to_string(),
        last_used_ms: 1_700_000_000_000,
        read_only: false,
        has_credential,
        token_name: token_name.map(str::to_string),
        fingerprint: None,
    }
}

struct Creds {
    controller: Arc<ConnectController>,
    credentials: Arc<MockCredentialService>,
    servers: Arc<MockSavedServersRepository>,
    tokens: Arc<MockAuthTokensRepository>,
    connection: Arc<ConnectionController>,
    pro: Arc<ProController>,
    _router: Rc<dyn Any>,
}

fn credential_fixture(rows: Vec<SavedServer>) -> Creds {
    let connection = muxr::connection::provide_connection_controller();
    let nav: NavigatorController<AppState> = NavigatorController::new();
    let router = install_app_router(&nav, &nav, Arc::clone(&connection));
    let servers = Arc::new(MockSavedServersRepository::with_servers(rows));
    let credentials = Arc::new(MockCredentialService::new());
    let tokens = Arc::new(MockAuthTokensRepository::seeded());
    let pro = free_pro();
    let controller = controller_with_tokens(
        Arc::clone(&servers),
        Arc::clone(&credentials),
        Arc::clone(&tokens),
        Arc::clone(&connection),
        Arc::clone(&pro),
    );
    Creds {
        controller,
        credentials,
        servers,
        tokens,
        connection,
        pro,
        _router: router,
    }
}

fn pump_until_done(what: &str, mut done: impl FnMut() -> bool) {
    let runtime = frust_reactive::ReactiveRuntime::get().expect("setup() installed the runtime");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        runtime.pump_local();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn stored_row(servers: &MockSavedServersRepository) -> SavedServer {
    servers
        .list()
        .expect("the mock store never fails")
        .into_iter()
        .find(|server| server.endpoint() == CRED_ENDPOINT)
        .expect("the fixture's row")
}

#[test]
fn unlocking_a_saved_row_connects_with_the_recovered_token() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, Some("token_2"))]);
    creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);

    creds
        .controller
        .recover_and_connect(stored_row(&creds.servers), &app_nav());
    pump_until_done("the recovered connect", || {
        creds.connection.connected.get_untracked()
    });

    assert_eq!(
        creds.credentials.prompts(),
        vec!["Unlock Cred rig".to_string()],
        "exactly one prompt, naming the rig rather than anything secret"
    );
    let info = creds
        .connection
        .server_info
        .get_untracked()
        .expect("a connected controller carries its facts");
    assert_eq!(info.endpoint, CRED_ENDPOINT, "the row's own endpoint");
    assert_eq!(
        info.trust_mode,
        TrustMode::System,
        "…under the posture the row stored"
    );
    assert_eq!(
        creds.connection.credential_offer.get_untracked(),
        None,
        "a credential this connect just read is never offered for saving"
    );
    assert!(
        stored_row(&creds.servers).has_credential,
        "the login upsert carries the credential fields forward rather than \
         wiping the very credential it just used"
    );
}

#[test]
fn a_canceled_unlock_is_silent_and_leaves_the_form_alone() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, None)]);
    creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);
    creds.credentials.set_gate(CredentialStatus::Canceled);

    creds
        .controller
        .recover_and_connect(stored_row(&creds.servers), &app_nav());
    pump_until_done("the canceled unlock", || {
        !creds.controller.unlocking.get_untracked()
    });

    assert!(
        !creds.connection.connected.get_untracked(),
        "nothing opened"
    );
    assert_eq!(
        creds.controller.url.get_untracked(),
        String::new(),
        "a cancel prefills nothing — the user dismissed their own prompt"
    );
}

#[test]
fn every_refused_unlock_reports_its_own_reason_and_prefills_the_form() {
    // The whole outcome table, in one process: each branch says its own thing
    // and leaves the manual form filled in, since the manual login is the only
    // path left once the gate refuses (there is no plain-storage fallback).
    let _g = serial();
    let _ambient = setup();
    for status in [
        CredentialStatus::NotEnrolled,
        CredentialStatus::NoDeviceCredential,
        CredentialStatus::LockedOut,
        CredentialStatus::Unavailable,
        CredentialStatus::Failed,
    ] {
        let creds = credential_fixture(vec![credential_row(true, None)]);
        creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);
        creds.credentials.set_gate(status);

        creds
            .controller
            .recover_and_connect(stored_row(&creds.servers), &app_nav());
        pump_until_done("the refused unlock", || {
            !creds.controller.unlocking.get_untracked()
        });

        assert!(
            !creds.connection.connected.get_untracked(),
            "{status:?} must not connect"
        );
        assert_eq!(
            creds.controller.url.get_untracked(),
            CRED_ENDPOINT,
            "{status:?} falls back to the manual form for that same server"
        );
        assert!(
            status.message().is_some(),
            "{status:?} has something to say to the user"
        );
        assert!(
            stored_row(&creds.servers).has_credential,
            "{status:?} is a refusal, not a loss — the credential is still there"
        );
    }
}

#[test]
fn a_gate_that_passes_over_an_empty_store_reports_no_saved_credential() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, None)]);

    creds
        .controller
        .recover_and_connect(stored_row(&creds.servers), &app_nav());
    pump_until_done("the empty-store unlock", || {
        !creds.controller.unlocking.get_untracked()
    });

    assert!(!creds.connection.connected.get_untracked());
    assert_eq!(
        creds.controller.url.get_untracked(),
        CRED_ENDPOINT,
        "the manual form is prefilled for that server"
    );
    assert_eq!(
        CredentialStatus::NotFound.message(),
        Some("No saved credential found. Please log in manually.")
    );
}

#[test]
fn an_invalidated_key_forgets_the_credential_it_can_no_longer_read() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, Some("token_2"))]);
    creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);
    creds.credentials.set_gate(CredentialStatus::KeyInvalidated);

    creds
        .controller
        .recover_and_connect(stored_row(&creds.servers), &app_nav());
    pump_until_done("the invalidated unlock", || {
        !stored_row(&creds.servers).has_credential
    });

    assert!(!creds.connection.connected.get_untracked());
    let row = stored_row(&creds.servers);
    assert!(
        !row.has_credential && row.token_name.is_none(),
        "an enrollment change makes the secret unreadable forever, so the row \
         must stop claiming one: {row:?}"
    );
    assert_eq!(
        creds.credentials.stored(CRED_ENDPOINT),
        None,
        "…and the dead entry is dropped, the plugin's own recovery for it"
    );
    assert_eq!(
        creds.controller.url.get_untracked(),
        CRED_ENDPOINT,
        "the manual form is still prefilled"
    );
}

#[test]
fn a_saved_row_with_no_credential_refills_the_form_without_raising_a_prompt() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(false, None)]);

    creds.controller.saved_row_tapped(0, &app_nav());

    assert!(
        creds.credentials.prompts().is_empty(),
        "there is nothing to unlock, so nothing may prompt"
    );
    assert_eq!(creds.controller.url.get_untracked(), CRED_ENDPOINT);
    assert!(!creds.connection.connected.get_untracked());
}

fn connect_fixture(creds: &Creds) -> Rc<RefCell<Vec<(String, bool)>>> {
    let offered: Rc<RefCell<Vec<(String, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&offered);
    creds.controller.set_url(CRED_ENDPOINT.to_string());
    creds.controller.connect(
        &app_nav(),
        Rc::new(move |offer: CredentialOffer| {
            record.borrow_mut().push((offer.label, offer.replacing))
        }),
        ungated(),
    );
    assert!(
        creds.connection.connected.get_untracked(),
        "the mock backend settles a connect before `connect` returns"
    );
    offered
}

#[test]
fn accepting_the_offer_mints_a_token_stores_it_and_records_it_on_the_row() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());
    let offered = connect_fixture(&creds);
    assert_eq!(
        offered.borrow().as_slice(),
        [("cred.example".to_string(), false)],
        "the connect handed its offer to the screen's prompt rather than \
         redirecting past it (the held redirect) — as a first-time save, since \
         this device holds nothing for that rig yet"
    );
    creds
        .connection
        .set_credential_saver(creds.controller.credential_saver());
    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));

    creds.connection.accept_credential_offer();
    pump_until_done("the credential save", || {
        stored_row(&creds.servers).has_credential
    });

    let row = stored_row(&creds.servers);
    let token_name = row.token_name.clone().expect("the minted token's name");
    assert!(
        token_name.starts_with("muxr-mobile-"),
        "a token minted for this device says so: {token_name}"
    );
    assert!(
        creds
            .tokens
            .snapshot()
            .iter()
            .any(|token| token.name == token_name),
        "…and it exists on the server"
    );
    let stored = creds
        .credentials
        .stored(CRED_ENDPOINT)
        .expect("the minted secret is what was stored");
    assert!(
        stored.starts_with("mock-secret-"),
        "the *freshly minted* secret is stored, never the form's own token: {stored}"
    );
    assert_eq!(
        creds.connection.credential_offer.get_untracked(),
        None,
        "the offer is consumed"
    );
}

#[test]
fn a_denied_gate_revokes_the_token_it_just_minted() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());
    connect_fixture(&creds);
    creds
        .connection
        .set_credential_saver(creds.controller.credential_saver());
    creds.credentials.set_gate(CredentialStatus::Canceled);
    let before = creds.tokens.snapshot().len();
    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));

    creds.connection.accept_credential_offer();
    pump_until_done("the denied save", || {
        creds.tokens.snapshot().len() == before && !creds.credentials.prompts().is_empty()
    });

    assert_eq!(
        creds.tokens.snapshot().len(),
        before,
        "a token nobody can hold must not be left orphaned on the server"
    );
    assert_eq!(
        creds.credentials.stored(CRED_ENDPOINT),
        None,
        "and nothing was stored"
    );
    assert!(
        !stored_row(&creds.servers).has_credential,
        "…so the row still claims no credential"
    );
}

#[test]
fn re_saving_rotates_the_previous_token_only_after_the_new_one_is_stored() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());
    connect_fixture(&creds);
    creds
        .connection
        .set_credential_saver(creds.controller.credential_saver());

    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));
    creds.connection.accept_credential_offer();
    pump_until_done("the first save", || {
        stored_row(&creds.servers).has_credential
    });
    let first = stored_row(&creds.servers)
        .token_name
        .expect("the first minted token");

    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));
    creds.connection.accept_credential_offer();
    // Waiting on the *revoke* rather than on the row: the rotation's whole
    // contract is that the old token outlives the new credential's write, so
    // the row changing first is exactly what this must not mistake for done.
    let revoked = |creds: &Creds| {
        !creds
            .tokens
            .snapshot()
            .iter()
            .any(|token| token.name == first)
    };
    pump_until_done("the second save", || revoked(&creds));

    let names: Vec<String> = creds
        .tokens
        .snapshot()
        .into_iter()
        .map(|token| token.name)
        .collect();
    assert!(
        !names.contains(&first),
        "the previous token is revoked once the new credential is persisted: {names:?}"
    );
    let second = stored_row(&creds.servers)
        .token_name
        .expect("the second minted token");
    assert!(names.contains(&second), "…and the new one survives");
}

#[test]
fn a_read_only_session_never_mints_a_credential() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());
    connect_fixture(&creds);
    creds
        .connection
        .set_credential_saver(creds.controller.credential_saver());
    creds.connection.is_read_only.set(true);
    let before = creds.tokens.snapshot().len();
    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));

    creds.connection.accept_credential_offer();

    assert_eq!(
        creds.connection.credential_offer.get_untracked(),
        None,
        "the offer is still consumed"
    );
    assert_eq!(creds.tokens.snapshot().len(), before, "…but nothing minted");
    assert!(creds.credentials.prompts().is_empty(), "…and nothing gated");
}

#[test]
fn a_successful_pairing_stores_the_scanned_token_behind_one_prompt() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());

    creds
        .controller
        .apply_scanned_payload(scanned_payload(false));
    creds.controller.connect_from_pairing(&app_nav(), ungated());
    pump_until_done("the paired credential save", || {
        creds.credentials.stored(PAIRED_ENDPOINT).is_some()
    });

    assert_eq!(
        creds.credentials.stored(PAIRED_ENDPOINT).as_deref(),
        Some(PAIRED_TOKEN),
        "the QR's own token is the credential — nothing is minted for it"
    );
    assert_eq!(
        creds.credentials.prompts().len(),
        1,
        "exactly one prompt per successful pairing tap"
    );
    let row = creds
        .servers
        .list()
        .expect("the mock store never fails")
        .into_iter()
        .find(|server| server.endpoint() == PAIRED_ENDPOINT)
        .expect("the login upsert wrote the paired rig's row");
    assert!(row.has_credential);
    assert_eq!(
        row.token_name, None,
        "muxrctl minted that token, so this device has no name to revoke it by"
    );
    assert_eq!(row.trust_mode, TrustMode::Pinned);
    assert_eq!(row.fingerprint.as_deref(), Some(PAIRED_FINGERPRINT));
}

#[test]
fn a_denied_pairing_gate_leaves_the_session_live_and_the_row_unsaved() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());
    creds.credentials.set_gate(CredentialStatus::Canceled);

    creds
        .controller
        .apply_scanned_payload(scanned_payload(false));
    creds.controller.connect_from_pairing(&app_nav(), ungated());
    pump_until_done("the denied pairing gate", || {
        !creds.credentials.prompts().is_empty()
    });

    assert!(
        creds.connection.connected.get_untracked(),
        "the session opened before the prompt and is unaffected by it"
    );
    assert_eq!(creds.credentials.stored(PAIRED_ENDPOINT), None);
    let row = creds
        .servers
        .list()
        .expect("the mock store never fails")
        .into_iter()
        .find(|server| server.endpoint() == PAIRED_ENDPOINT)
        .expect("the login upsert still wrote the row");
    assert!(!row.has_credential);
}

#[test]
fn a_successful_connect_writes_the_servers_metadata_row() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(Vec::new());

    connect_fixture(&creds);

    let row = stored_row(&creds.servers);
    assert_eq!(
        row.label, "cred.example",
        "a new rig is labelled by its host"
    );
    assert_eq!(row.trust_mode, TrustMode::System);
    assert!(!row.read_only);
    assert!(row.last_used_ms > 0, "the login stamped its recency");
    assert!(!row.has_credential, "…and claims no credential yet");
    assert_eq!(
        creds.controller.saved.get_untracked().len(),
        1,
        "the screen's own list is refreshed with it"
    );
}

fn fixture_rows(servers: &MockSavedServersRepository) -> Vec<SavedServer> {
    servers.list().expect("the mock store never fails")
}

#[test]
fn forgetting_a_saved_server_drops_its_credential_its_row_and_nothing_else() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, Some("token_2"))]);
    creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);
    let tokens_before: Vec<String> = creds
        .tokens
        .snapshot()
        .into_iter()
        .map(|token| token.name)
        .collect();
    // The form is prefilled from the very row about to go — typed (or
    // prefilled) text belongs to the user and must survive the row it came
    // from.
    creds.controller.select_saved(0);
    creds.controller.set_token("typed-by-hand".to_string());

    creds
        .controller
        .forget_saved_server(stored_row(&creds.servers));
    pump_until_done("the local delete", || {
        fixture_rows(&creds.servers).is_empty()
    });

    assert_eq!(
        creds.credentials.stored(CRED_ENDPOINT),
        None,
        "the secret goes with the row it was filed under"
    );
    assert!(
        creds.credentials.prompts().is_empty(),
        "…through the one credential operation that runs no gate: {:?}",
        creds.credentials.prompts()
    );
    assert_eq!(
        creds.controller.saved.get_untracked().len(),
        0,
        "…and the screen's own list is refreshed rather than left stale"
    );
    let tokens_after: Vec<String> = creds
        .tokens
        .snapshot()
        .into_iter()
        .map(|token| token.name)
        .collect();
    assert_eq!(
        tokens_after, tokens_before,
        "this delete is local: the server-side token behind the credential is \
         untouched (revoking one is `muxrctl`'s job, and Settings' own flow)"
    );
    assert_eq!(
        creds.controller.url.get_untracked(),
        CRED_ENDPOINT,
        "the form keeps the address the user was about to connect with"
    );
    assert_eq!(
        creds.controller.token.get_untracked().as_str(),
        "typed-by-hand",
        "…and the token they typed into it"
    );
}

#[test]
fn forgetting_the_currently_connected_server_leaves_the_live_session_alone() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, Some("token_2"))]);
    creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);
    connect_fixture(&creds);
    assert!(creds.connection.connected.get_untracked());

    creds
        .controller
        .forget_saved_server(stored_row(&creds.servers));
    pump_until_done("the local delete", || {
        fixture_rows(&creds.servers).is_empty()
    });

    assert!(
        creds.connection.connected.get_untracked(),
        "the connection is untouched by a delete that only clears storage"
    );
    assert!(
        creds.connection.server_info.get_untracked().is_some(),
        "…facts and all"
    );
}

#[test]
fn a_failed_credential_delete_leaves_the_row_and_its_secret_exactly_as_they_were() {
    // The ordering contract: the secret first, the row only if the secret went
    // — a row removed ahead of a failed delete would strand a secret filed
    // under the very endpoint that stopped being listed.
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, Some("token_2"))]);
    creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);
    creds.credentials.set_delete_failure(true);
    app_toasts().clear();

    creds
        .controller
        .forget_saved_server(stored_row(&creds.servers));
    pump_until_done("the refused delete", || {
        !app_toasts().pending_untracked().is_empty()
    });

    assert_eq!(
        fixture_rows(&creds.servers).len(),
        1,
        "the row survives a delete that could not clear its secret"
    );
    assert_eq!(
        creds.credentials.stored(CRED_ENDPOINT).as_deref(),
        Some(CRED_TOKEN),
        "…and so does the secret itself"
    );
    assert!(
        stored_row(&creds.servers).has_credential,
        "…so the row still tells the truth about it"
    );
}

#[test]
fn a_saved_credential_login_never_re_raises_the_save_offer() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, Some("token_2"))]);
    creds.credentials.seed(CRED_ENDPOINT, CRED_TOKEN);

    creds
        .controller
        .recover_and_connect(stored_row(&creds.servers), &app_nav());
    pump_until_done("the recovered connect", || {
        creds.connection.connected.get_untracked()
    });

    assert_eq!(
        creds.connection.credential_offer.get_untracked(),
        None,
        "a credential this connect just read is never offered back"
    );
    assert_eq!(
        creds.credentials.prompts(),
        vec!["Unlock Cred rig".to_string()],
        "…and the unlock's own prompt is the only one raised"
    );
}

#[test]
fn accepting_the_offer_at_a_known_server_replaces_its_credential_and_keeps_one_row() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![credential_row(true, Some("token_2"))]);
    creds.credentials.seed(CRED_ENDPOINT, "stale-token");

    let offered = connect_fixture(&creds);
    assert_eq!(
        offered.borrow().as_slice(),
        [("Cred rig".to_string(), true)],
        "a manual connect at a known server raises the offer, labelled by the \
         row's own stored label — and as a *replacement*, since a credential \
         for it is already stored"
    );
    creds
        .connection
        .set_credential_saver(creds.controller.credential_saver());
    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));

    creds.connection.accept_credential_offer();
    // Waiting on the *rotation* rather than on the stored secret: the replaced
    // token is revoked only once the new credential is persisted, so the store
    // changing first is exactly what this must not mistake for done.
    pump_until_done("the replacement save", || {
        !creds
            .tokens
            .snapshot()
            .iter()
            .any(|token| token.name == "token_2")
    });

    let rows = fixture_rows(&creds.servers);
    assert_eq!(
        rows.iter()
            .filter(|server| server.endpoint() == CRED_ENDPOINT)
            .count(),
        1,
        "the save upserts the row it already had rather than adding a second: {rows:?}"
    );
    let row = stored_row(&creds.servers);
    assert!(row.has_credential);
    let token_name = row.token_name.clone().expect("the minted token's name");
    assert_ne!(
        token_name, "token_2",
        "the row records the new token, not the one it replaced"
    );
    assert_eq!(
        creds.credentials.stored(CRED_ENDPOINT),
        Some(format!("mock-secret-{token_name}")),
        "…and the store holds the freshly minted secret, keyed by the same \
         endpoint, so the stale one is genuinely overwritten"
    );
    let names: Vec<String> = creds
        .tokens
        .snapshot()
        .into_iter()
        .map(|token| token.name)
        .collect();
    assert!(
        !names.contains(&"token_2".to_string()),
        "…and the replaced token is rotated out once the new one is stored: {names:?}"
    );
}

#[test]
fn tapping_a_credential_row_on_the_real_screen_unlocks_and_lands_on_sessions() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, || {
        Harness::mount_seeded(|| {
            let mut row = credential_row(true, None);
            row.last_used_ms = epoch_millis();
            expect_saved_servers()
                .save(row)
                .expect("the mock store never fails");
            mock_credentials()
                .expect("tests/support opted this process into the mock")
                .seed(CRED_ENDPOINT, CRED_TOKEN);
        })
    });
    let credentials = mock_credentials().expect("the mock service is published");
    let before = harness.nav.depth();
    harness.tap_node("the saved row", saved_row_at(CRED_ENDPOINT));
    pump_until_done("the recovered connect", || {
        expect_connection_controller().connected.get_untracked()
    });
    harness.settle();

    assert_eq!(
        credentials.prompts().len(),
        1,
        "the tap raised exactly one prompt"
    );
    assert!(harness.nav.depth() > before, "…and landed on /sessions");
}

fn mount_with_credential_row() -> Harness {
    Harness::mount_seeded(|| {
        let mut row = credential_row(true, Some("token_2"));
        row.last_used_ms = epoch_millis();
        expect_saved_servers()
            .save(row)
            .expect("the mock store never fails");
        mock_credentials()
            .expect("tests/support opted this process into the mock")
            .seed(CRED_ENDPOINT, CRED_TOKEN);
    })
}

fn cred_row_is_stored() -> bool {
    expect_saved_servers()
        .list()
        .expect("the mock store never fails")
        .iter()
        .any(|server| server.endpoint() == CRED_ENDPOINT)
}

#[test]
fn the_delete_affordance_confirms_first_and_never_fires_the_rows_own_tap() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, mount_with_credential_row);
    let credentials = mock_credentials().expect("the mock service is published");
    let before = harness.nav.depth();

    harness.tap_node("the row's delete affordance", |node| {
        node.role() == Role::Button && node.label() == Some(DELETE_CRED_LABEL)
    });

    assert_eq!(
        harness.nav.depth(),
        before + 1,
        "the confirmation is pushed as its own page, ahead of any deletion"
    );
    assert!(
        shows_text(&harness, REMOVE_TITLE),
        "…and it is the remove confirmation, not some other dialog: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        credentials.prompts().is_empty(),
        "a local delete raises no biometric prompt at any point"
    );
    assert!(
        !expect_connection_controller().connected.get_untracked(),
        "…and the row's own tap never fired: the affordance consumes only its \
         own press, so pressing it does not also unlock and connect"
    );

    harness.tap(SCRIM_POINT);
    harness.settle();

    assert_eq!(harness.nav.depth(), before, "the dialog closed");
    assert!(cred_row_is_stored(), "a cancelled delete keeps the row");
    assert_eq!(
        credentials.stored(CRED_ENDPOINT).as_deref(),
        Some(CRED_TOKEN),
        "…and its stored credential"
    );
}

#[test]
fn confirming_the_delete_clears_the_row_and_its_credential_from_this_device() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, mount_with_credential_row);
    let credentials = mock_credentials().expect("the mock service is published");
    let before = harness.nav.depth();

    harness.tap_node("the row's delete affordance", |node| {
        node.role() == Role::Button && node.label() == Some(DELETE_CRED_LABEL)
    });
    harness.tap_node("the confirmation's Remove action", |node| {
        node.role() == Role::Button && node.label() == Some(REMOVE_CONFIRM)
    });
    harness.pump_until("the local delete", |_harness| !cred_row_is_stored());

    assert_eq!(
        credentials.stored(CRED_ENDPOINT),
        None,
        "the credential goes with the row it was filed under"
    );
    assert!(
        harness.center(&saved_row_at(CRED_ENDPOINT)).is_none(),
        "…and the list refreshes in place rather than painting a row the store \
         no longer holds: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        !shows_text(&harness, DELETE_CRED_LABEL),
        "…affordance included"
    );
    assert_eq!(
        harness.nav.depth(),
        before,
        "a delete navigates nowhere: the dialog popped and nothing was pushed"
    );
    assert!(
        credentials.prompts().is_empty(),
        "nothing was gated: {:?}",
        credentials.prompts()
    );
    assert!(
        !expect_connection_controller().connected.get_untracked(),
        "…and nothing connected"
    );
}

#[test]
fn every_saved_row_carries_its_own_named_delete_affordance() {
    let _g = serial();
    let _ambient = setup();
    let harness = sized(TALL_TABLET, Harness::mount);

    // The seeded store's three rigs, each addressable by its own name — a bare
    // "Delete" repeated three times would leave a screen reader with no way to
    // tell which row it is about to remove.
    let deletes: Vec<String> = harness
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Button)
        .filter_map(|(_, node)| node.label().map(str::to_string))
        .filter(|label| label.starts_with("Delete "))
        .collect();
    assert_eq!(
        deletes,
        vec![
            "Delete Home rig".to_string(),
            "Delete zelli".to_string(),
            "Delete herdr staging".to_string(),
        ],
        "one per seeded row, in list order, each naming its own server"
    );
}

fn gated_row(trust_mode: TrustMode) -> SavedServer {
    let mut row = credential_row(true, None);
    row.trust_mode = trust_mode;
    row.last_used_ms = epoch_millis();
    if trust_mode == TrustMode::Pinned {
        row.fingerprint = Some(PAIRED_FINGERPRINT.to_string());
    }
    row
}

fn mount_with_gated_row(trust_mode: TrustMode) -> Harness {
    Harness::mount_seeded(|| {
        expect_saved_servers()
            .save(gated_row(trust_mode))
            .expect("the mock store never fails");
        mock_credentials()
            .expect("tests/support opted this process into the mock")
            .seed(CRED_ENDPOINT, CRED_TOKEN);
    })
}

#[test]
fn a_no_verification_saved_row_tap_unlocks_and_connects_with_no_confirm() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, || {
        mount_with_gated_row(TrustMode::NoVerification)
    });
    let credentials = mock_credentials().expect("the mock service is published");
    let before = harness.nav.depth();

    harness.tap_node("the no-verification saved row", saved_row_at(CRED_ENDPOINT));
    assert_eq!(
        harness.nav.depth(),
        before,
        "no confirm dialog is pushed: choosing trust-anyway when saving was the consent"
    );
    pump_until_done("the recovered connect", || {
        expect_connection_controller().connected.get_untracked()
    });
    harness.settle();

    assert_eq!(
        credentials.prompts().len(),
        1,
        "exactly one biometric prompt, the same as any other saved row"
    );
    assert!(harness.nav.depth() > before, "…and landed on /sessions");
}

#[test]
fn a_verified_saved_rows_credential_flow_is_never_gated() {
    let _g = serial();
    let _ambient = setup();
    // Sequential, not interleaved (`tests/settings.rs`'s own pattern): each
    // harness re-provides the app-scoped connection controller, so only the
    // most recently mounted one is live.
    for trust_mode in [TrustMode::System, TrustMode::Pinned] {
        let mut harness = sized(TALL_TABLET, || mount_with_gated_row(trust_mode));
        let credentials = mock_credentials().expect("the mock service is published");
        let before = harness.nav.depth();

        harness.tap_node("the saved row", saved_row_at(CRED_ENDPOINT));
        pump_until_done("the recovered connect", || {
            expect_connection_controller().connected.get_untracked()
        });
        harness.settle();

        assert_eq!(
            credentials.prompts().len(),
            1,
            "{trust_mode:?}: exactly one prompt — no confirm dialog interposed"
        );
        assert_eq!(
            harness.nav.depth(),
            before + 1,
            "{trust_mode:?}: the tap went straight to /sessions, no dialog page"
        );
    }
}

const OFFER_TITLE: &str = "Save this server?";
const OFFER_SAVE: &str = "Save";
const OFFER_NOT_NOW: &str = "Not now";
const REPLACE_TITLE: &str = "Replace saved credential?";
const REPLACE_BODY: &str =
    "Replace the saved credential for Cred rig with a fresh one for this device?";

const GATE_FAILED_TOAST: &str = "Biometric authentication failed. Please log in manually.";

/// Type `url` into the real screen and press the CTA, with the toast queue
/// cleared first so only what the connect itself raises is left.
fn connect_through_the_cta(harness: &mut Harness, url: &str) {
    type_url(harness, url);
    app_toasts().clear();
    harness.tap_node("the connect CTA", |node| {
        node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
    });
}

fn shows_text(harness: &Harness, text: &str) -> bool {
    harness
        .root
        .semantics()
        .nodes
        .iter()
        .any(|(_, node)| node.label() == Some(text) || node.value() == Some(text))
}

fn offer_dialog_up(harness: &Harness) -> bool {
    shows_text(harness, OFFER_TITLE) || shows_text(harness, REPLACE_TITLE)
}

fn saved_row(endpoint: &str) -> SavedServer {
    expect_saved_servers()
        .list()
        .expect("the mock store never fails")
        .into_iter()
        .find(|server| server.endpoint() == endpoint)
        .unwrap_or_else(|| panic!("no saved row for {endpoint}"))
}

#[test]
fn a_first_connect_asks_on_connect_and_lands_only_once_the_save_has_settled() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();
    let credentials = mock_credentials().expect("tests/support opted this process into the mock");

    connect_through_the_cta(&mut harness, UNKNOWN_URL);

    let connection = expect_connection_controller();
    assert!(
        connection.connected.get_untracked(),
        "the connection itself opened"
    );
    assert!(
        offer_dialog_up(&harness),
        "the offer is asked here, on Connect — not on the screen the redirect \
         would have landed on: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        credentials.prompts().is_empty(),
        "…and nothing is gated until it is answered"
    );

    harness.tap_node("the offer's Save action", |node| {
        node.role() == Role::Button && node.label() == Some(OFFER_SAVE)
    });

    assert_eq!(
        harness.nav.depth(),
        1,
        "the dialog closed and *nothing* was pushed: the redirect is waiting on \
         the save the tap just started"
    );
    harness.pump_until("the credential save", |harness| harness.nav.depth() > 1);

    assert_eq!(
        credentials.prompts().len(),
        1,
        "exactly one biometric prompt, raised on Connect: {:?}",
        credentials.prompts()
    );
    assert_eq!(
        harness.nav.depth(),
        2,
        "…and only a settled save pushed /sessions"
    );
    assert!(
        saved_row(UNKNOWN_URL).has_credential,
        "the row records the credential the save stored"
    );
    assert!(
        credentials.stored(UNKNOWN_URL).is_some(),
        "…and the secure store holds it"
    );
    assert_eq!(
        connection.credential_offer.get_untracked(),
        None,
        "the offer is consumed"
    );
}

#[test]
fn the_form_stays_away_between_accepting_the_offer_and_the_save_settling() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();

    connect_through_the_cta(&mut harness, UNKNOWN_URL);
    assert!(offer_dialog_up(&harness));

    harness.tap_node("the offer's Save action", |node| {
        node.role() == Role::Button && node.label() == Some(OFFER_SAVE)
    });
    assert_eq!(
        harness.nav.depth(),
        1,
        "the dialog closed and the redirect is still held on the save"
    );

    assert_eq!(
        count(&harness, connect_cta),
        0,
        "no CTA to tap again while the offer's save is still running: {:?}",
        node_labels(&harness.root)
    );
    assert!(shows_text(&harness, "Connecting to fresh.example"));

    harness.pump_until("the credential save", |harness| harness.nav.depth() > 1);
}

#[test]
fn declining_the_offer_lands_at_once_and_saves_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();
    let credentials = mock_credentials().expect("tests/support opted this process into the mock");

    connect_through_the_cta(&mut harness, UNKNOWN_URL);
    assert!(offer_dialog_up(&harness));

    harness.tap_node("the offer's Not now action", |node| {
        node.role() == Role::Button && node.label() == Some(OFFER_NOT_NOW)
    });

    assert!(!offer_dialog_up(&harness), "the dialog closed");
    assert_eq!(
        harness.nav.depth(),
        2,
        "a decline has nothing to wait for: the held redirect goes through on \
         the spot"
    );
    assert!(
        credentials.prompts().is_empty(),
        "declining never reaches the gate: {:?}",
        credentials.prompts()
    );
    assert_eq!(credentials.stored(UNKNOWN_URL), None, "…and stores nothing");
    assert!(
        !saved_row(UNKNOWN_URL).has_credential,
        "…so the row the login upsert wrote still claims no credential"
    );
    assert_eq!(
        expect_connection_controller()
            .credential_offer
            .get_untracked(),
        None,
        "the offer is consumed either way"
    );
}

#[test]
fn dismissing_the_offer_unanswered_lands_too() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();
    let credentials = mock_credentials().expect("tests/support opted this process into the mock");

    connect_through_the_cta(&mut harness, UNKNOWN_URL);
    assert!(offer_dialog_up(&harness));

    harness.tap(SCRIM_POINT);
    harness.settle();

    assert!(!offer_dialog_up(&harness), "the dialog closed");
    assert_eq!(
        harness.nav.depth(),
        2,
        "…and the redirect it was holding went through"
    );
    assert!(credentials.prompts().is_empty(), "nothing was gated");
    assert!(
        !saved_row(UNKNOWN_URL).has_credential,
        "…and nothing was saved"
    );
    assert_eq!(
        expect_connection_controller()
            .credential_offer
            .get_untracked(),
        None,
        "the offer is consumed"
    );
}

#[test]
fn a_denied_gate_says_why_and_still_lands_on_sessions() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();
    let credentials = mock_credentials().expect("tests/support opted this process into the mock");
    credentials.set_gate(CredentialStatus::Failed);

    connect_through_the_cta(&mut harness, UNKNOWN_URL);
    harness.tap_node("the offer's Save action", |node| {
        node.role() == Role::Button && node.label() == Some(OFFER_SAVE)
    });
    harness.pump_until("the denied save", |harness| harness.nav.depth() > 1);

    assert_eq!(
        credentials.prompts().len(),
        1,
        "the gate was asked exactly once"
    );
    assert!(
        app_toasts()
            .pending_untracked()
            .iter()
            .any(|message| message == GATE_FAILED_TOAST),
        "a refused gate says so: {:?}",
        app_toasts().pending_untracked()
    );
    assert!(
        !saved_row(UNKNOWN_URL).has_credential,
        "nothing was stored, so the row claims no credential"
    );
    assert_eq!(
        harness.nav.depth(),
        2,
        "…and the user is still taken to the session they just opened — a \
         declined credential is not a reason to strand them on Connect"
    );
}

#[test]
fn a_repeat_connect_to_a_known_server_still_asks() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount();
    let credentials = mock_credentials().expect("tests/support opted this process into the mock");

    connect_through_the_cta(&mut harness, VALID_URL);

    assert!(
        offer_dialog_up(&harness),
        "an already-saved row is no longer a reason to withhold the offer: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        shows_text(&harness, OFFER_TITLE),
        "…and with nothing stored for it yet, the question is still a plain \
         first-time save: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        credentials.prompts().is_empty(),
        "nothing is gated until the question is answered"
    );

    harness.tap_node("the offer's Not now action", |node| {
        node.role() == Role::Button && node.label() == Some(OFFER_NOT_NOW)
    });
    assert_eq!(
        harness.nav.depth(),
        2,
        "…and declining lands on /sessions exactly as the connect always did"
    );
}

#[test]
fn a_manual_connect_at_a_server_with_a_stored_credential_asks_to_replace_it() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = Harness::mount_seeded(|| {
        let mut row = credential_row(true, Some("token_2"));
        row.last_used_ms = epoch_millis();
        expect_saved_servers()
            .save(row)
            .expect("the mock store never fails");
        mock_credentials()
            .expect("tests/support opted this process into the mock")
            .seed(CRED_ENDPOINT, CRED_TOKEN);
    });

    connect_through_the_cta(&mut harness, CRED_ENDPOINT);

    assert!(
        shows_text(&harness, REPLACE_TITLE),
        "the dialog reads as an update, not as a first-time save: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        shows_text(&harness, REPLACE_BODY),
        "…and its body names the server whose credential is being replaced: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        !shows_text(&harness, OFFER_TITLE),
        "…rather than both wordings at once"
    );
}

/// The gate cases' own two endpoints. Neither is a seeded row — every case
/// below replaces the seeded store outright ([`only_saved`]), since three rows
/// block a free install's every connect on their own.
const LIMIT_A: &str = "limit-a.example:50051";
const LIMIT_B: &str = "limit-b.example:50051";
const LIMIT_A_LABEL: &str = "Limit rig";
const LIMIT_B_LABEL: &str = "Other rig";

const UPGRADE_TITLE: &str = "Muxr Pro";
const UPGRADE_ACTION: &str = "Upgrade \u{b7} $4.99";
const FORGET_LIMIT_A: &str = "Forget Limit rig and connect";
const FORGET_LIMIT_B: &str = "Forget Other rig and connect";
const PAYWALL_NOT_NOW: &str = "Not now";

fn limit_row(endpoint: &str, label: &str, has_credential: bool) -> SavedServer {
    let (host, port) = endpoint.rsplit_once(':').expect("host:port");
    SavedServer {
        host: host.to_string(),
        port: port.parse().expect("a port"),
        trust_mode: TrustMode::System,
        label: label.to_string(),
        last_used_ms: epoch_millis(),
        read_only: false,
        has_credential,
        token_name: None,
        fingerprint: None,
    }
}

fn older_limit_row(endpoint: &str, label: &str, has_credential: bool) -> SavedServer {
    SavedServer {
        last_used_ms: epoch_millis() - 60 * 60 * 1000,
        ..limit_row(endpoint, label, has_credential)
    }
}

fn only_saved(rows: Vec<SavedServer>) {
    let store = expect_saved_servers();
    for existing in store.list().expect("the mock store never fails") {
        store
            .remove(&existing.endpoint())
            .expect("the mock store never fails");
    }
    for row in rows {
        store.save(row).expect("the mock store never fails");
    }
}

fn mount_limited(tier: Tier, rows: Vec<SavedServer>) -> Harness {
    Harness::mount_tiered(tier, move || only_saved(rows))
}

fn mount_at_the_limit() -> Harness {
    Harness::mount_tiered(Tier::Free, || {
        only_saved(vec![limit_row(LIMIT_A, LIMIT_A_LABEL, true)]);
        mock_credentials()
            .expect("tests/support opted this process into the mock")
            .seed(LIMIT_A, CRED_TOKEN);
    })
}

fn mount_over_the_limit() -> Harness {
    Harness::mount_tiered(Tier::Free, || {
        only_saved(vec![
            older_limit_row(LIMIT_A, LIMIT_A_LABEL, true),
            limit_row(LIMIT_B, LIMIT_B_LABEL, true),
        ]);
        let credentials =
            mock_credentials().expect("tests/support opted this process into the mock");
        credentials.seed(LIMIT_A, CRED_TOKEN);
        credentials.seed(LIMIT_B, CRED_TOKEN);
    })
}

fn app_saved_endpoints() -> Vec<String> {
    expect_saved_servers()
        .list()
        .expect("the mock store never fails")
        .iter()
        .map(SavedServer::endpoint)
        .collect()
}

fn app_saved_endpoints_sorted() -> Vec<String> {
    let mut endpoints = app_saved_endpoints();
    endpoints.sort();
    endpoints
}

fn recording_gate(seen: &Rc<RefCell<Vec<ServerLimitBlock>>>) -> GatePrompt {
    let seen = Rc::clone(seen);
    Rc::new(move |block: ServerLimitBlock| seen.borrow_mut().push(block))
}

fn blocked_endpoints(seen: &Rc<RefCell<Vec<ServerLimitBlock>>>) -> Vec<Vec<String>> {
    seen.borrow()
        .iter()
        .map(|block| block.to_forget.iter().map(SavedServer::endpoint).collect())
        .collect()
}

fn decline_the_offer(harness: &mut Harness) {
    assert!(
        offer_dialog_up(harness),
        "the dial went through and asked: {:?}",
        node_labels(&harness.root)
    );
    harness.tap_node("the offer's Not now action", |node| {
        node.role() == Role::Button && node.label() == Some(OFFER_NOT_NOW)
    });
}

#[test]
fn a_free_installs_second_server_raises_the_paywall_instead_of_dialing() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_at_the_limit();
    let before = harness.nav.depth();

    connect_through_the_cta(&mut harness, LIMIT_B);
    harness.flush();

    assert!(
        !expect_connection_controller().connected.get_untracked(),
        "the verdict runs ahead of the dial, so nothing was connected"
    );
    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "the paywall is the whole answer: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        shows_text(&harness, FORGET_LIMIT_A),
        "…naming the one row standing in the way"
    );
    assert_eq!(
        harness.nav.depth(),
        before + 1,
        "the sheet is the only page pushed — nothing landed on /sessions"
    );
    assert_eq!(
        app_saved_endpoints(),
        vec![LIMIT_A.to_string()],
        "and nothing was remembered: the only place a new row is written is a \
         successful login"
    );
    assert!(
        app_toasts().pending_untracked().is_empty(),
        "a refusal is the sheet, never a toast"
    );
}

#[test]
fn forgetting_the_row_in_the_way_dials_and_leaves_only_the_new_server_saved() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_at_the_limit();
    let credentials = mock_credentials().expect("tests/support opted this process into the mock");

    connect_through_the_cta(&mut harness, LIMIT_B);
    harness.flush();
    harness.tap_node("the paywall's forget-and-connect action", |node| {
        node.role() == Role::Button && node.label() == Some(FORGET_LIMIT_A)
    });
    harness.flush();
    decline_the_offer(&mut harness);

    assert!(
        expect_connection_controller().connected.get_untracked(),
        "the same connect the sheet refused went through behind it"
    );
    assert_eq!(harness.nav.depth(), 2, "…and landed on /sessions");
    assert_eq!(
        app_saved_endpoints(),
        vec![LIMIT_B.to_string()],
        "the forgotten row is gone and the dialed one took its place"
    );
    assert_eq!(
        credentials.stored(LIMIT_A),
        None,
        "…secret and all (this device only, as every forget is)"
    );
}

#[test]
fn a_free_install_may_still_reconnect_to_the_one_server_it_remembers() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_at_the_limit();

    connect_through_the_cta(&mut harness, LIMIT_A);
    harness.flush();

    assert!(
        !shows_text(&harness, UPGRADE_TITLE),
        "the row being dialed is the row a free install is allowed to keep"
    );
    decline_the_offer(&mut harness);
    assert!(expect_connection_controller().connected.get_untracked());
    assert_eq!(app_saved_endpoints(), vec![LIMIT_A.to_string()]);
}

#[test]
fn an_entitled_install_connects_to_a_second_server_and_keeps_both() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_limited(Tier::Pro, vec![limit_row(LIMIT_A, LIMIT_A_LABEL, false)]);

    connect_through_the_cta(&mut harness, LIMIT_B);
    harness.flush();

    assert!(
        !shows_text(&harness, UPGRADE_TITLE),
        "Pro lifts the rule rather than raising the bar"
    );
    decline_the_offer(&mut harness);
    assert!(expect_connection_controller().connected.get_untracked());
    assert_eq!(
        app_saved_endpoints_sorted(),
        vec![LIMIT_A.to_string(), LIMIT_B.to_string()]
    );
}

#[test]
fn buying_pro_from_the_paywall_closes_it_and_lets_the_blocked_connect_through() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_at_the_limit();

    connect_through_the_cta(&mut harness, LIMIT_B);
    harness.flush();
    harness.tap_node("the paywall's Upgrade action", |node| {
        node.role() == Role::Button && node.label() == Some(UPGRADE_ACTION)
    });
    harness.flush();
    decline_the_offer(&mut harness);

    assert!(
        !shows_text(&harness, UPGRADE_TITLE),
        "the sheet closed behind the purchase"
    );
    assert_eq!(
        expect_pro_controller().entitlement.get_untracked(),
        Entitlement::Pro
    );
    assert!(expect_connection_controller().connected.get_untracked());
    assert_eq!(
        app_saved_endpoints_sorted(),
        vec![LIMIT_A.to_string(), LIMIT_B.to_string()],
        "nothing was forgotten — the limit was lifted, not met"
    );
}

#[test]
fn not_now_leaves_the_paywall_closed_the_form_typed_and_nothing_dialed() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_at_the_limit();
    let before = harness.nav.depth();

    connect_through_the_cta(&mut harness, LIMIT_B);
    harness.flush();
    harness.tap_node("the paywall's Not now action", |node| {
        node.role() == Role::Button && node.label() == Some(PAYWALL_NOT_NOW)
    });
    harness.flush();

    assert!(!shows_text(&harness, UPGRADE_TITLE), "the sheet is gone");
    assert_eq!(
        harness.nav.depth(),
        before,
        "…and it was the only page there was"
    );
    assert!(!expect_connection_controller().connected.get_untracked());
    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(LIMIT_B),
        "the form is exactly as it was typed, one tap from trying again"
    );
    assert_eq!(app_saved_endpoints(), vec![LIMIT_A.to_string()]);
}

#[test]
fn a_two_row_free_install_is_told_which_row_to_forget_before_any_unlock() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, mount_over_the_limit);
    let credentials = mock_credentials().expect("the mock service is published");

    harness.tap_node("the saved row carrying a credential", saved_row_at(LIMIT_A));
    harness.flush();

    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "a saved row's own tap is gated too: {:?}",
        node_labels(&harness.root)
    );
    assert!(
        shows_text(&harness, FORGET_LIMIT_B),
        "the row being connected to is never one of the rows to forget"
    );
    assert!(
        credentials.prompts().is_empty(),
        "the verdict runs ahead of the unlock, so no biometric prompt fired"
    );
    assert!(!expect_connection_controller().connected.get_untracked());
}

#[test]
fn a_saved_row_tapped_mid_dial_raises_no_paywall_and_forgets_nothing() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, mount_over_the_limit);
    let credentials = mock_credentials().expect("the mock service is published");
    let before = harness.nav.depth();
    expect_connection_controller().connecting.set(true);

    harness.tap_node("the older saved row", saved_row_at(LIMIT_A));
    harness.flush();

    assert!(
        !shows_text(&harness, UPGRADE_TITLE),
        "a tap the busy guard refuses never reaches the verdict: {:?}",
        node_labels(&harness.root)
    );
    assert_eq!(
        harness.nav.depth(),
        before,
        "…so nothing was pushed over the screen at all"
    );
    assert_eq!(
        app_saved_endpoints_sorted(),
        vec![LIMIT_A.to_string(), LIMIT_B.to_string()],
        "and both rows are still remembered"
    );
    for endpoint in [LIMIT_A, LIMIT_B] {
        assert_eq!(
            credentials.stored(endpoint).as_deref(),
            Some(CRED_TOKEN),
            "…secrets and all"
        );
    }
    assert!(
        credentials.prompts().is_empty(),
        "no unlock was started either"
    );
}

#[test]
fn forgetting_from_a_saved_rows_paywall_dials_that_row_after_the_index_shift() {
    // The retry holds the *row* it was blocked on, not its index: forgetting
    // the row ahead of it moves it from second to first, and a retry that had
    // kept the index would unlock the wrong row or none at all.
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, mount_over_the_limit);
    let credentials = mock_credentials().expect("the mock service is published");

    harness.tap_node("the older saved row", saved_row_at(LIMIT_A));
    harness.flush();
    assert!(
        shows_text(&harness, FORGET_LIMIT_B),
        "the paywall names the row ahead of the one being connected to: {:?}",
        node_labels(&harness.root)
    );

    harness.tap_node("the paywall's forget-and-connect action", |node| {
        node.role() == Role::Button && node.label() == Some(FORGET_LIMIT_B)
    });
    harness.flush();
    harness.pump_until("the retried row's own connect", |_| {
        expect_connection_controller().connected.get_untracked()
    });

    assert_eq!(
        app_saved_endpoints(),
        vec![LIMIT_A.to_string()],
        "the forgotten row is gone and the tapped one is what dialed"
    );
    assert_eq!(credentials.stored(LIMIT_B), None, "…secret and all");
    assert_eq!(
        credentials.stored(LIMIT_A).as_deref(),
        Some(CRED_TOKEN),
        "while the row that was retried kept its own"
    );
    assert_eq!(
        credentials.prompts().len(),
        1,
        "exactly one unlock ran — the retry's, on the row the tap named"
    );
    assert_eq!(
        harness.nav.depth(),
        2,
        "…and it landed on /sessions (a recovered credential offers no save)"
    );
}

#[test]
fn a_blocked_pairing_dials_nothing_and_connects_once_the_row_is_forgotten() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![limit_row(LIMIT_A, LIMIT_A_LABEL, false)]);
    let blocks: Rc<RefCell<Vec<ServerLimitBlock>>> = Rc::new(RefCell::new(Vec::new()));
    let gate = recording_gate(&blocks);
    creds
        .controller
        .apply_scanned_payload(scanned_payload(false));

    creds
        .controller
        .connect_from_pairing(&app_nav(), Rc::clone(&gate));

    assert!(
        !creds.connection.connected.get_untracked(),
        "a scan that lands on the limit dials nothing"
    );
    assert_eq!(blocked_endpoints(&blocks), vec![vec![LIMIT_A.to_string()]]);
    assert!(
        matches!(blocks.borrow()[0].retry, ConnectRetry::Pairing),
        "…and the retry re-runs the pairing, not the form"
    );
    assert!(
        creds.controller.pending_pairing.get_untracked().is_some(),
        "the payload that retry dials is still stashed"
    );

    let to_forget = blocks.borrow()[0].to_forget.clone();
    let retry_controller = Arc::clone(&creds.controller);
    creds.controller.forget_saved_servers_then(
        to_forget,
        Box::new(move || retry_controller.connect_from_pairing(&app_nav(), gate)),
    );
    pump_until_done("the forget-and-connect retry", || {
        creds.connection.connected.get_untracked()
    });

    assert_eq!(
        blocks.borrow().len(),
        1,
        "the retry was let through rather than refused again"
    );
    assert_eq!(
        fixture_rows(&creds.servers)
            .iter()
            .map(SavedServer::endpoint)
            .collect::<Vec<String>>(),
        vec![PAIRED_ENDPOINT.to_string()],
        "the forgotten row is gone and the scanned one took its place"
    );
}

#[test]
fn a_blocked_connect_leaves_nothing_in_flight_and_the_unlocked_retry_dials_once() {
    let _g = serial();
    let _ambient = setup();
    let creds = credential_fixture(vec![limit_row(LIMIT_A, LIMIT_A_LABEL, false)]);
    let blocks: Rc<RefCell<Vec<ServerLimitBlock>>> = Rc::new(RefCell::new(Vec::new()));
    let gate = recording_gate(&blocks);
    let offered: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let offer_prompt: OfferPrompt = {
        let record = Rc::clone(&offered);
        Rc::new(move |offer: CredentialOffer| record.borrow_mut().push(offer.label))
    };
    creds.controller.set_url(LIMIT_B.to_string());

    creds
        .controller
        .connect(&app_nav(), Rc::clone(&offer_prompt), Rc::clone(&gate));

    assert_eq!(blocks.borrow().len(), 1, "the connect was refused");
    assert!(!creds.connection.connected.get_untracked());
    assert!(
        offered.borrow().is_empty(),
        "nothing dialed, so nothing was offered to save"
    );
    assert!(
        !creds.controller.busy(),
        "a blocked connect leaves no dial, unlock or unanswered offer behind — \
         the paywall's own retry would otherwise be swallowed by the busy guard"
    );

    creds.pro.entitlement.set(Entitlement::Pro);
    creds.controller.connect(&app_nav(), offer_prompt, gate);

    assert_eq!(
        blocks.borrow().len(),
        1,
        "…and the unlocked retry is not refused a second time"
    );
    assert!(creds.connection.connected.get_untracked());
    assert_eq!(offered.borrow().len(), 1, "the retry dialed exactly once");
}

/// The QR affordance's own gate: a free install already remembering a server
/// takes the free-tier verdict at the tap, before the scanner ever mounts.
#[test]
fn a_free_installs_qr_tap_raises_the_paywall_when_a_server_is_already_saved() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_limited(Tier::Free, vec![limit_row(LIMIT_A, LIMIT_A_LABEL, false)]);
    let before = harness.nav.depth();

    harness.tap_node("the QR affordance", |node| {
        node.role() == Role::Button && node.label() == Some(PHONE_QR_LABEL)
    });
    harness.flush();

    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "the paywall is the whole answer: {:?}",
        node_labels(&harness.root)
    );
    assert_eq!(
        harness.nav.depth(),
        before + 1,
        "the sheet is the only page pushed"
    );
    assert!(
        !shows_text(&harness, NO_CAMERA),
        "the scanner never mounted behind the paywall"
    );
    assert!(
        !shows_text(&harness, FORGET_LIMIT_A),
        "there is no dial to retry, so no forget-and-connect action is offered"
    );

    harness.tap_node("the paywall's Not now action", |node| {
        node.role() == Role::Button && node.label() == Some(PAYWALL_NOT_NOW)
    });
    harness.flush();

    assert_eq!(
        harness.nav.depth(),
        before,
        "…and it was the only page there was"
    );
}

#[test]
fn a_free_install_remembering_nothing_scans_straight_away() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_limited(Tier::Free, vec![]);

    harness.tap_node("the QR affordance", |node| {
        node.role() == Role::Button && node.label() == Some(PHONE_QR_LABEL)
    });

    assert_eq!(
        harness.nav.depth(),
        2,
        "the sheet is pushed as its own page"
    );
    assert!(
        shows_text(&harness, NO_CAMERA),
        "nothing stood in the way, so the scanner mounted off-device: {:?}",
        node_labels(&harness.root)
    );
    assert!(!shows_text(&harness, UPGRADE_TITLE));
}

#[test]
fn unlocking_from_the_qr_paywall_lands_in_the_scanner() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = mount_limited(Tier::Free, vec![limit_row(LIMIT_A, LIMIT_A_LABEL, false)]);

    harness.tap_node("the QR affordance", |node| {
        node.role() == Role::Button && node.label() == Some(PHONE_QR_LABEL)
    });
    harness.flush();
    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "the paywall is up before the unlock: {:?}",
        node_labels(&harness.root)
    );

    mock_entitlement()
        .expect("tests/support opted this process into the scriptable store")
        .set_entitlement(Entitlement::Pro);
    harness.tap_node("the paywall's Restore action", |node| {
        node.role() == Role::Button && node.label() == Some(RESTORE_LABEL)
    });
    harness.pump_until("the scanner to land after the unlock", |harness| {
        shows_text(harness, NO_CAMERA)
    });

    assert_eq!(
        harness.nav.depth(),
        2,
        "the unlock's own scan is the only push"
    );
    assert!(!shows_text(&harness, UPGRADE_TITLE), "the paywall is gone");
}

/// `docs/tablet.html`'s landscape frame: Tablet, full band.
const FULL_TABLET: Size = Size::new(1024.0, 720.0);
const COLLAPSED_TABLET: Size = Size::new(720.0, 720.0);
const PHONE: Size = Size::new(390.0, 844.0);
/// The collapsed band, tall enough that the saved list folded under the form is on screen.
const TALL_TABLET: Size = Size::new(720.0, 1400.0);

/// The tablet saved row for `endpoint`, by its meta line.
/// The phone row prints its endpoint in the meta line; the tablet row is named for its server.
fn saved_row_at(endpoint: &str) -> impl Fn(&Node) -> bool {
    let meta = format!("{endpoint} · ");
    let label = expect_saved_servers()
        .list()
        .expect("the mock store never fails")
        .into_iter()
        .find(|server| server.endpoint() == endpoint)
        .map(|server| server.label);
    move |node| {
        node.value().is_some_and(|value| value.starts_with(&meta))
            || (matches!(node.role(), Role::Button | Role::ListItem)
                && label.is_some()
                && node.label() == label.as_deref())
    }
}
const SAVED_HEADER: &str = "SAVED SERVERS";
const PINNED_LABEL: &str = "herdr staging";

fn qr_action(node: &Node) -> bool {
    node.role() == Role::Button && matches!(node.label(), Some(QR_LABEL) | Some(PHONE_QR_LABEL))
}

fn connect_cta(node: &Node) -> bool {
    node.role() == Role::Button && node.label() == Some(CONNECT_LABEL)
}

fn saved_header(node: &Node) -> bool {
    node.value() == Some(SAVED_HEADER)
}

fn count(harness: &Harness, pred: impl Fn(&Node) -> bool) -> usize {
    harness
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| pred(node))
        .count()
}

/// The QR button leads the form: full width, above the address field and the CTA.
fn assert_qr_above_the_fields(harness: &Harness) {
    assert_eq!(count(harness, qr_action), 1, "one QR action, no FAB");
    let qr = harness.bounds("the QR button", qr_action);
    let url = harness.bounds("the address field", |node| node.role() == Role::TextInput);
    let cta = harness.bounds("the connect CTA", connect_cta);
    assert!(
        (qr.x0 - cta.x0).abs() < EPSILON && (qr.x1 - cta.x1).abs() < EPSILON,
        "the QR button is as wide as the CTA: {qr:?} vs {cta:?}"
    );
    assert!(
        qr.y1 <= url.y0 && url.y1 <= cta.y0,
        "{qr:?} / {url:?} / {cta:?}"
    );
    assert!(qr.height() >= MIN_TAP_TARGET, "{qr:?}");
}

#[test]
fn a_credential_less_row_past_the_free_tier_is_tagged_refills_on_tap_and_gates_at_connect() {
    let _g = serial();
    let _ambient = setup();
    let rows = vec![
        limit_row(LIMIT_A, LIMIT_A_LABEL, false),
        older_limit_row(LIMIT_B, LIMIT_B_LABEL, false),
    ];
    let mut harness = sized(FULL_TABLET, || mount_limited(Tier::Free, rows));
    assert_eq!(pro_tags(&harness), 2, "both rows are past the free tier");

    harness.tap_node("the credential-less row", saved_row_at(LIMIT_A));
    harness.flush();
    assert!(
        !shows_text(&harness, UPGRADE_TITLE),
        "the tap only refills: there is no credential to dial with"
    );
    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(LIMIT_A),
        "the form took the row's endpoint"
    );

    harness.tap_node("the connect CTA", connect_cta);
    harness.flush();
    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "the paywall fires at Connect: {:?}",
        node_labels(&harness.root)
    );
}

#[test]
fn a_collapsed_tablet_raises_the_getting_started_dialog_from_the_info_mark() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(COLLAPSED_TABLET, Harness::mount);
    let before = harness.nav.depth();

    harness.tap_node("the getting-started affordance", info_button);
    assert_eq!(harness.nav.depth(), before + 1, "the dialog is pushed");
    assert!(shows_text(&harness, GETTING_STARTED_TITLE));
    assert!(harness.shows_value(GETTING_STARTED_BODY));
}

#[test]
fn a_phone_keeps_the_footer_affordances_and_no_saved_list() {
    let _g = serial();
    let _ambient = setup();
    let harness = sized(PHONE, Harness::mount);

    assert!(!harness.shows_value(GETTING_STARTED_BODY));
    assert_eq!(
        count(&harness, link_button),
        1,
        "getting started is offered"
    );
    assert_eq!(count(&harness, gear_button), 1, "and app settings");
    assert_eq!(
        count(&harness, saved_header),
        0,
        "no saved list in the form"
    );
    assert_qr_above_the_fields(&harness);
}

fn pro_tags(harness: &Harness) -> usize {
    count(harness, |node| {
        matches!(node.role(), Role::Status | Role::Label) && node.label() == Some(PRO_TAG)
    })
}

#[test]
fn a_free_install_with_two_rows_tags_both_on_both_classes() {
    let _g = serial();
    let _ambient = setup();
    let rows = || {
        vec![
            limit_row(LIMIT_A, LIMIT_A_LABEL, false),
            older_limit_row(LIMIT_B, LIMIT_B_LABEL, false),
        ]
    };
    for size in [TALL_TABLET, FULL_TABLET] {
        let harness = sized(size, || mount_limited(Tier::Free, rows()));
        assert_eq!(pro_tags(&harness), 2, "free at {size:?}");
    }
}

#[test]
fn a_free_install_with_one_row_tags_none_on_both_classes() {
    let _g = serial();
    let _ambient = setup();
    for size in [PHONE, FULL_TABLET] {
        let harness = sized(size, || {
            mount_limited(Tier::Free, vec![limit_row(LIMIT_A, LIMIT_A_LABEL, false)])
        });
        assert_eq!(pro_tags(&harness), 0, "free at {size:?}");
    }
}

#[test]
fn a_pro_install_tags_no_row() {
    let _g = serial();
    let _ambient = setup();
    let rows = vec![
        limit_row(LIMIT_A, LIMIT_A_LABEL, false),
        older_limit_row(LIMIT_B, LIMIT_B_LABEL, false),
    ];
    let harness = sized(FULL_TABLET, || mount_limited(Tier::Pro, rows));
    assert_eq!(pro_tags(&harness), 0);
}

#[test]
fn an_empty_tablet_list_says_so_under_its_header() {
    let _g = serial();
    let _ambient = setup();
    let harness = sized(FULL_TABLET, || mount_limited(Tier::Pro, vec![]));

    assert_eq!(count(&harness, saved_header), 1);
    assert!(
        harness.shows_value(NO_SAVED_SERVERS),
        "{:?}",
        node_labels(&harness.root)
    );
}

#[test]
fn a_tablet_saved_row_leads_with_its_label_and_refills_the_form_like_the_phone_row() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(FULL_TABLET, Harness::mount);

    assert!(
        harness.shows_value(PINNED_LABEL),
        "the row leads with its label"
    );
    assert!(
        harness.shows_value("pinned TLS"),
        "the row names its posture: {:?}",
        node_labels(&harness.root)
    );

    harness.tap_node("the pinned row", saved_row_at(PINNED_ENDPOINT));
    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(PINNED_ENDPOINT),
        "the row filled the server-URL field"
    );
    assert!(
        harness.trust_selected(PINNED_TRUST),
        "…and its pinned posture"
    );
}

#[test]
fn a_tablet_rows_delete_target_raises_the_same_remove_confirmation() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(FULL_TABLET, mount_with_credential_row);
    let before = harness.nav.depth();

    let target = harness.bounds("the row's delete target", |node| {
        node.role() == Role::Button && node.label() == Some(DELETE_CRED_LABEL)
    });
    assert!(
        target.width() >= MIN_TAP_TARGET && target.height() >= MIN_TAP_TARGET,
        "{target:?}"
    );
    harness.tap_node("the row's delete target", |node| {
        node.role() == Role::Button && node.label() == Some(DELETE_CRED_LABEL)
    });
    assert_eq!(harness.nav.depth(), before + 1);
    assert!(shows_text(&harness, REMOVE_TITLE));
    assert!(
        !expect_connection_controller().connected.get_untracked(),
        "the row's own tap never fired"
    );
}

#[test]
fn a_tablet_credential_row_unlocks_and_lands_on_sessions() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(FULL_TABLET, mount_with_credential_row);
    let credentials = mock_credentials().expect("the mock service is published");
    let before = harness.nav.depth();

    harness.tap_node("the credential row", |node| {
        node.role() == Role::Label && node.value() == Some("Cred rig")
    });
    pump_until_done("the recovered connect", || {
        expect_connection_controller().connected.get_untracked()
    });
    harness.settle();

    assert_eq!(credentials.prompts().len(), 1, "exactly one prompt");
    assert!(harness.nav.depth() > before, "…and landed on /sessions");
}

#[test]
fn the_tablet_qr_button_opens_the_scanner_like_the_fab() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(COLLAPSED_TABLET, || mount_limited(Tier::Free, vec![]));

    harness.tap_node("the QR button", qr_action);

    assert_eq!(harness.nav.depth(), 2, "the sheet is pushed");
    assert!(
        shows_text(&harness, NO_CAMERA),
        "{:?}",
        node_labels(&harness.root)
    );
}

#[test]
fn the_tablet_qr_button_takes_the_fabs_free_tier_gate() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(FULL_TABLET, || {
        mount_limited(Tier::Free, vec![limit_row(LIMIT_A, LIMIT_A_LABEL, false)])
    });
    let before = harness.nav.depth();

    harness.tap_node("the QR button", qr_action);
    harness.flush();

    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "{:?}",
        node_labels(&harness.root)
    );
    assert_eq!(harness.nav.depth(), before + 1);
    assert!(
        !shows_text(&harness, NO_CAMERA),
        "the scanner never mounted"
    );
}

#[test]
fn the_live_screens_fields_stay_enabled() {
    let _g = serial();
    let _ambient = setup();
    let harness = Harness::mount();

    let disabled: Vec<bool> = harness
        .root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
        .map(|(_, node)| node.is_disabled())
        .collect();
    assert_eq!(
        disabled,
        vec![false, false],
        "the live screen's two fields both take input normally"
    );
}

#[test]
fn the_static_splash_mocks_fields_refuse_editing_on_tap() {
    let _g = serial();
    let _ambient = setup();

    let theme = frust_glyph::baseline();
    let mut logic = move |_state: &mut ()| connect_layout(connect_pieces::<()>(&theme));
    let mut root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
    let mut state = ();
    let mut tcx = TextContext::new();
    frame_sized(&mut root, &mut logic, &mut state, &mut tcx, SURFACE);

    let fields: Vec<(Role, bool, bool)> = root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
        .map(|(_, node)| (node.role(), node.is_disabled(), node.is_read_only()))
        .collect();
    assert_eq!(fields.len(), 2, "the splash mock still renders both fields");
    assert!(
        fields.iter().all(|(_, _, read_only)| *read_only),
        "the splash's static fields must present as read-only: {fields:?}"
    );
    assert!(
        fields.iter().all(|(_, disabled, _)| !*disabled),
        "…and NOT as disabled: `enabled(false)` is what dimmed the border and \
         placeholder, so the fields popped to full alpha the instant the live \
         screen took over: {fields:?}"
    );

    let centers: Vec<Point> = root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
        .filter_map(|(_, node)| node.bounds())
        .map(|b| Point::new((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0))
        .collect();
    assert_eq!(centers.len(), 2, "both fields carry bounds to tap");
    for point in centers {
        tap(&mut root, &mut state, point);
        frame_sized(&mut root, &mut logic, &mut state, &mut tcx, SURFACE);

        // A focused read-only field may publish a keyboard-suppressed IME
        // session (for copy); it must never ask for the keyboard itself.
        if let Some(ime) = root.ime_state() {
            assert!(
                ime.suppress_soft_keyboard,
                "a focused read-only splash field must never raise its \
                 keyboard: {ime:?}"
            );
        }

        // Either way, a stray keystroke must never land on a field with
        // nothing behind it.
        root.event(&mut state, &char_key("x"));
    }
    frame_sized(&mut root, &mut logic, &mut state, &mut tcx, SURFACE);

    let values: Vec<Option<String>> = root
        .semantics()
        .nodes
        .iter()
        .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
        .map(|(_, node)| node.value().map(str::to_string))
        .collect();
    assert!(
        values.iter().all(|value| value.as_deref() == Some("")),
        "a stray tap during the splash's staggering entrance must never let a \
         keystroke reach a field with nothing behind it: {values:?}"
    );
}

const NARROW: Size = Size::new(260.0, 400.0);

const SUBTITLE_SIZE: f32 = 11.0;

#[derive(Default)]
struct GlyphScene {
    glyphs: Vec<(f32, f64, f64)>,
}

impl PaintScene for GlyphScene {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, run: GlyphRun) {
        let offset = run.transform.translation();
        for glyph in &run.glyphs {
            self.glyphs.push((
                run.font_size,
                offset.x + f64::from(glyph.x),
                offset.y + f64::from(glyph.y),
            ));
        }
    }
}

fn subtitle_lines() -> (Vec<(f64, f64)>, Rect) {
    let theme = frust_glyph::baseline();
    let colors = Palette::from_theme(&theme);
    let mut logic = move |_state: &mut ()| heading::<()>(&theme, &colors);
    let mut root: RenderRoot<(), AnyView<()>> = RenderRoot::new();
    let mut state = ();
    let mut tcx = TextContext::new();
    root.rebuild(&mut logic, &mut state);
    root.layout_with_text(NARROW, &mut tcx as &mut dyn Any);
    let mut scene = GlyphScene::default();
    root.paint(&mut scene, FrameTime::ZERO);

    let mut by_line: BTreeMap<i64, (f64, f64)> = BTreeMap::new();
    for (size, x, y) in scene.glyphs {
        if (size - SUBTITLE_SIZE).abs() > f32::EPSILON {
            continue;
        }
        let line = by_line.entry(y.round() as i64).or_insert((x, x));
        line.0 = line.0.min(x);
        line.1 = line.1.max(x);
    }

    let box_ = root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.value() == Some(SUBTITLE))
        .and_then(|(_, node)| node.bounds())
        .expect("the subtitle contributes one Role::Label node carrying its run");
    (by_line.into_values().collect(), box_)
}

#[test]
fn the_subtitle_centers_every_line_it_wraps_onto() {
    let (lines, box_) = subtitle_lines();
    assert!(
        lines.len() >= 2,
        "the subtitle must actually wrap at {NARROW:?} for this to mean \
         anything, got {} line(s)",
        lines.len()
    );

    for (index, (first, last)) in lines.iter().enumerate() {
        let left = first - box_.x0;
        let right = box_.x1 - last;
        assert!(
            (left - right).abs() <= f64::from(SUBTITLE_SIZE),
            "line {index} sits {left:.1}px from the left edge and {right:.1}px \
             from the right — it is not centered"
        );
    }
}

const ADVANCE_EPSILON: f64 = 0.75;

fn advances(text: &str, style: &TextStyle) -> Vec<f64> {
    let mut cx = TextContext::new();
    let layout = cx.layout(text, style, None);
    let mut xs: Vec<f64> = layout
        .to_scene_runs(Point::ZERO)
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| f64::from(glyph.x)))
        .collect();
    xs.push(layout.size().width);
    xs.windows(2).map(|pair| pair[1] - pair[0]).collect()
}

fn advances_where(text: &str, style: &TextStyle, pick: impl Fn(char) -> bool) -> Vec<f64> {
    text.chars()
        .zip(advances(text, style))
        .filter(|(c, _)| pick(*c))
        .map(|(_, advance)| advance)
        .collect()
}

fn field_style() -> TextStyle {
    field_text_style(&frust_glyph::baseline(), Color::WHITE)
}

#[test]
fn the_server_url_placeholder_never_advances_its_digits_a_full_em() {
    let style = field_style();
    let em = f64::from(style.size);
    let digits = advances_where(SERVER_URL_PLACEHOLDER, &style, |c| c.is_ascii_digit());

    assert_eq!(digits.len(), 5, "50051 is five digits");
    for advance in &digits {
        assert!(
            *advance < em - ADVANCE_EPSILON,
            "a digit advanced {advance:.3}px at a {em}px font size — the \
             placeholder's font stack resolved to nothing and parley fell \
             back per cluster (see widgets::fields' field_font_family)"
        );
    }
}

#[test]
fn the_server_url_placeholder_shapes_as_one_run_with_its_letters() {
    let style = field_style();
    let digits = advances_where(SERVER_URL_PLACEHOLDER, &style, |c| c.is_ascii_digit());
    let widest_letter = advances_where(SERVER_URL_PLACEHOLDER, &style, |c| c.is_ascii_alphabetic())
        .into_iter()
        .fold(0.0_f64, f64::max);

    for advance in digits {
        assert!(
            advance <= widest_letter + ADVANCE_EPSILON,
            "a digit advanced {advance:.3}px against a widest letter of \
             {widest_letter:.3}px — the digits are on a different font"
        );
    }
}

#[test]
fn the_token_placeholder_stays_the_control_it_was_on_device() {
    // The all-letter placeholder rendered correctly on the device that showed
    // the defect. Keeping it asserted means a regression that broke *both*
    // fields could not be mistaken for the digit-only one.
    let style = field_style();
    let widths = advances(TOKEN_PLACEHOLDER, &style);
    let em = f64::from(style.size);
    assert_eq!(widths.len(), TOKEN_PLACEHOLDER.chars().count());
    for advance in widths {
        assert!(advance < em, "{advance:.3}px at a {em}px font size");
    }
}

#[test]
fn an_unresolvable_stack_no_longer_splits_digits_per_cluster() {
    let broken =
        field_style().with_family(FontFamily::Named(vec!["No Such Family 1234".to_string()]));
    let em = f64::from(broken.size);
    let digits = advances_where(SERVER_URL_PLACEHOLDER, &broken, |c| c.is_ascii_digit());
    assert_eq!(
        digits.len(),
        5,
        "the unresolvable stack must shape all five digits of 50051, not an empty measurement"
    );
    assert!(
        digits.iter().all(|advance| *advance < em - ADVANCE_EPSILON),
        "expected the unresolvable stack to leave every digit below a full \
         {em}px em, got {digits:?} — if this fails, parley's per-cluster \
         fallback has regressed and `field_font_family`'s workaround is \
         load-bearing again; re-measure it on the device"
    );

    let rescued = field_style().with_family(FontFamily::NamedWithGeneric(vec![
        FamilyName::Named("No Such Family 1234".to_string()),
        FamilyName::Generic(GenericSlot::SansSerif),
    ]));
    let digits = advances_where(SERVER_URL_PLACEHOLDER, &rescued, |c| c.is_ascii_digit());
    assert_eq!(
        digits.len(),
        5,
        "the rescued stack must shape all five digits of 50051, not an empty measurement"
    );
    assert!(
        digits.iter().all(|advance| *advance < em - ADVANCE_EPSILON),
        "a resolvable terminal generic must collapse the fallback split, got \
         {digits:?}"
    );
}

const DOCK_A: &str = "dock-a.example:50051";
const DOCK_B: &str = "dock-b.example:50051";
const DOCK_TOKEN_A: &str = "dock-s3cr3t-a";
const DOCK_TOKEN_B: &str = "dock-s3cr3t-b";
const UNLOCK_TWO: &str = "Unlock 2 servers";
const UNVERIFIED_TITLE: &str = "Connect without verification?";
const TRY_AGAIN: &str = "Try again";
const RESET_ACTION: &str = "Reset saved credentials";
const RESET_TITLE: &str = "Reset saved credentials?";
const RESET_CONFIRM: &str = "Reset";

struct Biometrics;

impl Biometrics {
    fn available() -> Self {
        set_biometrics_available_for_tests(Some(true));
        Biometrics
    }
}

impl Drop for Biometrics {
    fn drop(&mut self) {
        // Back to the rig's default (`support::setup` pins the probe off), never the real probe.
        set_biometrics_available_for_tests(Some(false));
    }
}

fn dock_rows(trust_a: TrustMode) -> Vec<SavedServer> {
    vec![
        SavedServer {
            trust_mode: trust_a,
            ..limit_row(DOCK_A, "Dock A", true)
        },
        older_limit_row(DOCK_B, "Dock B", true),
    ]
}

fn mount_dock(
    tier: Tier,
    rows: Vec<SavedServer>,
    seed: impl FnOnce(&MockCredentialService),
) -> Harness {
    Harness::mount_tiered(tier, move || {
        only_saved(rows);
        seed(&mock_credentials().expect("tests/support opted this process into the mock"));
    })
}

fn seed_both_in_the_vault(credentials: &MockCredentialService) {
    credentials.seed_vault(&[(DOCK_A, DOCK_TOKEN_A), (DOCK_B, DOCK_TOKEN_B)]);
}

fn button_labelled(label: &'static str) -> impl Fn(&Node) -> bool {
    move |node| node.role() == Role::Button && node.label() == Some(label)
}

/// Dismisses the unlock screen's prompt and takes the way to the form; costs one prompt.
fn reach_the_form(harness: &mut Harness) {
    let credentials = dock_credentials();
    let before = credentials.prompts().len();
    credentials.set_gate(CredentialStatus::Canceled);
    harness.tap_node("the unlock button", |node| {
        node.role() == Role::Button
            && node
                .label()
                .is_some_and(|label| label.starts_with("Unlock"))
    });
    harness.pump_until("the canceled unlock", |harness| {
        count(harness, button_labelled(TRY_AGAIN)) == 1
    });
    credentials.set_gate(CredentialStatus::Success);
    harness.tap_node("the way to the form", button_labelled(TOKEN_INSTEAD_LABEL));
    assert_eq!(credentials.prompts().len(), before + 1);
}

fn connected() -> bool {
    expect_connection_controller().connected.get_untracked()
}

fn dock_credentials() -> Arc<MockCredentialService> {
    mock_credentials().expect("the mock service is published")
}

fn keyring_fixture(rows: Vec<SavedServer>, keyring: &KeyringHandle) -> Creds {
    let connection = muxr::connection::provide_connection_controller();
    let nav: NavigatorController<AppState> = NavigatorController::new();
    let router = install_app_router(&nav, &nav, Arc::clone(&connection));
    let servers = Arc::new(MockSavedServersRepository::with_servers(rows));
    let credentials = Arc::new(MockCredentialService::new());
    let tokens = Arc::new(MockAuthTokensRepository::seeded());
    let entitled = Arc::new(MockEntitlementRepository::pro()) as SharedEntitlementRepository;
    let pro = Arc::new(ProController::new(entitled));
    let controller = Arc::new(ConnectController::new(
        Arc::clone(&servers) as _,
        Arc::clone(&credentials) as _,
        Arc::clone(&tokens) as _,
        Arc::clone(&connection),
        Arc::clone(&pro),
        keyring.clone(),
    ));
    Creds {
        controller,
        credentials,
        servers,
        tokens,
        connection,
        pro,
        _router: router,
    }
}

fn unlock_through_the_dock(creds: &Creds) {
    creds
        .controller
        .unlock_keyring_and_connect(&app_nav(), ungated());
}

#[test]
fn the_dock_unlocks_every_row_behind_one_prompt_and_lands_on_the_most_recent_one() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Pro,
        dock_rows(TrustMode::System),
        seed_both_in_the_vault,
    );
    let before = harness.nav.depth();
    assert!(harness.field_values().is_empty(), "no form field");

    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.pump_until("the dock's connect", |_| connected());
    harness.settle();

    assert_eq!(dock_credentials().prompts(), vec![UNLOCK_TWO.to_string()]);
    let info = expect_connection_controller()
        .server_info
        .get_untracked()
        .expect("a connected controller carries its facts");
    assert_eq!(info.endpoint, DOCK_A, "the most recent row is the target");
    assert!(harness.nav.depth() > before, "…and it landed on /sessions");
    let keyring = expect_keyring();
    assert!(keyring.is_unlocked(), "the unlocked keyring is published");
    assert_eq!(
        keyring.token_for(DOCK_B).as_deref().map(String::as_str),
        Some(DOCK_TOKEN_B),
        "…holding every row's token, not just the one it dialed"
    );
}

#[test]
fn legacy_entries_migrate_on_the_first_unlock_and_the_next_reads_the_vault_alone() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(dock_rows(TrustMode::System), &keyring);
    creds.credentials.seed(DOCK_A, DOCK_TOKEN_A);
    creds.credentials.seed(DOCK_B, DOCK_TOKEN_B);

    unlock_through_the_dock(&creds);
    pump_until_done("the first unlock's connect", || {
        creds.connection.connected.get_untracked()
    });
    assert_eq!(
        creds.credentials.prompts().len(),
        3,
        "one vault read plus one read per legacy entry"
    );
    assert_eq!(
        creds.credentials.vault_endpoints(),
        Some(vec![DOCK_A.to_string(), DOCK_B.to_string()])
    );
    assert_eq!(creds.credentials.legacy(DOCK_B), None, "migrated once");

    creds.connection.lock_and_disconnect(&keyring);
    unlock_through_the_dock(&creds);
    pump_until_done("the second unlock's connect", || {
        creds.connection.connected.get_untracked()
    });
    assert_eq!(
        creds.credentials.prompts().len(),
        4,
        "the next unlock reads the vault alone"
    );
}

#[test]
fn a_free_install_with_two_rows_raises_the_paywall_before_any_prompt() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Free,
        dock_rows(TrustMode::System),
        seed_both_in_the_vault,
    );

    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.flush();

    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "{:?}",
        node_labels(&harness.root)
    );
    assert!(dock_credentials().prompts().is_empty(), "no prompt at all");
    assert!(!connected());
}

#[test]
fn a_canceled_dock_unlock_is_silent_and_offers_another_try() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(Tier::Pro, dock_rows(TrustMode::System), |credentials| {
        seed_both_in_the_vault(credentials);
        credentials.set_gate(CredentialStatus::Canceled);
    });
    app_toasts().clear();

    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.pump_until("the canceled unlock to settle", |harness| {
        dock_credentials().prompts().len() == 1 && count(harness, button_labelled(TRY_AGAIN)) == 1
    });
    assert_eq!(count(&harness, button_labelled(TOKEN_INSTEAD_LABEL)), 1);
    assert!(harness.field_values().is_empty(), "no form field yet");

    assert!(!connected());
    assert!(
        app_toasts().pending_untracked().is_empty(),
        "a cancel says nothing"
    );
    assert!(!expect_keyring().is_unlocked());
    let disabled = harness
        .root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| button_labelled(TRY_AGAIN)(node))
        .map(|(_, node)| node.is_disabled());
    assert_eq!(disabled, Some(false), "the button takes the next tap");

    harness.tap_node("the way to the form", button_labelled(TOKEN_INSTEAD_LABEL));
    assert_eq!(harness.field_values().len(), 2, "the form is up");
    assert_eq!(dock_credentials().prompts().len(), 1, "and asked nothing");
}

#[test]
fn a_no_verification_target_connects_after_the_unlock_with_no_confirm() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Pro,
        dock_rows(TrustMode::NoVerification),
        seed_both_in_the_vault,
    );

    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.pump_until("the connect", |_| connected());

    assert!(
        !shows_text(&harness, UNVERIFIED_TITLE),
        "no confirm was raised"
    );
    assert_eq!(
        dock_credentials().prompts().len(),
        1,
        "one unlock prompt, nothing else"
    );
}

#[test]
fn an_unreadable_legacy_row_is_forgotten_while_the_most_recent_one_connects() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(dock_rows(TrustMode::System), &keyring);
    creds.credentials.seed_vault(&[(DOCK_A, DOCK_TOKEN_A)]);
    creds.credentials.seed(DOCK_B, DOCK_TOKEN_B);
    creds
        .credentials
        .set_gate_at(1, CredentialStatus::KeyInvalidated);

    unlock_through_the_dock(&creds);
    pump_until_done("the connect", || creds.connection.connected.get_untracked());

    let row = |endpoint: &str| {
        creds
            .servers
            .list()
            .expect("the mock store never fails")
            .into_iter()
            .find(|server| server.endpoint() == endpoint)
            .expect("both rows stay")
    };
    assert!(
        !row(DOCK_B).has_credential,
        "the unreadable row is forgotten"
    );
    assert_eq!(creds.credentials.legacy(DOCK_B), None);
    assert!(row(DOCK_A).has_credential);
    let info = creds
        .connection
        .server_info
        .get_untracked()
        .expect("connected");
    assert_eq!(info.endpoint, DOCK_A);
}

#[test]
fn a_vault_invalidated_by_re_enrollment_is_reset_and_every_row_cleared() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(Tier::Pro, dock_rows(TrustMode::System), |credentials| {
        seed_both_in_the_vault(credentials);
        credentials.set_gate_at(0, CredentialStatus::KeyInvalidated);
    });

    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.pump_until("the reset's copy", |harness| {
        harness.shows_value(VAULT_RESET_MESSAGE)
    });

    let credentials = dock_credentials();
    assert!(credentials.vault_endpoints().unwrap_or_default().is_empty());
    assert!(!saved_row(DOCK_A).has_credential && !saved_row(DOCK_B).has_credential);
    assert_eq!(
        credentials.prompts().len(),
        1,
        "the reset itself is ungated"
    );
    assert_eq!(credentials.writes(), 0);
    assert!(!connected());
    assert_eq!(count(&harness, button_labelled(TRY_AGAIN)), 0);
    assert_eq!(
        count(&harness, button_labelled(RESET_ACTION)),
        0,
        "nothing left to reset"
    );
    assert!(harness.field_values().is_empty());

    harness.tap_node("the token way in", button_labelled(TOKEN_LABEL));
    assert_eq!(harness.field_values().len(), 2, "the form is up");
}

#[test]
fn a_failed_unlock_offers_the_reset_only_behind_its_confirm() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(Tier::Pro, dock_rows(TrustMode::System), |credentials| {
        seed_both_in_the_vault(credentials);
        credentials.set_gate_at(0, CredentialStatus::Failed);
    });
    app_toasts().clear();
    let both = Some(vec![DOCK_A.to_string(), DOCK_B.to_string()]);

    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.pump_until("the failed dock", |harness| {
        count(harness, button_labelled(TRY_AGAIN)) == 1
    });
    assert_eq!(count(&harness, button_labelled(RESET_ACTION)), 1);
    assert_eq!(count(&harness, button_labelled(TOKEN_INSTEAD_LABEL)), 1);
    assert!(harness.shows_value(CredentialStatus::Failed.message().expect("it has copy")));
    assert!(
        app_toasts()
            .pending_untracked()
            .contains(&GATE_FAILED_TOAST.to_string()),
        "the failure toasts as every flow does"
    );
    assert_eq!(
        dock_credentials().vault_endpoints(),
        both,
        "never reset unasked"
    );

    harness.tap_node("the reset action", button_labelled(RESET_ACTION));
    assert!(shows_text(&harness, RESET_TITLE));
    assert_eq!(
        dock_credentials().vault_endpoints(),
        both,
        "…nor before the confirm"
    );

    harness.tap_node("the reset confirm", button_labelled(RESET_CONFIRM));
    harness.pump_until("the reset's copy", |harness| {
        harness.shows_value(MANUAL_RESET_MESSAGE)
    });
    assert!(
        dock_credentials()
            .vault_endpoints()
            .unwrap_or_default()
            .is_empty()
    );
    assert!(!saved_row(DOCK_A).has_credential && !saved_row(DOCK_B).has_credential);
    assert_eq!(dock_credentials().prompts().len(), 1);
    assert_eq!(count(&harness, button_labelled(TOKEN_LABEL)), 1);
}

fn save_through_the_offer(creds: &Creds) {
    connect_fixture(creds);
    creds
        .connection
        .set_credential_saver(creds.controller.credential_saver());
    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));
    creds.connection.accept_credential_offer();
    pump_until_done("the credential save", || {
        stored_row(&creds.servers).has_credential
    });
}

#[test]
fn a_form_connect_while_unlocked_saves_with_one_vault_write_into_the_handle() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    keyring.publish(Keyring::new());
    let creds = keyring_fixture(Vec::new(), &keyring);

    save_through_the_offer(&creds);

    assert_eq!(creds.credentials.writes(), 1);
    assert!(creds.credentials.prompts().is_empty(), "no read at all");
    let stored = creds
        .credentials
        .stored(CRED_ENDPOINT)
        .expect("in the vault");
    assert_eq!(
        keyring
            .token_for(CRED_ENDPOINT)
            .as_deref()
            .map(String::as_str),
        Some(stored.as_str()),
        "the handle holds the new token"
    );
}

#[test]
fn a_form_connect_while_locked_takes_the_locked_save_and_leaves_the_handle_alone() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(Vec::new(), &keyring);

    save_through_the_offer(&creds);

    assert_eq!(
        creds.credentials.prompts().len(),
        1,
        "the read of the read-modify-write"
    );
    assert_eq!(creds.credentials.writes(), 1);
    assert!(creds.credentials.stored(CRED_ENDPOINT).is_some());
    assert!(!keyring.is_unlocked() && keyring.endpoints().is_empty());
}

fn cta_fill(harness: &mut Harness) -> Color {
    let cta = harness.bounds("the connect CTA", connect_cta);
    let scene = harness.settle();
    scene
        .rounded_fills
        .iter()
        .find(|(_, size, _, _)| {
            (size.width - cta.width()).abs() < 1.0 && (size.height - cta.height()).abs() < 1.0
        })
        .map(|(_, _, _, color)| *color)
        .expect("the CTA paints its fill")
}

#[test]
fn the_cta_stays_the_primary_button_whatever_is_saved() {
    let _g = serial();
    let _ambient = setup();
    let mut empty = mount_limited(Tier::Pro, Vec::new());
    let primary = cta_fill(&mut empty);
    assert_qr_above_the_fields(&empty);

    let mut saved = mount_limited(Tier::Pro, dock_rows(TrustMode::System));
    assert_eq!(cta_fill(&mut saved), primary);
    assert_eq!(
        count(&saved, button_labelled(UNLOCK_TWO)),
        0,
        "the unlock belongs to the unlock screen, not the form"
    );
}

#[test]
fn rows_are_informational_while_the_dock_can_unlock_and_delete_stays_ungated() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = sized(TALL_TABLET, || {
        mount_dock(
            Tier::Pro,
            dock_rows(TrustMode::System),
            seed_both_in_the_vault,
        )
    });
    reach_the_form(&mut harness);

    harness.tap_node("the older row", saved_row_at(DOCK_B));
    harness.flush();
    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(""),
        "the row tap refills nothing"
    );
    assert_eq!(dock_credentials().prompts().len(), 1);
    assert!(!connected());

    harness.tap_node("the older row's delete", button_labelled("Delete Dock B"));
    harness.tap_node("the remove confirm", button_labelled(REMOVE_CONFIRM));
    harness.pump_until("the row to go", |_| {
        app_saved_endpoints() == vec![DOCK_A.to_string()]
    });
    assert_eq!(dock_credentials().prompts().len(), 1, "delete is ungated");
}

#[test]
fn the_tablet_list_closes_on_the_same_dock_with_informational_rows() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = sized(FULL_TABLET, || {
        mount_dock(
            Tier::Pro,
            dock_rows(TrustMode::System),
            seed_both_in_the_vault,
        )
    });

    reach_the_form(&mut harness);

    harness.tap_node("the older tablet row", |node| {
        node.value() == Some("Dock B")
    });
    harness.flush();
    assert_eq!(dock_credentials().prompts().len(), 1);
    assert!(!connected());

    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.pump_until("the dock's connect", |_| connected());
    assert_eq!(
        dock_credentials().prompts(),
        vec![UNLOCK_TWO.to_string(), UNLOCK_TWO.to_string()]
    );
}

#[derive(Default)]
struct HeldPrompt {
    entered: std::sync::atomic::AtomicBool,
    released: std::sync::atomic::AtomicBool,
    waker: Mutex<Option<std::task::Waker>>,
}

impl HeldPrompt {
    fn release(&self) {
        self.released
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(waker) = self.waker.lock().unwrap_or_else(|p| p.into_inner()).take() {
            waker.wake();
        }
    }
}

struct Hold<'a>(&'a HeldPrompt);

impl std::future::Future for Hold<'_> {
    type Output = ();

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        let held = self.0;
        held.entered
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if held.released.load(std::sync::atomic::Ordering::SeqCst) {
            return std::task::Poll::Ready(());
        }
        *held.waker.lock().unwrap_or_else(|p| p.into_inner()) = Some(cx.waker().clone());
        std::task::Poll::Pending
    }
}

struct HeldVault {
    inner: Arc<MockCredentialService>,
    prompt: Arc<HeldPrompt>,
}

#[clean_signals::async_trait]
impl CredentialService for HeldVault {
    async fn store(&self, request: StoreRequest) -> CredentialStatus {
        self.inner.store(request).await
    }

    async fn unlock(&self, request: UnlockRequest) -> UnlockedCredential {
        self.inner.unlock(request).await
    }

    async fn unlock_all(&self, reason: &str, endpoints: &[String]) -> UnlockedKeyring {
        self.inner.unlock_all(reason, endpoints).await
    }

    async fn store_in_vault(
        &self,
        request: StoreRequest,
        keyring: &mut Keyring,
    ) -> CredentialStatus {
        Hold(&self.prompt).await;
        self.inner.store_in_vault(request, keyring).await
    }

    async fn delete_from_vault(
        &self,
        server_key: String,
        keyring: &mut Keyring,
    ) -> Result<(), AppFailure> {
        self.inner.delete_from_vault(server_key, keyring).await
    }

    async fn delete(&self, server_key: String) -> Result<(), AppFailure> {
        self.inner.delete(server_key).await
    }

    async fn reset_vault(&self) -> Result<(), AppFailure> {
        self.inner.reset_vault().await
    }
}

fn hold_an_unlocked_save(keyring: &KeyringHandle) -> (Creds, Arc<HeldPrompt>) {
    keyring.publish(Keyring::new());
    let prompt = Arc::new(HeldPrompt::default());
    let creds = keyring_fixture(Vec::new(), keyring);
    let held = Arc::new(HeldVault {
        inner: Arc::clone(&creds.credentials),
        prompt: Arc::clone(&prompt),
    });
    let controller = Arc::new(ConnectController::new(
        Arc::clone(&creds.servers) as _,
        held as _,
        Arc::clone(&creds.tokens) as _,
        Arc::clone(&creds.connection),
        Arc::clone(&creds.pro),
        keyring.clone(),
    ));
    let creds = Creds {
        controller,
        ..creds
    };

    connect_fixture(&creds);
    creds
        .connection
        .set_credential_saver(creds.controller.credential_saver());
    creds
        .connection
        .credential_offer
        .set(Some("Cred rig".to_string()));
    creds.connection.accept_credential_offer();
    pump_until_done("the save to reach its prompt", || {
        prompt.entered.load(std::sync::atomic::Ordering::SeqCst)
    });
    (creds, prompt)
}

fn settle_the_held_save(creds: &Creds, prompt: &HeldPrompt) {
    prompt.release();
    pump_until_done("the save to settle", || {
        stored_row(&creds.servers).has_credential
    });
    assert!(
        creds.credentials.stored(CRED_ENDPOINT).is_some(),
        "the vault write itself went through"
    );
}

#[test]
fn a_lock_during_the_unlocked_save_keeps_the_token_out_of_the_locked_handle() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let (creds, prompt) = hold_an_unlocked_save(&keyring);

    creds.connection.lock_and_disconnect(&keyring);
    settle_the_held_save(&creds, &prompt);

    assert!(
        !keyring.is_unlocked() && keyring.endpoints().is_empty(),
        "a handle locked mid-prompt stays locked and empty: {:?}",
        keyring.endpoints()
    );
}

#[test]
fn another_change_to_the_unlocked_handle_mid_save_still_takes_the_token() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let (creds, prompt) = hold_an_unlocked_save(&keyring);

    keyring.insert(DOCK_B, zeroize::Zeroizing::new(DOCK_TOKEN_B.to_string()));
    settle_the_held_save(&creds, &prompt);

    assert_eq!(
        keyring
            .token_for(CRED_ENDPOINT)
            .as_deref()
            .map(String::as_str),
        creds.credentials.stored(CRED_ENDPOINT).as_deref(),
        "the handle stays in step with the vault it just wrote"
    );
    assert!(
        keyring.token_for(DOCK_B).is_some(),
        "…beside the other change"
    );
}

struct HeldUnlock {
    inner: Arc<MockCredentialService>,
    prompt: Arc<HeldPrompt>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

#[clean_signals::async_trait]
impl CredentialService for HeldUnlock {
    async fn store(&self, request: StoreRequest) -> CredentialStatus {
        self.inner.store(request).await
    }

    async fn unlock(&self, request: UnlockRequest) -> UnlockedCredential {
        self.inner.unlock(request).await
    }

    async fn unlock_all(&self, reason: &str, endpoints: &[String]) -> UnlockedKeyring {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Hold(&self.prompt).await;
        self.inner.unlock_all(reason, endpoints).await
    }

    async fn store_in_vault(
        &self,
        request: StoreRequest,
        keyring: &mut Keyring,
    ) -> CredentialStatus {
        self.inner.store_in_vault(request, keyring).await
    }

    async fn delete_from_vault(
        &self,
        server_key: String,
        keyring: &mut Keyring,
    ) -> Result<(), AppFailure> {
        self.inner.delete_from_vault(server_key, keyring).await
    }

    async fn delete(&self, server_key: String) -> Result<(), AppFailure> {
        self.inner.delete(server_key).await
    }

    async fn reset_vault(&self) -> Result<(), AppFailure> {
        self.inner.reset_vault().await
    }
}

fn hold_a_dock_unlock(
    keyring: &KeyringHandle,
) -> (Creds, Arc<HeldPrompt>, Arc<std::sync::atomic::AtomicUsize>) {
    let creds = keyring_fixture(dock_rows(TrustMode::System), keyring);
    seed_both_in_the_vault(&creds.credentials);
    let prompt = Arc::new(HeldPrompt::default());
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let held = Arc::new(HeldUnlock {
        inner: Arc::clone(&creds.credentials),
        prompt: Arc::clone(&prompt),
        calls: Arc::clone(&calls),
    });
    let controller = Arc::new(ConnectController::new(
        Arc::clone(&creds.servers) as _,
        held as _,
        Arc::clone(&creds.tokens) as _,
        Arc::clone(&creds.connection),
        Arc::clone(&creds.pro),
        keyring.clone(),
    ));
    (
        Creds {
            controller,
            ..creds
        },
        prompt,
        calls,
    )
}

#[test]
fn a_lock_during_a_pending_dock_unlock_wins_with_no_publish_no_dial_and_no_toast() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let keyring = KeyringHandle::new();
    let (creds, prompt, _calls) = hold_a_dock_unlock(&keyring);

    unlock_through_the_dock(&creds);
    pump_until_done("the unlock to reach its prompt", || {
        prompt.entered.load(std::sync::atomic::Ordering::SeqCst)
    });
    assert!(creds.controller.unlocking.get_untracked());
    creds.connection.lock_and_disconnect(&keyring);
    prompt.release();
    pump_until_done("the dock to settle", || {
        !creds.controller.unlocking.get_untracked()
    });
    for _ in 0..20 {
        frust_reactive::ReactiveRuntime::get()
            .expect("setup() installed the runtime")
            .pump_local();
    }

    assert!(
        !keyring.is_unlocked() && keyring.endpoints().is_empty(),
        "the late unlock must not re-open a locked keyring: {:?}",
        keyring.endpoints()
    );
    assert!(
        !creds.connection.connected.get_untracked(),
        "nothing dialed"
    );
    assert!(creds.connection.server_info.get_untracked().is_none());
    assert_eq!(creds.controller.dock_state(), DockState::Idle);
    assert!(app_toasts().pending_untracked().is_empty(), "no toast");
    assert!(!keyring.unlock_in_flight(), "the ticket was released");
}

#[test]
fn a_dock_press_while_another_unlock_is_in_flight_raises_no_second_prompt() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let keyring = KeyringHandle::new();
    let (creds, prompt, calls) = hold_a_dock_unlock(&keyring);

    let ticket = keyring.begin_unlock().expect("nothing is in flight yet");
    unlock_through_the_dock(&creds);
    for _ in 0..20 {
        frust_reactive::ReactiveRuntime::get()
            .expect("setup() installed the runtime")
            .pump_local();
    }

    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no prompt"
    );
    assert!(!prompt.entered.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!creds.controller.unlocking.get_untracked(), "dock idle");
    assert!(!keyring.is_unlocked() && !creds.connection.connected.get_untracked());
    assert!(app_toasts().pending_untracked().is_empty(), "silent");
    drop(ticket);
}

fn publish(keyring: &KeyringHandle, entries: &[(&str, &str)]) {
    let mut unlocked = Keyring::new();
    for (endpoint, token) in entries {
        unlocked.insert(*endpoint, zeroize::Zeroizing::new(token.to_string()));
    }
    keyring.publish(unlocked);
}

fn row_in(creds: &Creds, endpoint: &str) -> Option<SavedServer> {
    creds
        .servers
        .list()
        .expect("the mock store never fails")
        .into_iter()
        .find(|server| server.endpoint() == endpoint)
}

/// The endpoint `creds`' connection is up on, once the dock's dial settles.
fn dock_dialed(creds: &Creds) -> String {
    pump_until_done("the dock's connect", || {
        creds.connection.connected.get_untracked()
    });
    creds
        .connection
        .server_info
        .get_untracked()
        .expect("a connected controller carries its facts")
        .endpoint
}

#[test]
fn a_dock_unlock_on_the_retained_page_keeps_a_server_added_behind_its_back() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(vec![older_limit_row(DOCK_A, "Dock A", true)], &keyring);
    creds.credentials.seed_vault(&[(DOCK_A, DOCK_TOKEN_A)]);
    assert_eq!(creds.controller.saved.get_untracked().len(), 1);

    // The add page's own controller lands B and its saved credential; this
    // retained page never re-reads, then Lock & disconnect returns to it.
    creds
        .servers
        .save(limit_row(DOCK_B, "Dock B", true))
        .expect("the mock store never fails");
    seed_both_in_the_vault(&creds.credentials);
    creds.connection.lock_and_disconnect(&keyring);

    unlock_through_the_dock(&creds);
    assert_eq!(
        dock_dialed(&creds),
        DOCK_B,
        "the most recent credentialed row"
    );

    assert_eq!(
        creds.credentials.vault_endpoints(),
        Some(vec![DOCK_A.to_string(), DOCK_B.to_string()]),
        "the unlock pruned nothing the store still lists"
    );
    assert!(row_in(&creds, DOCK_B).expect("B stays").has_credential);
    assert_eq!(
        keyring.token_for(DOCK_B).as_deref().map(String::as_str),
        Some(DOCK_TOKEN_B)
    );
    assert_eq!(
        creds.controller.saved.get_untracked().len(),
        2,
        "the page lists the truth after the unlock"
    );
}

#[test]
fn a_dock_over_a_saved_list_that_is_not_persisted_raises_no_prompt_and_prunes_nothing() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(Vec::new(), &keyring);
    seed_both_in_the_vault(&creds.credentials);
    let servers = Arc::new(
        MockSavedServersRepository::with_servers(dock_rows(TrustMode::System)).not_persistent(),
    );
    let controller = Arc::new(ConnectController::new(
        Arc::clone(&servers) as _,
        Arc::clone(&creds.credentials) as _,
        Arc::clone(&creds.tokens) as _,
        Arc::clone(&creds.connection),
        Arc::clone(&creds.pro),
        keyring.clone(),
    ));
    let creds = Creds {
        controller,
        servers,
        ..creds
    };
    app_toasts().clear();

    unlock_through_the_dock(&creds);
    pump_until_done("the dock to settle", || {
        !creds.controller.unlocking.get_untracked()
    });

    assert!(creds.credentials.prompts().is_empty(), "no prompt");
    assert_eq!(
        creds.credentials.vault_endpoints(),
        Some(vec![DOCK_A.to_string(), DOCK_B.to_string()]),
        "nothing pruned"
    );
    assert!(!keyring.is_unlocked() && !creds.connection.connected.get_untracked());
    assert_eq!(
        creds.controller.dock_state(),
        DockState::Failed(DockFailure {
            message: SAVED_LIST_UNAVAILABLE_MESSAGE.to_string(),
            offers_reset: false,
        }),
        "a failure that offers no reset"
    );
    assert!(
        app_toasts()
            .pending_untracked()
            .contains(&SAVED_LIST_UNAVAILABLE_MESSAGE.to_string())
    );
}

#[test]
fn the_dock_targets_the_most_recent_row_that_claims_a_credential() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let rows = vec![
        limit_row(DOCK_A, "Dock A", false),
        older_limit_row(DOCK_B, "Dock B", true),
    ];
    let creds = keyring_fixture(rows, &keyring);
    creds.credentials.seed_vault(&[(DOCK_B, DOCK_TOKEN_B)]);

    unlock_through_the_dock(&creds);

    assert_eq!(dock_dialed(&creds), DOCK_B);
    assert_eq!(
        creds.credentials.prompts(),
        vec!["Unlock Dock B".to_string()]
    );
}

#[test]
fn a_dock_with_no_credentialed_row_does_nothing() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(vec![limit_row(DOCK_A, "Dock A", false)], &keyring);

    unlock_through_the_dock(&creds);

    assert!(creds.credentials.prompts().is_empty());
    assert!(!creds.controller.unlocking.get_untracked());
    assert!(!creds.connection.connected.get_untracked());
}

#[test]
fn forgetting_on_the_page_while_unlocked_evicts_the_token_from_the_handle_and_the_vault() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(dock_rows(TrustMode::System), &keyring);
    seed_both_in_the_vault(&creds.credentials);
    publish(&keyring, &[(DOCK_A, DOCK_TOKEN_A), (DOCK_B, DOCK_TOKEN_B)]);

    let row = row_in(&creds, DOCK_A).expect("A is saved");
    creds.controller.forget_saved_server(row);
    pump_until_done("the row to go", || row_in(&creds, DOCK_A).is_none());

    assert_eq!(keyring.endpoints(), vec![DOCK_B], "the handle dropped it");
    assert_eq!(
        creds.credentials.vault_endpoints(),
        Some(vec![DOCK_B.to_string()]),
        "…and so did the vault"
    );
    assert_eq!(creds.credentials.writes(), 1, "one gated rewrite");
}

#[test]
fn forgetting_then_re_adding_without_a_credential_never_dials_the_old_token() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    let creds = keyring_fixture(dock_rows(TrustMode::System), &keyring);
    seed_both_in_the_vault(&creds.credentials);
    publish(&keyring, &[(DOCK_A, DOCK_TOKEN_A), (DOCK_B, DOCK_TOKEN_B)]);

    creds.credentials.set_gate(CredentialStatus::Canceled);
    let row = row_in(&creds, DOCK_A).expect("A is saved");
    creds.controller.forget_saved_server(row);
    pump_until_done("the row to go", || row_in(&creds, DOCK_A).is_none());
    assert!(keyring.token_for(DOCK_A).is_none(), "the handle dropped it");
    creds.credentials.set_gate(CredentialStatus::Success);

    // Re-added through a read-only token: no save is offered, no claim.
    creds
        .servers
        .save(limit_row(DOCK_A, "Dock A", false))
        .expect("the mock store never fails");
    creds.controller.reload_saved();
    creds.connection.lock_and_disconnect(&keyring);

    unlock_through_the_dock(&creds);

    assert_eq!(
        dock_dialed(&creds),
        DOCK_B,
        "A is never dialed with the old token"
    );
    assert_eq!(
        creds.credentials.vault_endpoints(),
        Some(vec![DOCK_B.to_string()]),
        "the next unlock pruned A's stale vault entry"
    );
    assert!(keyring.token_for(DOCK_A).is_none());
    assert!(
        !row_in(&creds, DOCK_A)
            .expect("A stays saved")
            .has_credential
    );
}

#[test]
fn a_login_that_writes_a_row_without_a_credential_drops_the_handles_stale_token() {
    let _g = serial();
    let _ambient = setup();
    let keyring = KeyringHandle::new();
    publish(
        &keyring,
        &[(CRED_ENDPOINT, "stale"), (DOCK_B, DOCK_TOKEN_B)],
    );
    let creds = keyring_fixture(Vec::new(), &keyring);
    creds.controller.toggle_remember();

    connect_fixture(&creds);

    assert!(!stored_row(&creds.servers).has_credential);
    assert!(keyring.token_for(CRED_ENDPOINT).is_none(), "dropped");
    assert_eq!(keyring.endpoints(), vec![DOCK_B], "…and nothing else");
}

#[test]
fn the_retained_page_re_reads_its_list_once_the_keyring_moves() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Pro,
        vec![limit_row(DOCK_A, "Dock A", true)],
        |credentials| credentials.seed_vault(&[(DOCK_A, DOCK_TOKEN_A)]),
    );
    assert_eq!(count(&harness, button_labelled(UNLOCK_TWO)), 0);

    expect_saved_servers()
        .save(older_limit_row(DOCK_B, "Dock B", true))
        .expect("the mock store never fails");
    expect_keyring().lock();
    harness.settle();
    harness.settle();

    assert_eq!(
        count(&harness, button_labelled(UNLOCK_TWO)),
        1,
        "the dock counts the row added behind the page's back: {:?}",
        node_labels(&harness.root)
    );
}

#[test]
fn the_add_server_page_is_the_form_alone_with_the_cta_and_the_qr_square() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let harness = Harness::mount_add_page(Tier::Pro, || {});

    for copy in [ADD_SERVER_HEADING, ADD_SERVER_SUBTITLE] {
        assert!(harness.shows_value(copy), "{copy:?} is on the page");
    }
    assert!(
        node_labels(&harness.root)
            .iter()
            .any(|label| label == ADD_SERVER_TITLE),
        "the page bar titles itself"
    );
    assert!(
        !harness.shows_value(PHONE_TITLE),
        "…in place of `/`'s own heading"
    );
    assert_eq!(
        harness.field_values().len(),
        2,
        "the server URL and the token"
    );
    let labels = node_labels(&harness.root);
    for label in ["Back", CONNECT_LABEL, PHONE_QR_LABEL] {
        assert!(
            labels.iter().any(|l| l == label),
            "{label:?} is offered: {labels:?}"
        );
    }
    let seeded = expect_saved_servers()
        .list()
        .expect("the mock store never fails");
    assert!(!seeded.is_empty(), "the seeded rows exist…");
    for row in &seeded {
        assert!(
            !harness.shows_value(&row.label),
            "…but no saved row is listed here: {:?}",
            row.label
        );
    }
    assert!(
        !labels.iter().any(|l| l.starts_with("Unlock")),
        "…and there is no unlock dock: {labels:?}"
    );
}

fn add_mode_fixture() -> Creds {
    let connection = muxr::connection::provide_connection_controller();
    let nav: NavigatorController<AppState> = NavigatorController::new();
    let router = install_app_router(&nav, &nav, Arc::clone(&connection));
    let servers = Arc::new(MockSavedServersRepository::with_servers(Vec::new()));
    let credentials = Arc::new(MockCredentialService::new());
    let tokens = Arc::new(MockAuthTokensRepository::seeded());
    let entitled = Arc::new(MockEntitlementRepository::pro()) as SharedEntitlementRepository;
    let pro = Arc::new(ProController::new(entitled));
    let controller = Arc::new(
        ConnectController::new(
            Arc::clone(&servers) as _,
            Arc::clone(&credentials) as _,
            Arc::clone(&tokens) as _,
            Arc::clone(&connection),
            Arc::clone(&pro),
            KeyringHandle::new(),
        )
        .in_add_mode(),
    );
    connection.connect(mock_target());
    assert!(connection.connected.get_untracked());
    Creds {
        controller,
        credentials,
        servers,
        tokens,
        connection,
        pro,
        _router: router,
    }
}

const ADDED_ENDPOINT: &str = "added.example:50051";

#[test]
fn an_add_mode_connect_moves_the_live_connection_and_records_the_new_row() {
    let _g = serial();
    let _ambient = setup();
    let creds = add_mode_fixture();
    let controller = &creds.controller;
    controller.set_url(ADDED_ENDPOINT.to_string());
    controller.set_token("added-token".to_string());
    controller.toggle_remember();

    controller.connect(
        &app_nav(),
        Rc::new(|_offer| panic!("remember is off: nothing to offer")),
        ungated(),
    );

    let info = creds
        .connection
        .server_info
        .get_untracked()
        .expect("connected");
    assert_eq!(
        info.endpoint, ADDED_ENDPOINT,
        "switch_to moved the live connection — connect_with would have refused it"
    );
    assert!(
        creds
            .servers
            .list()
            .expect("the mock store never fails")
            .iter()
            .any(|row| row.endpoint() == ADDED_ENDPOINT),
        "the login wrote the new row"
    );
    assert_eq!(
        controller.token.get_untracked().as_str(),
        "",
        "…and scrubbed the token"
    );
}

fn live_row(has_credential: bool) -> SavedServer {
    SavedServer {
        host: "mock.example".to_string(),
        port: 7777,
        trust_mode: TrustMode::NoVerification,
        label: "Mock rig".to_string(),
        last_used_ms: epoch_millis(),
        read_only: true,
        has_credential,
        token_name: None,
        fingerprint: None,
    }
}

fn add_mode_connect_away(creds: &Creds) {
    creds.controller.set_url(ADDED_ENDPOINT.to_string());
    creds.controller.set_token("added-token".to_string());
    creds.controller.toggle_remember();
    creds.controller.connect(
        &app_nav(),
        Rc::new(|_offer| panic!("remember is off: nothing to offer")),
        ungated(),
    );
}

fn saved_endpoints(creds: &Creds) -> Vec<String> {
    creds
        .servers
        .list()
        .expect("the mock store never fails")
        .iter()
        .map(SavedServer::endpoint)
        .collect()
}

#[test]
fn an_add_mode_connect_away_from_a_credentialless_server_forgets_its_row() {
    let _g = serial();
    let _ambient = setup();
    let creds = add_mode_fixture();
    creds.servers.save(live_row(false)).expect("mock store");

    add_mode_connect_away(&creds);

    let saved = saved_endpoints(&creds);
    assert!(
        !saved.iter().any(|e| e == "mock.example:7777"),
        "the credential-less row is gone: {saved:?}"
    );
    assert!(
        saved.iter().any(|e| e == ADDED_ENDPOINT),
        "the new row stays"
    );
}

#[test]
fn an_add_mode_connect_away_from_a_credentialed_server_keeps_its_row() {
    let _g = serial();
    let _ambient = setup();
    let creds = add_mode_fixture();
    creds.servers.save(live_row(true)).expect("mock store");

    add_mode_connect_away(&creds);

    assert!(
        saved_endpoints(&creds)
            .iter()
            .any(|e| e == "mock.example:7777"),
        "a row holding a credential is kept"
    );
}

#[test]
fn a_failed_add_mode_connect_keeps_the_credentialless_row_it_was_leaving() {
    let _g = serial();
    let _ambient = setup();
    let creds = add_mode_fixture();
    creds.servers.save(live_row(false)).expect("mock store");
    muxr::connection::fail_next_mock_dials_for_tests(1);

    add_mode_connect_away(&creds);
    muxr::connection::fail_next_mock_dials_for_tests(0);

    assert!(
        saved_endpoints(&creds)
            .iter()
            .any(|e| e == "mock.example:7777"),
        "a failed switch forgets nothing"
    );
}

#[test]
fn an_add_mode_offer_saves_through_its_own_controller_with_no_saver_installed() {
    let _g = serial();
    let _ambient = setup();
    let creds = add_mode_fixture();
    let controller = Arc::clone(&creds.controller);
    controller.set_url(ADDED_ENDPOINT.to_string());
    controller.set_token("added-token".to_string());
    let offered: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&offered);

    controller.connect(
        &app_nav(),
        Rc::new(move |offer: CredentialOffer| *seen.borrow_mut() = Some(offer.label)),
        ungated(),
    );
    assert!(
        offered.borrow().is_some(),
        "remember on: the offer was raised"
    );

    // No `CredentialSaver` was ever installed on this connection — `/`'s is
    // the only one, and the add page leaves it alone.
    controller.accept_offer_then_navigate(&app_nav());
    pump_until_done("the add page's own credential save", || {
        creds.credentials.stored(ADDED_ENDPOINT).is_some()
    });
    pump_until_done("the saved row to claim its credential", || {
        creds
            .servers
            .list()
            .expect("the mock store never fails")
            .iter()
            .any(|row| row.endpoint() == ADDED_ENDPOINT && row.has_credential)
    });
    assert_eq!(creds.connection.credential_offer.get_untracked(), None);
}

const WB_LANDSCAPE: Size = Size::new(1194.0, 834.0);
const WB_PORTRAIT: Size = Size::new(834.0, 1194.0);
const WB_A: &str = "wb-a.example:50051";
const WB_B: &str = "wb-b.example:50051";
const WB_C: &str = "wb-c.example:50051";
const WB_BANDS: [(Size, bool); 2] = [(WB_LANDSCAPE, true), (WB_PORTRAIT, false)];
const WB_ADD_LABEL: &str = "Add server";
const WB_SETTINGS_LABEL: &str = "Settings";
const WB_CONNECT_LABEL: &str = "Connect";
const WB_RESET_LINK: &str = "reset saved credentials";
const WB_GUIDE_HINT: &str = "pair a server in three steps";
const WB_URL_HINT: &str =
    "host:port. A bare host uses :443 under Public domain (CA) and :50051 under Trust anyway.";
const WB_LIVE_ENDPOINT: &str = "mock.example:7777";

fn wb_rows(credential: bool) -> Vec<SavedServer> {
    vec![
        limit_row(WB_A, "Alpha", credential),
        older_limit_row(WB_B, "Bravo", credential),
        SavedServer {
            trust_mode: TrustMode::NoVerification,
            ..older_limit_row(WB_C, "Charlie", credential)
        },
    ]
}

fn wb_mount(size: Size, tier: Tier, rows: Vec<SavedServer>, seed: impl FnOnce()) -> Harness {
    sized(size, move || {
        Harness::mount_tiered(tier, move || {
            only_saved(rows);
            seed();
        })
    })
}

/// No server tile and no Add server item, in the old strip's column or anywhere else.
fn assert_no_strip(harness: &Harness, size: Size) {
    let strip_items: Vec<String> = harness
        .root
        .semantics()
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label())
        .filter(|label| {
            *label == WB_ADD_LABEL
                || label.ends_with(", tap to connect")
                || label.ends_with(", tap to unlock")
                || label.ends_with(", connected")
        })
        .map(str::to_string)
        .collect();
    assert!(strip_items.is_empty(), "{size:?}: {strip_items:?}");
}

fn wb_has_label(harness: &Harness, label: &str) -> bool {
    harness
        .root
        .semantics()
        .nodes
        .iter()
        .any(|(_, node)| node.label() == Some(label))
}

fn wb_mentions(harness: &Harness, needle: &str) -> bool {
    harness.root.semantics().nodes.iter().any(|(_, node)| {
        node.label().is_some_and(|label| label.contains(needle))
            || node.value().is_some_and(|value| value.contains(needle))
            || node
                .description()
                .is_some_and(|description| description.contains(needle))
    })
}

fn wb_labelled(label: String) -> impl Fn(&Node) -> bool {
    move |node| node.label() == Some(label.as_str())
}

#[test]
fn the_workbench_connect_screen_draws_both_columns_and_no_strip_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});

        for label in [
            WB_SETTINGS_LABEL,
            "Alpha",
            "Bravo",
            "Charlie",
            INFO_LABEL,
            WB_RESET_LINK,
            WB_CONNECT_LABEL,
            QR_LABEL,
            "Certificate: Public domain (CA)",
        ] {
            assert!(
                wb_has_label(&harness, label),
                "{size:?}: {label:?} is on the screen: {:?}",
                node_labels(&harness.root)
            );
        }
        assert_no_strip(&harness, size);
        for copy in [
            "Your terminal sessions,",
            "on this device.",
            SAVED_HEADER,
            WB_GUIDE_HINT,
            "Connect to server",
            "or type it in",
            "SERVER URL",
            WB_URL_HINT,
            "LOGIN TOKEN",
            "Remember for 4 weeks",
        ] {
            assert!(
                wb_mentions(&harness, copy),
                "{size:?}: {copy:?} is on the screen: {:?}",
                node_labels(&harness.root)
            );
        }
        assert!(
            !harness.shows_chip(INSECURE_CHIP),
            "{size:?}: the chip lives in the certificate sheet"
        );
        assert_eq!(
            count(&harness, gear_button),
            0,
            "{size:?}: the phone footer's button is not drawn"
        );
        assert_eq!(
            count(&harness, info_button),
            1,
            "{size:?}: one way to the guide"
        );
        let card = harness.bounds("the connect CTA", wb_labelled(WB_CONNECT_LABEL.into()));
        let row = harness.bounds("the Alpha row", |node| {
            node.role() == Role::Button && node.label() == Some("Alpha")
        });
        let guide = harness.bounds("the guide row", wb_labelled(INFO_LABEL.into()));
        let settings = harness.bounds("Settings", wb_labelled(WB_SETTINGS_LABEL.into()));
        assert!(
            settings.y0 >= guide.y1,
            "{size:?}: Settings sits under the guide row: {guide:?} {settings:?}"
        );
        assert!(
            (card.height() - 52.0).abs() <= EPSILON,
            "{size:?}: {card:?}"
        );
        if size == WB_LANDSCAPE {
            assert!(
                row.x1 <= card.x0,
                "{size:?}: the left column sits left of the card"
            );
        } else {
            assert!(
                row.y1 <= card.y0,
                "{size:?}: the left column folds above the card"
            );
        }
    }
}

fn wb_mount_inset(size: Size, right: f64) -> Harness {
    let insets = WindowInsets::new(
        frust_core::WindowEdgeInsets::new(0.0, 0.0, right, 0.0),
        frust_core::WindowEdgeInsets::ZERO,
    );
    let metrics = WindowMetrics::new(size, 1.0, insets);
    let mut harness = support::mount_with_metrics(Some(metrics), || {
        Harness::mount_tiered(Tier::Pro, || {
            only_saved(wb_rows(false));
        })
    });
    harness.surface = size;
    harness.settle();
    harness
}

fn wb_value_bounds(harness: &Harness, needle: &str) -> Rect {
    harness.bounds(needle, |node| {
        node.label().is_some_and(|label| label.contains(needle))
            || node.value().is_some_and(|value| value.contains(needle))
    })
}

#[test]
fn a_narrow_full_window_shrinks_both_columns_inside_the_safe_area() {
    let _g = serial();
    let _ambient = setup();
    let duo = Size::new(951.0, 669.0);
    let harness = wb_mount_inset(duo, 84.0);
    let cta = harness.bounds("the connect CTA", wb_labelled(WB_CONNECT_LABEL.into()));
    let hint = wb_value_bounds(&harness, "host:port.");
    let safe_right = duo.width - 84.0;
    assert!(cta.x1 <= safe_right + EPSILON, "{cta:?} past {safe_right}");
    assert!(
        hint.x1 <= safe_right + EPSILON,
        "{hint:?} past {safe_right}"
    );
    let row = harness.bounds("the Alpha row", |node| {
        node.role() == Role::Button && node.label() == Some("Alpha")
    });
    assert!(row.x1 <= cta.x0, "still two columns: {row:?} {cta:?}");
}

#[test]
fn a_wide_full_window_keeps_the_design_column_widths() {
    let _g = serial();
    let _ambient = setup();
    let harness = wb_mount_inset(Size::new(1180.0, 820.0), 0.0);
    let title = wb_value_bounds(&harness, "Connect to server");
    let saved = wb_value_bounds(&harness, SAVED_HEADER);
    let cta = harness.bounds("the connect CTA", wb_labelled(WB_CONNECT_LABEL.into()));
    assert!(
        cta.x1 <= 1180.0 + EPSILON,
        "the card stays inside the window: {cta:?}"
    );
    let card_left = title.x0 - 24.0;
    let card_right = cta.x1 + 24.0;
    assert!(
        (card_right - card_left - 470.0).abs() <= 1.0,
        "the card is 470 wide: {card_left} to {card_right}"
    );
    let pair_left = (1180.0 - 930.0) / 2.0;
    assert!(
        (card_left - (pair_left + 420.0 + 40.0)).abs() <= 1.0,
        "the card starts after a 420 column and a 40 gap: {card_left} from {pair_left}"
    );
    assert!(saved.x0 >= pair_left - EPSILON && saved.x1 <= pair_left + 420.0 + EPSILON);
}

#[test]
fn a_full_window_too_narrow_for_the_card_stacks_the_columns() {
    let _g = serial();
    let _ambient = setup();
    let harness = wb_mount_inset(Size::new(860.0, 1600.0), 120.0);
    let headline = wb_value_bounds(&harness, "Your terminal sessions,");
    let saved = wb_value_bounds(&harness, SAVED_HEADER);
    let guide = harness.bounds("the guide row", wb_labelled(INFO_LABEL.into()));
    let card = wb_value_bounds(&harness, "Connect to server");
    assert!(
        headline.y1 <= saved.y0 && saved.y1 <= guide.y0 && guide.y1 <= card.y0,
        "headline, saved, guide, card top to bottom: {headline:?} {saved:?} {guide:?} {card:?}"
    );
}

#[test]
fn a_saved_row_fills_the_form_where_the_screen_draws_both_columns_and_no_strip_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let mut harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});
        assert_no_strip(&harness, size);

        for (label, endpoint) in [("Bravo", WB_B), ("Alpha", WB_A), ("Charlie", WB_C)] {
            harness.tap_node(label, move |node| {
                node.role() == Role::Button && node.label() == Some(label)
            });
            assert_eq!(
                harness.field_values().first().map(String::as_str),
                Some(endpoint),
                "{size:?}: the row selected its server into the form"
            );
        }
        assert!(
            harness.trust_selected(INSECURE_TRUST),
            "{size:?}: the row carries its trust posture too"
        );
    }
}

#[test]
fn the_pro_tag_marks_rows_beyond_the_free_tier_only() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let free = wb_mount(size, Tier::Free, wb_rows(false), || {});
        assert!(
            free.root
                .semantics()
                .nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Label && node.label() == Some(PRO_TAG)),
            "{size:?}: a free install tags the rows past its allowance"
        );
        let pro = wb_mount(size, Tier::Pro, wb_rows(false), || {});
        assert!(
            !pro.root
                .semantics()
                .nodes
                .iter()
                .any(|(_, node)| node.role() == Role::Label && node.label() == Some(PRO_TAG)),
            "{size:?}: a Pro install tags nothing"
        );
    }
}

#[test]
fn the_workbench_unlock_button_runs_the_dock_path_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    for (size, _full) in WB_BANDS {
        let mut harness = wb_mount(size, Tier::Pro, wb_rows(true), || {
            dock_credentials().seed_vault(&[
                (WB_A, "wb-token-a"),
                (WB_B, "wb-token-b"),
                (WB_C, "wb-token-c"),
            ]);
        });
        reach_the_form(&mut harness);
        assert!(
            harness.shows_value("locked"),
            "{size:?}: the card names the keyring state"
        );

        harness.tap_node("the dock", button_labelled("Unlock 3 servers"));
        harness.pump_until("the dock's connect", |_| connected());
        harness.settle();

        assert_eq!(
            dock_credentials().prompts().last().map(String::as_str),
            Some("Unlock 3 servers"),
            "{size:?}: one prompt, named for the dock"
        );
        assert!(expect_keyring().is_unlocked(), "{size:?}");
        expect_connection_controller().disconnect();
        expect_keyring().lock();
    }
}

#[test]
fn the_reset_link_confirms_before_it_forgets_anything() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = wb_mount(WB_LANDSCAPE, Tier::Pro, wb_rows(true), || {});
    let before = harness.nav.depth();

    harness.tap_node("the reset link", button_labelled(WB_RESET_LINK));

    assert_eq!(
        harness.nav.depth(),
        before + 1,
        "the confirmation is pushed"
    );
    assert!(shows_text(&harness, RESET_TITLE));
}

#[test]
fn the_getting_started_row_opens_the_dialog_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let mut harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});
        let before = harness.nav.depth();

        harness.tap_node("the getting-started row", info_button);
        assert_eq!(harness.nav.depth(), before + 1, "{size:?}");
        assert!(shows_text(&harness, GETTING_STARTED_TITLE), "{size:?}");

        harness.tap_node("the dialog's Close action", |node| {
            node.role() == Role::Button && node.label() == Some(CLOSE_LABEL)
        });
        assert_eq!(harness.nav.depth(), before, "{size:?}");
    }
}

#[test]
fn the_trust_radio_remember_toggle_and_qr_button_behave_as_on_the_plain_tablet() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let mut harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});

        assert!(harness.trust_selected(SYSTEM_TRUST), "{size:?}");
        harness.choose_trust(INSECURE_TRUST);
        assert!(harness.trust_selected(INSECURE_TRUST), "{size:?}");
        assert!(!harness.trust_selected(SYSTEM_TRUST), "{size:?}");

        assert!(wb_remember_checked(&harness), "{size:?}");
        harness.tap_node("the remember checkbox", |node| {
            node.role() == Role::CheckBox
        });
        assert!(!wb_remember_checked(&harness), "{size:?}");

        let before = harness.nav.depth();
        harness.tap_node("the QR button", qr_action);
        assert_eq!(harness.nav.depth(), before + 1, "{size:?}: the sheet opens");
        harness.tap(SCRIM_POINT);
        harness.settle();
        harness.settle();
        assert_eq!(
            harness.nav.depth(),
            before,
            "{size:?}: a scrim tap closes it"
        );
    }
}

#[test]
fn the_connect_button_connects_with_the_typed_endpoint() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = wb_mount(WB_LANDSCAPE, Tier::Pro, wb_rows(false), || {});

    type_url(&mut harness, VALID_URL);
    harness.tap_node("the connect button", wb_labelled(WB_CONNECT_LABEL.into()));

    assert!(connected());
}

#[test]
fn the_settings_button_opens_app_settings_on_both_bands() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let mut harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});

        harness.tap_node("the Settings button", wb_labelled(WB_SETTINGS_LABEL.into()));
        harness.settle();

        assert_eq!(
            top_path(&harness).as_deref(),
            Some(APP_SETTINGS_ROUTE),
            "{size:?}"
        );
    }
}

#[test]
fn the_add_mode_uses_the_same_arrangement_with_no_strip() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let harness = sized(size, || {
            Harness::mount_add_page(Tier::Pro, || {
                let mut rows = wb_rows(false);
                rows.push(SavedServer {
                    host: "mock.example".to_string(),
                    port: 7777,
                    label: "Mock rig".to_string(),
                    ..limit_row(WB_LIVE_ENDPOINT, "Mock rig", false)
                });
                only_saved(rows);
                expect_connection_controller().connect(mock_target());
            })
        });

        assert_no_strip(&harness, size);
        for label in ["Back", WB_CONNECT_LABEL, QR_LABEL, INFO_LABEL] {
            assert!(wb_has_label(&harness, label), "{size:?}: {label:?}");
        }
        assert!(
            !wb_has_label(&harness, WB_SETTINGS_LABEL),
            "{size:?}: the frame under this page holds Settings; here the slot is the way back"
        );
        assert!(harness.shows_value("Connect to another server"), "{size:?}");
        assert!(
            !wb_has_label(&harness, ADD_SERVER_TITLE),
            "{size:?}: no phone bar"
        );
        expect_connection_controller().disconnect();
    }
}

fn wb_remember_checked(harness: &Harness) -> bool {
    harness
        .root
        .semantics()
        .nodes
        .iter()
        .find(|(_, node)| node.role() == Role::CheckBox)
        .map(|(_, node)| node.toggled() == Some(Toggled::True))
        .expect("the remember row contributes a CheckBox node")
}

fn wb_has_dock(harness: &Harness) -> bool {
    harness
        .root
        .semantics()
        .nodes
        .iter()
        .any(|(_, node)| button_labelled("Unlock 3 servers")(node))
}

#[test]
fn the_workbench_dock_shows_only_while_a_row_holds_a_credential() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    for (size, _full) in WB_BANDS {
        let bare = wb_mount(size, Tier::Pro, wb_rows(false), || {});
        assert!(!wb_has_dock(&bare), "{size:?}: nothing to unlock");
        assert!(!bare.shows_value("locked"), "{size:?}");

        let mut held = wb_mount(size, Tier::Pro, wb_rows(true), || {});
        reach_the_form(&mut held);
        assert!(wb_has_dock(&held), "{size:?}");
        let dock = held.bounds("the dock", button_labelled("Unlock 3 servers"));
        assert!(
            (dock.height() - 46.0).abs() <= EPSILON,
            "{size:?}: {dock:?}"
        );
    }
}

#[test]
fn the_certificate_sheet_rows_take_a_tap_across_their_whole_width() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = wb_mount(WB_LANDSCAPE, Tier::Pro, wb_rows(false), || {});

    for (label, line) in [
        (INSECURE_TRUST, trust_option_line(TrustMode::NoVerification)),
        (SYSTEM_TRUST, trust_option_line(TrustMode::System)),
    ] {
        harness.open_certificate_sheet();
        assert_eq!(harness.trust_rows(), [SYSTEM_TRUST, INSECURE_TRUST]);
        let row = harness.bounds(label, |node| {
            node.role() == Role::RadioButton && node.label() == Some(label)
        });
        let copy = harness.bounds(line, |node| node.value() == Some(line));
        harness.tap(Point::new(copy.x1 - 4.0, (copy.y0 + copy.y1) / 2.0));
        harness.settle();
        assert!(harness.trust_selected(label), "{label}: {row:?} / {copy:?}");
    }
}

#[test]
fn the_workbench_url_and_token_inputs_are_44_tall() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});
        let heights: Vec<f64> = harness
            .root
            .semantics()
            .nodes
            .iter()
            .filter(|(_, node)| matches!(node.role(), Role::TextInput | Role::PasswordInput))
            .filter_map(|(_, node)| node.bounds().map(|bounds| bounds.height()))
            .collect();
        assert_eq!(heights.len(), 2, "{size:?}");
        for height in heights {
            assert!((height - 44.0).abs() <= EPSILON, "{size:?}: {height}");
        }
    }
}

#[derive(Default)]
struct DashScene {
    dashed: Vec<(Point, Size)>,
}

impl PaintScene for DashScene {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn fill_rounded_rect(&mut self, _origin: Point, _size: Size, _radius: f64, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn stroke_path_dashed(
        &mut self,
        origin: Point,
        path: &kurbo::BezPath,
        _width: f64,
        _dash: frust::authoring::DashPattern,
        _brush: &peniko::Brush,
    ) {
        let bounds = kurbo::Shape::bounding_box(path);
        self.dashed
            .push((origin, Size::new(bounds.width(), bounds.height())));
    }
}

#[test]
fn the_workbench_getting_started_row_has_a_dashed_border() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let mut harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});
        let row = harness.bounds("the guide row", wb_labelled(INFO_LABEL.into()));
        let mut scene = DashScene::default();
        harness.root.paint(&mut scene, support::ms(10_000.0));

        assert!(
            scene.dashed.iter().any(|(origin, dashed)| {
                (origin.x - row.x0).abs() <= 1.0
                    && (origin.y - row.y0).abs() <= 1.0
                    && (dashed.width - row.width()).abs() <= 2.0
            }),
            "{size:?}: {:?} around {row:?}",
            scene.dashed
        );
    }
}

#[test]
fn the_workbench_dot_grid_paints_under_the_whole_width() {
    let _g = serial();
    let _ambient = setup();
    for (size, _full) in WB_BANDS {
        let mut harness = wb_mount(size, Tier::Pro, wb_rows(false), || {});
        let scene = harness.settle();
        let ink = Palette::from_theme(&frust_glyph::baseline())
            .fg
            .with_alpha(0.06);
        let dots: Vec<Point> = scene
            .fills
            .iter()
            .filter(|(_, dot, color)| *dot == Size::new(1.0, 1.0) && *color == ink)
            .map(|(origin, _, _)| *origin)
            .collect();

        assert!(dots.len() > 100, "{size:?}: {}", dots.len());
        assert!(
            dots.iter().any(|dot| dot.x < 56.0),
            "{size:?}: nothing covers the left edge"
        );
        assert!(
            (dots[1].x - dots[0].x - 22.0).abs() <= EPSILON,
            "{size:?}: {:?}",
            &dots[..2]
        );
    }
}

fn pump_connection(what: &str, mut done: impl FnMut() -> bool) {
    let runtime = frust_reactive::ReactiveRuntime::get().expect("setup() installed the runtime");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        runtime.pump_local();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn pump_to_step(connection: &ConnectionController, step: ConnectStep) {
    pump_connection(&format!("{step:?}"), || {
        connection.connect_step.get_untracked() == Some(step)
    });
}

fn pump_to_settled(connection: &ConnectionController) {
    pump_connection("the dial to settle", || {
        !connection.connecting.get_untracked()
    });
}

fn verifying_target() -> ConnectTarget {
    ConnectTarget {
        trust_mode: TrustMode::System,
        ..mock_target()
    }
}

#[test]
fn a_connect_walks_its_steps_in_order_and_ends_with_none() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();
    let controller = controller_over(
        Arc::new(MockSavedServersRepository::seeded()),
        Arc::new(MockCredentialService::new()),
        Arc::clone(&connection),
    );
    assert_eq!(controller.connect_step().get_untracked(), None);

    let dial = step_next_mock_dial_for_tests();
    connection.connect(verifying_target());
    assert_eq!(
        controller.connect_step().get_untracked(),
        Some(ConnectStep::Reaching)
    );
    dial.advance();
    pump_to_step(&connection, ConnectStep::Verifying);
    dial.advance();
    pump_to_step(&connection, ConnectStep::SigningIn);
    dial.advance();
    pump_to_step(&connection, ConnectStep::Loading);
    assert!(connection.connected.get_untracked());

    connection.mark_loaded();
    assert_eq!(controller.connect_step().get_untracked(), None);
    assert_eq!(controller.failed_step().get_untracked(), None);
}

#[test]
fn a_connect_that_verifies_nothing_skips_verifying() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();

    let dial = step_next_mock_dial_for_tests();
    connection.connect(mock_target());
    dial.advance();
    pump_connection("the step after Reaching", || {
        connection.connect_step.get_untracked() != Some(ConnectStep::Reaching)
    });
    assert_eq!(
        connection.connect_step.get_untracked(),
        Some(ConnectStep::SigningIn)
    );
}

#[test]
fn a_refused_dial_fails_on_reaching_until_the_next_attempt() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();

    fail_next_mock_dials_for_tests(1);
    connection.connect(verifying_target());
    assert_eq!(connection.connect_step.get_untracked(), None);
    assert_eq!(
        connection.failed_step.get_untracked(),
        Some(ConnectStep::Reaching)
    );

    connection.connect(verifying_target());
    assert_eq!(connection.failed_step.get_untracked(), None);
}

#[test]
fn a_rejected_token_fails_on_signing_in() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();

    let dial = step_next_mock_dial_for_tests();
    connection.connect(verifying_target());
    dial.advance();
    dial.advance();
    pump_to_step(&connection, ConnectStep::SigningIn);
    dial.reject_token();
    pump_to_settled(&connection);

    assert_eq!(connection.connect_step.get_untracked(), None);
    assert_eq!(
        connection.failed_step.get_untracked(),
        Some(ConnectStep::SigningIn)
    );
    assert!(!connection.connected.get_untracked());
}

#[test]
fn a_superseded_dial_never_writes_the_newer_attempts_step() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();

    let stale = step_next_mock_dial_for_tests();
    connection.connect(verifying_target());
    connection.disconnect();
    assert_eq!(connection.connect_step.get_untracked(), None);

    let newer = step_next_mock_dial_for_tests();
    connection.connect(verifying_target());
    newer.advance();
    newer.advance();
    pump_to_step(&connection, ConnectStep::SigningIn);

    stale.advance();
    let runtime = frust_reactive::ReactiveRuntime::get().expect("setup() installed the runtime");
    for _ in 0..FLUSH_ROUNDS {
        runtime.pump_local();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(
        connection.connect_step.get_untracked(),
        Some(ConnectStep::SigningIn),
        "the old dial's Verifying went nowhere"
    );

    drop(stale);
    for _ in 0..FLUSH_ROUNDS {
        runtime.pump_local();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(connection.failed_step.get_untracked(), None);
    assert!(connection.connecting.get_untracked());
}

#[test]
fn a_quiet_switch_reports_its_steps() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();
    connection.connect(mock_target());

    let dial = step_next_mock_dial_for_tests();
    connection.switch_to_quiet(verifying_target(), |_| {});
    assert_eq!(
        connection.connect_step.get_untracked(),
        Some(ConnectStep::Reaching)
    );
    dial.advance();
    pump_to_step(&connection, ConnectStep::Verifying);
    drop(dial);
    pump_to_settled(&connection);
    assert_eq!(
        connection.failed_step.get_untracked(),
        Some(ConnectStep::Verifying)
    );
}

#[test]
fn a_reconnect_reports_its_steps() {
    let _g = serial();
    let _ambient = setup();
    let connection = muxr::connection::provide_connection_controller();
    connection.connect(verifying_target());
    connection.mark_loaded();

    for succeed in [true, false] {
        let held = hold_next_mock_reconnect_for_tests();
        let done = Rc::new(std::cell::Cell::new(false));
        let (rebuilding, finished) = (Arc::clone(&connection), Rc::clone(&done));
        frust::spawn_local(async move {
            let _ = rebuilding.reconnect().await;
            finished.set(true);
        });
        pump_to_step(&connection, ConnectStep::Reaching);
        held.release(succeed);
        pump_connection("the reconnect to end", || done.get());

        assert_eq!(connection.connect_step.get_untracked(), None);
        assert_eq!(
            connection.failed_step.get_untracked(),
            (!succeed).then_some(ConnectStep::Reaching)
        );
    }
}

/// Distinct ages, so the list's order is the index order.
fn many_rows(count: usize) -> Vec<SavedServer> {
    (0..count)
        .map(|index| SavedServer {
            last_used_ms: epoch_millis() - 60_000 * index as i64,
            ..limit_row(
                &format!("many-{index}.example:50051"),
                &format!("Many {index}"),
                true,
            )
        })
        .collect()
}

#[test]
fn a_locked_keyring_shows_the_unlock_screen_on_every_size_and_no_form() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    for (size, tablet) in [
        (Size::new(390.0, 844.0), false),
        (FULL_TABLET, true),
        (COLLAPSED_TABLET, true),
        (WB_LANDSCAPE, true),
    ] {
        let harness = sized(size, || {
            Harness::mount_tiered(Tier::Pro, || {
                only_saved(many_rows(7));
            })
        });

        assert!(harness.field_values().is_empty(), "{size:?}: no form field");
        assert!(harness.shows_value(UNLOCK_HEADLINE), "{size:?}");
        let device = match (tablet, cfg!(target_os = "ios")) {
            (false, _) => "phone",
            (true, true) => "iPad",
            (true, false) => "tablet",
        };
        let line = format!("7 servers are saved on this {device}. Many 0 opens first.");
        assert!(
            harness.shows_value(&line),
            "{size:?}: {:?}",
            harness
                .root
                .semantics()
                .nodes
                .iter()
                .filter_map(|(_, node)| node.value().map(str::to_string))
                .collect::<Vec<_>>()
        );
        for label in ["Unlock 7 servers", ADD_A_SERVER_LABEL, RESET_ACTION] {
            assert!(
                harness
                    .center(
                        &|node: &Node| node.role() == Role::Button && node.label() == Some(label)
                    )
                    .is_some(),
                "{size:?}: {label}"
            );
        }
        assert_eq!(harness.shows_value("Many 4"), tablet, "{size:?}");
        assert!(
            !harness.shows_value("Many 5"),
            "{size:?}: five rows at most"
        );
        assert_eq!(harness.shows_value("+2 more"), tablet, "{size:?}");
    }
}

#[test]
fn the_form_stays_when_there_is_nothing_to_unlock() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    for rows in [Vec::new(), dock_rows(TrustMode::System)] {
        let unlocked = !rows.is_empty();
        let harness = Harness::mount_tiered(Tier::Pro, move || {
            only_saved(rows);
            if unlocked {
                expect_keyring().publish(Keyring::new());
            }
        });
        assert_eq!(harness.field_values().len(), 2);
        assert!(!harness.shows_value(UNLOCK_HEADLINE));
    }
}

#[test]
fn a_lock_brings_the_unlock_screen_back_over_a_dismissed_one() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = sized(TALL_TABLET, || {
        mount_dock(
            Tier::Pro,
            dock_rows(TrustMode::System),
            seed_both_in_the_vault,
        )
    });
    reach_the_form(&mut harness);
    harness.tap_node("the dock", button_labelled(UNLOCK_TWO));
    harness.pump_until("the dock's connect", |_| connected());
    harness.settle();

    expect_connection_controller().lock_and_disconnect(&expect_keyring());
    harness.settle();

    assert!(harness.field_values().is_empty());
    assert!(harness.shows_value(UNLOCK_HEADLINE));
}

#[test]
fn add_a_server_pushes_the_add_page_and_reset_still_confirms() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Pro,
        dock_rows(TrustMode::System),
        seed_both_in_the_vault,
    );
    let before = harness.nav.depth();

    harness.tap_node("the reset", button_labelled(RESET_ACTION));
    assert!(shows_text(&harness, RESET_TITLE));
    assert!(dock_credentials().vault_endpoints().is_some());
    harness.nav.pop();
    harness.flush();

    harness.tap_node("add a server", button_labelled(ADD_A_SERVER_LABEL));
    assert_eq!(harness.nav.depth(), before + 1);
    assert!(harness.shows_value(ADD_SERVER_HEADING));
    assert!(dock_credentials().prompts().is_empty());
}

#[test]
fn a_free_installs_add_a_server_still_raises_the_upgrade_sheet() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Free,
        vec![limit_row(DOCK_A, "Dock A", true)],
        seed_both_in_the_vault,
    );
    assert!(harness.shows_value("Dock A is saved on this phone."));

    harness.tap_node("add a server", button_labelled(ADD_A_SERVER_LABEL));
    harness.flush();

    assert!(
        shows_text(&harness, UPGRADE_TITLE),
        "{:?}",
        node_labels(&harness.root)
    );
}

/// The form's parts, top to bottom, as `(what, node)` predicates.
fn assert_form_order(harness: &Harness, size: Size) {
    let by_label = |label: &str| {
        let label = label.to_string();
        move |node: &Node| node.label() == Some(label.as_str())
    };
    let by_value = |value: &str| {
        let value = value.to_string();
        move |node: &Node| node.value() == Some(value.as_str())
    };
    let title = if size == PHONE {
        PHONE_TITLE
    } else {
        "Connect to server"
    };
    let parts = [
        harness.bounds("the heading", by_value(title)),
        harness.bounds("the QR button", qr_action),
        harness.bounds("the divider copy", by_value("or type it in")),
        harness.bounds("the address", |node| node.role() == Role::TextInput),
        harness.bounds("the token", |node| node.role() == Role::PasswordInput),
        harness.bounds("remember", |node| node.role() == Role::CheckBox),
        harness.bounds("the certificate row", by_label(&harness.certificate_row())),
        harness.bounds("the CTA", connect_cta),
    ];
    for pair in parts.windows(2) {
        assert!(
            pair[0].y1 <= pair[1].y0 + EPSILON,
            "{size:?}: out of order: {pair:?}"
        );
    }
    if size == PHONE {
        assert_eq!(
            count(harness, button_labelled(SCAN_TOKEN_LABEL)),
            0,
            "the pairing scan already covers the token"
        );
    } else {
        let scan = harness.bounds("the token scan", by_label(SCAN_TOKEN_LABEL));
        let token = parts[4];
        assert!(
            scan.x0 >= token.x1 && scan.y0 < token.y1 && scan.y1 > token.y0,
            "{size:?}: the scan button sits beside the token field: {scan:?} vs {token:?}"
        );
    }
    // The tablet keeps Settings in its strip; only the phone form ends on it.
    if size == PHONE {
        let cta = parts[parts.len() - 1];
        let foot = harness.bounds("getting started or settings", gear_button);
        assert!(
            cta.y1 <= foot.y0 + EPSILON,
            "{size:?}: out of order: {cta:?} then {foot:?}"
        );
    }
}

#[test]
fn the_form_reads_in_the_same_order_on_phone_and_tablet() {
    let _g = serial();
    let _ambient = setup();
    for size in [PHONE, TALL_TABLET, FULL_TABLET] {
        let harness = sized(size, Harness::mount);
        assert_eq!(
            harness.certificate_row(),
            format!("{CERTIFICATE_PREFIX}{SYSTEM_TRUST}"),
            "{size:?}"
        );
        assert!(
            harness.trust_rows().is_empty(),
            "{size:?}: no radios inline"
        );
        assert_form_order(&harness, size);
    }
}

#[derive(Default)]
struct GlyphIds(Vec<u32>);

impl PaintScene for GlyphIds {
    fn fill_rect(&mut self, _origin: Point, _size: Size, _color: Color) {}
    fn draw_text(&mut self, _origin: Point, _text: &str) {}
    fn draw_glyph_run(&mut self, run: GlyphRun) {
        self.0.extend(run.glyphs.iter().map(|glyph| glyph.id));
    }
}

/// Whether the settled page draws `text`, for copy no semantics node carries.
fn paints(harness: &mut Harness, text: &str, style: &TextStyle) -> bool {
    let mut scene = GlyphIds::default();
    harness.root.paint(&mut scene, FrameTime::ZERO);
    let wanted: Vec<u32> = TextContext::new()
        .layout(text, style, None)
        .to_scene_runs(Point::ZERO)
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| glyph.id))
        .collect();
    assert_eq!(wanted.len(), text.chars().count());
    scene.0.windows(wanted.len()).any(|run| run == wanted)
}

const PHONE_WORDS: [&str; 5] = [
    PHONE_TITLE,
    PHONE_LINE,
    "or type it in",
    PHONE_ADDRESS_LABEL,
    PHONE_TOKEN_LABEL,
];

#[test]
fn the_phone_first_run_reads_top_to_bottom_in_its_own_words() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    let value = |text: &'static str| {
        harness.bounds(text, move |node| {
            node.role() != Role::TextInput && node.value() == Some(text)
        })
    };
    let scan = harness.bounds("the scan", button_labelled(PHONE_QR_LABEL));
    let address = harness.bounds("the address", |node| node.role() == Role::TextInput);
    let token = harness.bounds("the token", |node| node.role() == Role::PasswordInput);
    let remember = harness.bounds("remember", |node| {
        node.role() == Role::CheckBox && node.label() == Some("Remember for 4 weeks")
    });
    let row = harness.bounds("the certificate row", button_labelled(CERTIFICATE_ROW));
    let connect = harness.bounds("connect", button_labelled(CONNECT_LABEL));
    let foot = harness.bounds("app settings", gear_button);
    let parts = [
        value(PHONE_WORDS[0]),
        value(PHONE_WORDS[1]),
        scan,
        value(PHONE_WORDS[2]),
        value(PHONE_WORDS[3]),
        address,
        value(PHONE_WORDS[4]),
        token,
        remember,
        row,
        connect,
        foot,
    ];
    for pair in parts.windows(2) {
        assert!(pair[0].y1 <= pair[1].y0 + EPSILON, "out of order: {pair:?}");
    }
    for (what, part, height) in [
        ("scan", scan, 52.0),
        ("address", address, 48.0),
        ("token", token, 48.0),
        ("certificate", row, 44.0),
        ("connect", connect, 52.0),
    ] {
        assert!((part.height() - height).abs() < EPSILON, "{what}: {part:?}");
        assert!(
            (part.x0 - LAYER_PAD_X).abs() < EPSILON
                && (part.x1 - (PHONE.width - LAYER_PAD_X)).abs() < EPSILON,
            "{what} spans the page inside its side padding: {part:?}"
        );
    }
    assert!((parts[0].x0 - LAYER_PAD_X).abs() < EPSILON, "left-aligned");
    assert!(PHONE.height - foot.y1 < 8.0, "at the page's foot: {foot:?}");
    for (above, below) in [(address, parts[6]), (row, connect)] {
        assert!((below.y0 - above.y1 - 16.0).abs() < EPSILON, "16 apart");
    }
    assert_eq!(CONNECT_LABEL, "Connect");
    assert_eq!(PHONE_TOKEN_PLACEHOLDER, "Paste a token");
    let label = frust_glyph::baseline().type_scale.label_small.clone();
    for (word, style) in [("Change", label), (PHONE_TOKEN_PLACEHOLDER, field_style())] {
        assert!(paints(&mut harness, word, &style), "{word:?} is painted");
    }
    for old in [
        QR_LABEL,
        "SERVER URL",
        SPLASH_CONNECT_LABEL,
        "Connect to server",
        SUBTITLE,
        SCAN_TOKEN_LABEL,
    ] {
        assert!(!shows_text(&harness, old), "{old:?} is gone from the phone");
    }
}

#[test]
fn the_phone_add_page_keeps_its_heading_over_the_same_form() {
    let _g = serial();
    let _ambient = setup();
    let harness = sized(PHONE, || Harness::mount_add_page(Tier::Pro, || {}));

    for word in [ADD_SERVER_HEADING, ADD_SERVER_SUBTITLE]
        .iter()
        .chain(&PHONE_WORDS[2..])
    {
        assert!(harness.shows_value(word), "{word:?}");
    }
    let heading = harness.bounds("the heading", |node| {
        node.value() == Some(ADD_SERVER_HEADING)
    });
    assert!((heading.x0 - LAYER_PAD_X).abs() < EPSILON, "{heading:?}");
    for old in [QR_LABEL, "SERVER URL", SPLASH_CONNECT_LABEL] {
        assert!(!shows_text(&harness, old), "{old:?}");
    }
}

#[test]
fn a_tablet_keeps_the_connect_cards_words() {
    let _g = serial();
    let _ambient = setup();
    for size in [TALL_TABLET, FULL_TABLET] {
        let harness = sized(size, Harness::mount);
        for word in [
            "Connect to server",
            SUBTITLE,
            QR_LABEL,
            "or type it in",
            "SERVER URL",
            "LOGIN TOKEN",
            SCAN_TOKEN_LABEL,
            "Remember for 4 weeks",
            "Certificate: Public domain (CA)",
            WB_CONNECT_LABEL,
        ] {
            assert!(shows_text(&harness, word), "{size:?}: {word:?}");
        }
        for phone in [PHONE_TITLE, PHONE_LINE, PHONE_QR_LABEL, PHONE_ADDRESS_LABEL] {
            assert!(!shows_text(&harness, phone), "{size:?}: {phone:?}");
        }
    }
}

#[test]
fn the_phone_remember_row_toggles_once_from_the_box_and_from_the_empty_end() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    let check = harness.bounds("remember", |node| node.role() == Role::CheckBox);
    let middle = (check.y0 + check.y1) / 2.0;

    for (x, y) in [
        (check.x0 + 4.0, middle),
        (PHONE.width - LAYER_PAD_X - 4.0, middle),
        (check.x0 + 4.0, middle - 20.0),
    ] {
        let before = harness.remember_on();
        harness.tap(Point::new(x, y));
        harness.settle();
        assert_eq!(harness.remember_on(), !before, "({x}, {y})");
    }
}

#[test]
fn the_phone_scan_button_opens_the_scanner() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    let before = harness.nav.depth();

    harness.tap_node("the scan", button_labelled(PHONE_QR_LABEL));
    harness.settle();

    assert_eq!(harness.nav.depth(), before + 1);
}

#[test]
fn the_token_scan_button_opens_the_scanner() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, Harness::mount);
    let before = harness.nav.depth();

    harness.tap_node("the token scan", button_labelled(SCAN_TOKEN_LABEL));
    harness.settle();

    assert_eq!(harness.nav.depth(), before + 1);
}

#[test]
fn the_certificate_sheet_explains_each_mode_and_shows_a_pin_it_will_not_take() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, Harness::mount);

    harness.open_certificate_sheet();
    for mode in [TrustMode::System, TrustMode::NoVerification] {
        assert!(shows_text(&harness, trust_option_line(mode)), "{mode:?}");
    }
    assert!(!shows_text(&harness, trust_option_line(TrustMode::Pinned)));

    let mut harness = sized(TALL_TABLET, Harness::mount);
    harness.tap_node("the pinned saved-server row", saved_row_at(PINNED_ENDPOINT));
    harness.open_certificate_sheet();
    assert_eq!(
        harness.trust_rows(),
        [SYSTEM_TRUST, INSECURE_TRUST, PINNED_TRUST]
    );
    assert!(shows_text(&harness, trust_option_line(TrustMode::Pinned)));
    let depth = harness.nav.depth();
    harness.tap_node("the pinned row", |node| {
        node.role() == Role::RadioButton && node.label() == Some(PINNED_TRUST)
    });
    assert_eq!(harness.nav.depth(), depth, "a pin is not a pick");
    assert!(harness.trust_selected(PINNED_TRUST));
}

const COULD_NOT_CONNECT: &str = "Couldn't connect to fresh.example:50051";
const COULD_NOT_REACH: &str = "Couldn't reach fresh.example:50051";
const COULD_NOT_VERIFY: &str = "Couldn't verify fresh.example";
const COULD_NOT_SIGN_IN: &str = "Couldn't sign in to fresh.example";
const SIGN_IN_REFUSED: &str = "Sign-in was refused";
const CHECK_ADDRESS: &str = "Check the address, and that this device can see the server.";
const CHECK_ADDRESS_OR_CERTIFICATE: &str = "Check the address, and that this device can see the \
     server. If both are right, the certificate may not have been accepted: see Certificate above.";
const CANCEL: &str = "Cancel";

fn step_reads(harness: &mut Harness, rows: &[&str]) {
    let spoken = |harness: &Harness| {
        node_labels(&harness.root)
            .into_iter()
            .filter(|label| {
                [": done", ": in progress", ": waiting"]
                    .iter()
                    .any(|state| label.ends_with(state))
            })
            .collect::<Vec<_>>()
    };
    harness.pump_until(&format!("{rows:?}"), |harness| spoken(harness) == rows);
}

/// Fills the address and presses the CTA.
fn dial_from_the_form(harness: &mut Harness) {
    type_url(harness, UNKNOWN_URL);
    app_toasts().clear();
    harness.tap_node("the connect CTA", connect_cta);
}

#[test]
fn the_connecting_screen_walks_the_steps_and_cancel_aborts_the_dial() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    let dial = step_next_mock_dial_for_tests();

    dial_from_the_form(&mut harness);

    assert!(shows_text(&harness, "Connecting to fresh.example"));
    assert!(harness.field_values().is_empty(), "the form is replaced");
    step_reads(
        &mut harness,
        &[
            "Reached the server: in progress",
            "Certificate verified: waiting",
            "Signing in: waiting",
            "Loading sessions: waiting",
        ],
    );
    dial.advance();
    step_reads(
        &mut harness,
        &[
            "Reached the server: done",
            "Certificate verified: in progress",
            "Signing in: waiting",
            "Loading sessions: waiting",
        ],
    );
    dial.advance();
    step_reads(
        &mut harness,
        &[
            "Reached the server: done",
            "Certificate verified: done",
            "Signing in: in progress",
            "Loading sessions: waiting",
        ],
    );

    harness.tap_node("Cancel", button_labelled(CANCEL));

    let connection = expect_connection_controller();
    assert!(!connection.connecting.get_untracked());
    assert!(!connected());
    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(UNKNOWN_URL),
        "the form is back as it was left"
    );
    assert_eq!(count(&harness, connect_cta), 1, "with no failure on it");
}

#[test]
fn a_no_verification_connect_has_no_certificate_step() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    harness.choose_trust(INSECURE_TRUST);
    let _dial = step_next_mock_dial_for_tests();

    dial_from_the_form(&mut harness);

    step_reads(
        &mut harness,
        &[
            "Reached the server: in progress",
            "Signing in: waiting",
            "Loading sessions: waiting",
        ],
    );
}

#[test]
fn each_failed_step_returns_to_the_form_with_its_own_notice_and_try_again() {
    let _g = serial();
    let _ambient = setup();
    for (advances, title, detail) in [
        (0, COULD_NOT_CONNECT, CHECK_ADDRESS_OR_CERTIFICATE),
        (1, COULD_NOT_VERIFY, "The certificate was not accepted."),
        (2, SIGN_IN_REFUSED, "Check the token."),
    ] {
        let mut harness = sized(PHONE, Harness::mount);
        let dial = step_next_mock_dial_for_tests();
        dial_from_the_form(&mut harness);
        for _ in 0..advances {
            dial.advance();
        }
        dial.reject_token();
        harness.pump_until(title, |harness| shows_text(harness, title));

        assert!(shows_text(&harness, detail), "{title}");
        assert!(app_toasts().pending().is_empty(), "{title}: inline only");
        assert_eq!(count(&harness, connect_cta), 0, "{title}");
        let notice = harness.bounds(title, |node| node.value() == Some(title));
        let retry = harness.bounds("Try again", button_labelled(TRY_AGAIN));
        assert!(notice.y1 <= retry.y0, "{title}: above the button");

        harness.tap_node("Try again", button_labelled(TRY_AGAIN));
        harness.pump_until("the retry", |_| connected());
    }
}

#[test]
fn a_dropped_sign_in_is_not_reported_as_a_refused_token() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    let dial = step_next_mock_dial_for_tests();
    dial_from_the_form(&mut harness);
    dial.advance();
    dial.advance();
    drop(dial);
    harness.pump_until(COULD_NOT_SIGN_IN, |harness| {
        shows_text(harness, COULD_NOT_SIGN_IN)
    });

    assert!(shows_text(
        &harness,
        "The connection dropped or the server did not answer. Try again."
    ));
    assert!(!shows_text(&harness, SIGN_IN_REFUSED));
    assert_eq!(count(&harness, button_labelled(TRY_AGAIN)), 1);
}

#[test]
fn a_failed_no_verification_dial_says_nothing_of_the_certificate() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    harness.choose_trust(INSECURE_TRUST);
    fail_next_mock_dials_for_tests(1);

    dial_from_the_form(&mut harness);
    harness.pump_until(COULD_NOT_REACH, |harness| {
        shows_text(harness, COULD_NOT_REACH)
    });

    assert!(shows_text(&harness, CHECK_ADDRESS));
    assert!(!shows_text(&harness, COULD_NOT_CONNECT));
}

#[test]
fn a_pinned_server_with_no_pin_could_not_be_verified() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(TALL_TABLET, || {
        mount_limited(
            Tier::Pro,
            vec![SavedServer {
                trust_mode: TrustMode::Pinned,
                fingerprint: None,
                ..limit_row(UNKNOWN_URL, "Unpinned", false)
            }],
        )
    });
    harness.tap_node("the unpinned row", saved_row_at(UNKNOWN_URL));
    app_toasts().clear();

    harness.tap_node("the connect CTA", connect_cta);
    harness.pump_until(COULD_NOT_VERIFY, |harness| {
        shows_text(harness, COULD_NOT_VERIFY)
    });

    assert!(shows_text(&harness, "The certificate was not accepted."));
    assert!(!connected());
    assert!(app_toasts().pending().is_empty(), "inline only");
}

#[test]
fn a_pending_verifying_dial_has_not_reached_the_server_yet() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);
    let _held = hold_next_mock_dials_for_tests(1);

    dial_from_the_form(&mut harness);

    step_reads(
        &mut harness,
        &[
            "Reached the server: in progress",
            "Certificate verified: waiting",
            "Signing in: waiting",
            "Loading sessions: waiting",
        ],
    );
}

#[test]
fn an_unlock_and_connect_shows_the_steps_and_cancel_leaves_the_server_in_the_form() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Pro,
        dock_rows(TrustMode::System),
        seed_both_in_the_vault,
    );
    let _dial = step_next_mock_dial_for_tests();

    harness.tap_node("the unlock button", button_labelled(UNLOCK_TWO));
    harness.pump_until("the connecting screen", |harness| {
        shows_text(harness, "Connecting to dock-a.example")
    });
    harness.tap_node("Cancel", button_labelled(CANCEL));

    assert!(!connected());
    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(DOCK_A)
    );
}

#[test]
fn try_again_after_a_failed_unlock_connect_dials_the_saved_server_without_a_prompt() {
    let _g = serial();
    let _ambient = setup();
    let _bio = Biometrics::available();
    let mut harness = mount_dock(
        Tier::Pro,
        dock_rows(TrustMode::System),
        seed_both_in_the_vault,
    );
    fail_next_mock_dials_for_tests(1);

    harness.tap_node("the unlock button", button_labelled(UNLOCK_TWO));
    let title = "Couldn't connect to dock-a.example:50051";
    harness.pump_until(title, |harness| shows_text(harness, title));
    assert_eq!(
        harness.field_values().first().map(String::as_str),
        Some(DOCK_A)
    );

    harness.tap_node("Try again", button_labelled(TRY_AGAIN));
    harness.pump_until("the retry", |_| connected());

    assert_eq!(dock_credentials().prompts().len(), 1);
}

#[test]
fn a_failure_from_another_dial_leaves_no_notice_on_the_form() {
    let _g = serial();
    let _ambient = setup();
    let mut harness = sized(PHONE, Harness::mount);

    fail_next_mock_dials_for_tests(1);
    expect_connection_controller().connect(verifying_target());
    harness.settle();

    assert_eq!(count(&harness, connect_cta), 1);
    assert_eq!(count(&harness, button_labelled(TRY_AGAIN)), 0);
}
