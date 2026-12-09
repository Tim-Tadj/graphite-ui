//! Numeric inputs on Kit's spin button and slider, which own arrow-key
//! stepping, the number mask, clamping on blur and thumb dragging.
use super::field::frame;
use super::text::{self, TextExt};
use crate::icons::{Glyph, icon};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::{NumberInput, StepAction, step_value};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::slider::{Slider as KitSlider, SliderState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    ScrollDelta, SharedString, StatefulInteractiveElement, Styled, Window, px,
};
use std::rc::Rc;

/// The limits and step of a number field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NumberRange {
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: f64,
}

impl NumberRange {
    pub fn new(min: f64, max: f64, step: f64) -> Self {
        Self {
            min: Some(min),
            max: Some(max),
            step,
        }
    }
    /// Any number, stepped by `step`.
    pub fn unbounded(step: f64) -> Self {
        Self {
            min: None,
            max: None,
            step,
        }
    }

    /// The number `text` holds, or why it is not acceptable.
    pub fn parse(&self, text: &str) -> Result<f64, SharedString> {
        let value: f64 = text
            .trim()
            .parse()
            .ok()
            .filter(|value: &f64| value.is_finite())
            .ok_or_else(|| Text::NotANumber.get())?;
        match (self.min, self.max) {
            (Some(min), Some(max)) if value < min || value > max => {
                Err(Text::NumberBetween.fill(&[("min", &min), ("max", &max)]))
            }
            (Some(min), None) if value < min => Err(Text::NumberAtLeast.fill(&[("min", &min)])),
            (None, Some(max)) if value > max => Err(Text::NumberAtMost.fill(&[("max", &max)])),
            _ => Ok(value),
        }
    }

    /// What [`FormRow::error`](crate::FormRow::error) shows for `text`.
    pub fn error(&self, text: &str) -> Option<SharedString> {
        self.parse(text).err()
    }

    /// `text` moved one step and held inside the range, keeping its decimal
    /// places; `None` when it would not move.
    pub fn stepped(&self, text: &str, up: bool) -> Option<String> {
        let action = if up {
            StepAction::Increment
        } else {
            StepAction::Decrement
        };
        step_value(text, action, self.step, self.min, self.max)
    }
}

/// State for a [`NumberField`]: a Kit input masked to numbers that steps by
/// `range.step` and clamps to the range when focus leaves.
pub fn number_state(
    value: impl Into<SharedString>,
    range: NumberRange,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    cx.new(|cx| {
        let state = InputState::new(window, cx)
            .step(range.step)
            .default_value(value);
        let state = match range.min {
            Some(min) => state.min(min),
            None => state,
        };
        match range.max {
            Some(max) => state.max(max),
            None => state,
        }
    })
}

/// A number with step buttons. The arrow keys and, while it has focus, the
/// wheel step it too.
#[derive(IntoElement)]
pub struct NumberField {
    state: Entity<InputState>,
    range: NumberRange,
    name: SharedString,
    unit: Option<SharedString>,
    width: f32,
    small: bool,
    disabled: bool,
}

impl NumberField {
    /// `name` is what a screen reader announces.
    pub fn new(
        state: &Entity<InputState>,
        range: NumberRange,
        name: impl Into<SharedString>,
    ) -> Self {
        Self {
            state: state.clone(),
            range,
            name: name.into(),
            unit: None,
            width: theme::metrics().number_width,
            small: false,
            disabled: false,
        }
    }
    /// A quiet suffix such as `mm`.
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for NumberField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let disabled = self.disabled;
        let focused = !disabled && self.state.focus_handle(cx).is_focused(window);
        let height = if self.small {
            theme::metrics().control_sm
        } else {
            theme::metrics().control
        };
        let stepper = |glyph: Glyph, name: Text| {
            move |button: gpui_kit::base::Button| {
                button
                    .accessibility_label(name.get())
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(theme::metrics().stepper))
                    .text_color(p.muted)
                    .when(!disabled, |this| {
                        this.hover(|style| style.bg(p.hover).text_color(p.text))
                            .active(|style| style.bg(p.pressed))
                    })
                    .child(icon(glyph, theme::metrics().stepper_chevron))
            }
        };
        let (state, range) = (self.state.clone(), self.range);
        frame(focused, disabled, window, cx)
            .id(("number-field", self.state.entity_id()))
            .flex_none()
            .w(px(self.width))
            .h(px(height))
            .when(focused, |this| {
                this.on_scroll(move |event, window, cx| {
                    let up = match event.delta {
                        ScrollDelta::Lines(delta) => delta.y > 0.,
                        ScrollDelta::Pixels(delta) => delta.y > px(0.),
                    };
                    cx.stop_propagation();
                    state.update(cx, |state, cx| {
                        if let Some(value) = range.stepped(&state.value(), up) {
                            state.set_value(value, window, cx);
                        }
                    });
                })
            })
            .child(
                NumberInput::new(&self.state)
                    .disabled(disabled)
                    .accessibility_label(self.name.clone())
                    .size_full()
                    .controls_right()
                    .increment_button(stepper(Glyph::ChevronUp, Text::Increase))
                    .decrement_button(stepper(Glyph::ChevronDown, Text::Decrease))
                    .input(
                        Input::new(&self.state)
                            .aria_label(self.name.clone())
                            .appearance(false)
                            .disabled(disabled)
                            .h_full()
                            .px(px(theme::metrics().s8))
                            .when_some(self.unit, |input, unit| {
                                input.suffix(text::small(unit).faint())
                            }),
                    ),
            )
    }
}

