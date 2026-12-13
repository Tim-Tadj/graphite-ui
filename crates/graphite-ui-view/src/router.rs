use crate::input::{
    ActionId, ActionParams, Button, DeviceClass, DeviceClassifier, InputBindings, Modifiers,
    MotionAxis, ScrollDelta, ScrollSample, TouchPhase, TriggerKind,
};
use glam::DVec2;
use graphite_ui::gpui_kit;
use std::borrow::Cow;

/// Pointer, key, scroll and motion input, free of GPUI. Build one from a
/// GPUI event with `From`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ViewInput {
    Scroll(ScrollSample),
    /// `delta` is the fractional zoom of this event: 0.1 is 10% larger.
    Pinch {
        position: DVec2,
        delta: f64,
        modifiers: Modifiers,
    },
    Down {
        button: Button,
        position: DVec2,
        modifiers: Modifiers,
        clicks: usize,
    },
    Move {
        position: DVec2,
        modifiers: Modifiers,
    },
    Up {
        button: Button,
        position: DVec2,
        modifiers: Modifiers,
    },
    KeyDown {
        key: Cow<'static, str>,
        modifiers: Modifiers,
    },
    KeyUp {
        key: Cow<'static, str>,
    },
    /// Text a key typed, as a layout and the modifiers make it (`<` for
    /// Shift+comma on a US layout): offered to tools before its key down,
    /// which follows only when no tool took the text.
    Text(Cow<'static, str>),
    /// The modifier keys now down; each one pressed or released acts as a
    /// held key named `ctrl`, `alt`, `shift` or `platform`.
    Modifiers(Modifiers),
    /// Six-axis motion in [`MotionAxis::ALL`] order.
    Motion {
        axes: [f64; 6],
        modifiers: Modifiers,
    },
}

impl ViewInput {
    pub fn position(&self) -> Option<DVec2> {
        match self {
            Self::Scroll(s) => Some(s.position),
            Self::Pinch { position, .. }
            | Self::Down { position, .. }
            | Self::Move { position, .. }
            | Self::Up { position, .. } => Some(*position),
            _ => None,
        }
    }
}

fn point(p: gpui_kit::Point<gpui_kit::Pixels>) -> DVec2 {
    DVec2::new(f32::from(p.x).into(), f32::from(p.y).into())
}

impl From<&gpui_kit::ScrollEvent> for ViewInput {
    fn from(e: &gpui_kit::ScrollEvent) -> Self {
        let delta = match e.delta {
            gpui_kit::ScrollDelta::Lines(d) => {
                ScrollDelta::Lines(DVec2::new(d.x.into(), d.y.into()))
            }
            gpui_kit::ScrollDelta::Pixels(d) => ScrollDelta::Pixels(point(d)),
        };
        let touch_phase = match e.touch_phase {
            gpui_kit::TouchPhase::Started => Some(TouchPhase::Started),
            gpui_kit::TouchPhase::Ended => Some(TouchPhase::Ended),
            gpui_kit::TouchPhase::Cancelled => Some(TouchPhase::Cancelled),
            gpui_kit::TouchPhase::Moved => None,
        };
        Self::Scroll(ScrollSample {
            position: point(e.position),
            delta,
            touch_phase,
            modifiers: e.modifiers.into(),
        })
    }
}

impl From<&gpui_kit::PinchEvent> for ViewInput {
    fn from(e: &gpui_kit::PinchEvent) -> Self {
        Self::Pinch {
            position: point(e.position),
            delta: e.delta.into(),
            modifiers: e.modifiers.into(),
        }
    }
}

impl From<&gpui_kit::MouseDownEvent> for ViewInput {
    fn from(e: &gpui_kit::MouseDownEvent) -> Self {
        Self::Down {
            button: e.button.into(),
            position: point(e.position),
            modifiers: e.modifiers.into(),
            clicks: e.click_count,
        }
    }
}

