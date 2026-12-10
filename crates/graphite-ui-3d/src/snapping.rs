//! Snapping in 3D: the built-in provider snaps to the element under the
//! pointer from the scene's `f64` geometry, and the resolver lets corners
//! win over the edges and faces they lie on.
use crate::camera::Camera;
use crate::nav::{Space3d, ToolContext};
use crate::scene::Content;
use crate::source::Geometry;
use crate::viewport::Element;
use glam::{DVec2, DVec3};
use graphite_ui_view::{Axes, Snap, SnapKind, SnapProvider, SnapQuery, SnapResolver, Snapped};
use std::borrow::Cow;

/// The 3D snap kinds beside [`SnapKind`]'s.
pub mod snap_kinds {
    use super::*;
    /// A point of a cloud.
    pub const POINT: SnapKind = SnapKind(Cow::Borrowed("point"));
    /// The nearest point on a segment or triangle edge.
    pub const ON_EDGE: SnapKind = SnapKind(Cow::Borrowed("edge"));
    /// Where the pointer meets a surface.
    pub const ON_FACE: SnapKind = SnapKind(Cow::Borrowed("face"));
}

/// Snaps to the element under the pointer: a segment's ends, middle or
/// nearest point, a triangle's corners, edge middles, nearest edge point or
/// the surface hit; and to the nearest cloud point within `reach` pixels
/// that is not behind what the pointer hits.
#[derive(Clone, Debug)]
pub struct ElementSnap {
    /// Pixels around the pointer searched for cloud points.
    pub reach: f64,
    candidates: Vec<(DVec3, SnapKind, i32)>,
    camera: Camera,
    size: DVec2,
}

impl Default for ElementSnap {
    fn default() -> Self {
        Self {
            reach: 12.,
            candidates: Vec::new(),
            camera: Camera::default(),
            size: DVec2::ONE,
        }
    }
}

impl ElementSnap {
    pub fn new() -> Self {
        Self::default()
    }

    /// The nearest point of each visible cloud within `reach` of `pointer`
    /// and no deeper than `deepest`.
    fn cloud_points(&self, cx: &ToolContext, pointer: DVec2, deepest: f64) -> Vec<DVec3> {
        let reach = DVec2::splat(self.reach);
        let screen = |p: DVec3| self.camera.project(p, self.size);
        let mut found = Vec::new();
        for layer in cx.scene.layers() {
            let Content::Points { cloud, .. } = &layer.content else {
                continue;
            };
            if !layer.visible || !layer.pickable {
                continue;
            }
            let mut best: Option<(f64, DVec3)> = None;
            for chunk in cloud.chunks() {
                let corners = chunk
                    .bounds()
                    .transformed(layer.transform)
                    .corners()
                    .map(screen);
                if corners.iter().all(Option::is_some) {
                    let (low, high) = corners
                        .iter()
                        .flatten()
                        .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(l, h), c| {
                            (l.min(c.truncate()), h.max(c.truncate()))
                        });
                    if (pointer + reach).cmplt(low).any() || (pointer - reach).cmpgt(high).any() {
                        continue;
                    }
                }
                for offset in chunk.positions() {
                    let world = layer
                        .transform
                        .transform_point3(chunk.origin() + offset.as_dvec3());
                    let Some(at) = screen(world) else {
                        continue;
                    };
                    let away = at.truncate().distance(pointer);
                    if away <= self.reach && at.z <= deepest && best.is_none_or(|(d, _)| away < d) {
                        best = Some((away, world));
                    }
                }
            }
            found.extend(best.map(|(_, world)| world));
        }
        found
    }
}

/// The point of segment `a`–`b` nearest `p`.
fn nearest_on(a: DVec3, b: DVec3, p: DVec3) -> DVec3 {
    let along = b - a;
    let t = (p - a).dot(along) / along.length_squared().max(f64::MIN_POSITIVE);
    a + along * t.clamp(0., 1.)
}

