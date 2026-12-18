//! Snap providers for the canvas, each a `SnapProvider<Space2d>` that
//! gathers its targets from the view as a gesture starts. A move asks with
//! the moving box's minimum, centre and maximum; a handle with one point.
use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::paint::{Length, Marker, ShapeStyle, Stroke, Token};
use crate::segments::{SEGMENT_KINDS, SegmentSnap, snap_candidates_placed};
use crate::state::{CanvasState, ItemKey, Space2d};
use glam::DVec2;
use graphite_ui_view::{Axes, Containment, Snap, SnapKind, SnapProvider, SnapQuery, Snapped};
use std::borrow::Cow;
use std::sync::Arc;

/// Items considered by the item providers, nearest the view first.
pub(crate) const MAX_TARGETS: usize = 2000;

/// What the item providers snap to, kept until the items or the view change.
#[derive(Clone)]
pub(crate) struct SnapCache {
    key: (WorldRect, DVec2, u64),
    pub targets: Arc<[(ItemKey, WorldRect)]>,
    pub rects: Arc<[WorldRect]>,
    points: Option<Arc<[DVec2]>>,
}

impl CanvasState {
    pub(crate) fn snap_cache(&self) -> SnapCache {
        let key = (self.visible(), self.view.center, self.snap_epoch);
        let mut cache = self.snap_cache.borrow_mut();
        if let Some(cache) = cache.as_ref().filter(|c| c.key == key) {
            return cache.clone();
        }
        let targets: Arc<[_]> = self.nearest_targets(MAX_TARGETS).into();
        let fresh = SnapCache {
            key,
            rects: targets.iter().map(|t| t.1).collect(),
            targets,
            points: None,
        };
        cache.insert(fresh).clone()
    }
    /// `Item::snap_points` of the snap targets, in world coordinates.
    pub(crate) fn snap_target_points(&self) -> Arc<[DVec2]> {
        let cached = self.snap_cache();
        if let Some(points) = cached.points {
            return points;
        }
        let points = self.snap_points_of(&cached.targets);
        if let Some(cache) = self.snap_cache.borrow_mut().as_mut() {
            cache.points = Some(points.clone());
        }
        points
    }
    pub(crate) fn snap_points_of(&self, targets: &[(ItemKey, WorldRect)]) -> Arc<[DVec2]> {
        (targets.iter())
            .filter_map(|(key, _)| {
                let (item, placement) = self.item(*key)?;
                let to_world = placement.transform;
                Some(
                    item.snap_points()
                        .into_iter()
                        .map(move |p| to_world.transform_point2(p)),
                )
            })
            .flatten()
            .collect()
    }
    /// After layer `index` changed: the kept targets go when it may hold one
    /// of them. A layer with no item in the kept area, such as an overlay
    /// that reports a change every frame, leaves them.
    pub(crate) fn snap_layer_changed(&mut self, index: usize) {
        let (Some(kept), Some(entry)) = (self.snap_cache.get_mut(), self.layers.get(index)) else {
            return;
        };
        let mut ids = Vec::new();
        entry
            .layer
            .region(kept.key.0, Containment::Touching, &mut ids);
        if !ids.is_empty() || kept.targets.iter().any(|(key, _)| key.0 == entry.id) {
            self.snap_epoch += 1;
        }
    }
}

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
    targets: Arc<[WorldRect]>,
}

pub const EDGE: SnapKind = SnapKind(Cow::Borrowed("edge"));
pub const SPACING: SnapKind = SnapKind(Cow::Borrowed("spacing"));
pub const ANGLE: SnapKind = SnapKind(Cow::Borrowed("angle"));

impl SnapProvider<Space2d> for EdgeSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.targets = cx.snap_cache().rects;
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
    targets: Arc<[WorldRect]>,
}

impl SnapProvider<Space2d> for SpacingSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.targets = cx.snap_cache().rects;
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
    points: Arc<[DVec2]>,
}

impl SnapProvider<Space2d> for PointSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.points = cx.snap_target_points();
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

/// The segment a candidate lies on.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapSource {
    pub sheet: u64,
    /// In world coordinates.
    pub segment: [DVec2; 2],
}

/// One place the pointer could snap to.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapCandidate {
    pub kind: SnapKind,
    pub position: DVec2,
    /// From the pointer, in pixels.
    pub distance: f64,
    /// The indexed line work it comes from; none for a grid or item point.
    pub source: Option<SnapSource>,
}

/// The snap a Tab cycle chose, held while the pointer stays near where it began.
#[derive(Clone, Debug)]
struct Pin {
    origin: DVec2,
    candidate: SnapCandidate,
}

