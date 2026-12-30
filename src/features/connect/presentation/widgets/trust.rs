//! The remember checkbox, the certificate row and the sheet its "Change" opens.

use std::rc::Rc;
use std::sync::Arc;

use frust::{
    Align, Alignment, CrossAxisAlignment, EdgeInsets, GestureDetector, Get, NavigatorController,
    Padding, SizedBox, Theme, View, any, checkbox, colored_box, column, flexible, icon, icons,
    inflexible, stack, text,
};
use frust_glyph::{BadgeVariant, badge, glyph_list_row, radio};

use super::super::controller::ConnectController;
use super::keyring_dock::{mono, press_target};
use super::{Live, backed, block_column, centered_row, h_gap, v_gap};
use crate::AppState;
use crate::connection::TrustMode;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::sheet::{SheetHandle, show_scroll_sheet};
use crate::ui::spacing;

const RADIO_PAD_Y: f64 = 9.0;
const RADIO_RING: f64 = 16.0;

/// A conservative floor, cosmetic only. The mock pins this row at ~34px, below the 44px
/// platform floor the app's other full-bleed targets clear.
const ROW_PRESS_FLOOR: f64 = 2.0 * RADIO_PAD_Y + RADIO_RING;

const PHONE_ROW: f64 = 44.0;
const PHONE_BOX: f64 = 18.0;
const PHONE_REMEMBER_TEXT: f32 = 14.0;
const PHONE_CERTIFICATE_TEXT: f32 = 13.0;
const PHONE_CHEVRON: f64 = 16.0;
const PHONE_WASH_RADIUS: f64 = 8.0;

const REMEMBER_LABEL: &str = "Remember for 4 weeks";
pub const CERTIFICATE_TITLE: &str = "Certificate";
const CHANGE_LABEL: &str = "Change";

const TRUST_OPTIONS: [TrustMode; 2] = [TrustMode::System, TrustMode::NoVerification];

/// The splash's checkbox; it acts on nothing.
pub(super) fn remember_row<S: 'static>(colors: &Palette) -> impl View<S> + use<S> {
    let check = checkbox::<S, _>(true, REMEMBER_LABEL, |_state: &mut S, _requested: bool| {});
    backed(block_column::<S, _>((check,)), colors)
}

pub(super) fn phone_remember_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: &Live,
) -> impl View<S> + use<S> {
    let toggle: Rc<dyn Fn()> = {
        let controller = Arc::clone(&live.controller);
        Rc::new(move || controller.toggle_remember())
    };
    let on_row = Rc::clone(&toggle);
    // Controlled: the box never self-applies; the controller's flip is the source of truth.
    let check = checkbox::<S, _>(
        live.controller.remember.get(),
        REMEMBER_LABEL,
        move |_state: &mut S, _requested: bool| toggle(),
    )
    .label_style(mono(theme, PHONE_REMEMBER_TEXT, colors.fg))
    .box_size(PHONE_BOX);
    let content = Align(Alignment { x: -1.0, y: 0.0 }, check);
    SizedBox::<S>(None, Some(PHONE_ROW)).child(full_row_press(
        content,
        PHONE_ROW,
        move |_state: &mut S| on_row(),
    ))
}

/// The current posture in one row; the choice lives in the sheet.
pub fn certificate_row<S: 'static>(colors: &Palette, live: Option<&Live>) -> impl View<S> + use<S> {
    let selected = live.map_or(TrustMode::System, |live| live.controller.trust_mode.get());
    let mut row = glyph_list_row::<S>(certificate_label(selected))
        .meta(CHANGE_LABEL)
        .chevron(true)
        .divider(false);
    if let Some(live) = live {
        let open = Rc::clone(&live.on_certificate);
        row = row.on_press(move |_state: &mut S| open());
    }
    backed(row, colors)
}

