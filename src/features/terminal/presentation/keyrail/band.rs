//! The rail's layout: the key capsule, the nub slot and the smart capsule spread across the band
//! the tablet bar also stands on, each key's face for its state, and the band's floating rows
//! and mux panel.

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
use super::super::term::{BarKey, InputSeam, LatchState, Modifier, ModifierLatch, RailKey};
use super::super::widgets::card::CardInk;
use super::floats::{
    CHIP_WORD, CHORD_CHIP_MIN_WIDTH, CHORD_KEYS, CHORD_LETTER, EDITOR_BORDER,
    EDITOR_CHIP_MIN_WIDTH, EDITOR_KEYS, EDITOR_LETTER, EDITOR_WASH, FloatKey, PILL_TEXT,
    PRESS_WASH, PillLook, RowLook, floats,
};
use super::icons::{BACK_TAB_MARK, MUX_PANES, SHIFT_MARK};
use super::key::{KeyView, Lift, PopView, Press};
use super::mux_panel::{mux_panel, swipe_tab};
use super::nub::{NubInk, NubView, PAGING_KEYS, STRIP_HINT, STRIP_LIFT, StripInk, StripView};
use super::{
    CAPSULE_PAD, CAPSULE_RADIUS, CONTEXT_GLYPH, CONTEXT_LABEL, CORNER_ALPHA, CORNER_RIGHT,
    CORNER_SIZE, CORNER_TOP, KEY_GAP, KEY_RADIUS, KEY_SIZE, KeyRail, LABEL_SIZE, LATCH_BORDER,
    MUX_ICON, PAD_X, PAD_Y, POP_GLYPH, POP_NAME, POP_SHADOW_ALPHA, RailSlot, UNDERLINE_H,
    UNDERLINE_LIFT, UNDERLINE_W, tick_sent,
};

