//! The empty and failed-load states of the home list.

use frust::{ButtonStyle, View, button};
use frust_glyph::{EmptyStateView, empty_state};

use super::super::pages::{self, SessionsState};

pub(super) fn failed_view() -> impl View<SessionsState> {
    empty_state(
        "Couldn't load sessions",
        "Connection problem \u{2014} please try again.",
    )
    .glyph("\u{25a3}")
    .action(
        button("Retry", |state: &mut SessionsState| {
            pages::retry_first_load(state)
        })
        .style(ButtonStyle::Secondary),
    )
}

pub(super) fn no_sessions() -> EmptyStateView<SessionsState> {
    empty_state("No sessions", "Create one to start working on this server.").glyph("\u{25a3}")
}

/// The empty state's action; `read_only` turns it ghost and inert.
pub(super) fn create_button(
    label: impl Into<String>,
    read_only: bool,
    on_create: fn(&mut SessionsState),
) -> impl View<SessionsState> {
    let style = if read_only {
        ButtonStyle::Ghost
    } else {
        ButtonStyle::Primary
    };
    button(label.into(), move |state: &mut SessionsState| {
        if !read_only {
            on_create(state);
        }
    })
    .style(style)
}
