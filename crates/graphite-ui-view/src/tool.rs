use crate::router::ViewInput;
use crate::space::ViewSpace;

/// What a tool sees: the raw input and, for pointer input, the world point.
#[derive(Clone, Debug)]
pub struct ToolEvent<P> {
    pub input: ViewInput,
    pub world: Option<P>,
    /// Seconds, on the view's clock.
    pub time: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Not handled: offer the event to the next tool, then the bindings.
    Pass,
    Consumed,
    /// Consumed, and the tool is finished: a modal tool is popped.
    Finished,
}

/// An interaction: selecting, measuring, drawing, moving. It receives input
/// before bindings do and acts through `S::Cx`: cursor, overlay, picks,
/// snaps, jobs and frames.
pub trait Tool<S: ViewSpace> {
    fn id(&self) -> &str;
    fn event(&mut self, event: &ToolEvent<S::Point>, cx: &mut S::Cx) -> Flow;
    /// Abandons a gesture in progress; `false` when there was none.
    fn cancel(&mut self, _cx: &mut S::Cx) -> bool {
        false
    }
    fn activate(&mut self, _cx: &mut S::Cx) {}
    fn deactivate(&mut self, _cx: &mut S::Cx) {}
    /// The camera or the view's size changed; for overlays sized on screen.
    fn view_changed(&mut self, _cx: &mut S::Cx) {}
}

/// What one press of `view.cancel` undid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelStep {
    /// The active tool's gesture.
    Gesture,
    /// A tool was popped; the one under it, or the default, is active.
    Tool,
    /// Nothing else to cancel: the view clears its selection.
    Selection,
}

/// The default tool, tools pushed over it (the top one is active, so modal
/// tools stack), and always-on tools that see what the active one passes.
pub struct ToolStack<S: ViewSpace> {
    default: Box<dyn Tool<S>>,
    stack: Vec<Box<dyn Tool<S>>>,
    always_on: Vec<Box<dyn Tool<S>>>,
    /// Offer events to always-on tools before the active tool.
    pub always_on_first: bool,
}

impl<S: ViewSpace> ToolStack<S> {
    pub fn new(default: Box<dyn Tool<S>>) -> Self {
        Self {
            default,
            stack: Vec::new(),
            always_on: Vec::new(),
            always_on_first: false,
        }
    }
    pub fn active(&self) -> &dyn Tool<S> {
        self.stack.last().unwrap_or(&self.default).as_ref()
    }
    pub fn active_mut(&mut self) -> &mut dyn Tool<S> {
        self.stack.last_mut().unwrap_or(&mut self.default).as_mut()
    }
    pub fn depth(&self) -> usize {
        self.stack.len()
    }
    /// Replaces every pushed tool with `tool`, cancelling their gestures.
    pub fn set_tool(&mut self, tool: Box<dyn Tool<S>>, cx: &mut S::Cx) {
        while self.pop(cx).is_some() {}
        self.push(tool, cx);
    }
    /// Pushes a modal tool over the active one, which keeps its state.
    pub fn push(&mut self, mut tool: Box<dyn Tool<S>>, cx: &mut S::Cx) {
        self.active_mut().cancel(cx);
        tool.activate(cx);
        self.stack.push(tool);
    }
    pub fn pop(&mut self, cx: &mut S::Cx) -> Option<Box<dyn Tool<S>>> {
        let mut tool = self.stack.pop()?;
        tool.cancel(cx);
        tool.deactivate(cx);
        Some(tool)
    }
    /// Replaces the default tool, returning the old one.
    pub fn set_default(&mut self, mut tool: Box<dyn Tool<S>>, cx: &mut S::Cx) -> Box<dyn Tool<S>> {
        self.default.cancel(cx);
        tool.activate(cx);
        std::mem::replace(&mut self.default, tool)
    }
    pub fn always_on(&mut self) -> &mut Vec<Box<dyn Tool<S>>> {
        &mut self.always_on
    }

    /// Tells the active and always-on tools that the view moved.
    pub fn view_changed(&mut self, cx: &mut S::Cx) {
        self.active_mut().view_changed(cx);
        for tool in &mut self.always_on {
            tool.view_changed(cx);
        }
    }

    /// Offers `event` to the tools in order; `Pass` means the bindings get it.
    pub fn dispatch(&mut self, event: &ToolEvent<S::Point>, cx: &mut S::Cx) -> Flow {
        let active_first = !self.always_on_first;
        if active_first && let Some(flow) = self.offer_active(event, cx) {
            return flow;
        }
        for tool in &mut self.always_on {
            if tool.event(event, cx) != Flow::Pass {
                return Flow::Consumed;
            }
        }
        if !active_first && let Some(flow) = self.offer_active(event, cx) {
            return flow;
        }
        Flow::Pass
    }

    fn offer_active(&mut self, event: &ToolEvent<S::Point>, cx: &mut S::Cx) -> Option<Flow> {
        match self.active_mut().event(event, cx) {
            Flow::Pass => None,
            Flow::Finished => {
                self.pop(cx);
                Some(Flow::Finished)
            }
            Flow::Consumed => Some(Flow::Consumed),
        }
    }

