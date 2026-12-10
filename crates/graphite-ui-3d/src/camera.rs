//! The camera is a pose, an `f64` eye and an orientation, and a projection.
//! It assumes no target and no world up; controllers bring those. Renderers
//! work eye-relative in `f32` through a [`Projector`], so precision does not
//! depend on how far the scene is from the origin.
use glam::{DAffine3, DMat3, DQuat, DVec2, DVec3, Vec2, Vec3};

const NEAR: f64 = 1e-5;
const MIN_NEAR: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Projection {
    Perspective,
    Orthographic,
}

/// The six axis views and an isometric one, for a world whose up is +Z and
/// north +Y; [`crate::Orbit`] turns them to its own up axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StandardView {
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
    Isometric,
}

impl StandardView {
    /// Heading and elevation in radians: heading turns about +Z from +X, and
    /// elevation lifts the eye.
    pub fn angles(self) -> (f64, f64) {
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};
        const ISOMETRIC: f64 = 0.615_479_708_670_387_3;
        match self {
            Self::Top => (-FRAC_PI_2, FRAC_PI_2),
            Self::Bottom => (-FRAC_PI_2, -FRAC_PI_2),
            Self::Front => (-FRAC_PI_2, 0.),
            Self::Back => (FRAC_PI_2, 0.),
            Self::Left => (PI, 0.),
            Self::Right => (0., 0.),
            Self::Isometric => (-FRAC_PI_4, ISOMETRIC),
        }
    }
}