impl From<&gpui_kit::MouseMoveEvent> for ViewInput {
    fn from(e: &gpui_kit::MouseMoveEvent) -> Self {
        Self::Move {
            position: point(e.position),
            modifiers: e.modifiers.into(),
        }
    }
}

impl From<&gpui_kit::MouseUpEvent> for ViewInput {
    fn from(e: &gpui_kit::MouseUpEvent) -> Self {
        Self::Up {
            button: e.button.into(),
            position: point(e.position),
            modifiers: e.modifiers.into(),
        }
    }
}

impl From<&gpui_kit::KeyDownEvent> for ViewInput {
    fn from(e: &gpui_kit::KeyDownEvent) -> Self {
        Self::KeyDown {
            key: e.keystroke.key.clone().into(),
            modifiers: e.keystroke.modifiers.into(),
        }
    }
}

impl From<&gpui_kit::ModifiersChangedEvent> for ViewInput {
    fn from(e: &gpui_kit::ModifiersChangedEvent) -> Self {
        Self::Modifiers(e.modifiers.into())
    }
}

impl From<&gpui_kit::KeyUpEvent> for ViewInput {
    fn from(e: &gpui_kit::KeyUpEvent) -> Self {
        Self::KeyUp {
            key: e.keystroke.key.clone().into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Begin,
    Update,
    End,
    Cancel,
    /// A click, a scroll step or a pinch step: begins and ends at once.
    Once,
}

/// What a binding asks a controller or the view to do.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Action {
    pub id: ActionId,
    pub phase: Phase,
    /// Pixels moved since the last update, or scrolled, already scaled by the params.
    pub delta: DVec2,
    /// Signed steps: wheel notches, pinch steps, drag height in notches or an
    /// axis value; positive zooms in. A zoom is `params.step.powf(amount)`.
    pub amount: f64,
    pub position: DVec2,
    pub modifiers: Modifiers,
    pub device: Option<DeviceClass>,
    pub params: ActionParams,
}

impl Action {
    /// An action at `position` with no delta, amount, modifiers or device.
    pub fn new(id: impl Into<ActionId>, phase: Phase, position: DVec2) -> Self {
        Self {
            id: id.into(),
            phase,
            delta: DVec2::ZERO,
            amount: 0.,
            position,
            modifiers: Modifiers::NONE,
            device: None,
            params: ActionParams::default(),
        }
    }
    pub fn delta(mut self, delta: DVec2) -> Self {
        self.delta = delta;
        self
    }
    pub fn amount(mut self, amount: f64) -> Self {
        self.amount = amount;
        self
    }
    pub fn modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
    pub fn device(mut self, device: Option<DeviceClass>) -> Self {
        self.device = device;
        self
    }
    pub fn params(mut self, params: ActionParams) -> Self {
        self.params = params;
        self
    }
}

/// How raw input becomes actions.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct InputOptions {
    /// Pixels of touch scroll, or of drag for a drag zoom, that make one notch.
    pub notch_pixels: f64,
    /// Pixels one wheel line moves a pan.
    pub line_pixels: f64,
    /// A press that moves less than this is a click.
    pub drag_threshold: f64,
}

impl InputOptions {
    pub fn notch_pixels(mut self, pixels: f64) -> Self {
        self.notch_pixels = pixels;
        self
    }
    pub fn line_pixels(mut self, pixels: f64) -> Self {
        self.line_pixels = pixels;
        self
    }
    pub fn drag_threshold(mut self, pixels: f64) -> Self {
        self.drag_threshold = pixels;
        self
    }
}

impl Default for InputOptions {
    fn default() -> Self {
        Self {
            notch_pixels: 40.,
            line_pixels: 40.,
            drag_threshold: 3.,
        }
    }
}

struct Press {
    button: Button,
    modifiers: Modifiers,
    start: DVec2,
    last: DVec2,
    clicks: usize,
    /// Past the threshold: a release is no longer a click.
    moved: bool,
    /// The drag binding, once the press has moved past the threshold.
    dragging: Option<(ActionId, ActionParams)>,
}

