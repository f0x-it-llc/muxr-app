//! The mux key's panel: the active space's tabs as chips over a grid of pane actions, each one a
//! controller verb. Its surface spans the window above the band, so a press beside the card
//! closes the panel and reaches nothing under it.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use frust::authoring::text::{FontWeight, TextStyle};
use frust::authoring::{
    Affine, BoxConstraints, Brush, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult,
    InputEvent, LayoutCtx, PaintCtx, PaintScene, Point, PointerPhase, Rect, RoundedRect,
    SemanticsCtx, Shape, Size, Vec2, View, Widget, build_child, rebuild_child, teardown_child,
};
use frust::input::TOUCH_SLOP;
use frust::{
    Align, Alignment, AnyView, CrossAxisAlignment, Get, GetUntracked, IconSource, SizedBox, Theme,
    any, column, container, icon, icons, row, spawn_local, text,
};

use crate::features::terminal::domain::entities::SplitDirection;
use crate::ui::feedback;
use crate::ui::paint::HAIRLINE;
use crate::ui::palette::Palette;
use crate::ui::spacing;
use crate::ui::toasts::app_toasts;

use super::super::controller::NO_PANE_TOAST;
use super::super::pages::Actions;
use super::icons::{FLOAT_PANE, NEXT_PANE, SPLIT_DOWN, SPLIT_RIGHT};
use super::{KeyRail, POP_SHADOW_ALPHA, POP_SHADOW_BLUR, POP_SHADOW_DROP};

/// The card's gap to the screen's sides and to the band's top edge.
pub const PANEL_MARGIN: f64 = spacing::SM;
pub const TAB_CHIP_HEIGHT: f64 = 36.0;
pub const CELL_HEIGHT: f64 = 56.0;
pub const PANEL_COLUMNS: usize = 4;
const PANEL_RADIUS: f64 = 16.0;
const PANEL_PAD: f64 = spacing::BASE;
const CHIP_RADIUS: f64 = 10.0;
const CHIP_PAD_X: f64 = spacing::BASE;
const GAP: f64 = spacing::XS;
const GRID_TOP: f64 = spacing::MD;
const BADGE_W: f64 = 16.0;
const BADGE_H: f64 = 18.0;
const BADGE_RADIUS: f64 = 4.0;
const BADGE_TEXT: f32 = 10.0;
const TAB_NAME: f32 = 11.5;
const ADD_ICON: f64 = 16.0;
const CELL_ICON: f64 = 18.0;
const CELL_WORD: f32 = 10.0;
const DANGER_BORDER: f32 = 0.35;
const PRESS_WASH: f32 = 0.12;
const PATH_TOLERANCE: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    SplitRight,
    SplitDown,
    Zoom,
    Float,
    NextPane,
    Rename,
    Detach,
    Close,
}

impl Act {
    const ALL: [Act; 8] = [
        Act::SplitRight,
        Act::SplitDown,
        Act::Zoom,
        Act::Float,
        Act::NextPane,
        Act::Rename,
        Act::Detach,
        Act::Close,
    ];

