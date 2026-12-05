//! `.conn-row`: the heartbeat dot, a sideways-scrolling row of backend chips, the live latency and
//! the `insecure` / `read-only` badges. The endpoint is left to the shell's bar.

use frust::authoring::text::FontWeight;
use frust::{
    Align, Alignment, CrossAxisAlignment, EdgeInsets, Padding, ScrollAxis, SizedBox, View, any,
    colored_box, column, container, divider, flexible, inflexible, item_strip, semantics, text,
};
use frust_glyph::{BadgeVariant, badge};

pub(crate) use crate::connection::host_of;
use crate::connection::{BackendVersion, ServerBackend, ServerInfo, TrustMode};
use crate::ui::backend_mark::{MarkKind, backend_mark};
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;

use super::super::heartbeat::{self, HeartbeatVisual};
use super::super::pages::SessionsState;
use super::{active_theme, centered_row, h_gap};

const STRIP_PAD_X: f64 = spacing::XL;
const STRIP_PAD_Y: f64 = 13.0;
const STRIP_GAP: f64 = spacing::MD;
/// The unscaled diameter of the ping ring around the dot, so the two cannot drift apart.
pub(in crate::features::sessions::presentation) const DOT: f64 = 7.0;
const INSECURE_CHIP: &str = "insecure";
const READ_ONLY_CHIP: &str = "read-only";
/// Design constants (Penpot 12 · Cockpit `chip`): pill radius, mark size, gap between chips.
const CHIP_RADIUS: f64 = 14.0;
const CHIP_MARK: f64 = 16.0;
const CHIP_GAP: f64 = spacing::XS;
const CHIP_PAD_X: f64 = spacing::SM;
const CHIP_PAD_Y: f64 = 6.0;
const FADE_STEPS: usize = 7;
const FADE_STEP_W: f64 = 4.0;
const FADE_HEIGHT: f64 = 28.0;
const UNKNOWN_VERSION: &str = "?";

pub(in crate::features::sessions::presentation) fn server_strip(
    info: Option<&ServerInfo>,
    beat: HeartbeatVisual,
    read_only: bool,
    colors: &Palette,
) -> impl View<SessionsState> {
    let theme = active_theme();
    let content = match info {
        None => centered_row(vec![inflexible(
            text("not connected").style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        )]),
        Some(info) => {
            let mut children = vec![
                inflexible(heartbeat::pinging_dot(beat.ring, colors.success)),
                h_gap(STRIP_GAP),
                flexible(1, chips_region(info, colors)),
                h_gap(STRIP_GAP),
                // Amber while the reading rolls, dim once it settles: a transition cue, not a health one.
                inflexible(text(format!("{}ms", beat.latency_ms)).style(inked(
                    &theme.type_scale.body_small,
                    if beat.rolling {
                        colors.amber
                    } else {
                        colors.fg_dim
                    },
                ))),
            ];
            if let Some(chip) = insecure_chip(info.trust_mode) {
                children.push(h_gap(STRIP_GAP));
                children.push(inflexible(badge(chip, BadgeVariant::Warning)));
            }
            if read_only {
                children.push(h_gap(STRIP_GAP));
                children.push(inflexible(badge(READ_ONLY_CHIP, BadgeVariant::Info)));
            }
            centered_row(children)
        }
    };
    // The bottom hairline is a `divider` stacked under the padded row: `Container` has no bottom-rule option.
    column()
        .child(Padding(
            EdgeInsets::symmetric(STRIP_PAD_X, STRIP_PAD_Y),
            content.cross_axis(CrossAxisAlignment::Center),
        ))
        .child(divider(colors.rule))
}

/// The scrolling chips, or the handshake's version as plain text for a server that reported no
/// backends. The trailing fade paints over the region's right edge as a cue that more can scroll.
fn chips_region(info: &ServerInfo, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    if info.backend_versions.is_empty() {
        return any(
            text(info.version.clone()).style(inked(&theme.type_scale.body_small, colors.fg_dim))
        );
    }
    let chips = info
        .backend_versions
        .iter()
        .enumerate()
        .map(|(index, entry)| (index, backend_chip(entry, colors)));
    let strip = item_strip(chips)
        .axis(ScrollAxis::Horizontal)
        .gap(CHIP_GAP)
        .hug_cross(true);
    any(frust::stack()
        .child(strip)
        .child(Align(Alignment::new(1.0, 0.0), trailing_fade(colors))))
}

/// A stepped ramp from clear to the page colour: the framework has no gradient fill.
fn trailing_fade(colors: &Palette) -> impl View<SessionsState> {
    let steps = (0..FADE_STEPS)
        .map(|step| {
            let alpha = (step + 1) as f32 / FADE_STEPS as f32;
            inflexible(
                colored_box::<SessionsState>()
                    .size(FADE_STEP_W, FADE_HEIGHT)
                    .fill(colors.page.with_alpha(alpha)),
            )
        })
        .collect();
    centered_row(steps)
}

