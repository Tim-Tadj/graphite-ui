//! The map and first-person controllers. Both wrap an [`Orbit`]: they take
//! the gestures that differ and hand it the rest, so zoom, fit, centre, the
//! standard views and the projection switch behave alike in every preset.
use crate::camera::{Camera, Projection, StandardView};
use crate::nav::{Orbit, Space3d, actions3d, drag};
use glam::{DVec2, DVec3};
#[cfg(test)]
use graphite_ui_view::Button;
use graphite_ui_view::{Action, CameraController, Phase, ViewQueries, actions};
use std::f64::consts::FRAC_PI_2;

const MAP_ACTIONS: [&str; 17] = [
    actions::PAN,
    actions::ZOOM,
    actions::ORBIT,
    actions::FIT,
    actions::CENTER,
    actions::PIVOT,
    actions::ZOOM_IN,
    actions::ZOOM_OUT,
    actions::ROTATE_RESET,
    actions3d::VIEW_TOP,
    actions3d::VIEW_BOTTOM,
    actions3d::VIEW_FRONT,
    actions3d::VIEW_BACK,
    actions3d::VIEW_LEFT,
    actions3d::VIEW_RIGHT,
    actions3d::VIEW_ISOMETRIC,
    actions3d::PROJECTION,
];

const WALK_ACTIONS: [&str; 18] = [
    actions::LOOK,
    actions::MOVE,
    actions::PAN,
    actions::ZOOM,
    actions::ORBIT,
    actions::FIT,
    actions::CENTER,
    actions::PIVOT,
    actions::ZOOM_IN,
    actions::ZOOM_OUT,
    actions3d::VIEW_TOP,
    actions3d::VIEW_BOTTOM,
    actions3d::VIEW_FRONT,
    actions3d::VIEW_BACK,
    actions3d::VIEW_LEFT,
    actions3d::VIEW_RIGHT,
    actions3d::VIEW_ISOMETRIC,
    actions3d::PROJECTION,
];

/// Removes what runs along `up`, leaving the part level with the ground.
fn level(v: DVec3, up: DVec3) -> DVec3 {
    v - up * v.dot(up)
}

/// Navigation over ground, as map and globe viewers do: a drag slides the
/// grabbed point along the ground under the cursor, a tilt and turn stays
/// between straight down and short of the horizon, and the eye stays above
/// the ground. With `lock_tilt` and an orthographic camera it is a 2.5D map.
#[derive(Clone, Debug)]
pub struct Map {
    pub orbit: Orbit,
    /// The least the view looks down, in radians below the horizon.
    pub min_elevation: f64,
    /// Turns only about the up axis, keeping the tilt it has.
    pub lock_tilt: bool,
    /// How far from the eye's foot a pan may put the cursor's ground point,
    /// in heights of the eye, so the ground does not race near the horizon.
    pub reach: f64,
    /// The least height of the eye above the ground last grabbed.
    pub min_height: f64,
    grab: Option<DVec3>,
    pivot: Option<DVec3>,
    ground: Option<f64>,
}

impl Default for Map {
    fn default() -> Self {
        Self::new(Orbit::default())
    }
}

impl Map {
    pub fn new(orbit: Orbit) -> Self {
        Self {
            orbit,
            min_elevation: 0.1,
            lock_tilt: false,
            reach: 30.,
            min_height: 0.,
            grab: None,
            pivot: None,
            ground: None,
        }
    }
    /// Keeps the tilt, so a top view stays a plan; with an orthographic
    /// camera this is a 2.5D map.
    pub fn flat(mut self) -> Self {
        self.lock_tilt = true;
        self
    }

    fn up(&self) -> DVec3 {
        self.orbit.up
    }

    /// Moves the eye level with the ground so that `grabbed` is drawn at `to`.
    fn slide(&self, camera: &Camera, grabbed: DVec3, to: DVec2, size: DVec2) -> Camera {
        let up = self.up();
        let ray = camera.ray(to, size);
        let height = (camera.eye - grabbed).dot(up);
        let foot = camera.eye - up * height;
        let t = (grabbed - ray.origin).dot(up) / ray.direction.dot(up);
        let perspective = camera.projection == Projection::Perspective;
        let reach = height.abs().max(f64::EPSILON) * self.reach;
        let hit = if t.is_finite() && (t > 0. || !perspective) {
            ray.origin + ray.direction * t
        } else {
            foot + level(ray.direction, up).normalize_or_zero() * reach
        };
        let offset = level(hit - foot, up);
        let offset = if perspective {
            offset.clamp_length_max(reach)
        } else {
            offset
        };
        let mut next = *camera;
        next.eye += level(grabbed - foot - offset, up);
        next
    }