    fn word(self) -> &'static str {
        match self {
            Act::SplitRight => "split \u{2192}",
            Act::SplitDown => "split \u{2193}",
            Act::Zoom => "zoom",
            Act::Float => "float",
            Act::NextPane => "next pane",
            Act::Rename => "rename",
            Act::Detach => "detach",
            Act::Close => "close",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Act::SplitRight => "Split right",
            Act::SplitDown => "Split down",
            Act::Zoom => "Zoom pane",
            Act::Float => "Float pane",
            Act::NextPane => "Next pane",
            Act::Rename => "Rename pane",
            Act::Detach => "Detach session",
            Act::Close => "Close pane",
        }
    }

    fn icon(self) -> IconSource {
        match self {
            Act::SplitRight => SPLIT_RIGHT,
            Act::SplitDown => SPLIT_DOWN,
            Act::Zoom => icons::FULLSCREEN_EXPAND,
            Act::Float => FLOAT_PANE,
            Act::NextPane => NEXT_PANE,
            Act::Rename => icons::EDIT,
            Act::Detach => icons::LOGOUT,
            Act::Close => icons::CLOSE,
        }
    }

    /// Splits need the server's capability; a pane-attached backend shows one pane, so zoom and
    /// float mean nothing there; a lone pane has no next one.
    fn available(self, can_split: bool, pane_attached: bool, panes: usize) -> bool {
        match self {
            Act::SplitRight | Act::SplitDown => can_split,
            Act::Zoom | Act::Float => !pane_attached,
            Act::NextPane => panes > 1,
            Act::Rename | Act::Detach | Act::Close => true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Tab {
        key: String,
        index: u32,
        name: String,
        active: bool,
    },
    Add,
    Act(Act),
}

impl Target {
    pub fn label(&self) -> String {
        match self {
            Target::Tab { index, name, .. } => format!("Tab {index}, {name}"),
            Target::Add => "New tab".to_string(),
            Target::Act(act) => act.name().to_string(),
        }
    }

    pub fn selected(&self) -> Option<bool> {
        match self {
            Target::Tab { active, .. } => Some(*active),
            Target::Add | Target::Act(_) => None,
        }
    }

    fn in_row(&self) -> bool {
        !matches!(self, Target::Act(_))
    }
}

/// What the owner publishes: each target at the window rect the card last painted it at.
#[derive(Default)]
pub(super) struct PanelShared {
    pub height: Cell<f64>,
    pub hits: RefCell<Vec<(Target, Rect)>>,
}

/// Tracked reads: a tab switch, a layout poll or a capability change rebuilds the panel.
fn targets(actions: &Actions) -> Vec<Target> {
    let controller = &actions.controller;
    let tabs = controller.tabs.get();
    let active = controller.active_tab.get();
    let server = actions.connection.server_info.get();
    let can_split = controller.can_split(server.as_ref());
    let pane_attached = controller.is_pane_attached();
    let panes = tabs.iter().find(|tab| tab.key == active).map_or(0, |tab| {
        tab.panes.iter().filter(|pane| !pane.is_plugin).count()
    });
    let chips = tabs.iter().map(|tab| Target::Tab {
        key: tab.key.clone(),
        index: tab.index,
        name: tab.label.clone(),
        active: tab.key == active,
    });
    let acts = Act::ALL
        .into_iter()
        .filter(|act| act.available(can_split, pane_attached, panes))
        .map(Target::Act);
    chips
        .chain(std::iter::once(Target::Add))
        .chain(acts)
        .collect()
}

/// Runs a target's verb; every action but a tab chip and `next pane` closes the panel first.
pub(super) fn fire(rail: &KeyRail, target: &Target) {
    let Some(actions) = rail.mux.clone() else {
        return;
    };
    let controller = Arc::clone(&actions.controller);
    let act = match target {
        Target::Tab { key, active, .. } => {
            if !active {
                feedback::tick();
            }
            let key = key.clone();
            spawn_local(async move {
                controller.switch_tab(key).await;
            });
            return;
        }
        Target::Add => {
            rail.close_mux();
            actions.open_new_tab_dialog();
            return;
        }
        Target::Act(act) => *act,
    };
    if act != Act::NextPane {
        rail.close_mux();
    }
    match act {
        Act::SplitRight | Act::SplitDown => {
            let direction = if act == Act::SplitRight {
                SplitDirection::Right
            } else {
                SplitDirection::Down
            };
            spawn_local(async move {
                controller.split(direction).await;
            });
        }
        Act::Zoom => spawn_local(async move {
            controller.zoom_focused_pane().await;
        }),
        Act::Float => spawn_local(async move {
            controller.toggle_focused_pane_floating().await;
        }),
        Act::NextPane => spawn_local(async move {
            controller.focus_next_pane().await;
        }),
        Act::Close => spawn_local(async move {
            controller.close_focused_pane().await;
        }),
        Act::Rename => match controller.pane_in_front() {
            Some(pane) => actions.open_rename_pane_dialog(pane.id, pane.is_plugin, &pane.title),
            None => app_toasts().show(NO_PANE_TOAST),
        },
        Act::Detach => actions.detach(),
    }
}

/// The mux key's sideways swipe: the next (left) or previous (right) tab, wrapping.
pub(super) fn swipe_tab(rail: &KeyRail, left: bool) {
    let Some(actions) = &rail.mux else {
        return;
    };
    let controller = Arc::clone(&actions.controller);
    let tabs = controller.tabs.get_untracked();
    let count = tabs.len();
    if count < 2 {
        return;
    }
    let active = controller.active_tab.get_untracked();
    let at = tabs.iter().position(|tab| tab.key == active).unwrap_or(0);
    let next = &tabs[if left {
        (at + 1) % count
    } else {
        (at + count - 1) % count
    }];
    rail.note_echo(format!("tab \u{b7} {}", next.label));
    let key = next.key.clone();
    spawn_local(async move {
        controller.switch_tab(key).await;
    });
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PanelInk {
    pub card: Color,
    pub outline: Color,
    pub cell: Color,
    pub active: Color,
    pub active_border: Color,
    pub danger_border: Color,
    pub press: Color,
    pub shadow: Color,
}

fn style(theme: &Theme, size: f32, weight: FontWeight, color: Color) -> TextStyle {
    theme
        .type_scale
        .label_large
        .clone()
        .with_size(size)
        .with_weight(weight)
        .with_color(color)
}

fn face<State: 'static>(target: &Target, theme: &Theme, colors: &Palette) -> AnyView<State> {
    match target {
        Target::Tab {
            index,
            name,
            active,
            ..
        } => {
            let (fill, ink) = if *active {
                (colors.on_selected, colors.surface)
            } else {
                (colors.raised, colors.fg_dim)
            };
            let number =
                text(index.to_string()).style(style(theme, BADGE_TEXT, FontWeight::BOLD, ink));
            let badge = container(
                SizedBox::<State>(Some(BADGE_W), Some(BADGE_H))
                    .child(Align(Alignment::CENTER, number)),
            )
            .fill(fill)
            .radius(BADGE_RADIUS);
            let name =
                text(name.clone()).style(style(theme, TAB_NAME, FontWeight::MEDIUM, colors.fg));
            any(row()
                .gap(spacing::SM)
                .child(badge)
                .child(name)
                .cross_axis(CrossAxisAlignment::Center))
        }
        Target::Add => any(icon(icons::ADD).size(ADD_ICON).color(colors.fg)),
        Target::Act(act) => {
            let (ink, word) = if *act == Act::Close {
                (colors.error, colors.error)
            } else {
                (colors.fg, colors.fg_muted)
            };
            any(column()
                .gap(spacing::TIGHT)
                .child(icon(act.icon()).size(CELL_ICON).color(ink))
                .child(text(act.word()).style(style(theme, CELL_WORD, FontWeight::REGULAR, word)))
                .cross_axis(CrossAxisAlignment::Center))
        }
    }
}

/// `None` without an attached session's actions, which only the screen supplies.
pub(super) fn mux_panel<State: 'static>(rail: &KeyRail, theme: &Theme) -> Option<AnyView<State>> {
    let actions = rail.mux.as_ref()?;
    let colors = Palette::from_theme(theme);
    let targets = targets(actions);
    let faces = targets
        .iter()
        .map(|target| face(target, theme, &colors))
        .collect();
    Some(any(PanelView {
        targets,
        faces,
        ink: PanelInk {
            card: colors.raised,
            outline: colors.outline,
            cell: colors.base,
            active: colors.selected,
            active_border: colors.selected_border,
            danger_border: colors.error.with_alpha(DANGER_BORDER),
            press: colors.amber.with_alpha(PRESS_WASH),
            shadow: Color::BLACK.with_alpha(POP_SHADOW_ALPHA),
        },
        rail: rail.clone(),
    }))
}

