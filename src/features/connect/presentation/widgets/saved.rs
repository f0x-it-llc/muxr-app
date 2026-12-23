//! Piece 8, `.saved`: the saved-server list closed by the unlock dock. A row tap does
//! nothing unless the device has no biometric gate; then each row keeps its own tap-to-unlock.

use std::rc::Rc;

use frust::authoring::text::FontWeight;
use frust::authoring::{Role, Size};
use frust::{
    Align, Alignment, AnyView, EdgeInsets, Either, FlexChild, GestureDetector, Get, Padding,
    SizedBox, Theme, View, any, colored_box, container, flexible, icon, icons, inflexible, stack,
    text,
};
use frust_glyph::{BadgeVariant, avatar, badge};

use super::super::controller::DockState;
use super::keyring_dock::{DockActions, DockLook, keyring_dock, mono, press_target, reset_link};
use super::pairing::READ_ONLY_CHIP;
use super::pro_gate::row_is_locked;
use super::{Live, backed, block_column, centered_row, h_gap, v_gap};
use crate::connection::TrustMode;
use crate::features::connect::di::{expect_keyring, saved_servers};
use crate::features::connect::domain::entities::{SavedServer, epoch_millis};
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;
use crate::ui::topbar::icon_button;

const SAVED_ROW_PAD_Y: f64 = 11.0;
const RULE_HEIGHT: f64 = 1.0;
const DELETE_TARGET: f64 = 44.0;
/// Smaller than the icon's 24px design box: quiet chrome, not a second action button.
const DELETE_MARK: f64 = 18.0;

pub const NO_SAVED_SERVERS: &str = "no saved servers";
pub const PRO_TAG: &str = "pro";
const LOCK_MARK: f64 = 12.0;
const AVATAR: f64 = 26.0;

pub fn saved_address<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    servers: &[SavedServer],
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    // One clock read for the whole list — every row's recency measured against it.
    let now = epoch_millis();
    let mut children = vec![
        any(saved_header::<S>(theme, colors)),
        any(v_gap::<S>(spacing::MICRO)),
    ];
    for (index, server) in servers.iter().enumerate() {
        children.push(any(saved_row(
            theme, colors, server, servers, index, now, live,
        )));
    }
    if !servers.is_empty() {
        children.push(any(dock(theme, colors, servers, live, DockLook::Phone)));
    }
    backed(block_column::<S, _>(children), colors)
}

fn dock<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    servers: &[SavedServer],
    live: Option<&Live>,
    look: DockLook,
) -> impl View<S> + use<S> {
    let state = live.map_or(DockState::Idle, |live| live.controller.dock_state());
    let actions = live.map(|live| DockActions {
        on_unlock: Rc::clone(&live.on_unlock),
        on_reset: Rc::clone(&live.on_reset_credentials),
    });
    keyring_dock(theme, colors, servers, &state, actions.as_ref(), look)
}

fn saved_header<S: 'static>(theme: &Theme, colors: &Palette) -> impl View<S> + use<S> {
    centered_row::<S>(vec![
        inflexible(
            text("SAVED SERVERS").style(inked(&theme.type_scale.label_small, colors.fg_dim)),
        ),
        inflexible(h_gap::<S>(spacing::SM)),
        // A zero-width box under a flexible slot gets the remaining width.
        flexible(
            1,
            colored_box::<S>().size(0.0, RULE_HEIGHT).fill(colors.rule),
        ),
    ])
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

fn tappable<S: 'static, V: View<S>>(
    body: V,
    live: Option<&Live>,
    index: usize,
) -> impl View<S> + use<S, V> {
    match row_tap(live) {
        None => Either::Left(body),
        Some(on_tap) => {
            Either::Right(GestureDetector(body).on_tap(move |_state: &mut S| on_tap(index)))
        }
    }
}

/// The delete target sits beside the row's tap recognizer, not inside it: that recognizer
/// captures on `Down` and would fire on its own `Up` regardless.
fn saved_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    server: &SavedServer,
    servers: &[SavedServer],
    index: usize,
    now_ms: i64,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let meta = format!(
        "{} · {}",
        trust_meta_label(server.trust_mode),
        server.last_used_label(now_ms),
    );
    let mut items = vec![
        inflexible(icon(icons::LOCK).size(LOCK_MARK).color(colors.fg_dim)),
        inflexible(h_gap::<S>(spacing::MD)),
        flexible(
            1,
            block_column::<S, _>((
                text(server.endpoint()).style(inked(&theme.type_scale.body_small, colors.fg)),
                v_gap::<S>(spacing::MICRO),
                text(meta).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
            )),
        ),
    ];
    items.extend(chips::<S>(server, locked(server, servers, live)));
    let body = Padding(
        EdgeInsets::symmetric(0.0, SAVED_ROW_PAD_Y),
        centered_row::<S>(items),
    );
    centered_row::<S>(vec![
        flexible(1, tappable(body, live, index)),
        inflexible(h_gap::<S>(spacing::MD)),
        inflexible(delete_affordance(
            colors,
            server,
            index,
            live,
            DeleteSize::LIST,
        )),
    ])
}

