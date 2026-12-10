use crate::preset::{NavOptions, Pivot, actions};
use crate::router::{Action, Phase};
use crate::space::{ViewQueries, ViewSpace};
use glam::{DVec2, DVec3};
use std::collections::VecDeque;

/// Turns actions into a proposed pose; the view corrects it with its own
/// constraints and applies it. Swapping controllers keeps the current pose.
pub trait CameraController<S: ViewSpace> {
    /// The action ids it understands; the view ignores the rest for it.
    fn actions(&self) -> &[&str];
    fn navigate(
        &mut self,
        pose: &S::Pose,
        action: &Action,
        view: &dyn ViewQueries<S>,
    ) -> Option<S::Pose>;
    /// Moves on by `dt` seconds while something it holds, such as a key,
    /// keeps it going; the view calls it every frame and keeps drawing
    /// while it returns a pose.
    fn tick(&mut self, _pose: &S::Pose, _dt: f64, _view: &dyn ViewQueries<S>) -> Option<S::Pose> {
        None
    }
    /// The point it turns about, for a marker while orbiting.
    fn pivot(&self) -> Option<S::Point> {
        None
    }
}

/// A pose that can be eased between.
pub trait Interpolate: Clone {
    fn lerp(&self, to: &Self, t: f64) -> Self;
}

impl Interpolate for f64 {
    fn lerp(&self, to: &Self, t: f64) -> Self {
        self + (to - self) * t
    }
}

impl Interpolate for DVec2 {
    fn lerp(&self, to: &Self, t: f64) -> Self {
        DVec2::lerp(*self, *to, t)
    }
}

impl Interpolate for DVec3 {
    fn lerp(&self, to: &Self, t: f64) -> Self {
        DVec3::lerp(*self, *to, t)
    }
}

/// An easing curve over 0..=1.
pub type Easing = fn(f64) -> f64;

pub mod easing {
    pub fn linear(t: f64) -> f64 {
        t
    }
    pub fn ease_out_cubic(t: f64) -> f64 {
        1. - (1. - t).powi(3)
    }
    pub fn ease_in_out_cubic(t: f64) -> f64 {
        if t < 0.5 {
            4. * t * t * t
        } else {
            1. - (-2. * t + 2.).powi(3) / 2.
        }
    }
}

/// Eases one pose to another; the view drops it on any input.
#[derive(Clone, Debug)]
pub struct Transition<P> {
    from: P,
    to: P,
    start: f64,
    seconds: f64,
    easing: Easing,
}

impl<P: Interpolate> Transition<P> {
    /// Starts at `now`, in seconds; zero `ms` arrives at once.
    pub fn new(from: P, to: P, now: f64, ms: f64, easing: Easing) -> Self {
        Self {
            from,
            to,
            start: now,
            seconds: ms.max(0.) / 1e3,
            easing,
        }
    }
    pub fn sample(&self, now: f64) -> P {
        if self.done(now) {
            return self.to.clone();
        }
        let t = ((now - self.start) / self.seconds).clamp(0., 1.);
        self.from.lerp(&self.to, (self.easing)(t))
    }
    pub fn done(&self, now: f64) -> bool {
        now - self.start >= self.seconds
    }
    pub fn target(&self) -> &P {
        &self.to
    }
}

/// Drag velocity carried past release where a binding asks for glide.
#[derive(Clone, Debug, Default)]
pub struct Inertia {
    samples: VecDeque<(f64, DVec2)>,
    velocity: DVec2,
}

impl Inertia {
    /// Seconds of drag history that set the release velocity.
    const WINDOW: f64 = 0.1;

