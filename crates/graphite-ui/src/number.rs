use super::button::{IconButton, Variant};
use super::field::frame;
use super::menu::{Build, dropdown};
use super::text::{self, TextExt};
use crate::Menu;
use crate::icons::{Glyph, icon};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::{NumberInput, StepAction};
use gpui_kit::component::input::{Input, InputEvent, InputState, MaskPattern};
use gpui_kit::component::slider::{Slider as KitSlider, SliderState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityInputHandler, Focusable, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, ScrollDelta, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use std::rc::Rc;

type Parse = Rc<dyn Fn(&str) -> Option<f64>>;
type Write = Rc<dyn Fn(f64, usize) -> SharedString>;
type Typable = Rc<dyn Fn(&str) -> bool>;

#[derive(Clone)]
pub struct NumberText {
    parse: Parse,
    write: Write,
    typable: Typable,
}

impl NumberText {
    pub fn new(
        parse: impl Fn(&str) -> Option<f64> + 'static,
        write: impl Fn(f64, usize) -> SharedString + 'static,
        typable: impl Fn(&str) -> bool + 'static,
    ) -> Self {
        Self {
            parse: Rc::new(parse),
            write: Rc::new(write),
            typable: Rc::new(typable),
        }
    }

    pub fn point() -> Self {
        Self::new(
            point_parse,
            |value, digits| format!("{value:.digits$}").into(),
            |text| {
                text.chars().all(|c| {
                    c.is_ascii_digit()
                        || c.is_whitespace()
                        || matches!(c, '-' | '+' | '.' | ',' | '\'')
                })
            },
        )
    }

    pub fn parse(&self, text: &str) -> Option<f64> {
        (self.parse)(text)
    }

    pub fn write(&self, value: f64, digits: usize) -> SharedString {
        (self.write)(value, digits)
    }

    pub fn typable(&self, text: &str) -> bool {
        (self.typable)(text)
    }
}

fn point_parse(text: &str) -> Option<f64> {
    let text = text.trim();
    let (int, fraction) = text
        .split_once('.')
        .map_or((text, None), |(int, fraction)| (int, Some(fraction)));
    let int = ungroup(int, ',')?;
    let plain = match fraction {
        Some(fraction) => format!("{int}.{fraction}"),
        None => int.to_owned(),
    };
    plain.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn fraction_digits(value: &str) -> usize {
    value.split('.').nth(1).map_or(0, |fraction| fraction.len())
}

fn places_in(text: &str) -> usize {
    let Some(at) = text.rfind(['.', ',']) else {
        return 0;
    };
    text[at + 1..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .count()
}

fn ungroup(int: &str, group: char) -> Option<String> {
    if !int.contains(group) {
        return Some(int.to_owned());
    }
    let (sign, digits) = match int.strip_prefix(['-', '+']) {
        Some(digits) => (&int[..1], digits),
        None => ("", int),
    };
    let mut groups = digits.split(group);
    let first = groups.next().unwrap_or("");
    let digits_only = |g: &str| g.chars().all(|c| c.is_ascii_digit());
    let whole = (1..=3).contains(&first.len())
        && digits_only(first)
        && groups.clone().all(|g| g.len() == 3 && digits_only(g));
    whole.then(|| sign.to_owned() + first + &groups.collect::<String>())
}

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

    pub fn unbounded(step: f64) -> Self {
        Self {
            min: None,
            max: None,
            step,
        }
    }

    pub fn parse_in(&self, reader: &NumberText, text: &str) -> Result<f64, SharedString> {
        let value = reader.parse(text).ok_or_else(|| Text::NotANumber.get())?;
        let show = |limit: f64| reader.write(limit, fraction_digits(&limit.to_string()));
        match (self.min, self.max) {
            (Some(min), Some(max)) if value < min || value > max => {
                Err(Text::NumberBetween.fill(&[("min", &show(min)), ("max", &show(max))]))
            }
            (Some(min), None) if value < min => {
                Err(Text::NumberAtLeast.fill(&[("min", &show(min))]))
            }
            (None, Some(max)) if value > max => {
                Err(Text::NumberAtMost.fill(&[("max", &show(max))]))
            }
            _ => Ok(value),
        }
    }

    pub fn error_in(&self, reader: &NumberText, text: &str) -> Option<SharedString> {
        self.parse_in(reader, text).err()
    }

    pub fn stepped_in(&self, reader: &NumberText, text: &str, up: bool) -> Option<String> {
        let current = reader.parse(text);
        let mut value = current.unwrap_or(0.) + if up { self.step } else { -self.step };
        let mut digits = places_in(text).max(fraction_digits(&self.step.to_string()));
        if let Some(min) = self.min
            && value < min
        {
            value = min;
            digits = digits.max(fraction_digits(&min.to_string()));
        }
        if let Some(max) = self.max
            && value > max
        {
            value = max;
            digits = digits.max(fraction_digits(&max.to_string()));
        }
        if let Some(current) = current {
            let moved = if up { value > current } else { value < current };
            if !moved {
                return None;
            }
        }
        Some(reader.write(value, digits).to_string())
    }

    fn clamped(&self, reader: &NumberText, text: &str) -> Option<String> {
        let value = reader.parse(text)?;
        let held = value.clamp(self.min.unwrap_or(f64::MIN), self.max.unwrap_or(f64::MAX));
        (held != value).then(|| {
            reader
                .write(held, fraction_digits(&held.to_string()))
                .to_string()
        })
    }
}

pub fn number_state(
    value: impl Into<SharedString>,
    range: NumberRange,
    reader: NumberText,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    cx.new(|cx| {
        let this = cx.entity();
        let held_reader = reader.clone();
        cx.subscribe_in(
            &this,
            window,
            move |state: &mut InputState, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Blur)
                    && let Some(held) = range.clamped(&held_reader, &state.value())
                {
                    replace_number(state, &held, window, cx);
                }
            },
        )
        .detach();
        let value = value.into();
        let shown = point_parse(&value)
            .map(|number| reader.write(number, fraction_digits(&value)))
            .unwrap_or(value);
        InputState::new(window, cx)
            .mask_pattern(MaskPattern::None)
            .validate(move |text, _| reader.typable(text))
            .default_value(shown)
    })
}