/// Turns [`ViewInput`] into [`Action`]s through a view's bindings: recognises
/// drags against clicks, tracks held keys and scales scrolls and pinches.
#[derive(Default)]
pub struct InputRouter {
    press: Option<Press>,
    held: Vec<Cow<'static, str>>,
    keys: Vec<(Cow<'static, str>, ActionId, ActionParams)>,
    modifiers: Modifiers,
}

impl InputRouter {
    pub fn new() -> Self {
        Self::default()
    }
    /// Keys held down, in keystroke syntax.
    pub fn held(&self) -> &[Cow<'static, str>] {
        &self.held
    }
    /// Whether a button is down, dragging or not.
    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub fn handle(
        &mut self,
        input: &ViewInput,
        bindings: &InputBindings,
        classifier: &dyn DeviceClassifier,
        options: &InputOptions,
    ) -> Vec<Action> {
        let find = |kind: TriggerKind, modifiers| {
            bindings
                .find(&kind, modifiers, &self.held)
                .map(|b| (b.action.clone(), b.params))
        };
        let action = |(id, params): (ActionId, ActionParams), phase, delta: DVec2, amount: f64| {
            let delta = shape(delta, &params);
            let sign = if params.invert { -1. } else { 1. };
            Action {
                id,
                phase,
                delta,
                amount: amount * params.speed * sign,
                position: input.position().unwrap_or_default(),
                modifiers: Modifiers::NONE,
                device: None,
                params,
            }
        };
        match input {
            ViewInput::Scroll(sample) => {
                let device = classifier.classify(sample);
                let (delta, notches) = match sample.delta {
                    // Some platforms turn Shift+wheel into a sideways scroll.
                    ScrollDelta::Lines(d) => {
                        (d * options.line_pixels, if d.y != 0. { d.y } else { d.x })
                    }
                    ScrollDelta::Pixels(d) => (d, d.y / options.notch_pixels),
                };
                find(TriggerKind::Scroll(Some(device)), sample.modifiers)
                    .map(|b| Action {
                        device: Some(device),
                        modifiers: sample.modifiers,
                        ..action(b, Phase::Once, delta, notches)
                    })
                    .into_iter()
                    .collect()
            }
            ViewInput::Pinch {
                delta, modifiers, ..
            } => find(TriggerKind::Pinch, *modifiers)
                .map(|b| {
                    let steps = (1. + delta).max(1e-6).ln() / b.1.step.max(1. + 1e-6).ln();
                    Action {
                        modifiers: *modifiers,
                        device: Some(DeviceClass::TouchSurface),
                        ..action(b, Phase::Once, DVec2::ZERO, steps)
                    }
                })
                .into_iter()
                .collect(),
            ViewInput::Down {
                button,
                position,
                modifiers,
                clicks,
            } => {
                let out = self.cancel_press().into_iter().collect();
                self.press = Some(Press {
                    button: *button,
                    modifiers: *modifiers,
                    start: *position,
                    last: *position,
                    clicks: *clicks,
                    moved: false,
                    dragging: None,
                });
                out
            }
            ViewInput::Move { position, .. } => {
                let Some(press) = self.press.as_mut() else {
                    return Vec::new();
                };
                let modifiers = press.modifiers;
                press.moved |= press.start.distance(*position) >= options.drag_threshold;
                let (binding, phase, delta) = match press.dragging.clone() {
                    Some(b) => (b, Phase::Update, *position - press.last),
                    None if !press.moved => return Vec::new(),
                    None => match find(TriggerKind::Drag(press.button), modifiers) {
                        Some(b) => {
                            press.dragging = Some(b.clone());
                            (b, Phase::Begin, *position - press.start)
                        }
                        None => return Vec::new(),
                    },
                };
                press.last = *position;
                let amount = -delta.y / options.notch_pixels;
                vec![Action {
                    modifiers,
                    ..action(binding, phase, delta, amount)
                }]
            }
            ViewInput::Up { button, .. } => {
                let Some(press) = self.press.take_if(|p| p.button == *button) else {
                    return Vec::new();
                };
                let found = match press.dragging {
                    Some(b) => Some((b, Phase::End, 0.)),
                    None if press.moved => None,
                    None => (press.clicks >= 2)
                        .then(|| find(TriggerKind::DoubleClick(press.button), press.modifiers))
                        .flatten()
                        .or_else(|| find(TriggerKind::Click(press.button), press.modifiers))
                        .map(|b| (b, Phase::Once, 1.)),
                };
                found
                    .map(|(b, phase, amount)| Action {
                        modifiers: press.modifiers,
                        ..action(b, phase, DVec2::ZERO, amount)
                    })
                    .into_iter()
                    .collect()
            }
            ViewInput::KeyDown { key, modifiers } => {
                if self.held.contains(key) {
                    return Vec::new();
                }
                let found = find(TriggerKind::Key(key.clone()), *modifiers);
                self.held.push(key.clone());
                found
                    .map(|b| {
                        self.keys.push((key.clone(), b.0.clone(), b.1));
                        Action {
                            modifiers: *modifiers,
                            ..action(b, Phase::Begin, DVec2::ZERO, 0.)
                        }
                    })
                    .into_iter()
                    .collect()
            }
            ViewInput::KeyUp { key } => {
                self.held.retain(|k| k != key);
                let (ended, kept) = std::mem::take(&mut self.keys)
                    .into_iter()
                    .partition(|(k, _, _)| k == key);
                self.keys = kept;
                ended
                    .into_iter()
                    .map(|(_, id, params)| action((id, params), Phase::End, DVec2::ZERO, 0.))
                    .collect::<Vec<_>>()
            }
            ViewInput::Modifiers(now) => {
                let before = std::mem::replace(&mut self.modifiers, *now);
                let flags = |m: Modifiers| [m.ctrl, m.alt, m.shift, m.platform];
                let names = ["ctrl", "alt", "shift", "platform"];
                let mut out = Vec::new();
                for (i, (was, is)) in flags(before).into_iter().zip(flags(*now)).enumerate() {
                    let key = Cow::Borrowed(names[i]);
                    let mut others = flags(*now);
                    others[i] = false;
                    let [ctrl, alt, shift, platform] = others;
                    let input = match (was, is) {
                        (false, true) => ViewInput::KeyDown {
                            key,
                            modifiers: Modifiers::new(ctrl, alt, shift, platform),
                        },
                        (true, false) => ViewInput::KeyUp { key },
                        _ => continue,
                    };
                    out.extend(self.handle(&input, bindings, classifier, options));
                }
                out
            }
            ViewInput::Motion { axes, modifiers } => MotionAxis::ALL
                .iter()
                .zip(axes)
                .filter(|(_, value)| **value != 0.)
                .filter_map(|(axis, value)| {
                    find(TriggerKind::Motion(*axis), *modifiers).map(|b| Action {
                        modifiers: *modifiers,
                        ..action(b, Phase::Update, DVec2::ZERO, *value)
                    })
                })
                .collect(),
            ViewInput::Text(_) => Vec::new(),
        }
    }