    pub fn track(&mut self, now: f64, delta: DVec2) {
        self.velocity = DVec2::ZERO;
        self.samples.push_back((now, delta));
        while self
            .samples
            .front()
            .is_some_and(|(t, _)| now - t > Self::WINDOW)
        {
            self.samples.pop_front();
        }
    }
    /// Ends a drag at `now`; `true` when it glides.
    pub fn release(&mut self, now: f64, options: &NavOptions) -> bool {
        let recent = self.samples.iter().filter(|(t, _)| now - t <= Self::WINDOW);
        let moved: DVec2 = recent.map(|(_, d)| *d).sum();
        let span = self
            .samples
            .front()
            .map_or(0., |(t, _)| (now - t).max(1. / 120.));
        self.samples.clear();
        self.velocity = if span > 0. { moved / span } else { DVec2::ZERO };
        if self.velocity.length() < options.glide_min_speed {
            self.velocity = DVec2::ZERO;
        }
        self.is_gliding()
    }
    /// The pixels to move over `dt` seconds, or `None` once stopped.
    pub fn step(&mut self, dt: f64, options: &NavOptions) -> Option<DVec2> {
        if !self.is_gliding() {
            return None;
        }
        let delta = self.velocity * dt;
        self.velocity *= options.glide_decay.clamp(0., 1.).powf(dt);
        if self.velocity.length() < options.glide_min_speed {
            self.velocity = DVec2::ZERO;
        }
        Some(delta)
    }
    pub fn stop(&mut self) {
        self.samples.clear();
        self.velocity = DVec2::ZERO;
    }
    pub fn is_gliding(&self) -> bool {
        self.velocity != DVec2::ZERO
    }
}

/// A 2D pose: the world point at the frame's centre, pixels per world unit
/// along x, the y axis's scale relative to it and a rotation in screen space.
/// `y_up` suits maps, plots and drawings; diagrams and pictures run down.
/// `aspect` stays 1 for drawings and maps; plots and timelines zoom their
/// axes apart.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct View2d {
    pub center: DVec2,
    pub scale: f64,
    pub rotation: f64,
    pub y_up: bool,
    pub aspect: f64,
}

impl Default for View2d {
    fn default() -> Self {
        Self {
            center: DVec2::ZERO,
            scale: 1.,
            rotation: 0.,
            y_up: false,
            aspect: 1.,
        }
    }
}

impl View2d {
    fn flip(&self, v: DVec2) -> DVec2 {
        if self.y_up { DVec2::new(v.x, -v.y) } else { v }
    }
    /// Pixels per world unit along each axis.
    pub fn axis_scale(&self) -> DVec2 {
        DVec2::new(self.scale, self.scale * self.aspect)
    }
    /// The view's rotation as seen on screen, y down.
    pub fn screen_turn(&self) -> f64 {
        if self.y_up {
            -self.rotation
        } else {
            self.rotation
        }
    }
    pub fn to_screen(&self, world: DVec2, size: DVec2) -> DVec2 {
        let scaled = (world - self.center) * self.axis_scale();
        size / 2. + self.flip(DVec2::from_angle(self.rotation).rotate(scaled))
    }
    pub fn to_world(&self, screen: DVec2, size: DVec2) -> DVec2 {
        let turned = DVec2::from_angle(-self.rotation).rotate(self.flip(screen - size / 2.));
        self.center + turned / self.axis_scale()
    }
    /// Moves the content by `pixels`.
    pub fn pan(&mut self, pixels: DVec2) {
        let turned = DVec2::from_angle(-self.rotation).rotate(self.flip(pixels));
        self.center -= turned / self.axis_scale();
    }
    /// Scales by `factor`, keeping the world point under `anchor` where it is.
    pub fn zoom_about(&mut self, factor: f64, anchor: DVec2, size: DVec2, options: &NavOptions) {
        let world = self.to_world(anchor, size);
        self.scale = (self.scale * factor).clamp(options.min_scale, options.max_scale);
        self.center += world - self.to_world(anchor, size);
    }
    /// Scales each axis by its own factor about `anchor`, as plots zoom.
    pub fn zoom_axes_about(
        &mut self,
        factor: DVec2,
        anchor: DVec2,
        size: DVec2,
        options: &NavOptions,
    ) {
        let world = self.to_world(anchor, size);
        let y = self.scale * self.aspect * factor.y;
        self.scale = (self.scale * factor.x).clamp(options.min_scale, options.max_scale);
        self.aspect = y.clamp(options.min_scale, options.max_scale) / self.scale;
        self.center += world - self.to_world(anchor, size);
    }
    pub fn rotate_about(&mut self, radians: f64, anchor: DVec2, size: DVec2) {
        let world = self.to_world(anchor, size);
        self.rotation += radians;
        self.center += world - self.to_world(anchor, size);
    }
    /// Shows `bounds` whole, `margin` pixels inside the frame, keeping the aspect.
    pub fn fit(&mut self, bounds: [DVec2; 2], size: DVec2, options: &NavOptions) {
        let extent = (bounds[1] - bounds[0]).abs().max(DVec2::splat(1e-12));
        let room = (size - 2. * options.fit_margin).max(DVec2::ONE);
        self.center = (bounds[0] + bounds[1]) / 2.;
        self.rotation = 0.;
        self.scale = (room / (extent * DVec2::new(1., self.aspect)))
            .min_element()
            .clamp(options.min_scale, options.max_scale);
    }
}