/// The camera axes for a heading and elevation about +Z: right, up and
/// forward. Right stays level, so the views at the poles keep their heading.
pub fn turntable(heading: f64, elevation: f64) -> [DVec3; 3] {
    let (sin_h, cos_h) = heading.sin_cos();
    let (sin_e, cos_e) = elevation.sin_cos();
    [
        DVec3::new(-sin_h, cos_h, 0.),
        DVec3::new(-sin_e * cos_h, -sin_e * sin_h, cos_e),
        DVec3::new(-cos_e * cos_h, -cos_e * sin_h, -sin_e),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ray {
    pub origin: DVec3,
    pub direction: DVec3,
}

/// Where the eye is and which way it looks, and how it projects.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Camera {
    pub eye: DVec3,
    /// Turns the camera's axes into the world: +X right, +Y up, -Z forward.
    pub orientation: DQuat,
    pub projection: Projection,
    /// The vertical field of view in radians.
    pub fov_y: f64,
    /// The world height the frame spans in an orthographic view.
    pub height: f64,
}

impl Default for Camera {
    fn default() -> Self {
        let (heading, elevation) = StandardView::Isometric.angles();
        let mut camera = Self {
            eye: DVec3::ZERO,
            orientation: DQuat::IDENTITY,
            projection: Projection::Perspective,
            fov_y: 45_f64.to_radians(),
            height: 10.,
        };
        camera.set_axes(turntable(heading, elevation));
        camera.eye = -camera.forward() * 10.;
        camera
    }
}

impl Camera {
    /// A camera at `eye` looking at `target`, with `up` towards the top of
    /// the frame.
    pub fn look_at(eye: DVec3, target: DVec3, up: DVec3) -> Self {
        let forward = (target - eye).normalize_or(DVec3::NEG_Z);
        let right = forward.cross(up).normalize_or(DVec3::X);
        let mut camera = Self {
            eye,
            height: 2. * eye.distance(target) * (Self::default().fov_y * 0.5).tan(),
            ..Self::default()
        };
        camera.set_axes([right, right.cross(forward), forward]);
        camera
    }

    /// Right, up and forward.
    pub fn basis(&self) -> [DVec3; 3] {
        [
            self.orientation * DVec3::X,
            self.orientation * DVec3::Y,
            self.orientation * DVec3::NEG_Z,
        ]
    }
    pub fn forward(&self) -> DVec3 {
        self.orientation * DVec3::NEG_Z
    }
    /// Turns the camera to look along `forward` with these `right` and `up`.
    pub fn set_axes(&mut self, [right, up, forward]: [DVec3; 3]) {
        self.orientation = DQuat::from_mat3(&DMat3::from_cols(right, up, -forward)).normalize();
    }

    /// How far along the view direction `world` is from the eye.
    pub fn depth(&self, world: DVec3) -> f64 {
        (world - self.eye).dot(self.forward())
    }
    /// Pixels per world unit at depth one in perspective, or everywhere in
    /// an orthographic view.
    fn focal(&self, size: DVec2) -> f64 {
        match self.projection {
            Projection::Perspective => size.y * 0.5 / (self.fov_y * 0.5).tan(),
            Projection::Orthographic => size.y / self.height.max(f64::MIN_POSITIVE),
        }
    }
    /// Pixels per world unit at `depth`.
    pub fn pixels_per_unit(&self, depth: f64, size: DVec2) -> f64 {
        match self.projection {
            Projection::Perspective => self.focal(size) / depth.max(f64::MIN_POSITIVE),
            Projection::Orthographic => self.focal(size),
        }
    }
    /// The orthographic height that shows `depth` at the scale perspective
    /// shows it, so switching projection keeps the framing there.
    pub fn height_at(&self, depth: f64) -> f64 {
        2. * depth * (self.fov_y * 0.5).tan()
    }

    /// The pixel `world` lands on and its depth, unless it is behind the
    /// near plane of a perspective view.
    pub fn project(&self, world: DVec3, size: DVec2) -> Option<DVec3> {
        let [right, up, forward] = self.basis();
        let offset = world - self.eye;
        let depth = offset.dot(forward);
        let perspective = self.projection == Projection::Perspective;
        if perspective && (depth.is_nan() || depth <= 0.) {
            return None;
        }
        let scale = if perspective {
            self.focal(size) / depth
        } else {
            self.focal(size)
        };
        let at = size * 0.5 + DVec2::new(offset.dot(right), -offset.dot(up)) * scale;
        Some(at.extend(depth))
    }
    /// The world point at `depth` under a pixel.
    pub fn unproject(&self, screen: DVec2, depth: f64, size: DVec2) -> DVec3 {
        let [right, up, forward] = self.basis();
        let offset = (screen - size * 0.5) / self.focal(size);
        let across = right * offset.x - up * offset.y;
        match self.projection {
            Projection::Perspective => self.eye + (forward + across) * depth,
            Projection::Orthographic => self.eye + across + forward * depth,
        }
    }
    pub fn ray(&self, screen: DVec2, size: DVec2) -> Ray {
        let origin = self.unproject(screen, 0., size);
        let direction = (self.unproject(screen, 1., size) - origin).normalize();
        Ray { origin, direction }
    }

    /// Backs off along the view direction until a sphere is in view, or in
    /// an orthographic view sets the height that shows it.
    pub fn fit(&mut self, center: DVec3, radius: f64, size: DVec2) {
        if !(radius.is_finite() && center.is_finite()) || size.min_element() <= 0. {
            return;
        }
        let radius = radius.max(1e-9);
        let vertical = self.fov_y * 0.5;
        let horizontal = (vertical.tan() * size.x / size.y).atan();
        let distance = radius / vertical.min(horizontal).sin();
        self.eye = center - self.forward() * distance;
        self.height = 2. * radius * (size.y / size.x).max(1.);
    }

    /// The camera resolved for a frame of `size` pixels, its near plane at
    /// `near` for perspective.
    pub fn projector(&self, size: Vec2, near: f64) -> Projector {
        let [right, up, forward] = self.basis().map(DVec3::as_vec3);
        let size64 = size.as_dvec2();
        let perspective = self.projection == Projection::Perspective;
        Projector {
            right,
            up,
            forward,
            shift: Vec3::ZERO,
            center: size * 0.5,
            size,
            scale: self.focal(size64) as f32,
            perspective,
            near: if perspective {
                near.max(MIN_NEAR) as f32
            } else {
                f32::NEG_INFINITY
            },
        }
    }

    /// A near plane for geometry whose nearest point is `nearest` from the
    /// eye and farthest `farthest`, kept within the depth buffer's range.
    pub fn fitted_near(nearest: f64, farthest: f64) -> f64 {
        let floor = farthest.max(MIN_NEAR) * NEAR;
        (nearest * 0.5).max(floor)
    }
}

/// A camera resolved for one frame, with y down from the top left, the eye
/// at the origin and the geometry placed by [`Projector::placed`]. Depths
/// are measured along the view direction; an orthographic view has no near
/// plane, so its depths may be negative.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projector {
    /// The camera axes as seen from the geometry's own coordinates.
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    /// Where the geometry's origin is along right, up and forward.
    pub shift: Vec3,
    pub center: Vec2,
    pub size: Vec2,
    /// Pixels per unit of offset: at depth one in perspective, everywhere
    /// in an orthographic view.
    pub scale: f32,
    pub perspective: bool,
    pub near: f32,
}

