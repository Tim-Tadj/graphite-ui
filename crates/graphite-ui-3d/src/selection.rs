//! Selection: sets of elements per layer as index ranges, region selection
//! by box or lasso computed from the scene's geometry, and the tool that
//! drags the region.
use crate::camera::Camera;
use crate::cloud::PointCloud;
use crate::lines::{LineSet, LineStyle};
use crate::nav::{Overlay, Space3d, ToolContext};
use crate::scene::{ColorBy, Content, Layer, LayerId, PointStyle, Rgb, Scene};
use crate::viewport::{Element, Pick};
use glam::{DVec2, DVec3};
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
    /// The element a pick found.
    pub fn from_pick(pick: &Pick) -> Self {
        let mut set = Self::new();
        set.insert(pick.layer, [index_of(pick.element)]);
        set
    }
    pub fn insert(&mut self, layer: LayerId, indices: impl IntoIterator<Item = usize>) {
        let added = Ranges::from_indices(indices);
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

    /// Layers that draw the selection over the scene in `color`: selected
    /// points larger, segments and triangle edges thicker, whole layers
    /// boxed. They are ordinary geometry, so both renderers draw them alike.
    pub fn layers_in(&self, scene: &Scene, color: Rgb) -> Vec<Layer> {
        let mut points = Vec::new();
        let mut segments = Vec::new();
        for (id, ranges) in &self.elements {
            let Some(layer) = scene.get(*id) else {
                continue;
            };
            let at = |p: DVec3| layer.transform.transform_point3(p);
            match &layer.content {
                Content::Points { cloud, .. } => {
                    points.extend(ranges.indices().filter_map(|i| cloud.position(i)).map(at));
                }
                Content::Lines { lines, .. } => {
                    let ends = ranges.indices().filter_map(|i| lines.segment(i));
                    segments.extend(ends.map(|[a, b]| [at(a), at(b)]));
                }
                Content::Mesh { mesh, .. } => {
                    for [a, b, c] in ranges.indices().filter_map(|i| mesh.triangle(i)) {
                        let [a, b, c] = [at(a), at(b), at(c)];
                        segments.extend([[a, b], [b, c], [c, a]]);
                    }
                }
                _ => {}
            }
        }
        for id in &self.layers {
            if let Some(layer) = scene.get(*id).filter(|layer| !layer.bounds().is_empty()) {
                let boxed = LineSet::bounding_box(layer.bounds());
                let ends = (0..boxed.segments().len()).filter_map(|i| boxed.segment(i));
                segments.extend(ends);
            }
        }
        let mut out = Vec::new();
        if !points.is_empty() {
            let style = PointStyle {
                color: ColorBy::Uniform(color),
                size: 5.,
            };
            let cloud = PointCloud::from_world(&points);
            out.push(Layer::points("selection", cloud, style));
        }
        if !segments.is_empty() {
            let lines = LineSet::from_world(&segments);
            out.push(Layer::lines("selection", lines, LineStyle::new(color, 3.)));
        }
        out.into_iter().map(|layer| layer.reference()).collect()
    }
}

