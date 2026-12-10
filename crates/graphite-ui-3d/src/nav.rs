//! Navigation for the 3D viewport: its [`ViewSpace`], the turntable
//! [`Orbit`] controller and the input preset it starts with.
use crate::camera::{Camera, Projection, StandardView, turntable};
use crate::viewport::Pick;
use crate::walk::{FirstPerson, Map};
use glam::{DQuat, DVec2, DVec3};
use graphite_ui::Keymap;
use graphite_ui_view::{
    Action, ActionParams, Button, CameraController, InputBindings, InputPreset, Modifiers,
    NavOptions, Phase, Pivot, Trigger, ViewQueries, ViewSpace, actions, presets,
};
use std::f64::consts::FRAC_PI_2;

/// The 3D view's types: it moves a [`Camera`] over `f64` world points.
pub struct Space3d;

impl ViewSpace for Space3d {
    type Pose = Camera;
    type Point = DVec3;
    type Pick = Pick;
    type Cx = ToolContext;
}

/// What a 3D tool reads: the camera and frame it sees, and what is under
/// the pointer.
#[derive(Clone, Debug, Default)]
pub struct ToolContext {
    pub camera: Camera,
    /// The frame size in logical pixels.
    pub size: DVec2,
    pub hover: Option<Pick>,
}

/// The ids of the 3D view's own actions, beside [`actions`].
pub mod actions3d {
    pub const VIEW_TOP: &str = "view.top";
    pub const VIEW_BOTTOM: &str = "view.bottom";
    pub const VIEW_FRONT: &str = "view.front";
    pub const VIEW_BACK: &str = "view.back";
    pub const VIEW_LEFT: &str = "view.left";
    pub const VIEW_RIGHT: &str = "view.right";
    pub const VIEW_ISOMETRIC: &str = "view.isometric";
    /// Switches between perspective and orthographic.
    pub const PROJECTION: &str = "view.projection";
}

const VIEWS: [(&str, StandardView); 7] = [
    (actions3d::VIEW_TOP, StandardView::Top),
    (actions3d::VIEW_BOTTOM, StandardView::Bottom),
    (actions3d::VIEW_FRONT, StandardView::Front),
    (actions3d::VIEW_BACK, StandardView::Back),
    (actions3d::VIEW_LEFT, StandardView::Left),
    (actions3d::VIEW_RIGHT, StandardView::Right),
    (actions3d::VIEW_ISOMETRIC, StandardView::Isometric),
];

/// The 3D presets, built on [`presets`].
pub mod presets3d {
    use super::*;

    /// Shortcuts for fit, zoom, the standard views on the number keys as a
    /// numeric keypad lays them out, and 5 for the projection.
    pub fn view_keys() -> Keymap {
        use actions3d::*;
        presets::view_keys()
            .unbind(actions::ACTUAL)
            .bind(VIEW_FRONT, "1")
            .bind(VIEW_BACK, "ctrl-1")
            .bind(VIEW_RIGHT, "3")
            .bind(VIEW_LEFT, "ctrl-3")
            .bind(VIEW_TOP, "7")
            .bind(VIEW_BOTTOM, "ctrl-7")
            .bind(VIEW_ISOMETRIC, "0")
            .bind(PROJECTION, "5")
    }