struct PanelView<State: 'static> {
    targets: Vec<Target>,
    faces: Vec<AnyView<State>>,
    ink: PanelInk,
    rail: KeyRail,
}

#[derive(Clone, Copy)]
struct Press {
    start: Point,
    from: f64,
    target: Option<usize>,
    in_row: bool,
    scrolling: bool,
    outside: bool,
}

struct PanelWidget {
    targets: Vec<Target>,
    faces: Vec<ChildPod>,
    ink: PanelInk,
    rail: KeyRail,
    /// Card-local; the row's chips before scrolling.
    rects: Vec<Rect>,
    card: Rect,
    row: Rect,
    scroll: f64,
    reach: f64,
    press: Option<Press>,
}

impl<State: 'static> View<State> for PanelView<State> {
    type Element = PanelWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> PanelWidget {
        PanelWidget {
            targets: self.targets.clone(),
            faces: self
                .faces
                .iter()
                .map(|face| build_child(face, ctx))
                .collect(),
            ink: self.ink,
            rail: self.rail.clone(),
            rects: Vec::new(),
            card: Rect::ZERO,
            row: Rect::ZERO,
            scroll: 0.0,
            reach: 0.0,
            press: None,
        }
    }

    fn rebuild(
        &self,
        prev: &Self,
        element: &mut PanelWidget,
        ctx: &mut BuildCtx<'_>,
    ) -> ChangeFlags {
        element.ink = self.ink;
        element.rail = self.rail.clone();
        let mut flags = ChangeFlags::PAINT;
        if prev.faces.len() == self.faces.len() {
            for ((before, after), pod) in prev.faces.iter().zip(&self.faces).zip(&mut element.faces)
            {
                flags |= rebuild_child(before, after, pod, ctx);
            }
        } else {
            for (face, pod) in prev.faces.iter().zip(&mut element.faces) {
                teardown_child(face, pod, ctx);
            }
            element.faces = self
                .faces
                .iter()
                .map(|face| build_child(face, ctx))
                .collect();
            element.press = None;
            flags |= ChangeFlags::LAYOUT;
        }
        if element.targets != self.targets {
            element.targets = self.targets.clone();
            flags |= ChangeFlags::LAYOUT;
        }
        flags
    }

    fn teardown(&self, element: &mut PanelWidget, ctx: &mut BuildCtx<'_>) {
        for (face, pod) in self.faces.iter().zip(&mut element.faces) {
            teardown_child(face, pod, ctx);
        }
    }
}