/// Which kinds are switched off, and the candidate a cycle chose.
#[derive(Clone, Debug, Default)]
pub(crate) struct SnapChoice {
    disabled: Vec<SnapKind>,
    pin: Option<Pin>,
}

impl SnapChoice {
    pub(crate) fn any_disabled(&self) -> bool {
        !self.disabled.is_empty()
    }
}

impl CanvasState {
    pub fn snap_kind_enabled(&self, kind: &SnapKind) -> bool {
        !self.snap_choice.disabled.contains(kind)
    }
    /// Switches one kind of snap on or off for every query.
    pub fn set_snap_kind(&mut self, kind: SnapKind, enabled: bool) {
        let disabled = &mut self.snap_choice.disabled;
        disabled.retain(|k| *k != kind);
        if !enabled {
            disabled.push(kind);
        }
        self.snap_choice.pin = None;
    }
    /// `kinds` without the switched-off ones. An empty list means every
    /// kind, so while any is off it becomes the kinds this crate knows and
    /// those the providers offer at `points`, less the off ones.
    pub(crate) fn enabled_kinds(&self, kinds: Vec<SnapKind>, points: &[DVec2]) -> Vec<SnapKind> {
        if !self.snap_choice.any_disabled() {
            return kinds;
        }
        let mut kinds = kinds;
        if kinds.is_empty() {
            kinds = known_kinds();
            let probe = SnapQuery {
                points: points.to_vec(),
                radius: self.snap_radius,
                units_per_pixel: self.units_per_pixel(),
                kinds: Vec::new(),
            };
            let mut offered = Vec::new();
            for provider in &self.snapping().providers {
                provider.snaps(&probe, &mut offered);
            }
            for snap in offered {
                if !kinds.contains(&snap.kind) {
                    kinds.push(snap.kind);
                }
            }
        }
        kinds.retain(|k| self.snap_kind_enabled(k));
        kinds
    }
    /// Every snap within the snap radius of a world point, nearest first:
    /// the points of the indexed line work, then grid and item points.
    /// Nothing while snapping is off.
    pub fn snap_candidates(&self, world: DVec2) -> Vec<SnapCandidate> {
        if !self.snapping_active() {
            return Vec::new();
        }
        let upp = self.units_per_pixel();
        let wants = |kind: &SnapKind| self.snap_kind_enabled(kind);
        let mut found: Vec<SnapCandidate> = snap_candidates_placed(
            &self.segments,
            world,
            self.snap_radius * upp,
            self.snap_anchor,
            &wants,
        )
        .into_iter()
        .map(|hit| SnapCandidate {
            source: hit
                .sheet
                .zip(hit.segment)
                .map(|(sheet, segment)| SnapSource { sheet, segment }),
            distance: hit.distance / upp.max(f64::MIN_POSITIVE),
            position: hit.position,
            kind: hit.kind,
        })
        .collect();
        let query = SnapQuery {
            points: vec![world],
            radius: self.snap_radius,
            units_per_pixel: upp,
            kinds: Vec::new(),
        };
        let mut others = Vec::new();
        for provider in &self.snapping().providers {
            provider.snaps(&query, &mut others);
        }
        found.extend(
            others
                .into_iter()
                .filter(|s| {
                    s.axes == Axes::ALL
                        && s.distance <= self.snap_radius
                        && !SEGMENT_KINDS.contains(&s.kind)
                        && wants(&s.kind)
                })
                .map(|s| SnapCandidate {
                    kind: s.kind,
                    position: s.position,
                    distance: s.distance,
                    source: None,
                }),
        );
        found.sort_by(|a, b| a.distance.total_cmp(&b.distance));
        found
    }
    /// Steps to the next candidate at the pointer, as Tab does, and holds
    /// it for [`CanvasState::snap`] until the pointer moves more than the
    /// snap radius. The first step from a fresh position goes to the second
    /// nearest, the nearest being what the pointer shows already.
    pub fn cycle_snap(&mut self, world: DVec2) -> Option<&SnapCandidate> {
        let list = self.snap_candidates(world);
        let reach = self.snap_radius * self.units_per_pixel();
        let held = self
            .snap_choice
            .pin
            .take()
            .filter(|p| p.origin.distance(world) <= reach);
        let at = held
            .as_ref()
            .and_then(|p| list.iter().position(|c| same_point(c, &p.candidate)));
        let next = at.map_or(1, |i| i + 1) % list.len().max(1);
        let candidate = list.into_iter().nth(next)?;
        let origin = held.filter(|_| at.is_some()).map_or(world, |p| p.origin);
        let pin = self.snap_choice.pin.insert(Pin { origin, candidate });
        Some(&pin.candidate)
    }
    /// The snap a cycle chose, while `world` is within the radius of where
    /// it began and the query wants its kind.
    pub(crate) fn pinned_snap(&self, world: DVec2, kinds: &[SnapKind]) -> Option<Snap<DVec2>> {
        let upp = self.units_per_pixel();
        let pin = self.snap_choice.pin.as_ref()?;
        let kind = &pin.candidate.kind;
        let near = pin.origin.distance(world) <= self.snap_radius * upp;
        (near && (kinds.is_empty() || kinds.contains(kind)) && self.snap_kind_enabled(kind)).then(
            || {
                let position = pin.candidate.position;
                let foot = *kind == SnapKind::PERPENDICULAR;
                Snap {
                    position,
                    kind: kind.clone(),
                    axes: Axes::ALL,
                    priority: 0,
                    distance: position.distance(world) / upp.max(f64::MIN_POSITIVE),
                    source: 0,
                    guide: self
                        .snap_anchor
                        .filter(|_| foot)
                        .map(|from| [from, position]),
                }
            },
        )
    }
}

