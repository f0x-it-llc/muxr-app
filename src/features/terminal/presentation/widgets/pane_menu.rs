//! The workbench's pane menu, opened by a long press or secondary click: the verbs of the pane
//! under the finger, headed `pane N · <command>`. It speaks the terminal's own commands, and its
//! one table is both the rows and the decode of a chosen index.

use frust::icons;
use frust_glyph::{MenuEntry, menu_header, menu_item, menu_item_danger, menu_separator};

use super::super::keyrail::{FLOAT_PANE, NEXT_PANE, SPLIT_DOWN, SPLIT_RIGHT};
use super::super::term::chip::CONTENT_PASTE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaneMenuChoice {
    Copy,
    Paste,
    SplitRight,
    SplitDown,
    Zoom,
    Float,
    NextPane,
    Rename,
    NewTab,
    Close,
}

/// What decides which rows exist; a refused verb is absent, not dimmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PaneMenuFacts {
    pub header: String,
    pub has_selection: bool,
    pub can_paste: bool,
    pub read_only: bool,
    /// herdr, rex and tmux attach one pane: no zoom, no float.
    pub pane_attached: bool,
}

/// `pane N · <command>`, or `pane N` for a pane with no title.
pub(crate) fn pane_header(ordinal: usize, title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        format!("pane {ordinal}")
    } else {
        format!("pane {ordinal} \u{b7} {title}")
    }
}

fn pane_menu_table(facts: &PaneMenuFacts) -> Vec<(Option<PaneMenuChoice>, MenuEntry)> {
    let mutates = !facts.read_only;
    let layout = mutates && !facts.pane_attached;
    let mut rows = vec![(None, menu_header(facts.header.clone()))];
    let mut push = |show: bool, choice: PaneMenuChoice, entry: MenuEntry| {
        if show {
            rows.push((Some(choice), entry));
        }
    };
    push(
        facts.has_selection,
        PaneMenuChoice::Copy,
        menu_item("copy").icon(icons::CONTENT_COPY),
    );
    push(
        facts.can_paste,
        PaneMenuChoice::Paste,
        menu_item("paste").icon(CONTENT_PASTE),
    );
    push(
        mutates,
        PaneMenuChoice::SplitRight,
        menu_item("split right")
            .icon(SPLIT_RIGHT)
            .shortcut("\u{2318}D"),
    );
    push(
        mutates,
        PaneMenuChoice::SplitDown,
        menu_item("split down")
            .icon(SPLIT_DOWN)
            .shortcut("\u{21e7}\u{2318}D"),
    );
    push(
        layout,
        PaneMenuChoice::Zoom,
        menu_item("zoom pane").icon(icons::FULLSCREEN_EXPAND),
    );
    push(
        layout,
        PaneMenuChoice::Float,
        menu_item("float pane").icon(FLOAT_PANE),
    );
    push(
        true,
        PaneMenuChoice::NextPane,
        menu_item("next pane").icon(NEXT_PANE),
    );
    push(
        mutates,
        PaneMenuChoice::Rename,
        menu_item("rename pane\u{2026}").icon(icons::EDIT),
    );
    push(
        mutates,
        PaneMenuChoice::NewTab,
        menu_item("new tab here").icon(icons::ADD),
    );
    if mutates {
        rows.push((None, menu_separator()));
        rows.push((
            Some(PaneMenuChoice::Close),
            menu_item_danger("close pane").icon(icons::CLOSE),
        ));
    }
    rows
}

pub(crate) fn pane_menu(facts: &PaneMenuFacts) -> Vec<MenuEntry> {
    pane_menu_table(facts)
        .into_iter()
        .map(|(_, entry)| entry)
        .collect()
}

/// Decodes through the same table the rows came from; the index counts the header and separator.
pub(crate) fn pane_menu_choice(facts: &PaneMenuFacts, index: usize) -> Option<PaneMenuChoice> {
    pane_menu_table(facts)
        .get(index)
        .and_then(|(choice, _)| *choice)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> PaneMenuFacts {
        PaneMenuFacts {
            header: pane_header(2, "claude"),
            has_selection: false,
            can_paste: true,
            read_only: false,
            pane_attached: false,
        }
    }

    fn choices(facts: &PaneMenuFacts) -> Vec<PaneMenuChoice> {
        (0..pane_menu(facts).len())
            .filter_map(|at| pane_menu_choice(facts, at))
            .collect()
    }

    #[test]
    fn the_header_names_the_pane_and_its_command() {
        assert_eq!(pane_header(2, "claude"), "pane 2 \u{b7} claude");
        assert_eq!(pane_header(1, "  "), "pane 1");
        assert_eq!(pane_menu(&facts())[0], menu_header("pane 2 \u{b7} claude"));
    }

    #[test]
    fn a_read_write_pane_offers_every_verb_but_copy_without_a_selection() {
        let all = choices(&facts());
        assert!(!all.contains(&PaneMenuChoice::Copy));
        assert_eq!(all.last(), Some(&PaneMenuChoice::Close));
        assert_eq!(all.len(), 9);
    }

    #[test]
    fn read_only_keeps_copy_and_next_pane_only() {
        let facts = PaneMenuFacts {
            read_only: true,
            can_paste: false,
            has_selection: true,
            ..facts()
        };
        assert_eq!(
            choices(&facts),
            [PaneMenuChoice::Copy, PaneMenuChoice::NextPane]
        );
    }

    #[test]
    fn a_pane_attached_backend_has_no_zoom_or_float() {
        let facts = PaneMenuFacts {
            pane_attached: true,
            ..facts()
        };
        let all = choices(&facts);
        assert!(!all.contains(&PaneMenuChoice::Zoom));
        assert!(!all.contains(&PaneMenuChoice::Float));
        assert!(all.contains(&PaneMenuChoice::SplitRight));
    }
}
