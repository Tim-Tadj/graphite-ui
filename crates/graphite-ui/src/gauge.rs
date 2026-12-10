//! A value against a range, as a bar or a dial, tinted by the band it is in.
use crate::text::{self, TextExt};
use crate::theme::{self, Tone, palette};
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, Point, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, relative,
};
use std::f32::consts::PI;

/// The dial sweeps 270 degrees, open at the bottom: it starts at the lower
/// left (135 degrees, clockwise from the right) and ends at the lower right.
const START: f32 = 0.75 * PI;
const SWEEP: f32 = 1.5 * PI;
const SEGMENTS: usize = 64;

/// How far `value` is through `min..max`, from 0 to 1.
fn fraction(value: f32, min: f32, max: f32) -> f32 {
    if max > min {
        ((value - min) / (max - min)).clamp(0., 1.)
    } else {
        0.
    }
}

/// The tone of the last band that starts at or below `value`; `bands` are
/// `(start, tone)` and need not be sorted. Below every band it is neutral.
fn band_tone(bands: &[(f32, Tone)], value: f32) -> Tone {
    bands
        .iter()
        .filter(|(start, _)| *start <= value)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(Tone::Neutral, |(_, tone)| *tone)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Linear,
    Radial,
}

/// A reading such as a load, a margin or a fill level. Bands say which
/// ranges are fine, worth a look or bad; the value takes the colour of its
/// band, and a linear gauge marks where each band starts.
#[derive(IntoElement)]
pub struct Gauge {
    id: ElementId,
    name: SharedString,
    value: f32,
    min: f32,
    max: f32,
    unit: Option<SharedString>,
    decimals: usize,
    bands: Vec<(f32, Tone)>,
    shape: Shape,
    diameter: f32,
}

impl Gauge {
    fn with(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        value: f32,
        shape: Shape,
    ) -> Self {
        let m = theme::metrics();
        Self {
            id: id.into(),
            name: name.into(),
            value,
            min: 0.,
            max: 100.,
            unit: None,
            decimals: 0,
            bands: Vec::new(),
            shape,
            diameter: m.task_bar + m.s16,
        }
    }
    /// A bar with the name and the value above it.
    pub fn linear(id: impl Into<ElementId>, name: impl Into<SharedString>, value: f32) -> Self {
        Self::with(id, name, value, Shape::Linear)
    }
    /// A dial with the value in the middle and the name beneath.
    pub fn radial(id: impl Into<ElementId>, name: impl Into<SharedString>, value: f32) -> Self {
        Self::with(id, name, value, Shape::Radial)
    }
    /// The scale, 0 to 100 by default.
    pub fn range(mut self, min: f32, max: f32) -> Self {
        self.min = min;
        self.max = max;
        self
    }
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }
    /// How many decimals the value shows.
    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }
    /// `(start, tone)` pairs: each tone holds from its start to the next.
    pub fn bands(mut self, bands: impl IntoIterator<Item = (f32, Tone)>) -> Self {
        self.bands = bands.into_iter().collect();
        self
    }
    /// The diameter of a radial gauge.
    pub fn diameter(mut self, diameter: f32) -> Self {
        self.diameter = diameter;
        self
    }

    fn reading(&self) -> SharedString {
        let value = format!("{:.*}", self.decimals, self.value);
        match &self.unit {
            Some(unit) => format!("{value} {unit}").into(),
            None => value.into(),
        }
    }
}

fn solid(tone: Tone) -> gpui_kit::Hsla {
    match tone {
        Tone::Neutral => palette().accent,
        tone => palette().tone(tone).solid,
    }
}

fn readout_color(tone: Tone) -> gpui_kit::Hsla {
    match tone {
        Tone::Neutral => palette().text,
        tone => palette().tone(tone).text,
    }
}

fn arc_point(centre: Point<gpui_kit::Pixels>, radius: f32, angle: f32) -> Point<gpui_kit::Pixels> {
    point(
        centre.x + px(radius * angle.cos()),
        centre.y + px(radius * angle.sin()),
    )
}

