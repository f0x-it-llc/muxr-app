//! Pure readout formatters for the monitor tiles and cards: percent, bytes, rates, uptime, load,
//! temperature, a process's start and cpu time, and the load-tone class a percent falls in.

use std::time::Duration;

use frust_charts::Tone;

use crate::features::monitor::domain::entities::{DiskVolume, HostInfo};

use super::widgets::uptime_label;

const KIB: f64 = 1024.0;
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
const RATE_UNITS: [&str; 5] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
pub const NO_READING: &str = "\u{2014}";
const SEPARATOR: &str = " \u{b7} ";
const SECS_PER_MINUTE: i64 = 60;
const SECS_PER_HOUR: i64 = 3_600;
const SECS_PER_DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadTone {
    Calm,
    Busy,
    Critical,
}

pub fn load_tone(percent: f32) -> LoadTone {
    if percent >= Tone::LOAD_CRITICAL_AT {
        LoadTone::Critical
    } else if percent >= Tone::LOAD_BUSY_AT {
        LoadTone::Busy
    } else {
        LoadTone::Calm
    }
}

pub fn whole_percent(percent: f32) -> String {
    if percent.is_finite() {
        format!("{}", percent.round() as i64)
    } else {
        NO_READING.to_string()
    }
}

pub fn percent(percent: f32) -> String {
    format!("{}%", whole_percent(percent))
}

pub fn fraction_percent(part: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| (part as f64 / total as f64 * 100.0) as f32)
}

fn magnitude(value: f64) -> usize {
    let mut amount = value.max(0.0);
    let mut unit = 0;
    while amount >= KIB && unit + 1 < UNITS.len() {
        amount /= KIB;
        unit += 1;
    }
    unit
}

/// Bytes and kilobytes are whole; larger units carry one decimal below 100.
fn in_unit(value: f64, unit: usize) -> String {
    let amount = value.max(0.0) / KIB.powi(unit as i32);
    let digits = if unit >= 2 && amount < 100.0 { 1 } else { 0 };
    format!("{amount:.digits$}")
}

