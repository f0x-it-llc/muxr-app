//! The inline notice row: a tone-coloured title, an optional detail and an optional trailing
//! action. A bordered `frust::container` rather than `frust_glyph::alert_with` or `glyph_card`,
//! whose tones, role and border colour are fixed.

use std::rc::Rc;

use frust::authoring::Role;
use frust::authoring::text::{FontWeight, TextStyle};
use frust::icons::CHEVRON_RIGHT;
use frust::{
    AnyView, Color, ConstrainedBox, CrossAxisAlignment, EdgeInsets, GestureDetector, Padding,
    SizedBox, View, any, column, container, icon, row, semantics, text,
};

use crate::ui::palette::{Palette, active_theme, inked};
use crate::ui::spacing;

const MIN_HEIGHT: f64 = 44.0;
const RADIUS: f64 = 12.0;
const BORDER_WIDTH: f64 = 1.0;
const BORDER_ALPHA: f32 = 0.35;
const PAD_X: f64 = spacing::MD;
const PAD_Y: f64 = 6.0;
const LINE_GAP: f64 = 2.0;
const ACTION_GAP: f64 = 10.0;
const TITLE_SIZE: f32 = 12.5;
const DETAIL_SIZE: f32 = 11.5;
const CHEVRON_SIZE: f64 = 12.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoticeTone {
    Link,
    Danger,
    Info,
    Neutral,
}

impl NoticeTone {
    fn color(self, colors: &Palette) -> Color {
        match self {
            NoticeTone::Link => colors.warning,
            NoticeTone::Danger => colors.error,
            NoticeTone::Info => colors.cyan,
            NoticeTone::Neutral => colors.fg,
        }
    }
}

pub struct NoticeAction<S> {
    pub label: String,
    pub on_tap: Rc<dyn Fn(&mut S)>,
}

pub struct NoticeSpec<S> {
    pub tone: NoticeTone,
    pub title: String,
    pub detail: Option<String>,
    pub action: Option<NoticeAction<S>>,
}

impl<S> Clone for NoticeAction<S> {
    fn clone(&self) -> Self {
        NoticeAction {
            label: self.label.clone(),
            on_tap: Rc::clone(&self.on_tap),
        }
    }
}

impl<S> Clone for NoticeSpec<S> {
    fn clone(&self) -> Self {
        NoticeSpec {
            tone: self.tone,
            title: self.title.clone(),
            detail: self.detail.clone(),
            action: self.action.clone(),
        }
    }
}

impl<S> NoticeSpec<S> {
    pub fn new(tone: NoticeTone, title: impl Into<String>) -> Self {
        NoticeSpec {
            tone,
            title: title.into(),
            detail: None,
            action: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn action(mut self, label: impl Into<String>, on_tap: impl Fn(&mut S) + 'static) -> Self {
        self.action = Some(NoticeAction {
            label: label.into(),
            on_tap: Rc::new(on_tap),
        });
        self
    }
}

/// The first notice present: candidates are passed in priority order.
pub fn pick_notice<S>(candidates: &[Option<NoticeSpec<S>>]) -> Option<NoticeSpec<S>> {
    candidates.iter().flatten().next().cloned()
}

/// One notice row. It carries no outer margin; the caller places it.
pub fn notice<S: 'static>(spec: NoticeSpec<S>) -> impl View<S> {
    let theme = active_theme();
    let colors = Palette::from_theme(&theme);
    let tone = spec.tone.color(&colors);
    let base = &theme.type_scale.body_medium;
    let title_style = inked(base, tone)
        .with_size(TITLE_SIZE)
        .with_weight(FontWeight::BOLD);
    let detail_style = inked(base, colors.fg_dim).with_size(DETAIL_SIZE);

    let mut lines: Vec<AnyView<S>> = vec![any(text(spec.title).style(title_style))];
    if let Some(detail) = spec.detail {
        lines.push(any(Padding(
            EdgeInsets {
                left: 0.0,
                top: LINE_GAP,
                right: 0.0,
                bottom: 0.0,
            },
            text(detail).style(detail_style.clone()),
        )));
    }
    let body = Padding(
        EdgeInsets {
            left: 0.0,
            top: PAD_Y,
            right: 0.0,
            bottom: PAD_Y,
        },
        column()
            .children(lines)
            .cross_axis(CrossAxisAlignment::Start),
    );

    let content = row()
        .flex(1, body)
        .when(spec.action.is_some(), |content| {
            content.children(
                spec.action
                    .map(|action| action_button(action, detail_style, colors.fg)),
            )
        })
        .cross_axis(CrossAxisAlignment::Center);

    semantics(
        container(ConstrainedBox().min_height(MIN_HEIGHT).child(Padding(
            EdgeInsets {
                left: PAD_X,
                top: 0.0,
                right: PAD_X,
                bottom: 0.0,
            },
            content,
        )))
        .border(tone.with_alpha(BORDER_ALPHA), BORDER_WIDTH)
        .radius(RADIUS),
    )
    .role(Role::Status)
}

fn action_button<S: 'static>(
    action: NoticeAction<S>,
    style: TextStyle,
    chevron: Color,
) -> impl View<S> {
    let NoticeAction { label, on_tap } = action;
    let face = row()
        .child(Padding(
            EdgeInsets {
                left: ACTION_GAP,
                top: 0.0,
                right: ACTION_GAP,
                bottom: 0.0,
            },
            text(label.clone()).style(style),
        ))
        .child(icon(CHEVRON_RIGHT).size(CHEVRON_SIZE).color(chevron))
        .cross_axis(CrossAxisAlignment::Center);
    semantics(
        GestureDetector(SizedBox::<S>(None, Some(MIN_HEIGHT)).child(face))
            .on_tap(move |state: &mut S| on_tap(state)),
    )
    .button()
    .label(label)
}