/// One pill: the backend mark, its label, its cleaned version. Exposes `"<label> <version>"` as
/// one semantics value.
fn backend_chip(entry: &BackendVersion, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let label = entry.backend.label();
    let version = chip_version(entry.backend, &entry.version);
    let mut label_style = inked(&theme.type_scale.body_small, colors.fg);
    label_style.weight = FontWeight::MEDIUM;
    let row = centered_row(vec![
        inflexible(backend_mark::<SessionsState>(
            MarkKind::from(entry.backend),
            CHIP_MARK,
        )),
        h_gap(spacing::XS),
        inflexible(text(label).style(label_style)),
        h_gap(spacing::XS),
        inflexible(text(version.clone()).style(inked(&theme.type_scale.body_small, colors.fg_dim))),
    ]);
    let pill = container(Padding(EdgeInsets::symmetric(CHIP_PAD_X, CHIP_PAD_Y), row))
        .fill(colors.raised)
        .border(colors.outline, 1.0)
        .radius(CHIP_RADIUS);
    semantics(SizedBox::<SessionsState>(None, None).child(pill))
        .value(format!("{label} {version}"))
        .merged(true)
}

/// The version a chip prints: trimmed, without a leading backend label (`tmux 3.5a`,
/// `herdr-0.9.5`) or a trailing `-wire-v<digits>`; `?` when nothing usable is left.
fn chip_version(backend: ServerBackend, raw: &str) -> String {
    let mut version = raw.trim();
    let label = backend.label();
    if let Some(head) = version.get(..label.len())
        && head.eq_ignore_ascii_case(label)
        && let Some(rest) = version[label.len()..].strip_prefix([' ', '-'])
    {
        version = rest.trim_start();
    }
    if let Some(at) = version.rfind("-wire-v") {
        let digits = &version[at + "-wire-v".len()..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            version = &version[..at];
        }
    }
    if version.is_empty() || version.eq_ignore_ascii_case("unknown") {
        UNKNOWN_VERSION.to_string()
    } else {
        version.to_string()
    }
}

/// Some only for the posture that skips certificate validation. Branches on the [`TrustMode`]
/// variant, never the label.
fn insecure_chip(mode: TrustMode) -> Option<&'static str> {
    match mode {
        TrustMode::NoVerification => Some(INSECURE_CHIP),
        TrustMode::System | TrustMode::Pinned => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::{BackendVersion, ServerBackend};

    fn info(mode: TrustMode, backends: Vec<BackendVersion>) -> ServerInfo {
        ServerInfo {
            endpoint: "100.64.0.7:50051".to_string(),
            trust_mode: mode,
            tls_label: "No verification".to_string(),
            version: "zellij 0.44.3".to_string(),
            latency_ms: 36,
            backend_versions: backends,
            available_backends: Vec::new(),
            capabilities: std::collections::BTreeSet::new(),
            is_read_only: false,
            server_version: String::new(),
            latest_version: None,
        }
    }

    fn backend(backend: ServerBackend, version: &str) -> BackendVersion {
        BackendVersion {
            backend,
            version: version.to_string(),
        }
    }

    #[test]
    fn chip_versions_are_cleaned_for_every_backends_real_format() {
        let cases = [
            (ServerBackend::Zellij, "0.46.0", "0.46.0"),
            (ServerBackend::Herdr, "herdr-0.9.5-wire-v3", "0.9.5"),
            (ServerBackend::Tmux, "tmux 3.5a", "3.5a"),
            (ServerBackend::Tmux, "TMUX 3.8", "3.8"),
            (ServerBackend::Rex, "1.0.1", "1.0.1"),
            (ServerBackend::Rex, "unknown", "?"),
            (ServerBackend::Rex, "", "?"),
            (ServerBackend::Zellij, "  zellij 0.44.3  ", "0.44.3"),
            (ServerBackend::Herdr, "0.9.5-wire-vx", "0.9.5-wire-vx"),
        ];
        for (backend, raw, want) in cases {
            assert_eq!(chip_version(backend, raw), want, "{raw:?}");
        }
    }

    #[test]
    fn a_server_that_reported_backends_builds_a_chip_region_and_none_a_text_fallback() {
        let colors = Palette::from_theme(&active_theme());
        let _ = chips_region(&info(TrustMode::System, Vec::new()), &colors);
        let _ = chips_region(
            &info(
                TrustMode::System,
                vec![backend(ServerBackend::Tmux, "tmux 3.5a")],
            ),
            &colors,
        );
    }

    #[test]
    fn only_the_validation_skipping_posture_earns_the_insecure_chip() {
        assert_eq!(insecure_chip(TrustMode::NoVerification), Some("insecure"));
        assert_eq!(insecure_chip(TrustMode::System), None);
        assert_eq!(insecure_chip(TrustMode::Pinned), None);
    }

    #[test]
    fn the_top_bars_title_is_the_host_without_its_port() {
        assert_eq!(host_of("100.64.0.7:50051"), "100.64.0.7");
        assert_eq!(host_of("mock.example:7777"), "mock.example");
        assert_eq!(host_of("mock.example"), "mock.example", "no port at all");
    }
}
