//! A Z-up orbit camera and the projector that maps world space to pixels for
//! the renderer, picking and overlays alike.
use crate::scene::Aabb;
use glam::{Vec2, Vec3};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, LN_2};

const NEAR: f32 = 1e-3;
const ISOMETRIC_PITCH: f32 = 0.615_479_7;
const MIN_DISTANCE: f32 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    Perspective,
    Orthographic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StandardView {
    Top,
    Front,
    Right,
    Isometric,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

/// Orbits `target` at `distance`; `yaw` turns about +Z and `pitch` lifts the
/// eye above the XY plane, both in radians.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub projection: Projection,
    /// The vertical field of view in radians; it also sets the orthographic
    /// extent, so switching projection keeps the scale at the target.
    pub fov_y: f32,
}

impl Default for Camera {
    fn default() -> Self {
        let mut camera = Self {
            target: Vec3::ZERO,
            yaw: 0.,
            pitch: 0.,
            distance: 10.,
            projection: Projection::Perspective,
            fov_y: 45_f32.to_radians(),
        };
        camera.look(StandardView::Isometric);
        camera
    }
}

impl Camera {
    /// Right, up and forward.
    pub fn basis(&self) -> [Vec3; 3] {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        [
            Vec3::new(-sin_yaw, cos_yaw, 0.),
            Vec3::new(-sin_pitch * cos_yaw, -sin_pitch * sin_yaw, cos_pitch),
            Vec3::new(-cos_pitch * cos_yaw, -cos_pitch * sin_yaw, -sin_pitch),
        ]
    }
    pub fn eye(&self) -> Vec3 {
        self.target - self.basis()[2] * self.distance
    }

    /// `delta` in radians: x turns the eye about +Z, y lifts it.
    pub fn orbit(&mut self, delta: Vec2) {
        self.yaw += delta.x;
        self.pitch = (self.pitch + delta.y).clamp(-FRAC_PI_2, FRAC_PI_2);
    }
    /// Slides the target so the scene follows a drag of `pixels` in a
    /// viewport of `size`.
    pub fn pan(&mut self, pixels: Vec2, size: Vec2) {
        let [right, up, _] = self.basis();
        let units = pixels / self.projector(size).pixels_per_unit();
        self.target += up * units.y - right * units.x;
    }
    /// Scales the view about `anchor`, which keeps its place on screen;
    /// factors below one zoom in.
    pub fn zoom(&mut self, factor: f32, anchor: Vec3) {
        let distance = (self.distance * factor).max(MIN_DISTANCE);
        self.target = anchor + (self.target - anchor) * (distance / self.distance);
        self.distance = distance;
    }
    pub fn look(&mut self, view: StandardView) {
        (self.yaw, self.pitch) = match view {
            StandardView::Top => (-FRAC_PI_2, FRAC_PI_2),
            StandardView::Front => (-FRAC_PI_2, 0.),
            StandardView::Right => (0., 0.),
            StandardView::Isometric => (-FRAC_PI_4, ISOMETRIC_PITCH),
        };
    }
    /// Centres `bounds` and backs off until its enclosing sphere is in view.
    pub fn fit(&mut self, bounds: Aabb, size: Vec2) {
        if bounds.is_empty() || size.min_element() <= 0. {
            return;
        }
        let vertical = self.fov_y * 0.5;
        let horizontal = (vertical.tan() * size.x / size.y).atan();
        self.target = bounds.center();
        self.distance = (bounds.radius() / vertical.min(horizontal).sin()).max(MIN_DISTANCE);
    }

    pub fn projector(&self, size: Vec2) -> Projector {
        let [right, up, forward] = self.basis();
        let perspective = self.projection == Projection::Perspective;
        let focal = size.y * 0.5 / (self.fov_y * 0.5).tan();
        Projector {
            eye: self.eye(),
            right,
            up,
            forward,
            center: size * 0.5,
            size,
            scale: if perspective {
                focal
            } else {
                focal / self.distance
            },
            perspective,
            near: if perspective {
                NEAR * self.distance
            } else {
                f32::NEG_INFINITY
            },
            distance: self.distance,
        }
    }
    /// The pixel `world` lands on, unless it is behind the eye.
    pub fn project(&self, world: Vec3, size: Vec2) -> Option<Vec2> {
        let pixel = self.projector(size).project(world)?;
        Some(Vec2::new(pixel.x, pixel.y))
    }
    pub fn ray(&self, screen: Vec2, size: Vec2) -> Ray {
        self.projector(size).ray(screen)
    }
}

/// A camera resolved for one viewport size, with y down from the top left.
/// Depths are measured along the view direction from the eye; an orthographic
/// view has no near plane, so its depths may be negative.
#[derive(Clone, Copy, Debug)]
pub struct Projector {
    pub(crate) eye: Vec3,
    pub(crate) right: Vec3,
    pub(crate) up: Vec3,
    pub(crate) forward: Vec3,
    pub(crate) center: Vec2,
    size: Vec2,
    /// Pixels per unit of offset: at depth one in perspective, everywhere
    /// in an orthographic view.
    pub(crate) scale: f32,
    perspective: bool,
    near: f32,
    distance: f32,
}