    fn keep_above(&self, mut camera: Camera) -> Camera {
        if let Some(ground) = self.ground {
            let up = self.up();
            let low = ground + self.min_height - camera.eye.dot(up);
            if low > 0. {
                camera.eye += up * low;
            }
        }
        camera
    }

    fn remember(&mut self, point: DVec3) -> DVec3 {
        self.ground = Some(point.dot(self.up()));
        point
    }
}

impl CameraController<Space3d> for Map {
    fn actions(&self) -> &[&str] {
        &MAP_ACTIONS
    }

    fn navigate(
        &mut self,
        camera: &Camera,
        action: &Action,
        view: &dyn ViewQueries<Space3d>,
    ) -> Option<Camera> {
        if matches!(action.phase, Phase::End | Phase::Cancel) {
            self.grab = None;
            return self.orbit.navigate(camera, action, view);
        }
        let begins = matches!(action.phase, Phase::Begin | Phase::Once);
        let size = view.size();
        let start = action.position - action.delta;
        let next = match &*action.id {
            actions::ORBIT => {
                if begins || self.pivot.is_none() {
                    let pivot = self.orbit.anchor(camera, start, view);
                    self.pivot = Some(self.remember(pivot));
                }
                let (heading, elevation) = self.orbit.turned(camera, drag(action));
                let elevation = if self.lock_tilt {
                    self.orbit.angles(camera).1
                } else {
                    elevation.clamp(self.min_elevation.min(FRAC_PI_2), FRAC_PI_2)
                };
                self.orbit.orbit_to(camera, self.pivot?, heading, elevation)
            }
            actions::PAN => {
                if begins || self.grab.is_none() {
                    let grab = self.orbit.anchor(camera, start, view);
                    self.grab = Some(self.remember(grab));
                }
                let grab = self.grab?;
                let from = camera.project(grab, size).map_or(start, |at| at.truncate());
                self.slide(camera, grab, from + drag(action), size)
            }
            actions::ROTATE_RESET => {
                let pivot = self.orbit.anchor(camera, size / 2., view);
                let north = StandardView::Top.angles().0;
                let elevation = self.orbit.angles(camera).1;
                self.orbit.orbit_to(camera, pivot, north, elevation)
            }
            _ => {
                let next = self.orbit.navigate(camera, action, view)?;
                if let Some(pivot) = self.orbit.pivot() {
                    self.pivot = Some(self.remember(pivot));
                }
                next
            }
        };
        let next = self.keep_above(next);
        next.eye.is_finite().then_some(next)
    }

    fn pivot(&self) -> Option<DVec3> {
        self.pivot
    }
}

/// Walking and flying: held keys move the eye at a set speed, a drag looks
/// about the eye with the pitch clamped, and the eye can follow the ground
/// ahead at a set height.
#[derive(Clone, Debug)]
pub struct FirstPerson {
    pub orbit: Orbit,
    /// World units per second a held key moves; 0 goes half the distance
    /// to what is ahead per second, so speed suits a room and a valley.
    pub speed: f64,
    /// How high the eye stays above the ground ahead while following it.
    pub eye_height: f64,
    pub follow_ground: bool,
    /// How far the view pitches up or down from level, in radians.
    pub max_pitch: f64,
    /// How many times faster it moves while Shift is down.
    pub fast: f64,
    /// Held moves as view axis and direction.
    held: Vec<(usize, f64)>,
    hurry: bool,
}

impl Default for FirstPerson {
    fn default() -> Self {
        Self::new(Orbit::default())
    }
}

