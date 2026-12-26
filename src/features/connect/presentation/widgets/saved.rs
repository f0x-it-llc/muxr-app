//! The workbench saved-server card, closed by the unlock dock. A row tap does nothing unless the
//! device has no biometric gate; then each row keeps its own tap-to-unlock.

use std::rc::Rc;

use frust::authoring::text::FontWeight;
use frust::authoring::{Role, Size};
use frust::{
    Align, Alignment, AnyView, EdgeInsets, Either, Get, Padding, SizedBox, Theme, View, any,
    colored_box, container, flexible, icon, icons, inflexible, stack, text,
};
use frust_glyph::{BadgeVariant, badge};

use super::super::controller::DockState;
use super::keyring_dock::{DockActions, DockLook, keyring_dock, mono, press_target, reset_link};
use super::pairing::READ_ONLY_CHIP;
use super::pro_gate::row_is_locked;
use super::{Live, block_column, centered_row, h_gap};
use crate::connection::TrustMode;
use crate::features::connect::di::{expect_keyring, saved_servers};
use crate::features::connect::domain::entities::SavedServer;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

const DELETE_TARGET: f64 = 44.0;

pub const NO_SAVED_SERVERS: &str = "no saved servers";
pub const PRO_TAG: &str = "pro";

fn dock<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    servers: &[SavedServer],
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let state = live.map_or(DockState::Idle, |live| live.controller.dock_state());
    let actions = live.map(|live| DockActions {
        on_unlock: Rc::clone(&live.on_unlock),
        on_reset: Rc::clone(&live.on_reset_credentials),
    });
    keyring_dock(
        theme,
        colors,
        servers,
        &state,
        actions.as_ref(),
        DockLook::Workbench,
    )
}

fn trust_meta_label(mode: TrustMode) -> &'static str {
    match mode {
        TrustMode::System => "system TLS",
        // Not "first-use TLS": this posture implements no such mechanism.
        TrustMode::NoVerification => "no-verification TLS",
        TrustMode::Pinned => "pinned TLS",
    }
}

/// The row tap exists only on a device with no biometric gate, where each row keeps its own tap-to-unlock.
fn row_tap(live: Option<&Live>) -> Option<Rc<dyn Fn(usize)>> {
    live.filter(|live| !live.controller.biometrics_available())
        .map(|live| Rc::clone(&live.on_saved_tap))
}

/// The splash has no entitlement to judge by, so it paints none.
fn locked(server: &SavedServer, servers: &[SavedServer], live: Option<&Live>) -> bool {
    live.is_some_and(|live| row_is_locked(server, servers, live.controller.entitlement()))
}

const CARD_PAD: f64 = 14.0;
const CARD_GAP: f64 = 6.0;
const CARD_RADIUS: f64 = 14.0;
const ROW_HEIGHT: f64 = 44.0;
const ROW_RADIUS: f64 = 8.0;
const ROW_GAP: f64 = spacing::MD;
const INITIAL_WIDTH: f64 = 14.0;
const HEADER_TEXT: f32 = 10.0;
const HEADER_TRACKING: f32 = 1.2;
const INITIAL_TEXT: f32 = 13.0;
const LABEL_TEXT: f32 = 13.0;
const META_TEXT: f32 = 10.5;
const PILL_RADIUS: f64 = 4.0;
const STAGE_MARK: f64 = 13.0;
pub const KEYRING_LOCKED: &str = "locked";
pub const KEYRING_UNLOCKED: &str = "unlocked";

/// The workbench's saved-servers card: one compact row per server, the unlock button while a
/// row holds a credential, and the reset link.
pub fn workbench_saved_card<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    servers: &[SavedServer],
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let mut children: Vec<AnyView<S>> = vec![any(workbench_saved_header::<S>(
        theme, colors, servers, live,
    ))];
    if servers.is_empty() {
        children.push(any(text(NO_SAVED_SERVERS).style(mono(
            theme,
            LABEL_TEXT,
            colors.fg_muted,
        ))));
    }
    for (index, server) in servers.iter().enumerate() {
        children.push(any(workbench_saved_row(
            theme, colors, server, servers, index, live,
        )));
    }
    if servers.iter().any(|server| server.has_credential) {
        children.push(any(dock(theme, colors, servers, live)));
    }
    if !servers.is_empty() {
        let on_reset = live.map(|live| Rc::clone(&live.on_reset_credentials));
        children.push(any(reset_link(theme, colors, on_reset)));
    }
    container(Padding(
        EdgeInsets::all(CARD_PAD),
        block_column::<S, _>(children).gap(CARD_GAP),
    ))
    .fill(colors.surface)
    .radius(CARD_RADIUS)
    .border(colors.hairline, HAIRLINE)
}

/// Nothing is unlocked at a cold start, so the splash (no `live`) reads locked whenever a row holds a credential.
fn keyring_state(servers: &[SavedServer], live: Option<&Live>) -> Option<&'static str> {
    if !servers.iter().any(|server| server.has_credential) {
        return None;
    }
    let unlocked = live.is_some_and(|_| expect_keyring().unlocked.get());
    Some(if unlocked {
        KEYRING_UNLOCKED
    } else {
        KEYRING_LOCKED
    })
}

