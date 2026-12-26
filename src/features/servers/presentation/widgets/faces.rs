//! How long ago a server was last seen, in words.

use std::time::Duration;

use crate::ui::recency;

pub fn last_seen_label(last_seen_ms: i64, now_ms: i64) -> String {
    let elapsed = (now_ms - last_seen_ms).max(0);
    let age = recency::age_label(Duration::from_millis(elapsed.unsigned_abs()));
    if age == "just now" {
        "last seen just now".to_string()
    } else {
        format!("last seen {age}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_seen_reads_the_apps_recency_wording() {
        const MIN: i64 = 60_000;
        assert_eq!(last_seen_label(1_000, 1_000), "last seen just now");
        assert_eq!(last_seen_label(0, 5 * MIN), "last seen 5 minutes ago");
        assert_eq!(
            last_seen_label(10 * MIN, 0),
            "last seen just now",
            "a future stamp never reads negative"
        );
    }
}
