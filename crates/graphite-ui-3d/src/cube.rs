//! The view cube: the world's axes as a cube turned with the camera. A
//! click on a face, edge or corner flies to one of its 26 views and a drag
//! orbits. It reads the camera and acts only through the viewport's public
//! `look_from` and `perform`, so an application can replace it.
use crate::camera::Camera;
use crate::viewport::Viewport3d;
use glam::{DVec2, DVec3, Vec2};
use graphite_ui::gpui_kit::{
    App, Bounds, DispatchPhase, Div, Entity, HitboxBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, SharedString, Styled, Window,
    canvas, div, point, px,
};
use graphite_ui::text;
use graphite_ui::theme::{self, palette};
use graphite_ui_view::{Action, Phase, actions};

pub(crate) const SIZE: f32 = 100.;
/// Pixels per unit of the cube's half size.
const SCALE: f32 = SIZE * 0.26;
/// The share of a face, from each edge, that picks an edge or corner view.
const BAND: f64 = 0.25;
const DRAG: f64 = 3.;
/// Faces as normal and two directions across, in label order: +X, -X, +Y,
/// -Y, +Z, -Z.
const FACES: [(DVec3, DVec3, DVec3); 6] = [
    (DVec3::X, DVec3::Y, DVec3::Z),
    (DVec3::NEG_X, DVec3::NEG_Y, DVec3::Z),
    (DVec3::Y, DVec3::NEG_X, DVec3::Z),
    (DVec3::NEG_Y, DVec3::X, DVec3::Z),
    (DVec3::Z, DVec3::X, DVec3::Y),
    (DVec3::NEG_Z, DVec3::X, DVec3::NEG_Y),
];

/// What the cube keeps between frames: the region under the pointer and a press.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CubeState {
    /// The view direction of the region under the pointer.
    pub hover: Option<DVec3>,
    /// Where the press started, where the pointer last was, and whether it drags.
    press: Option<(DVec2, DVec2, bool)>,
}

/// The cube's frame: where a world direction lands, in pixels from the
/// element's top left.
pub(crate) struct Turned {
    right: DVec3,
    up: DVec3,
    pub(crate) toward: DVec3,
}

impl Turned {
    pub(crate) fn new(camera: &Camera) -> Self {
        let [right, up, forward] = camera.basis();
        Self {
            right,
            up,
            toward: -forward,
        }
    }
    pub(crate) fn screen(&self, p: DVec3) -> DVec2 {
        let centre = f64::from(SIZE) / 2.;
        DVec2::splat(centre) + DVec2::new(p.dot(self.right), -p.dot(self.up)) * f64::from(SCALE)
    }
    pub(crate) fn faces(&self) -> impl Iterator<Item = (usize, DVec3, DVec3, DVec3)> + '_ {
        FACES
            .iter()
            .enumerate()
            .filter(|(_, (n, _, _))| n.dot(self.toward) > 1e-6)
            .map(|(i, &(n, a, b))| (i, n, a, b))
    }
    /// The corners of the part of a face between `u` and `v` limits.
    pub(crate) fn quad(
        &self,
        (n, a, b): (DVec3, DVec3, DVec3),
        u: [f64; 2],
        v: [f64; 2],
    ) -> [DVec2; 4] {
        let at = |s: f64, t: f64| self.screen(n + a * s + b * t);
        [
            at(u[0], v[0]),
            at(u[1], v[0]),
            at(u[1], v[1]),
            at(u[0], v[1]),
        ]
    }
    /// The view direction of the region under `at`.
    fn hit(&self, at: DVec2) -> Option<DVec3> {
        self.faces().find_map(|(_, n, a, b)| {
            let origin = self.screen(n);
            let du = self.screen(n + a) - origin;
            let dv = self.screen(n + b) - origin;
            let det = du.perp_dot(dv);
            if det.abs() < 1e-6 {
                return None;
            }
            let rel = at - origin;
            let (u, v) = (rel.perp_dot(dv) / det, du.perp_dot(rel) / det);
            let part = |x: f64| match x {
                x if x > 1. - 2. * BAND => 1.,
                x if x < 2. * BAND - 1. => -1.,
                _ => 0.,
            };
            (u.abs() <= 1. && v.abs() <= 1.).then(|| n + a * part(u) + b * part(v))
        })
    }
}

/// The cells of a face: limits along each direction and the step they add.
const CELLS: [([f64; 2], f64); 3] = [
    ([-1., 2. * BAND - 1.], -1.),
    ([2. * BAND - 1., 1. - 2. * BAND], 0.),
    ([1. - 2. * BAND, 1.], 1.),
];

