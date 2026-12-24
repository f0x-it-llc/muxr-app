//! The phone home's one notice, between the app bar and the list: the link, an unverified
//! connection, a view-only token, a strained host or a newer muxrd, first match shown.

use frust::{EdgeInsets, Either, Get, Padding, SizedBox, View, safe_area};

use crate::connection::{ServerInfo, TrustMode};
use crate::features::monitor::di::{LoadTone, VitalsSummary, load_tone, whole_percent};
use crate::features::servers::di::{
    ReconnectBanner, ServersSwitcherController, update_notice_text,
};
use crate::ui::notice::{NoticeSpec, NoticeTone, notice, pick_notice};
use crate::ui::spacing;

use super::super::pages::{self, SessionsState};
use super::home_list::clamped;

const MARGIN: EdgeInsets = EdgeInsets {
    left: spacing::BASE,
    top: spacing::TIGHT,
    right: spacing::BASE,
    bottom: spacing::XS,
};

const UNVERIFIED: &str = "Connection is not verified";
const UNVERIFIED_DETAIL: &str = "Trust anyway is on for this server";
const UNVERIFIED_ACTION: &str = "Details";
const VIEW_ONLY: &str = "View only";
const VIEW_ONLY_DETAIL: &str = "This token can watch but not type";
const HEALTH_ACTION: &str = "Monitor";
const UPDATE_ACTION: &str = "How";

type HomeNotice = NoticeSpec<SessionsState>;

/// Picks the notice from the page's stored handles. `server` and `read_only` are the shown
/// server's; `health` is its summary, `None` unless the Pro monitor is usable.
pub(in crate::features::sessions::presentation) fn home_notice(
    state: &SessionsState,
    server: Option<&ServerInfo>,
    read_only: bool,
    health: Option<&VitalsSummary>,
) -> Option<HomeNotice> {
    let switcher = state.switcher.as_ref();
    let connecting = state.connection.connecting.get();
    let link = switcher.and_then(|switcher| {
        // A dial still inside the banner's delay stays silent, as the bar does.
        let offline = switcher.offline_host().filter(|_| !connecting);
        link_notice(switcher.banner.get(), offline)
    });
    let update = switcher.and_then(ServersSwitcherController::observe_update_notice);
    pick_notice(&[
        link,
        server.and_then(|server| security_notice(server.trust_mode)),
        read_only.then(access_notice),
        health.and_then(health_text).map(health_notice),
        update.map(|version| update_notice(&version)),
    ])
}

fn link_notice(banner: Option<ReconnectBanner>, offline: Option<String>) -> Option<HomeNotice> {
    let title = |host: &str| NoticeSpec::new(NoticeTone::Link, format!("Reconnecting to {host}"));
    match banner {
        Some(ReconnectBanner::Connecting { host }) => Some(title(&host)),
        Some(ref failed @ ReconnectBanner::Failed { ref host }) => {
            Some(title(host).detail(failed.text()))
        }
        Some(ReconnectBanner::Connected) => None,
        None => offline.map(|host| title(&host)),
    }
}

fn security_notice(trust: TrustMode) -> Option<HomeNotice> {
    match trust {
        TrustMode::NoVerification => Some(
            NoticeSpec::new(NoticeTone::Danger, UNVERIFIED)
                .detail(UNVERIFIED_DETAIL)
                .action(UNVERIFIED_ACTION, pages::open_server_settings),
        ),
        TrustMode::System | TrustMode::Pinned => None,
    }
}

fn access_notice() -> HomeNotice {
    NoticeSpec::new(NoticeTone::Info, VIEW_ONLY).detail(VIEW_ONLY_DETAIL)
}

/// The fullest volume, then memory, then cpu: the first one the monitor calls critical.
fn health_text(summary: &VitalsSummary) -> Option<String> {
    let critical = |percent: f32| load_tone(percent) == LoadTone::Critical;
    let memory = summary.memory_used_fraction * 100.0;
    let disk = summary
        .fullest_disk
        .as_ref()
        .map(|disk| (&disk.mount, disk.used_fraction * 100.0))
        .filter(|(_, percent)| critical(*percent));
    if let Some((mount, percent)) = disk {
        return Some(format!("{mount} is {}% full", whole_percent(percent)));
    }
    if critical(memory) {
        return Some(format!("Memory is {}% used", whole_percent(memory)));
    }
    critical(summary.cpu_percent)
        .then(|| format!("CPU is at {}%", whole_percent(summary.cpu_percent)))
}

fn health_notice(title: String) -> HomeNotice {
    NoticeSpec::new(NoticeTone::Danger, title).action(HEALTH_ACTION, pages::open_monitor)
}

fn update_notice(version: &str) -> HomeNotice {
    NoticeSpec::new(NoticeTone::Neutral, update_notice_text(version))
        .action(UPDATE_ACTION, pages::open_server_settings)
}

/// The band above the list, no taller than its notice and gone without one.
pub(in crate::features::sessions::presentation) fn notice_slot(
    spec: Option<HomeNotice>,
    wide: bool,
) -> impl View<SessionsState> {
    match spec {
        Some(spec) => Either::Left(clamped(
            safe_area(Padding(MARGIN, notice(spec)))
                .top(false)
                .bottom(false),
            wide,
        )),
        None => Either::Right(SizedBox::<SessionsState>(None, Some(0.0))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::monitor::di::DiskFill;

    fn summary(cpu: f32, memory: f32, disk: Option<f32>) -> VitalsSummary {
        VitalsSummary {
            cpu_percent: cpu,
            memory_used_fraction: memory,
            fullest_disk: disk.map(|used_fraction| DiskFill {
                mount: "/data".to_string(),
                used_fraction,
            }),
        }
    }

    #[test]
    fn the_health_text_names_the_disk_then_the_memory_then_the_cpu() {
        let text = |cpu, memory, disk| health_text(&summary(cpu, memory, disk));
        assert_eq!(
            text(99.0, 0.99, Some(0.87)).as_deref(),
            Some("/data is 87% full")
        );
        assert_eq!(
            text(99.0, 0.91, Some(0.84)).as_deref(),
            Some("Memory is 91% used")
        );
        assert_eq!(text(85.0, 0.84, None).as_deref(), Some("CPU is at 85%"));
        assert_eq!(text(84.9, 0.849, Some(0.849)), None);
    }

    #[test]
    fn the_link_notice_carries_the_failure_and_leaves_with_the_connection() {
        let host = || "bravo.example".to_string();
        let shown = |banner, offline| {
            link_notice(banner, offline).map(|spec: HomeNotice| (spec.title, spec.detail))
        };
        let title = "Reconnecting to bravo.example".to_string();
        assert_eq!(
            shown(Some(ReconnectBanner::Connecting { host: host() }), None),
            Some((title.clone(), None))
        );
        assert_eq!(
            shown(Some(ReconnectBanner::Failed { host: host() }), None),
            Some((
                title.clone(),
                Some("Couldn't reach bravo.example".to_string())
            ))
        );
        assert_eq!(shown(None, Some(host())), Some((title, None)));
        assert_eq!(shown(Some(ReconnectBanner::Connected), None), None);
        assert_eq!(shown(None, None), None);
    }
}