/// The same place and kind; the distance moves with the pointer.
fn same_point(a: &SnapCandidate, b: &SnapCandidate) -> bool {
    a.kind == b.kind && a.position.distance(b.position) < 1e-9
}

fn known_kinds() -> Vec<SnapKind> {
    let mut kinds = SEGMENT_KINDS.to_vec();
    kinds.extend([SnapKind::GRID, SnapKind::VERTEX, EDGE, SPACING, ANGLE]);
    kinds
}

/// The shape that marks one kind of snap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Glyph {
    Square,
    Triangle,
    Circle,
    Diamond,
    Cross,
    Plus,
    RightAngle,
    Dot,
    Quarter,
    TangentMark,
}

/// The mark of a kind; none for the kinds shown by their guide line alone.
fn glyph(kind: &SnapKind) -> Option<Glyph> {
    Some(match kind {
        k if *k == SnapKind::ENDPOINT => Glyph::Square,
        k if *k == SnapKind::MIDPOINT => Glyph::Triangle,
        k if *k == SnapKind::CENTER => Glyph::Circle,
        k if *k == SnapKind::NEAREST => Glyph::Diamond,
        k if *k == SnapKind::INTERSECTION => Glyph::Cross,
        k if *k == SnapKind::PERPENDICULAR => Glyph::RightAngle,
        k if *k == SnapKind::VERTEX => Glyph::Plus,
        k if *k == SnapKind::GRID => Glyph::Dot,
        k if *k == SnapKind::QUADRANT => Glyph::Quarter,
        k if *k == SnapKind::TANGENT => Glyph::TangentMark,
        k if [EDGE, SPACING, ANGLE, SnapKind::GUIDE].contains(k) => return None,
        _ => Glyph::Cross,
    })
}