fn stroke(scene: &mut dyn PaintScene, rect: Rect, radius: f64, ink: Color) {
    let inset = HAIRLINE / 2.0;
    let path = RoundedRect::new(
        inset,
        inset,
        rect.width() - inset,
        rect.height() - inset,
        radius - inset,
    )
    .to_path(PATH_TOLERANCE);
    scene.stroke_path(rect.origin(), &path, HAIRLINE, &Brush::Solid(ink));
}

impl PanelWidget {
    fn chip(&self, index: usize) -> Rect {
        self.rects[index] - Vec2::new(self.scroll, 0.0)
    }

    /// In the pod's own space; a row chip only where the row shows it.
    fn target_at(&self, at: Point) -> Option<usize> {
        let local = at - self.card.origin().to_vec2();
        (0..self.rects.len()).find(|index| {
            if self.targets[*index].in_row() {
                self.row.contains(local) && self.chip(*index).contains(local)
            } else {
                self.rects[*index].contains(local)
            }
        })
    }

    fn fills(&self, index: usize) -> (Color, Color) {
        let ink = &self.ink;
        match &self.targets[index] {
            Target::Tab { active: true, .. } => (ink.active, ink.active_border),
            Target::Act(Act::Close) => (ink.cell, ink.danger_border),
            _ => (ink.cell, ink.outline),
        }
    }