    /// The drafting preset with a mouse that has no tool to serve: left
    /// drag orbits and right drag pans as well, Ctrl middle drag zooms, a
    /// left double click centres and Shift with a touchpad orbits.
    pub fn cad() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let zoom = ActionParams::default().axis(Some(1));
        let base = presets::cad();
        let bindings = base
            .bindings
            .clone()
            .with(Trigger::drag(Button::Left), actions::ORBIT)
            .with(Trigger::drag(Button::Right), actions::PAN)
            .with_params(
                Trigger::drag(Button::Middle).with(ctrl),
                actions::ZOOM,
                zoom,
            )
            .with(Trigger::double_click(Button::Left), actions::CENTER)
            .with(
                Trigger::touch_scroll().with(Modifiers::SHIFT),
                actions::ORBIT,
            );
        InputPreset::new("cad-3d", motion(bindings, actions::ORBIT))
            .keymap(view_keys())
            .nav(base.nav)
            .input(base.input)
            .controller(ORBIT)
    }

    /// As Blender: middle drag orbits about the middle of the frame, Shift
    /// pans and Ctrl zooms; the wheel zooms to the middle too.
    pub fn blender() -> InputPreset {
        let base = presets::modeller();
        let mut nav = base.nav;
        nav.pivot = Pivot::Center;
        InputPreset::new("blender", motion(base.bindings, actions::ORBIT))
            .keymap(view_keys())
            .nav(nav)
            .input(base.input)
            .containment(base.containment)
            .controller(ORBIT)
    }

    /// As Google Earth and Cesium: left drag slides the ground and glides,
    /// middle, right or Shift or Ctrl left drag tilts and turns, the wheel
    /// zooms to the cursor and a double click zooms in twofold. N turns
    /// north up.
    pub fn map() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let glide = ActionParams::default().glide(true);
        let mut bindings = presets::map().bindings;
        for button in [Button::Left, Button::Middle, Button::Right] {
            bindings.unbind(&Trigger::drag(button));
        }
        let bindings = bindings
            .with_params(Trigger::drag(Button::Left), actions::PAN, glide)
            .with(Trigger::drag(Button::Middle), actions::ORBIT)
            .with(Trigger::drag(Button::Right), actions::ORBIT)
            .with(Trigger::drag(Button::Left).with(ctrl), actions::ORBIT)
            .with(
                Trigger::drag(Button::Left).with(Modifiers::SHIFT),
                actions::ORBIT,
            )
            .with(
                Trigger::touch_scroll().with(Modifiers::SHIFT),
                actions::ORBIT,
            );
        let base = presets::map();
        InputPreset::new("map-3d", motion(bindings, actions::ORBIT))
            .keymap(view_keys().bind(actions::ROTATE_RESET, "n"))
            .nav(base.nav)
            .input(base.input)
            .containment(base.containment)
            .controller(MAP)
    }

    /// As Unity and Unreal fly-through: right drag looks, W, A, S and D
    /// move, Q and E go down and up, middle drag pans, Alt left drag
    /// orbits and the wheel moves toward the cursor.
    pub fn game() -> InputPreset {
        let ctrl = Modifiers::SECONDARY;
        let key = |id: &'static str, axis: usize, back: bool| {
            let params = ActionParams::default().axis(Some(axis)).invert(back);
            (Trigger::key(id), params)
        };
        let mut bindings = InputBindings::new()
            .with(Trigger::drag(Button::Right), actions::LOOK)
            .with(Trigger::drag(Button::Middle), actions::PAN)
            .with(
                Trigger::drag(Button::Left).with(Modifiers::ALT),
                actions::ORBIT,
            )
            .with(Trigger::wheel(), actions::ZOOM)
            .with(Trigger::touch_scroll(), actions::PAN)
            .with(Trigger::touch_scroll().with(ctrl), actions::ZOOM)
            .with(Trigger::pinch(), actions::ZOOM)
            .with(Trigger::click(Button::Left), actions::SELECT)
            .with(Trigger::click(Button::Left).with(ctrl), actions::SELECT)
            .with(
                Trigger::click(Button::Left).with(Modifiers::SHIFT),
                actions::SELECT,
            )
            .with(Trigger::click(Button::Right), actions::CONTEXT)
            .with(Trigger::double_click(Button::Left), actions::CENTER);
        for (trigger, params) in [
            key("w", 2, false),
            key("s", 2, true),
            key("d", 0, false),
            key("a", 0, true),
            key("e", 1, false),
            key("q", 1, true),
        ] {
            bindings = bindings.with_params(trigger, actions::MOVE, params);
        }
        let base = presets::cad();
        InputPreset::new("game", motion(bindings, actions::LOOK))
            .keymap(view_keys())
            .nav(base.nav)
            .input(base.input)
            .controller(FIRST_PERSON)
    }

    /// `bindings` with a six-axis motion device: pushing pans and zooms,
    /// twisting and tilting runs `turn` (orbit or look), and device button
    /// 0 fits. Axis values are read as pixels of drag.
    pub fn motion(mut bindings: InputBindings, turn: &'static str) -> InputBindings {
        use graphite_ui_view::MotionAxis::*;
        for axis in graphite_ui_view::MotionAxis::ALL {
            bindings.unbind(&Trigger::motion(axis));
        }
        let on = |axis: usize| ActionParams::default().axis(Some(axis));
        bindings
            .with_params(Trigger::motion(TranslateX), actions::PAN, on(0))
            .with_params(Trigger::motion(TranslateY), actions::PAN, on(1))
            .with(Trigger::motion(TranslateZ), actions::ZOOM)
            .with_params(Trigger::motion(RotateY), turn, on(0))
            .with_params(Trigger::motion(RotateX), turn, on(1))
            .with(Trigger::click(Button::Device(0)), actions::FIT)
    }

    /// The 3D presets: CAD (the default), Blender, map and game.
    pub fn all() -> Vec<InputPreset> {
        vec![cad(), blender(), map(), game()]
    }

    /// Names of the built-in controllers, for `InputPreset::controller`.
    pub const ORBIT: &str = "orbit";
    pub const MAP: &str = "map";
    pub const FIRST_PERSON: &str = "first-person";

    /// The controller `preset` names, with its navigation options; [`Orbit`]
    /// for none or a name it does not know.
    pub fn controller(preset: &InputPreset) -> Box<dyn CameraController<Space3d>> {
        let orbit = Orbit::new(preset.nav);
        match preset.controller.as_deref() {
            Some(MAP) => Box::new(Map::new(orbit)),
            Some(FIRST_PERSON) => Box::new(FirstPerson::new(orbit)),
            _ => Box::new(orbit),
        }
    }
}

