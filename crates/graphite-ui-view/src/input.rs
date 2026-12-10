use glam::DVec2;
use graphite_ui::gpui_kit;
use std::borrow::Cow;

/// An action id in command syntax, such as `view.pan`; the set is open.
pub type ActionId = Cow<'static, str>;

/// Modifier keys, matched exactly by a [`Trigger`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// Command on macOS, the Windows key elsewhere.
    pub platform: bool,
}

impl Modifiers {
    pub const NONE: Self = Self::new(false, false, false, false);
    pub const CTRL: Self = Self::new(true, false, false, false);
    pub const ALT: Self = Self::new(false, true, false, false);
    pub const SHIFT: Self = Self::new(false, false, true, false);
    pub const PLATFORM: Self = Self::new(false, false, false, true);
    /// Command on macOS and Ctrl elsewhere: the key that toggles selection.
    pub const SECONDARY: Self = if cfg!(target_os = "macos") {
        Self::PLATFORM
    } else {
        Self::CTRL
    };

    pub const fn new(ctrl: bool, alt: bool, shift: bool, platform: bool) -> Self {
        Self {
            ctrl,
            alt,
            shift,
            platform,
        }
    }
    pub const fn and(self, other: Self) -> Self {
        Self::new(
            self.ctrl || other.ctrl,
            self.alt || other.alt,
            self.shift || other.shift,
            self.platform || other.platform,
        )
    }
}

impl From<gpui_kit::Modifiers> for Modifiers {
    fn from(m: gpui_kit::Modifiers) -> Self {
        Self::new(m.control, m.alt, m.shift, m.platform)
    }
}

/// A pointer or device button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Button {
    Left,
    Middle,
    Right,
    Back,
    Forward,
    /// A button of a motion device or another controller, by number.
    Device(u8),
}

impl From<gpui_kit::MouseButton> for Button {
    fn from(button: gpui_kit::MouseButton) -> Self {
        use gpui_kit::{MouseButton, NavigationDirection};
        match button {
            MouseButton::Left => Self::Left,
            MouseButton::Middle => Self::Middle,
            MouseButton::Right => Self::Right,
            MouseButton::Navigate(NavigationDirection::Back) => Self::Back,
            MouseButton::Navigate(NavigationDirection::Forward) => Self::Forward,
        }
    }
}

/// What produced a scroll: decided per event, never kept as a mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum DeviceClass {
    /// A notched wheel reporting lines.
    Wheel,
    /// A touchpad or touch screen reporting pixels or touch phases.
    TouchSurface,
}

/// One axis of a six-axis motion device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum MotionAxis {
    TranslateX,
    TranslateY,
    TranslateZ,
    RotateX,
    RotateY,
    RotateZ,
}

