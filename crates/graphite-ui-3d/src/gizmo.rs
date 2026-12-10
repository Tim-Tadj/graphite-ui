//! The section gizmo: a tool that moves, tilts, resizes, rotates and flips
//! one of the scene's sections by handles drawn over it, snapping to the
//! world's axes and to snapped points, and aligns a plane to a picked face.
use crate::camera::Camera;
use crate::lines::{LineSet, LineStyle};
use crate::nav::{Overlay, Space3d, ToolContext};
use crate::scene::{Layer, Rgb};
use crate::section::{Keep, Section};
use crate::viewport::{Element, ViewportEvent};
use glam::{DQuat, DVec2, DVec3};
use graphite_ui_view::{Button, Flow, Tool, ToolEvent, ViewInput};
use std::f64::consts::TAU;
use std::sync::Arc;

/// Handle length in logical pixels.
const REACH: f64 = 90.;
/// Pixels from a handle that still grab it.
const GRAB: f64 = 8.;
/// Within this of a world axis, a turned normal or box snaps onto it.
const AXIS_SNAP: f64 = 0.07;
/// Within this of a step, a box turn snaps to whole steps.
const TURN_STEP: f64 = std::f64::consts::PI / 12.;

/// What a handle changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    /// Slides along a world direction.
    Slide(DVec3),
    /// Moves one face of a box: axis and side.
    Face(usize, f64),
    /// Turns about an axis through the section.
    Turn(DVec3),
}

struct Handle {
    grip: Grip,
    /// The handle's line work, in world coordinates.
    path: Vec<DVec3>,
    closed: bool,
}

struct Drag {
    grip: Grip,
    from: Section,
    pointer: DVec2,
}

/// Edits the scene's section `index` with handles: a plane's arrow slides
/// it and its two rings tilt it; a box's arrows move it, its face handles
/// resize it and its ring turns it. `F` flips which side is kept, and
/// Alt with a click on a surface lays a plane on that face.
pub struct SectionTool {
    pub index: usize,
    pub color: Rgb,
    hover: Option<usize>,
    drag: Option<Drag>,
}

impl SectionTool {
    pub fn new(index: usize, color: Rgb) -> Self {
        Self {
            index,
            color,
            hover: None,
            drag: None,
        }
    }

    fn section(&self, cx: &ToolContext) -> Option<Section> {
        cx.scene.sections().get(self.index).copied()
    }

    fn set(&self, section: Section, cx: &mut ToolContext) {
        let mut sections = cx.scene.sections().to_vec();
        if let Some(slot) = sections.get_mut(self.index) {
            *slot = section;
            Arc::make_mut(&mut cx.scene).set_sections(sections);
        }
    }

    fn report(&self, cx: &mut ToolContext) {
        let sections = cx.scene.sections().to_vec();
        cx.events.push(ViewportEvent::SectionsChanged(sections));
    }

    fn show(&self, cx: &mut ToolContext) {
        let section = self.section(cx).filter(|_| cx.size.min_element() > 0.);
        let Some(section) = section else {
            cx.set_overlay(Overlay::default());
            return;
        };
        let mut layers = vec![frame(&section, &cx.camera, cx.size, self.color)];
        for (index, handle) in handles(&section, &cx.camera, cx.size).iter().enumerate() {
            let width = if Some(index) == self.hover { 4. } else { 2. };
            let mut points = handle.path.clone();
            if handle.closed {
                points.push(points[0]);
            }
            let segments: Vec<[DVec3; 2]> = points.windows(2).map(|w| [w[0], w[1]]).collect();
            let lines = LineSet::from_world(&segments);
            let layer = Layer::lines("section gizmo", lines, LineStyle::new(self.color, width));
            layers.push(layer.reference().clipped(false));
        }
        cx.set_overlay(Overlay {
            layers,
            ..Overlay::default()
        });
    }