impl Projector {
    pub fn depth(&self, world: Vec3) -> f32 {
        (world - self.eye).dot(self.forward)
    }
    /// Pixel x and y with the depth, or `None` in front of the near plane.
    #[inline(always)]
    pub fn project(&self, world: Vec3) -> Option<Vec3> {
        let offset = world - self.eye;
        let depth = offset.dot(self.forward);
        if depth.is_nan() || depth < self.near {
            return None;
        }
        let scale = if self.perspective {
            self.scale / depth
        } else {
            self.scale
        };
        Some(Vec3::new(
            self.center.x + offset.dot(self.right) * scale,
            self.center.y - offset.dot(self.up) * scale,
            depth,
        ))
    }
    pub fn unproject(&self, screen: Vec2, depth: f32) -> Vec3 {
        let offset = (screen - self.center) / self.scale;
        let across = self.right * offset.x - self.up * offset.y;
        if self.perspective {
            self.eye + (self.forward + across) * depth
        } else {
            self.eye + across + self.forward * depth
        }
    }
    pub fn ray(&self, screen: Vec2) -> Ray {
        let origin = self.unproject(screen, self.near.max(0.));
        Ray {
            origin,
            direction: (self.unproject(screen, self.distance) - origin).normalize(),
        }
    }
    pub fn size(&self) -> Vec2 {
        self.size
    }
    /// The depth of the orbit target.
    pub fn target_depth(&self) -> f32 {
        self.distance
    }
    /// Pixels per world unit at the orbit target.
    pub fn pixels_per_unit(&self) -> f32 {
        if self.perspective {
            self.scale / self.distance
        } else {
            self.scale
        }
    }
    pub fn is_perspective(&self) -> bool {
        self.perspective
    }
    pub(crate) fn near(&self) -> f32 {
        self.near
    }
    /// Scales depth so that neighbouring values differ as `log2` of a
    /// perspective depth does at the target; eye-dome lighting compares these.
    pub(crate) fn ortho_depth_scale(&self) -> f32 {
        1. / (self.distance * LN_2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Aabb;

    const SIZE: Vec2 = Vec2::new(1280., 800.);
    const PROJECTIONS: [Projection; 2] = [Projection::Perspective, Projection::Orthographic];

    fn camera(projection: Projection, yaw: f32, pitch: f32) -> Camera {
        Camera {
            target: Vec3::new(3., -2., 1.),
            yaw,
            pitch,
            distance: 25.,
            projection,
            fov_y: 0.8,
        }
    }

    #[test]
    fn projecting_then_casting_a_ray_returns_to_the_point() {
        for projection in PROJECTIONS {
            for (yaw, pitch) in [(0.3, 0.4), (-2., -0.9), (1., FRAC_PI_2), (0., 0.)] {
                let camera = camera(projection, yaw, pitch);
                let projector = camera.projector(SIZE);
                for world in [Vec3::ZERO, Vec3::new(8., 1., -4.), camera.target] {
                    let pixel = projector.project(world).expect("in front of the eye");
                    let screen = Vec2::new(pixel.x, pixel.y);
                    let back = projector.unproject(screen, pixel.z);
                    assert!(
                        back.distance(world) < 2e-2,
                        "{projection:?} {world} -> {back}"
                    );
                    let ray = camera.ray(screen, SIZE);
                    let along = (world - ray.origin).dot(ray.direction);
                    let miss = (ray.origin + ray.direction * along).distance(world);
                    assert!(miss < 2e-2, "{projection:?} ray misses {world} by {miss}");
                }
                let centre = camera.project(camera.target, SIZE).unwrap();
                assert!(centre.distance(SIZE * 0.5) < 1e-2, "target is centred");
            }
        }
    }

    #[test]
    fn standard_views_look_along_their_axes_with_north_or_z_up() {
        for (view, forward, up) in [
            (StandardView::Top, Vec3::NEG_Z, Vec3::Y),
            (StandardView::Front, Vec3::Y, Vec3::Z),
            (StandardView::Right, Vec3::NEG_X, Vec3::Z),
        ] {
            let mut camera = Camera::default();
            camera.look(view);
            let [_, found_up, found_forward] = camera.basis();
            assert!(found_forward.distance(forward) < 1e-6, "{view:?} forward");
            assert!(found_up.distance(up) < 1e-6, "{view:?} up");
        }
    }

    #[test]
    fn fit_brings_every_corner_into_view() {
        let bounds = Aabb {
            min: Vec3::new(-40., -5., 0.),
            max: Vec3::new(60., 25., 12.),
        };
        for projection in PROJECTIONS {
            for size in [SIZE, Vec2::new(300., 900.)] {
                for view in [
                    StandardView::Top,
                    StandardView::Right,
                    StandardView::Isometric,
                ] {
                    let mut camera = camera(projection, 0., 0.);
                    camera.look(view);
                    camera.fit(bounds, size);
                    assert_eq!(camera.target, bounds.center());
                    for corner in bounds.corners() {
                        let pixel = camera.project(corner, size).expect("corner in front");
                        let inside = pixel.cmpge(Vec2::ZERO).all() && pixel.cmple(size).all();
                        assert!(inside, "{projection:?} {view:?} {size}: {pixel}");
                    }
                }
            }
        }
    }

    #[test]
    fn zoom_keeps_the_anchor_under_the_cursor_and_pan_follows_the_drag() {
        for projection in PROJECTIONS {
            let mut camera = camera(projection, 0.7, 0.5);
            let anchor = Vec3::new(6., 2., -1.);
            let before = camera.project(anchor, SIZE).unwrap();
            camera.zoom(0.5, anchor);
            assert!((camera.distance - 12.5).abs() < 1e-5);
            let after = camera.project(anchor, SIZE).unwrap();
            assert!(
                after.distance(before) < 5e-2,
                "{projection:?}: {before} -> {after}"
            );

            let target = camera.target;
            let drag = Vec2::new(40., -25.);
            camera.pan(drag, SIZE);
            let moved = camera.project(target, SIZE).unwrap() - SIZE * 0.5;
            assert!(
                moved.distance(drag) < 5e-2,
                "{projection:?}: target moved {moved}"
            );
        }
    }
}