impl SnapProvider<Space3d> for ElementSnap {
    fn prepare(&mut self, cx: &ToolContext) {
        use snap_kinds::*;
        self.candidates.clear();
        (self.camera, self.size) = (cx.camera, cx.size);
        if let Some(pointer) = cx.pointer {
            let deepest = cx.hover.map_or(f64::INFINITY, |pick| {
                let depth = cx.camera.depth(pick.position);
                depth + depth.abs() * 0.02 + 1e-6
            });
            let points = self.cloud_points(cx, pointer, deepest);
            self.candidates
                .extend(points.into_iter().map(|p| (p, POINT, 4)));
        }
        let Some(pick) = cx.hover else {
            return;
        };
        let Some(layer) = cx.scene.get(pick.layer) else {
            return;
        };
        let place = layer.placement(pick.instance);
        let at = |p: DVec3| place.transform_point3(p);
        let hit = pick.position;
        let edge = |a: DVec3, b: DVec3, out: &mut Vec<_>| {
            out.push((a, SnapKind::ENDPOINT, 3));
            out.push((b, SnapKind::ENDPOINT, 3));
            out.push(((a + b) / 2., SnapKind::MIDPOINT, 2));
            out.push((nearest_on(a, b, hit), ON_EDGE, 1));
        };
        let out = &mut self.candidates;
        match (pick.element, layer.geometry()) {
            (Element::Point(_) | Element::Glyph(_) | Element::Voxel(_), _) => {
                out.push((hit, POINT, 4));
            }
            (Element::Segment { index, .. }, Some(Geometry::Lines(lines))) => {
                if let Some([a, b]) = lines.segment(index) {
                    edge(at(a), at(b), out);
                }
            }
            (Element::Cap { section, triangle }, _) => {
                let cap = (cx.caps.iter()).find(|c| c.source.slot() == (pick.layer, section));
                if let Some(corners) = cap.and_then(|c| c.fill()?.triangle(triangle)) {
                    let [a, b, c] = corners.map(at);
                    for (from, to) in [(a, b), (b, c), (c, a)] {
                        edge(from, to, out);
                    }
                    out.iter_mut()
                        .filter(|(_, kind, _)| *kind == SnapKind::ENDPOINT)
                        .for_each(|(_, kind, _)| *kind = SnapKind::VERTEX);
                    out.push((hit, ON_FACE, 0));
                }
            }
            (Element::Triangle(index), Some(Geometry::Mesh(mesh))) => {
                if let Some(corners) = mesh.triangle(index) {
                    let [a, b, c] = corners.map(at);
                    for (from, to) in [(a, b), (b, c), (c, a)] {
                        edge(from, to, out);
                    }
                    out.iter_mut()
                        .filter(|(_, kind, _)| *kind == SnapKind::ENDPOINT)
                        .for_each(|(_, kind, _)| *kind = SnapKind::VERTEX);
                    out.push((hit, ON_FACE, 0));
                }
            }
            _ => {}
        }
    }

    fn snaps(&self, query: &SnapQuery<DVec3>, out: &mut Vec<Snap<DVec3>>) {
        let screen = |p: DVec3| self.camera.project(p, self.size).map(|p| p.truncate());
        for (source, point) in query.points.iter().enumerate() {
            let Some(from) = screen(*point) else {
                continue;
            };
            for (position, kind, priority) in &self.candidates {
                if !query.wants(kind) {
                    continue;
                }
                let Some(to) = screen(*position) else {
                    continue;
                };
                out.push(Snap {
                    position: *position,
                    kind: kind.clone(),
                    axes: Axes::ALL,
                    priority: *priority,
                    distance: from.distance(to),
                    source,
                    guide: None,
                });
            }
        }
    }
}

/// Within the radius, the highest priority wins, then the nearest; every
/// axis moves to it.
#[derive(Clone, Copy, Debug, Default)]
pub struct PrioritySnap;