/// State for a [`Slider`]; subscribe to Kit's `SliderEvent` on it for changes.
pub fn slider_state(
    min: f32,
    max: f32,
    step: f32,
    value: f32,
    cx: &mut App,
) -> Entity<SliderState> {
    cx.new(|_| {
        SliderState::new()
            .min(min)
            .max(max)
            .step(step)
            .default_value(value)
    })
}

/// A Kit slider that fills its container, with an optional value readout.
#[derive(IntoElement)]
pub struct Slider {
    state: Entity<SliderState>,
    name: SharedString,
    readout: Option<Rc<dyn Fn(f32) -> SharedString>>,
    disabled: bool,
}

impl Slider {
    /// `name` is what a screen reader announces.
    pub fn new(state: &Entity<SliderState>, name: impl Into<SharedString>) -> Self {
        Self {
            state: state.clone(),
            name: name.into(),
            readout: None,
            disabled: false,
        }
    }
    /// Shows the value after the track, formatted by `format`.
    pub fn readout<S: Into<SharedString>>(mut self, format: impl Fn(f32) -> S + 'static) -> Self {
        self.readout = Some(Rc::new(move |value| format(value).into()));
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for Slider {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let value = self.state.read(cx).value().end();
        text::row()
            .flex_1()
            .h(px(theme::metrics().control))
            .gap(px(theme::metrics().s12))
            .when(self.disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .child(
                KitSlider::new(&self.state)
                    .accessibility_label(self.name)
                    .disabled(self.disabled)
                    .flex_1(),
            )
            .children(self.readout.map(|format| {
                text::body(format(value))
                    .flex_none()
                    .w(px(theme::metrics().readout))
                    .text_right()
                    .tabular()
                    .muted()
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::NumberRange;

    #[test]
    fn number_text_is_parsed_and_held_to_its_range() {
        let scale = NumberRange::new(0.5, 100., 0.5);
        let at_least = NumberRange { max: None, ..scale };
        let at_most = NumberRange { min: None, ..scale };
        for (range, text, expected) in [
            (scale, "25", Ok(25.)),
            (scale, " 0.5 ", Ok(0.5)),
            (scale, "100", Ok(100.)),
            (scale, "", Err("Enter a number.")),
            (scale, "-", Err("Enter a number.")),
            (scale, "12mm", Err("Enter a number.")),
            (scale, "inf", Err("Enter a number.")),
            (scale, "0.25", Err("Enter a number from 0.5 to 100.")),
            (scale, "100.5", Err("Enter a number from 0.5 to 100.")),
            (at_least, "0", Err("Enter 0.5 or more.")),
            (at_least, "5000", Ok(5000.)),
            (at_most, "101", Err("Enter 100 or less.")),
            (at_most, "-3", Ok(-3.)),
            (NumberRange::unbounded(1.), "-1e3", Ok(-1000.)),
        ] {
            let parsed = range.parse(text).map_err(|error| error.to_string());
            assert_eq!(parsed, expected.map_err(str::to_owned), "{text:?}");
            assert_eq!(range.error(text).is_some(), expected.is_err(), "{text:?}");
        }
    }

    #[test]
    fn stepping_moves_inside_the_range_and_keeps_decimals() {
        let range = NumberRange::new(0., 2., 0.25);
        for (text, up, expected) in [
            ("1", true, Some("1.25")),
            ("1.50", false, Some("1.25")),
            ("1.9", true, Some("2.00")),
            ("2", true, None),
            ("0", false, None),
            ("", true, Some("0.25")),
            ("7", false, Some("2.00")),
            ("7", true, None),
        ] {
            assert_eq!(range.stepped(text, up).as_deref(), expected, "{text:?}");
        }
    }
}
