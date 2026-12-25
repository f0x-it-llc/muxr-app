//! The room the health bands take at the top of the stage body, over every notice the terminal
//! draws there.

use crate::features::terminal::domain::feed::LinkStatus;

/// Height of one health band (the read-only notice, the link alert).
pub const BAND_HEIGHT: f64 = 64.0;

/// The height the terminal's bands take below the stage's top edge: one band per notice.
pub fn band_reserve(read_only: bool, link: Option<LinkStatus>) -> f64 {
    let link_band = matches!(
        link,
        Some(LinkStatus::Reconnecting | LinkStatus::Disconnected | LinkStatus::Closed)
    );
    BAND_HEIGHT * (usize::from(read_only) + usize::from(link_band)) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_notice_takes_one_band() {
        assert_eq!(band_reserve(false, Some(LinkStatus::Connected)), 0.0);
        assert_eq!(band_reserve(true, None), BAND_HEIGHT);
        assert_eq!(
            band_reserve(true, Some(LinkStatus::Disconnected)),
            2.0 * BAND_HEIGHT
        );
    }
}
