//! The status line's strings and tone, built from facts the caller reads. Framework-free: the
//! view layer paints the [`StatusLine`] it gets.

use crate::features::terminal::domain::feed::LinkStatus;

const PATH_SEPARATOR: &str = " \u{203a} ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DotTone {
    Neutral,
    Good,
    Warn,
    Bad,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusLine {
    /// `RW` or `VIEW ONLY`.
    pub mode_text: &'static str,
    pub server: String,
    /// `zellij › dev › agent › pane 1`.
    pub path: String,
    /// `118×40`; empty while there is no grid.
    pub size: String,
    pub latency: String,
    pub dot: DotTone,
    pub key_bar_on: bool,
}

impl StatusLine {
    /// `pane_ordinal` is one-based. `latency_ms` only reads while the link is up; a missing
    /// measurement shows a dash.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        read_only: bool,
        server_label: &str,
        crumbs: &[String],
        pane_ordinal: Option<usize>,
        grid: Option<(u16, u16)>,
        latency_ms: Option<u32>,
        link: LinkStatus,
        key_bar_on: bool,
    ) -> Self {
        let mut parts: Vec<String> = crumbs
            .iter()
            .filter(|crumb| !crumb.is_empty())
            .cloned()
            .collect();
        if let Some(ordinal) = pane_ordinal {
            parts.push(format!("pane {ordinal}"));
        }
        let latency = match link {
            LinkStatus::Connected | LinkStatus::Idle => match latency_ms {
                Some(ms) => format!("{ms}ms"),
                None => "\u{2014}".to_string(),
            },
            LinkStatus::Reconnecting => "reconnecting\u{2026}".to_string(),
            LinkStatus::Disconnected | LinkStatus::Closed => "disconnected".to_string(),
            LinkStatus::PaneGone => "no pane".to_string(),
        };
        let dot = match link {
            LinkStatus::Connected => DotTone::Good,
            LinkStatus::Idle => DotTone::Neutral,
            LinkStatus::Reconnecting => DotTone::Warn,
            LinkStatus::Disconnected | LinkStatus::Closed | LinkStatus::PaneGone => DotTone::Bad,
        };
        Self {
            mode_text: if read_only { "VIEW ONLY" } else { "RW" },
            server: server_label.to_string(),
            path: parts.join(PATH_SEPARATOR),
            size: grid
                .map(|(cols, rows)| format!("{cols}\u{d7}{rows}"))
                .unwrap_or_default(),
            latency,
            dot,
            key_bar_on,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crumbs() -> Vec<String> {
        ["zellij", "dev", "agent"].map(String::from).to_vec()
    }

    fn line(read_only: bool, grid: Option<(u16, u16)>, link: LinkStatus) -> StatusLine {
        StatusLine::build(
            read_only,
            "devbox",
            &crumbs(),
            Some(1),
            grid,
            Some(32),
            link,
            true,
        )
    }

    #[test]
    fn a_read_write_line_carries_every_field() {
        let s = line(false, Some((118, 40)), LinkStatus::Connected);
        assert_eq!(s.mode_text, "RW");
        assert_eq!(s.server, "devbox");
        assert_eq!(s.path, "zellij \u{203a} dev \u{203a} agent \u{203a} pane 1");
        assert_eq!(s.size, "118\u{d7}40");
        assert_eq!(s.latency, "32ms");
        assert_eq!(s.dot, DotTone::Good);
        assert!(s.key_bar_on);
    }

    #[test]
    fn a_read_only_line_says_view_only() {
        assert_eq!(
            line(true, None, LinkStatus::Connected).mode_text,
            "VIEW ONLY"
        );
    }

    #[test]
    fn latency_text_follows_the_link() {
        let text = |link| line(false, None, link).latency;
        assert_eq!(text(LinkStatus::Connected), "32ms");
        assert_eq!(text(LinkStatus::Idle), "32ms");
        assert_eq!(text(LinkStatus::Reconnecting), "reconnecting\u{2026}");
        assert_eq!(text(LinkStatus::Disconnected), "disconnected");
        assert_eq!(text(LinkStatus::Closed), "disconnected");
        assert_eq!(text(LinkStatus::PaneGone), "no pane");
    }

    #[test]
    fn the_dot_tone_follows_the_link() {
        let tone = |link| line(false, None, link).dot;
        assert_eq!(tone(LinkStatus::Idle), DotTone::Neutral);
        assert_eq!(tone(LinkStatus::Reconnecting), DotTone::Warn);
        assert_eq!(tone(LinkStatus::Closed), DotTone::Bad);
        assert_eq!(tone(LinkStatus::PaneGone), DotTone::Bad);
    }

    #[test]
    fn an_absent_grid_leaves_the_size_empty() {
        assert_eq!(line(false, None, LinkStatus::Connected).size, "");
    }

    #[test]
    fn a_missing_pane_ordinal_and_latency_degrade() {
        let s = StatusLine::build(
            false,
            "devbox",
            &crumbs(),
            None,
            None,
            None,
            LinkStatus::Connected,
            false,
        );
        assert_eq!(s.path, "zellij \u{203a} dev \u{203a} agent");
        assert_eq!(s.latency, "\u{2014}");
        assert!(!s.key_bar_on);
    }
}
