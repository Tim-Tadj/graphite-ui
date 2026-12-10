//! The adaptive grid: two levels of lines on a plane a decade apart,
//! stepped to the scale at the focus, the finer fading in as it opens up.
//! Decades nest, so when the step changes no line appears or vanishes. It is ordinary line geometry on a reference layer, so both
//! renderers draw it alike and nothing picks or fits it.
use crate::camera::{Camera, Projection};
use crate::lines::{LineSet, LineStyle};
use crate::scene::{Layer, Rgb};
use glam::{DAffine3, DMat3, DVec2, DVec3};
use std::sync::Arc;

/// Lines from the focus to the edge of a level, in its own steps.
const REACH: f64 = 100.;

/// A grid on a plane the application sets, `ViewportOptions::grid`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Grid {
    /// A point on the plane; lines pass through it.
    pub origin: DVec3,
    /// Two perpendicular directions in the plane.
    pub axes: [DVec3; 2],
    /// The closest the finer lines come, in logical pixels; they fade in
    /// until ten times as far apart, where they become the coarser lines.
    pub spacing: f64,
    /// `None` takes the theme's border colour.
    pub color: Option<Rgb>,
}

impl Default for Grid {
    fn default() -> Self {
        Self::new(DVec3::ZERO, [DVec3::X, DVec3::Y])
    }
}

impl Grid {
    pub fn new(origin: DVec3, axes: [DVec3; 2]) -> Self {
        let u = axes[0].normalize_or(DVec3::X);
        let v = (axes[1] - u * axes[1].dot(u)).normalize_or(u.any_orthonormal_vector());
        Self {
            origin,
            axes: [u, v],
            spacing: 8.,
            color: None,
        }
    }
    /// The horizontal plane through `origin`, for a world with +Z up.
    pub fn horizontal(origin: DVec3) -> Self {
        Self::new(origin, [DVec3::X, DVec3::Y])
    }
    pub fn spacing(mut self, pixels: f64) -> Self {
        self.spacing = pixels.max(1.);
        self
    }
    pub fn color(mut self, color: Rgb) -> Self {
        self.color = Some(color);
        self
    }

    fn normal(&self) -> DVec3 {
        self.axes[0].cross(self.axes[1])
    }

    /// Where the grid is read from: the plane under the middle of the
    /// frame, or under the eye when the middle misses it or lies far off.
    fn focus(&self, camera: &Camera, size: DVec2) -> DVec3 {
        let normal = self.normal();
        let height = (camera.eye - self.origin).dot(normal);
        let foot = camera.eye - normal * height;
        let ray = camera.ray(size / 2., size);
        let t = (self.origin - ray.origin).dot(normal) / ray.direction.dot(normal);
        let ahead = t.is_finite() && (t > 0. || camera.projection == Projection::Orthographic);
        let hit = ray.origin + ray.direction * t;
        match ahead {
            true if hit.distance(foot) <= 10. * height.abs() => hit,
            true if camera.projection == Projection::Orthographic => hit,
            _ => foot,
        }
    }

    /// The fine and coarse steps and how far the fine lines have faded in,
    /// for a scale of `pixels_per_unit` at the focus.
    pub(crate) fn steps(&self, pixels_per_unit: f64) -> Option<(f64, f64, f32)> {
        if !(pixels_per_unit.is_finite() && pixels_per_unit > 0.) {
            return None;
        }
        let fine = 10_f64.powf((self.spacing / pixels_per_unit).log10().ceil());
        let open = fine * pixels_per_unit / self.spacing;
        Some((fine, fine * 10., open.log10().clamp(0., 1.) as f32))
    }