/// A turntable about an up axis: orbit, pan and zoom keep the point under
/// the cursor where it is, and the views and fit turn and frame the scene.
#[derive(Clone, Debug)]
pub struct Orbit {
    pub options: NavOptions,
    /// The world's up; the turntable keeps the camera's right level to it.
    pub up: DVec3,
    /// The point the camera turns about, kept between gestures.
    pivot: Option<DVec3>,
    /// The depth a pan holds under the cursor.
    grab: Option<f64>,
}

impl Default for Orbit {
    fn default() -> Self {
        Self::new(NavOptions::default())
    }
}

impl Orbit {
    pub fn new(options: NavOptions) -> Self {
        Self {
            options,
            up: DVec3::Z,
            pivot: None,
            grab: None,
        }
    }
    pub fn up(mut self, up: DVec3) -> Self {
        self.up = up.normalize_or(DVec3::Z);
        self
    }
    /// The point the last orbit or centre turned about.
    pub fn pivot(&self) -> Option<DVec3> {
        self.pivot
    }

    /// Turns the controller's frame, with +Z up, into the world.
    fn frame(&self) -> DQuat {
        DQuat::from_rotation_arc(DVec3::Z, self.up)
    }
    /// Heading and elevation of `camera` about the up axis.
    pub fn angles(&self, camera: &Camera) -> (f64, f64) {
        let inverse = self.frame().inverse();
        let [right, _, forward] = camera.basis().map(|axis| inverse * axis);
        let heading = (-right.x).atan2(right.y);
        (heading, (-forward.z).clamp(-1., 1.).asin())
    }
    pub(crate) fn axes(&self, heading: f64, elevation: f64) -> [DVec3; 3] {
        let frame = self.frame();
        turntable(heading, elevation.clamp(-FRAC_PI_2, FRAC_PI_2)).map(|axis| frame * axis)
    }