    /// The handle under `pointer`, if any.
    fn grabbed(&self, pointer: DVec2, cx: &ToolContext) -> Option<usize> {
        let section = self.section(cx)?;
        let screen = |p: DVec3| cx.camera.project(p, cx.size).map(|p| p.truncate());
        handles(&section, &cx.camera, cx.size)
            .iter()
            .enumerate()
            .filter_map(|(index, handle)| {
                let n = handle.path.len();
                let edges = if handle.closed { n } else { n - 1 };
                let near = (0..edges)
                    .filter_map(|i| {
                        let (a, b) = (screen(handle.path[i])?, screen(handle.path[(i + 1) % n])?);
                        Some(to_segment(pointer, a, b))
                    })
                    .fold(f64::INFINITY, f64::min);
                (near <= GRAB).then_some((index, near))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }

    /// The section `drag` makes of where the pointer is now.
    fn dragged(&self, drag: &Drag, pointer: DVec2, cx: &ToolContext) -> Section {
        let (camera, size) = (&cx.camera, cx.size);
        let snapped = cx.snap.as_ref().map(|snap| snap.position);
        let along = |dir: DVec3, base: DVec3| match snapped {
            Some(at) => dir.dot(at - base),
            None => {
                slide(camera, size, base, dir, pointer)
                    - slide(camera, size, base, dir, drag.pointer)
            }
        };
        match (drag.from, drag.grip) {
            (Section::Plane { point, normal }, Grip::Slide(dir)) => Section::Plane {
                point: point + dir * along(dir, point),
                normal,
            },
            (Section::Plane { point, normal }, Grip::Turn(axis)) => {
                let angle = turn(camera, size, point, axis, pointer)
                    - turn(camera, size, point, axis, drag.pointer);
                Section::Plane {
                    point,
                    normal: to_axis(DQuat::from_axis_angle(axis, angle) * normal),
                }
            }
            (
                Section::Box {
                    center,
                    half,
                    rotation,
                    keep,
                },
                Grip::Slide(dir),
            ) => Section::Box {
                center: center + dir * along(dir, center),
                half,
                rotation,
                keep,
            },
            (
                Section::Box {
                    center,
                    half,
                    rotation,
                    keep,
                },
                Grip::Face(axis, side),
            ) => {
                let dir = rotation * DVec3::AXES[axis] * side;
                let face = center + dir * half[axis];
                let moved = along(dir, face).max(-2. * half[axis] + 1e-6);
                let mut half = half;
                half[axis] += moved / 2.;
                Section::Box {
                    center: center + dir * (moved / 2.),
                    half,
                    rotation,
                    keep,
                }
            }
            (
                Section::Box {
                    center: c,
                    half,
                    rotation,
                    keep,
                },
                Grip::Turn(axis),
            ) => {
                let angle = turn(camera, size, c, axis, pointer)
                    - turn(camera, size, c, axis, drag.pointer);
                let stepped = (angle / TURN_STEP).round() * TURN_STEP;
                let angle = if (angle - stepped).abs() < AXIS_SNAP {
                    stepped
                } else {
                    angle
                };
                Section::Box {
                    center: c,
                    half,
                    rotation: DQuat::from_axis_angle(axis, angle) * rotation,
                    keep,
                }
            }
            (other, _) => other,
        }
    }
}

impl Tool<Space3d> for SectionTool {
    fn id(&self) -> &str {
        "section"
    }

    fn activate(&mut self, cx: &mut ToolContext) {
        self.show(cx);
    }

    fn event(&mut self, event: &ToolEvent<DVec3>, cx: &mut ToolContext) -> Flow {
        match &event.input {
            ViewInput::Move { position, .. } => {
                if let Some(drag) = &self.drag {
                    let next = self.dragged(drag, *position, cx);
                    self.set(next, cx);
                } else {
                    self.hover = self.grabbed(*position, cx);
                }
                self.show(cx);
                if self.drag.is_some() {
                    Flow::Consumed
                } else {
                    Flow::Pass
                }
            }
            ViewInput::Down {
                button: Button::Left,
                position,
                modifiers,
                ..
            } => {
                if modifiers.alt {
                    let face = cx.hover.and_then(|pick| face_normal(&pick, cx));
                    if let (Some((point, normal)), Some(Section::Plane { .. })) =
                        (face, self.section(cx))
                    {
                        self.set(Section::plane(point, -normal), cx);
                        self.report(cx);
                        self.show(cx);
                        return Flow::Consumed;
                    }
                }
                let (Some(index), Some(from)) = (self.grabbed(*position, cx), self.section(cx))
                else {
                    return Flow::Pass;
                };
                let grip = handles(&from, &cx.camera, cx.size)[index].grip;
                self.hover = Some(index);
                self.drag = Some(Drag {
                    grip,
                    from,
                    pointer: *position,
                });
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                ..
            } if self.drag.take().is_some() => {
                self.report(cx);
                self.show(cx);
                Flow::Consumed
            }
            ViewInput::KeyDown { key, .. } if key == "f" => {
                let Some(section) = self.section(cx) else {
                    return Flow::Pass;
                };
                self.set(flipped(section), cx);
                self.report(cx);
                self.show(cx);
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }

    fn cancel(&mut self, cx: &mut ToolContext) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        self.set(drag.from, cx);
        self.show(cx);
        true
    }

    fn view_changed(&mut self, cx: &mut ToolContext) {
        self.show(cx);
    }

    fn deactivate(&mut self, cx: &mut ToolContext) {
        self.drag = None;
        cx.set_overlay(Overlay::default());
    }
}

/// The section kept from its other side.
pub(crate) fn flipped(section: Section) -> Section {
    match section {
        Section::Plane { point, normal } => Section::Plane {
            point,
            normal: -normal,
        },
        Section::Box {
            center,
            half,
            rotation,
            keep,
        } => Section::Box {
            center,
            half,
            rotation,
            keep: match keep {
                Keep::Inside => Keep::Outside,
                Keep::Outside => Keep::Inside,
            },
        },
    }
}

/// World units that span `pixels` at `at`.
fn span(camera: &Camera, size: DVec2, at: DVec3, pixels: f64) -> f64 {
    pixels / camera.pixels_per_unit(camera.depth(at).abs().max(1e-9), size)
}

/// A circle about `axis` through `center`.
fn ring(center: DVec3, axis: DVec3, radius: f64) -> Vec<DVec3> {
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    (0..48)
        .map(|i| {
            let (sin, cos) = (i as f64 / 48. * TAU).sin_cos();
            center + (u * cos + v * sin) * radius
        })
        .collect()
}

fn handles(section: &Section, camera: &Camera, size: DVec2) -> Vec<Handle> {
    let line = |grip, path| Handle {
        grip,
        path,
        closed: false,
    };
    let circle = |grip, path| Handle {
        grip,
        path,
        closed: true,
    };
    match *section {
        Section::Plane { point, normal } => {
            let length = span(camera, size, point, REACH);
            let u = normal.any_orthonormal_vector();
            let v = normal.cross(u);
            vec![
                line(Grip::Slide(normal), vec![point, point + normal * length]),
                circle(Grip::Turn(u), ring(point, u, length * 0.6)),
                circle(Grip::Turn(v), ring(point, v, length * 0.6)),
            ]
        }
        Section::Box {
            center,
            half,
            rotation,
            ..
        } => {
            let length = span(camera, size, center, REACH);
            let mut out: Vec<Handle> = (0..3)
                .map(|axis| {
                    let dir = rotation * DVec3::AXES[axis];
                    line(Grip::Slide(dir), vec![center, center + dir * length * 0.5])
                })
                .collect();
            for axis in 0..3 {
                for side in [-1., 1.] {
                    let dir = rotation * DVec3::AXES[axis] * side;
                    let face = center + dir * half[axis];
                    let stub = span(camera, size, face, REACH * 0.35);
                    out.push(line(Grip::Face(axis, side), vec![face, face + dir * stub]));
                }
            }
            let up = rotation * DVec3::Z;
            let radius = half.truncate().length().max(length * 0.3);
            out.push(circle(Grip::Turn(up), ring(center, up, radius)));
            out
        }
    }
}

/// The section's outline: a square on a plane, the edges of a box.
fn frame(section: &Section, camera: &Camera, size: DVec2, color: Rgb) -> Layer {
    let segments: Vec<[DVec3; 2]> = match *section {
        Section::Plane { point, normal } => {
            let reach = span(camera, size, point, REACH * 1.4);
            let u = normal.any_orthonormal_vector() * reach;
            let v = normal.cross(u);
            let corners = [point - u - v, point + u - v, point + u + v, point - u + v];
            (0..4).map(|i| [corners[i], corners[(i + 1) % 4]]).collect()
        }
        Section::Box {
            center,
            half,
            rotation,
            ..
        } => {
            let corner = |i: usize| {
                let sign = DVec3::new(
                    if i & 1 == 0 { -1. } else { 1. },
                    if i & 2 == 0 { -1. } else { 1. },
                    if i & 4 == 0 { -1. } else { 1. },
                );
                center + rotation * (half * sign)
            };
            (0..8)
                .flat_map(|i| [1, 2, 4].map(|bit| (i, i | bit)))
                .filter(|(i, j)| i != j)
                .map(|(i, j)| [corner(i), corner(j)])
                .collect()
        }
    };
    let lines = LineSet::from_world(&segments);
    Layer::lines("section gizmo", lines, LineStyle::new(color, 1.))
        .reference()
        .clipped(false)
}

/// Pixels from `p` to the segment `a`-`b`.
fn to_segment(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let along = b - a;
    let t = ((p - a).dot(along) / along.length_squared().max(1e-12)).clamp(0., 1.);
    p.distance(a + along * t)
}

/// How far along `dir` from `base` the pointer's ray passes closest.
fn slide(camera: &Camera, size: DVec2, base: DVec3, dir: DVec3, pointer: DVec2) -> f64 {
    let ray = camera.ray(pointer, size);
    let w = base - ray.origin;
    let (b, d, e) = (dir.dot(ray.direction), dir.dot(w), ray.direction.dot(w));
    let denominator = 1. - b * b;
    if denominator.abs() < 1e-9 {
        return 0.;
    }
    (b * e - d) / denominator
}

/// The pointer's angle about `axis` through `center`, on the plane they
/// span.
fn turn(camera: &Camera, size: DVec2, center: DVec3, axis: DVec3, pointer: DVec2) -> f64 {
    let ray = camera.ray(pointer, size);
    let facing = ray.direction.dot(axis);
    let hit = if facing.abs() < 1e-6 {
        ray.origin + ray.direction * (center - ray.origin).dot(ray.direction)
    } else {
        ray.origin + ray.direction * ((center - ray.origin).dot(axis) / facing)
    };
    let u = axis.any_orthonormal_vector();
    let offset = hit - center;
    offset.dot(axis.cross(u)).atan2(offset.dot(u))
}

/// `normal`, snapped onto a world axis it is close to.
fn to_axis(normal: DVec3) -> DVec3 {
    let normal = normal.normalize_or(DVec3::Z);
    let nearest = (DVec3::AXES.iter())
        .flat_map(|axis| [*axis, -*axis])
        .max_by(|a, b| a.dot(normal).total_cmp(&b.dot(normal)))
        .unwrap_or(DVec3::Z);
    if nearest.dot(normal) > AXIS_SNAP.cos() {
        nearest
    } else {
        normal
    }
}

/// Where a picked triangle is and which way it faces, in the world.
fn face_normal(pick: &crate::viewport::Pick, cx: &ToolContext) -> Option<(DVec3, DVec3)> {
    let Element::Triangle(index) = pick.element else {
        return None;
    };
    let layer = cx.scene.get(pick.layer)?;
    let [a, b, c] = layer
        .content
        .mesh()?
        .triangle(index)?
        .map(|p| layer.transform.transform_point3(p));
    Some((pick.position, (b - a).cross(c - a).try_normalize()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Projection, turntable};
    use crate::scene::Scene;

    /// Looking along +Y at the origin from 20 units away, orthographic, one
    /// unit to ten pixels.
    fn context(section: Section) -> ToolContext {
        let mut camera = Camera {
            projection: Projection::Orthographic,
            height: 40.,
            ..Camera::default()
        };
        camera.set_axes(turntable(-std::f64::consts::FRAC_PI_2, 0.));
        camera.eye = -DVec3::Y * 20.;
        let mut scene = Scene::new();
        scene.set_sections([section]);
        ToolContext {
            camera,
            size: DVec2::new(400., 400.),
            scene: Arc::new(scene),
            ..ToolContext::default()
        }
    }

    fn drive(tool: &mut SectionTool, cx: &mut ToolContext, inputs: &[ViewInput]) {
        for input in inputs {
            let event = ToolEvent {
                world: None,
                input: input.clone(),
                time: 0.,
            };
            tool.event(&event, cx);
        }
    }

    #[test]
    fn handles_slide_resize_turn_and_flip_sections() {
        use graphite_ui_view::Modifiers;
        let down = |at: DVec2| ViewInput::Down {
            button: Button::Left,
            position: at,
            modifiers: Modifiers::NONE,
            clicks: 1,
        };
        let to = |at: DVec2| ViewInput::Move {
            position: at,
            modifiers: Modifiers::NONE,
        };
        let up = |at: DVec2| ViewInput::Up {
            button: Button::Left,
            position: at,
            modifiers: Modifiers::NONE,
        };
        let key = ViewInput::KeyDown {
            key: "f".into(),
            modifiers: Modifiers::NONE,
        };
        let plane = Section::plane(DVec3::ZERO, DVec3::X);
        let cube = Section::Box {
            center: DVec3::ZERO,
            half: DVec3::splat(4.),
            rotation: DQuat::IDENTITY,
            keep: Keep::Inside,
        };
        let center = DVec2::new(200., 200.);
        for (section, inputs, wanted) in [
            // The arrow, from x = 0 to 9 units, dragged 3 units right.
            (
                plane,
                vec![
                    down(center + DVec2::X * 50.),
                    to(center + DVec2::X * 80.),
                    up(center),
                ],
                Section::plane(DVec3::X * 3., DVec3::X),
            ),
            (
                plane,
                vec![key.clone()],
                Section::plane(DVec3::ZERO, -DVec3::X),
            ),
            // The +X face handle at 4 units, pulled 2 units out.
            (
                cube,
                vec![
                    down(center + DVec2::X * 60.),
                    to(center + DVec2::X * 80.),
                    up(center),
                ],
                Section::Box {
                    center: DVec3::X,
                    half: DVec3::new(5., 4., 4.),
                    rotation: DQuat::IDENTITY,
                    keep: Keep::Inside,
                },
            ),
            (cube, vec![key], flipped(cube)),
        ] {
            let mut cx = context(section);
            let mut tool = SectionTool::new(0, [0, 120, 255]);
            drive(&mut tool, &mut cx, &inputs);
            let got = cx.scene.sections()[0];
            let close = match (got, wanted) {
                (
                    Section::Plane { point, normal },
                    Section::Plane {
                        point: p,
                        normal: n,
                    },
                ) => point.distance(p) < 1e-6 && normal.distance(n) < 1e-9,
                (
                    Section::Box {
                        center, half, keep, ..
                    },
                    Section::Box {
                        center: c,
                        half: h,
                        keep: k,
                        ..
                    },
                ) => center.distance(c) < 1e-6 && half.distance(h) < 1e-6 && keep == k,
                _ => false,
            };
            assert!(close, "{section:?}: {got:?}");
            assert!(
                cx.events
                    .iter()
                    .any(|e| matches!(e, ViewportEvent::SectionsChanged(_))),
                "{section:?} reports"
            );
        }
        // Handles are sized on screen, so they wait for a size and follow it.
        let mut cx = context(plane);
        let size = std::mem::take(&mut cx.size);
        let mut tool = SectionTool::new(0, [0, 120, 255]);
        let layers = |cx: &mut ToolContext| cx.take_overlay().map(|o| o.layers.len());
        tool.activate(&mut cx);
        assert_eq!(layers(&mut cx), Some(0), "no handles without a size");
        cx.size = size;
        tool.view_changed(&mut cx);
        assert_eq!(layers(&mut cx), Some(4), "frame, arrow and two rings");
        assert_eq!(
            to_axis(DVec3::new(0.02, 0.03, 1.)),
            DVec3::Z,
            "snaps to the axis"
        );
    }
}