    /// The grid's layers for this view: coarse lines in `color` and fine
    /// ones blended toward `background` as they fade. `lines` gives the
    /// lines for a step, so a cache can keep them on the GPU.
    pub(crate) fn layers(
        &self,
        camera: &Camera,
        size: DVec2,
        ink: Rgb,
        background: Rgb,
        mut lines: impl FnMut(f64) -> Arc<LineSet>,
    ) -> Vec<Layer> {
        let focus = self.focus(camera, size);
        let depth = match camera.projection {
            Projection::Perspective => camera.depth(focus).max(f64::MIN_POSITIVE),
            Projection::Orthographic => 1.,
        };
        let Some((fine, coarse, fade)) = self.steps(camera.pixels_per_unit(depth, size)) else {
            return Vec::new();
        };
        let ink = self.color.unwrap_or(ink);
        let mix = |t: f32| {
            let blend = |from: u8, to: u8| f32::from(from) + (f32::from(to) - f32::from(from)) * t;
            [0, 1, 2].map(|i| blend(background[i], ink[i]).round() as u8)
        };
        let [u, v] = self.axes;
        let along = |axis: DVec3| ((focus - self.origin).dot(axis) / coarse).round() * coarse;
        let center = self.origin + u * along(u) + v * along(v);
        let turn = DMat3::from_cols(u, v, self.normal());
        let place = DAffine3::from_mat3_translation(turn, center);
        [(fine, mix(fade * 0.6)), (coarse, mix(0.6))]
            .into_iter()
            .filter(|(_, color)| *color != background)
            .map(|(step, color)| {
                Layer::lines("grid", lines(step), LineStyle::new(color, 1.))
                    .reference()
                    .clipped(false)
                    .transform(place)
            })
            .collect()
    }
}

/// The lines of one level, centred on the origin of the grid's plane.
pub(crate) fn level(step: f64) -> Arc<LineSet> {
    Arc::new(LineSet::grid(DVec3::ZERO, step * REACH, step))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_stay_in_range_and_fade_without_a_jump() {
        let grid = Grid::default();
        let mut last: Option<(f64, f64, f32)> = None;
        for i in 0..400 {
            let pixels_per_unit = 1e-3 * 1.05_f64.powi(i);
            let (fine, coarse, fade) = grid.steps(pixels_per_unit).unwrap();
            assert_eq!(coarse, fine * 10.);
            let spacing = fine * pixels_per_unit;
            assert!(spacing >= grid.spacing * (1. - 1e-9), "{spacing}");
            assert!(spacing < coarse * pixels_per_unit);
            assert!(spacing < grid.spacing * 10. * (1. + 1e-9), "{spacing}");
            if let Some((was_fine, _, was_fade)) = last {
                // Zooming in, the fine lines at full strength become the
                // coarse ones and new fine lines start unseen.
                if was_fine != fine {
                    assert!((coarse / was_fine - 1.).abs() < 1e-9, "{i}");
                    assert!(was_fade > 0.95 && fade < 0.05, "{was_fade} {fade}");
                } else {
                    assert!((fade - was_fade).abs() < 0.2);
                }
            }
            last = Some((fine, coarse, fade));
        }
        assert_eq!(grid.steps(0.), None);
    }

    #[test]
    fn the_grid_follows_the_view_on_its_plane() {
        let size = DVec2::new(800., 600.);
        let origin = DVec3::new(500_000., 6_000_000., 12.);
        for (axes, eye) in [
            ([DVec3::X, DVec3::Y], DVec3::new(30., -40., 50.)),
            ([DVec3::Y, DVec3::Z], DVec3::new(60., 10., 5.)),
        ] {
            let grid = Grid::new(origin, axes);
            let camera = Camera::look_at(origin + eye, origin + DVec3::new(3., 4., 0.), DVec3::Z);
            let layers = grid.layers(&camera, size, [90; 3], [20; 3], level);
            assert_eq!(layers.len(), 2);
            let normal = grid.normal();
            for layer in &layers {
                assert!(layer.reference && !layer.pickable && !layer.clipped);
                let placed = layer.transform.transform_point3(DVec3::new(1., 1., 0.));
                assert!((placed - origin).dot(normal).abs() < 1e-6, "on the plane");
            }
            assert!(layers[0].bounds().max.distance(origin) > eye.length() * 0.5);
        }
    }
}
