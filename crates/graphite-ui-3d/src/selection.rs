//! Selection: sets of elements per layer as index ranges, region selection
//! by box or lasso computed from the scene's geometry, and the tool that
//! drags the region.
use crate::camera::Camera;
use crate::cloud::PointCloud;
use crate::nav::{Overlay, Space3d, ToolContext};
use crate::scene::{Aabb, Content, LayerId, Scene};
use crate::section::Cuts;
use crate::viewport::{Element, Pick};
use crate::volume::{BRICK, Volume, VolumeStyle};
use glam::{DAffine3, DVec2, DVec3};
use graphite_ui_view::{
    Button, Containment, Flow, ModifierPolicy, Modifiers, SelectGesture, SelectOp, SelectionPolicy,
    Tool, ToolEvent, ViewInput,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// Sorted, disjoint, non-adjacent index ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ranges(Vec<Range<usize>>);

impl Ranges {
    pub fn from_indices(indices: impl IntoIterator<Item = usize>) -> Self {
        let mut sorted: Vec<usize> = indices.into_iter().collect();
        sorted.sort_unstable();
        sorted.dedup();
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for index in sorted {
            match ranges.last_mut() {
                Some(last) if last.end == index => last.end += 1,
                _ => ranges.push(index..index + 1),
            }
        }
        Self(ranges)
    }
    /// The indices of `ranges`, in any order and overlapping.
    pub(crate) fn from_ranges(mut ranges: Vec<Range<usize>>) -> Self {
        ranges.retain(|range| !range.is_empty());
        ranges.sort_unstable_by_key(|range| range.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
        for range in ranges {
            match merged.last_mut() {
                Some(last) if last.end >= range.start => last.end = last.end.max(range.end),
                _ => merged.push(range),
            }
        }
        Self(merged)
    }
    pub fn ranges(&self) -> &[Range<usize>] {
        &self.0
    }
    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().flat_map(Clone::clone)
    }
    pub fn contains(&self, index: usize) -> bool {
        let at = self.0.partition_point(|range| range.end <= index);
        self.0.get(at).is_some_and(|range| range.contains(&index))
    }
    pub fn len(&self) -> usize {
        self.0.iter().map(ExactSizeIterator::len).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Whether any index in `range` is held.
    pub fn overlaps(&self, range: Range<usize>) -> bool {
        let at = self.0.partition_point(|held| held.end <= range.start);
        self.0.get(at).is_some_and(|held| held.start < range.end)
    }
    /// The indices `keep` admits from whether each set holds them.
    fn combine(&self, other: &Self, keep: impl Fn(bool, bool) -> bool) -> Self {
        let mut edges: Vec<usize> = (self.0.iter().chain(&other.0))
            .flat_map(|range| [range.start, range.end])
            .collect();
        edges.sort_unstable();
        edges.dedup();
        let mut out: Vec<Range<usize>> = Vec::new();
        for pair in edges.windows(2) {
            if !keep(self.contains(pair[0]), other.contains(pair[0])) {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.end == pair[0] => last.end = pair[1],
                _ => out.push(pair[0]..pair[1]),
            }
        }
        Self(out)
    }
}

/// How much of what it hits a click or region selects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum SelectGranularity {
    /// Points, segments and triangles one by one.
    #[default]
    Element,
    /// A segment's whole polyline; kinds without groups select elements.
    Group,
    /// The whole layer.
    Layer,
}

/// Whether a region selects what is hidden behind nearer geometry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Occlusion {
    /// Everything the region holds.
    #[default]
    All,
    /// Only elements drawn in the frame on screen inside the region.
    VisibleOnly,
}

/// Selected elements per layer, by the index a pick reports, and whole
/// layers. The viewport holds one; the application may set it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionSet {
    elements: BTreeMap<LayerId, Ranges>,
    layers: BTreeSet<LayerId>,
}