/// The guides and marks of the snaps used, drawn while they hold: one
/// glyph per kind (square endpoint, triangle midpoint, circle centre,
/// diamond nearest, cross crossing, right angle perpendicular, plus
/// vertex, dot grid), and a guide line where the snap has one.
pub(crate) fn snap_marks(snapped: &Snapped<DVec2>, painter: &mut Painter) {
    // Solid accent at one and a half pixels, with end bars, reads over grids and fills.
    let stroke = Stroke::new(Token::Accent, Length::Pixels(1.5));
    let ended = stroke.clone().start(Marker::Bar).end(Marker::Bar);
    let outline = ShapeStyle::stroked(stroke.clone());
    let arm = 5.;
    for snap in snapped.used.iter().flatten() {
        if let Some([a, b]) = snap.guide {
            painter.line(a, b, &ended);
        }
        let Some(glyph) = glyph(&snap.kind) else {
            continue;
        };
        painter.push_pixels(snap.position);
        let at = |x: f64, y: f64| DVec2::new(x, y) * arm;
        let corners = |points: &[(f64, f64)]| -> Vec<DVec2> {
            points.iter().map(|(x, y)| at(*x, *y)).collect()
        };
        match glyph {
            Glyph::Square => painter.rect(
                WorldRect::from_center(DVec2::ZERO, DVec2::splat(arm * 2.)),
                &outline,
            ),
            Glyph::Triangle => {
                painter.polygon(&corners(&[(0., -1.), (1., 1.), (-1., 1.)]), &outline)
            }
            Glyph::Circle => painter.ellipse(DVec2::ZERO, DVec2::splat(arm), &outline),
            Glyph::Diamond => painter.polygon(
                &corners(&[(0., -1.), (1., 0.), (0., 1.), (-1., 0.)]),
                &outline,
            ),
            Glyph::Cross => {
                painter.line(at(-1., -1.), at(1., 1.), &stroke);
                painter.line(at(-1., 1.), at(1., -1.), &stroke);
            }
            Glyph::Plus => {
                painter.line(at(-1., 0.), at(1., 0.), &stroke);
                painter.line(at(0., -1.), at(0., 1.), &stroke);
            }
            Glyph::RightAngle => {
                painter.polyline(&corners(&[(-1., -1.), (-1., 1.), (1., 1.)]), &stroke);
                painter.polygon(
                    &corners(&[(-1., 1.), (-1., 0.), (0., 0.), (0., 1.)]),
                    &outline,
                );
            }
            Glyph::Dot => painter.ellipse(DVec2::ZERO, DVec2::splat(2.), &outline),
            Glyph::Quarter => {
                let arc: Vec<DVec2> = (0..=8)
                    .map(|i| {
                        let a = std::f64::consts::FRAC_PI_2 * i as f64 / 8.;
                        at(a.cos(), a.sin())
                    })
                    .collect();
                painter.polygon(&arc, &outline);
            }
            Glyph::TangentMark => {
                painter.line(at(-1., 0.), at(1., 0.), &stroke);
                painter.line(at(0., 0.), at(0., 1.), &stroke);
            }
        }
        painter.pop_transform();
    }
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

    #[test]
    fn kept_targets_follow_edits_and_the_view() {
        fn square(x: f64) -> Rect {
            let rect = WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 20., 20.));
            Rect::new(rect, ShapeStyle::filled(Token::Accent))
        }
        let mut layer = ItemLayer::new();
        layer.insert(ItemId(1), square(0.));
        let mut state = CanvasState::default()
            .with_layer(LayerId(0), LayerProps::new("items"), layer)
            .with_view(graphite_ui_view::View2d::default(), DVec2::new(100., 100.));
        let near = |state: &mut CanvasState, x: f64| {
            state.prepare_snapping(None);
            let at = DVec2::new(x + 1., 19.);
            state.snap(vec![at], vec![SnapKind::VERTEX]).apply(at)
        };
        type Change = fn(&mut CanvasState);
        // (change, query beside the corner at x + 20, where it lands)
        let cases: [(Change, f64, DVec2); 3] = [
            (|_| {}, 19., DVec2::new(20., 20.)),
            (
                |s| {
                    s.layer_mut::<ItemLayer>(LayerId(0))
                        .unwrap()
                        .insert(ItemId(1), square(30.))
                },
                49.,
                DVec2::new(50., 20.),
            ),
            (
                |s| s.view.center = DVec2::new(500., 0.),
                49.,
                DVec2::new(50., 19.),
            ),
        ];
        for (i, (change, x, expected)) in cases.into_iter().enumerate() {
            change(&mut state);
            let landed = near(&mut state, x);
            assert!((landed - expected).length() < 1e-9, "case {i}: {landed}");
        }
    }

    fn square_state() -> CanvasState {
        let square = [
            DVec2::ZERO,
            DVec2::new(10., 0.),
            DVec2::new(10., 10.),
            DVec2::new(0., 10.),
        ];
        let diagonal = [DVec2::ZERO, DVec2::new(10., 10.)];
        let cross = [DVec2::new(0., 4.), DVec2::new(10., 4.)];
        let index = crate::segments::SegmentIndex::from_polylines([
            (&square[..], true),
            (&diagonal[..], false),
            (&cross[..], false),
        ]);
        let mut state = CanvasState {
            segments: vec![crate::segments::Placed {
                sheet: 3,
                index: std::sync::Arc::new(index),
                to_world: glam::DAffine2::IDENTITY,
            }],
            size: DVec2::new(400., 400.),
            snap_radius: 1.5,
            ..CanvasState::default()
        };
        state.view.center = DVec2::new(5., 5.);
        state
    }

    #[test]
    fn tab_cycles_candidates_and_holds_until_the_pointer_leaves() {
        let mut state = square_state();
        state.prepare_snapping(None);
        let at = DVec2::new(4.2, 3.9);
        let kinds = |state: &CanvasState| -> Vec<SnapKind> {
            state
                .snap_candidates(at)
                .into_iter()
                .map(|c| c.kind)
                .collect()
        };
        assert_eq!(
            kinds(&state),
            [
                SnapKind::NEAREST,
                SnapKind::INTERSECTION,
                SnapKind::MIDPOINT,
                SnapKind::MIDPOINT
            ]
        );
        let source = state.snap_candidates(at)[2].source.clone();
        assert_eq!(source.map(|s| s.sheet), Some(3));
        let all = vec![];
        // Tab from fresh goes to the second, then on, and wraps.
        let steps: Vec<_> = (0..4)
            .map(|_| state.cycle_snap(at).map(|c| c.kind.clone()))
            .collect();
        let want = [
            SnapKind::INTERSECTION,
            SnapKind::MIDPOINT,
            SnapKind::MIDPOINT,
            SnapKind::NEAREST,
        ];
        assert_eq!(steps, want.map(Some));
        // The chosen nearest holds for a nearby pointer and not a far one.
        let held = state.snap(vec![at + DVec2::splat(0.1)], all.clone());
        assert_eq!(
            held.used[0].as_ref().map(|s| s.kind.clone()),
            Some(SnapKind::NEAREST)
        );
        let far = state.snap(vec![DVec2::new(9.9, 0.1)], all.clone());
        assert_eq!(
            far.used[0].as_ref().map(|s| s.kind.clone()),
            Some(SnapKind::ENDPOINT)
        );
        // Switching a kind off removes it from candidates and queries.
        state.set_snap_kind(SnapKind::INTERSECTION, false);
        assert!(
            !state
                .snap_candidates(at)
                .iter()
                .any(|c| c.kind == SnapKind::INTERSECTION)
        );
        assert!(!state.snap_kind_enabled(&SnapKind::INTERSECTION));
        let off = state.snap(vec![at], all);
        assert_ne!(
            off.used[0].as_ref().map(|s| s.kind.clone()),
            Some(SnapKind::INTERSECTION)
        );
    }

    const APP: SnapKind = SnapKind(Cow::Borrowed("app"));

    /// Offers a snap of an application kind at the point itself.
    struct Custom;
    impl SnapProvider<Space2d> for Custom {
        fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
            if query.wants(&APP) {
                out.push(Snap {
                    position: query.points[0],
                    kind: APP,
                    axes: Axes::ALL,
                    priority: 0,
                    distance: 0.,
                    source: 0,
                    guide: None,
                });
            }
        }
    }

    #[test]
    fn switching_a_kind_off_keeps_custom_kinds() {
        let at = DVec2::new(4.2, 3.9);
        // (kind switched off, kind that wins; the segment pick prefers a crossing to the nearest)
        for (off, wins) in [(SnapKind::NEAREST, APP), (APP, SnapKind::INTERSECTION)] {
            let mut state = square_state();
            state.snapping.get_mut().providers.push(Box::new(Custom));
            state.prepare_snapping(None);
            state.set_snap_kind(off, false);
            let got = state.snap(vec![at], vec![]);
            assert_eq!(got.used[0].as_ref().map(|s| s.kind.clone()), Some(wins));
        }
    }

    #[test]
    fn cycling_survives_a_moving_pointer_and_edge_cases() {
        let mut state = square_state();
        state.prepare_snapping(None);
        let at = DVec2::new(4.2, 3.9);
        let kind = |s: Option<&SnapCandidate>| s.map(|c| c.kind.clone());
        assert_eq!(kind(state.cycle_snap(at)), Some(SnapKind::INTERSECTION));
        // A small move changes every distance, not the choice made.
        let nudged = at + DVec2::new(0.05, 0.);
        assert_eq!(kind(state.cycle_snap(nudged)), Some(SnapKind::MIDPOINT));
        // Nothing in reach: no choice and no hold.
        assert_eq!(kind(state.cycle_snap(DVec2::new(30., 30.))), None);
        // Snapping off: no candidates.
        state.snap_enabled = false;
        assert_eq!(kind(state.cycle_snap(at)), None);
        assert!(state.snap_candidates(at).is_empty());
    }

    #[test]
    fn every_kind_has_its_own_mark() {
        let kinds = [
            SnapKind::ENDPOINT,
            SnapKind::MIDPOINT,
            SnapKind::CENTER,
            SnapKind::NEAREST,
            SnapKind::INTERSECTION,
            SnapKind::PERPENDICULAR,
            SnapKind::VERTEX,
            SnapKind::GRID,
            SnapKind::QUADRANT,
            SnapKind::TANGENT,
        ];
        let glyphs: Vec<_> = kinds.iter().map(glyph).collect();
        for (i, g) in glyphs.iter().enumerate() {
            assert!(g.is_some(), "{:?}", kinds[i]);
            assert!(!glyphs[..i].contains(g), "{:?} repeats a mark", kinds[i]);
        }
        for guide_only in [EDGE, SPACING, ANGLE] {
            assert_eq!(glyph(&guide_only), None);
        }
    }
}
