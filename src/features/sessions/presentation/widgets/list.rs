//! The list's sections of backend groups, shared by the phone list and the Tablet master column,
//! the empty state's create entry point, the failed-load Retry and the [`master_detail`] row.

use frust::{
    Align, Alignment, AnyView, Axis, ButtonStyle, CrossAxisAlignment, EdgeInsets, FlexView,
    Padding, SizedBox, View, any, button, colored_box, container, flexible, inflexible, row,
    safe_area, text,
};
use frust_glyph::empty_state;

use crate::features::sessions::domain::entities::{Session, SessionBackend};
use crate::features::sessions::domain::groups::group_by_backend;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, inked};
use crate::ui::spacing;

use super::super::pages::{self, SessionsState};
use super::backend_group::backend_group;
use super::session_row::ListMode;
use super::{LoadPhase, active_theme, centered_row, gapped_column};

const MULTIPLEXERS_LABEL: &str = "MULTIPLEXERS";
const SECTION_GAP: f64 = spacing::MD;
const LOADING_PAD: f64 = 13.0;
const NEW_SESSION_PLUS: &str = "+";
const NEW_SESSION_LABEL: &str = "new session";
const LOADING_LABEL: &str = "loading sessions\u{2026}";
/// Design constants (Penpot 12 · Cockpit tablet master column).
const COLUMN_WIDTH_FULL: f64 = 340.0;
const COLUMN_WIDTH_COLLAPSED: f64 = 240.0;
const COLUMN_PAD_X: f64 = spacing::BASE;
const COLUMN_PAD_Y: f64 = spacing::LG;
const COLUMN_GAP: f64 = spacing::SM;

/// One muted line under the list until the first load settles; nothing here is pressable.
pub(in crate::features::sessions::presentation) fn loading_view(
    colors: &Palette,
) -> impl View<SessionsState> {
    let theme = active_theme();
    Padding(
        EdgeInsets::all(LOADING_PAD),
        Align(
            Alignment::CENTER,
            text(LOADING_LABEL).style(inked(&theme.type_scale.body_small, colors.fg_dim)),
        ),
    )
}

/// One titled block of the list; a later section is one more entry in the list's sections.
struct Section {
    label: &'static str,
    summary: String,
    content: Vec<AnyView<SessionsState>>,
}

fn sessions_summary(count: usize) -> String {
    if count == 1 {
        "1 session".to_string()
    } else {
        format!("{count} sessions")
    }
}

/// The phone list's pieces in stagger order: one per section, then [`loading_view`] until the first
/// load settles. A server with no backend and no session keeps the full-screen [`empty_view`]; a failed
/// first load is the Retry state instead.
pub(in crate::features::sessions::presentation) fn compact_list_pieces(
    sessions: &[Session],
    available: &[SessionBackend],
    phase: LoadPhase,
    read_only: bool,
    collapsed: &[SessionBackend],
    colors: &Palette,
) -> Vec<AnyView<SessionsState>> // erasure: keep accumulator into Vec<AnyView>
{
    grouped_pieces(
        sessions,
        available,
        phase,
        read_only,
        collapsed,
        ListMode::Phone,
        colors,
    )
}

/// The phone list's pieces with rows that select instead of attaching, `selected` marked.
pub(in crate::features::sessions::presentation) fn tablet_list_pieces(
    sessions: &[Session],
    available: &[SessionBackend],
    phase: LoadPhase,
    read_only: bool,
    collapsed: &[SessionBackend],
    selected: Option<&str>,
    colors: &Palette,
) -> Vec<AnyView<SessionsState>> // erasure: keep accumulator into Vec<AnyView>
{
    grouped_pieces(
        sessions,
        available,
        phase,
        read_only,
        collapsed,
        ListMode::Tablet { selected },
        colors,
    )
}

fn grouped_pieces(
    sessions: &[Session],
    available: &[SessionBackend],
    phase: LoadPhase,
    read_only: bool,
    collapsed: &[SessionBackend],
    mode: ListMode<'_>,
    colors: &Palette,
) -> Vec<AnyView<SessionsState>> // erasure: keep accumulator into Vec<AnyView>
{
    if phase == LoadPhase::Failed {
        return vec![any(failed_view())];
    }
    if sessions.is_empty() {
        if phase == LoadPhase::Loading {
            return vec![any(loading_view(colors))];
        }
        if available.is_empty() {
            let creatable = pages::default_backend(available).is_some();
            return vec![any(empty_view(read_only, creatable))];
        }
    }
    let sections = [multiplexers(
        sessions, available, read_only, collapsed, mode, colors,
    )];
    let mut pieces: Vec<AnyView<SessionsState>> = sections
        .into_iter()
        .map(|section| any(section_view(section, colors)))
        .collect();
    if phase == LoadPhase::Loading {
        pieces.push(any(loading_view(colors)));
    }
    pieces
}

