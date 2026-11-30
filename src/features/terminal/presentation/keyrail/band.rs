//! The rail's layout: the key capsule, the nub slot and the smart capsule spread across the band
//! the tablet bar also stands on, and each key's face for its state.

use std::rc::Rc;

use frust::authoring::text::{FontWeight, TextStyle};
use frust::authoring::{Color, InputEvent, Key, KeyEvent, Modifiers, Toggled};
use frust::{
    Align, Alignment, AnyView, Axis, CrossAxisAlignment, EdgeInsets, FlexView, GetUntracked,
    IconSource, OverlayBand, OverlayInput, OverlayPlacement, OverlaySide, Padding, Set, SizedBox,
    Theme, View, any, colored_box, column, container, flexible, icon, inflexible, overlay_portal,
    row, stack, text,
};

use crate::ui::paint::HAIRLINE;
use crate::ui::palette::{Palette, active_theme};

use super::super::keybar::band_backdrop;
use super::super::term::{BarKey, InputSeam, LatchState, Modifier, RailKey};
use super::super::widgets::card::CardInk;
use super::icons::{BACK_TAB_MARK, MUX_PANES, SHIFT_MARK};
use super::key::{KeyView, Lift, PopView, Press};
use super::{
    CAPSULE_PAD, CAPSULE_RADIUS, CONTEXT_GLYPH, CONTEXT_LABEL, CORNER_ALPHA, CORNER_RIGHT,
    CORNER_SIZE, CORNER_TOP, KEY_GAP, KEY_RADIUS, KEY_SIZE, KeyRail, LABEL_SIZE, LATCH_BORDER,
    MUX_ICON, NUB_SLOT, PAD_X, PAD_Y, POP_GLYPH, POP_NAME, POP_SHADOW_ALPHA, RailSlot, UNDERLINE_H,
    UNDERLINE_LIFT, UNDERLINE_W,
};

const ABOVE: Alignment = Alignment { x: 0.0, y: 1.0 };

#[derive(Clone, Copy, PartialEq)]
enum Look {
    Rest,
    Once,
    Locked,
    On,
}

impl Look {
    fn of(state: LatchState) -> Self {
        match state {
            LatchState::Off => Look::Rest,
            LatchState::Once => Look::Once,
            LatchState::Locked => Look::Locked,
        }
    }

    fn toggled(self) -> Toggled {
        match self {
            Look::Rest => Toggled::False,
            Look::Once | Look::On => Toggled::True,
            Look::Locked => Toggled::Mixed,
        }
    }
}

enum Mark {
    Text(&'static str),
    Icon(IconSource),
}

impl RailSlot {
    const ALL: [RailSlot; 4] = [RailSlot::Esc, RailSlot::Ctrl, RailSlot::Alt, RailSlot::Tab];

    fn name(self) -> &'static str {
        match self {
            RailSlot::Esc => "Escape",
            RailSlot::Ctrl => "Control",
            RailSlot::Alt => "Alt",
            RailSlot::Tab => "Tab",
        }
    }

    fn label(self) -> &'static str {
        match self {
            RailSlot::Esc => "esc",
            RailSlot::Ctrl => "ctrl",
            RailSlot::Alt => "alt",
            RailSlot::Tab => "tab",
        }
    }

    fn alternate(self) -> (Mark, &'static str) {
        match self {
            RailSlot::Esc => (Mark::Text("~"), "tilde"),
            RailSlot::Ctrl => (Mark::Text("|"), "pipe"),
            RailSlot::Alt => (Mark::Icon(SHIFT_MARK), "shift"),
            RailSlot::Tab => (Mark::Icon(BACK_TAB_MARK), "shift-tab"),
        }
    }

    fn modifier(self) -> Option<Modifier> {
        match self {
            RailSlot::Ctrl => Some(Modifier::Ctrl),
            RailSlot::Alt => Some(Modifier::Alt),
            RailSlot::Esc | RailSlot::Tab => None,
        }
    }

    /// Every press goes through the seam, which holds the read-only gate.
    fn tap(self, seam: &InputSeam) -> Press {
        let seam = seam.clone();
        match (self, self.modifier()) {
            (_, Some(modifier)) => Rc::new(move || {
                seam.cycle_latch(modifier);
            }),
            (RailSlot::Esc, None) => Rc::new(move || {
                seam.press_bar_key(BarKey::Esc);
            }),
            _ => Rc::new(move || {
                seam.press_bar_key(BarKey::Tab);
            }),
        }
    }

    fn send_alternate(self, seam: &InputSeam) -> Press {
        let seam = seam.clone();
        let rail_key = match self {
            RailSlot::Esc => RailKey::Tilde,
            RailSlot::Ctrl => RailKey::Pipe,
            RailSlot::Tab => RailKey::BackTab,
            // Arms Shift rather than toggling it, so a second swipe never disarms it.
            RailSlot::Alt => {
                return Rc::new(move || {
                    if !seam.latch().shift {
                        seam.cycle_latch(Modifier::Shift);
                    }
                });
            }
        };
        Rc::new(move || {
            seam.press_rail_key(rail_key);
        })
    }
}

