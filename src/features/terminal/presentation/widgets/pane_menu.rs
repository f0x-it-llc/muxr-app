//! The pane menu a long press or secondary click opens: a Glyph menu on the workbench, a two-column
//! grid on a phone. One table decides the verbs of both, and decodes the menu's chosen index.

use std::cell::RefCell;
use std::rc::Rc;

use frust::authoring::Rect;
use frust::{
    AnyView, Axis, CrossAxisAlignment, FlexView, IconData, NavigatorController, PageToken,
    PushOptions, SizedBox, TransitionSpec, View, any, container, flexible, icons, inflexible,
    spawn_local, stack,
};
use frust_glyph::{
    MenuEntry, glyph_popover, menu_header, menu_item, menu_item_danger, menu_separator,
};

use crate::AppState;
use crate::ui::action_icons::cell_mark;
use crate::ui::list_row::list_row;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::sheet::SCRIM_ALPHA;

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
        menu_item("copy").icon(cell_icon(PaneMenuChoice::Copy)),
    );
    push(
        facts.can_paste,
        PaneMenuChoice::Paste,
        menu_item("paste").icon(cell_icon(PaneMenuChoice::Paste)),
    );
    push(
        mutates,
        PaneMenuChoice::SplitRight,
        menu_item("split right")
            .icon(cell_icon(PaneMenuChoice::SplitRight))
            .shortcut("\u{2318}D"),
    );
    push(
        mutates,
        PaneMenuChoice::SplitDown,
        menu_item("split down")
            .icon(cell_icon(PaneMenuChoice::SplitDown))
            .shortcut("\u{21e7}\u{2318}D"),
    );
    push(
        layout,
        PaneMenuChoice::Zoom,
        menu_item("zoom pane").icon(cell_icon(PaneMenuChoice::Zoom)),
    );
    push(
        layout,
        PaneMenuChoice::Float,
        menu_item("float pane").icon(cell_icon(PaneMenuChoice::Float)),
    );
    push(
        true,
        PaneMenuChoice::NextPane,
        menu_item("next pane").icon(cell_icon(PaneMenuChoice::NextPane)),
    );
    push(
        mutates,
        PaneMenuChoice::Rename,
        menu_item("rename pane\u{2026}").icon(cell_icon(PaneMenuChoice::Rename)),
    );
    push(
        mutates,
        PaneMenuChoice::NewTab,
        menu_item("new tab here").icon(cell_icon(PaneMenuChoice::NewTab)),
    );
    if mutates {
        rows.push((None, menu_separator()));
        rows.push((
            Some(PaneMenuChoice::Close),
            menu_item_danger("close pane").icon(cell_icon(PaneMenuChoice::Close)),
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

/// One verb's icon, the same in the menu and the grid.
fn cell_icon(choice: PaneMenuChoice) -> IconData {
    match choice {
        PaneMenuChoice::Copy => icons::CONTENT_COPY.into(),
        PaneMenuChoice::Paste => CONTENT_PASTE.into(),
        PaneMenuChoice::SplitRight => SPLIT_RIGHT.into(),
        PaneMenuChoice::SplitDown => SPLIT_DOWN.into(),
        PaneMenuChoice::Zoom => icons::FULLSCREEN_EXPAND.into(),
        PaneMenuChoice::Float => FLOAT_PANE.into(),
        PaneMenuChoice::NextPane => NEXT_PANE.into(),
        PaneMenuChoice::Rename => icons::EDIT.into(),
        PaneMenuChoice::NewTab => icons::ADD.into(),
        PaneMenuChoice::Close => icons::CLOSE.into(),
    }
}

/// The phone grid's cells: the table's verbs in its order, in the grid's own words.
fn pane_menu_cells(facts: &PaneMenuFacts) -> Vec<(PaneMenuChoice, &'static str)> {
    pane_menu_table(facts)
        .into_iter()
        .filter_map(|(choice, _)| choice)
        .map(|choice| (choice, cell_label(choice)))
        .collect()
}

fn cell_label(choice: PaneMenuChoice) -> &'static str {
    match choice {
        PaneMenuChoice::Copy => "Copy",
        PaneMenuChoice::Paste => "Paste",
        PaneMenuChoice::SplitRight => "Split right",
        PaneMenuChoice::SplitDown => "Split down",
        PaneMenuChoice::Zoom => "Zoom",
        PaneMenuChoice::Float => "Float",
        PaneMenuChoice::NextPane => "Next pane",
        PaneMenuChoice::Rename => "Rename",
        PaneMenuChoice::NewTab => "New tab here",
        PaneMenuChoice::Close => "Close pane",
    }
}

/// The popover pads its content by 12, so the panel comes out 328 wide: room for each cell's mark
/// beside its longest word.
const GRID_WIDTH: f64 = 304.0;
const PANEL_WIDTH: f64 = 328.0;
const CELL_HEIGHT: f64 = 46.0;
const CELL_GAP: f64 = 2.0;
const CELL_WORD: f32 = 13.5;

type PressCell = Rc<dyn Fn(PaneMenuChoice)>;

fn grid_cell(
    choice: PaneMenuChoice,
    label: &'static str,
    colors: &Palette,
    press: &PressCell,
) -> AnyView<AppState> {
    let danger = choice == PaneMenuChoice::Close;
    let ink = if danger { colors.error } else { colors.fg };
    let press = Rc::clone(press);
    any(list_row::<AppState>(label)
        .height(CELL_HEIGHT)
        .title_size(CELL_WORD)
        .title_ink(ink)
        .leading(cell_mark(cell_icon(choice), danger))
        .on_press(move |_app: &mut AppState| press(choice)))
}

fn grid(
    cells: &[(PaneMenuChoice, &'static str)],
    colors: &Palette,
    press: &PressCell,
) -> impl View<AppState> {
    let rows = cells
        .chunks(2)
        .map(|pair| {
            let mut row: Vec<_> = pair
                .iter()
                .map(|(choice, label)| flexible(1, grid_cell(*choice, label, colors, press)))
                .collect();
            if row.len() == 1 {
                row.push(flexible(1, SizedBox::<AppState>(None, Some(0.0))));
            }
            inflexible(FlexView::new(Axis::Horizontal, row).gap(CELL_GAP))
        })
        .collect();
    SizedBox::<AppState>(Some(GRID_WIDTH), None).child(
        FlexView::new(Axis::Vertical, rows)
            .gap(CELL_GAP)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

/// The open grid: which terminal's it is, and its page.
type OpenGrid = (usize, PageToken);

thread_local! {
    static OPEN_GRID: RefCell<Option<OpenGrid>> = const { RefCell::new(None) };
}

/// Pushes the phone's grid beside `anchor` over a scrim. A cell closes it before it runs; a tap
/// outside the panel closes it alone.
pub(crate) fn show_pane_grid(
    nav: &NavigatorController<AppState>,
    owner: usize,
    anchor: Rect,
    facts: &PaneMenuFacts,
    on_choice: impl Fn(PaneMenuChoice) + 'static,
) {
    let token = PageToken::new();
    OPEN_GRID.with(|open| *open.borrow_mut() = Some((owner, token.clone())));
    let header = facts.header.clone();
    let cells = pane_menu_cells(facts);
    let on_choice: PressCell = Rc::new(on_choice);
    let (page_nav, page_token) = (nav.clone(), token.clone());
    nav.push_with_options(
        move || {
            let colors = Palette::from_theme(&active_theme());
            let (close_nav, close_token) = (page_nav.clone(), page_token.clone());
            let close: Rc<dyn Fn()> = Rc::new(move || close_nav.pop_page(&close_token));
            let (chosen, on_choice) = (Rc::clone(&close), Rc::clone(&on_choice));
            let press: PressCell = Rc::new(move |choice| {
                chosen();
                on_choice(choice);
            });
            let scrim = container(SizedBox::<AppState>(
                Some(f64::INFINITY),
                Some(f64::INFINITY),
            ))
            .fill(colors.void.with_alpha(SCRIM_ALPHA));
            let panel = glyph_popover(anchor, grid(&cells, &colors, &press))
                .max_width(PANEL_WIDTH)
                .offset(0.0)
                .semantics_label(header.clone())
                .on_close(move || close());
            any(stack().child(scrim).child(panel))
        },
        PushOptions::transparent()
            .transition(TransitionSpec::NONE)
            .token(token),
    );
}

/// Closes `owner`'s grid once its window is no longer Compact; the terminal page calls this from
/// every build.
pub(crate) fn close_grid_off_compact(
    nav: &NavigatorController<AppState>,
    owner: usize,
    tablet: bool,
) {
    if !tablet {
        return;
    }
    let open = OPEN_GRID.with(|open| open.borrow_mut().take_if(|(of, _)| *of == owner));
    if let Some((_, token)) = open {
        let nav = nav.clone();
        spawn_local(async move { nav.pop_page(&token) });
    }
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
    fn the_grid_lists_the_menus_verbs_in_order_in_sentence_case() {
        let all = PaneMenuFacts {
            has_selection: true,
            ..facts()
        };
        let labels: Vec<&str> = pane_menu_cells(&all)
            .iter()
            .map(|(_, word)| *word)
            .collect();
        assert_eq!(
            labels,
            [
                "Copy",
                "Paste",
                "Split right",
                "Split down",
                "Zoom",
                "Float",
                "Next pane",
                "Rename",
                "New tab here",
                "Close pane",
            ]
        );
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