    /// One step of the cancel chain: the gesture, then the tool, then the selection.
    pub fn cancel(&mut self, cx: &mut S::Cx) -> CancelStep {
        if self.active_mut().cancel(cx) {
            CancelStep::Gesture
        } else if self.pop(cx).is_some() {
            CancelStep::Tool
        } else {
            CancelStep::Selection
        }
    }
}

/// A change in progress: started, updated as the pointer moves, then
/// committed for the application to apply, or cancelled.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditGesture<C> {
    change: Option<C>,
}

impl<C> EditGesture<C> {
    pub fn new() -> Self {
        Self { change: None }
    }
    /// Begins with `change`, returning any gesture it replaced.
    pub fn start(&mut self, change: C) -> Option<C> {
        self.change.replace(change)
    }
    /// Replaces the transient change; ignored when no gesture is active.
    pub fn update(&mut self, change: C) {
        if let Some(current) = self.change.as_mut() {
            *current = change;
        }
    }
    pub fn change(&self) -> Option<&C> {
        self.change.as_ref()
    }
    pub fn is_active(&self) -> bool {
        self.change.is_some()
    }
    pub fn commit(&mut self) -> Option<C> {
        self.change.take()
    }
    /// Ends without committing, returning the change to revert.
    pub fn cancel(&mut self) -> Option<C> {
        self.change.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Button, Modifiers};
    use glam::DVec2;

    struct Space;
    impl ViewSpace for Space {
        type Pose = ();
        type Point = DVec2;
        type Pick = ();
        type Cx = Vec<String>;
    }

    /// Consumes presses of `button`; finishes on a press of the right button.
    struct Probe {
        id: &'static str,
        button: Button,
        busy: bool,
    }
    impl Tool<Space> for Probe {
        fn id(&self) -> &str {
            self.id
        }
        fn event(&mut self, event: &ToolEvent<DVec2>, log: &mut Vec<String>) -> Flow {
            let ViewInput::Down { button, .. } = event.input else {
                return Flow::Pass;
            };
            log.push(format!("{} {button:?}", self.id));
            if button == Button::Right {
                return Flow::Finished;
            }
            self.busy = button == self.button;
            if self.busy {
                Flow::Consumed
            } else {
                Flow::Pass
            }
        }
        fn cancel(&mut self, log: &mut Vec<String>) -> bool {
            log.push(format!("cancel {}", self.id));
            std::mem::take(&mut self.busy)
        }
    }

    fn probe(id: &'static str, button: Button) -> Box<dyn Tool<Space>> {
        Box::new(Probe {
            id,
            button,
            busy: false,
        })
    }
    fn press(button: Button) -> ToolEvent<DVec2> {
        let input = ViewInput::Down {
            button,
            position: DVec2::ZERO,
            modifiers: Modifiers::NONE,
            clicks: 1,
        };
        ToolEvent {
            input,
            world: None,
            time: 0.,
        }
    }

    #[test]
    fn events_reach_the_active_tool_then_always_on_ones() {
        let mut log = Vec::new();
        let mut tools = ToolStack::new(probe("select", Button::Left));
        tools.always_on().push(probe("hover", Button::Middle));
        for (button, flow, active) in [
            (Button::Left, Flow::Consumed, "select"),
            (Button::Middle, Flow::Consumed, "select"),
            (Button::Back, Flow::Pass, "select"),
        ] {
            assert_eq!(tools.dispatch(&press(button), &mut log), flow, "{button:?}");
            assert_eq!(tools.active().id(), active);
        }
        tools.push(probe("measure", Button::Left), &mut log);
        assert_eq!(
            tools.dispatch(&press(Button::Right), &mut log),
            Flow::Finished
        );
        assert_eq!(
            (tools.active().id(), tools.depth()),
            ("select", 0),
            "a finished modal tool pops"
        );
    }

    #[test]
    fn cancel_walks_gesture_tool_then_selection() {
        let mut log = Vec::new();
        let mut tools = ToolStack::new(probe("select", Button::Left));
        tools.set_tool(probe("line", Button::Left), &mut log);
        tools.push(probe("measure", Button::Left), &mut log);
        tools.dispatch(&press(Button::Left), &mut log);
        let steps: Vec<_> = (0..5).map(|_| tools.cancel(&mut log)).collect();
        use CancelStep::*;
        assert_eq!(steps, [Gesture, Tool, Tool, Selection, Selection]);
        assert_eq!(tools.active().id(), "select");
    }

    #[test]
    fn an_edit_gesture_commits_or_cancels_once() {
        let mut edit = EditGesture::new();
        edit.update(1);
        assert!(!edit.is_active(), "no update before start");
        assert_eq!(edit.start(2), None);
        edit.update(3);
        assert_eq!(edit.change(), Some(&3));
        assert_eq!(edit.commit(), Some(3));
        assert_eq!(edit.cancel(), None);
    }
}