impl FirstPerson {
    pub fn new(orbit: Orbit) -> Self {
        Self {
            orbit,
            speed: 0.,
            eye_height: 1.7,
            follow_ground: false,
            max_pitch: 85_f64.to_radians(),
            fast: 4.,
            held: Vec::new(),
            hurry: false,
        }
    }
    /// Keeps the eye `height` above the ground ahead.
    pub fn walk(mut self, height: f64) -> Self {
        self.eye_height = height;
        self.follow_ground = true;
        self
    }
    pub fn speed(mut self, speed: f64) -> Self {
        self.speed = speed;
        self
    }

    fn speed_at(&self, camera: &Camera, view: &dyn ViewQueries<Space3d>) -> f64 {
        let hurry = if self.hurry { self.fast } else { 1. };
        if self.speed > 0. {
            return self.speed * hurry;
        }
        let ahead = view
            .point_at(view.size() / 2.)
            .or_else(|| view.bounds().map(|[low, high]| (low + high) / 2.))
            .map_or(1., |point| camera.eye.distance(point));
        (ahead * 0.5).max(self.eye_height) * hurry
    }

    /// Moves the eye by `along` (right, up, forward) for `dt` seconds.
    fn step(
        &self,
        camera: &Camera,
        along: DVec3,
        dt: f64,
        view: &dyn ViewQueries<Space3d>,
    ) -> Camera {
        let up = self.orbit.up;
        let [right, _, forward] = camera.basis();
        let right = level(right, up).normalize_or_zero();
        let ahead = level(forward, up)
            .try_normalize()
            .unwrap_or_else(|| up.cross(right));
        let mut next = *camera;
        let direction = right * along.x + up * along.y + ahead * along.z;
        next.eye += direction * self.speed_at(camera, view) * dt;
        if self.follow_ground && along.y == 0. {
            let size = view.size();
            let below = view.point_at(DVec2::new(size.x / 2., size.y - 1.));
            if let Some(ground) = below
                && level(ground - next.eye, up).length() < 20. * self.eye_height
            {
                let rise = ground.dot(up) + self.eye_height - next.eye.dot(up);
                next.eye += up * rise * (dt * 8.).min(1.);
            }
        }
        next
    }
}

impl CameraController<Space3d> for FirstPerson {
    fn actions(&self) -> &[&str] {
        &WALK_ACTIONS
    }

    fn navigate(
        &mut self,
        camera: &Camera,
        action: &Action,
        view: &dyn ViewQueries<Space3d>,
    ) -> Option<Camera> {
        let ends = matches!(action.phase, Phase::End | Phase::Cancel);
        match &*action.id {
            actions::MOVE => {
                let axis = action.params.axis.unwrap_or(2).min(2);
                let sign = if action.params.invert { -1. } else { 1. };
                self.hurry = action.modifiers.shift;
                match action.phase {
                    Phase::Begin => self.held.push((axis, sign)),
                    Phase::End | Phase::Cancel => {
                        if let Some(at) = self.held.iter().position(|h| *h == (axis, sign)) {
                            self.held.remove(at);
                        }
                    }
                    // A held move only learning that Shift changed.
                    _ if action.amount == 0. => {}
                    _ => {
                        let mut along = DVec3::ZERO;
                        along[axis] = action.amount;
                        return Some(self.step(camera, along, 1. / 60., view));
                    }
                }
                None
            }
            actions::LOOK if !ends => {
                let (heading, elevation) = self.orbit.turned(camera, drag(action));
                let elevation = elevation.clamp(-self.max_pitch, self.max_pitch);
                Some(self.orbit.orbit_to(camera, camera.eye, heading, elevation))
            }
            actions::LOOK => None,
            _ => self.orbit.navigate(camera, action, view),
        }
    }

    fn tick(
        &mut self,
        camera: &Camera,
        dt: f64,
        view: &dyn ViewQueries<Space3d>,
    ) -> Option<Camera> {
        if self.held.is_empty() {
            return None;
        }
        let mut along = DVec3::ZERO;
        for (axis, sign) in &self.held {
            along[*axis] += sign;
        }
        Some(self.step(camera, along, dt, view))
    }