    /// What an action at `screen` turns or zooms about: the surface there,
    /// the selection, the last pivot, or the scene's middle depth under the
    /// cursor.
    pub(crate) fn anchor(
        &self,
        camera: &Camera,
        screen: DVec2,
        view: &dyn ViewQueries<Space3d>,
    ) -> DVec3 {
        let size = view.size();
        let at = match self.options.pivot {
            Pivot::Center => size / 2.,
            _ => screen,
        };
        let drawn = || view.point_at(at);
        let selected = || view.selection_center();
        let found = match self.options.pivot {
            Pivot::Selection => selected().or_else(drawn),
            _ => drawn(),
        };
        found.unwrap_or_else(|| {
            let depth = self
                .pivot
                .or_else(|| view.bounds().map(|[low, high]| (low + high) / 2.))
                .map(|point| camera.depth(point))
                .filter(|depth| *depth > 0.)
                .unwrap_or(1.);
            camera.unproject(at, depth, size)
        })
    }

    /// The heading and elevation a drag of `delta` pixels turns to.
    pub(crate) fn turned(&self, camera: &Camera, delta: DVec2) -> (f64, f64) {
        let (heading, elevation) = self.angles(camera);
        let turn = self.options.radians_per_pixel;
        (heading - delta.x * turn, elevation + delta.y * turn)
    }

    /// Turns to `heading` and `elevation` about `pivot`, which stays on its pixel.
    pub(crate) fn orbit_to(
        &self,
        camera: &Camera,
        pivot: DVec3,
        heading: f64,
        elevation: f64,
    ) -> Camera {
        let mut next = *camera;
        next.set_axes(self.axes(heading, elevation));
        let rotation = next.orientation * camera.orientation.inverse();
        next.eye = pivot + rotation * (camera.eye - pivot);
        next
    }

    /// Moves toward `anchor` by `factor`, keeping it on its pixel.
    pub(crate) fn zoom(camera: &Camera, anchor: DVec3, factor: f64) -> Camera {
        let mut next = *camera;
        let offset = anchor - camera.eye;
        match camera.projection {
            Projection::Perspective => next.eye = anchor - offset / factor,
            Projection::Orthographic => {
                let forward = camera.forward();
                let across = offset - forward * offset.dot(forward);
                next.eye += across * (1. - 1. / factor);
                next.height /= factor;
            }
        }
        next
    }

    pub(crate) fn pan(camera: &Camera, delta: DVec2, depth: f64, size: DVec2) -> Camera {
        let [right, up, _] = camera.basis();
        let per_pixel = camera.pixels_per_unit(depth, size).recip();
        let mut next = *camera;
        next.eye -= (right * delta.x - up * delta.y) * per_pixel;
        next
    }

    /// Turns to `axes` about the point in the middle of the frame.
    fn turn_to(
        &self,
        camera: &Camera,
        axes: [DVec3; 3],
        view: &dyn ViewQueries<Space3d>,
    ) -> Camera {
        let size = view.size();
        let target = self.anchor(camera, size / 2., view);
        let distance = camera.depth(target);
        let mut next = *camera;
        next.set_axes(axes);
        next.eye = target - next.forward() * distance;
        next
    }

    fn toggle_projection(camera: &Camera, target: DVec3) -> Camera {
        let mut next = *camera;
        let depth = camera.depth(target).max(f64::MIN_POSITIVE);
        match camera.projection {
            Projection::Perspective => {
                next.projection = Projection::Orthographic;
                next.height = camera.height_at(depth);
            }
            Projection::Orthographic => {
                next.projection = Projection::Perspective;
                let distance = camera.height / camera.height_at(1.);
                next.eye = target - camera.forward() * distance;
            }
        }
        next
    }
}

