//! Pure readout formatters for the monitor cards: percent, bytes, rates, uptime, load,
//! temperature, and the load-tone class a percent falls in.

use std::time::Duration;

use frust_charts::Tone;

use super::widgets::uptime_label;

const KIB: f64 = 1024.0;
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
const RATE_UNITS: [&str; 5] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
pub const NO_READING: &str = "\u{2014}";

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

pub fn uptime(uptime: Duration) -> String {
    uptime_label(uptime)
}

pub fn load(load: f64) -> String {
    format!("{load:.2}")
}

pub fn temperature(celsius: f32) -> String {
    format!("{}\u{b0}C", celsius.round() as i64)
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
}