fn replace_number(
    state: &mut InputState,
    text: &str,
    window: &mut Window,
    cx: &mut Context<InputState>,
) {
    let all = 0..state.value().encode_utf16().count();
    state.replace_text_in_range(Some(all), text, window, cx);
}

fn step(
    state: &Entity<InputState>,
    range: NumberRange,
    reader: &NumberText,
    up: bool,
    window: &mut Window,
    cx: &mut App,
) {
    state.update(cx, |state, cx| {
        if let Some(value) = range.stepped_in(reader, &state.value(), up) {
            replace_number(state, &value, window, cx);
        }
    });
}

fn chevron_size(small: bool) -> f32 {
    let m = theme::metrics();
    let control = if small { m.control_sm } else { m.control };
    control / 2. - 2. * m.s2
}

fn slider_inset() -> f32 {
    theme::metrics().s12
}

/// A number with step buttons. The arrow keys and, while it has focus, the
/// wheel step it too.
#[derive(IntoElement)]
pub struct NumberField {
    state: Entity<InputState>,
    range: NumberRange,
    reader: NumberText,
    name: SharedString,
    unit: Option<SharedString>,
    width: f32,
    small: bool,
    fill: bool,
    disabled: bool,
    presets: Option<Build>,
}

impl NumberField {
    /// `name` is what a screen reader announces.
    pub fn new(
        state: &Entity<InputState>,
        range: NumberRange,
        name: impl Into<SharedString>,
        reader: NumberText,
    ) -> Self {
        Self {
            state: state.clone(),
            range,
            reader,
            name: name.into(),
            unit: None,
            width: theme::metrics().number_width,
            small: false,
            fill: false,
            disabled: false,
            presets: None,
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
    /// Fills the width of its container instead of the set width.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }
    /// A presets caret inside the frame, after the steppers, opening `build`.
    pub fn presets(mut self, build: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.presets = Some(Rc::new(build));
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
        let chevron = chevron_size(self.small);
        let stepper = move |glyph: Glyph, name: Text| {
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
                    .child(icon(glyph, chevron))
            }
        };
        let (state, range, reader) = (self.state.clone(), self.range, self.reader.clone());
        let presets = self.presets.clone().map(|build| {
            let caret = IconButton::new(
                ("number-presets", self.state.entity_id()),
                Glyph::ChevronDown,
                Text::MoreOptions.fill(&[("label", &self.name)]),
            )
            .variant(Variant::Ghost)
            .disabled(disabled)
            .when(self.small, IconButton::small);
            dropdown(
                ("number-presets", self.state.entity_id()).into(),
                caret,
                true,
                Some(build),
            )
            .into_any_element()
        });
        frame(focused, disabled, window, cx)
            .id(("number-field", self.state.entity_id()))
            .when(self.fill, |this| this.flex_1().min_w_0())
            .when(!self.fill, |this| this.flex_none().w(px(self.width)))
            .when(presets.is_some(), |this| this.flex().items_center())
            .h(px(height))
            .when(focused, |this| {
                let reader = reader.clone();
                this.on_scroll(move |event, window, cx| {
                    let up = match event.delta {
                        ScrollDelta::Lines(delta) => delta.y > 0.,
                        ScrollDelta::Pixels(delta) => delta.y > px(0.),
                    };
                    cx.stop_propagation();
                    step(&state, range, &reader, up, window, cx);
                })
            })
            .child(
                NumberInput::new(&self.state)
                    .on_step({
                        let state = self.state.clone();
                        move |action, window, cx| {
                            window.focus(&state.focus_handle(cx), cx);
                            step(
                                &state,
                                range,
                                &reader,
                                action == StepAction::Increment,
                                window,
                                cx,
                            );
                        }
                    })
                    .disabled(disabled)
                    .accessibility_label(self.name.clone())
                    .size_full()
                    .when(presets.is_some(), |this| this.flex_1().min_w_0())
                    .controls_right()
                    .increment_button(stepper(Glyph::ChevronUp, Text::Increase))
                    .decrement_button(stepper(Glyph::ChevronDown, Text::Decrease))
                    .input(
                        Input::new(&self.state)
                            .aria_label(self.name.clone())
                            .appearance(false)
                            .disabled(disabled)
                            .h_full()
                            .text_right()
                            .gap(px(0.))
                            .px(px(theme::metrics().s8))
                            .when_some(self.unit, |input, unit| {
                                input.suffix(
                                    div()
                                        .ml(px(theme::metrics().s4))
                                        .child(text::small(unit).faint()),
                                )
                            }),
                    ),
            )
            .children(presets)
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
            .gap(px(0.))
            .when(self.disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .child(
                div().flex_1().min_w_0().px(px(slider_inset())).child(
                    KitSlider::new(&self.state)
                        .accessibility_label(self.name)
                        .disabled(self.disabled)
                        .flex_1(),
                ),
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
    use super::{NumberRange, NumberText, Slider, chevron_size, slider_inset, slider_state};

    fn comma() -> NumberText {
        NumberText::new(
            |text| {
                let text = text.trim().replace(',', ".");
                match text.split_once('/') {
                    Some((n, d)) => {
                        let n = n.parse::<f64>().ok()?;
                        let d = d.parse::<f64>().ok()?;
                        (d > 0.).then_some(n / d).filter(|v| v.is_finite())
                    }
                    None => text.parse::<f64>().ok().filter(|v| v.is_finite()),
                }
            },
            |value, digits| format!("{value:.digits$}").replace('.', ",").into(),
            |text| {
                text.chars().all(|c| {
                    c.is_ascii_digit()
                        || c.is_whitespace()
                        || matches!(c, '-' | '+' | '.' | ',' | '/')
                })
            },
        )
    }
    use crate::theme;
    use gpui_kit::{ParentElement, Role, Styled, TestAppContext, div, px};

    #[test]
    fn stepper_chevrons_keep_s2_from_the_frame_at_both_heights() {
        let m = theme::metrics();
        for (small, control, expected) in [(true, m.control_sm, 8.), (false, m.control, 10.)] {
            let chevron = chevron_size(small);
            assert_eq!(chevron, expected, "small={small}");
            assert_eq!((control / 2. - chevron) / 2., m.s2, "small={small}");
        }
    }

    #[gpui_kit::test]
    fn slider_track_sits_inset_from_the_row_edges(cx: &mut TestAppContext) {
        let mut win = crate::testing::open_element(cx, |_, cx| {
            let state = slider_state(0., 100., 1., 50., cx);
            div().w(px(200.)).child(Slider::new(&state, "Scale"))
        });
        win.draw();
        let slider = win
            .find(crate::testing::By::role(Role::Slider, "Scale"))
            .expect("the slider is exposed");
        let inset = slider_inset();
        let left = f32::from(slider.bounds().origin.x);
        let width = f32::from(slider.bounds().size.width);
        assert!(
            (left - inset).abs() < 0.5 && (width + 2. * inset - 200.).abs() < 0.5,
            "left={left} width={width} inset={inset}"
        );
    }

    #[test]
    fn number_text_is_parsed_and_held_to_its_range() {
        let point = NumberText::point();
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
            (NumberRange::unbounded(1.), "1,234.5", Ok(1234.5)),
            (NumberRange::unbounded(1.), "1,5", Err("Enter a number.")),
        ] {
            let parsed = range
                .parse_in(&point, text)
                .map_err(|error| error.to_string());
            assert_eq!(parsed, expected.map_err(str::to_owned), "{text:?}");
            assert_eq!(
                range.error_in(&point, text).is_some(),
                expected.is_err(),
                "{text:?}"
            );
        }
        let comma = comma();
        for (text, expected) in [
            ("1,500", Ok(1.5)),
            ("1.500", Ok(1.5)),
            ("1/2", Ok(0.5)),
            ("", Err("Enter a number.")),
            ("0,25", Err("Enter a number from 0,5 to 100.")),
            ("100,5", Err("Enter a number from 0,5 to 100.")),
        ] {
            let parsed = scale
                .parse_in(&comma, text)
                .map_err(|error| error.to_string());
            assert_eq!(parsed, expected.map_err(str::to_owned), "{text:?}");
            assert_eq!(
                scale.error_in(&comma, text).is_some(),
                expected.is_err(),
                "{text:?}"
            );
        }
        let held_range = NumberRange::new(0., 2., 0.25);
        for (text, held) in [
            ("7,5", Some("2")),
            ("-1", Some("0")),
            ("1,5", None),
            ("1,500", None),
            ("x", None),
        ] {
            assert_eq!(
                held_range.clamped(&comma, text).as_deref(),
                held,
                "{text:?}"
            );
        }
    }

    #[test]
    fn stepping_moves_inside_the_range_and_keeps_decimals() {
        let range = NumberRange::new(0., 2., 0.25);
        let point = NumberText::point();
        let comma = comma();
        for (reader, text, up, expected) in [
            (&point, "1", true, Some("1.25")),
            (&point, "1.50", false, Some("1.25")),
            (&point, "1.9", true, Some("2.00")),
            (&point, "2", true, None),
            (&point, "0", false, None),
            (&point, "", true, Some("0.25")),
            (&point, "7", false, Some("2.00")),
            (&point, "7", true, None),
            (&comma, "1,50", true, Some("1,75")),
            (&comma, "1.5", false, Some("1,25")),
            (&comma, "1,9", true, Some("2,00")),
            (&comma, "1,500", true, Some("1,750")),
            (&comma, "1,500", false, Some("1,250")),
            (&comma, "1.500", true, Some("1,750")),
            (&comma, "1.500", false, Some("1,250")),
            (&comma, "1/2", true, Some("0,75")),
            (&comma, "1/2", false, Some("0,25")),
            (&comma, "", true, Some("0,25")),
            (&comma, "2,00", true, None),
            (&comma, "0,00", false, None),
            (&comma, "7,5", false, Some("2,00")),
            (&comma, "7,5", true, None),
        ] {
            let stepped = range.stepped_in(reader, text, up);
            assert_eq!(stepped.as_deref(), expected, "{text:?} up={up}");
        }
    }
}
