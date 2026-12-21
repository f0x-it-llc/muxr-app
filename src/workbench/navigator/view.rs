//! The navigator column: server header, backend chips, filter, view switch, the scrolling rows
//! and the vitals footer, drawn from a [`NavigatorModel`].

use std::cell::Cell;
use std::rc::Rc;

use frust::authoring::Role;
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, FocusHandle, GestureDetector, Get, GetUntracked,
    Padding, Set, SizedBox, View, any, colored_box, column, row, scroll_view, semantics, text,
};
use frust_glyph::{
    BadgeVariant, badge, glyph_chevron, glyph_kbd, glyph_search_field, segmented_control,
};

use crate::AppState;
use crate::features::sessions::di::NavigatorActions;
use crate::routes::Nav;
use crate::ui::backend_mark::MarkKind;
use crate::ui::backend_pill::{backend_pill_any, backend_pill_strip};
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;
use crate::workbench::shell::WorkbenchUi;
use crate::workbench::strip::{open_mode, open_server_menu};

use super::model::{NavView, NavigatorModel, VitalsFooter};
use super::rows::{RowCtx, agent_row, section};
use super::source::NavigatorSource;

pub const FILTER_LABEL: &str = "Filter sessions, tabs and panes";
pub const FILTER_PLACEHOLDER: &str = "sessions, tabs, panes\u{2026}";
pub const FILTER_HINT: &str = "\u{2318}P";
pub const VITALS_LABEL: &str = "Server vitals, open monitor";
const PAD_X: f64 = spacing::LG;

thread_local! {
    static FILTER_FOCUS: FocusHandle = FocusHandle::new();
    static FOCUS_SEEN: Cell<u64> = const { Cell::new(0) };
}

fn pad(view: impl View<AppState>, top: f64, bottom: f64) -> impl View<AppState> {
    Padding(
        EdgeInsets {
            left: PAD_X,
            top,
            right: PAD_X,
            bottom,
        },
        view,
    )
}

pub fn server_menu_label(server: &str) -> String {
    format!("{server} server menu")
}

/// The navigator column's content. Without a connected server there is nothing to list yet.
pub fn navigator_view(
    nav: &Nav,
    inner: &frust::NavigatorController<AppState>,
    source: &Rc<NavigatorSource>,
) -> impl View<AppState> + use<> {
    let Some(model) = source.model() else {
        return any(colored_box::<AppState>());
    };
    let colors = Palette::from_theme(&active_theme());
    let requests = WorkbenchUi::ensure().filter_focus_requests.get();
    FILTER_FOCUS.with(|handle| {
        if FOCUS_SEEN.with(|seen| seen.replace(requests)) != requests {
            handle.request();
        }
    });
    let attached = source.attached.get().map(|view| view.session_id.clone());
    let ctx = Rc::new(RowCtx {
        actions: NavigatorActions::new(inner, source.sessions().controller),
        nav: nav.clone(),
        attached,
        read_only: model.header.read_only,
        colors,
    });
    let list = match model.view {
        NavView::Sessions => model
            .sections
            .iter()
            .flat_map(|group| section(group, &ctx))
            .collect::<Vec<_>>(),
        NavView::Agents => model
            .agents
            .iter()
            .map(|row| agent_row(row, &ctx))
            .collect(),
    };
    let mut rows = column::<AppState>().cross_axis(CrossAxisAlignment::Stretch);
    for view in list {
        rows = rows.child(view);
    }
    let mut body = column::<AppState>()
        .cross_axis(CrossAxisAlignment::Stretch)
        .child(header(&model, nav, &ctx.colors))
        .child(chips(&model, &ctx.colors))
        .child(filter(source))
        .child(view_switch(&model, source))
        .flex(
            1,
            scroll_view(Padding(EdgeInsets::symmetric(spacing::SM, 0.0), rows)),
        );
    if let Some(foot) = footer(&model.footer, nav, &ctx.colors) {
        body = body.child(foot);
    }
    any(body)
}

