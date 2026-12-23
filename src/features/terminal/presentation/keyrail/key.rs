//! A rail key: tap, swipe up for the alternate, and the focus hand-off every bar cap makes; and
//! the pop a lifted key floats while the finger is up.

use std::cell::Cell;
use std::rc::Rc;

use frust::AnyView;
use frust::authoring::{
    Action, Affine, BoxConstraints, BuildCtx, ChangeFlags, ChildPod, Color, EventCtx, EventResult,
    ImeState, InputEvent, LayoutCtx, PaintCtx, PaintScene, Point, PointerPhase, Role, SemanticsCtx,
    Size, Toggled, Vec2, View, Widget, build_child, rebuild_child, route_event_single,
    teardown_child,
};

use super::super::keybar::{PRESS_SCALE, inside};
use super::super::term::InputSeam;
use super::{
    KEY_SIZE, POP_HEIGHT, POP_RADIUS, POP_SHADOW_BLUR, POP_SHADOW_DROP, POP_WIDTH, RailSlot,
    SWIPE_THRESHOLD,
};

pub(crate) type Press = Rc<dyn Fn()>;
/// A sideways swipe; `true` when it went left.
pub(crate) type Swipe = Rc<dyn Fn(bool)>;

/// What a swipe up on this key sends, and the cell its pop reads.
pub(crate) struct Lift {
    pub slot: RailSlot,
    pub lifted: Rc<Cell<Option<RailSlot>>>,
    pub send: Press,
}

/// What a bar cap publishes. An unsuppressed state raises the soft keyboard, so a cap pressed
/// while it is down keeps the input surface (hardware keys still arrive) and asks for none.
pub(super) fn cap_ime_state(seam: &InputSeam, keyboard_down: bool) -> ImeState {
    let mut state = seam.ime_state(None);
    state.suppress_soft_keyboard |= keyboard_down;
    state
}

pub(crate) struct KeyView<State: 'static> {
    /// A word, never the glyph the key draws.
    pub name: &'static str,
    pub toggled: Option<Toggled>,
    pub expanded: Option<bool>,
    pub face: AnyView<State>,
    pub seam: InputSeam,
    /// The soft keyboard is down and the press must leave it so.
    pub keyboard_down: bool,
    pub tap: Press,
    pub lift: Option<Lift>,
    pub swipe: Option<Swipe>,
}

pub(crate) struct KeyWidget {
    name: &'static str,
    toggled: Option<Toggled>,
    expanded: Option<bool>,
    face: ChildPod,
    seam: InputSeam,
    keyboard_down: bool,
    tap: Press,
    lift: Option<Lift>,
    swipe: Option<Swipe>,
    pressed: bool,
    captured: bool,
    lifting: bool,
    swiped: Option<bool>,
    start: Point,
}

impl KeyWidget {
    fn set_lifting(&mut self, lifting: bool) {
        if self.lifting == lifting {
            return;
        }
        self.lifting = lifting;
        if let Some(lift) = &self.lift {
            if lifting {
                lift.lifted.set(Some(lift.slot));
            } else if lift.lifted.get() == Some(lift.slot) {
                lift.lifted.set(None);
            }
        }
    }

    fn release(&mut self, ctx: &mut EventCtx) {
        self.set_lifting(false);
        self.swiped = None;
        self.pressed = false;
        self.captured = false;
        ctx.request_redraw();
    }
}