/// The splash has no entitlement to judge by, so it paints none.
fn locked(server: &SavedServer, servers: &[SavedServer], live: Option<&Live>) -> bool {
    live.is_some_and(|live| row_is_locked(server, servers, live.controller.entitlement()))
}

fn chips<S: 'static>(server: &SavedServer, locked: bool) -> Vec<FlexChild<S>> {
    let mut items = Vec::new();
    for (shown, chip, variant) in [
        (server.read_only, READ_ONLY_CHIP, BadgeVariant::Neutral),
        (locked, PRO_TAG, BadgeVariant::Accent),
    ] {
        if shown {
            items.push(inflexible(h_gap::<S>(spacing::MD)));
            items.push(inflexible(badge(chip, variant)));
        }
    }
    items
}

pub fn tablet_saved_list<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    servers: &[SavedServer],
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let now = epoch_millis();
    let mut children = vec![
        any(saved_header::<S>(theme, colors)),
        any(v_gap::<S>(spacing::MD)),
    ];
    if servers.is_empty() {
        children.push(any(
            text(NO_SAVED_SERVERS).style(inked(&theme.type_scale.body_small, colors.fg_muted))
        ));
    }
    for (index, server) in servers.iter().enumerate() {
        if index > 0 {
            children.push(any(v_gap::<S>(spacing::SM)));
        }
        children.push(any(tablet_saved_row(
            theme, colors, server, servers, index, now, live,
        )));
    }
    if !servers.is_empty() {
        children.push(any(dock(theme, colors, servers, live, DockLook::Phone)));
    }
    block_column::<S, _>(children)
}

fn tablet_saved_row<S: 'static>(
    theme: &Theme,
    colors: &Palette,
    server: &SavedServer,
    servers: &[SavedServer],
    index: usize,
    now_ms: i64,
    live: Option<&Live>,
) -> impl View<S> + use<S> {
    let meta = format!(
        "{} · {} · {}",
        server.endpoint(),
        trust_meta_label(server.trust_mode),
        server.last_used_label(now_ms)
    );
    let initial: String = server
        .label
        .chars()
        .chain(server.host.chars())
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    let mut items = vec![
        // The label beside it already names the row.
        inflexible(avatar(initial).size(AVATAR).decorative()),
        inflexible(h_gap::<S>(spacing::MD)),
        flexible(
            1,
            block_column::<S, _>((
                text(server.label.clone()).style(inked(&theme.type_scale.body_small, colors.fg)),
                v_gap::<S>(spacing::MICRO),
                text(meta).style(inked(&theme.type_scale.label_small, colors.fg_dim)),
            )),
        ),
    ];
    items.extend(chips::<S>(server, locked(server, servers, live)));
    let content = centered_row::<S>(vec![
        flexible(1, tappable(centered_row::<S>(items), live, index)),
        inflexible(h_gap::<S>(spacing::MD)),
        inflexible(delete_affordance(
            colors,
            server,
            index,
            live,
            DeleteSize::LIST,
        )),
    ]);
    let inset = EdgeInsets {
        left: spacing::BASE,
        top: spacing::XS,
        right: spacing::TIGHT,
        bottom: spacing::XS,
    };
    container(Padding(inset, content))
        .fill(colors.surface)
        .radius(theme.shape.medium)
        .border(colors.outline, HAIRLINE)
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
const STAGE_DELETE_WIDTH: f64 = 32.0;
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
        children.push(any(dock(theme, colors, servers, live, DockLook::Workbench)));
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
    items.push(inflexible(delete_affordance(
        colors,
        server,
        index,
        live,
        DeleteSize::STAGE,
    )));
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

#[derive(Clone, Copy)]
struct DeleteSize {
    width: f64,
    mark: f64,
}

impl DeleteSize {
    const LIST: DeleteSize = DeleteSize {
        width: DELETE_TARGET,
        mark: DELETE_MARK,
    };
    const STAGE: DeleteSize = DeleteSize {
        width: STAGE_DELETE_WIDTH,
        mark: STAGE_MARK,
    };
}

fn delete_affordance<S: 'static>(
    colors: &Palette,
    server: &SavedServer,
    index: usize,
    live: Option<&Live>,
    size: DeleteSize,
) -> impl View<S> + use<S> {
    let Some(live) = live else {
        return Either::Left(
            SizedBox::<S>(Some(size.width), Some(DELETE_TARGET)).child(Align(
                Alignment::CENTER,
                icon(icons::DELETE).size(size.mark).color(colors.fg_dim),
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
        .icon_size(size.mark)
        .box_size(Size::new(size.width, DELETE_TARGET))
        .radius(size.width / 2.0),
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
