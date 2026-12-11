//! Snap providers for the canvas, each a `SnapProvider<Space2d>` that
//! gathers its targets from the view as a gesture starts. A move asks with
//! the moving box's minimum, centre and maximum; a handle with one point.
use crate::geom::WorldRect;
use crate::segments::SegmentSnap;
use crate::state::{CanvasState, Space2d};
use glam::DVec2;
use graphite_ui_view::{Axes, Snap, SnapKind, SnapProvider, SnapQuery};
use std::borrow::Cow;

/// Items considered by the item providers, nearest the view first.
const MAX_TARGETS: usize = 2000;

fn snap(
    position: DVec2,
    kind: SnapKind,
    axes: Axes,
    distance: f64,
    source: usize,
    guide: Option<[DVec2; 2]>,
) -> Snap<DVec2> {
    Snap {
        position,
        kind,
        axes,
        priority: 0,
        distance,
        source,
        guide,
    }
}

/// The grid of the view's `GridLayer`, at the step it draws; nothing
/// without a visible grid layer.
#[derive(Clone, Copy, Debug, Default)]
pub struct GridSnap2d {
    step: Option<f64>,
}

impl SnapProvider<Space2d> for GridSnap2d {
    fn prepare(&mut self, cx: &CanvasState) {
        self.step = cx.grid_step();
    }
    fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
        let Some(step) = self.step.filter(|_| query.wants(&SnapKind::GRID)) else {
            return;
        };
        for (source, point) in query.points.iter().enumerate() {
            let at = (*point / step).round() * step;
            let far = (at - *point).abs().max_element();
            out.push(snap(
                at,
                SnapKind::GRID,
                Axes::ALL,
                far / query.units_per_pixel,
                source,
                None,
            ));
        }
    }
}

/// Edges and centres of other items, per axis, with a guide between them.
#[derive(Clone, Debug, Default)]
pub struct EdgeSnap {
    targets: Vec<WorldRect>,
}

pub const EDGE: SnapKind = SnapKind(Cow::Borrowed("edge"));
pub const SPACING: SnapKind = SnapKind(Cow::Borrowed("spacing"));
pub const ANGLE: SnapKind = SnapKind(Cow::Borrowed("angle"));

impl SnapProvider<Space2d> for EdgeSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.targets = cx
            .snap_targets(MAX_TARGETS)
            .into_iter()
            .map(|t| t.1)
            .collect();
    }
    fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
        if !query.wants(&EDGE) {
            return;
        }
        for (source, point) in query.points.iter().enumerate() {
            for axis in 0..2 {
                let best = self
                    .targets
                    .iter()
                    .flat_map(|t| [t.min, t.center(), t.max].map(|v| (v[axis], t)))
                    .min_by(|a, b| {
                        (a.0 - point[axis])
                            .abs()
                            .total_cmp(&(b.0 - point[axis]).abs())
                    });
                let Some((value, target)) = best else {
                    continue;
                };
                let mut at = *point;
                at[axis] = value;
                let mut from = target.center();
                from[axis] = value;
                out.push(snap(
                    at,
                    EDGE,
                    Axes::only(axis),
                    (value - point[axis]).abs() / query.units_per_pixel,
                    source,
                    Some([from, at]),
                ));
            }
        }
    }
}

/// Equal gaps between a moving box and its nearest neighbours on each side.
#[derive(Clone, Debug, Default)]
pub struct SpacingSnap {
    targets: Vec<WorldRect>,
}

impl SnapProvider<Space2d> for SpacingSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.targets = cx
            .snap_targets(MAX_TARGETS)
            .into_iter()
            .map(|t| t.1)
            .collect();
    }
    fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
        let [min, center, max] = query.points[..] else {
            return;
        };
        if !query.wants(&SPACING) {
            return;
        }
        for axis in 0..2 {
            let across = 1 - axis;
            let beside =
                |t: &&WorldRect| t.max[across] >= min[across] && t.min[across] <= max[across];
            let before = self
                .targets
                .iter()
                .filter(beside)
                .filter(|t| t.max[axis] <= center[axis])
                .max_by(|a, b| a.max[axis].total_cmp(&b.max[axis]));
            let after = self
                .targets
                .iter()
                .filter(beside)
                .filter(|t| t.min[axis] >= center[axis])
                .min_by(|a, b| a.min[axis].total_cmp(&b.min[axis]));
            let (Some(before), Some(after)) = (before, after) else {
                continue;
            };
            let room = after.min[axis] - before.max[axis] - (max[axis] - min[axis]);
            if room < 0. {
                continue;
            }
            let mut at = min;
            at[axis] = before.max[axis] + room / 2.;
            let mut guide = [center, center];
            guide[0][axis] = before.max[axis];
            guide[1][axis] = after.min[axis];
            out.push(snap(
                at,
                SPACING,
                Axes::only(axis),
                (at[axis] - min[axis]).abs() / query.units_per_pixel,
                0,
                Some(guide),
            ));
        }
    }
}

/// Directions from a handle's anchor at multiples of `step` radians.
#[derive(Clone, Copy, Debug)]
pub struct AngleSnap {
    pub step: f64,
    anchor: Option<DVec2>,
}