/// The index a pick's element has in its layer.
pub(crate) fn index_of(element: Element) -> usize {
    match element {
        Element::Point(index) | Element::Triangle(index) => index,
        Element::Segment { index, .. } => index,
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
struct Outline {
    points: Vec<DVec2>,
    low: DVec2,
    high: DVec2,
}

impl Outline {
    fn new(points: Vec<DVec2>) -> Self {
        let low = points.iter().fold(DVec2::INFINITY, |a, b| a.min(*b));
        let high = points.iter().fold(DVec2::NEG_INFINITY, |a, b| a.max(*b));
        Self { points, low, high }
    }
    fn edges(&self) -> impl Iterator<Item = (DVec2, DVec2)> + '_ {
        let n = self.points.len();
        (0..n).map(move |i| (self.points[i], self.points[(i + 1) % n]))
    }
    /// Even-odd: holds for a point inside the outline.
    fn holds(&self, p: DVec2) -> bool {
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
/// sees them in a frame of `size`: chunk bounds first, then elements, the
/// points on every core. `containment` is `Inside` or `Touching`; a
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
    let screen = |p: DVec3| camera.project(p, size).map(|p| p.truncate());
    let visible = |bounds: crate::scene::Aabb| {
        let corners: Vec<_> = bounds.corners().into_iter().map(screen).collect();
        if corners.iter().any(Option::is_none) {
            return true;
        }
        let corners = corners.into_iter().flatten();
        let (low, high) = corners.fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(l, h), c| {
            (l.min(c), h.max(c))
        });
        low.cmple(outline.high).all() && high.cmpge(outline.low).all()
    };
    for layer in scene.layers() {
        if !layer.visible || !layer.pickable || layer.reference || !visible(layer.bounds()) {
            continue;
        }
        let at = |p: DVec3| screen(layer.transform.transform_point3(p));
        let hits: Vec<usize> = match &layer.content {
            Content::Points { cloud, .. } => points_in(cloud, layer, &outline, camera, size),
            Content::Lines { lines, .. } => (0..lines.segments().len())
                .filter(|i| {
                    let ends = lines.segment(*i).map(|ends| ends.map(at));
                    let Some([Some(a), Some(b)]) = ends else {
                        return false;
                    };
                    outline.selects(&[a, b], false, touching)
                })
                .collect(),
            Content::Mesh { mesh, .. } => (0..mesh.len())
                .filter(|i| {
                    let corners = mesh.triangle(*i).map(|c| c.map(at));
                    let Some([Some(a), Some(b), Some(c)]) = corners else {
                        return false;
                    };
                    outline.selects(&[a, b, c], true, touching)
                })
                .collect(),
            _ => Vec::new(),
        };
        set.insert(layer.id, hits);
    }
    set
}

/// The points of `cloud` inside the outline, chunk by chunk on every core.
fn points_in(
    cloud: &PointCloud,
    layer: &Layer,
    outline: &Outline,
    camera: &Camera,
    size: DVec2,
) -> Vec<usize> {
    let chunks = cloud.chunks();
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(chunks.len().max(1));
    let one = |worker: usize| {
        let mut found = Vec::new();
        for chunk in chunks.iter().skip(worker).step_by(workers) {
            let bounds = chunk.bounds().transformed(layer.transform);
            let corners = bounds.corners().map(|c| camera.project(c, size));
            if corners.iter().all(Option::is_some) {
                let (low, high) = corners
                    .iter()
                    .flatten()
                    .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(l, h), c| {
                        (l.min(c.truncate()), h.max(c.truncate()))
                    });
                if low.cmpgt(outline.high).any() || high.cmplt(outline.low).any() {
                    continue;
                }
            }
            for (slot, offset) in chunk.positions().iter().enumerate() {
                let world = layer
                    .transform
                    .transform_point3(chunk.origin() + offset.as_dvec3());
                if camera
                    .project(world, size)
                    .is_some_and(|p| outline.holds(p.truncate()))
                {
                    found.push(chunk.index(slot));
                }
            }
        }
        found
    };
    if workers <= 1 {
        return one(0);
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|worker| scope.spawn(move || one(worker)))
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap_or_default())
            .collect()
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
    use crate::scene::{Mesh, MeshStyle};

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

    /// A row of points at x = 0..10 and a floor of two triangles under it,
    /// seen from straight above, orthographic, one unit to ten pixels.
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
            .with(Layer::mesh("floor", floor, MeshStyle::default()));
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
        let rows = |set: &SelectionSet| -> (Vec<usize>, usize) {
            let points = set
                .elements(LayerId(1))
                .map(|r| r.indices().collect())
                .unwrap_or_default();
            (points, set.elements(LayerId(2)).map_or(0, Ranges::len))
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
        for (region, containment, points, triangles) in [
            (wide(1.5, 4.5), Containment::Directional, vec![2, 3, 4], 0),
            (wide(4.5, 1.5), Containment::Directional, vec![2, 3, 4], 2),
            (wide(-1., 10.), Containment::Inside, (0..10).collect(), 2),
            (wide(1.5, 4.5), Containment::Touching, vec![2, 3, 4], 2),
            (lasso, Containment::Directional, vec![2, 3, 4], 0),
        ] {
            let set = select_region(&scene, &camera, size, &region, containment);
            assert_eq!(
                rows(&set),
                (points, triangles),
                "{region:?} {containment:?}"
            );
        }
    }
}