impl MotionAxis {
    pub const ALL: [Self; 6] = [
        Self::TranslateX,
        Self::TranslateY,
        Self::TranslateZ,
        Self::RotateX,
        Self::RotateY,
        Self::RotateZ,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollDelta {
    Lines(DVec2),
    Pixels(DVec2),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchPhase {
    Started,
    Ended,
    Cancelled,
}

/// One scroll event, free of GPUI.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollSample {
    pub position: DVec2,
    pub delta: ScrollDelta,
    /// Set only when the platform reported the start or end of a touch.
    pub touch_phase: Option<TouchPhase>,
    pub modifiers: Modifiers,
}

/// Decides, for each scroll event, which device it came from.
pub trait DeviceClassifier {
    fn classify(&self, sample: &ScrollSample) -> DeviceClass;
}

/// Whether the platform may report a touch surface as wheel lines. X11
/// does; Windows, through Direct Manipulation, and macOS report touchpads as
/// pixels with touch phases, so their fractional lines come from
/// high-resolution and free-spinning wheels.
const LINES_MAY_BE_TOUCH: bool = cfg!(not(any(target_os = "windows", target_os = "macos")));

/// Pixel deltas or a touch phase mean a touch surface; line deltas a wheel,
/// unless they move both ways at once. Where the platform may send a
/// touchpad as lines, fractional ones are taken for a touch surface too,
/// as a wheel with notches never sends them.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultClassifier;

impl DeviceClassifier for DefaultClassifier {
    fn classify(&self, sample: &ScrollSample) -> DeviceClass {
        let notched = |d: f64| !LINES_MAY_BE_TOUCH || (d - d.round()).abs() < 1e-3;
        match (sample.delta, sample.touch_phase) {
            (ScrollDelta::Lines(d), None)
                if notched(d.x) && notched(d.y) && (d.x == 0. || d.y == 0.) =>
            {
                DeviceClass::Wheel
            }
            _ => DeviceClass::TouchSurface,
        }
    }
}

/// A physical pattern of input.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum TriggerKind {
    /// A scroll from one class of device, or from any when `None`.
    Scroll(Option<DeviceClass>),
    Pinch,
    Drag(Button),
    Click(Button),
    DoubleClick(Button),
    /// A key held down, in keystroke syntax (`space`, `s`): begins on press, ends on release.
    Key(Cow<'static, str>),
    Motion(MotionAxis),
}

impl TriggerKind {
    /// How closely `self` describes `seen`, or `None` when it does not.
    fn fit(&self, seen: &Self) -> Option<u32> {
        match (self, seen) {
            (Self::Scroll(None), Self::Scroll(_)) => Some(0),
            (a, b) if a == b => Some(1),
            _ => None,
        }
    }
}

/// A [`TriggerKind`] with the modifiers that must be down, exactly, and
/// optionally a key that must be held, as for Space-drag.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct Trigger {
    pub kind: TriggerKind,
    #[cfg_attr(feature = "serde", serde(default))]
    pub modifiers: Modifiers,
    #[cfg_attr(feature = "serde", serde(default))]
    pub held: Option<Cow<'static, str>>,
}

impl Trigger {
    pub fn new(kind: TriggerKind) -> Self {
        Self {
            kind,
            modifiers: Modifiers::NONE,
            held: None,
        }
    }
    pub fn wheel() -> Self {
        Self::new(TriggerKind::Scroll(Some(DeviceClass::Wheel)))
    }
    pub fn touch_scroll() -> Self {
        Self::new(TriggerKind::Scroll(Some(DeviceClass::TouchSurface)))
    }
    pub fn scroll() -> Self {
        Self::new(TriggerKind::Scroll(None))
    }
    pub fn pinch() -> Self {
        Self::new(TriggerKind::Pinch)
    }
    pub fn drag(button: Button) -> Self {
        Self::new(TriggerKind::Drag(button))
    }
    pub fn click(button: Button) -> Self {
        Self::new(TriggerKind::Click(button))
    }
    pub fn double_click(button: Button) -> Self {
        Self::new(TriggerKind::DoubleClick(button))
    }
    pub fn key(key: impl Into<Cow<'static, str>>) -> Self {
        Self::new(TriggerKind::Key(key.into()))
    }
    pub fn motion(axis: MotionAxis) -> Self {
        Self::new(TriggerKind::Motion(axis))
    }
    pub fn with(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
    pub fn holding(mut self, key: impl Into<Cow<'static, str>>) -> Self {
        self.held = Some(key.into());
        self
    }

    fn fit(&self, kind: &TriggerKind, modifiers: Modifiers, held: &[Cow<str>]) -> Option<u32> {
        let held_fit = match &self.held {
            None => 0,
            Some(key) if held.iter().any(|h| h == key) => 2,
            Some(_) => return None,
        };
        (self.modifiers == modifiers)
            .then(|| self.kind.fit(kind))
            .flatten()
            .map(|fit| fit + held_fit)
    }
}

/// How an action scales and shapes its input.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ActionParams {
    /// Multiplies deltas and amounts.
    pub speed: f64,
    /// The zoom factor of one wheel notch, pinch step or click.
    pub step: f64,
    /// Keep only this screen axis of a delta: 0 for x, 1 for y.
    pub axis: Option<usize>,
    pub invert: bool,
    /// Keep moving after a drag is released.
    pub glide: bool,
    /// Put the whole of a delta on this screen axis (0 for x, 1 for y), so
    /// a wheel pans across or along whichever axis the platform reported.
    pub onto: Option<usize>,
}

impl Default for ActionParams {
    fn default() -> Self {
        Self {
            speed: 1.,
            step: 1.2,
            axis: None,
            invert: false,
            glide: false,
            onto: None,
        }
    }
}

impl ActionParams {
    pub fn speed(mut self, speed: f64) -> Self {
        self.speed = speed;
        self
    }
    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }
    pub fn axis(mut self, axis: Option<usize>) -> Self {
        self.axis = axis;
        self
    }
    pub fn invert(mut self, invert: bool) -> Self {
        self.invert = invert;
        self
    }
    pub fn glide(mut self, glide: bool) -> Self {
        self.glide = glide;
        self
    }
    pub fn onto(mut self, axis: Option<usize>) -> Self {
        self.onto = axis;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct Binding {
    pub trigger: Trigger,
    pub action: ActionId,
    #[cfg_attr(feature = "serde", serde(default))]
    pub params: ActionParams,
}

impl Binding {
    pub fn new(trigger: Trigger, action: impl Into<ActionId>, params: ActionParams) -> Self {
        Self {
            trigger,
            action: action.into(),
            params,
        }
    }
}

/// Two or more actions on one trigger; the first bound wins.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Conflict {
    pub trigger: Trigger,
    pub actions: Vec<ActionId>,
}

/// A view's continuous input: an ordered list of trigger, action and
/// parameters. The most specific match wins, then the earliest.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct InputBindings(Vec<Binding>);

impl InputBindings {
    pub fn new() -> Self {
        Self::default()
    }
    /// Adds a binding with default parameters.
    pub fn with(self, trigger: Trigger, action: impl Into<ActionId>) -> Self {
        self.with_params(trigger, action, ActionParams::default())
    }
    pub fn with_params(
        mut self,
        trigger: Trigger,
        action: impl Into<ActionId>,
        params: ActionParams,
    ) -> Self {
        self.bind(Binding::new(trigger, action, params));
        self
    }
    /// Appends `binding`; the earlier ones keep their precedence.
    pub fn bind(&mut self, binding: Binding) {
        self.0.push(binding);
    }
    /// Removes every binding of `trigger`; `false` when there was none.
    pub fn unbind(&mut self, trigger: &Trigger) -> bool {
        let before = self.0.len();
        self.0.retain(|b| &b.trigger != trigger);
        self.0.len() != before
    }
    pub fn unbind_action(&mut self, action: &str) -> bool {
        let before = self.0.len();
        self.0.retain(|b| b.action != action);
        self.0.len() != before
    }
    pub fn iter(&self) -> impl Iterator<Item = &Binding> {
        self.0.iter()
    }
    pub fn for_action<'a>(&'a self, action: &'a str) -> impl Iterator<Item = &'a Binding> {
        self.0.iter().filter(move |b| b.action == action)
    }
    /// The binding for input of `kind` with `modifiers` down and `held` keys held.
    pub fn find(
        &self,
        kind: &TriggerKind,
        modifiers: Modifiers,
        held: &[Cow<str>],
    ) -> Option<&Binding> {
        let mut best: Option<(u32, &Binding)> = None;
        for binding in &self.0 {
            if let Some(fit) = binding.trigger.fit(kind, modifiers, held)
                && best.is_none_or(|(b, _)| fit > b)
            {
                best = Some((fit, binding));
            }
        }
        best.map(|(_, binding)| binding)
    }
    /// Triggers bound to more than one action, for a settings page.
    pub fn conflicts(&self) -> Vec<Conflict> {
        let mut found: Vec<Conflict> = Vec::new();
        for binding in &self.0 {
            match found.iter_mut().find(|c| c.trigger == binding.trigger) {
                Some(c) if !c.actions.contains(&binding.action) => {
                    c.actions.push(binding.action.clone())
                }
                Some(_) => {}
                None => found.push(Conflict {
                    trigger: binding.trigger.clone(),
                    actions: vec![binding.action.clone()],
                }),
            }
        }
        found.retain(|c| c.actions.len() > 1);
        found
    }
}

impl FromIterator<Binding> for InputBindings {
    fn from_iter<I: IntoIterator<Item = Binding>>(iter: I) -> Self {
        Self(iter.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_most_specific_binding_wins() {
        let bindings = InputBindings::new()
            .with(Trigger::scroll(), "any")
            .with(Trigger::wheel(), "wheel")
            .with(Trigger::wheel().with(Modifiers::CTRL), "ctrl-wheel")
            .with(Trigger::drag(Button::Left), "select")
            .with(Trigger::drag(Button::Left).holding("space"), "pan")
            .with(Trigger::drag(Button::Left), "shadowed");
        let wheel = TriggerKind::Scroll(Some(DeviceClass::Wheel));
        let touch = TriggerKind::Scroll(Some(DeviceClass::TouchSurface));
        let left = TriggerKind::Drag(Button::Left);
        let space: [Cow<str>; 1] = ["space".into()];
        for (kind, modifiers, held, expected) in [
            (&wheel, Modifiers::NONE, &[][..], Some("wheel")),
            (&touch, Modifiers::NONE, &[], Some("any")),
            (&wheel, Modifiers::CTRL, &[], Some("ctrl-wheel")),
            (&touch, Modifiers::CTRL, &[], None),
            (&left, Modifiers::NONE, &[], Some("select")),
            (&left, Modifiers::NONE, &space, Some("pan")),
            (&left, Modifiers::SHIFT, &space, None),
        ] {
            let found = bindings.find(kind, modifiers, held).map(|b| &*b.action);
            assert_eq!(found, expected, "{kind:?} {modifiers:?} {held:?}");
        }
    }

    #[test]
    fn bindings_report_conflicts_and_unbind() {
        let mut bindings = InputBindings::new()
            .with(Trigger::drag(Button::Middle), "view.pan")
            .with(Trigger::drag(Button::Middle), "view.orbit")
            .with(Trigger::drag(Button::Middle), "view.pan")
            .with(Trigger::wheel(), "view.zoom");
        let conflicts = bindings.conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].actions, ["view.pan", "view.orbit"]);
        assert!(bindings.unbind_action("view.orbit"));
        assert!(bindings.conflicts().is_empty());
        assert!(bindings.unbind(&Trigger::wheel()));
        assert!(!bindings.unbind(&Trigger::wheel()));
        assert_eq!(bindings.iter().count(), 2);
    }