pub(super) fn band<State: 'static>(
    seam: &InputSeam,
    rail: &KeyRail,
    mux_open: bool,
) -> impl View<State> + use<State> {
    let theme = active_theme();
    let ink = CardInk::from_theme(&theme);
    let kit = Kit {
        colors: Palette::from_theme(&theme),
        on_amber: theme.scheme().on_primary,
        theme,
        seam,
        rail,
    };
    let latch = seam.latch();
    let keys = RailSlot::ALL.map(|slot| {
        let look = match slot.modifier() {
            Some(Modifier::Ctrl) => Look::of(latch.ctrl),
            Some(Modifier::Alt) => Look::of(latch.alt),
            _ => Look::Rest,
        };
        kit.slot_key(slot, look)
    });
    let groups = FlexView::new(
        Axis::Horizontal,
        vec![
            inflexible(kit.capsule(keys.into())),
            flexible(1, SizedBox::<State>(None, None)),
            inflexible(SizedBox::<State>(Some(NUB_SLOT), Some(NUB_SLOT))),
            flexible(1, SizedBox::<State>(None, None)),
            inflexible(kit.capsule(vec![kit.context_key(), kit.mux_key(mux_open)])),
        ],
    )
    .cross_axis(CrossAxisAlignment::Center);
    band_backdrop(&ink, PAD_X, PAD_Y, groups)
}

struct Kit<'a> {
    theme: Theme,
    colors: Palette,
    on_amber: Color,
    seam: &'a InputSeam,
    rail: &'a KeyRail,
}

