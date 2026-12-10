//! Controls any view can lay over itself from its [`ViewInfo`](crate::ViewInfo):
//! zoom buttons that run the view's commands, a scale bar, a line of
//! statistics and a badge while the picture is reduced.
use crate::preset::actions;
use crate::quality::{Cause, Degraded, Quality};
use crate::ticks::scale_bar;
use graphite_ui::gpui_kit::component::tooltip::Tooltip;
use graphite_ui::gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, ViewElement, Window, div, px,
};
use graphite_ui::strings::Text;
use graphite_ui::text::{self, TextExt};
use graphite_ui::theme::{self, palette};
use graphite_ui::{Badge, Glyph, IconButton, Tone};
use std::rc::Rc;

type OnCommand = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// Zoom out, zoom in and fit, with the zoom as a percentage when given.
/// Each button hands its command id, such as [`actions::FIT`], to
/// `on_command`; dispatching `graphite_ui::RunCommand` to the view runs it.
pub struct ZoomControl {
    id: ElementId,
    zoom: Option<f64>,
    on_command: Option<OnCommand>,
}

impl ZoomControl {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            zoom: None,
            on_command: None,
        }
    }
    /// Shows `zoom`, where 1 is 100%, between the buttons.
    pub fn zoom(mut self, zoom: f64) -> Self {
        self.zoom = Some(zoom);
        self
    }
    pub fn on_command(mut self, f: impl Fn(&'static str, &mut Window, &mut App) + 'static) -> Self {
        self.on_command = Some(Rc::new(f));
        self
    }
}

impl IntoElement for ZoomControl {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for ZoomControl {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let button = |command: &'static str, glyph: Glyph, label: Text| {
            let button = IconButton::new((self.id.clone(), command), glyph, label.get()).small();
            match self.on_command.clone() {
                Some(run) => button.on_click(move |_, window, cx| run(command, window, cx)),
                None => button,
            }
        };
        let percent = self.zoom.map(|zoom| {
            text::small(format!("{:.0}%", zoom * 100.))
                .tabular()
                .muted()
        });
        div()
            .flex()
            .items_center()
            .gap(px(m.s2))
            .p(px(m.s2))
            .rounded(px(m.radius))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(button(actions::ZOOM_OUT, Glyph::ZoomOut, Text::ViewZoomOut))
            .children(percent)
            .child(button(actions::ZOOM_IN, Glyph::ZoomIn, Text::ViewZoomIn))
            .child(button(actions::FIT, Glyph::ZoomFit, Text::ViewFit))
    }
}

/// A bar of a round length in world units, from the view's units per
/// pixel; nothing while the view has no scale.
#[derive(Clone, Debug)]
pub struct ScaleBar {
    units_per_pixel: Option<f64>,
    max_pixels: f64,
    unit: SharedString,
}

impl ScaleBar {
    pub fn new(units_per_pixel: Option<f64>) -> Self {
        Self {
            units_per_pixel,
            max_pixels: 120.,
            unit: SharedString::default(),
        }
    }
    /// The longest the bar may be, in pixels.
    pub fn max_width(mut self, pixels: f64) -> Self {
        self.max_pixels = pixels;
        self
    }
    /// Written after the length, such as `m`.
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = unit.into();
        self
    }
    /// The bar's length in pixels and its label.
    pub fn reading(&self) -> Option<(f64, SharedString)> {
        let (units, pixels) = scale_bar(self.units_per_pixel?, self.max_pixels)?;
        let unit = if self.unit.is_empty() {
            String::new()
        } else {
            format!(" {}", self.unit)
        };
        Some((pixels, format!("{units}{unit}").into()))
    }
}

impl IntoElement for ScaleBar {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for ScaleBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let Some((pixels, label)) = self.reading() else {
            return div();
        };
        let end = || div().w(px(1.)).h(px(m.s6)).bg(p.text);
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(m.s2))
            .child(text::small(label).tabular())
            .child(
                div()
                    .flex()
                    .items_end()
                    .w(px(pixels as f32))
                    .child(end())
                    .child(div().flex_1().h(px(1.)).bg(p.text))
                    .child(end()),
            )
    }
}

/// A view's labelled figures, from [`ViewInfo::stats`](crate::ViewInfo::stats),
/// on one line of a card; the caller places it, usually bottom right.
pub struct StatsOverlay {
    stats: Vec<(SharedString, SharedString)>,
}