fn scaled(value: f64, units: [&'static str; 5]) -> (String, &'static str) {
    let unit = magnitude(value);
    (in_unit(value, unit), units[unit])
}

pub fn bytes_parts(bytes: u64) -> (String, &'static str) {
    scaled(bytes as f64, UNITS)
}

pub fn bytes(bytes: u64) -> String {
    let (amount, unit) = bytes_parts(bytes);
    format!("{amount} {unit}")
}

pub fn rate_parts(bytes_per_second: u64) -> (String, &'static str) {
    scaled(bytes_per_second as f64, RATE_UNITS)
}

pub fn rate(bytes_per_second: u64) -> String {
    let (amount, unit) = rate_parts(bytes_per_second);
    format!("{amount} {unit}")
}

/// `used / total` in the total's unit, so both halves read on one scale.
pub fn used_of(used: u64, total: u64) -> String {
    let unit = magnitude(total as f64);
    format!(
        "{} / {} {}",
        in_unit(used as f64, unit),
        in_unit(total as f64, unit),
        UNITS[unit]
    )
}

/// `used of total` in the total's unit.
pub fn used_of_total(used: u64, total: u64) -> String {
    let unit = magnitude(total as f64);
    format!(
        "{} of {} {}",
        in_unit(used as f64, unit),
        in_unit(total as f64, unit),
        UNITS[unit]
    )
}

pub fn installed(total: u64) -> String {
    format!("{} installed", bytes(total))
}

pub fn volume_count(volumes: usize) -> String {
    if volumes == 1 {
        "1 volume".to_string()
    } else {
        format!("{volumes} volumes")
    }
}

pub fn uptime(uptime: Duration) -> String {
    uptime_label(uptime)
}

pub fn load(load: f64) -> String {
    format!("{load:.2}")
}

pub fn temperature(celsius: f32) -> String {
    format!("{}\u{b0}C", celsius.round() as i64)
}

/// `HH:MM` of a Unix time moved by `offset_s` seconds from UTC.
pub fn clock(unix_s: i64, offset_s: i64) -> String {
    let of_day = unix_s.saturating_add(offset_s).rem_euclid(SECS_PER_DAY);
    format!(
        "{:02}:{:02}",
        of_day / SECS_PER_HOUR,
        of_day % SECS_PER_HOUR / SECS_PER_MINUTE
    )
}

/// `<os> <version> · <arch>`, each part the host does not report left out.
pub fn host_identity(host: &HostInfo) -> String {
    let os = format!("{} {}", host.os_name, host.os_version)
        .trim()
        .to_string();
    if host.arch.is_empty() {
        os
    } else {
        format!("{os}{SEPARATOR}{}", host.arch)
    }
}

/// `load <l1> · <cores> cores · <t>°C`, each part dropped when the host does not report it.
pub fn cpu_sub(load_one: Option<f64>, cores: Option<usize>, celsius: Option<f32>) -> String {
    let parts: Vec<String> = [
        load_one.map(|one| format!("load {}", load(one))),
        cores.map(|count| format!("{count} cores")),
        celsius.map(temperature),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        NO_READING.to_string()
    } else {
        parts.join(SEPARATOR)
    }
}

/// `of <total> · swap unused` or `· swap <used>`; a host without swap says nothing of it.
pub fn memory_sub(total: u64, swap_used: u64, swap_total: u64) -> String {
    let of = format!("of {}", bytes(total));
    if swap_total == 0 {
        of
    } else if swap_used == 0 {
        format!("{of}{SEPARATOR}swap unused")
    } else {
        format!("{of}{SEPARATOR}swap {}", bytes(swap_used))
    }
}

/// The volume with the largest used fraction; a volume of no size is left out.
pub fn fullest_volume(disks: &[DiskVolume]) -> Option<(&str, f32)> {
    disks
        .iter()
        .filter_map(|disk| {
            fraction_percent(disk.used_bytes, disk.total_bytes)
                .map(|percent| (disk.mount.as_str(), percent))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

pub fn disk_sub(mount: &str, percent: f32, volumes: usize) -> String {
    if load_tone(percent) == LoadTone::Critical {
        format!("{mount} is nearly full")
    } else if volumes == 1 {
        format!("{mount} fullest{SEPARATOR}1 volume")
    } else {
        format!("{mount} fullest{SEPARATOR}{volumes} volumes")
    }
}

pub fn network_sub(up_bps: Option<u64>) -> String {
    let up = up_bps.map_or_else(|| NO_READING.to_string(), rate);
    format!("down{SEPARATOR}{up} up")
}

pub fn traffic_totals(rx_bytes: u64, tx_bytes: u64) -> String {
    format!("{} down{SEPARATOR}{} up", bytes(rx_bytes), bytes(tx_bytes))
}

pub fn all_processes(total: Option<u32>) -> String {
    total.map_or_else(
        || "All processes".to_string(),
        |total| format!("All {total} processes"),
    )
}

/// How old the numbers on a reconnecting screen are.
pub fn stale_detail(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    let age = if secs < SECS_PER_MINUTE as u64 {
        format!("{secs}s")
    } else {
        uptime_label(elapsed)
    };
    format!("numbers are from {age} ago")
}

pub fn age(elapsed_s: i64) -> String {
    uptime_label(Duration::from_secs(u64::try_from(elapsed_s).unwrap_or(0)))
}

/// `HH:MM · <age> ago`.
pub fn started(start_unix_s: i64, now_ms: i64, offset_s: i64) -> String {
    let elapsed = (now_ms / 1_000).saturating_sub(start_unix_s);
    format!(
        "{} \u{b7} {} ago",
        clock(start_unix_s, offset_s),
        age(elapsed)
    )
}

/// Accumulated cpu time in its two largest units.
pub fn cpu_time(ms: u64) -> String {
    let secs = ms / 1_000;
    let (day, hour, minute) = (
        SECS_PER_DAY as u64,
        SECS_PER_HOUR as u64,
        SECS_PER_MINUTE as u64,
    );
    let (days, hours, minutes, seconds) = (
        secs / day,
        secs % day / hour,
        secs % hour / minute,
        secs % minute,
    );
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_tone_turns_busy_at_60_and_critical_at_85() {
        assert_eq!(load_tone(59.0), LoadTone::Calm);
        assert_eq!(load_tone(59.9), LoadTone::Calm);
        assert_eq!(load_tone(60.0), LoadTone::Busy);
        assert_eq!(load_tone(84.0), LoadTone::Busy);
        assert_eq!(load_tone(85.0), LoadTone::Critical);
        assert_eq!(load_tone(100.0), LoadTone::Critical);
    }

    #[test]
    fn percent_rounds_to_a_whole_number() {
        assert_eq!(percent(63.4), "63%");
        assert_eq!(percent(23.5), "24%");
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(f32::NAN), "\u{2014}%");
        assert_eq!(fraction_percent(1, 4), Some(25.0));
        assert_eq!(fraction_percent(1, 0), None);
    }

    #[test]
    fn bytes_use_binary_units_with_one_decimal() {
        const MIB: u64 = 1 << 20;
        const GIB: u64 = 1 << 30;
        assert_eq!(bytes(98 * GIB / 10), "9.8 GB");
        assert_eq!(bytes(184 * MIB), "184 MB");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(2 * 1024), "2 KB");
        assert_eq!(bytes(3 * 1024 * GIB / 2), "1.5 TB");
        assert_eq!(bytes_parts(12 * GIB), ("12.0".to_string(), "GB"));
        assert_eq!(used_of(GIB / 2, 8 * GIB), "0.5 / 8.0 GB");
        assert_eq!(used_of(412 * GIB, 1_000 * GIB), "412 / 1000 GB");
        assert_eq!(used_of_total(GIB / 2, 8 * GIB), "0.5 of 8.0 GB");
        assert_eq!(installed(16 * GIB), "16.0 GB installed");
        assert_eq!(volume_count(1), "1 volume");
        assert_eq!(volume_count(2), "2 volumes");
    }

    #[test]
    fn rates_read_per_second() {
        assert_eq!(rate(42 * 1024 * 1024 / 10), "4.2 MB/s");
        assert_eq!(rate(380 * 1024), "380 KB/s");
        assert_eq!(rate(0), "0 B/s");
        assert_eq!(rate_parts(96_000), ("94".to_string(), "KB/s"));
    }

    #[test]
    fn uptime_load_and_temperature_read_compactly() {
        assert_eq!(
            uptime(Duration::from_secs(12 * 86_400 + 4 * 3_600)),
            "12d 4h"
        );
        assert_eq!(load(2.413), "2.41");
        assert_eq!(temperature(54.4), "54\u{b0}C");
    }

    #[test]
    fn a_start_reads_as_its_clock_and_its_age() {
        let start = 1_790_000_000 - 1_790_000_000 % 86_400 + 14 * 3_600 + 2 * 60;
        assert_eq!(clock(start, 0), "14:02");
        assert_eq!(clock(start, 3_600), "15:02");
        assert_eq!(clock(start, -15 * 3_600), "23:02");
        assert_eq!(
            started(start, (start + 14 * 60) * 1_000, 0),
            "14:02 \u{b7} 14m ago"
        );
        assert_eq!(started(start, start * 1_000, 0), "14:02 \u{b7} <1m ago");
        assert_eq!(age(-5), "<1m");
        assert_eq!(age(3 * 86_400 + 2 * 3_600), "3d 2h");
        let _ = started(i64::MIN, i64::MAX, i64::MAX);
    }

    #[test]
    fn the_host_identity_reads_os_and_arch() {
        let host = HostInfo {
            os_name: "Manjaro Linux".to_string(),
            os_version: "26.1.3".to_string(),
            arch: "x86_64".to_string(),
            boot_unix_s: Some(1_000),
            ..HostInfo::default()
        };
        assert_eq!(host_identity(&host), "Manjaro Linux 26.1.3 \u{b7} x86_64");
        let bare = HostInfo {
            os_name: "Linux".to_string(),
            ..HostInfo::default()
        };
        assert_eq!(host_identity(&bare), "Linux");
    }

    #[test]
    fn the_cpu_sub_line_drops_what_the_host_does_not_report() {
        assert_eq!(
            cpu_sub(Some(2.41), Some(8), Some(54.2)),
            "load 2.41 \u{b7} 8 cores \u{b7} 54\u{b0}C"
        );
        assert_eq!(
            cpu_sub(Some(2.41), Some(8), None),
            "load 2.41 \u{b7} 8 cores"
        );
        assert_eq!(cpu_sub(None, Some(8), None), "8 cores");
        assert_eq!(cpu_sub(None, None, None), NO_READING);
    }

    #[test]
    fn the_memory_sub_line_names_the_total_and_the_swap() {
        const GIB: u64 = 1 << 30;
        assert_eq!(
            memory_sub(16 * GIB, 0, 4 * GIB),
            "of 16.0 GB \u{b7} swap unused"
        );
        assert_eq!(
            memory_sub(16 * GIB, GIB / 2, 4 * GIB),
            "of 16.0 GB \u{b7} swap 512 MB"
        );
        assert_eq!(memory_sub(94 * GIB, 0, 0), "of 94.0 GB");
    }

    #[test]
    fn the_disk_sub_line_reports_the_fullest_volume() {
        let volume = |mount: &str, used, total| DiskVolume {
            mount: mount.to_string(),
            used_bytes: used,
            total_bytes: total,
            ..DiskVolume::default()
        };
        let disks = [
            volume("/", 46, 100),
            volume("/data", 87, 100),
            volume("/proc", 0, 0),
        ];
        assert_eq!(fullest_volume(&disks), Some(("/data", 87.0)));
        assert_eq!(fullest_volume(&[]), None);
        assert_eq!(disk_sub("/data", 85.0, 3), "/data is nearly full");
        assert_eq!(disk_sub("/data", 84.0, 3), "/data fullest \u{b7} 3 volumes");
        assert_eq!(disk_sub("/", 10.0, 1), "/ fullest \u{b7} 1 volume");
    }

    #[test]
    fn the_network_processes_and_stale_lines_read() {
        assert_eq!(network_sub(Some(380 * 1024)), "down \u{b7} 380 KB/s up");
        assert_eq!(network_sub(None), "down \u{b7} \u{2014} up");
        assert_eq!(traffic_totals(3 * 1024, 0), "3 KB down \u{b7} 0 B up");
        assert_eq!(all_processes(Some(214)), "All 214 processes");
        assert_eq!(all_processes(None), "All processes");
        assert_eq!(
            stale_detail(Duration::from_secs(14)),
            "numbers are from 14s ago"
        );
        assert_eq!(
            stale_detail(Duration::from_secs(3 * 60 + 5)),
            "numbers are from 3m ago"
        );
    }

    #[test]
    fn cpu_time_reads_in_its_two_largest_units() {
        assert_eq!(cpu_time(0), "0s");
        assert_eq!(cpu_time(42_900), "42s");
        assert_eq!(cpu_time((6 * 60 + 12) * 1_000), "6m 12s");
        assert_eq!(cpu_time((2 * 3_600 + 5 * 60) * 1_000), "2h 5m");
        assert_eq!(cpu_time((3 * 86_400 + 4 * 3_600) * 1_000), "3d 4h");
    }
}