fn multiplexers(
    sessions: &[Session],
    available: &[SessionBackend],
    read_only: bool,
    collapsed: &[SessionBackend],
    mode: ListMode<'_>,
    colors: &Palette,
) -> Section {
    let content = group_by_backend(sessions, available)
        .iter()
        .map(|group| {
            let folded = collapsed.contains(&group.backend);
            any(backend_group(group, folded, read_only, mode, colors))
        })
        .collect();
    Section {
        label: MULTIPLEXERS_LABEL,
        summary: sessions_summary(sessions.len()),
        content,
    }
}

fn section_view(section: Section, colors: &Palette) -> impl View<SessionsState> {
    let theme = active_theme();
    let style = inked(&theme.type_scale.label_small, colors.fg_dim);
    let head = centered_row(vec![
        inflexible(text(section.label).style(style.clone())),
        flexible(1, SizedBox::<SessionsState>(None, None)),
        inflexible(text(section.summary).style(style)),
    ]);
    let mut parts: Vec<AnyView<SessionsState>> = vec![any(head)]; // erasure: keep accumulator into Vec<AnyView>
    parts.extend(section.content);
    gapped_column(parts, SECTION_GAP)
}

pub(in crate::features::sessions::presentation) fn tablet_list(
    pieces: Vec<AnyView<SessionsState>>,
) -> impl View<SessionsState> {
    Padding(
        EdgeInsets::symmetric(COLUMN_PAD_X, COLUMN_PAD_Y),
        gapped_column(pieces, COLUMN_GAP),
    )
}

/// The server strip with the vitals row under it when there is one; one band, so the list beside it keeps its slot.
pub(in crate::features::sessions::presentation) fn header_band(
    strip: impl View<SessionsState>,
    vitals: Option<AnyView<SessionsState>>,
) -> impl View<SessionsState> {
    let mut rows = vec![inflexible(any(strip))];
    rows.extend(vitals.map(inflexible));
    FlexView::new(Axis::Vertical, rows).cross_axis(CrossAxisAlignment::Stretch)
}

pub(in crate::features::sessions::presentation) fn master_detail(
    strip: impl View<SessionsState>,
    list: impl View<SessionsState>,
    detail: impl View<SessionsState>,
    full: bool,
    colors: &Palette,
) -> impl View<SessionsState> {
    let side = vec![inflexible(strip), flexible(1, list)];
    let side =
        container(FlexView::new(Axis::Vertical, side).cross_axis(CrossAxisAlignment::Stretch))
            .fill(colors.surface);
    let width = if full {
        COLUMN_WIDTH_FULL
    } else {
        COLUMN_WIDTH_COLLAPSED
    };
    let edge = colored_box::<SessionsState>()
        .size(HAIRLINE, 0.0)
        .fill(colors.rule);
    let body = row()
        .child(SizedBox::<SessionsState>(Some(width), None).child(side))
        .child(edge)
        .flex(1, detail)
        .cross_axis(CrossAxisAlignment::Stretch);
    safe_area(body).top(false)
}

fn failed_view() -> impl View<SessionsState> {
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

/// `read_only` turns the action ghost and inert; with no group behind it, a create takes the page's
/// default backend, and with no creatable backend there is no action.
pub(in crate::features::sessions::presentation) fn empty_view(
    read_only: bool,
    creatable: bool,
) -> impl View<SessionsState> {
    let style = if read_only {
        ButtonStyle::Ghost
    } else {
        ButtonStyle::Primary
    };
    let empty =
        empty_state("No sessions", "Create one to start working on this server.").glyph("\u{25a3}");
    if !creatable {
        return empty;
    }
    empty.action(
        button(
            format!("{NEW_SESSION_PLUS} {NEW_SESSION_LABEL}"),
            move |state: &mut SessionsState| {
                if !read_only {
                    pages::open_create_dialog(state);
                }
            },
        )
        .style(style),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_section_summary_counts_sessions_in_the_singular_and_plural() {
        assert_eq!(sessions_summary(0), "0 sessions");
        assert_eq!(sessions_summary(1), "1 session");
        assert_eq!(sessions_summary(7), "7 sessions");
    }
}
