//! The "Keyboard shortcuts" sheet: every bound command of the registry with its chord.
//! [`ShortcutsSync`] shows it on the frame's own navigator while `WorkbenchUi::shortcuts_open`.

use std::cell::{Cell, RefCell};

use frust::authoring::text::TextOverflow;
use frust::{
    Chord, Component, ConstrainedBox, CrossAxisAlignment, Get, GetUntracked, NavigatorController,
    PopResult, Set, SizedBox, View, column, row, scroll_view, semantics, spawn_local, text,
};
use frust_glyph::{glyph_dialog, glyph_kbd, show_glyph_dialog};

use crate::AppState;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

use super::commands::{COMMANDS, CommandId, command};
use super::shell::WorkbenchUi;

pub const SHORTCUTS_TITLE: &str = "Keyboard shortcuts";

const ROW_HEIGHT: f64 = 32.0;
const ROW_SIZE: f32 = 13.0;
const LEAD_SIZE: f32 = 12.5;
const COLUMN_GAP: f64 = spacing::XL;
/// The dialog's height besides the rows: margins, padding, title and lead.
const CHROME: f64 = 160.0;
const FALLBACK_HEIGHT: f64 = 834.0;

/// Which modifier the app's own chords take, in the chord renderer's words.
pub fn lead_line() -> String {
    let chord = command(CommandId::GoToAnything)
        .and_then(|command| command.chord)
        .and_then(|chord| Chord::parse(chord).ok())
        .map(|chord| chord.display())
        .unwrap_or_default();
    let modifier = chord.trim_end_matches('K').trim_end_matches('+');
    format!("{modifier} belongs to Muxr. ctrl and alt go to the terminal.")
}

/// Each bound command's label and chord as the sheet shows them, in registry order.
pub fn shortcut_rows() -> Vec<(&'static str, String)> {
    COMMANDS
        .iter()
        .filter_map(|command| {
            let chord = Chord::parse(command.chord?).ok()?;
            Some((command.label, chord.display()))
        })
        .collect()
}

thread_local! {
    static NAV: RefCell<Option<NavigatorController<AppState>>> = const { RefCell::new(None) };
    static SHOWN: Cell<bool> = const { Cell::new(false) };
}

fn navigator() -> NavigatorController<AppState> {
    NAV.with(|cell| {
        cell.borrow_mut()
            .get_or_insert_with(NavigatorController::new)
            .clone()
    })
}

/// Where the frame mounts the sheet's navigator: its root page is empty and takes no input.
pub fn shortcuts_host() -> impl View<AppState> {
    frust::navigator(&navigator(), || SizedBox::<AppState>(Some(0.0), Some(0.0)))
}

/// Opens and closes the sheet as it is wanted. Zero size; leaving the frame takes it along.
pub struct ShortcutsSync {
    pub ui: WorkbenchUi,
    pub window_height: Option<f64>,
}

pub struct SyncGuard(WorkbenchUi);

impl Drop for SyncGuard {
    fn drop(&mut self) {
        if SHOWN.replace(false) {
            navigator().pop();
        }
        if self.0.shortcuts_open.try_get_untracked() == Some(true) {
            self.0.shortcuts_open.set(false);
        }
    }
}

impl Component for ShortcutsSync {
    type State = SyncGuard;

    fn init(&self) -> SyncGuard {
        SyncGuard(self.ui)
    }

    fn build(&self, _state: &mut SyncGuard) -> impl View<SyncGuard> {
        let open = self.ui.shortcuts_open.get();
        let (ui, height) = (self.ui, self.window_height.unwrap_or(FALLBACK_HEIGHT));
        // A task: the push must not run inside a build.
        spawn_local(async move { sync(ui, height, open) });
        SizedBox::<SyncGuard>(Some(0.0), Some(0.0))
    }
}

fn sync(ui: WorkbenchUi, window_height: f64, open: bool) {
    let shown = SHOWN.get();
    if open && !shown {
        SHOWN.set(true);
        show_glyph_dialog(
            &navigator(),
            move || {
                glyph_dialog()
                    .title(SHORTCUTS_TITLE)
                    .content(sheet(window_height))
            },
            move |_: &mut AppState, _: PopResult| {
                SHOWN.set(false);
                if ui.shortcuts_open.try_get_untracked() == Some(true) {
                    ui.shortcuts_open.set(false);
                }
            },
        );
    } else if !open && shown {
        SHOWN.set(false);
        navigator().pop();
    }
}

fn sheet(window_height: f64) -> impl View<AppState> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let lead = text(lead_line())
        .style(inked(&theme.type_scale.label_small, colors.fg_muted).with_size(LEAD_SIZE));
    let rows = shortcut_rows();
    let mut grid = column::<AppState>().cross_axis(CrossAxisAlignment::Stretch);
    for pair in rows.chunks(2) {
        let right = pair.get(1).map(|right| entry(right, &colors));
        let mut line = row::<AppState>()
            .flex(1, entry(&pair[0], &colors))
            .gap(COLUMN_GAP)
            .cross_axis(CrossAxisAlignment::Center);
        line = match right {
            Some(right) => line.flex(1, right),
            None => line.flex(1, SizedBox::<AppState>(None, None)),
        };
        grid = grid.child(line);
    }
    let room = (window_height - CHROME).max(ROW_HEIGHT * 4.0);
    column::<AppState>()
        .child(lead)
        .child(
            ConstrainedBox()
                .max_height(room)
                .child(scroll_view(grid).shrink_wrap(true)),
        )
        .gap(spacing::MD)
        .cross_axis(CrossAxisAlignment::Stretch)
}

fn entry((label, chord): &(&'static str, String), colors: &Palette) -> impl View<AppState> + use<> {
    let style = inked(&active_theme().type_scale.body_medium, colors.fg).with_size(ROW_SIZE);
    let name = text(*label)
        .style(style)
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let content = row::<AppState>()
        .flex(1, name)
        .child(glyph_kbd(chord.clone()))
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);
    semantics(SizedBox::<AppState>(None, Some(ROW_HEIGHT)).child(content))
        .merged(true)
        .label(format!("{label}, {chord}"))
}