impl SelectionSet {
    pub fn new() -> Self {
        Self::default()
    }
    /// The element a pick found; a cap is not an element of its solid, so
    /// it selects nothing.
    pub fn from_pick(pick: &Pick) -> Self {
        let mut set = Self::new();
        if !matches!(pick.element, Element::Cap { .. }) {
            set.insert(pick.layer, [index_of(pick.element)]);
        }
        set
    }
    pub fn insert(&mut self, layer: LayerId, indices: impl IntoIterator<Item = usize>) {
        self.insert_ranges(layer, Ranges::from_indices(indices));
    }
    fn insert_ranges(&mut self, layer: LayerId, added: Ranges) {
        if added.is_empty() {
            return;
        }
        let ranges = self.elements.entry(layer).or_default();
        *ranges = ranges.combine(&added, |a, b| a || b);
    }
    pub fn insert_layer(&mut self, layer: LayerId) {
        self.layers.insert(layer);
    }
    /// The selected elements of `layer`, not counting a whole-layer selection.
    pub fn elements(&self, layer: LayerId) -> Option<&Ranges> {
        self.elements.get(&layer)
    }
    pub fn element_layers(&self) -> impl Iterator<Item = (LayerId, &Ranges)> {
        self.elements.iter().map(|(id, ranges)| (*id, ranges))
    }
    pub fn contains_layer(&self, layer: LayerId) -> bool {
        self.layers.contains(&layer)
    }
    /// Layers selected whole.
    pub fn layers(&self) -> impl Iterator<Item = LayerId> + '_ {
        self.layers.iter().copied()
    }
    pub fn contains(&self, layer: LayerId, index: usize) -> bool {
        self.layers.contains(&layer) || self.elements.get(&layer).is_some_and(|r| r.contains(index))
    }
    /// The number of elements selected one by one.
    pub fn len(&self) -> usize {
        self.elements.values().map(Ranges::len).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.elements.is_empty() && self.layers.is_empty()
    }
    /// Applies `op` with `hits`; `true` when anything changed.
    pub fn apply(&mut self, op: SelectOp, hits: &Self) -> bool {
        let keep = |a: bool, b: bool| match op {
            SelectOp::Replace => b,
            SelectOp::Add => a || b,
            SelectOp::Remove => a && !b,
            SelectOp::Toggle => a != b,
        };
        let ids: BTreeSet<LayerId> = (self.elements.keys().chain(hits.elements.keys()))
            .copied()
            .collect();
        let empty = Ranges::default();
        let elements = ids
            .into_iter()
            .map(|id| {
                let (a, b) = (self.elements.get(&id), hits.elements.get(&id));
                let combined = a.unwrap_or(&empty).combine(b.unwrap_or(&empty), keep);
                (id, combined)
            })
            .filter(|(_, ranges)| !ranges.is_empty())
            .collect();
        let layers = (self.layers.iter().chain(&hits.layers))
            .copied()
            .filter(|id| keep(self.layers.contains(id), hits.layers.contains(id)))
            .collect();
        let next = Self { elements, layers };
        let changed = next != *self;
        *self = next;
        changed
    }

    /// Only what both sets hold; a layer selected whole in one set keeps the
    /// other's elements of it.
    pub fn intersect(&self, other: &Self) -> Self {
        let ids: BTreeSet<LayerId> = (self.elements.keys().chain(other.elements.keys()))
            .copied()
            .collect();
        let elements = ids
            .into_iter()
            .filter_map(|id| {
                let kept = match (self.elements.get(&id), other.elements.get(&id)) {
                    (Some(a), Some(b)) => a.combine(b, |a, b| a && b),
                    (Some(a), None) if other.layers.contains(&id) => a.clone(),
                    (None, Some(b)) if self.layers.contains(&id) => b.clone(),
                    _ => return None,
                };
                (!kept.is_empty()).then_some((id, kept))
            })
            .collect();
        let layers = self.layers.intersection(&other.layers).copied().collect();
        Self { elements, layers }
    }

    /// The set grown to `granularity`: polylines for their segments, or
    /// whole layers for any of their elements.
    pub fn widen(&self, scene: &Scene, granularity: SelectGranularity) -> Self {
        let mut out = self.clone();
        match granularity {
            SelectGranularity::Element => {}
            SelectGranularity::Layer => {
                out.layers.extend(self.elements.keys().copied());
                out.elements.clear();
            }
            SelectGranularity::Group => {
                for (id, ranges) in &self.elements {
                    let Some(Content::Lines { lines, .. }) = scene.get(*id).map(|l| &l.content)
                    else {
                        continue;
                    };
                    let polylines: BTreeSet<usize> = ranges
                        .indices()
                        .filter_map(|i| lines.polyline_of(i))
                        .collect();
                    let segments = polylines
                        .into_iter()
                        .flat_map(|p| lines.polyline_segments(p));
                    out.insert(*id, segments);
                }
            }
        }
        out
    }

    /// Where the selection is: the middle of its elements' bounds.
    pub fn center(&self, scene: &Scene) -> Option<DVec3> {
        let mut bounds = crate::scene::Aabb::EMPTY;
        for id in &self.layers {
            bounds = bounds.union(scene.get(*id)?.bounds());
        }
        for (id, ranges) in &self.elements {
            let Some(layer) = scene.get(*id) else {
                continue;
            };
            let points = ranges.indices().filter_map(|index| layer.position(index));
            bounds = bounds.union(crate::scene::Aabb::from_points(points));
        }
        (!bounds.is_empty()).then(|| bounds.center())
    }
}