impl Projector {
    /// This projector for geometry whose coordinates `placement` turns into
    /// eye-relative world space.
    pub fn placed(&self, placement: DAffine3) -> Self {
        let linear = placement.matrix3.transpose();
        let axes = [self.right, self.up, self.forward].map(|axis| axis.as_dvec3());
        let [right, up, forward] = axes.map(|axis| (linear * axis).as_vec3());
        let shift = DVec3::from(axes.map(|axis| axis.dot(placement.translation))).as_vec3();
        Self {
            right,
            up,
            forward,
            shift,
            ..*self
        }
    }
    #[inline(always)]
    pub fn depth(&self, local: Vec3) -> f32 {
        local.dot(self.forward) + self.shift.z
    }
    /// Pixel x and y with the depth, or `None` in front of the near plane.
    #[inline(always)]
    pub fn project(&self, local: Vec3) -> Option<Vec3> {
        let depth = self.depth(local);
        if depth.is_nan() || depth < self.near {
            return None;
        }
        Some(self.to_pixel(local, depth))
    }
    /// Pixel x and y with the depth, wherever the point is.
    #[inline(always)]
    pub fn to_pixel(&self, local: Vec3, depth: f32) -> Vec3 {
        let scale = if self.perspective {
            self.scale / depth
        } else {
            self.scale
        };
        Vec3::new(
            self.center.x + (local.dot(self.right) + self.shift.x) * scale,
            self.center.y - (local.dot(self.up) + self.shift.y) * scale,
            depth,
        )
    }
    /// The pixel of a point in camera space: x right, y up, z the depth.
    #[inline(always)]
    pub fn screen_of(&self, at: Vec3) -> Vec2 {
        let scale = if self.perspective {
            self.scale / at.z
        } else {
            self.scale
        };
        Vec2::new(self.center.x + at.x * scale, self.center.y - at.y * scale)
    }
    pub fn is_perspective(&self) -> bool {
        self.perspective
    }
}