impl CameraController<Space3d> for Orbit {
    fn actions(&self) -> &[&str] {
        use actions3d::*;
        &[
            actions::PAN,
            actions::ZOOM,
            actions::ORBIT,
            actions::FIT,
            actions::CENTER,
            actions::PIVOT,
            actions::ZOOM_IN,
            actions::ZOOM_OUT,
            VIEW_TOP,
            VIEW_BOTTOM,
            VIEW_FRONT,
            VIEW_BACK,
            VIEW_LEFT,
            VIEW_RIGHT,
            VIEW_ISOMETRIC,
            PROJECTION,
        ]
    }

    fn navigate(
        &mut self,
        camera: &Camera,
        action: &Action,
        view: &dyn ViewQueries<Space3d>,
    ) -> Option<Camera> {
        if matches!(action.phase, Phase::End | Phase::Cancel) {
            self.grab = None;
            return None;
        }
        let begins = matches!(action.phase, Phase::Begin | Phase::Once);
        let size = view.size();
        let next = match &*action.id {
            actions::ORBIT => {
                if begins || self.pivot.is_none() {
                    let start = action.position - action.delta;
                    self.pivot = Some(self.anchor(camera, start, view));
                }
                let (heading, elevation) = self.turned(camera, drag(action));
                self.orbit_to(camera, self.pivot?, heading, elevation)
            }
            actions::PAN => {
                if begins || self.grab.is_none() {
                    let start = action.position - action.delta;
                    let depth = camera.depth(self.anchor(camera, start, view));
                    self.grab = Some(depth);
                }
                Self::pan(camera, drag(action), self.grab?, size)
            }
            actions::ZOOM => {
                let anchor = self.anchor(camera, action.position, view);
                Self::zoom(camera, anchor, action.params.step.powf(action.amount))
            }
            actions::ZOOM_IN | actions::ZOOM_OUT => {
                let step = self.options.zoom_step;
                let factor = if &*action.id == actions::ZOOM_IN {
                    step
                } else {
                    step.recip()
                };
                Self::zoom(camera, self.anchor(camera, size / 2., view), factor)
            }
            actions::PIVOT => {
                self.pivot = Some(view.point_at(action.position)?);
                return None;
            }
            actions::CENTER => {
                let point = view.point_at(action.position)?;
                self.pivot = Some(point);
                let mut next = *camera;
                next.eye += point - camera.unproject(size / 2., camera.depth(point), size);
                next
            }
            actions::FIT => {
                let [low, high] = view.bounds()?;
                let mut next = *camera;
                next.fit((low + high) / 2., low.distance(high) / 2., size);
                self.pivot = Some((low + high) / 2.);
                next
            }
            actions3d::PROJECTION => {
                Self::toggle_projection(camera, self.anchor(camera, size / 2., view))
            }
            id => {
                let (_, standard) = VIEWS.iter().find(|(name, _)| *name == id)?;
                let (heading, elevation) = standard.angles();
                self.turn_to(camera, self.axes(heading, elevation), view)
            }
        };
        next.eye.is_finite().then_some(next)
    }

    fn pivot(&self) -> Option<DVec3> {
        self.pivot
    }
}

