use std::rc::Rc;
use std::sync::Arc;

use frust::authoring::text::{FontWeight, TextOverflow};
use frust::{
    Alignment, CrossAxisAlignment, EdgeInsets, Padding, SizedBox, View, button, column, container,
    row, semantics, text,
};

use super::{KEY_SIZE, age_of, answer_key};
use crate::agents::AgentStatus;
use crate::features::attention::domain::entities::WaitingAgent;
use crate::features::attention::presentation::controller::AttentionController;
use crate::ui::agent_marks::status_dot;
use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

const OPEN: &str = "Open";
const RADIUS: f64 = 14.0;
const PREVIEW_RADIUS: f64 = 9.0;
const TITLE_SIZE: f32 = 13.5;
const META_SIZE: f32 = 11.5;
const LINE_SIZE: f32 = 11.5;
const LINE_HEIGHT: f64 = 17.0;

type OnOpen<S> = Rc<dyn Fn(&mut S, &WaitingAgent)>;

/// What a card needs besides its item.
pub struct CardActions<S: 'static> {
    /// Sends the answers.
    pub attention: Arc<AttentionController>,
    /// The label of the server the items are on.
    pub server: String,
    pub on_open: OnOpen<S>,
}

impl<S: 'static> CardActions<S> {
    pub fn new(
        attention: &Arc<AttentionController>,
        server: impl Into<String>,
        on_open: impl Fn(&mut S, &WaitingAgent) + 'static,
    ) -> CardActions<S> {
        CardActions {
            attention: Arc::clone(attention),
            server: server.into(),
            on_open: Rc::new(on_open),
        }
    }
}

/// One waiting agent with what its pane shows and the keys that answer it. A key is refused unless
/// the build that made `item` passed the current list through the controller's `waiting`, which
/// also takes the replies away after a failed write.
pub fn needs_you_card<S: 'static>(
    item: &WaitingAgent,
    actions: &CardActions<S>,
) -> impl View<S> + use<S> {
    let colors = Palette::from_theme(&active_theme());
    let (opened, on_open) = (item.clone(), Rc::clone(&actions.on_open));
    let keys: Vec<_> = item
        .answers()
        .into_iter()
        .map(|reply| answer_key(&actions.attention, item, reply, |_: &mut S, _| {}))
        .collect();
    let open = semantics(
        SizedBox::<S>(None, Some(KEY_SIZE)).child(
            button(OPEN, move |state: &mut S| on_open(state, &opened))
                .label_alignment(Alignment::CENTER),
        ),
    )
    .button()
    .label(item.open_label());
    let answers = row()
        .children(keys)
        .flex(1, SizedBox::<S>(None, None))
        .child(open)
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center);
    container(Padding(
        EdgeInsets::all(spacing::BASE),
        column()
            .child(header(item, &actions.server))
            .children(preview(item))
            .child(answers)
            .gap(spacing::MD)
            .cross_axis(CrossAxisAlignment::Stretch),
    ))
    .fill(colors.surface)
    .radius(RADIUS)
}

fn header<S: 'static>(item: &WaitingAgent, server: &str) -> impl View<S> + use<S> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let base = &theme.type_scale.body_medium;
    let title = text(item.title())
        .style(
            inked(base, colors.fg)
                .with_size(TITLE_SIZE)
                .with_weight(FontWeight::BOLD),
        )
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let meta = match age_of(item) {
        Some(age) => format!("{server} \u{b7} {age}"),
        None => server.to_string(),
    };
    row()
        .child(status_dot(AgentStatus::Blocked))
        .flex(1, title)
        .child(text(meta).style(inked(base, colors.fg_dim).with_size(META_SIZE)))
        .gap(spacing::SM)
        .cross_axis(CrossAxisAlignment::Center)
}

fn preview<S: 'static>(item: &WaitingAgent) -> Option<impl View<S> + use<S>> {
    let lines = item.preview_tail();
    if lines.is_empty() {
        return None;
    }
    let colors = Palette::from_theme(&active_theme());
    let lines: Vec<_> = lines
        .iter()
        .map(|line| {
            SizedBox::<S>(None, Some(LINE_HEIGHT)).child(
                text(line.clone())
                    .size(LINE_SIZE)
                    .color(colors.fg_muted)
                    .themed_mono_family()
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            )
        })
        .collect();
    Some(
        container(Padding(
            EdgeInsets::symmetric(spacing::MD, spacing::SM),
            column()
                .children(lines)
                .cross_axis(CrossAxisAlignment::Stretch),
        ))
        .fill(colors.void)
        .radius(PREVIEW_RADIUS),
    )
}
