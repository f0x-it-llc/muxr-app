//! The strip under the bar: a status dot, the host's OS, arch and uptime (or the cpu view's
//! processor line and temperature), and the stream's state.

use std::time::Duration;

use frust::{
    Axis, CrossAxisAlignment, EdgeInsets, FlexView, Padding, SizedBox, View, colored_box, divider,
    flexible, inflexible, text,
};

use crate::features::monitor::domain::entities::{HostInfo, VitalsSample};
use crate::features::monitor::presentation::controllers::Link;
use crate::features::monitor::presentation::format;
use crate::ui::paint::{GLOW_SPREAD, GLOW_STD_DEV, RADIUS_FULL};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::recency::age_label;
use crate::ui::spacing;

const STRIP_PAD_X: f64 = spacing::XL;
const STRIP_PAD_Y: f64 = 13.0;
const STRIP_GAP: f64 = spacing::MD;
const DOT: f64 = 7.0;
const SEPARATOR: &str = " \u{b7} ";
const RECONNECTING: &str = "reconnecting";
const HOST_PENDING: &str = "reading host\u{2026}";
const SECS_PER_MINUTE: u64 = 60;
const SECS_PER_HOUR: u64 = 3_600;
const SECS_PER_DAY: u64 = 86_400;

pub struct HostStrip<'a> {
    pub link: Link,
    pub host: Option<&'a HostInfo>,
    pub interval_ms: u32,
    pub paused: bool,
    pub now_ms: i64,
    pub identity: Option<String>,
    pub reading: Option<String>,
}

pub fn frequency_label(mhz: u32) -> String {
    if mhz >= 1_000 {
        format!("{:.1} GHz", f64::from(mhz) / 1_000.0)
    } else {
        format!("{mhz} MHz")
    }
}

/// `<cpu brand> · N cores · <frequency>`, each part dropped when the host does not report it.
pub fn cpu_identity(host: Option<&HostInfo>, sample: Option<&VitalsSample>) -> Option<String> {
    let brand = host
        .map(|h| h.cpu_brand.trim().to_string())
        .filter(|brand| !brand.is_empty());
    let cores = sample
        .map(|s| s.core_percent.len())
        .filter(|count| *count > 0)
        .or_else(|| host.map(|h| h.logical_cores as usize).filter(|c| *c > 0))
        .map(|count| format!("{count} cores"));
    let frequency = sample.and_then(|s| s.cpu_freq_mhz).map(frequency_label);
    let parts: Vec<String> = [brand, cores, frequency].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(SEPARATOR))
}

pub fn cpu_reading(sample: Option<&VitalsSample>) -> Option<String> {
    sample
        .and_then(|s| s.temperatures.first())
        .map(|t| format::temperature(t.celsius))
}

pub fn uptime_label(uptime: Duration) -> String {
    let secs = uptime.as_secs();
    let (days, hours, minutes) = (
        secs / SECS_PER_DAY,
        secs % SECS_PER_DAY / SECS_PER_HOUR,
        secs % SECS_PER_HOUR / SECS_PER_MINUTE,
    );
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        "<1m".to_string()
    }
}

fn identity(host: &HostInfo, now_ms: i64) -> String {
    let mut parts = vec![format!("{} {}", host.os_name, host.os_version)];
    if !host.arch.is_empty() {
        parts.push(host.arch.clone());
    }
    if let Some(boot) = host.boot_unix_s {
        let uptime = u64::try_from((now_ms / 1_000).saturating_sub(boot)).unwrap_or(0);
        parts.push(format!("up {}", uptime_label(Duration::from_secs(uptime))));
    }
    parts.join(SEPARATOR)
}

/// The host line with the processor's brand after it, when the host names one.
pub fn branded_identity(host: &HostInfo, now_ms: i64) -> String {
    let brand = host.cpu_brand.trim();
    if brand.is_empty() {
        identity(host, now_ms)
    } else {
        format!("{}{SEPARATOR}{brand}", identity(host, now_ms))
    }
}

fn since(since_unix_ms: i64, now_ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(now_ms.saturating_sub(since_unix_ms)).unwrap_or(0))
}

