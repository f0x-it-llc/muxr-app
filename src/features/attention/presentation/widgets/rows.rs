use std::rc::Rc;

use frust::authoring::text::FontWeight;
use frust::authoring::{BuildCtx, ChangeFlags};
use frust::{
    AnyView, CrossAxisAlignment, EdgeInsets, MainAxisAlignment, Padding, SizedBox, View, any,
    column, semantics,
};

use super::{age_of, weighted_section_title};
use crate::agents::AgentStatus;
use crate::features::attention::domain::entities::{WaitingAgent, WaitingElsewhere};
use crate::ui::agent_marks::status_dot;
use crate::ui::list_row::list_row;
use crate::ui::palette::{Palette, active_theme};
use crate::ui::spacing;

const HEADER_HEIGHT: f64 = 28.0;
const ROW_HEIGHT: f64 = 52.0;
const TITLE_SIZE: f32 = 13.0;
const PHONE_HEADER_HEIGHT: f64 = 30.0;
const PHONE_ROW_HEIGHT: f64 = 60.0;
const PHONE_TITLE_SIZE: f32 = 14.0;
const PHONE_AGE_SIZE: f32 = 11.5;
const FIRST_TINT_ALPHA: f32 = 0.09;
const FIRST_TINT_RADIUS: f64 = 12.0;
/// The slot `status_dot` fills, so rows without a mark line up.
const MARK_SLOT: f64 = 14.0;

/// The section of waiting agents, then the other servers' last counts; `None` with neither.
pub fn needs_you_rows<S, O, W>(
    items: &[WaitingAgent],
    elsewhere: &[WaitingElsewhere],
    on_open: O,
    on_switch: W,
) -> Option<NeedsYouRows<S, O, W>>
where
    S: 'static,
    O: Fn(&mut S, &WaitingAgent) + 'static,
    W: Fn(&mut S, &str) + 'static,
{
    if items.is_empty() && elsewhere.is_empty() {
        return None;
    }
    let (on_open, on_switch) = (Rc::new(on_open), Rc::new(on_switch));
    Some(NeedsYouRows {
        view: section(items, elsewhere, Surface::Sidebar, &on_open, &on_switch),
        items: items.to_vec(),
        elsewhere: elsewhere.to_vec(),
        on_open,
        on_switch,
    })
}

/// What differs between the surfaces that list the section.
#[derive(Clone, Copy, PartialEq)]
enum Surface {
    Sidebar,
    Phone,
}

impl Surface {
    fn header_height(self) -> f64 {
        match self {
            Surface::Sidebar => HEADER_HEIGHT,
            Surface::Phone => PHONE_HEADER_HEIGHT,
        }
    }

    fn title_weight(self) -> FontWeight {
        match self {
            Surface::Sidebar => FontWeight::MEDIUM,
            Surface::Phone => FontWeight::REGULAR,
        }
    }

    fn title_size(self) -> f32 {
        match self {
            Surface::Sidebar => TITLE_SIZE,
            Surface::Phone => PHONE_TITLE_SIZE,
        }
    }

    fn row_height(self) -> f64 {
        match self {
            Surface::Sidebar => ROW_HEIGHT,
            Surface::Phone => PHONE_ROW_HEIGHT,
        }
    }

    fn header_weight(self) -> FontWeight {
        match self {
            Surface::Sidebar => FontWeight::MEDIUM,
            Surface::Phone => FontWeight::REGULAR,
        }
    }
}

/// [`needs_you_rows`] as a view, at the tablet sidebar's metrics until [`NeedsYouRows::phone`].
///
/// The section is composed when this is made, so a later rebuild compares against the colours
/// the previous one was drawn with.
pub struct NeedsYouRows<S: 'static, O, W> {
    view: AnyView<S>,
    items: Vec<WaitingAgent>,
    elsewhere: Vec<WaitingElsewhere>,
    on_open: Rc<O>,
    on_switch: Rc<W>,
}

