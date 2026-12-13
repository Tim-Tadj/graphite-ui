//! What becomes of tools: arming, once or sticky, putting away and arming
//! again, key taps, and input lost to another window or element.
use super::*;
use crate::state::{CanvasEvent, ItemKey, Space2d};
use crate::tools::{ToolCursor, ToolMode};
use graphite_ui_view::{Modifiers, Tool, ViewInput};
use std::borrow::Cow;

/// Seconds a key may be held and still be a tap.
const TAP_HOLD: f64 = 0.5;
/// Pixels the pointer may travel while a key is held and still be a tap.
const TAP_SLOP: f64 = 4.;

/// How the armed tool behaves and what rides beside the pointer.
#[derive(Clone, Default)]
pub(super) struct Armed {
    pub mode: ToolMode,
    pub cursor: Option<ToolCursor>,
}

/// The tools the user picks from rather than draws with; arming another
/// does not put them aside for [`CanvasView::rearm_last_tool`].
fn is_pointer_mode(tool: &dyn Tool<Space2d>) -> bool {
    matches!(tool.id(), "canvas.select" | "canvas.pan")
}

struct Held {
    key: Cow<'static, str>,
    modifiers: Modifiers,
    at: f64,
    origin: Option<DVec2>,
    spoiled: bool,
}

/// Tells a key's tap from a hold, a drag or a chord.
#[derive(Default)]
pub(crate) struct KeyTap {
    held: Option<Held>,
}

impl KeyTap {
    /// Follows `input` at `time` seconds, with `pressed` true while a
    /// pointer button is down; on a tap's release, its key and modifiers.
    pub(crate) fn input(
        &mut self,
        input: &ViewInput,
        pressed: bool,
        pointer: Option<DVec2>,
        time: f64,
    ) -> Option<(Cow<'static, str>, Modifiers)> {
        match (input, &mut self.held) {
            // The key repeating while held.
            (ViewInput::KeyDown { key, .. }, Some(held)) if held.key == *key => {}
            (ViewInput::KeyDown { key, modifiers }, None) => {
                self.held = Some(Held {
                    key: key.clone(),
                    modifiers: *modifiers,
                    at: time,
                    origin: pointer,
                    spoiled: pressed,
                });
            }
            (ViewInput::KeyUp { key }, Some(held)) if held.key == *key => {
                let held = self.held.take()?;
                let tap = !held.spoiled && time - held.at <= TAP_HOLD;
                return tap.then_some((held.key, held.modifiers));
            }
            (ViewInput::Move { position, .. }, Some(held)) => {
                let origin = *held.origin.get_or_insert(*position);
                held.spoiled |= pressed || origin.distance(*position) > TAP_SLOP;
            }
            (
                ViewInput::KeyDown { .. }
                | ViewInput::Down { .. }
                | ViewInput::Scroll(_)
                | ViewInput::Pinch { .. }
                | ViewInput::Modifiers(_),
                Some(held),
            ) => held.spoiled = true,
            _ => {}
        }
        None
    }
}