/// The index a pick's element has in its layer.
pub(crate) fn index_of(element: Element) -> usize {
    match element {
        Element::Point(index)
        | Element::Triangle(index)
        | Element::Glyph(index)
        | Element::Voxel(index) => index,
        Element::Segment { index, .. } | Element::Cell { index, .. } => index,
        Element::Cap { triangle, .. } => triangle,
    }
}

/// A screen region in logical pixels.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Region {
    Box {
        from: DVec2,
        to: DVec2,
    },
    /// A closed outline.
    Lasso(Vec<DVec2>),
}

impl Region {
    pub fn outline(&self) -> Vec<DVec2> {
        match self {
            Self::Box { from, to } => vec![
                *from,
                DVec2::new(to.x, from.y),
                *to,
                DVec2::new(from.x, to.y),
            ],
            Self::Lasso(points) => points.clone(),
        }
    }
    pub fn gesture(&self) -> SelectGesture {
        match self {
            Self::Box { from, to } => SelectGesture::Box {
                from: *from,
                to: *to,
            },
            Self::Lasso(_) => SelectGesture::Click,
        }
    }
}

/// A closed outline with its bounds, for inside and crossing tests.
pub(crate) struct Outline {
    pub(crate) points: Vec<DVec2>,
    low: DVec2,
    high: DVec2,
}

impl Outline {
    pub(crate) fn new(points: Vec<DVec2>) -> Self {
        let low = points.iter().fold(DVec2::INFINITY, |a, b| a.min(*b));
        let high = points.iter().fold(DVec2::NEG_INFINITY, |a, b| a.max(*b));
        Self { points, low, high }
    }
    fn edges(&self) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
        let n = self.points.len();
        (0..n).map(move |i| (self.points[i], self.points[(i + 1) % n]))
    }
    /// Even-odd: holds for a point inside the outline.
    pub(crate) fn holds(&self, p: DVec2) -> bool {
        if p.cmplt(self.low).any() || p.cmpgt(self.high).any() {
            return false;
        }
        self.edges().fold(false, |inside, (a, b)| {
            let crosses =
                (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) * (b.x - a.x) / (b.y - a.y);
            inside != crosses
        })
    }
    fn crosses(&self, from: DVec2, to: DVec2) -> bool {
        self.edges().any(|(a, b)| segments_cross(from, to, a, b))
    }
    /// Whether a shape with `corners`, closed if `closed`, is selected.
    fn selects(&self, corners: &[DVec2], closed: bool, touching: bool) -> bool {
        let inside = corners.iter().filter(|c| self.holds(**c)).count();
        if inside == corners.len() {
            return true;
        }
        if !touching {
            return false;
        }
        if inside > 0 {
            return true;
        }
        let n = corners.len();
        let edges = if closed { n } else { n - 1 };
        (0..edges).any(|i| self.crosses(corners[i], corners[(i + 1) % n]))
            || (closed && n > 2 && Outline::new(corners.to_vec()).holds(self.points[0]))
    }
}

