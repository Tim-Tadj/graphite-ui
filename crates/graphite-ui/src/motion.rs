//! Motion tokens, the reduced-motion setting and the enter and exit helpers.
//!
//! Durations and curves live in [`Motion`] on the theme and are projected onto
//! the Kit's motion tokens, so Kit dialogs, popovers and collapsibles move the
//! way graphite parts do. Reduced motion is the GPUI flag the Kit and the base
//! crate already honour; [`ReduceMotion`] chooses who sets it.
use crate::theme;
use gpui_kit::base::apply_system_reduce_motion;
use gpui_kit::base::motion::Easing;
use gpui_kit::component::theme::MotionTokens;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, ElementId, Global, IntoElement, Styled, px,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// How far, in pixels, a section's body settles on opening.
pub(crate) const SECTION_RISE: f32 = -4.;

/// A cubic Bézier easing as CSS writes it: `x1, y1, x2, y2`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curve(pub f32, pub f32, pub f32, pub f32);

impl Curve {
    const LINEAR: Self = Self(0., 0., 1., 1.);

    fn from_kit(easing: &Easing) -> Self {
        match *easing {
            Easing::CubicBezier { x1, y1, x2, y2 } => Self(x1, y1, x2, y2),
            _ => Self::LINEAR,
        }
    }

    /// `None` when a control point is outside what CSS allows.
    fn to_kit(self) -> Option<Easing> {
        Easing::cubic_bezier(self.0, self.1, self.2, self.3).ok()
    }

    pub fn sample(self, progress: f32) -> f32 {
        self.to_kit().unwrap_or(Easing::Linear).sample(progress)
    }
}

/// Who decides whether the interface moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReduceMotion {
    /// The operating system's setting, followed live where the platform allows.
    #[default]
    System,
    Always,
    Never,
}

/// Durations and curves for every transition a component makes. Theme files
/// give durations in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Motion {
    /// Hover and press feedback.
    #[serde(with = "millis")]
    pub fast: Duration,
    /// Popovers, dialogs, sheets and sections.
    #[serde(with = "millis")]
    pub normal: Duration,
    #[serde(with = "millis")]
    pub slow: Duration,
    /// Things arriving: decelerates into place.
    pub enter: Curve,
    /// Things leaving: accelerates away.
    pub exit: Curve,
    /// Things already on screen that move.
    pub shift: Curve,
    pub reduce: ReduceMotion,
}

mod millis {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(duration: &Duration, s: S) -> Result<S::Ok, S::Error> {
        (duration.as_millis() as u64).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        u64::deserialize(d).map(Duration::from_millis)
    }
}

/// One transition: how long it runs and how it eases.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    pub duration: Duration,
    pub curve: Curve,
}

impl Step {
    pub fn is_instant(&self) -> bool {
        self.duration.is_zero()
    }

    /// `distance` while the step runs, nothing once it is instant, so a
    /// reduced step fades instead of sliding.
    pub fn travel(&self, distance: f32) -> f32 {
        if self.is_instant() { 0. } else { distance }
    }
}

impl Motion {
    /// The Kit's own defaults: graphite keeps its feel by not restating them.
    pub fn from_kit(tokens: &MotionTokens) -> Self {
        Self {
            fast: tokens.duration_fast,
            normal: tokens.duration_normal,
            slow: tokens.duration_slow,
            enter: Curve::from_kit(&tokens.easing_enter),
            exit: Curve::from_kit(&tokens.easing_exit),
            shift: Curve::from_kit(&tokens.easing_move),
            reduce: ReduceMotion::System,
        }
    }

    /// Writes these tokens over the Kit's; a curve CSS would refuse is skipped.
    pub(crate) fn project(&self, tokens: &mut MotionTokens) {
        tokens.duration_fast = self.fast;
        tokens.duration_normal = self.normal;
        tokens.duration_slow = self.slow;
        for (curve, slot) in [
            (self.enter, &mut tokens.easing_enter),
            (self.exit, &mut tokens.easing_exit),
            (self.shift, &mut tokens.easing_move),
        ] {
            if let Some(easing) = curve.to_kit() {
                *slot = easing;
            }
        }
    }

    fn step(&self, duration: Duration, curve: Curve, reduced: bool) -> Step {
        Step {
            duration: if reduced { Duration::ZERO } else { duration },
            curve,
        }
    }

    /// How something arrives; instant when `reduced`.
    pub fn enter(&self, reduced: bool) -> Step {
        self.step(self.normal, self.enter, reduced)
    }