impl CanvasView {
    /// Makes `tool` the active one over the default, sticky and without a
    /// tool cursor; an open text edit commits first.
    pub fn set_tool(&mut self, tool: Box<dyn Tool<Space2d>>, cx: &mut Context<Self>) {
        self.commit_text_edit(cx);
        self.put_away_tools();
        self.armed = Armed::default();
        self.tools.push(tool, &mut self.state);
        self.flush(cx);
    }
    /// Whether the armed tool returns to the default after each shape.
    pub fn set_tool_mode(&mut self, mode: ToolMode) {
        self.armed.mode = mode;
    }
    pub fn tool_mode(&self) -> ToolMode {
        self.armed.mode
    }
    /// What rides beside the pointer while the armed tool is.
    pub fn set_tool_cursor(&mut self, cursor: Option<ToolCursor>, cx: &mut Context<Self>) {
        self.armed.cursor = cursor;
        cx.notify();
    }
    /// Arms again the last tool put away other than Select and Pan, with its
    /// mode and cursor, over a pointer mode; `false` when there is none or
    /// another tool is armed. An open text edit commits first.
    pub fn rearm_last_tool(&mut self, cx: &mut Context<Self>) -> bool {
        let armed = self.tools.depth() > 0 && !is_pointer_mode(self.tools.active());
        if armed || self.last_tool.is_none() {
            return false;
        }
        self.commit_text_edit(cx);
        self.put_away_tools();
        if let Some((tool, armed)) = self.last_tool.take() {
            self.tools.push(tool, &mut self.state);
            self.armed = armed;
        }
        self.flush(cx);
        true
    }
    /// Pops every pushed tool, keeping the last one that draws.
    pub(super) fn put_away_tools(&mut self) {
        while let Some(tool) = self.tools.pop(&mut self.state) {
            self.put_away(tool);
        }
    }
    pub(super) fn put_away(&mut self, tool: Box<dyn Tool<Space2d>>) {
        let armed = std::mem::take(&mut self.armed);
        if !is_pointer_mode(tool.as_ref()) {
            self.last_tool = Some((tool, armed));
        }
    }
    /// What a tool finished: reported, then a once tool is put away with
    /// its item selected.
    pub(super) fn finish_tool(&mut self, item: Option<ItemKey>) {
        self.state.emit(CanvasEvent::ToolFinished { item });
        if self.armed.mode == ToolMode::Once
            && let Some(tool) = self.tools.pop(&mut self.state)
        {
            self.put_away(tool);
            if let Some(item) = item {
                self.state.select(SelectOp::Replace, &[item]);
            }
        }
    }
    /// Abandons what the pointer and keys were doing when their releases
    /// will not arrive: the window lost focus or another element took the
    /// pointer. A tool's gesture ends only if a press of its own was down;
    /// a pan keeps the view where it got to.
    pub fn lose_input(&mut self, cx: &mut Context<Self>) {
        let pressed = std::mem::take(&mut self.pressed);
        let navigating = self.navigating.take().is_some();
        self.tap = KeyTap::default();
        for action in self.router.cancel() {
            self.run_action(action, cx);
        }
        // A prompt cancels, as a press elsewhere does; a typed entry
        // closes, keeping its shape, as Esc closes it.
        self.cancel_prompt(cx);
        if self.state.typing() {
            self.tools.active_mut().cancel(&mut self.state);
        }
        if pressed > usize::from(navigating) {
            self.tools.active_mut().cancel(&mut self.state);
        }
        self.flush(cx);
    }
    /// Follows key taps and reports them.
    pub(super) fn follow_taps(&mut self, input: &ViewInput) {
        let now = self.now();
        let tap = self.tap.input(input, self.pressed > 0, self.pointer, now);
        if let Some((key, modifiers)) = tap {
            self.state.emit(CanvasEvent::KeyTapped { key, modifiers });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_ui_view::{Button, ScrollDelta, ScrollSample};

    #[test]
    fn ui_mk_205_206_a_tap_is_not_a_hold_a_drag_or_a_chord() {
        let none = Modifiers::NONE;
        let key = |k: &'static str, down: bool| match down {
            true => ViewInput::KeyDown {
                key: k.into(),
                modifiers: none,
            },
            false => ViewInput::KeyUp { key: k.into() },
        };
        let to = |x: f64| ViewInput::Move {
            position: DVec2::new(x, 0.),
            modifiers: none,
        };
        let button = |down: bool| match down {
            true => ViewInput::Down {
                button: Button::Left,
                position: DVec2::ZERO,
                modifiers: none,
                clicks: 1,
            },
            false => ViewInput::Up {
                button: Button::Left,
                position: DVec2::ZERO,
                modifiers: none,
            },
        };
        let wheel = ViewInput::Scroll(ScrollSample {
            position: DVec2::ZERO,
            delta: ScrollDelta::Lines(DVec2::Y),
            touch_phase: None,
            modifiers: none,
        });
        let (space, up) = (key("space", true), key("space", false));
        // (case, inputs at their times, a button already down, tapped)
        type Row = (&'static str, Vec<(ViewInput, f64)>, bool, bool);
        let rows: Vec<Row> = vec![
            (
                "tap",
                vec![(space.clone(), 0.), (up.clone(), 0.1)],
                false,
                true,
            ),
            (
                "held too long",
                vec![(space.clone(), 0.), (up.clone(), 0.6)],
                false,
                false,
            ),
            (
                "repeats while held",
                vec![
                    (space.clone(), 0.),
                    (space.clone(), 0.05),
                    (up.clone(), 0.1),
                ],
                false,
                true,
            ),
            (
                "pointer within the slop",
                vec![(space.clone(), 0.), (to(3.), 0.05), (up.clone(), 0.1)],
                false,
                true,
            ),
            (
                "pointer travelled",
                vec![(space.clone(), 0.), (to(10.), 0.05), (up.clone(), 0.1)],
                false,
                false,
            ),
            (
                "a Space-drag pan",
                vec![
                    (space.clone(), 0.),
                    (button(true), 0.05),
                    (to(2.), 0.06),
                    (button(false), 0.08),
                    (up.clone(), 0.1),
                ],
                false,
                false,
            ),
            (
                "a button already down",
                vec![(space.clone(), 0.), (up.clone(), 0.1)],
                true,
                false,
            ),
            (
                "a chord",
                vec![
                    (space.clone(), 0.),
                    (key("v", true), 0.02),
                    (key("v", false), 0.04),
                    (up.clone(), 0.1),
                ],
                false,
                false,
            ),
            (
                "a modifier pressed",
                vec![
                    (space.clone(), 0.),
                    (ViewInput::Modifiers(Modifiers::SHIFT), 0.02),
                    (up.clone(), 0.1),
                ],
                false,
                false,
            ),
            (
                "a wheel turned",
                vec![(space.clone(), 0.), (wheel, 0.02), (up.clone(), 0.1)],
                false,
                false,
            ),
        ];
        for (case, inputs, pressed, tapped) in rows {
            let mut tap = KeyTap::default();
            let mut got = None;
            for (input, time) in &inputs {
                got = got.or(tap.input(input, pressed, Some(DVec2::ZERO), *time));
            }
            assert_eq!(
                got.map(|(k, _)| k),
                tapped.then(|| "space".into()),
                "{case}"
            );
        }
    }
}