fn workbench_saved_header<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    servers: &[SavedServer],
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let style = mono(theme, HEADER_TEXT, colors.fg_dim).with_letter_spacing(HEADER_TRACKING);
    let mut items = vec![
        inflexible(text("SAVED SERVERS").style(style.clone())),
        flexible(1, h_gap::<S>(spacing::SM)),
    ];
    if let Some(state) = keyring_state(servers, live) {
        items.push(inflexible(text(state).style(mono(
            theme,
            HEADER_TEXT,
            colors.fg_dim,
        ))));
    }
    centered_row::<S>(items)
}

/// The tap target lies under the row's content, so the delete button above it keeps its own
/// press and the chips keep their semantics.
fn workbench_saved_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    server: &SavedServer,
    servers: &[SavedServer],
    index: usize,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let initial: String = server
        .label
        .chars()
        .chain(server.host.chars())
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    let on_press = row_tap(live)
        .map(|on_tap| Rc::new(move |_state: &mut S| on_tap(index)) as Rc<dyn Fn(&mut S)>);
    let role = if on_press.is_some() {
        Role::Button
    } else {
        Role::ListItem
    };
    let background = press_target(
        SizedBox::<S>(None, Some(ROW_HEIGHT))
            .child(colored_box::<S>().size(f64::INFINITY, ROW_HEIGHT)),
        server.label.clone(),
        ROW_RADIUS,
        colors.fg_muted,
        on_press,
    )
    .role(role);
    let bold = mono(theme, INITIAL_TEXT, colors.fg).with_weight(FontWeight::BOLD);
    let mut items = vec![
        inflexible(h_gap::<S>(spacing::BASE)),
        inflexible(SizedBox::<S>(Some(INITIAL_WIDTH), None).child(text(initial).style(bold))),
        inflexible(h_gap::<S>(ROW_GAP)),
        flexible(
            1,
            text(server.label.clone()).style(mono(theme, LABEL_TEXT, colors.fg)),
        ),
    ];
    if server.read_only {
        items.push(inflexible(badge(READ_ONLY_CHIP, BadgeVariant::Neutral)));
        items.push(inflexible(h_gap::<S>(ROW_GAP)));
    }
    if locked(server, servers, live) {
        items.push(inflexible(pro_pill::<S>(theme, colors)));
        items.push(inflexible(h_gap::<S>(ROW_GAP)));
    }
    items.push(inflexible(
        text(trust_meta_label(server.trust_mode)).style(mono(theme, META_TEXT, colors.fg_muted)),
    ));
    if server.has_credential {
        items.push(inflexible(h_gap::<S>(spacing::SM)));
        items.push(inflexible(
            icon(icons::LOCK).size(STAGE_MARK).color(colors.fg_muted),
        ));
    }
    items.push(inflexible(delete_affordance(colors, server, index, live)));
    stack()
        .child(background)
        .child(SizedBox::<S>(None, Some(ROW_HEIGHT)).child(centered_row::<S>(items)))
}

fn pro_pill<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> + use<S> {
    let face = container(Padding(
        EdgeInsets::symmetric(spacing::XS, spacing::MICRO),
        text(PRO_TAG).style(mono(theme, HEADER_TEXT, colors.amber)),
    ))
    .fill(colors.amber_faint)
    .radius(PILL_RADIUS);
    press_target(face, PRO_TAG.to_string(), PILL_RADIUS, colors.amber, None).role(Role::Label)
}

/// The target is [`DELETE_TARGET`] square; the mark inside it is smaller.
fn delete_affordance<S: 'static>(
    colors: &Palette,
    server: &SavedServer,
    index: usize,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let Some(live) = live else {
        return Either::Left(
            SizedBox::<S>(Some(DELETE_TARGET), Some(DELETE_TARGET)).child(Align(
                Alignment::CENTER,
                icon(icons::DELETE).size(STAGE_MARK).color(colors.fg_dim),
            )),
        );
    };
    let on_delete = Rc::clone(&live.on_saved_delete);
    // A labelled `Role::Button`, which a bare `GestureDetector` could not give a screen reader.
    Either::Right(
        icon_button(
            icons::DELETE,
            delete_label(&server.label),
            move |_state: &mut S| on_delete(index),
        )
        .ink(colors.fg_dim)
        .icon_size(STAGE_MARK)
        .box_size(Size::new(DELETE_TARGET, DELETE_TARGET))
        .radius(DELETE_TARGET / 2.0),
    )
}

/// A bare "Delete" would announce a list of identical controls.
fn delete_label(label: &str) -> String {
    format!("Delete {label}")
}

/// Read once per launch: the store is a preferences read plus a JSON parse. A failure
/// answers with no rows; the live screen re-reads the same store a moment later.
pub fn splash_saved_servers() -> Vec<SavedServer> {
    let Some(repository) = saved_servers() else {
        log::warn!("splash: no saved-server repository published yet — assembling with no rows");
        return Vec::new();
    };
    repository.list().unwrap_or_else(|failure| {
        log::warn!("splash: listing saved servers failed ({failure:?}) — assembling with no rows");
        Vec::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_TRUST_MODES: [TrustMode; 3] = [
        TrustMode::System,
        TrustMode::NoVerification,
        TrustMode::Pinned,
    ];

    #[test]
    fn every_trust_mode_has_its_own_meta_label() {
        let mut metas: Vec<&str> = ALL_TRUST_MODES
            .iter()
            .copied()
            .map(trust_meta_label)
            .collect();
        metas.sort_unstable();
        metas.dedup();
        assert_eq!(metas.len(), ALL_TRUST_MODES.len());
    }
}
