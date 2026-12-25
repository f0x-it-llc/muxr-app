//! The multiplexers a server reports: each one's version, and how many sessions it holds.

use std::collections::HashMap;

use frust::{AnyView, any, text};

use crate::connection::{ServerBackend, ServerInfo};
use crate::features::settings::presentation::pages::SettingsState;
use crate::ui::palette::{Palette, active_theme, inked};

use super::groups::version_number;
use super::rows::{self, RowMark};

const UNKNOWN_VERSION: &str = "unknown";
const ONE_SESSION: &str = "one session";
const MARK_BACKEND: RowMark = RowMark::Text("\u{25a4}");

/// Every backend the server names with its version. One reporting no list at all is a legacy
/// zellij server, whose version is the summary string's.
pub(super) fn server_backends(info: &ServerInfo) -> Vec<(ServerBackend, String)> {
    let mut backends: Vec<(ServerBackend, String)> = info
        .backend_versions
        .iter()
        .map(|entry| (entry.backend, entry.version.clone()))
        .collect();
    for backend in &info.available_backends {
        if !backends.iter().any(|(listed, _)| listed == backend) {
            backends.push((*backend, UNKNOWN_VERSION.to_string()));
        }
    }
    if backends.is_empty() {
        backends.push((
            ServerBackend::Zellij,
            version_number(&info.version).to_string(),
        ));
    }
    backends
}

/// herdr is one session by design, whatever the list says.
fn sessions_line(backend: ServerBackend, count: usize) -> String {
    match (backend, count) {
        (ServerBackend::Herdr, _) | (_, 1) => ONE_SESSION.to_string(),
        (_, count) => format!("{count} sessions"),
    }
}

/// `counts` is `None` until the sessions are read, and no count shows before that.
pub(in super::super) fn mux_rows(
    info: Option<&ServerInfo>,
    counts: Option<&HashMap<ServerBackend, usize>>,
    colors: &Palette,
) -> Vec<AnyView<SettingsState>> {
    let theme = active_theme();
    info.map(server_backends)
        .unwrap_or_default()
        .into_iter()
        .map(|(backend, version)| {
            let sessions = counts.map_or_else(String::new, |counts| {
                sessions_line(backend, counts.get(&backend).copied().unwrap_or(0))
            });
            let version = text(version).style(inked(&theme.type_scale.body_small, colors.fg_muted));
            rows::action_row(
                MARK_BACKEND,
                backend.label(),
                sessions,
                false,
                any(version),
                None,
                colors,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::connection::{BackendVersion, TrustMode};

    fn info(versions: &[(ServerBackend, &str)], available: &[ServerBackend]) -> ServerInfo {
        ServerInfo {
            endpoint: "devbox.lan:7443".to_string(),
            trust_mode: TrustMode::System,
            tls_label: String::new(),
            version: "zellij 0.45.1".to_string(),
            latency_ms: 41,
            backend_versions: versions
                .iter()
                .map(|(backend, version)| BackendVersion {
                    backend: *backend,
                    version: version.to_string(),
                })
                .collect(),
            available_backends: available.to_vec(),
            capabilities: BTreeSet::new(),
            is_read_only: false,
            server_version: String::new(),
            latest_version: None,
        }
    }

    fn listed(info: &ServerInfo) -> Vec<(&'static str, String)> {
        server_backends(info)
            .into_iter()
            .map(|(backend, version)| (backend.label(), version))
            .collect()
    }

    #[test]
    fn every_reported_backend_is_listed_with_its_version() {
        let all = info(
            &[
                (ServerBackend::Zellij, "0.46.0"),
                (ServerBackend::Herdr, "0.9.5"),
                (ServerBackend::Tmux, "3.5a"),
            ],
            &[ServerBackend::Zellij, ServerBackend::Rex],
        );
        assert_eq!(
            listed(&all),
            [
                ("zellij", "0.46.0".to_string()),
                ("herdr", "0.9.5".to_string()),
                ("tmux", "3.5a".to_string()),
                ("rex", "unknown".to_string()),
            ]
        );
    }

    #[test]
    fn a_server_reporting_no_list_is_one_zellij_from_its_version() {
        assert_eq!(listed(&info(&[], &[])), [("zellij", "0.45.1".to_string())]);
    }

    #[test]
    fn the_session_line_is_singular_for_one_and_herdr_always_reads_one_session() {
        assert_eq!(sessions_line(ServerBackend::Zellij, 0), "0 sessions");
        assert_eq!(sessions_line(ServerBackend::Tmux, 1), "one session");
        assert_eq!(sessions_line(ServerBackend::Rex, 2), "2 sessions");
        assert_eq!(sessions_line(ServerBackend::Herdr, 4), "one session");
    }
}