pub fn host_strip<S: 'static>(strip: &HostStrip<'_>, colors: &Palette) -> impl View<S> + use<S> {
    let theme = active_theme();
    let (tone, left, right) = match strip.link {
        Link::Stale { since_unix_ms } => (
            colors.warning,
            format!(
                "{RECONNECTING}{SEPARATOR}last sample {}",
                age_label(since(since_unix_ms, strip.now_ms))
            ),
            "stale".to_string(),
        ),
        _ => {
            let left = strip.identity.clone().unwrap_or_else(|| {
                strip
                    .host
                    .map_or_else(|| HOST_PENDING.to_string(), |h| identity(h, strip.now_ms))
            });
            let seconds = strip.interval_ms / 1_000;
            if strip.paused {
                (colors.fg_faintest, left, "paused".to_string())
            } else {
                (colors.success, left, format!("live{SEPARATOR}{seconds}s"))
            }
        }
    };
    let ink = if matches!(strip.link, Link::Stale { .. }) {
        colors.warning
    } else {
        colors.fg_dim
    };
    let dot = colored_box::<S>()
        .size(DOT, DOT)
        .radius(RADIUS_FULL)
        .fill(tone)
        .glow(tone, GLOW_STD_DEV, GLOW_SPREAD);
    let mut items = vec![
        inflexible(dot),
        inflexible(SizedBox::<S>(Some(STRIP_GAP), None)),
        flexible(
            1,
            text(left).style(inked(&theme.type_scale.body_small, ink)),
        ),
    ];
    if let Some(reading) = &strip.reading {
        items.push(inflexible(SizedBox::<S>(Some(STRIP_GAP), None)));
        items.push(inflexible(
            text(reading.clone()).style(inked(&theme.type_scale.body_small, ink)),
        ));
    }
    items.push(inflexible(SizedBox::<S>(Some(STRIP_GAP), None)));
    items.push(inflexible(
        text(right).style(inked(&theme.type_scale.body_small, ink)),
    ));
    let row = FlexView::new(Axis::Horizontal, items).cross_axis(CrossAxisAlignment::Center);
    frust::column()
        .child(Padding(
            EdgeInsets::symmetric(STRIP_PAD_X, STRIP_PAD_Y),
            row,
        ))
        .child(divider(colors.rule))
        .cross_axis(CrossAxisAlignment::Stretch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_reads_in_its_two_largest_units() {
        let label = |secs| uptime_label(Duration::from_secs(secs));
        assert_eq!(label(30), "<1m");
        assert_eq!(label(5 * 60), "5m");
        assert_eq!(label(3 * 3_600 + 12 * 60), "3h 12m");
        assert_eq!(label(4 * 86_400 + 3 * 3_600), "4d 3h");
    }

    #[test]
    fn identity_names_os_arch_and_uptime() {
        let host = HostInfo {
            os_name: "Arch Linux".to_string(),
            os_version: "rolling".to_string(),
            arch: "x86_64".to_string(),
            boot_unix_s: Some(1_000),
            ..HostInfo::default()
        };
        assert_eq!(
            identity(&host, (1_000 + 2 * 3_600 + 16 * 60) * 1_000),
            "Arch Linux rolling \u{b7} x86_64 \u{b7} up 2h 16m"
        );
        let no_boot = HostInfo {
            boot_unix_s: None,
            ..host
        };
        assert_eq!(identity(&no_boot, 0), "Arch Linux rolling \u{b7} x86_64");
        assert_eq!(
            branded_identity(&no_boot, 0),
            "Arch Linux rolling \u{b7} x86_64"
        );
        let branded = HostInfo {
            cpu_brand: " Cortex-A76 ".to_string(),
            ..no_boot
        };
        assert_eq!(
            branded_identity(&branded, 0),
            "Arch Linux rolling \u{b7} x86_64 \u{b7} Cortex-A76"
        );
    }

    #[test]
    fn the_cpu_line_drops_what_the_host_does_not_report() {
        let host = HostInfo {
            cpu_brand: "Cortex-A76".to_string(),
            logical_cores: 4,
            ..HostInfo::default()
        };
        let sample = VitalsSample {
            core_percent: vec![1.0; 8],
            cpu_freq_mhz: Some(2_400),
            ..VitalsSample::default()
        };
        assert_eq!(
            cpu_identity(Some(&host), Some(&sample)).as_deref(),
            Some("Cortex-A76 \u{b7} 8 cores \u{b7} 2.4 GHz")
        );
        assert_eq!(
            cpu_identity(Some(&host), None).as_deref(),
            Some("Cortex-A76 \u{b7} 4 cores")
        );
        assert_eq!(cpu_identity(None, None), None);
        assert_eq!(frequency_label(800), "800 MHz");
        assert_eq!(cpu_reading(Some(&sample)), None);
    }

    #[test]
    fn extreme_timestamps_never_overflow() {
        for extreme in [i64::MIN, i64::MAX] {
            let host = HostInfo {
                boot_unix_s: Some(extreme),
                ..HostInfo::default()
            };
            for now in [i64::MIN, 0, i64::MAX] {
                let _ = identity(&host, now);
                let _ = since(extreme, now);
                let _ = since(now, extreme);
            }
        }
        assert_eq!(
            since(i64::MIN, i64::MAX),
            Duration::from_millis(i64::MAX as u64)
        );
        assert_eq!(since(i64::MAX, i64::MIN), Duration::ZERO);
    }
}