fn segments_cross(p: DVec2, q: DVec2, a: DVec2, b: DVec2) -> bool {
    let side = |o: DVec2, d: DVec2, x: DVec2| d.perp_dot(x - o);
    let (d1, d2) = (side(a, b - a, p), side(a, b - a, q));
    let (d3, d4) = (side(p, q - p, a), side(p, q - p, b));
    (d1 > 0.) != (d2 > 0.) && (d3 > 0.) != (d4 > 0.)
}

/// What `region` holds of the scene's visible, pickable layers as `camera`
/// sees them in a frame of `size`: chunk and brick bounds first, then
/// elements, points and voxels on every core. `containment` is `Inside` or `Touching`; a
/// directional one is resolved from the region first.
pub fn select_region(
    scene: &Scene,
    camera: &Camera,
    size: DVec2,
    region: &Region,
    containment: Containment,
) -> SelectionSet {
    let touching = containment.resolve(&region.gesture()) == Containment::Touching;
    let outline = Outline::new(region.outline());
    let mut set = SelectionSet::new();
    if outline.points.len() < 3 {
        return set;
    }
    let (cuts, _) = Cuts::resolve(scene.sections(), camera.eye);
    let screen = |p: DVec3| camera.project(p, size).map(|p| p.truncate());
    for layer in scene.layers() {
        if !layer.visible
            || !layer.pickable
            || layer.reference
            || !may_show(layer.bounds(), DAffine3::IDENTITY, &outline, camera, size)
        {
            continue;
        }
        let cuts = if layer.clipped { cuts } else { Cuts::default() };
        // Each instance is selected by the same element indices.
        for (_, place) in layer.placements() {
            let world = |p: DVec3| place.transform_point3(p);
            let kept =
                |corners: &[DVec3]| corners.iter().any(|c| cuts.keeps(world(*c) - camera.eye));
            let at = |p: DVec3| screen(world(p));
            let hits: Vec<usize> = match &layer.content {
                Content::Points { cloud, .. } => {
                    points_in(cloud, place, &outline, camera, size, &cuts)
                }
                Content::Glyphs { glyphs, .. } => {
                    points_in(glyphs.points(), place, &outline, camera, size, &cuts)
                }
                Content::Lines { lines, .. } => (0..lines.segments().len())
                    .filter(|i| {
                        let Some(ends) = lines.segment(*i).filter(|ends| kept(ends)) else {
                            return false;
                        };
                        let [Some(a), Some(b)] = ends.map(at) else {
                            return false;
                        };
                        outline.selects(&[a, b], false, touching)
                    })
                    .collect(),
                Content::Volume { volume, style } => {
                    let runs = voxels_in(volume, style, place, &outline, camera, size, &cuts);
                    set.insert_ranges(layer.id, Ranges::from_ranges(runs));
                    continue;
                }
                content => (0..content.mesh().map_or(0, |mesh| mesh.len()))
                    .filter(|i| {
                        let Some(mesh) = content.mesh() else {
                            return false;
                        };
                        let Some(corners) = mesh.triangle(*i).filter(|c| kept(c)) else {
                            return false;
                        };
                        let [Some(a), Some(b), Some(c)] = corners.map(at) else {
                            return false;
                        };
                        outline.selects(&[a, b, c], true, touching)
                    })
                    .collect(),
            };
            set.insert(layer.id, hits);
        }
    }
    set
}