/// Eases position and turn together, and zoom evenly in scale.
impl graphite_ui_view::Interpolate for Camera {
    fn lerp(&self, to: &Self, t: f64) -> Self {
        let scale = |from: f64, to: f64| (from.ln() + (to.ln() - from.ln()) * t).exp();
        Self {
            eye: self.eye.lerp(to.eye, t),
            orientation: self.orientation.slerp(to.orientation, t),
            projection: to.projection,
            fov_y: self.fov_y + (to.fov_y - self.fov_y) * t,
            height: scale(self.height, to.height),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: DVec2 = DVec2::new(1280., 800.);
    const PROJECTIONS: [Projection; 2] = [Projection::Perspective, Projection::Orthographic];

    fn camera(projection: Projection, heading: f64, elevation: f64, at: DVec3) -> Camera {
        let mut camera = Camera {
            projection,
            fov_y: 0.8,
            height: 20.,
            ..Camera::default()
        };
        camera.set_axes(turntable(heading, elevation));
        camera.eye = at - camera.forward() * 25.;
        camera
    }

    #[test]
    fn projecting_then_casting_a_ray_returns_to_the_point_at_any_magnitude() {
        for origin in [
            DVec3::new(3., -2., 1.),
            DVec3::new(500_000., 6_000_000., 100.),
            DVec3::new(-2_694_045., 4_296_850., 3_854_178.),
        ] {
            for projection in PROJECTIONS {
                for (heading, elevation) in [(0.3, 0.4), (-2., -0.9), (1., 1.5), (0., 0.)] {
                    let camera = camera(projection, heading, elevation, origin);
                    for offset in [DVec3::ZERO, DVec3::new(8., 1., -4.), DVec3::splat(0.001)] {
                        let world = origin + offset;
                        let pixel = camera.project(world, SIZE).expect("in front");
                        let back = camera.unproject(pixel.truncate(), pixel.z, SIZE);
                        assert!(back.distance(world) < 1e-6, "{projection:?} {world}");
                        let ray = camera.ray(pixel.truncate(), SIZE);
                        let along = (world - ray.origin).dot(ray.direction);
                        let miss = (ray.origin + ray.direction * along).distance(world);
                        assert!(miss < 1e-6, "{projection:?} ray misses {world} by {miss}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_placed_projector_agrees_with_the_camera_for_millimetres_far_from_the_origin() {
        let origin = DVec3::new(500_000., 6_000_000., 100.);
        let transform = DAffine3::from_rotation_z(0.3);
        for projection in PROJECTIONS {
            let target = transform.transform_point3(origin);
            let mut camera = camera(projection, 0.7, 0.5, target);
            camera.eye = target - camera.forward() * 0.5;
            camera.height = 0.4;
            let placement = DAffine3::from_translation(-camera.eye)
                * transform
                * DAffine3::from_translation(origin);
            let projector = camera.projector(SIZE.as_vec2(), 1e-3).placed(placement);
            let mut pixels = Vec::new();
            for local in [
                Vec3::ZERO,
                Vec3::new(0.001, 0., 0.),
                Vec3::new(0., 0.001, 0.),
            ] {
                let world = transform.transform_point3(origin + local.as_dvec3());
                let exact = camera.project(world, SIZE).unwrap();
                let fast = projector.project(local).unwrap().as_dvec3();
                assert!(
                    (exact - fast).length() < 1e-2,
                    "{projection:?}: {exact} {fast}"
                );
                pixels.push(fast.truncate());
            }
            assert!(
                pixels[0].distance(pixels[1]) > 1.,
                "a millimetre is pixels apart"
            );
            assert!(pixels[0].distance(pixels[2]) > 1.);
        }
    }

    #[test]
    fn standard_views_look_along_their_axes_with_z_or_north_up() {
        for (view, forward, up) in [
            (StandardView::Top, DVec3::NEG_Z, DVec3::Y),
            (StandardView::Bottom, DVec3::Z, DVec3::NEG_Y),
            (StandardView::Front, DVec3::Y, DVec3::Z),
            (StandardView::Back, DVec3::NEG_Y, DVec3::Z),
            (StandardView::Left, DVec3::X, DVec3::Z),
            (StandardView::Right, DVec3::NEG_X, DVec3::Z),
        ] {
            let (heading, elevation) = view.angles();
            let mut camera = Camera::default();
            camera.set_axes(turntable(heading, elevation));
            let [_, found_up, found_forward] = camera.basis();
            assert!(found_forward.distance(forward) < 1e-9, "{view:?} forward");
            assert!(found_up.distance(up) < 1e-9, "{view:?} up");
        }
    }

    #[test]
    fn fit_brings_every_corner_into_view() {
        let (min, max) = (DVec3::new(-40., -5., 0.), DVec3::new(60., 25., 12.));
        let center = (min + max) * 0.5;
        for projection in PROJECTIONS {
            for size in [SIZE, DVec2::new(300., 900.)] {
                for view in [
                    StandardView::Top,
                    StandardView::Right,
                    StandardView::Isometric,
                ] {
                    let (heading, elevation) = view.angles();
                    let mut camera = camera(projection, heading, elevation, DVec3::ZERO);
                    camera.fit(center, min.distance(max) * 0.5, size);
                    for i in 0..8 {
                        let pick = |axis: usize| if i >> axis & 1 == 0 { min } else { max };
                        let corner = DVec3::new(pick(0).x, pick(1).y, pick(2).z);
                        let pixel = camera.project(corner, size).expect("corner in front");
                        let pixel = pixel.truncate();
                        let inside = pixel.cmpge(DVec2::ZERO).all() && pixel.cmple(size).all();
                        assert!(inside, "{projection:?} {view:?} {size}: {pixel}");
                    }
                }
            }
        }
    }
}
