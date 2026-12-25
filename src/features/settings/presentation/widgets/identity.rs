//! Server settings' connection facts: the status line, and one row each for the address, the
//! certificate, the daemon (opening the update sheet when the server names a newer release) and
//! the multiplexers (opening their sub page).

use std::rc::Rc;

use frust::{AnyView, Axis, CrossAxisAlignment, FlexView, View, inflexible, text};
use frust_glyph::glyph_card;

use crate::connection::ServerInfo;
use crate::features::settings::presentation::pages::{self, SettingsState};
use crate::ui::palette::{Palette, active_theme, inked};

use super::groups::{DISCONNECTED_VALUE, tls_posture};
use super::mux_versions::server_backends;
use super::rows::{self, RowAction, RowMark, ValueTone, settings_row};

const ADDRESS_LABEL: &str = "Address";
const CERTIFICATE_LABEL: &str = "Certificate";
const DAEMON_LABEL: &str = "muxrd";
const MULTIPLEXERS_LABEL: &str = "Multiplexers";
const CONNECTED: &str = "connected";
const UNKNOWN_DAEMON_VERSION: &str = "unknown";
const UPDATE_SUFFIX: &str = "available";

const MARK_ADDRESS: RowMark = RowMark::Text("@");
const MARK_CERTIFICATE: RowMark = RowMark::Text("\u{25c7}");
const MARK_DAEMON: RowMark = RowMark::Text("d");
const MARK_MULTIPLEXERS: RowMark = RowMark::Text("\u{25a4}");

/// `connected · 41ms`.
fn connection_status(info: Option<&ServerInfo>) -> String {
    info.map_or_else(
        || DISCONNECTED_VALUE.to_string(),
        |info| format!("{CONNECTED} \u{b7} {}ms", info.latency_ms),
    )
}

pub(in super::super) fn connection_line<S: 'static>(
    info: Option<&ServerInfo>,
    colors: &Palette,
) -> impl View<S> + use<S> {
    let theme = active_theme();
    text(connection_status(info)).style(inked(&theme.type_scale.body_small, colors.fg_dim))
}

/// The daemon's version, naming the newer release when the server knows one.
fn daemon_value(info: &ServerInfo) -> String {
    let current = if info.server_version.is_empty() {
        UNKNOWN_DAEMON_VERSION
    } else {
        &info.server_version
    };
    match info.update_available() {
        Some(latest) => format!("{current} \u{b7} {latest} {UPDATE_SUFFIX}"),
        None => current.to_string(),
    }
}

fn backend_names(info: &ServerInfo) -> String {
    server_backends(info)
        .iter()
        .map(|(backend, _)| backend.label())
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// The rows as one card, for a detail pane that sets its own insets.
pub(in super::super) fn connection_card(
    info: Option<&ServerInfo>,
    colors: &Palette,
) -> impl View<SettingsState> + use<> {
    let rows = connection_rows(info, colors)
        .into_iter()
        .map(inflexible)
        .collect();
    glyph_card::<SettingsState>()
        .desc(FlexView::new(Axis::Vertical, rows).cross_axis(CrossAxisAlignment::Stretch))
}

pub(in super::super) fn connection_rows(
    info: Option<&ServerInfo>,
    colors: &Palette,
) -> Vec<AnyView<SettingsState>> {
    let fact = |mark, label, value: String, tone| {
        settings_row::<SettingsState>(mark, label, value, tone, RowAction::Static, colors)
    };
    let Some(info) = info else {
        return [
            (MARK_ADDRESS, ADDRESS_LABEL),
            (MARK_CERTIFICATE, CERTIFICATE_LABEL),
            (MARK_DAEMON, DAEMON_LABEL),
            (MARK_MULTIPLEXERS, MULTIPLEXERS_LABEL),
        ]
        .into_iter()
        .map(|(mark, label)| {
            fact(
                mark,
                label,
                DISCONNECTED_VALUE.to_string(),
                ValueTone::Plain,
            )
        })
        .collect();
    };
    let (posture, tone) = tls_posture(info.trust_mode);
    let daemon = if info.update_available().is_some() {
        rows::action_row(
            MARK_DAEMON,
            DAEMON_LABEL,
            daemon_value(info),
            false,
            rows::chevron(colors),
            Some(Rc::new(|state: &mut SettingsState| {
                pages::open_update_sheet(state)
            })),
            colors,
        )
    } else {
        fact(
            MARK_DAEMON,
            DAEMON_LABEL,
            daemon_value(info),
            ValueTone::Plain,
        )
    };
    vec![
        fact(
            MARK_ADDRESS,
            ADDRESS_LABEL,
            info.endpoint.clone(),
            ValueTone::Plain,
        ),
        fact(
            MARK_CERTIFICATE,
            CERTIFICATE_LABEL,
            posture.to_string(),
            tone,
        ),
        daemon,
        rows::action_row(
            MARK_MULTIPLEXERS,
            MULTIPLEXERS_LABEL,
            backend_names(info),
            false,
            rows::chevron(colors),
            Some(Rc::new(|state: &mut SettingsState| {
                pages::open_multiplexers(state)
            })),
            colors,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::connection::TrustMode;

    fn info(server_version: &str, latest: Option<&str>) -> ServerInfo {
        ServerInfo {
            endpoint: "devbox.lan:7443".to_string(),
            trust_mode: TrustMode::System,
            tls_label: String::new(),
            version: "zellij 0.45.1".to_string(),
            latency_ms: 41,
            backend_versions: Vec::new(),
            available_backends: Vec::new(),
            capabilities: BTreeSet::new(),
            is_read_only: false,
            server_version: server_version.to_string(),
            latest_version: latest.map(str::to_string),
        }
    }

    #[test]
    fn the_daemon_row_prints_the_version_alone_when_the_server_is_current() {
        assert_eq!(daemon_value(&info("0.5.4", None)), "0.5.4");
    }

    #[test]
    fn the_daemon_row_names_the_newer_release_the_server_reports() {
        assert_eq!(
            daemon_value(&info("0.5.4", Some("0.5.5"))),
            "0.5.4 \u{b7} 0.5.5 available"
        );
    }

    #[test]
    fn a_server_that_sent_no_version_reads_unknown() {
        assert_eq!(daemon_value(&info("", None)), "unknown");
    }

    #[test]
    fn the_status_line_carries_the_latency_only_while_connected() {
        assert_eq!(
            connection_status(Some(&info("0.5.4", None))),
            "connected \u{b7} 41ms"
        );
        assert_eq!(connection_status(None), DISCONNECTED_VALUE);
    }
}