impl<State: 'static> View<State> for KeyView<State> {
    type Element = KeyWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> KeyWidget {
        KeyWidget {
            name: self.name,
            toggled: self.toggled,
            expanded: self.expanded,
            face: build_child(&self.face, ctx),
            seam: self.seam.clone(),
            keyboard_down: self.keyboard_down,
            tap: Rc::clone(&self.tap),
            lift: self.lift.as_ref().map(Lift::share),
            swipe: self.swipe.clone(),
            pressed: false,
            captured: false,
            lifting: false,
            swiped: None,
            start: Point::ZERO,
        }
    }

    fn rebuild(&self, prev: &Self, element: &mut KeyWidget, ctx: &mut BuildCtx<'_>) -> ChangeFlags {
        // Closures and the `Rc`-backed seam aren't comparable; reinstall them every time.
        element.seam = self.seam.clone();
        element.keyboard_down = self.keyboard_down;
        element.tap = Rc::clone(&self.tap);
        element.lift = self.lift.as_ref().map(Lift::share);
        element.swipe = self.swipe.clone();
        let mut flags = rebuild_child(&prev.face, &self.face, &mut element.face, ctx);
        if prev.name != self.name || prev.toggled != self.toggled || prev.expanded != self.expanded
        {
            element.name = self.name;
            element.toggled = self.toggled;
            element.expanded = self.expanded;
            flags |= ChangeFlags::PAINT;
        }
        flags
    }

    fn teardown(&self, element: &mut KeyWidget, ctx: &mut BuildCtx<'_>) {
        // A rail hidden mid-swipe must not leave its pop standing for the next mount.
        element.set_lifting(false);
        teardown_child(&self.face, &mut element.face, ctx);
    }
}

impl Lift {
    fn share(&self) -> Lift {
        Lift {
            slot: self.slot,
            lifted: Rc::clone(&self.lifted),
            send: Rc::clone(&self.send),
        }
    }
}

impl Widget for KeyWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = bc.constrain(Size::new(KEY_SIZE, KEY_SIZE));
        self.face.layout_child(ctx, &BoxConstraints::tight(size));
        self.face.set_origin(Point::ZERO);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        let origin = ctx.origin();
        let size = ctx.size();
        // Paint owns the press: a scale transform keeps hit testing at full size.
        if self.pressed {
            let centre = Vec2::new(origin.x + size.width / 2.0, origin.y + size.height / 2.0);
            scene.push_transform(
                Affine::translate(centre) * Affine::scale(PRESS_SCALE) * Affine::translate(-centre),
            );
        }
        self.face.paint_child(ctx, scene);
        if self.pressed {
            scene.pop_transform();
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        let InputEvent::Pointer(pointer) = event else {
            // Focus-routed `Key`/`Ime` fold into the shared source exactly as the grid's do.
            if !ctx.has_focus() {
                return EventResult::Ignored;
            }
            if self.seam.absorb(event).is_none() {
                return EventResult::Ignored;
            }
            ctx.publish_ime_state(cap_ime_state(&self.seam, self.keyboard_down));
            ctx.request_redraw();
            return EventResult::Handled;
        };
        match pointer.phase {
            PointerPhase::Down => {
                // Claim focus first: a hand-off, not a session blur, so the grid must not scrub.
                self.seam.claim_focus();
                ctx.request_focus();
                ctx.publish_ime_state(cap_ime_state(&self.seam, self.keyboard_down));
                self.pressed = true;
                self.captured = true;
                self.start = pointer.position;
                ctx.capture_pointer();
                ctx.request_redraw();
                EventResult::Handled
            }
            PointerPhase::Move => {
                if !self.captured {
                    return EventResult::Ignored;
                }
                let risen = self.start.y - pointer.position.y;
                let across = pointer.position.x - self.start.x;
                if self.swipe.is_some()
                    && self.swiped.is_none()
                    && across.abs() >= SWIPE_THRESHOLD
                    && across.abs() > risen.abs()
                {
                    self.swiped = Some(across < 0.0);
                }
                self.set_lifting(risen >= SWIPE_THRESHOLD && self.lift.is_some());
                self.pressed =
                    self.lifting || self.swiped.is_some() || inside(pointer.position, ctx.size());
                ctx.request_redraw();
                EventResult::Handled
            }
            PointerPhase::Up => {
                if !self.captured {
                    return EventResult::Ignored;
                }
                let action: Option<Press> = match (&self.lift, &self.swipe, self.swiped) {
                    (Some(lift), _, _) if self.lifting => Some(Rc::clone(&lift.send)),
                    (_, Some(swipe), Some(left)) => {
                        let swipe = Rc::clone(swipe);
                        Some(Rc::new(move || swipe(left)))
                    }
                    _ => inside(pointer.position, ctx.size()).then(|| Rc::clone(&self.tap)),
                };
                self.release(ctx);
                if let Some(action) = action {
                    action();
                    ctx.publish_ime_state(cap_ime_state(&self.seam, self.keyboard_down));
                }
                EventResult::Handled
            }
            // A cancelled gesture sends nothing, lifted or not.
            PointerPhase::Cancel => {
                self.release(ctx);
                EventResult::Handled
            }
        }
    }

    fn semantics(&self, ctx: &mut SemanticsCtx) {
        ctx.push_node(Role::Button, |node| {
            node.set_label(self.name);
            node.add_action(Action::Click);
            if let Some(toggled) = self.toggled {
                node.set_toggled(toggled);
            }
            if let Some(expanded) = self.expanded {
                node.set_expanded(expanded);
            }
        });
    }
}