    fn paint_target(
        &mut self,
        index: usize,
        at: Rect,
        pressed: bool,
        ctx: &mut PaintCtx,
        scene: &mut dyn PaintScene,
    ) {
        let (fill, border) = self.fills(index);
        scene.fill_rounded_rect(at.origin(), at.size(), CHIP_RADIUS, fill);
        if pressed {
            scene.fill_rounded_rect(at.origin(), at.size(), CHIP_RADIUS, self.ink.press);
        }
        stroke(scene, at, CHIP_RADIUS, border);
        self.faces[index].paint_child(ctx, scene);
    }
}

impl Widget for PanelWidget {
    /// The whole window, bottom-aligned on the band: the card sits at its foot.
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let window = bc.max();
        let width = if window.width.is_finite() {
            window.width
        } else {
            0.0
        };
        let height = if window.height.is_finite() {
            window.height
        } else {
            0.0
        };
        let card_w = (width - 2.0 * PANEL_MARGIN).max(0.0);
        let inner = (card_w - 2.0 * PANEL_PAD).max(0.0);
        let cell_w = ((inner - GAP * (PANEL_COLUMNS - 1) as f64) / PANEL_COLUMNS as f64).max(0.0);
        let mut x = PANEL_PAD;
        let mut cells = 0usize;
        self.rects.clear();
        let mut sizes = Vec::with_capacity(self.faces.len());
        for (target, pod) in self.targets.iter().zip(&mut self.faces) {
            let room = if target.in_row() {
                Size::new(f64::INFINITY, TAB_CHIP_HEIGHT)
            } else {
                Size::new(cell_w, CELL_HEIGHT)
            };
            let size = pod.layout_child(ctx, &BoxConstraints::loose(room));
            sizes.push(size);
            let rect = match target {
                Target::Tab { .. } | Target::Add => {
                    let chip_w = match target {
                        Target::Add => TAB_CHIP_HEIGHT,
                        _ => size.width + 2.0 * CHIP_PAD_X,
                    };
                    let rect = Rect::new(x, PANEL_PAD, x + chip_w, PANEL_PAD + TAB_CHIP_HEIGHT);
                    x += chip_w + GAP;
                    rect
                }
                Target::Act(_) => {
                    let column = (cells % PANEL_COLUMNS) as f64;
                    let line = (cells / PANEL_COLUMNS) as f64;
                    cells += 1;
                    let left = PANEL_PAD + column * (cell_w + GAP);
                    let top = PANEL_PAD + TAB_CHIP_HEIGHT + GRID_TOP + line * (CELL_HEIGHT + GAP);
                    Rect::new(left, top, left + cell_w, top + CELL_HEIGHT)
                }
            };
            self.rects.push(rect);
        }
        let lines = cells.div_ceil(PANEL_COLUMNS) as f64;
        let grid = if cells == 0 {
            0.0
        } else {
            GRID_TOP + lines * CELL_HEIGHT + (lines - 1.0) * GAP
        };
        let card_h = 2.0 * PANEL_PAD + TAB_CHIP_HEIGHT + grid;
        self.card = Rect::from_origin_size(
            Point::new(PANEL_MARGIN, height - PANEL_MARGIN - card_h),
            Size::new(card_w, card_h),
        );
        self.row = Rect::new(
            PANEL_PAD,
            PANEL_PAD,
            PANEL_PAD + inner,
            PANEL_PAD + TAB_CHIP_HEIGHT,
        );
        let content = (x - GAP - PANEL_PAD).max(0.0);
        self.reach = (content - inner).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.reach);
        let at = self.card.origin().to_vec2();
        for ((pod, rect), size) in self.faces.iter_mut().zip(&self.rects).zip(sizes) {
            pod.set_origin(
                Point::new(
                    rect.x0 + (rect.width() - size.width) / 2.0,
                    rect.y0 + (rect.height() - size.height) / 2.0,
                ) + at,
            );
        }
        self.rail.panel.height.set(card_h);
        bc.constrain(Size::new(width, height))
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin().to_vec2();
        let card = self.card + origin;
        let ink = self.ink;
        let dropped = Point::new(card.x0, card.y0 + POP_SHADOW_DROP);
        scene.draw_shadow(
            dropped,
            card.size(),
            PANEL_RADIUS,
            POP_SHADOW_BLUR,
            ink.shadow,
        );
        scene.fill_rounded_rect(card.origin(), card.size(), PANEL_RADIUS, ink.card);
        stroke(scene, card, PANEL_RADIUS, ink.outline);
        let pressed = self
            .press
            .filter(|press| !press.scrolling && !press.outside)
            .and_then(|press| press.target);
        let at = card.origin().to_vec2();
        let row = self.row + at;
        let mut hits = Vec::with_capacity(self.rects.len());
        scene.push_clip(row.origin(), row.size());
        scene.push_transform(Affine::translate(Vec2::new(-self.scroll, 0.0)));
        for index in 0..self.rects.len() {
            if self.targets[index].in_row() {
                let rect = self.rects[index] + at;
                self.paint_target(index, rect, pressed == Some(index), ctx, scene);
            }
        }
        scene.pop_transform();
        scene.pop_clip();
        for index in 0..self.rects.len() {
            let rect = if self.targets[index].in_row() {
                self.chip(index) + at
            } else {
                let rect = self.rects[index] + at;
                self.paint_target(index, rect, pressed == Some(index), ctx, scene);
                rect
            };
            hits.push((self.targets[index].clone(), rect));
        }
        *self.rail.panel.hits.borrow_mut() = hits;
    }

    /// Claims no focus, so the keyboard stays with the terminal.
    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        let InputEvent::Pointer(pointer) = event else {
            if event.is_broadcast() {
                for pod in &mut self.faces {
                    pod.event_child(ctx, event);
                }
            }
            return EventResult::Ignored;
        };
        let at = pointer.position;
        match pointer.phase {
            PointerPhase::Down => {
                let local = at - self.card.origin().to_vec2();
                self.press = Some(Press {
                    start: at,
                    from: self.scroll,
                    target: self.target_at(at),
                    in_row: self.row.contains(local),
                    scrolling: false,
                    outside: !self.card.contains(at),
                });
                ctx.capture_pointer();
            }
            PointerPhase::Move => {
                let Some(press) = &mut self.press else {
                    return EventResult::Handled;
                };
                let dx = at.x - press.start.x;
                press.scrolling |= press.in_row && dx.abs() > TOUCH_SLOP;
                if press.scrolling {
                    self.scroll = (press.from - dx).clamp(0.0, self.reach);
                }
            }
            PointerPhase::Up => {
                let Some(press) = self.press.take() else {
                    return EventResult::Handled;
                };
                if press.outside {
                    self.rail.close_mux();
                } else if !press.scrolling
                    && let Some(index) = press.target
                    && self.target_at(at) == Some(index)
                {
                    let target = self.targets[index].clone();
                    fire(&self.rail, &target);
                }
            }
            PointerPhase::Cancel => self.press = None,
        }
        ctx.request_redraw();
        EventResult::Handled
    }

    fn semantics(&self, _ctx: &mut SemanticsCtx) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(can_split: bool, pane_attached: bool) -> Vec<Act> {
        Act::ALL
            .into_iter()
            .filter(|act| act.available(can_split, pane_attached, 2))
            .collect()
    }

    #[test]
    fn zoom_and_float_are_offered_only_off_a_pane_attached_backend() {
        for can_split in [true, false] {
            let free = offered(can_split, false);
            assert!(free.contains(&Act::Zoom) && free.contains(&Act::Float));
            let attached = offered(can_split, true);
            assert!(!attached.contains(&Act::Zoom) && !attached.contains(&Act::Float));
        }
    }

    #[test]
    fn split_keys_follow_the_capability_whatever_the_backend() {
        for pane_attached in [true, false] {
            let splits = |can_split| {
                offered(can_split, pane_attached)
                    .into_iter()
                    .filter(|act| matches!(act, Act::SplitRight | Act::SplitDown))
                    .count()
            };
            assert_eq!(splits(true), 2);
            assert_eq!(splits(false), 0);
        }
    }
}