const ABOVE: Alignment = Alignment { x: 0.0, y: 1.0 };
const STRIP_LABEL: f32 = 11.0;
const STRIP_HINT_SIZE: f32 = 9.5;
const DANGER_BORDER_ALPHA: f32 = 0.35;
const CONTEXT_POP: &str = "keys";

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
            RailSlot::Context => "Command",
        }
    }

    fn label(self) -> &'static str {
        match self {
            RailSlot::Esc => "esc",
            RailSlot::Ctrl => "ctrl",
            RailSlot::Alt => "alt",
            RailSlot::Tab => "tab",
            RailSlot::Context => "cmd",
        }
    }

    fn alternate(self) -> (Mark, &'static str) {
        match self {
            RailSlot::Esc => (Mark::Text("~"), "tilde"),
            RailSlot::Ctrl => (Mark::Text("|"), "pipe"),
            RailSlot::Alt => (Mark::Icon(SHIFT_MARK), "shift"),
            RailSlot::Tab => (Mark::Icon(BACK_TAB_MARK), "shift-tab"),
            RailSlot::Context => (Mark::Text(":"), CONTEXT_POP),
        }
    }

    fn modifier(self) -> Option<Modifier> {
        match self {
            RailSlot::Ctrl => Some(Modifier::Ctrl),
            RailSlot::Alt => Some(Modifier::Alt),
            RailSlot::Esc | RailSlot::Tab | RailSlot::Context => None,
        }
    }

    /// Every press goes through the seam, which holds the read-only gate.
    fn tap(self, seam: &InputSeam, rail: &KeyRail) -> Press {
        let (seam, rail) = (seam.clone(), rail.clone());
        match (self, self.modifier()) {
            (_, Some(modifier)) => Rc::new(move || {
                rail.key_sent(seam.cycle_latch(modifier).as_ref());
                if modifier == Modifier::Ctrl && seam.latch().ctrl != LatchState::Off {
                    rail.close_mux();
                }
            }),
            (RailSlot::Esc, None) => Rc::new(move || {
                rail.key_sent(seam.press_bar_key(BarKey::Esc).as_ref());
            }),
            // The context key never goes through here: it builds its own tap.
            (RailSlot::Context, None) => Rc::new(|| {}),
            _ => Rc::new(move || {
                rail.key_sent(seam.press_bar_key(BarKey::Tab).as_ref());
            }),
        }
    }

    fn send_alternate(self, seam: &InputSeam, rail: &KeyRail) -> Press {
        let (seam, rail) = (seam.clone(), rail.clone());
        let rail_key = match self {
            RailSlot::Esc => RailKey::Tilde,
            RailSlot::Ctrl => RailKey::Pipe,
            RailSlot::Tab => RailKey::BackTab,
            RailSlot::Context => return Rc::new(move || rail.toggle_editor_row()),
            // Arms Shift rather than toggling it, so a second swipe never disarms it.
            RailSlot::Alt => {
                return Rc::new(move || {
                    if !seam.latch().shift {
                        rail.key_sent(seam.cycle_latch(Modifier::Shift).as_ref());
                    }
                });
            }
        };
        Rc::new(move || {
            rail.key_sent(seam.press_rail_key(rail_key).as_ref());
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
            inflexible(kit.nub()),
            flexible(1, SizedBox::<State>(None, None)),
            inflexible(kit.capsule(vec![kit.context_key(), kit.mux_key(mux_open)])),
        ],
    )
    .cross_axis(CrossAxisAlignment::Center);
    let alternate = seam.alternate_screen();
    if !alternate {
        rail.editor.set(false);
    }
    let row = kit.row(latch, mux_open, alternate);
    let panel = if mux_open {
        mux_panel(rail, &kit.theme)
    } else {
        None
    };
    floats(
        band_backdrop(&ink, PAD_X, PAD_Y, groups),
        seam,
        rail,
        row,
        panel,
        kit.pill_look(),
    )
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
            Look::Once => (
                Some(colors.selected),
                Some(colors.on_selected),
                colors.on_selected,
            ),
            Look::Locked | Look::On => (Some(colors.on_selected), None, colors.surface),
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
            expanded: None,
            face: self.face(look, any(content)),
            seam: self.seam.clone(),
            keyboard_down: false,
            tap: slot.tap(self.seam, self.rail),
            lift: Some(Lift {
                slot,
                lifted: Rc::clone(&self.rail.lifted),
                send: slot.send_alternate(self.seam, self.rail),
            }),
            swipe: None,
        };
        let pop_content = column()
            .child(self.mark(&alternate, POP_GLYPH, FontWeight::BOLD, self.on_amber))
            .child(text(alternate_name).style(self.style(
                POP_NAME,
                FontWeight::MEDIUM,
                self.on_amber,
            )))
            .cross_axis(CrossAxisAlignment::Center);
        self.lifting(key, Some(self.pop(slot, any(pop_content))))
    }

    fn pop<State: 'static>(&self, slot: RailSlot, content: AnyView<State>) -> PopView<State> {
        PopView {
            slot,
            lifted: Rc::clone(&self.rail.lifted),
            fill: self.colors.amber,
            shadow: Color::BLACK.with_alpha(POP_SHADOW_ALPHA),
            content: any(Align(Alignment::CENTER, content)),
        }
    }

    /// Rises out of the key: its foot sits on the key's own bottom edge.
    fn lifting<State: 'static>(
        &self,
        key: KeyView<State>,
        pop: Option<PopView<State>>,
    ) -> AnyView<State> {
        any(overlay_portal(key)
            .overlay(pop)
            .placement(OverlayPlacement::on(OverlaySide::Top).offset(-KEY_SIZE))
            .band(OverlayBand::Floating)
            .input(OverlayInput::Transparent)
            .preserve_focus(true))
    }

    /// The chord chips while ctrl is a one-shot, else the editor row if toggled on the
    /// alternate screen; the mux panel takes the space when it is open.
    fn row(
        &self,
        latch: ModifierLatch,
        mux_open: bool,
        alternate: bool,
    ) -> Option<(&'static [FloatKey], RowLook)> {
        let colors = &self.colors;
        if mux_open || self.seam.read_only() {
            return None;
        }
        if latch.ctrl == LatchState::Once {
            return Some((
                &CHORD_KEYS,
                RowLook {
                    fill: colors.raised,
                    wash: None,
                    border: colors.outline,
                    press: colors.amber.with_alpha(PRESS_WASH),
                    letter: self.style(CHORD_LETTER, FontWeight::BOLD, colors.amber),
                    word: self.style(CHIP_WORD, FontWeight::REGULAR, colors.fg_muted),
                    min_width: CHORD_CHIP_MIN_WIDTH,
                },
            ));
        }
        let lane = colors.magenta;
        (alternate && self.rail.editor.get()).then(|| {
            (
                &EDITOR_KEYS[..],
                RowLook {
                    fill: colors.raised,
                    wash: Some(lane.with_alpha(EDITOR_WASH)),
                    border: lane.with_alpha(EDITOR_BORDER),
                    press: lane.with_alpha(PRESS_WASH),
                    letter: self.style(EDITOR_LETTER, FontWeight::BOLD, lane),
                    word: self.style(CHIP_WORD, FontWeight::REGULAR, colors.fg_muted),
                    min_width: EDITOR_CHIP_MIN_WIDTH,
                },
            )
        })
    }

    fn pill_look(&self) -> PillLook {
        PillLook {
            fill: self.colors.base,
            border: self.colors.outline,
            text: self.style(PILL_TEXT, FontWeight::REGULAR, self.colors.fg_muted),
        }
    }

    fn nub<State: 'static>(&self) -> AnyView<State> {
        let colors = &self.colors;
        let nub = NubView {
            seam: self.seam.clone(),
            rail: self.rail.clone(),
            ink: NubInk {
                raised: colors.raised,
                outline: colors.outline,
                muted: colors.fg_muted,
                amber: colors.amber,
            },
            // The rail only mounts with the keyboard up.
            keyboard_down: false,
        };
        let rest = PAGING_KEYS.map(|key| {
            let ink = if key == BarKey::Del {
                colors.error
            } else {
                colors.fg
            };
            any(text(key.label()).style(self.style(STRIP_LABEL, FontWeight::MEDIUM, ink)))
        });
        let lit = PAGING_KEYS.map(|key| {
            any(text(key.label()).style(self.style(STRIP_LABEL, FontWeight::BOLD, self.on_amber)))
        });
        let strip = StripView {
            paging: Rc::clone(&self.rail.paging),
            ink: StripInk {
                panel: colors.raised,
                outline: colors.outline,
                shadow: Color::BLACK.with_alpha(POP_SHADOW_ALPHA),
                cell: colors.base,
                danger_border: colors.error.with_alpha(DANGER_BORDER_ALPHA),
                lit: colors.amber,
            },
            labels: rest.into_iter().chain(lit).collect(),
            hint: any(text(STRIP_HINT).style(self.style(
                STRIP_HINT_SIZE,
                FontWeight::REGULAR,
                colors.fg_muted,
            ))),
        };
        // Floats above the band's top edge, centred on the nub and kept inside the screen.
        any(overlay_portal(nub)
            .overlay(Some(strip))
            .placement(
                OverlayPlacement::on(OverlaySide::Top)
                    .offset(PAD_Y + STRIP_LIFT)
                    .flip(false),
            )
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
        let (seam, rail) = (self.seam.clone(), self.rail.clone());
        let tap: Press = if editor {
            Rc::new(move || {
                tick_sent(seam.absorb(&typed(":")).as_ref());
            })
        } else {
            Rc::new(move || {
                rail.key_sent(seam.press_rail_key(RailKey::Chord('r')).as_ref());
            })
        };
        // Only the editor lane has a swipe up: it toggles the editor row and sends nothing.
        let lift = editor.then(|| Lift {
            slot: RailSlot::Context,
            lifted: Rc::clone(&self.rail.lifted),
            send: RailSlot::Context.send_alternate(self.seam, self.rail),
        });
        let key = KeyView {
            name,
            toggled: None,
            expanded: None,
            face: self.face(Look::Rest, any(Align(Alignment::CENTER, content))),
            seam: self.seam.clone(),
            keyboard_down: false,
            tap,
            lift,
            swipe: None,
        };
        let pop = editor.then(|| {
            let word =
                text(CONTEXT_POP).style(self.style(POP_NAME, FontWeight::BOLD, self.on_amber));
            self.pop(RailSlot::Context, any(word))
        });
        self.lifting(key, pop)
    }

    fn mux_key<State: 'static>(&self, open: bool) -> AnyView<State> {
        let look = if open { Look::On } else { Look::Rest };
        let (_, _, ink) = self.inks(look);
        let content = Align(Alignment::CENTER, icon(MUX_PANES).size(MUX_ICON).color(ink));
        let mux_open = self.rail.mux_open;
        let rail = self.rail.clone();
        any(KeyView {
            name: "Panes and tabs",
            toggled: None,
            expanded: Some(open),
            face: self.face(look, any(content)),
            seam: self.seam.clone(),
            keyboard_down: false,
            tap: Rc::new(move || {
                crate::ui::feedback::tick();
                mux_open.set(!mux_open.get_untracked());
            }),
            lift: None,
            swipe: Some(Rc::new(move |left| swipe_tab(&rail, left))),
        })
    }
}

/// A character as the soft keyboard types it, so the latch applies as it would to a typed one.
pub(super) fn typed(character: &str) -> InputEvent {
    InputEvent::Key(KeyEvent {
        key: Key::Character(character.to_string()),
        modifiers: Modifiers::default(),
        repeat: false,
    })
}