impl<S, O, W> NeedsYouRows<S, O, W>
where
    S: 'static,
    O: Fn(&mut S, &WaitingAgent) + 'static,
    W: Fn(&mut S, &str) + 'static,
{
    /// The phone home's look: taller rows, the first agent's tinted, a regular-weight header.
    pub fn phone(mut self) -> Self {
        self.view = section(
            &self.items,
            &self.elsewhere,
            Surface::Phone,
            &self.on_open,
            &self.on_switch,
        );
        self
    }
}

fn section<S, O, W>(
    items: &[WaitingAgent],
    elsewhere: &[WaitingElsewhere],
    surface: Surface,
    on_open: &Rc<O>,
    on_switch: &Rc<W>,
) -> AnyView<S>
where
    S: 'static,
    O: Fn(&mut S, &WaitingAgent) + 'static,
    W: Fn(&mut S, &str) + 'static,
{
    let header = SizedBox::<S>(None, Some(surface.header_height())).child(Padding(
        EdgeInsets::symmetric(spacing::MD, 0.0),
        column()
            .child(weighted_section_title(surface.header_weight()))
            .main_axis(MainAxisAlignment::Center),
    ));
    let waiting: Vec<_> = items
        .iter()
        .enumerate()
        .map(|(at, item)| agent_row(item, surface, at == 0, on_open))
        .collect();
    let others: Vec<_> = elsewhere
        .iter()
        .map(|server| server_row(server, surface, on_switch))
        .collect();
    any(column()
        .child(header)
        .children(waiting)
        .children(others)
        .cross_axis(CrossAxisAlignment::Stretch))
}

impl<S, O, W> View<S> for NeedsYouRows<S, O, W>
where
    S: 'static,
    O: Fn(&mut S, &WaitingAgent) + 'static,
    W: Fn(&mut S, &str) + 'static,
{
    type Element = <AnyView<S> as View<S>>::Element;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> Self::Element {
        self.view.build(ctx)
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut Self::Element,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        self.view.rebuild(&prev.view, element, ctx)
    }

    fn teardown(&self, element: &mut Self::Element, ctx: &mut BuildCtx<'_>) {
        self.view.teardown(element, ctx);
    }
}

fn agent_row<S: 'static, O: Fn(&mut S, &WaitingAgent) + 'static>(
    item: &WaitingAgent,
    surface: Surface,
    first: bool,
    on_open: &Rc<O>,
) -> impl View<S> + use<S, O> {
    let (opened, on_open) = (item.clone(), Rc::clone(on_open));
    let mut row = list_row(item.title())
        .leading(status_dot(AgentStatus::Blocked))
        .sub(item.ask())
        .height(surface.row_height())
        .title_size(surface.title_size())
        .title_weight(surface.title_weight())
        .on_press(move |state: &mut S| on_open(state, &opened));
    if surface == Surface::Phone {
        row = row.meta_size(PHONE_AGE_SIZE);
        if first {
            let colors = Palette::from_theme(&active_theme());
            row = row
                .fill(colors.warning.with_alpha(FIRST_TINT_ALPHA))
                .radius(FIRST_TINT_RADIUS);
        }
    }
    let mut hint = item.ask();
    if let Some(age) = age_of(item) {
        hint = format!("{hint}, {age}");
        row = row.meta(age);
    }
    semantics(row).button().label(item.open_label()).hint(hint)
}

fn server_row<S: 'static, W: Fn(&mut S, &str) + 'static>(
    server: &WaitingElsewhere,
    surface: Surface,
    on_switch: &Rc<W>,
) -> impl View<S> + use<S, W> {
    let (endpoint, on_switch) = (server.endpoint.clone(), Rc::clone(on_switch));
    let row = list_row(server.label.clone())
        .leading(SizedBox::<S>(Some(MARK_SLOT), Some(MARK_SLOT)))
        .sub(server.line())
        .dim(true)
        .height(surface.row_height())
        .title_size(surface.title_size())
        .title_weight(surface.title_weight())
        .on_press(move |state: &mut S| on_switch(state, &endpoint));
    semantics(row)
        .button()
        .label(server.accessibility_label())
        .hint(server.line())
}
