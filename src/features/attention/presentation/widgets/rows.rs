use std::rc::Rc;

use frust::{
    CrossAxisAlignment, EdgeInsets, MainAxisAlignment, Padding, SizedBox, View, column, semantics,
};

use super::{age_of, section_title};
use crate::agents::AgentStatus;
use crate::features::attention::domain::entities::{WaitingAgent, WaitingElsewhere};
use crate::ui::agent_marks::status_dot;
use crate::ui::list_row::list_row;
use crate::ui::spacing;

const HEADER_HEIGHT: f64 = 30.0;
const ROW_HEIGHT: f64 = 52.0;
const TITLE_SIZE: f32 = 14.0;
/// The slot `status_dot` fills, so rows without a mark line up.
const MARK_SLOT: f64 = 14.0;

/// The section of waiting agents, then the other servers' last counts; `None` with neither.
pub fn needs_you_rows<S, O, W>(
    items: &[WaitingAgent],
    elsewhere: &[WaitingElsewhere],
    on_open: O,
    on_switch: W,
) -> Option<impl View<S> + use<S, O, W>>
where
    S: 'static,
    O: Fn(&mut S, &WaitingAgent) + 'static,
    W: Fn(&mut S, &str) + 'static,
{
    if items.is_empty() && elsewhere.is_empty() {
        return None;
    }
    let (on_open, on_switch) = (Rc::new(on_open), Rc::new(on_switch));
    let header = SizedBox::<S>(None, Some(HEADER_HEIGHT)).child(Padding(
        EdgeInsets::symmetric(spacing::MD, 0.0),
        column()
            .child(section_title())
            .main_axis(MainAxisAlignment::Center),
    ));
    let waiting: Vec<_> = items.iter().map(|item| agent_row(item, &on_open)).collect();
    let others: Vec<_> = elsewhere
        .iter()
        .map(|server| server_row(server, &on_switch))
        .collect();
    Some(
        column()
            .child(header)
            .children(waiting)
            .children(others)
            .cross_axis(CrossAxisAlignment::Stretch),
    )
}

fn agent_row<S: 'static, O: Fn(&mut S, &WaitingAgent) + 'static>(
    item: &WaitingAgent,
    on_open: &Rc<O>,
) -> impl View<S> + use<S, O> {
    let (opened, on_open) = (item.clone(), Rc::clone(on_open));
    let mut row = list_row(item.title())
        .leading(status_dot(AgentStatus::Blocked))
        .sub(item.ask())
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .on_press(move |state: &mut S| on_open(state, &opened));
    let mut hint = item.ask();
    if let Some(age) = age_of(item) {
        hint = format!("{hint}, {age}");
        row = row.meta(age);
    }
    semantics(row).button().label(item.open_label()).hint(hint)
}

fn server_row<S: 'static, W: Fn(&mut S, &str) + 'static>(
    server: &WaitingElsewhere,
    on_switch: &Rc<W>,
) -> impl View<S> + use<S, W> {
    let (endpoint, on_switch) = (server.endpoint.clone(), Rc::clone(on_switch));
    let row = list_row(server.label.clone())
        .leading(SizedBox::<S>(Some(MARK_SLOT), Some(MARK_SLOT)))
        .sub(server.line())
        .dim(true)
        .height(ROW_HEIGHT)
        .title_size(TITLE_SIZE)
        .on_press(move |state: &mut S| on_switch(state, &endpoint));
    semantics(row)
        .button()
        .label(server.accessibility_label())
        .hint(server.line())
}
