//! Numeric inputs on Kit's spin button and slider. Kit owns the keys, buttons
//! and thumb dragging; the text is read and written in the locale's format
//! here, since Kit's number mask only knows a decimal point.
use super::button::{IconButton, Variant};
use super::field::frame;
use super::menu::{Build, dropdown};
use super::text::{self, TextExt};
use crate::Menu;
use crate::icons::{Glyph, icon};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::{NumberInput, StepAction, step_value};
use gpui_kit::component::input::{Input, InputEvent, InputState, MaskPattern};
use gpui_kit::component::slider::{Slider as KitSlider, SliderState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, EntityInputHandler, Focusable, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, ScrollDelta, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};
use std::rc::Rc;

/// How numbers are written: the decimal and digit-group separators of Kit's
/// locale. Override them per locale with [`crate::strings::set`] on
/// `Text::DecimalSeparator` and `Text::GroupSeparator`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NumberFormat {
    pub decimal: char,
    pub group: char,
}

const NBSP: char = '\u{a0}';
/// Languages writing `1.234,5`.
const DOT_GROUPS: &[&str] = &[
    "az", "bs", "ca", "da", "de", "el", "es", "eu", "gl", "hr", "id", "is", "it", "mk", "nl", "pt",
    "ro", "sl", "sr", "tr", "vi",
];
/// Languages writing `1 234,5`.
const SPACE_GROUPS: &[&str] = &[
    "af", "be", "bg", "cs", "et", "fi", "fr", "hu", "hy", "ka", "kk", "ky", "lt", "lv", "nb", "nn",
    "no", "pl", "ru", "sk", "sq", "sv", "uk", "uz",
];

impl NumberFormat {
    pub const POINT: Self = Self {
        decimal: '.',
        group: ',',
    };

    /// The format of Kit's current locale.
    pub fn current() -> Self {
        Self::for_locale(&gpui_kit::component::locale())
    }

    /// The format of `locale`, such as `de-CH`: an override, else the common
    /// convention of its language, else `1,234.5`.
    pub fn for_locale(locale: &str) -> Self {
        let mut parts = locale.split(['-', '_']);
        let language = parts.next().unwrap_or("").to_ascii_lowercase();
        let swiss = parts
            .next()
            .is_some_and(|r| matches!(r, "CH" | "ch" | "LI" | "li"));
        let builtin = match language.as_str() {
            "de" | "it" | "rm" if swiss => Self {
                decimal: '.',
                group: '’',
            },
            "es" if locale.ends_with("MX") || locale.ends_with("US") => Self::POINT,
            language if DOT_GROUPS.contains(&language) => Self {
                decimal: ',',
                group: '.',
            },
            language if SPACE_GROUPS.contains(&language) => Self {
                decimal: ',',
                group: NBSP,
            },
            _ => Self::POINT,
        };
        let pick = |text: Text, default: char| {
            text.overridden(locale)
                .and_then(|value| value.chars().next())
                .unwrap_or(default)
        };
        Self {
            decimal: pick(Text::DecimalSeparator, builtin.decimal),
            group: pick(Text::GroupSeparator, builtin.group),
        }
    }

    /// The number `text` holds. Groups must be whole threes, so `1,5` is not
    /// fifteen; a plain `1.5` also reads where the decimal separator is a
    /// comma, so typed code values and pasted numbers still work.
    pub fn parse(&self, text: &str) -> Option<f64> {
        self.plain(text)?
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
    }

    /// `text` as Rust writes the number, keeping its decimal places.
    fn plain(&self, text: &str) -> Option<String> {
        let text: String = text
            .trim()
            .chars()
            .map(|c| match c {
                c if c.is_whitespace() && self.group.is_whitespace() => self.group,
                '\'' if self.group == '’' => '’',
                c => c,
            })
            .collect();
        let (int, fraction) = text
            .split_once(self.decimal)
            .map_or((text.as_str(), None), |(int, fraction)| {
                (int, Some(fraction))
            });
        let plain = ungroup(int, self.group).map(|int| match fraction {
            Some(fraction) => format!("{int}.{fraction}"),
            None => int,
        });
        let valid = |plain: &String| plain.is_empty() || plain.parse::<f64>().is_ok();
        plain.filter(valid).or_else(|| {
            Some(text.clone())
                .filter(|_| self.decimal != '.')
                .filter(valid)
        })
    }