impl Default for AngleSnap {
    fn default() -> Self {
        Self {
            step: std::f64::consts::PI / 12.,
            anchor: None,
        }
    }
}

impl SnapProvider<Space2d> for AngleSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.anchor = cx.snap_anchor();
    }
    fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
        let (Some(anchor), [point]) = (self.anchor, &query.points[..]) else {
            return;
        };
        let reach = *point - anchor;
        if !query.wants(&ANGLE) || self.step <= 0. || reach.length() == 0. {
            return;
        }
        let angle = (reach.y.atan2(reach.x) / self.step).round() * self.step;
        let along = DVec2::from_angle(angle);
        let at = anchor + along * reach.dot(along);
        out.push(snap(
            at,
            ANGLE,
            Axes::ALL,
            at.distance(*point) / query.units_per_pixel,
            0,
            Some([anchor, at]),
        ));
    }
}

/// `Item::snap_points` of other items: vertices, ports, anchors.
#[derive(Clone, Debug, Default)]
pub struct PointSnap {
    points: Vec<DVec2>,
}

impl SnapProvider<Space2d> for PointSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.points = cx
            .snap_targets(MAX_TARGETS)
            .into_iter()
            .filter_map(|(key, _)| {
                let (item, placement) = cx.item(key)?;
                let to_world = placement.transform;
                Some(
                    item.snap_points()
                        .into_iter()
                        .map(move |p| to_world.transform_point2(p)),
                )
            })
            .flatten()
            .collect();
    }
    fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
        if !query.wants(&SnapKind::VERTEX) {
            return;
        }
        for (source, point) in query.points.iter().enumerate() {
            let nearest = self.points.iter().min_by(|a, b| {
                a.distance_squared(*point)
                    .total_cmp(&b.distance_squared(*point))
            });
            if let Some(at) = nearest {
                let mut found = snap(
                    *at,
                    SnapKind::VERTEX,
                    Axes::ALL,
                    at.distance(*point) / query.units_per_pixel,
                    source,
                    None,
                );
                // A point beats an edge at the same distance.
                found.priority = 1;
                out.push(found);
            }
        }
    }
}

/// The providers a canvas starts with: grid, edges and centres, spacing,
/// angles and snap points. Remove or add any through `CanvasView::snapping_mut`.
pub fn default_providers() -> Vec<Box<dyn SnapProvider<Space2d>>> {
    vec![
        Box::new(GridSnap2d::default()),
        Box::new(EdgeSnap::default()),
        Box::new(SpacingSnap::default()),
        Box::new(AngleSnap::default()),
        Box::new(PointSnap::default()),
        Box::new(SegmentSnap::default()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{ItemId, Rect};
    use crate::layer::{ItemLayer, LayerId, LayerProps};
    use crate::paint::{ShapeStyle, Token};
    use crate::plan::LayerEntry;
    use graphite_ui_view::Snapping;

    #[test]
    fn providers_snap_moves_and_handles() {
        let style = ShapeStyle::filled(Token::Accent);
        let mut layer = ItemLayer::new();
        for (id, x) in [(1, 0.), (2, 100.)] {
            let rect = WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 20., 20.));
            layer.insert(ItemId(id), Rect::new(rect, style.clone()));
        }
        let mut state = CanvasState {
            layers: vec![LayerEntry {
                id: LayerId(0),
                props: LayerProps::new("items"),
                layer: Box::new(layer),
            }],
            size: DVec2::new(400., 400.),
            ..CanvasState::default()
        };
        state.view.center = DVec2::new(60., 10.);
        // A 20 wide box between the two: centred, its gaps are 30 each.
        let moving = |x: f64, y: f64| {
            let (min, max) = (DVec2::new(x, y), DVec2::new(x + 20., y + 20.));
            vec![min, (min + max) / 2., max]
        };
        // (kinds, points, anchor, where point 0 lands)
        let cases: Vec<(SnapKind, Vec<DVec2>, Option<DVec2>, DVec2)> = vec![
            (EDGE, moving(47., 3.), None, DVec2::new(47., 0.)),
            (SPACING, moving(47., 3.), None, DVec2::new(50., 3.)),
            (
                SnapKind::VERTEX,
                vec![DVec2::new(98., 22.)],
                None,
                DVec2::new(100., 20.),
            ),
            (
                ANGLE,
                vec![DVec2::new(30., 1.)],
                Some(DVec2::ZERO),
                DVec2::new(30., 0.),
            ),
        ];
        for (kind, points, anchor, expected) in cases {
            state.snap_anchor = anchor;
            let mut snapping = Snapping::<Space2d> {
                providers: default_providers(),
                ..Snapping::default()
            };
            snapping.prepare(&state);
            let query = SnapQuery {
                points: points.clone(),
                radius: 8.,
                units_per_pixel: 1.,
                kinds: vec![kind.clone()],
            };
            let landed = snapping.snap(&query).apply(points[0]);
            assert!((landed - expected).length() < 1e-9, "{kind:?}: {landed}");
        }
    }
}