    fn pivot(&self) -> Option<DVec3> {
        self.orbit.pivot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::turntable;
    use crate::nav::presets3d;
    use graphite_ui_view::{ActionParams, Modifiers, TriggerKind};

    const SIZE: DVec2 = DVec2::new(400., 300.);

    /// Flat ground at the origin's height, ±50 around it.
    struct Ground {
        camera: Camera,
        origin: DVec3,
    }

    impl ViewQueries<Space3d> for Ground {
        fn size(&self) -> DVec2 {
            SIZE
        }
        fn point_at(&self, screen: DVec2) -> Option<DVec3> {
            let ray = self.camera.ray(screen, SIZE);
            let t = (self.origin.z - ray.origin.z) / ray.direction.z;
            (t > 0.).then(|| ray.origin + ray.direction * t)
        }
        fn bounds(&self) -> Option<[DVec3; 2]> {
            Some([
                self.origin - DVec3::splat(50.),
                self.origin + DVec3::splat(50.),
            ])
        }
    }

    fn act(id: &'static str, phase: Phase, delta: DVec2, position: DVec2) -> Action {
        Action {
            id: id.into(),
            phase,
            delta,
            amount: 0.,
            position,
            modifiers: Modifiers::NONE,
            device: None,
            params: ActionParams::default(),
        }
    }

    fn camera(projection: Projection, origin: DVec3, elevation: f64) -> Camera {
        let mut camera = Camera {
            projection,
            height: 40.,
            ..Camera::default()
        };
        camera.set_axes(turntable(-0.7, elevation));
        camera.eye = origin - camera.forward() * 60.;
        camera
    }

    #[test]
    fn the_map_slides_tilts_and_turns_within_its_limits() {
        let cursor = DVec2::new(240., 200.);
        for origin in [
            DVec3::ZERO,
            DVec3::new(500_000., 6_400_000., 80.),
            DVec3::splat(6.4e6),
        ] {
            for projection in [Projection::Perspective, Projection::Orthographic] {
                let start = camera(projection, origin, 0.6);
                let ground = Ground {
                    camera: start,
                    origin,
                };
                let case = format!("{projection:?} at {origin}");

                let mut map = Map::default();
                let grabbed = ground.point_at(cursor).unwrap();
                let pan = DVec2::new(-30., 25.);
                let moved = act(actions::PAN, Phase::Begin, pan, cursor + pan);
                let next = map.navigate(&start, &moved, &ground).unwrap();
                let drawn = next.project(grabbed, SIZE).unwrap().truncate();
                assert!(drawn.distance(cursor + pan) < 1e-3, "{case}: pan slips");
                assert!(
                    (next.eye.z - start.eye.z).abs() < 1e-6,
                    "{case}: pans level"
                );

                for (delta, elevation) in [
                    (DVec2::new(0., -2000.), map.min_elevation),
                    (DVec2::new(0., 2000.), FRAC_PI_2),
                ] {
                    let mut map = Map::default();
                    let tilt = act(actions::ORBIT, Phase::Begin, delta, cursor + delta);
                    let next = map.navigate(&start, &tilt, &ground).unwrap();
                    let found = map.orbit.angles(&next).1;
                    assert!((found - elevation).abs() < 1e-9, "{case}: {found}");
                    assert!(next.eye.z > origin.z, "{case}: above the ground");
                }

                let mut flat = Map::default().flat();
                let turn = DVec2::new(80., 300.);
                let turned = flat
                    .navigate(
                        &start,
                        &act(actions::ORBIT, Phase::Begin, turn, cursor),
                        &ground,
                    )
                    .unwrap();
                let (heading, elevation) = flat.orbit.angles(&turned);
                assert!((elevation - 0.6).abs() < 1e-9, "{case}: the tilt is locked");
                assert!((heading - map.orbit.angles(&start).0).abs() > 0.1);
                let north = act(actions::ROTATE_RESET, Phase::Once, DVec2::ZERO, SIZE / 2.);
                let reset = map.navigate(&turned, &north, &ground).unwrap();
                let ahead = reset.forward().truncate().normalize();
                assert!(ahead.distance(glam::DVec2::Y) < 1e-9, "{case}: north up");
            }
        }
    }

    #[test]
    fn a_map_pan_near_the_horizon_is_capped() {
        let start = camera(Projection::Perspective, DVec3::ZERO, 0.12);
        let ground = Ground {
            camera: start,
            origin: DVec3::ZERO,
        };
        let mut map = Map::default();
        let height = start.eye.z;
        let near_horizon = DVec2::new(200., 5.);
        let drag = act(
            actions::PAN,
            Phase::Begin,
            DVec2::new(0., -4.),
            near_horizon,
        );
        let next = map.navigate(&start, &drag, &ground).unwrap();
        let travel = next.eye.distance(start.eye);
        assert!(travel <= 2. * map.reach * height, "{travel}");
    }

    #[test]
    fn first_person_looks_moves_and_follows_the_ground() {
        let mut eye = Camera::default();
        eye.set_axes(turntable(0.4, -0.1));
        eye.eye = DVec3::new(500_000., 6_400_000., 3.);
        let ground = Ground {
            camera: eye,
            origin: DVec3::new(500_000., 6_400_000., 0.),
        };
        let mut walk = FirstPerson::default().walk(1.7).speed(2.);

        let look = act(
            actions::LOOK,
            Phase::Begin,
            DVec2::new(40., -10_000.),
            SIZE / 2.,
        );
        let looked = walk.navigate(&eye, &look, &ground).unwrap();
        assert_eq!(looked.eye, eye.eye, "looking keeps the eye");
        let pitch = -walk.orbit.angles(&looked).1;
        assert!(
            (pitch - walk.max_pitch).abs() < 1e-9,
            "pitch is clamped: {pitch}"
        );

        let key = |phase, axis, back| Action {
            params: ActionParams::default().axis(Some(axis)).invert(back),
            ..act(actions::MOVE, phase, DVec2::ZERO, SIZE / 2.)
        };
        assert_eq!(walk.tick(&eye, 0.1, &ground), None, "nothing held");
        for (axis, back, along) in [(2, false, 1.), (2, true, -1.), (0, false, 1.)] {
            assert_eq!(
                walk.navigate(&eye, &key(Phase::Begin, axis, back), &ground),
                None
            );
            let next = walk.tick(&eye, 0.5, &ground).unwrap();
            let [right, _, forward] = eye.basis();
            let level = |v: DVec3| v.truncate().normalize().extend(0.);
            let wanted = if axis == 2 {
                level(forward)
            } else {
                level(right)
            } * along;
            let step = (next.eye - eye.eye).truncate().extend(0.);
            assert!(step.distance(wanted) < 1e-9, "{axis} {back}: {step}");
            assert!(next.eye.z < eye.eye.z, "it settles toward eye height");
            walk.navigate(&eye, &key(Phase::End, axis, back), &ground);
        }
        assert_eq!(walk.tick(&eye, 0.1, &ground), None, "released");
        let mut hurried = key(Phase::Begin, 2, false);
        hurried.modifiers = Modifiers::SHIFT;
        walk.navigate(&eye, &hurried, &ground);
        let step = walk.tick(&eye, 0.5, &ground).unwrap().eye - eye.eye;
        assert!(
            (step.truncate().length() - 4.).abs() < 1e-9,
            "Shift: {step}"
        );
    }

    #[test]
    fn presets_name_their_controllers_and_bind_without_conflicts() {
        for (preset, controller, drag, wanted) in [
            (
                presets3d::cad(),
                "orbit",
                TriggerKind::Drag(Button::Middle),
                actions::PAN,
            ),
            (
                presets3d::blender(),
                "orbit",
                TriggerKind::Drag(Button::Middle),
                actions::ORBIT,
            ),
            (
                presets3d::map(),
                "map",
                TriggerKind::Drag(Button::Left),
                actions::PAN,
            ),
            (
                presets3d::game(),
                "first-person",
                TriggerKind::Drag(Button::Right),
                actions::LOOK,
            ),
        ] {
            let name = &preset.name;
            assert!(preset.bindings.conflicts().is_empty(), "{name}");
            assert_eq!(preset.controller.as_deref(), Some(controller), "{name}");
            let found = preset.bindings.find(&drag, Modifiers::NONE, &[]);
            assert_eq!(found.map(|b| &*b.action), Some(wanted), "{name} {drag:?}");
            let built = presets3d::controller(&preset);
            assert!(built.actions().contains(&wanted), "{name} handles {wanted}");
            let motion = TriggerKind::Motion(graphite_ui_view::MotionAxis::RotateY);
            assert!(
                preset
                    .bindings
                    .find(&motion, Modifiers::NONE, &[])
                    .is_some(),
                "{name}"
            );
        }
        assert_eq!(presets3d::all().len(), 4);
    }
}