    /// Abandons a press, a drag and held-key actions, as when focus is lost;
    /// returns `Cancel` for each action that had begun.
    pub fn cancel(&mut self) -> Vec<Action> {
        let drag = self.cancel_press();
        let keys = std::mem::take(&mut self.keys)
            .into_iter()
            .map(|(_, id, params)| cancelled(id, params, DVec2::ZERO));
        self.held.clear();
        self.modifiers = Modifiers::NONE;
        drag.into_iter().chain(keys).collect()
    }

    fn cancel_press(&mut self) -> Option<Action> {
        let press = self.press.take()?;
        let (id, params) = press.dragging?;
        Some(cancelled(id, params, press.last))
    }
}

fn cancelled(id: ActionId, params: ActionParams, position: DVec2) -> Action {
    Action {
        id,
        phase: Phase::Cancel,
        delta: DVec2::ZERO,
        amount: 0.,
        position,
        modifiers: Modifiers::NONE,
        device: None,
        params,
    }
}

fn shape(delta: DVec2, params: &ActionParams) -> DVec2 {
    let delta = match params.onto {
        Some(0) => DVec2::new(delta.x + delta.y, 0.),
        Some(_) => DVec2::new(0., delta.x + delta.y),
        None => delta,
    };
    let delta = match params.axis {
        Some(0) => DVec2::new(delta.x, 0.),
        Some(_) => DVec2::new(0., delta.y),
        None => delta,
    };
    let sign = if params.invert { -1. } else { 1. };
    delta * params.speed * sign
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{DefaultClassifier, Trigger};

    fn bindings() -> InputBindings {
        InputBindings::new()
            .with(Trigger::drag(Button::Middle), "view.pan")
            .with(Trigger::click(Button::Left), "view.select")
            .with(Trigger::double_click(Button::Left), "view.center")
            .with(Trigger::drag(Button::Left).holding("space"), "view.pan")
            .with(Trigger::wheel(), "view.zoom")
            .with(Trigger::touch_scroll(), "view.pan")
            .with(Trigger::touch_scroll().with(Modifiers::CTRL), "view.zoom")
            .with(Trigger::pinch(), "view.zoom")
            .with(Trigger::key("s"), "view.snap_off")
            .with(Trigger::key("alt"), "view.snap_off")
            .with_params(
                Trigger::motion(MotionAxis::TranslateY),
                "view.pan",
                ActionParams::default().invert(true),
            )
    }

    fn down(button: Button, x: f64, clicks: usize) -> ViewInput {
        ViewInput::Down {
            button,
            position: DVec2::new(x, 0.),
            modifiers: Modifiers::NONE,
            clicks,
        }
    }
    fn moved(x: f64) -> ViewInput {
        ViewInput::Move {
            position: DVec2::new(x, 0.),
            modifiers: Modifiers::NONE,
        }
    }
    fn up(button: Button, x: f64) -> ViewInput {
        ViewInput::Up {
            button,
            position: DVec2::new(x, 0.),
            modifiers: Modifiers::NONE,
        }
    }
    fn scroll(delta: ScrollDelta, modifiers: Modifiers) -> ViewInput {
        ViewInput::Scroll(ScrollSample {
            position: DVec2::ZERO,
            delta,
            touch_phase: None,
            modifiers,
        })
    }
    fn key(key: &'static str, down: bool) -> ViewInput {
        match down {
            true => ViewInput::KeyDown {
                key: key.into(),
                modifiers: Modifiers::NONE,
            },
            false => ViewInput::KeyUp { key: key.into() },
        }
    }

    #[test]
    fn input_sequences_become_actions() {
        let lines = ScrollDelta::Lines(DVec2::new(0., 2.));
        let pixels = ScrollDelta::Pixels(DVec2::new(0., 80.));
        let pinch = ViewInput::Pinch {
            position: DVec2::ZERO,
            delta: 0.2,
            modifiers: Modifiers::NONE,
        };
        let motion = ViewInput::Motion {
            axes: [0., 0.5, 0., 0., 0., 0.],
            modifiers: Modifiers::NONE,
        };
        type Seen = (String, Phase, f64, f64);
        type Case = (
            &'static str,
            Vec<ViewInput>,
            Vec<(&'static str, Phase, f64, f64)>,
        );
        let cases: Vec<Case> = vec![
            (
                "middle drag pans, with no click at the end",
                vec![
                    down(Button::Middle, 0., 1),
                    moved(1.),
                    moved(10.),
                    moved(15.),
                    up(Button::Middle, 15.),
                ],
                vec![
                    ("view.pan", Phase::Begin, 10., 0.),
                    ("view.pan", Phase::Update, 5., 0.),
                    ("view.pan", Phase::End, 0., 0.),
                ],
            ),
            (
                "a press under the threshold is a click",
                vec![down(Button::Left, 0., 1), moved(2.), up(Button::Left, 2.)],
                vec![("view.select", Phase::Once, 0., 1.)],
            ),
            (
                "a second click is a double click",
                vec![down(Button::Left, 0., 2), up(Button::Left, 0.)],
                vec![("view.center", Phase::Once, 0., 1.)],
            ),
            (
                "space held turns a left drag into a pan",
                vec![
                    key("space", true),
                    down(Button::Left, 0., 1),
                    moved(5.),
                    key("space", false),
                    up(Button::Left, 5.),
                ],
                vec![
                    ("view.pan", Phase::Begin, 5., 0.),
                    ("view.pan", Phase::End, 0., 0.),
                ],
            ),
            (
                "wheel lines are notches; touch pixels pan; ctrl touch zooms",
                vec![
                    scroll(lines, Modifiers::NONE),
                    scroll(pixels, Modifiers::NONE),
                    scroll(pixels, Modifiers::CTRL),
                ],
                vec![
                    ("view.zoom", Phase::Once, 0., 2.),
                    ("view.pan", Phase::Once, 0., 2.),
                    ("view.zoom", Phase::Once, 0., 2.),
                ],
            ),
            (
                "a 20% pinch is one 1.2 step",
                vec![pinch],
                vec![("view.zoom", Phase::Once, 0., 1.)],
            ),
            (
                "a held key begins and ends; repeats are ignored",
                vec![key("s", true), key("s", true), key("s", false)],
                vec![
                    ("view.snap_off", Phase::Begin, 0., 0.),
                    ("view.snap_off", Phase::End, 0., 0.),
                ],
            ),
            (
                "a modifier pressed alone is a held key",
                vec![
                    ViewInput::Modifiers(Modifiers::ALT),
                    ViewInput::Modifiers(Modifiers::ALT.and(Modifiers::SHIFT)),
                    ViewInput::Modifiers(Modifiers::NONE),
                ],
                vec![
                    ("view.snap_off", Phase::Begin, 0., 0.),
                    ("view.snap_off", Phase::End, 0., 0.),
                ],
            ),
            (
                "motion axes go through their params",
                vec![motion],
                vec![("view.pan", Phase::Update, 0., -0.5)],
            ),
            (
                "a press moved past the threshold with no drag bound is not a click",
                vec![
                    down(Button::Left, 0., 1),
                    moved(200.),
                    up(Button::Left, 200.),
                ],
                vec![],
            ),
            (
                "an unbound button does nothing",
                vec![
                    down(Button::Right, 0., 1),
                    moved(50.),
                    up(Button::Right, 50.),
                ],
                vec![],
            ),
        ];
        for (name, inputs, expected) in cases {
            let mut router = InputRouter::new();
            let seen: Vec<Seen> = inputs
                .iter()
                .flat_map(|i| {
                    router.handle(i, &bindings(), &DefaultClassifier, &InputOptions::default())
                })
                .map(|a| {
                    (
                        a.id.into_owned(),
                        a.phase,
                        a.delta.x,
                        (a.amount * 1e6).round() / 1e6,
                    )
                })
                .collect();
            let expected: Vec<Seen> = expected
                .into_iter()
                .map(|(id, p, d, a)| (id.to_owned(), p, d, a))
                .collect();
            assert_eq!(seen, expected, "{name}");
        }
    }

    #[test]
    fn cancel_ends_a_drag_and_held_keys() {
        let mut router = InputRouter::new();
        let options = InputOptions::default();
        for input in [key("s", true), down(Button::Middle, 0., 1), moved(20.)] {
            router.handle(&input, &bindings(), &DefaultClassifier, &options);
        }
        let cancelled: Vec<_> = router
            .cancel()
            .into_iter()
            .map(|a| (a.id, a.phase))
            .collect();
        assert_eq!(
            cancelled,
            [
                ("view.pan".into(), Phase::Cancel),
                ("view.snap_off".into(), Phase::Cancel)
            ]
        );
        assert!(!router.is_pressed() && router.held().is_empty());
    }
}