pub(crate) fn view_cube(
    view: Entity<Viewport3d>,
    camera: &Camera,
    labels: [SharedString; 6],
    state: CubeState,
) -> Div {
    let p = palette();
    let turned = Turned::new(camera);
    let painted = Turned::new(camera);
    let face_labels = turned.faces().filter_map(|(i, n, _, _)| {
        let facing = n.dot(turned.toward);
        (facing > 0.35).then(|| {
            let at = turned.screen(n).as_vec2();
            let width = SIZE * 0.6;
            div()
                .absolute()
                .left(px(at.x - width / 2.))
                .top(px(at.y - theme::metrics().s8))
                .w(px(width))
                .h(px(2. * theme::metrics().s8))
                .flex()
                .items_center()
                .justify_center()
                .opacity((facing as f32 * 1.6 - 0.4).clamp(0., 1.))
                .child(text::small(labels[i].clone()))
        })
    });
    let surface = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::BlockMouse),
        move |bounds, hitbox, window, cx| {
            let origin = bounds.origin;
            let at = |v: DVec2| origin + point(px(v.x as f32), px(v.y as f32));
            let fill = |corners: [DVec2; 4], color, window: &mut Window| {
                let mut path = PathBuilder::fill();
                path.move_to(at(corners[0]));
                for corner in &corners[1..] {
                    path.line_to(at(*corner));
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            for (_, n, a, b) in painted.faces() {
                let shade = 0.4 + 0.6 * n.dot(painted.toward) as f32;
                fill(
                    painted.quad((n, a, b), [-1., 1.], [-1., 1.]),
                    p.border_strong,
                    window,
                );
                fill(
                    painted.quad((n, a, b), [-0.96, 0.96], [-0.96, 0.96]),
                    p.surface.blend(p.border_strong.opacity(1. - shade)),
                    window,
                );
                for (u, su) in CELLS {
                    for (v, sv) in CELLS {
                        if state.hover == Some(n + a * su + b * sv) {
                            fill(
                                painted.quad((n, a, b), u, v),
                                p.accent.opacity(0.45),
                                window,
                            );
                        }
                    }
                }
            }
            listen(view.clone(), bounds, hitbox, window, cx);
        },
    )
    .absolute()
    .size_full();
    div()
        .absolute()
        .top(px(theme::metrics().s8))
        .right(px(theme::metrics().s8))
        .size(px(SIZE))
        .child(surface)
        .children(face_labels)
}

fn local(bounds: Bounds<Pixels>, at: graphite_ui::gpui_kit::Point<Pixels>) -> DVec2 {
    let at = at - bounds.origin;
    Vec2::new(at.x.into(), at.y.into()).as_dvec2()
}

fn listen(
    view: Entity<Viewport3d>,
    bounds: Bounds<Pixels>,
    hitbox: graphite_ui::gpui_kit::Hitbox,
    window: &mut Window,
    _: &mut App,
) {
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && area.is_hovered(window)
        {
            window.capture_pointer(area.id);
            let at = local(bounds, event.position);
            target.update(cx, |this, _| this.cube.press = Some((at, at, false)));
            cx.stop_propagation();
        }
    });
    let (target, area) = (view.clone(), hitbox);
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let at = local(bounds, event.position);
        let hovered = area.is_hovered(window);
        target.update(cx, |this, cx| {
            let hover = hovered
                .then(|| Turned::new(this.camera()).hit(at))
                .flatten();
            if hover != this.cube.hover {
                this.cube.hover = hover;
                cx.notify();
            }
            let Some((start, last, dragging)) = this.cube.press else {
                return;
            };
            let moves = dragging || at.distance(start) >= DRAG;
            if moves {
                let phase = if dragging {
                    Phase::Update
                } else {
                    Phase::Begin
                };
                this.perform(orbit(this.frame_size(), at - last, phase), cx);
                this.cube.hover = None;
            }
            this.cube.press = Some((start, if moves { at } else { last }, moves));
        });
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        let at = local(bounds, event.position);
        let ended = view.update(cx, |this, cx| {
            let (_, _, dragging) = this.cube.press.take()?;
            if dragging {
                this.perform(orbit(this.frame_size(), DVec2::ZERO, Phase::End), cx);
            } else if let Some(direction) = Turned::new(this.camera()).hit(at) {
                this.look_from(direction, cx);
            }
            Some(())
        });
        if ended.is_some() {
            window.release_pointer();
        }
    });
}

/// An orbit about the middle of the frame, as a drag on the cube.
fn orbit(size: DVec2, delta: DVec2, phase: Phase) -> Action {
    Action {
        id: actions::ORBIT.into(),
        phase,
        delta,
        amount: 0.,
        position: size / 2. + delta,
        modifiers: Default::default(),
        device: None,
        params: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{StandardView, turntable};

    #[test]
    fn every_region_of_the_cube_is_one_of_26_views() {
        let mut seen = std::collections::HashSet::new();
        for heading in [-2.4, -0.8, 0.7, 2.2] {
            for elevation in [-0.6, 0.6] {
                let mut camera = Camera::default();
                camera.set_axes(turntable(heading, elevation));
                let turned = Turned::new(&camera);
                for x in 0..=100 {
                    for y in 0..=100 {
                        if let Some(view) = turned.hit(DVec2::new(f64::from(x), f64::from(y))) {
                            assert!(view != DVec3::ZERO && view.abs().max_element() == 1.);
                            seen.insert(view.to_array().map(|c| c as i32));
                        }
                    }
                }
            }
        }
        assert_eq!(seen.len(), 26);
        let mut camera = Camera::default();
        let (heading, elevation) = StandardView::Top.angles();
        camera.set_axes(turntable(heading, elevation));
        let middle = DVec2::splat(f64::from(SIZE) / 2.);
        assert_eq!(Turned::new(&camera).hit(middle), Some(DVec3::Z));
    }
}