    /// How something leaves; instant when `reduced`.
    pub fn exit(&self, reduced: bool) -> Step {
        self.step(self.fast, self.exit, reduced)
    }
}

impl Default for Motion {
    fn default() -> Self {
        Self::from_kit(&MotionTokens::default())
    }
}

/// Whether the interface should hold still, whoever decided it.
pub fn reduced(cx: &App) -> bool {
    cx.reduce_motion()
}

/// The active enter step for this frame.
pub fn enter_step(cx: &App) -> Step {
    theme::motion().enter(reduced(cx))
}

/// The active exit step for this frame.
pub fn exit_step(cx: &App) -> Step {
    theme::motion().exit(reduced(cx))
}

/// A cue changing in place, such as a tab's tint or glyph; instant under
/// reduced motion.
pub fn cross_fade(cx: &App) -> Step {
    let motion = theme::motion();
    motion.step(motion.fast, motion.shift, reduced(cx))
}

pub(crate) fn animation(step: Step) -> Animation {
    Animation::new(step.duration).with_easing(move |t| step.curve.sample(t))
}

/// Fades `element` in while it rises `from` pixels (negative: falls); `id`
/// must change each time the element appears again. Instant under reduced
/// motion.
pub fn present<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    from: f32,
    cx: &App,
) -> AnyElement {
    let step = enter_step(cx);
    if step.is_instant() {
        return element.into_any_element();
    }
    let from = step.travel(from);
    element
        .with_animation(id, animation(step), move |this, t| {
            this.opacity(t).mt(px(from * (1. - t)))
        })
        .into_any_element()
}

/// Fades `element` out while it moves `to` pixels; the caller keeps it
/// mounted for [`exit_step`]'s duration.
pub fn dismiss<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    to: f32,
    cx: &App,
) -> AnyElement {
    let step = exit_step(cx);
    if step.is_instant() {
        return element.into_any_element();
    }
    let to = step.travel(to);
    element
        .with_animation(id, animation(step), move |this, t| {
            this.opacity(1. - t).mt(px(to * t))
        })
        .into_any_element()
}

/// The reduced-motion flag the application had before a graphite override.
struct Overridden {
    system: bool,
}

impl Global for Overridden {}

/// Makes the GPUI flag follow `mode`. Going back to the system restores what
/// the base crate last wrote, which it needs to take the flag over again.
pub(crate) fn apply(mode: ReduceMotion, cx: &mut App) {
    match mode {
        ReduceMotion::System => {
            if let Some(Overridden { system }) = cx.try_global::<Overridden>() {
                let system = *system;
                cx.remove_global::<Overridden>();
                cx.set_reduce_motion(system);
            }
            apply_system_reduce_motion(cx);
        }
        ReduceMotion::Always | ReduceMotion::Never => {
            if cx.try_global::<Overridden>().is_none() {
                let system = cx.reduce_motion();
                cx.set_global(Overridden { system });
            }
            cx.set_reduce_motion(mode == ReduceMotion::Always);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;

    #[test]
    fn reduced_motion_is_instant_and_fade_only() {
        let slow = Motion {
            fast: Duration::from_millis(500),
            normal: Duration::from_millis(900),
            ..Motion::default()
        };
        for (name, motion) in [("default", Motion::default()), ("slow", slow)] {
            for (reduced, instant) in [(true, true), (false, false)] {
                for step in [motion.enter(reduced), motion.exit(reduced)] {
                    assert_eq!(step.is_instant(), instant, "{name} reduced={reduced}");
                    assert_eq!(step.travel(12.) == 0., instant, "{name} reduced={reduced}");
                }
            }
        }
    }

    #[test]
    fn tokens_round_trip_through_the_kit() {
        let motion = Motion {
            normal: Duration::from_millis(300),
            enter: Curve(0.1, 0.2, 0.3, 0.4),
            ..Motion::default()
        };
        let mut kit = MotionTokens::default();
        motion.project(&mut kit);
        assert_eq!(Motion::from_kit(&kit), motion);
        assert_eq!(
            Motion::default(),
            Motion::from_kit(&MotionTokens::default())
        );
    }

    #[gpui_kit::test]
    fn the_setting_drives_the_flag_and_gives_it_back(cx: &mut TestAppContext) {
        cx.update(|cx| {
            for (mode, expect) in [
                (ReduceMotion::Always, true),
                (ReduceMotion::Never, false),
                (ReduceMotion::Always, true),
                (ReduceMotion::System, false),
            ] {
                apply(mode, cx);
                assert_eq!(cx.reduce_motion(), expect, "{mode:?}");
            }
        });
    }
}