impl StatsOverlay {
    pub fn new(stats: Vec<(SharedString, SharedString)>) -> Self {
        Self { stats }
    }
    /// The line shown: `value label` pairs, or a value alone, between dots.
    pub fn line(&self) -> String {
        let part = |(label, value): &(SharedString, SharedString)| {
            if label.is_empty() {
                value.to_string()
            } else {
                format!("{value} {label}")
            }
        };
        self.stats.iter().map(part).collect::<Vec<_>>().join(" · ")
    }
}

impl IntoElement for StatsOverlay {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for StatsOverlay {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        div()
            .px(px(m.s8))
            .py(px(m.s4))
            .rounded(px(m.radius))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(text::small(self.line()).tabular())
    }
}

/// A warning badge while a view's [`Quality`] is lastingly reduced: drawn on
/// the CPU, past a GPU limit or without a capability. Routine shortfalls,
/// such as the frame budget or tiles still drawing, show nothing.
pub struct QualityBadge {
    id: ElementId,
    quality: Quality,
    label: Option<SharedString>,
    tip: Option<SharedString>,
}

impl QualityBadge {
    pub fn new(id: impl Into<ElementId>, quality: Quality) -> Self {
        Self {
            id: id.into(),
            quality,
            label: None,
            tip: None,
        }
    }
    /// Replaces the badge's text, such as with the renderer's name.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
    /// Replaces the tooltip, such as with why the view draws on the CPU.
    pub fn tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.tip = Some(tip.into());
        self
    }
    /// The degradations the badge stands for; it shows while any remain.
    pub fn lasting(&self) -> Vec<&str> {
        let lasting = |d: &&crate::quality::Degradation| {
            d.what == Degraded::Unsupported
                || matches!(
                    d.cause,
                    Cause::CpuBackend | Cause::GpuLimit | Cause::Capability
                )
        };
        let mut layers: Vec<&str> = self
            .quality
            .0
            .iter()
            .filter(lasting)
            .map(|d| d.layer.as_ref())
            .collect();
        layers.dedup();
        layers
    }
}

impl IntoElement for QualityBadge {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl RenderOnce for QualityBadge {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let layers = self.lasting().join(", ");
        if layers.is_empty() {
            return div().id(self.id);
        }
        let label = self.label.unwrap_or_else(|| Text::ViewReduced.get());
        let tip = self
            .tip
            .unwrap_or_else(|| Text::ViewReducedTip.fill(&[("layers", &layers)]));
        div()
            .id(self.id)
            .child(Badge::new(label, Tone::Warning).dot())
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_bar_reads_a_round_length() {
        for (units_per_pixel, unit, expected) in [
            (Some(0.1), "m", Some((100., "10 m"))),
            (Some(3.), "", Some((200. / 3., "200"))),
            (None, "m", None),
        ] {
            let reading = ScaleBar::new(units_per_pixel).unit(unit).reading();
            let reading = reading.map(|(pixels, label)| ((pixels * 1e6).round() / 1e6, label));
            let expected = expected.map(|(pixels, label): (f64, &str)| {
                ((pixels * 1e6).round() / 1e6, SharedString::from(label))
            });
            assert_eq!(reading, expected, "{units_per_pixel:?}");
        }
    }

    #[test]
    fn overlays_read_the_view() {
        let stats = |pairs: &[(&'static str, &'static str)]| {
            let pairs = pairs.iter().map(|(l, v)| ((*l).into(), (*v).into()));
            StatsOverlay::new(pairs.collect()).line()
        };
        assert_eq!(
            stats(&[("tiles", "3/4"), ("", "2.0 ms")]),
            "3/4 tiles · 2.0 ms"
        );
        let mut quality = Quality::default();
        quality.push("labels", Degraded::Reduced, Cause::Budget);
        quality.push("tiles", Degraded::Pending, Cause::Other("raster".into()));
        assert!(QualityBadge::new("q", quality.clone()).lasting().is_empty());
        quality.push("raster", Degraded::Reduced, Cause::CpuBackend);
        quality.push("raster", Degraded::Unsupported, Cause::Capability);
        quality.push("fog", Degraded::Unsupported, Cause::Other("x".into()));
        assert_eq!(QualityBadge::new("q", quality).lasting(), ["raster", "fog"]);
    }
}