/// Whether `bounds` placed by `place` may show inside the outline: false
/// only when all its corners are in front and project clear of it.
fn may_show(
    bounds: Aabb,
    place: DAffine3,
    outline: &Outline,
    camera: &Camera,
    size: DVec2,
) -> bool {
    let corners = bounds
        .transformed(place)
        .corners()
        .map(|c| camera.project(c, size));
    if corners.iter().any(Option::is_none) {
        return true;
    }
    let (low, high) = corners
        .iter()
        .flatten()
        .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(l, h), c| {
            (l.min(c.truncate()), h.max(c.truncate()))
        });
    low.cmple(outline.high).all() && high.cmpge(outline.low).all()
}

/// `one(job)` for each of `jobs`, spread over every core.
fn on_every_core<T: Send>(jobs: usize, one: impl Fn(usize) -> Vec<T> + Sync) -> Vec<T> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(jobs.max(1));
    let worker = |first: usize| {
        (first..jobs)
            .step_by(workers)
            .flat_map(&one)
            .collect::<Vec<T>>()
    };
    if workers <= 1 {
        return worker(0);
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|first| scope.spawn(move || worker(first)))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
    })
}

/// The points of `cloud` inside the outline, chunk by chunk on every core.
fn points_in(
    cloud: &PointCloud,
    place: DAffine3,
    outline: &Outline,
    camera: &Camera,
    size: DVec2,
    cuts: &Cuts,
) -> Vec<usize> {
    let chunks = cloud.chunks();
    on_every_core(chunks.len(), |at| {
        let chunk = &chunks[at];
        if !may_show(chunk.bounds(), place, outline, camera, size) {
            return Vec::new();
        }
        let mut found = Vec::new();
        for (slot, offset) in chunk.positions().iter().enumerate() {
            let world = place.transform_point3(chunk.origin() + offset.as_dvec3());
            if (cuts.is_empty() || cuts.keeps(world - camera.eye))
                && camera
                    .project(world, size)
                    .is_some_and(|p| outline.holds(p.truncate()))
            {
                found.push(chunk.index(slot));
            }
        }
        found
    })
}

/// Runs of the grid points of `volume` inside the outline that its style
/// shows: those with values, and for a march only those its transfer
/// function leaves visible; brick by brick on every core.
fn voxels_in(
    volume: &Volume,
    style: &VolumeStyle,
    place: DAffine3,
    outline: &Outline,
    camera: &Camera,
    size: DVec2,
    cuts: &Cuts,
) -> Vec<Range<usize>> {
    let dims = volume.dims();
    let bricks = dims.map(|n| (n - 1).div_ceil(BRICK));
    let transfer = match style {
        VolumeStyle::RayMarch(transfer) => {
            let [low, high] = (transfer.range).unwrap_or(volume.range().map(f64::from));
            Some((transfer, low, (high - low).max(f64::MIN_POSITIVE)))
        }
        _ => None,
    };
    let shown = |value: f32| {
        value.is_finite()
            && transfer.is_none_or(|(transfer, low, span)| {
                transfer.alpha(((f64::from(value) - low) / span) as f32) > 0.
            })
    };
    let spacing = volume.spacing().as_dvec3();
    let local = |at: [usize; 3]| volume.origin() + DVec3::from(at.map(|v| v as f64)) * spacing;
    on_every_core(bricks.iter().product(), |brick| {
        let b = [
            brick % bricks[0],
            brick / bricks[0] % bricks[1],
            brick / bricks[0] / bricks[1],
        ];
        // Bricks share their faces' points; each takes its low faces.
        let span = |axis: usize| {
            let end = if b[axis] + 1 == bricks[axis] {
                dims[axis]
            } else {
                (b[axis] + 1) * BRICK
            };
            b[axis] * BRICK..end
        };
        let [xs, ys, zs] = [span(0), span(1), span(2)];
        let corner = |pick: fn(&Range<usize>) -> usize| local([pick(&xs), pick(&ys), pick(&zs)]);
        let bounds = Aabb {
            min: corner(|r| r.start),
            max: corner(|r| r.end - 1),
        };
        let mut runs: Vec<Range<usize>> = Vec::new();
        if !may_show(bounds, place, outline, camera, size) {
            return runs;
        }
        for z in zs {
            for y in ys.clone() {
                for x in xs.clone() {
                    let value = volume.value([x, y, z]).unwrap_or(f32::NAN);
                    let world = place.transform_point3(local([x, y, z]));
                    let inside = shown(value)
                        && (cuts.is_empty() || cuts.keeps(world - camera.eye))
                        && camera
                            .project(world, size)
                            .is_some_and(|p| outline.holds(p.truncate()));
                    if !inside {
                        continue;
                    }
                    let index = x + dims[0] * (y + dims[1] * z);
                    match runs.last_mut() {
                        Some(run) if run.end == index => run.end += 1,
                        _ => runs.push(index..index + 1),
                    }
                }
            }
        }
        runs
    })
}