    #[test]
    fn scrolls_are_classified_per_event() {
        let sample = |delta, touch_phase| ScrollSample {
            position: DVec2::ZERO,
            delta,
            touch_phase,
            modifiers: Modifiers::NONE,
        };
        let lines = ScrollDelta::Lines(DVec2::Y);
        let pixels = ScrollDelta::Pixels(DVec2::Y);
        let part = ScrollDelta::Lines(DVec2::new(0., 0.35));
        let both = ScrollDelta::Lines(DVec2::new(1., 3.));
        for (sample, expected) in [
            (sample(lines, None), DeviceClass::Wheel),
            (
                sample(ScrollDelta::Lines(DVec2::X * -3.), None),
                DeviceClass::Wheel,
            ),
            (
                sample(part, None),
                if LINES_MAY_BE_TOUCH {
                    DeviceClass::TouchSurface
                } else {
                    DeviceClass::Wheel
                },
            ),
            (
                sample(
                    ScrollDelta::Pixels(DVec2::Y * 0.4),
                    Some(TouchPhase::Started),
                ),
                DeviceClass::TouchSurface,
            ),
            (sample(both, None), DeviceClass::TouchSurface),
            (sample(pixels, None), DeviceClass::TouchSurface),
            (
                sample(lines, Some(TouchPhase::Started)),
                DeviceClass::TouchSurface,
            ),
            (sample(lines, None), DeviceClass::Wheel),
        ] {
            assert_eq!(DefaultClassifier.classify(&sample), expected);
        }
    }
}