/// Mounted for the rail's life and painted only while its key is lifted, so a swipe needs no
/// rebuild to show or hide it.
pub(crate) struct PopView<State: 'static> {
    pub slot: RailSlot,
    pub lifted: Rc<Cell<Option<RailSlot>>>,
    pub fill: Color,
    pub shadow: Color,
    pub content: AnyView<State>,
}

pub(crate) struct PopWidget {
    slot: RailSlot,
    lifted: Rc<Cell<Option<RailSlot>>>,
    fill: Color,
    shadow: Color,
    content: ChildPod,
}

impl<State: 'static> View<State> for PopView<State> {
    type Element = PopWidget;

    fn build(&self, ctx: &mut BuildCtx<'_>) -> PopWidget {
        PopWidget {
            slot: self.slot,
            lifted: Rc::clone(&self.lifted),
            fill: self.fill,
            shadow: self.shadow,
            content: build_child(&self.content, ctx),
        }
    }

    fn rebuild(&self, prev: &Self, element: &mut PopWidget, ctx: &mut BuildCtx<'_>) -> ChangeFlags {
        element.slot = self.slot;
        element.lifted = Rc::clone(&self.lifted);
        element.fill = self.fill;
        element.shadow = self.shadow;
        rebuild_child(&prev.content, &self.content, &mut element.content, ctx) | ChangeFlags::PAINT
    }

    fn teardown(&self, element: &mut PopWidget, ctx: &mut BuildCtx<'_>) {
        teardown_child(&self.content, &mut element.content, ctx);
    }
}

impl Widget for PopWidget {
    fn layout(&mut self, ctx: &mut LayoutCtx, bc: &BoxConstraints) -> Size {
        let size = bc.constrain(Size::new(POP_WIDTH, POP_HEIGHT));
        self.content.layout_child(ctx, &BoxConstraints::tight(size));
        self.content.set_origin(Point::ZERO);
        size
    }

    fn paint(&mut self, ctx: &mut PaintCtx, scene: &mut dyn PaintScene) {
        if self.lifted.get() != Some(self.slot) {
            return;
        }
        let origin = ctx.origin();
        let size = ctx.size();
        let dropped = Point::new(origin.x, origin.y + POP_SHADOW_DROP);
        scene.draw_shadow(dropped, size, POP_RADIUS, POP_SHADOW_BLUR, self.shadow);
        scene.fill_rounded_rect(origin, size, POP_RADIUS, self.fill);
        self.content.paint_child(ctx, scene);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &InputEvent) -> EventResult {
        route_event_single(&mut self.content, ctx, event)
    }

    fn semantics(&self, _ctx: &mut SemanticsCtx) {}
}