/// Selects by dragging a box, or a lasso when built with [`Self::lasso`];
/// a click is left to the bindings, which select what it hits.
pub struct SelectTool {
    lasso: bool,
    pub containment: Containment,
    pub policy: ModifierPolicy,
    path: Vec<DVec2>,
    dragging: bool,
}

/// Pixels a press moves before it drags a region.
const DRAG: f64 = 3.;

impl Default for SelectTool {
    fn default() -> Self {
        Self {
            lasso: false,
            containment: Containment::Directional,
            policy: ModifierPolicy::default(),
            path: Vec::new(),
            dragging: false,
        }
    }
}

impl SelectTool {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn lasso(mut self) -> Self {
        self.lasso = true;
        self
    }
    fn region(&self) -> Option<Region> {
        let (&from, &to) = (self.path.first()?, self.path.last()?);
        Some(if self.lasso {
            Region::Lasso(self.path.clone())
        } else {
            Region::Box { from, to }
        })
    }
    fn end(&mut self, cx: &mut ToolContext) -> bool {
        let had = !self.path.is_empty();
        self.path.clear();
        self.dragging = false;
        cx.set_overlay(Overlay::default());
        had
    }
}

impl Tool<Space3d> for SelectTool {
    fn id(&self) -> &str {
        if self.lasso {
            "lasso-select"
        } else {
            "box-select"
        }
    }

    fn event(&mut self, event: &ToolEvent<DVec3>, cx: &mut ToolContext) -> Flow {
        match &event.input {
            ViewInput::Down {
                button: Button::Left,
                position,
                modifiers,
                ..
            } if *modifiers == Modifiers::NONE
                || self.policy.rules.iter().any(|(m, _)| m == modifiers) =>
            {
                self.path = vec![*position];
                self.dragging = false;
                Flow::Consumed
            }
            ViewInput::Move { position, .. } if !self.path.is_empty() => {
                self.dragging |= position.distance(self.path[0]) >= DRAG;
                if self.lasso {
                    self.path.push(*position);
                } else {
                    self.path.truncate(1);
                    self.path.push(*position);
                }
                if self.dragging {
                    let outline = self.region().map(|r| r.outline()).unwrap_or_default();
                    cx.set_overlay(Overlay {
                        outline,
                        ..Overlay::default()
                    });
                }
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                modifiers,
                ..
            } if !self.path.is_empty() => {
                let dragged = self.dragging;
                if dragged && let Some(region) = self.region() {
                    let op = self.policy.op(*modifiers, &region.gesture());
                    cx.select_region(region, self.containment, op);
                }
                self.end(cx);
                if dragged { Flow::Consumed } else { Flow::Pass }
            }
            _ => Flow::Pass,
        }
    }

    fn cancel(&mut self, cx: &mut ToolContext) -> bool {
        self.end(cx)
    }

