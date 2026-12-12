use super::*;
use crate::nav::MOVES;
use crate::selection::SelectionSet;
use graphite_ui::gpui_kit::{Context, KeyDownEvent, KeyUpEvent, Window};
use graphite_ui_view::{
    Action, ActionParams, Clock, Flow, ModifierPolicy, Modifiers, Phase, SelectGesture,
    SelectionPolicy, ToolEvent, ViewInput, ViewQueries, actions,
};

impl Viewport3d {
    /// The move action of a held key or one step.
    pub(super) fn held_move(&self, axis: usize, back: bool, phase: Phase) -> Action {
        Action::new(actions::MOVE, phase, self.size() / 2.)
            .modifiers(Modifiers {
                shift: self.shift,
                ..Modifiers::NONE
            })
            .params(ActionParams::default().axis(Some(axis)).invert(back))
    }

    /// Starts or ends a move command held on `key`; `false` when `id` is
    /// not a move the controller takes.
    pub(super) fn hold(&mut self, key: &str, id: &str, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(&(id, axis, back)) = MOVES.iter().find(|(m, ..)| *m == id) else {
            return false;
        };
        if !self.controller.actions().contains(&actions::MOVE) {
            return false;
        }
        let held = self.held_moves.iter().position(|(k, _)| k == key);
        match (down, held) {
            (true, None) => {
                self.held_moves.push((key.to_owned(), id));
                self.transition = None;
                self.act(self.held_move(axis, back, Phase::Begin), cx);
            }
            (false, Some(at)) => {
                self.held_moves.remove(at);
                self.act(self.held_move(axis, back, Phase::End), cx);
            }
            _ => {}
        }
        true
    }

    /// Tells held moves when Shift goes down or up.
    pub(super) fn set_shift(&mut self, shift: bool, cx: &mut Context<Self>) {
        if shift == self.shift {
            return;
        }
        self.shift = shift;
        let first = self.held_moves.first().map(|(_, id)| *id);
        if let Some(&(_, axis, back)) = first.and_then(|id| MOVES.iter().find(|(m, ..)| *m == id)) {
            self.act(self.held_move(axis, back, Phase::Update), cx);
        }
    }

    /// Ends every held move, as when the view loses the keyboard.
    pub(super) fn release_moves(&mut self, cx: &mut Context<Self>) {
        let held: Vec<_> = self.held_moves.clone();
        for (key, id) in held {
            self.hold(&key, id, false, cx);
        }
    }

    pub(super) fn change_clock(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Clock)) {
        change(&mut self.clock);
        if self.tell_sources() {
            self.invalidate(cx);
        }
        self.report_time(cx);
        cx.notify();
    }

    pub(super) fn report_time(&mut self, cx: &mut Context<Self>) {
        if self.clock.revision() != self.time_seen {
            self.time_seen = self.clock.revision();
            cx.emit(ViewportEvent::TimeChanged(self.clock.time()));
        }
    }
}

impl Viewport3d {
    pub(super) fn handle(&mut self, input: ViewInput, cx: &mut Context<Self>) {
        if matches!(
            input,
            ViewInput::Down { .. }
                | ViewInput::Scroll(_)
                | ViewInput::Pinch { .. }
                | ViewInput::KeyDown { .. }
                | ViewInput::Motion { .. }
        ) {
            self.transition = None;
            self.glide = None;
            self.inertia.stop();
        }
        if let Some(at) = input.position() {
            self.pointer = Some(at.as_vec2());
        }
        let snapping =
            self.snap_on && !self.snapping.suspended && self.tools.active().id() != "navigate";
        let snap = match input.position() {
            Some(at) if snapping => self.snap_near(at, &[]),
            _ => None,
        };
        if snap != self.tool_cx.snap {
            cx.notify();
        }
        self.prepare_tool_cx();
        self.tool_cx.snap = snap;
        let event = ToolEvent {
            world: input.position().and_then(|at| self.queries().point_at(at)),
            input: input.clone(),
            time: self.clock.time(),
        };
        let flow = self.tools.dispatch(&event, &mut self.tool_cx);
        self.finish_tool_cx(cx);
        let routed = self.router.handle(
            &input,
            &self.preset.bindings,
            self.classifier.as_ref(),
            &self.preset.input,
        );
        if flow == Flow::Pass {
            for action in routed {
                self.act(action, cx);
            }
        }
        if let ViewInput::Move { position, .. } = input
            && !self.router.is_pressed()
        {
            let hover = self.queries().pick(position);
            if hover != self.hover {
                self.hover = hover;
                cx.emit(ViewportEvent::Hovered(hover));
            }
        }
    }

    pub(super) fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        match &*action.id {
            actions::SELECT => {
                let pick = self.queries().pick(action.position);
                if let Some(pick) = pick {
                    cx.emit(ViewportEvent::Picked(pick));
                }
                let op = ModifierPolicy::default().op(action.modifiers, &SelectGesture::Click);
                let hits = pick.map_or_else(SelectionSet::new, |pick| {
                    SelectionSet::from_pick(&pick).widen(&self.scene, self.options.granularity)
                });
                let mut next = self.selection.clone();
                if next.apply(op, &hits) {
                    self.set_selection(next, cx);
                }
            }
            actions::SNAP_OFF => {
                self.snapping.suspended = matches!(action.phase, Phase::Begin | Phase::Update);
            }
            id if self.controller.actions().contains(&id) => {
                if action.params.glide {
                    self.track_glide(&action, cx);
                }
                if id == actions::ORBIT {
                    self.orbiting = matches!(action.phase, Phase::Begin | Phase::Update);
                }
                self.navigate(&action, cx);
                // A held key moves the view from the next frame on.
                cx.notify();
            }
            _ if action.phase != Phase::Update => cx.emit(ViewportEvent::Action(action)),
            _ => {}
        }
    }

    /// Follows a drag whose binding glides, and carries it on past release.
    pub(super) fn track_glide(&mut self, action: &Action, cx: &mut Context<Self>) {
        let now = self.now();
        match action.phase {
            Phase::Begin => self.inertia.stop(),
            Phase::Update => self.inertia.track(now, action.delta),
            Phase::End
                if !graphite_ui::motion::reduced(cx)
                    && self.inertia.release(now, &self.preset.nav) =>
            {
                let mut carried = action.clone();
                carried.phase = Phase::Update;
                self.glide = Some((now, carried));
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_shift(event.keystroke.modifiers.shift, cx);
        let mut plain = event.keystroke.clone();
        plain.modifiers.shift = false;
        let command = self.preset.keymap.iter().find_map(|(id, keys)| {
            let moves = MOVES.iter().any(|(m, ..)| **m == *id);
            keys.iter()
                .any(|keys| {
                    same_stroke(keys, &event.keystroke) || (moves && same_stroke(keys, &plain))
                })
                .then(|| id.to_owned())
        });
        if let Some(id) = command {
            let key = event.keystroke.key.clone();
            let held = event.is_held && self.held_moves.iter().any(|(k, _)| *k == key);
            if held || self.hold(&key, &id, true, cx) || self.run_command(&id, cx) {
                cx.stop_propagation();
                return;
            }
        }
        self.handle(event.into(), cx);
    }

    pub(super) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.clone();
        if let Some((_, id)) = self.held_moves.iter().find(|(k, _)| *k == key).cloned() {
            self.hold(&key, id, false, cx);
            return;
        }
        self.handle(event.into(), cx);
    }
}