    /// `value` with `digits` decimal places and no groups, as a field holds it.
    pub fn format(&self, value: f64, digits: usize) -> String {
        self.localise(&format!("{value:.digits$}"))
    }

    /// [`Self::format`] with the whole part grouped in threes, for read-outs.
    pub fn format_grouped(&self, value: f64, digits: usize) -> String {
        let text = self.format(value, digits);
        let (sign, text) = text.strip_prefix('-').map_or(("", &*text), |t| ("-", t));
        let (int, fraction) = text.split_once(self.decimal).unwrap_or((text, ""));
        let mut grouped = String::from(sign);
        for (at, digit) in int.chars().enumerate() {
            if at > 0 && (int.len() - at) % 3 == 0 {
                grouped.push(self.group);
            }
            grouped.push(digit);
        }
        if !fraction.is_empty() || text.contains(self.decimal) {
            grouped.push(self.decimal);
        }
        grouped + fraction
    }

    /// A number Rust wrote, such as `0.35`, in this format; other text as is.
    pub fn localise(&self, text: &str) -> String {
        match text.trim().parse::<f64>() {
            Ok(_) => text.replace('.', &self.decimal.to_string()),
            Err(_) => text.to_owned(),
        }
    }

    /// Whether `text` could become a number as it is typed.
    fn typable(&self, text: &str) -> bool {
        text.chars().all(|c| {
            c.is_ascii_digit()
                || c.is_whitespace()
                || matches!(c, '-' | '+' | '.' | ',' | '\'')
                || c == self.decimal
                || c == self.group
        })
    }
}

/// `int` without its group separators, when every group after the first is
/// three digits.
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

    /// The number `text` holds in the current locale, or why it is not
    /// acceptable.
    pub fn parse(&self, text: &str) -> Result<f64, SharedString> {
        self.parse_in(NumberFormat::current(), text)
    }

    fn parse_in(&self, format: NumberFormat, text: &str) -> Result<f64, SharedString> {
        let value = format.parse(text).ok_or_else(|| Text::NotANumber.get())?;
        let show = |limit: f64| format.localise(&limit.to_string());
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

    /// What [`FormRow::error`](crate::FormRow::error) shows for `text`.
    pub fn error(&self, text: &str) -> Option<SharedString> {
        self.parse(text).err()
    }

    /// `text` moved one step and held inside the range, keeping its decimal
    /// places; `None` when it would not move.
    pub fn stepped(&self, text: &str, up: bool) -> Option<String> {
        self.stepped_in(NumberFormat::current(), text, up)
    }

    fn stepped_in(&self, format: NumberFormat, text: &str, up: bool) -> Option<String> {
        let action = if up {
            StepAction::Increment
        } else {
            StepAction::Decrement
        };
        let plain = format.plain(text).unwrap_or_else(|| text.to_owned());
        step_value(&plain, action, self.step, self.min, self.max).map(|s| format.localise(&s))
    }

    /// `text` held inside the range, or `None` when it is inside or not a
    /// number.
    fn clamped(&self, format: NumberFormat, text: &str) -> Option<String> {
        let value = format.parse(text)?;
        let held = value.clamp(self.min.unwrap_or(f64::MIN), self.max.unwrap_or(f64::MAX));
        (held != value).then(|| format.localise(&held.to_string()))
    }
}

/// State for a [`NumberField`]: a Kit input that takes only number text in
/// the locale's [`NumberFormat`] and clamps to the range when focus leaves.
/// A `value` written as Rust writes numbers, such as `0.35`, is localised.
pub fn number_state(
    value: impl Into<SharedString>,
    range: NumberRange,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let format = NumberFormat::current();
    cx.new(|cx| {
        let this = cx.entity();
        cx.subscribe_in(
            &this,
            window,
            move |state: &mut InputState, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Blur)
                    && let Some(held) = range.clamped(NumberFormat::current(), &state.value())
                {
                    replace_number(state, &held, window, cx);
                }
            },
        )
        .detach();
        InputState::new(window, cx)
            .mask_pattern(MaskPattern::None)
            .validate(move |text, _| format.typable(text))
            .default_value(format.localise(&value.into()))
    })
}