/// A drag's pixels, or for motion input, which has none, its amount on the
/// binding's screen axis.
pub(crate) fn drag(action: &Action) -> DVec2 {
    match (action.delta, action.params.axis) {
        (delta, _) if delta != DVec2::ZERO => delta,
        (_, Some(1)) => DVec2::new(0., action.amount),
        _ => DVec2::new(action.amount, 0.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: DVec2 = DVec2::new(400., 300.);

    /// A floor at z = 0 seen from wherever, bounded by ±10 around `origin`.
    struct Floor {
        camera: Camera,
        origin: DVec3,
    }

    impl ViewQueries<Space3d> for Floor {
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
                self.origin - DVec3::splat(10.),
                self.origin + DVec3::splat(10.),
            ])
        }
    }

    fn act(id: &'static str, phase: Phase, delta: DVec2, amount: f64, position: DVec2) -> Action {
        Action {
            id: id.into(),
            phase,
            delta,
            amount,
            position,
            modifiers: Modifiers::NONE,
            device: None,
            params: ActionParams::default(),
        }
    }

    fn camera(projection: Projection, origin: DVec3) -> Camera {
        let mut camera = Camera {
            projection,
            ..Camera::default()
        };
        camera.set_axes(turntable(-0.7, 0.6));
        camera.eye = origin - camera.forward() * 30.;
        camera.height = 20.;
        camera
    }

    /// Where the floor point under `at` is drawn after the move.
    fn held(before: &Camera, after: &Camera, at: DVec2, origin: DVec3) -> f64 {
        let floor = Floor {
            camera: *before,
            origin,
        };
        let point = floor.point_at(at).expect("floor under the cursor");
        let moved = after.project(point, SIZE).expect("still in view");
        moved.truncate().distance(at)
    }

    #[test]
    fn gestures_keep_the_point_under_the_cursor_at_any_magnitude() {
        let cursor = DVec2::new(260., 190.);
        let pan = DVec2::new(-35., 22.);
        for origin in [
            DVec3::ZERO,
            DVec3::new(500_000., 6_400_000., 120.),
            DVec3::splat(6.4e6),
        ] {
            for projection in [Projection::Perspective, Projection::Orthographic] {
                let start = camera(projection, origin);
                let floor = Floor {
                    camera: start,
                    origin,
                };
                let case = format!("{projection:?} at {origin}");
                for (action, slip_at) in [
                    (
                        act(actions::ZOOM, Phase::Once, DVec2::ZERO, 3., cursor),
                        cursor,
                    ),
                    (
                        act(actions::ZOOM, Phase::Once, DVec2::ZERO, -2., cursor),
                        cursor,
                    ),
                    (
                        act(actions::PAN, Phase::Begin, pan, 0., cursor + pan),
                        cursor,
                    ),
                ] {
                    let mut orbit = Orbit::default();
                    let next = orbit.navigate(&start, &action, &floor).expect("moved");
                    let slip = held(&start, &next, slip_at, origin)
                        - if &*action.id == actions::PAN {
                            pan.length()
                        } else {
                            0.
                        };
                    assert!(slip.abs() < 1e-3, "{case} {}: {slip} px", action.id);
                }

                let mut orbit = Orbit::default();
                let begin = act(
                    actions::ORBIT,
                    Phase::Begin,
                    DVec2::new(40., -25.),
                    0.,
                    cursor,
                );
                let pivot = floor.point_at(cursor - begin.delta).expect("floor");
                let turned = orbit.navigate(&start, &begin, &floor).expect("orbits");
                let update = act(
                    actions::ORBIT,
                    Phase::Update,
                    DVec2::new(15., 60.),
                    0.,
                    cursor,
                );
                let turned = orbit.navigate(&turned, &update, &floor).expect("orbits");
                let (heading, elevation) = orbit.angles(&start);
                let (after_heading, after_elevation) = orbit.angles(&turned);
                let rate = orbit.options.radians_per_pixel;
                assert!(
                    (after_heading - (heading - 55. * rate)).abs() < 1e-9,
                    "{case}"
                );
                assert!(
                    (after_elevation - (elevation + 35. * rate)).abs() < 1e-9,
                    "{case}"
                );
                assert_eq!(orbit.pivot(), Some(pivot), "{case}");
                let screen =
                    |camera: &Camera| camera.project(pivot, SIZE).expect("in view").truncate();
                let drift = screen(&turned).distance(screen(&start));
                assert!(drift < 1e-3, "{case}: the pivot moved {drift} px");
                let right = turned.basis()[0];
                assert!(right.z.abs() < 1e-12, "{case}: the horizon tilted");
            }
        }
    }

    #[test]
    fn views_fit_centre_and_projection_frame_the_scene() {
        let origin = DVec3::new(500_000., 6_400_000., 0.);
        let start = camera(Projection::Perspective, origin);
        let floor = Floor {
            camera: start,
            origin,
        };
        let mut orbit = Orbit::default();
        let middle = SIZE / 2.;
        let once = |id| act(id, Phase::Once, DVec2::ZERO, 1., middle);

        let top = orbit
            .navigate(&start, &once(actions3d::VIEW_TOP), &floor)
            .unwrap();
        assert!(top.forward().distance(DVec3::NEG_Z) < 1e-12);
        let target = floor.point_at(middle).unwrap();
        assert!(
            top.depth(target) - start.depth(target) < 1e-6,
            "the distance is kept"
        );

        let fitted = orbit.navigate(&top, &once(actions::FIT), &floor).unwrap();
        let centre = fitted.project(origin, SIZE).unwrap().truncate();
        assert!(centre.distance(middle) < 1e-6, "fit centres the bounds");
        for corner in [DVec3::new(-10., -10., 10.), DVec3::splat(10.)] {
            let at = fitted.project(origin + corner, SIZE).unwrap();
            assert!(at.x >= 0. && at.y >= 0. && at.x <= SIZE.x && at.y <= SIZE.y);
        }

        let click = DVec2::new(100., 80.);
        let centred = orbit
            .navigate(
                &start,
                &act(actions::CENTER, Phase::Once, DVec2::ZERO, 1., click),
                &floor,
            )
            .unwrap();
        let point = floor.point_at(click).unwrap();
        assert!(
            centred
                .project(point, SIZE)
                .unwrap()
                .truncate()
                .distance(middle)
                < 1e-6
        );
        assert_eq!(orbit.pivot(), Some(point));

        let flat = orbit
            .navigate(&start, &once(actions3d::PROJECTION), &floor)
            .unwrap();
        assert_eq!(flat.projection, Projection::Orthographic);
        let back = orbit
            .navigate(&flat, &once(actions3d::PROJECTION), &floor)
            .unwrap();
        let scale = |camera: &Camera| camera.pixels_per_unit(camera.depth(target), SIZE);
        for camera in [flat, back] {
            assert!(
                (scale(&camera) / scale(&start) - 1.).abs() < 1e-9,
                "the scale is kept"
            );
        }
    }

    #[test]
    fn the_cad_preset_orbits_pans_and_zooms_without_conflicts() {
        let preset = presets3d::cad();
        assert!(
            preset.bindings.conflicts().is_empty(),
            "{:?}",
            preset.bindings.conflicts()
        );
        use graphite_ui_view::TriggerKind;
        for (kind, modifiers, expected) in [
            (
                TriggerKind::Drag(Button::Middle),
                Modifiers::NONE,
                actions::PAN,
            ),
            (
                TriggerKind::Drag(Button::Middle),
                Modifiers::SHIFT,
                actions::ORBIT,
            ),
            (
                TriggerKind::Drag(Button::Left),
                Modifiers::NONE,
                actions::ORBIT,
            ),
            (
                TriggerKind::Drag(Button::Right),
                Modifiers::NONE,
                actions::PAN,
            ),
            (
                TriggerKind::Drag(Button::Middle),
                Modifiers::SECONDARY,
                actions::ZOOM,
            ),
            (
                TriggerKind::DoubleClick(Button::Left),
                Modifiers::NONE,
                actions::CENTER,
            ),
        ] {
            let found = preset.bindings.find(&kind, modifiers, &[]);
            assert_eq!(
                found.map(|b| &*b.action),
                Some(expected),
                "{kind:?} {modifiers:?}"
            );
        }
        assert!(
            preset
                .keymap
                .get(actions::ACTUAL)
                .unwrap_or_default()
                .is_empty()
        );
    }
}