impl Interpolate for View2d {
    fn lerp(&self, to: &Self, t: f64) -> Self {
        Self {
            center: self.center.lerp(to.center, t),
            scale: (self.scale.ln() + (to.scale.ln() - self.scale.ln()) * t).exp(),
            rotation: self.rotation.lerp(&to.rotation, t),
            y_up: to.y_up,
            aspect: (self.aspect.ln() + (to.aspect.ln() - self.aspect.ln()) * t).exp(),
        }
    }
}

/// The default 2D controller: pan, zoom about the pivot, rotate, fit and centre.
#[derive(Clone, Debug, Default)]
pub struct PanZoom2d {
    pub options: NavOptions,
}

impl PanZoom2d {
    pub fn new(options: NavOptions) -> Self {
        Self { options }
    }
}

impl<S: ViewSpace<Pose = View2d, Point = DVec2>> CameraController<S> for PanZoom2d {
    fn actions(&self) -> &[&str] {
        &[
            actions::PAN,
            actions::ZOOM,
            actions::ZOOM_X,
            actions::ZOOM_Y,
            actions::ROTATE,
            actions::FIT,
            actions::CENTER,
            actions::ZOOM_IN,
            actions::ZOOM_OUT,
            actions::ACTUAL,
            actions::ROTATE_LEFT,
            actions::ROTATE_RIGHT,
            actions::ROTATE_RESET,
            actions::PAN_LEFT,
            actions::PAN_RIGHT,
            actions::PAN_UP,
            actions::PAN_DOWN,
        ]
    }