impl SnapResolver<DVec3> for PrioritySnap {
    fn resolve(&self, query: &SnapQuery<DVec3>, snaps: &[Snap<DVec3>]) -> Snapped<DVec3> {
        let best = snaps
            .iter()
            .filter(|s| s.distance <= query.radius && s.source < query.points.len())
            .min_by(|a, b| {
                b.priority
                    .cmp(&a.priority)
                    .then(a.distance.total_cmp(&b.distance))
            });
        match best {
            Some(snap) => Snapped {
                offset: snap.position - query.points[snap.source],
                used: vec![Some(snap.clone()); 3],
            },
            None => Snapped {
                offset: DVec3::ZERO,
                used: vec![None; 3],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LineStyle;
    use crate::camera::{Projection, turntable};
    use crate::lines::LineSet;
    use crate::scene::{Layer, LayerId, Mesh, MeshStyle, Scene};
    use crate::viewport::Pick;
    use graphite_ui_view::Snapping;
    use std::sync::Arc;

    #[test]
    fn corners_win_over_edges_and_faces_within_the_radius() {
        let origin = DVec3::new(500_000., 6_400_000., 10.);
        let floor = Mesh::from_world(
            &[origin, origin + DVec3::X * 10., origin + DVec3::Y * 10.],
            vec![[0, 1, 2]],
        );
        let edge = LineSet::from_world(&[[origin, origin + DVec3::X * 10.]]);
        let scene = Arc::new(
            Scene::new()
                .with(Layer::mesh("floor", floor, MeshStyle::default()))
                .with(Layer::lines("edge", edge, LineStyle::default())),
        );
        let size = DVec2::new(200., 200.);
        let mut camera = Camera {
            projection: Projection::Orthographic,
            height: 20.,
            ..Camera::default()
        };
        camera.set_axes(turntable(
            -std::f64::consts::FRAC_PI_2,
            std::f64::consts::FRAC_PI_2,
        ));
        camera.eye = origin + DVec3::new(5., 5., 50.);
        let mut snapping = Snapping::<Space3d> {
            providers: vec![Box::new(ElementSnap::new())],
            resolver: Box::new(PrioritySnap),
            suspended: false,
        };
        let at = |x: f64, y: f64| origin + DVec3::new(x, y, 0.);
        for (layer, element, pointer, kinds, expected) in [
            (
                1,
                Element::Triangle(0),
                at(0.3, 0.2),
                vec![],
                Some((at(0., 0.), SnapKind::VERTEX)),
            ),
            (
                1,
                Element::Triangle(0),
                at(4.8, 0.2),
                vec![],
                Some((at(5., 0.), SnapKind::MIDPOINT)),
            ),
            (
                1,
                Element::Triangle(0),
                at(3., 0.4),
                vec![],
                Some((at(3., 0.), snap_kinds::ON_EDGE)),
            ),
            (
                1,
                Element::Triangle(0),
                at(3., 3.),
                vec![],
                Some((at(3., 3.), snap_kinds::ON_FACE)),
            ),
            (
                1,
                Element::Triangle(0),
                at(0.3, 0.2),
                vec![snap_kinds::ON_FACE],
                Some((at(0.3, 0.2), snap_kinds::ON_FACE)),
            ),
            (
                2,
                Element::Segment {
                    index: 0,
                    polyline: 0,
                },
                at(9.7, 0.),
                vec![],
                Some((at(10., 0.), SnapKind::ENDPOINT)),
            ),
            (
                1,
                Element::Triangle(0),
                at(3., 3.),
                vec![SnapKind::VERTEX],
                None,
            ),
        ] {
            let cx = ToolContext {
                camera,
                size,
                hover: Some(Pick {
                    layer: LayerId(layer),
                    node: None,
                    instance: None,
                    element,
                    id: None,
                    position: pointer,
                    normal: None,
                }),
                scene: scene.clone(),
                ..ToolContext::default()
            };
            snapping.prepare(&cx);
            let query = SnapQuery {
                points: vec![pointer],
                radius: 8.,
                units_per_pixel: 0.1,
                kinds,
            };
            let snapped = snapping.snap(&query);
            let found = snapped.used[0]
                .as_ref()
                .map(|s| (s.position, s.kind.clone()));
            let found = found.map(|(p, k)| (((p - origin) * 1e3).round(), k));
            let expected =
                expected.map(|(p, k): (DVec3, SnapKind)| (((p - origin) * 1e3).round(), k));
            assert_eq!(found, expected, "{pointer}");
        }
    }
}