/// The same row as one muted line with no surface of its own, flush with the fields' edges.
pub(super) fn phone_certificate_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    live: &Live,
) -> impl View<S> + use<S> {
    let label = certificate_label(live.controller.trust_mode.get());
    let open = Rc::clone(&live.on_certificate);
    let style = mono(theme, PHONE_CERTIFICATE_TEXT, colors.fg_muted);
    let line = centered_row::<S>(vec![
        flexible(1, text(label.clone()).style(style.clone())),
        inflexible(h_gap::<S>(spacing::MD)),
        inflexible(text(CHANGE_LABEL).style(style)),
        inflexible(
            icon(icons::CHEVRON_RIGHT)
                .size(PHONE_CHEVRON)
                .color(colors.fg_muted),
        ),
    ]);
    SizedBox::<S>(None, Some(PHONE_ROW)).child(press_target(
        line,
        label,
        PHONE_WASH_RADIUS,
        colors.fg_muted,
        Some(Rc::new(move |_state: &mut S| open())),
    ))
}

pub fn certificate_label(mode: TrustMode) -> String {
    format!("{CERTIFICATE_TITLE}: {}", trust_option_label(mode))
}

pub(crate) fn open_certificate_sheet(
    overlays: &NavigatorController<AppState>,
    controller: &Arc<ConnectController>,
) {
    let controller = Arc::clone(controller);
    show_scroll_sheet(overlays, move |sheet| {
        certificate_body(sheet.clone(), &controller)
    });
}

/// `Pinned` arrives with what pinned it, so it is listed only while it is the posture and takes
/// no pick.
fn certificate_body(
    sheet: SheetHandle,
    controller: &Arc<ConnectController>,
) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let selected = controller.trust_mode.get();
    let mut rows = vec![any(
        text(CERTIFICATE_TITLE).style(inked(&theme.type_scale.title_small, colors.fg))
    )];
    let pinned = (selected == TrustMode::Pinned).then_some(TrustMode::Pinned);
    for mode in TRUST_OPTIONS.into_iter().chain(pinned) {
        let pick: Rc<dyn Fn()> = if mode == TrustMode::Pinned {
            Rc::new(|| {})
        } else {
            let controller = Arc::clone(controller);
            let sheet = sheet.clone();
            Rc::new(move || {
                controller.select_trust_mode(mode);
                sheet.close();
            })
        };
        rows.push(any(v_gap::<AppState>(spacing::SM)));
        rows.push(any(trust_row(
            &theme,
            &colors,
            mode,
            selected == mode,
            pick,
        )));
    }
    column()
        .children(rows)
        .cross_axis(CrossAxisAlignment::Stretch)
}

/// Kept total so a fourth posture cannot be added without naming it.
fn trust_option_label(mode: TrustMode) -> &'static str {
    match mode {
        TrustMode::System => "Public domain (CA)",
        TrustMode::NoVerification => "Trust anyway",
        TrustMode::Pinned => "Pinned certificate",
    }
}

pub fn trust_option_line(mode: TrustMode) -> &'static str {
    match mode {
        TrustMode::System => "For a real domain name. The server is verified.",
        TrustMode::NoVerification => {
            "For a bare IP or a self-signed certificate. The server is not verified."
        }
        TrustMode::Pinned => "Set by QR pairing. Only that exact server is accepted.",
    }
}

fn trust_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    mode: TrustMode,
    selected: bool,
    pick: Rc<dyn Fn()>,
) -> impl View<S> + use<S> {
    let on_radio = Rc::clone(&pick);
    let option =
        radio::<S, _>(selected, move |_state: &mut S| on_radio()).label(trust_option_label(mode));
    let mut items = vec![flexible(1, option)];
    // `BadgeVariant::Warning` paints no border where the mock's chip asks for one.
    if mode == TrustMode::NoVerification {
        items.push(inflexible(h_gap::<S>(spacing::MD)));
        items.push(inflexible(badge("insecure", BadgeVariant::Warning)));
    }
    let content = Padding(
        EdgeInsets::symmetric(0.0, RADIO_PAD_Y),
        centered_row::<S>(items),
    );
    let on_row = Rc::clone(&pick);
    let line =
        text(trust_option_line(mode)).style(inked(&theme.type_scale.body_small, colors.fg_muted));
    block_column::<S, _>((
        full_row_press(content, ROW_PRESS_FLOOR, move |_state: &mut S| on_row()),
        GestureDetector(line).on_tap(move |_state: &mut S| pick()),
    ))
}