fn stroke_arc(
    bounds: gpui_kit::Bounds<gpui_kit::Pixels>,
    width: f32,
    from: f32,
    to: f32,
    color: gpui_kit::Hsla,
    window: &mut Window,
) {
    if to <= from {
        return;
    }
    let centre = bounds.center();
    let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - width / 2.;
    let mut path = gpui_kit::PathBuilder::stroke(px(width));
    let steps = ((to - from) / SWEEP * SEGMENTS as f32).ceil().max(1.) as usize;
    for step in 0..=steps {
        let angle = START + from * SWEEP + (to - from) * SWEEP * step as f32 / steps as f32;
        let at = arc_point(centre, radius, angle);
        if step == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

impl RenderOnce for Gauge {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let m = theme::metrics();
        let fraction = fraction(self.value, self.min, self.max);
        let tone = band_tone(&self.bands, self.value);
        let reading = self.reading();
        let root = div()
            .id(self.id.clone())
            .role(Role::Meter)
            .aria_label(self.name.clone())
            .aria_value(reading.clone())
            .aria_min_numeric_value(f64::from(self.min))
            .aria_max_numeric_value(f64::from(self.max))
            .aria_numeric_value(f64::from(self.value));
        match self.shape {
            Shape::Linear => {
                let track = div()
                    .relative()
                    .w_full()
                    .h(px(m.progress_bar))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(p.border)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .h_full()
                            .w(relative(fraction))
                            .bg(solid(tone)),
                    )
                    .children(self.bands.iter().filter_map(|(start, _)| {
                        let at = fraction_of(*start, self.min, self.max)?;
                        Some(
                            div()
                                .absolute()
                                .top_0()
                                .h_full()
                                .w(px(1.))
                                .left(relative(at))
                                .bg(p.surface),
                        )
                    }));
                root.w_full()
                    .flex()
                    .flex_col()
                    .gap(px(m.s4))
                    .child(
                        text::row().child(text::small(self.name).flex_1()).child(
                            text::body(reading)
                                .font_weight(text::MEDIUM)
                                .text_color(readout_color(tone))
                                .tabular(),
                        ),
                    )
                    .child(track)
            }
            Shape::Radial => {
                let (track, fill, width) = (p.border, solid(tone), m.s6);
                let dial = div()
                    .relative()
                    .size(px(self.diameter))
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, (), window, _| {
                                stroke_arc(bounds, width, 0., 1., track, window);
                                stroke_arc(bounds, width, 0., fraction, fill, window);
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .absolute()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                text::body(reading)
                                    .font_weight(text::STRONG)
                                    .text_color(readout_color(tone))
                                    .tabular(),
                            ),
                    );
                root.flex_none()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(m.s4))
                    .child(dial)
                    .child(text::small(self.name))
            }
        }
    }
}

/// Where `value` sits strictly inside the scale, or `None` at its ends.
fn fraction_of(value: f32, min: f32, max: f32) -> Option<f32> {
    let at = fraction(value, min, max);
    (at > 0. && at < 1.).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fraction_clamps_to_the_scale() {
        for (value, min, max, expected) in [
            (50., 0., 100., 0.5),
            (-5., 0., 100., 0.),
            (150., 0., 100., 1.),
            (15., 10., 20., 0.5),
            (3., 5., 5., 0.),
            (3., 5., 1., 0.),
        ] {
            assert_eq!(fraction(value, min, max), expected, "{value} {min} {max}");
        }
    }

    #[test]
    fn a_value_takes_the_tone_of_the_last_band_it_has_reached() {
        let bands = [
            (70., Tone::Warning),
            (0., Tone::Success),
            (90., Tone::Danger),
        ];
        for (value, expected) in [
            (-1., Tone::Neutral),
            (0., Tone::Success),
            (69.9, Tone::Success),
            (70., Tone::Warning),
            (89.9, Tone::Warning),
            (90., Tone::Danger),
            (500., Tone::Danger),
        ] {
            assert_eq!(band_tone(&bands, value), expected, "{value}");
        }
        assert_eq!(band_tone(&[], 5.), Tone::Neutral);
    }
}
