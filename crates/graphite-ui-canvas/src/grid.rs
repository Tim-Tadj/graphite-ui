use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::layer::{CanvasLayer, DrawQuery, DrawSink, LayerCache};
use crate::paint::{Paint, ShapeStyle, Stroke, Token};
use glam::DVec2;
use graphite_ui_view::nice_steps;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GridKind {
    #[default]
    Lines,
    Dots,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct GridStyle {
    pub kind: GridKind,
    /// The pixels wanted between minor lines; steps of 1, 2 or 5 keep them
    /// within about 0.4 to 2.5 times this.
    pub spacing: f64,
    /// Minor steps per major line.
    pub major_every: f64,
    pub minor: Paint,
    pub major: Paint,
}

impl Default for GridStyle {
    fn default() -> Self {
        Self {
            kind: GridKind::Lines,
            spacing: 24.,
            major_every: 5.,
            minor: Paint::Faded(Token::Border, 0.6),
            major: Paint::Token(Token::Border),
        }
    }
}

impl GridStyle {
    pub fn kind(mut self, kind: GridKind) -> Self {
        self.kind = kind;
        self
    }
    pub fn spacing(mut self, pixels: f64) -> Self {
        self.spacing = pixels;
        self
    }
}

/// A grid at nice steps of the view: an ordinary, native layer.
#[derive(Clone, Debug, Default)]
pub struct GridLayer {
    pub style: GridStyle,
}

impl GridLayer {
    pub fn new(style: GridStyle) -> Self {
        Self { style }
    }
}

/// The minor and major grid values along one axis of `region`.
pub(crate) fn grid_steps(
    min: f64,
    max: f64,
    pixels_per_unit: f64,
    style: &GridStyle,
) -> (Vec<f64>, Vec<f64>) {
    let pixels = (max - min) * pixels_per_unit;
    let minor = nice_steps(min, max, pixels, style.spacing);
    let major = nice_steps(min, max, pixels, style.spacing * style.major_every);
    (minor, major)
}

impl CanvasLayer for GridLayer {
    fn bounds(&self) -> WorldRect {
        WorldRect::EMPTY
    }
    fn default_cache(&self) -> LayerCache {
        LayerCache::Native
    }
    fn draw(&self, query: &DrawQuery, out: &mut DrawSink) {
        let region = query.region;
        if region.is_empty() || query.texts_only {
            return;
        }
        let style = &self.style;
        let (xs, major_xs) = grid_steps(region.min.x, region.max.x, query.pixels_per_unit, style);
        let (ys, major_ys) = grid_steps(region.min.y, region.max.y, query.pixels_per_unit, style);
        let is_major = |v: f64, majors: &[f64]| {
            majors
                .iter()
                .any(|m| (m - v).abs() < 1e-9 * v.abs().max(1.))
        };
        let mut painter = Painter::new();
        match style.kind {
            GridKind::Lines => {
                for (major, paint) in [(false, style.minor), (true, style.major)] {
                    let stroke = Stroke::hairline(paint);
                    for &x in xs.iter().filter(|x| is_major(**x, &major_xs) == major) {
                        painter.line(
                            DVec2::new(x, region.min.y),
                            DVec2::new(x, region.max.y),
                            &stroke,
                        );
                    }
                    for &y in ys.iter().filter(|y| is_major(**y, &major_ys) == major) {
                        painter.line(
                            DVec2::new(region.min.x, y),
                            DVec2::new(region.max.x, y),
                            &stroke,
                        );
                    }
                }
            }
            GridKind::Dots => {
                let radius = 1. / query.pixels_per_unit;
                let fill = ShapeStyle::filled(style.major);
                for &x in &xs {
                    for &y in &ys {
                        painter.ellipse(DVec2::new(x, y), DVec2::splat(radius), &fill);
                    }
                }
            }
        }
        out.push(Arc::new(painter.finish()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_lines_stay_between_eight_and_eighty_pixels_apart() {
        let style = GridStyle::default();
        for pixels_per_unit in [0.003, 0.5, 1., 7.3, 120., 4e4] {
            let span = 1000. / pixels_per_unit;
            let (minor, major) = grid_steps(-span / 3., span, pixels_per_unit, &style);
            let gap = (minor[1] - minor[0]) * pixels_per_unit;
            assert!((8. ..=80.).contains(&gap), "{gap} px at {pixels_per_unit}");
            assert!(
                major.len() < minor.len() && !major.is_empty(),
                "{pixels_per_unit}"
            );
        }
    }
}