/// Replaces the whole text as an edit, so it can be undone and subscribers
/// see the change.
fn replace_number(
    state: &mut InputState,
    text: &str,
    window: &mut Window,
    cx: &mut Context<InputState>,
) {
    let all = 0..state.value().encode_utf16().count();
    state.replace_text_in_range(Some(all), text, window, cx);
}

/// Steps `state` by one `range.step`.
fn step(
    state: &Entity<InputState>,
    range: NumberRange,
    up: bool,
    window: &mut Window,
    cx: &mut App,
) {
    state.update(cx, |state, cx| {
        if let Some(value) = range.stepped(&state.value(), up) {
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
    ) -> Self {
        Self {
            state: state.clone(),
            range,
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
        let (state, range) = (self.state.clone(), self.range);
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
                this.on_scroll(move |event, window, cx| {
                    let up = match event.delta {
                        ScrollDelta::Lines(delta) => delta.y > 0.,
                        ScrollDelta::Pixels(delta) => delta.y > px(0.),
                    };
                    cx.stop_propagation();
                    step(&state, range, up, window, cx);
                })
            })
            .child(
                NumberInput::new(&self.state)
                    .on_step({
                        let state = self.state.clone();
                        move |action, window, cx| {
                            window.focus(&state.focus_handle(cx), cx);
                            step(&state, range, action == StepAction::Increment, window, cx);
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
    use super::{NumberFormat, NumberRange, Slider, chevron_size, slider_inset, slider_state};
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
        for (locale, text, up, expected) in [
            ("en", "1", true, Some("1.25")),
            ("en", "1.50", false, Some("1.25")),
            ("en", "1.9", true, Some("2.00")),
            ("en", "2", true, None),
            ("en", "0", false, None),
            ("en", "", true, Some("0.25")),
            ("en", "7", false, Some("2.00")),
            ("en", "7", true, None),
            ("de", "1,50", true, Some("1,75")),
            ("de", "1.5", false, Some("1,25")),
            ("de", "1,9", true, Some("2,00")),
        ] {
            let format = NumberFormat::for_locale(locale);
            let stepped = range.stepped_in(format, text, up);
            assert_eq!(stepped.as_deref(), expected, "{locale} {text:?}");
        }
    }

    #[test]
    fn number_text_follows_the_locale() {
        for (locale, text, expected) in [
            ("en", "1,234.5", Some(1234.5)),
            ("en", "1,5", None),
            ("en", "1.5", Some(1.5)),
            ("de", "1,5", Some(1.5)),
            ("de", "1.234,5", Some(1234.5)),
            ("de", "1.234", Some(1234.)),
            ("de", "1.5", Some(1.5)),
            ("de", "1,2,3", None),
            ("pt-BR", "-2,25", Some(-2.25)),
            ("fr", "1 234,5", Some(1234.5)),
            ("fr", "1\u{a0}234,5", Some(1234.5)),
            ("fr", "12 5", None),
            ("de-CH", "1'234.5", Some(1234.5)),
            ("es-MX", "1,234.5", Some(1234.5)),
        ] {
            let format = NumberFormat::for_locale(locale);
            assert_eq!(format.parse(text), expected, "{locale} {text:?}");
        }
        for (locale, value, digits, plain, grouped) in [
            ("en", 1234.5, 2, "1234.50", "1,234.50"),
            ("de", -1234567.5, 1, "-1234567,5", "-1.234.567,5"),
            ("fr", 12345., 0, "12345", "12\u{a0}345"),
            ("fr", 999., 0, "999", "999"),
        ] {
            let format = NumberFormat::for_locale(locale);
            assert_eq!(format.format(value, digits), plain, "{locale} {value}");
            assert_eq!(format.format_grouped(value, digits), grouped, "{locale}");
            assert_eq!(format.parse(grouped), Some(value), "{locale} {grouped:?}");
        }
        let range = NumberRange::new(0., 2., 0.25);
        let de = NumberFormat::for_locale("de");
        for (text, held) in [
            ("7,5", Some("2")),
            ("-1", Some("0")),
            ("1,5", None),
            ("x", None),
        ] {
            assert_eq!(range.clamped(de, text).as_deref(), held, "{text:?}");
        }
    }
}