fn header(model: &NavigatorModel, nav: &Nav, colors: &Palette) -> impl View<AppState> + use<> {
    let theme = active_theme();
    let head = &model.header;
    let title = row::<AppState>()
        .cross_axis(CrossAxisAlignment::Center)
        .child(frust_glyph::status_dot(BadgeVariant::Success))
        .child(SizedBox::<AppState>(Some(spacing::SM), None))
        .child(text(head.label.clone()).style(inked(&theme.type_scale.title_small, colors.fg)))
        .child(SizedBox::<AppState>(Some(spacing::SM), None))
        .child(glyph_chevron(true))
        .child(SizedBox::<AppState>(Some(spacing::SM), None))
        .child(badge(head.posture, BadgeVariant::Warning));
    let detail = text(format!("{} \u{b7} {}", head.version, head.latency))
        .style(inked(&theme.type_scale.label_small, colors.fg_dim));
    let nav = nav.clone();
    let press = GestureDetector(pad(
        column::<AppState>()
            .cross_axis(CrossAxisAlignment::Start)
            .child(title)
            .child(detail),
        spacing::LG,
        spacing::SM,
    ))
    .on_tap(move |state: &mut AppState| open_server_menu(state, &nav));
    semantics(press)
        .label(server_menu_label(&head.label))
        .role(Role::Button)
}

/// The phone strip's backend pills, scrolling sideways with a fade to the column.
fn chips(model: &NavigatorModel, colors: &Palette) -> impl View<AppState> + use<> {
    let pills = model
        .header
        .chips
        .iter()
        .map(|chip| {
            backend_pill_any::<AppState>(
                MarkKind::from(chip.backend),
                chip.label,
                &chip.version,
                colors,
            )
        })
        .collect();
    pad(backend_pill_strip(pills, colors.surface), 0.0, spacing::SM)
}

fn filter(source: &Rc<NavigatorSource>) -> impl View<AppState> + use<> {
    let signal = source.filter;
    let handle = FILTER_FOCUS.with(Clone::clone);
    pad(
        glyph_search_field::<AppState>(signal.get_untracked(), move |_state, typed: String| {
            signal.set(typed)
        })
        .placeholder(FILTER_PLACEHOLDER)
        .semantics_label(FILTER_LABEL)
        .trailing(glyph_kbd(FILTER_HINT))
        .focus_handle(handle),
        0.0,
        spacing::SM,
    )
}

pub fn switch_labels(model: &NavigatorModel) -> [String; 2] {
    let agents = model
        .header
        .agents
        .as_ref()
        .map_or(0, |agents| agents.total);
    [
        format!("sessions {}", model.header.session_count),
        format!("agents {agents}"),
    ]
}

fn view_switch(
    model: &NavigatorModel,
    source: &Rc<NavigatorSource>,
) -> impl View<AppState> + use<> {
    let view = source.view;
    let selected = usize::from(model.view == NavView::Agents);
    pad(
        segmented_control::<AppState, _>(
            switch_labels(model).to_vec(),
            selected,
            move |_state, index| {
                view.set(if index == 0 {
                    NavView::Sessions
                } else {
                    NavView::Agents
                })
            },
        ),
        0.0,
        spacing::SM,
    )
}

fn footer(footer: &VitalsFooter, nav: &Nav, colors: &Palette) -> Option<AnyView<AppState>> {
    let theme = active_theme();
    let style = &theme.type_scale.label_small;
    let line = |name: &str, value: &str| {
        row::<AppState>()
            .child(text(name.to_string()).style(inked(style, colors.fg_dim)))
            .child(SizedBox::<AppState>(Some(spacing::BASE), None))
            .child(text(value.to_string()).style(inked(style, colors.fg)))
    };
    let content = match footer {
        VitalsFooter::Hidden => return None,
        VitalsFooter::Readings { cpu, memory, disk } => column::<AppState>()
            .cross_axis(CrossAxisAlignment::Start)
            .child(line("cpu", cpu))
            .child(line("mem", memory))
            .child(line("disk", disk)),
        VitalsFooter::Waiting => column::<AppState>().child(line("vitals", "\u{2026}")),
        VitalsFooter::Teaser => column::<AppState>().child(line("vitals", "Pro")),
    };
    let nav = nav.clone();
    let press = GestureDetector(pad(content, spacing::LG, spacing::LG)).on_tap(
        move |state: &mut AppState| {
            open_mode(state, &nav, crate::workbench::mode::StageMode::Monitor)
        },
    );
    Some(any(semantics(press).label(VITALS_LABEL).role(Role::Button)))
}