    fn navigate(
        &mut self,
        pose: &View2d,
        action: &Action,
        view: &dyn ViewQueries<S>,
    ) -> Option<View2d> {
        if matches!(action.phase, Phase::End | Phase::Cancel) {
            return None;
        }
        let (size, options) = (view.size(), &self.options);
        let pivot = match options.pivot {
            Pivot::Cursor => action.position,
            Pivot::Center => size / 2.,
            Pivot::Selection => view
                .selection_center()
                .map_or(size / 2., |c| pose.to_screen(c, size)),
        };
        let mut next = *pose;
        match &*action.id {
            actions::PAN => next.pan(action.delta),
            actions::ZOOM => {
                next.zoom_about(action.params.step.powf(action.amount), pivot, size, options)
            }
            actions::ZOOM_X | actions::ZOOM_Y => {
                let factor = action.params.step.powf(action.amount);
                let factor = if &*action.id == actions::ZOOM_X {
                    DVec2::new(factor, 1.)
                } else {
                    DVec2::new(1., factor)
                };
                next.zoom_axes_about(factor, pivot, size, options)
            }
            actions::ZOOM_IN => next.zoom_about(options.zoom_step, size / 2., size, options),
            actions::ZOOM_OUT => next.zoom_about(1. / options.zoom_step, size / 2., size, options),
            actions::ACTUAL => next.zoom_about(1. / pose.scale, size / 2., size, options),
            actions::ROTATE => {
                // Away from the centre the view turns with the pointer;
                // near it, by the horizontal distance dragged.
                let centre = size / 2.;
                let (from, to) = (
                    action.position - action.delta - centre,
                    action.position - centre,
                );
                let swept = if from.length().min(to.length()) > 16. {
                    from.angle_to(to)
                } else {
                    action.delta.x * options.radians_per_pixel
                };
                next.rotate_about(if pose.y_up { -swept } else { swept }, centre, size)
            }
            actions::ROTATE_LEFT | actions::ROTATE_RIGHT => {
                let sign = if &*action.id == actions::ROTATE_LEFT {
                    -1.
                } else {
                    1.
                };
                let sign = if pose.y_up { -sign } else { sign };
                next.rotate_about(sign * options.rotate_step, size / 2., size)
            }
            actions::ROTATE_RESET => next.rotate_about(-pose.rotation, size / 2., size),
            actions::PAN_LEFT | actions::PAN_RIGHT | actions::PAN_UP | actions::PAN_DOWN => {
                let step = options.pan_step;
                next.pan(match &*action.id {
                    actions::PAN_LEFT => DVec2::new(step, 0.),
                    actions::PAN_RIGHT => DVec2::new(-step, 0.),
                    actions::PAN_UP => DVec2::new(0., step),
                    _ => DVec2::new(0., -step),
                })
            }
            actions::FIT => next.fit(view.bounds()?, size, options),
            actions::CENTER => next.center = view.point_at(action.position)?,
            _ => return None,
        }
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{ActionParams, Modifiers};

    struct Flat;
    impl ViewSpace for Flat {
        type Pose = View2d;
        type Point = DVec2;
        type Pick = usize;
        type Cx = ();
    }
    struct Frame;
    impl ViewQueries<Flat> for Frame {
        fn size(&self) -> DVec2 {
            DVec2::new(200., 100.)
        }
        fn bounds(&self) -> Option<[DVec2; 2]> {
            Some([DVec2::new(-10., -5.), DVec2::new(10., 5.)])
        }
        fn point_at(&self, screen: DVec2) -> Option<DVec2> {
            Some(screen)
        }
    }

    fn act(id: &'static str, delta: DVec2, amount: f64, position: DVec2) -> Action {
        Action {
            id: id.into(),
            phase: Phase::Once,
            delta,
            amount,
            position,
            modifiers: Modifiers::NONE,
            device: None,
            params: ActionParams::default().step(2.),
        }
    }

    #[test]
    fn the_point_under_the_cursor_stays_put() {
        let size = Frame.size();
        for (y_up, rotation, aspect) in [
            (false, 0., 1.),
            (false, 0.7, 1.),
            (true, 0., 1.),
            (true, 0.7, 1.),
            (false, 0.7, 0.25),
            (true, -1.2, 3.),
        ] {
            let pose = View2d {
                center: DVec2::new(3., 4.),
                scale: 2.,
                rotation,
                y_up,
                aspect,
            };
            let cursor = DVec2::new(150., 20.);
            let before = pose.to_world(cursor, size);
            assert!((pose.to_screen(before, size) - cursor).length() < 1e-9);
            let zoom = act(actions::ZOOM, DVec2::ZERO, 1., cursor);
            let next =
                CameraController::<Flat>::navigate(&mut PanZoom2d::default(), &pose, &zoom, &Frame)
                    .unwrap();
            assert!((next.to_world(cursor, size) - before).length() < 1e-9);
            assert!((next.scale - 4.).abs() < 1e-12);
            let mut plot = pose;
            plot.zoom_axes_about(DVec2::new(1., 3.), cursor, size, &NavOptions::default());
            assert!((plot.to_world(cursor, size) - before).length() < 1e-9);
            assert!((plot.aspect - 3. * aspect).abs() < 1e-12);
        }
    }

    #[test]
    fn actions_move_the_pose() {
        let mut controller = PanZoom2d::default();
        let pose = View2d::default();
        let mut center = |id, delta, amount| {
            let next = CameraController::<Flat>::navigate(
                &mut controller,
                &pose,
                &act(id, delta, amount, DVec2::ZERO),
                &Frame,
            );
            next.map(|p| (p.center, (p.scale * 1e6).round() / 1e6))
        };
        for (id, delta, amount, expected) in [
            (
                actions::PAN,
                DVec2::new(10., -4.),
                0.,
                Some((DVec2::new(-10., 4.), 1.)),
            ),
            (actions::FIT, DVec2::ZERO, 0., Some((DVec2::ZERO, 6.8))),
            (actions::ZOOM_IN, DVec2::ZERO, 0., Some((DVec2::ZERO, 1.25))),
            (
                actions::PAN_RIGHT,
                DVec2::ZERO,
                0.,
                Some((DVec2::new(80., 0.), 1.)),
            ),
            ("app.other", DVec2::ZERO, 0., None),
        ] {
            assert_eq!(center(id, delta, amount), expected, "{id}");
        }
    }

    #[test]
    fn rotation_follows_the_pointer_and_steps() {
        let size = Frame.size();
        let quarter = std::f64::consts::FRAC_PI_2;
        let step = NavOptions::default().rotate_step;
        let mut controller = PanZoom2d::default();
        for (y_up, id, position, delta, turned) in [
            // A quarter turn about the centre (100, 50), clockwise on screen.
            (
                false,
                actions::ROTATE,
                DVec2::new(100., 90.),
                DVec2::new(-40., 40.),
                quarter,
            ),
            (
                true,
                actions::ROTATE,
                DVec2::new(100., 90.),
                DVec2::new(-40., 40.),
                -quarter,
            ),
            (
                false,
                actions::ROTATE,
                DVec2::new(102., 50.),
                DVec2::new(4., 0.),
                0.02,
            ),
            (false, actions::ROTATE_RIGHT, DVec2::ZERO, DVec2::ZERO, step),
            (true, actions::ROTATE_RIGHT, DVec2::ZERO, DVec2::ZERO, -step),
            (false, actions::ROTATE_RESET, DVec2::ZERO, DVec2::ZERO, -0.3),
        ] {
            let pose = View2d {
                rotation: 0.3,
                y_up,
                center: DVec2::new(5., 5.),
                ..View2d::default()
            };
            let action = act(id, delta, 0., position);
            let next = CameraController::<Flat>::navigate(&mut controller, &pose, &action, &Frame)
                .unwrap();
            assert!(
                (next.rotation - pose.rotation - turned).abs() < 1e-9,
                "{id} {y_up}"
            );
            assert!(
                (next.center - pose.center).length() < 1e-9,
                "turns about the centre"
            );
            if id == actions::ROTATE && delta.x < 0. {
                let grabbed = pose.to_world(position - delta, size);
                assert!((next.to_screen(grabbed, size) - position).length() < 1e-9);
            }
        }
    }

    #[test]
    fn transitions_ease_and_inertia_decays() {
        let a = View2d {
            scale: 1.,
            ..Default::default()
        };
        let b = View2d {
            center: DVec2::new(10., 0.),
            scale: 4.,
            ..Default::default()
        };
        let t = Transition::new(a, b, 1., 250., easing::linear);
        for (now, x, scale) in [(1., 0., 1.), (1.125, 5., 2.), (2., 10., 4.)] {
            let p = t.sample(now);
            assert!(
                (p.center.x - x).abs() < 1e-9 && (p.scale - scale).abs() < 1e-9,
                "{now}"
            );
        }
        assert!(Transition::new(a, b, 0., 0., easing::ease_out_cubic).done(0.));

        let options = NavOptions::default();
        let mut inertia = Inertia::default();
        for i in 0..10 {
            inertia.track(i as f64 / 100., DVec2::new(10., 0.));
        }
        assert!(inertia.release(0.1, &options));
        let first = inertia.step(1. / 60., &options).unwrap();
        assert!(first.x > 0.);
        let mut steps = 1;
        while inertia.step(1. / 60., &options).is_some() {
            steps += 1;
        }
        assert!(steps < 600, "glide stops");
        inertia.track(0., DVec2::ONE);
        assert!(
            !inertia.release(5., &options),
            "a pause before release does not glide"
        );
    }
}