impl Kit<'_> {
    fn style(&self, size: f32, weight: FontWeight, color: Color) -> TextStyle {
        self.theme
            .type_scale
            .label_large
            .clone()
            .with_size(size)
            .with_weight(weight)
            .with_color(color)
    }

    /// Fill, border and ink.
    fn inks(&self, look: Look) -> (Option<Color>, Option<Color>, Color) {
        let colors = &self.colors;
        match look {
            Look::Rest => (None, None, colors.fg),
            Look::Once => (Some(colors.amber_faint), Some(colors.amber), colors.amber),
            Look::Locked | Look::On => (Some(colors.amber), None, self.on_amber),
        }
    }

    fn mark<State: 'static>(
        &self,
        mark: &Mark,
        size: f32,
        weight: FontWeight,
        ink: Color,
    ) -> AnyView<State> {
        match mark {
            Mark::Text(glyph) => any(text(*glyph).style(self.style(size, weight, ink))),
            Mark::Icon(source) => any(icon(*source).size(f64::from(size)).color(ink)),
        }
    }

    fn face<State: 'static>(&self, look: Look, content: AnyView<State>) -> AnyView<State> {
        let (fill, border, ink) = self.inks(look);
        let mut layers = stack().child(content);
        if look == Look::Locked {
            let underline = colored_box()
                .size(UNDERLINE_W, UNDERLINE_H)
                .fill(ink)
                .radius(UNDERLINE_H / 2.0);
            layers = layers.child(Align(
                ABOVE,
                Padding(
                    EdgeInsets {
                        left: 0.0,
                        top: 0.0,
                        right: 0.0,
                        bottom: UNDERLINE_LIFT,
                    },
                    underline,
                ),
            ));
        }
        let mut surface = container(layers).radius(KEY_RADIUS);
        if let Some(fill) = fill {
            surface = surface.fill(fill);
        }
        if let Some(border) = border {
            surface = surface.border(border, LATCH_BORDER);
        }
        any(surface)
    }

    fn capsule<State: 'static>(&self, keys: Vec<AnyView<State>>) -> impl View<State> + use<State> {
        let line = keys
            .into_iter()
            .fold(row().gap(KEY_GAP), |line, key| line.child(key));
        container(Padding(EdgeInsets::all(CAPSULE_PAD), line))
            .fill(self.colors.raised)
            .border(self.colors.outline, HAIRLINE)
            .radius(CAPSULE_RADIUS)
    }

    fn slot_key<State: 'static>(&self, slot: RailSlot, look: Look) -> AnyView<State> {
        let (_, _, ink) = self.inks(look);
        let corner_ink = match look {
            Look::Rest => self.colors.fg_muted,
            _ => ink,
        }
        .with_alpha(CORNER_ALPHA);
        let (alternate, alternate_name) = slot.alternate();
        let corner = self.mark(&alternate, CORNER_SIZE, FontWeight::REGULAR, corner_ink);
        let label = text(slot.label()).style(self.style(LABEL_SIZE, FontWeight::MEDIUM, ink));
        let content = stack()
            .child(Align(Alignment::CENTER, label))
            .child(Padding(
                EdgeInsets {
                    left: 0.0,
                    top: CORNER_TOP,
                    right: CORNER_RIGHT,
                    bottom: 0.0,
                },
                Align(Alignment::TOP_RIGHT, corner),
            ));
        let key = KeyView {
            name: slot.name(),
            toggled: slot.modifier().map(|_| look.toggled()),
            face: self.face(look, any(content)),
            seam: self.seam.clone(),
            tap: slot.tap(self.seam),
            lift: Some(Lift {
                slot,
                lifted: Rc::clone(&self.rail.lifted),
                send: slot.send_alternate(self.seam),
            }),
        };
        let pop_content = column()
            .child(self.mark(&alternate, POP_GLYPH, FontWeight::BOLD, self.on_amber))
            .child(text(alternate_name).style(self.style(
                POP_NAME,
                FontWeight::MEDIUM,
                self.on_amber,
            )))
            .cross_axis(CrossAxisAlignment::Center);
        let pop = PopView {
            slot,
            lifted: Rc::clone(&self.rail.lifted),
            fill: self.colors.amber,
            shadow: Color::BLACK.with_alpha(POP_SHADOW_ALPHA),
            content: any(Align(Alignment::CENTER, pop_content)),
        };
        // Rises out of the key: its foot sits on the key's own bottom edge.
        any(overlay_portal(key)
            .overlay(Some(pop))
            .placement(OverlayPlacement::on(OverlaySide::Top).offset(-KEY_SIZE))
            .band(OverlayBand::Floating)
            .input(OverlayInput::Transparent)
            .preserve_focus(true))
    }

    fn context_key<State: 'static>(&self) -> AnyView<State> {
        let editor = self.seam.alternate_screen();
        let (glyph, label, lane, name) = if editor {
            (":", "cmd", self.colors.magenta, "Command")
        } else {
            ("^R", "hist", self.colors.success, "History search")
        };
        let content = column()
            .child(text(glyph).style(self.style(CONTEXT_GLYPH, FontWeight::BOLD, lane)))
            .child(text(label).style(self.style(
                CONTEXT_LABEL,
                FontWeight::REGULAR,
                self.colors.fg_muted,
            )))
            .cross_axis(CrossAxisAlignment::Center);
        let seam = self.seam.clone();
        let tap: Press = if editor {
            Rc::new(move || {
                seam.absorb(&typed(":"));
            })
        } else {
            Rc::new(move || {
                seam.press_rail_key(RailKey::Chord('r'));
            })
        };
        any(KeyView {
            name,
            toggled: None,
            face: self.face(Look::Rest, any(Align(Alignment::CENTER, content))),
            seam: self.seam.clone(),
            tap,
            lift: None,
        })
    }

    fn mux_key<State: 'static>(&self, open: bool) -> AnyView<State> {
        let look = if open { Look::On } else { Look::Rest };
        let (_, _, ink) = self.inks(look);
        let content = Align(Alignment::CENTER, icon(MUX_PANES).size(MUX_ICON).color(ink));
        let mux_open = self.rail.mux_open;
        any(KeyView {
            name: "Panes and tabs",
            toggled: Some(look.toggled()),
            face: self.face(look, any(content)),
            seam: self.seam.clone(),
            tap: Rc::new(move || mux_open.set(!mux_open.get_untracked())),
            lift: None,
        })
    }
}

/// A character as the soft keyboard types it, so the latch applies as it would to a typed one.
fn typed(character: &str) -> InputEvent {
    InputEvent::Key(KeyEvent {
        key: Key::Character(character.to_string()),
        modifiers: Modifiers::default(),
        repeat: false,
    })
}