    fn deactivate(&mut self, cx: &mut ToolContext) {
        self.end(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Projection, turntable};
    use crate::scene::{Layer, Mesh, MeshStyle, PointStyle};

    #[test]
    fn ranges_combine_by_the_selection_ops() {
        let a = Ranges::from_indices([1, 2, 3, 7, 8]);
        let b = Ranges::from_indices([3, 4, 8, 9]);
        assert_eq!(a.ranges(), [1..4, 7..9]);
        for (op, expected) in [
            (SelectOp::Replace, vec![3, 4, 8, 9]),
            (SelectOp::Add, vec![1, 2, 3, 4, 7, 8, 9]),
            (SelectOp::Remove, vec![1, 2, 7]),
            (SelectOp::Toggle, vec![1, 2, 4, 7, 9]),
        ] {
            let mut set = SelectionSet::new();
            set.insert(LayerId(1), a.indices());
            set.insert_layer(LayerId(5));
            let mut hits = SelectionSet::new();
            hits.insert(LayerId(1), b.indices());
            assert!(set.apply(op, &hits), "{op:?}");
            let found: Vec<_> = set.elements(LayerId(1)).unwrap().indices().collect();
            assert_eq!(found, expected, "{op:?}");
            let whole = set.layers().next().is_some();
            assert_eq!(
                whole,
                matches!(op, SelectOp::Add | SelectOp::Remove | SelectOp::Toggle)
            );
        }
    }

    #[test]
    fn intersect_keeps_elements_of_layers_selected_whole_on_either_side() {
        let mut whole = SelectionSet::new();
        whole.insert_layer(LayerId(1));
        let mut some = SelectionSet::new();
        some.insert(LayerId(1), [2, 3]);
        for (a, b) in [(&whole, &some), (&some, &whole)] {
            let both = a.intersect(b);
            let found: Vec<_> = both.elements(LayerId(1)).unwrap().indices().collect();
            assert_eq!(found, [2, 3]);
            assert!(!both.contains_layer(LayerId(1)));
        }
    }

    /// A row of points at x = 0..10, a floor of two triangles under it and
    /// a volume under that valued by x, whose march shows x from 3, seen
    /// from straight above, orthographic, one unit to ten pixels.
    fn scene_and_camera() -> (Scene, Camera, DVec2) {
        let origin = DVec3::new(500_000., 6_400_000., 50.);
        let row: Vec<DVec3> = (0..10)
            .map(|x| origin + DVec3::new(f64::from(x), 0., 0.))
            .collect();
        let floor = Mesh::grid(
            origin - DVec3::new(0., 1., 1.),
            DVec2::new(9., 2.),
            [2, 2],
            &[0.; 4],
        );
        let scene = Scene::new()
            .with(Layer::points(
                "row",
                PointCloud::from_world(&row),
                PointStyle::default(),
            ))
            .with(Layer::mesh("floor", floor, MeshStyle::default()))
            .with(Layer::volume(
                "block",
                Volume::new(
                    [10, 2, 2],
                    glam::Vec3::new(1., 0.1, 1.),
                    crate::volume::VolumeData::U8((0..40).map(|i| i % 10).collect()),
                )
                .with_origin(origin - DVec3::Z * 3.),
                VolumeStyle::RayMarch(crate::volume::TransferFunction::new(
                    crate::scene::Ramp::Viridis,
                    [(0., 0.), (0.3, 0.), (0.31, 1.)],
                )),
            ));
        let size = DVec2::new(200., 100.);
        let mut camera = Camera {
            projection: Projection::Orthographic,
            height: 10.,
            ..Camera::default()
        };
        camera.set_axes(turntable(
            -std::f64::consts::FRAC_PI_2,
            std::f64::consts::FRAC_PI_2,
        ));
        camera.eye = origin + DVec3::new(4.5, 0., 100.);
        (scene, camera, size)
    }

    #[test]
    fn regions_select_by_containment() {
        let (scene, camera, size) = scene_and_camera();
        let x = |world: f64| 100. + (world - 4.5) * 10.;
        let rows = |set: &SelectionSet| -> (Vec<usize>, usize, usize) {
            let points = set
                .elements(LayerId(1))
                .map(|r| r.indices().collect())
                .unwrap_or_default();
            let count = |id| set.elements(LayerId(id)).map_or(0, Ranges::len);
            (points, count(2), count(3))
        };
        let wide = |from: f64, to: f64| Region::Box {
            from: DVec2::new(x(from), 0.),
            to: DVec2::new(x(to), 100.),
        };
        let lasso = Region::Lasso(vec![
            DVec2::new(x(1.5), 40.),
            DVec2::new(x(4.5), 40.),
            DVec2::new(x(4.5), 60.),
            DVec2::new(x(3.), 56.),
            DVec2::new(x(1.5), 60.),
        ]);
        // Voxels: x = 3 and 4, or 3 to 9, at each of four y and z.
        for (region, containment, points, triangles, voxels) in [
            (
                wide(1.5, 4.5),
                Containment::Directional,
                vec![2, 3, 4],
                0,
                8,
            ),
            (
                wide(4.5, 1.5),
                Containment::Directional,
                vec![2, 3, 4],
                2,
                8,
            ),
            (
                wide(-1., 10.),
                Containment::Inside,
                (0..10).collect(),
                2,
                28,
            ),
            (wide(1.5, 4.5), Containment::Touching, vec![2, 3, 4], 2, 8),
            (lasso, Containment::Directional, vec![2, 3, 4], 0, 8),
        ] {
            let set = select_region(&scene, &camera, size, &region, containment);
            assert_eq!(
                rows(&set),
                (points, triangles, voxels),
                "{region:?} {containment:?}"
            );
        }
        let mut cut = scene.clone();
        let origin = DVec3::new(500_000., 6_400_000., 50.);
        cut.set_sections([crate::section::Section::plane(
            origin + DVec3::X * 2.5,
            DVec3::X,
        )]);
        let set = select_region(&cut, &camera, size, &wide(-1., 10.), Containment::Inside);
        assert_eq!(
            rows(&set),
            ((3..10).collect(), 2, 28),
            "a section hides the rest"
        );
    }

    #[test]
    fn granularity_widens_and_what_is_seen_narrows() {
        use crate::lines::{LineSet, LineStyle, Polyline};
        let run = |x: f64, n: usize| {
            Polyline::new(
                (0..n)
                    .map(|i| DVec3::new(x, i as f64, 0.))
                    .collect::<Vec<_>>(),
            )
        };
        let lines = LineSet::from_polylines([run(0., 3), run(5., 2)]);
        let scene = Scene::new()
            .with(Layer::points(
                "dots",
                PointCloud::from_world(&[DVec3::ZERO; 6]),
                PointStyle::default(),
            ))
            .with(Layer::lines("runs", lines, LineStyle::default()));
        let mut hits = SelectionSet::new();
        hits.insert(LayerId(1), [3]);
        hits.insert(LayerId(2), [1]);
        let listed = |set: &SelectionSet, id| -> Vec<usize> {
            set.elements(LayerId(id))
                .map(|r| r.indices().collect())
                .unwrap_or_default()
        };
        for (granularity, dots, runs, layers) in [
            (SelectGranularity::Element, vec![3], vec![1], 0),
            (SelectGranularity::Group, vec![3], vec![0, 1], 0),
            (SelectGranularity::Layer, vec![], vec![], 2),
        ] {
            let wide = hits.widen(&scene, granularity);
            let found = (listed(&wide, 1), listed(&wide, 2), wide.layers().count());
            assert_eq!(found, (dots, runs, layers), "{granularity:?}");
        }
        let mut seen = SelectionSet::new();
        seen.insert(LayerId(1), [3, 4]);
        let visible = hits.intersect(&seen);
        assert_eq!(
            (listed(&visible, 1), listed(&visible, 2)),
            (vec![3], vec![])
        );
    }
}