/// Not a `GestureDetector` around `content`: it fires its own `on_tap` whatever the child
/// returns, double-firing on `radio`'s bounds. `content` and an invisible background are
/// [`Stack`] siblings instead, so exactly one fires.
fn full_row_press<S: 'static>(
    content: impl View<S>,
    height: f64,
    on_tap: impl Fn(&mut S) + 'static,
) -> impl View<S> {
    let background = GestureDetector(colored_box::<S>().size(f64::INFINITY, height)).on_tap(on_tap);
    stack().child(background).child(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use frust::AnyView;

    const ALL_TRUST_MODES: [TrustMode; 3] = [
        TrustMode::System,
        TrustMode::NoVerification,
        TrustMode::Pinned,
    ];

    #[test]
    fn every_trust_mode_has_its_own_option_label_and_line() {
        for text_of in [trust_option_label, trust_option_line] {
            let mut texts: Vec<&str> = ALL_TRUST_MODES.iter().copied().map(text_of).collect();
            texts.sort_unstable();
            texts.dedup();
            assert_eq!(texts.len(), ALL_TRUST_MODES.len());
        }
    }

    #[test]
    fn the_sheet_offers_the_two_manual_postures_and_never_pinned_as_a_choice() {
        assert_eq!(TRUST_OPTIONS.len(), 2);
        assert!(
            !TRUST_OPTIONS.contains(&TrustMode::Pinned),
            "pinned is not a manual choice"
        );
        assert_eq!(trust_option_label(TRUST_OPTIONS[0]), "Public domain (CA)");
        assert_eq!(trust_option_label(TRUST_OPTIONS[1]), "Trust anyway");
    }

    mod full_row_press_mechanism {
        use super::*;
        use frust_core::{InputEvent, PointerButton, PointerEvent, PointerPhase, RenderRoot};
        use kurbo::{Point, Size};

        #[derive(Default)]
        struct Counts {
            radio: u32,
            background: u32,
        }

        // A labelless `radio` wrapped by `full_row_press`: a naive nested detector double-fires.
        fn logic(_state: &mut Counts) -> AnyView<Counts> // erasure: keep stored view table/registry
        {
            let radio_view = radio::<Counts, _>(false, |state: &mut Counts| {
                state.radio += 1;
            });
            any(full_row_press(
                radio_view,
                ROW_PRESS_FLOOR,
                |state: &mut Counts| {
                    state.background += 1;
                },
            ))
        }

        fn dispatch(
            root: &mut RenderRoot<Counts, AnyView<Counts>>,
            state: &mut Counts,
            phase: PointerPhase,
            x: f64,
            y: f64,
        ) {
            root.event(
                state,
                &InputEvent::Pointer(PointerEvent {
                    phase,
                    position: Point::new(x, y),
                    button: PointerButton::Primary,
                }),
            );
        }

        fn tap(root: &mut RenderRoot<Counts, AnyView<Counts>>, state: &mut Counts, x: f64, y: f64) {
            dispatch(root, state, PointerPhase::Down, x, y);
            dispatch(root, state, PointerPhase::Up, x, y);
        }

        #[test]
        fn radio_and_background_never_both_fire_for_the_same_tap() {
            let mut root: RenderRoot<Counts, AnyView<Counts>> = RenderRoot::new();
            let mut state = Counts::default();
            root.rebuild(&mut logic, &mut state);
            root.layout(Size::new(400.0, 200.0));

            tap(&mut root, &mut state, 4.0, 4.0);
            assert_eq!(state.radio, 1, "a tap on the ring fires radio exactly once");
            assert_eq!(state.background, 0, "…never also the background");

            tap(&mut root, &mut state, 300.0, 4.0);
            assert_eq!(state.radio, 1, "the off-radio tap must not reach radio");
            assert_eq!(state.background, 1, "…and fires the background once");
        }
    }
}
