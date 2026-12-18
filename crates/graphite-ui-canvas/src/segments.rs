//! Snapping to the line work of content: the application gives the canvas
//! the segments of each sheet once, the canvas indexes them, and a provider
//! answers every pointer move from the index, so cost follows the segments
//! near the pointer and not the size of the sheet.
use crate::geom::{WorldRect, linear_scale, signed_area};
use crate::state::{CanvasState, Space2d};
use glam::{DAffine2, DVec2};
use graphite_ui_view::{Axes, Snap, SnapKind, SnapProvider, SnapQuery};
use rstar::{AABB, PointDistance, RTree, RTreeObject};
use std::sync::Arc;

/// The kinds [`SegmentSnap`] offers, strongest first.
pub const SEGMENT_KINDS: [SnapKind; 8] = [
    SnapKind::ENDPOINT,
    SnapKind::INTERSECTION,
    SnapKind::MIDPOINT,
    SnapKind::CENTER,
    SnapKind::QUADRANT,
    SnapKind::TANGENT,
    SnapKind::PERPENDICULAR,
    SnapKind::NEAREST,
];

/// Segments looked at around the pointer: enough for every crossing at a
/// busy corner, few enough that pairing them stays cheap.
const NEAR: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Seg([DVec2; 2]);

impl RTreeObject for Seg {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners(self.0[0].to_array(), self.0[1].to_array())
    }
}

impl PointDistance for Seg {
    fn distance_2(&self, point: &[f64; 2]) -> f64 {
        let p = DVec2::from_array(*point);
        p.distance_squared(closest(p, self.0))
    }
}

fn closest(p: DVec2, [a, b]: [DVec2; 2]) -> DVec2 {
    let ab = b - a;
    let length = ab.length_squared();
    if length == 0. {
        return a;
    }
    a + ab * ((p - a).dot(ab) / length).clamp(0., 1.)
}

/// Where two segments cross, ends included.
fn crossing(s: [DVec2; 2], t: [DVec2; 2]) -> Option<DVec2> {
    let (d, e) = (s[1] - s[0], t[1] - t[0]);
    let across = d.perp_dot(e);
    if across.abs() <= 1e-12 * d.length() * e.length() {
        return None;
    }
    let between = t[0] - s[0];
    let (u, v) = (between.perp_dot(e) / across, between.perp_dot(d) / across);
    let on = |t: f64| (-1e-9..=1. + 1e-9).contains(&t);
    (on(u) && on(v)).then(|| s[0] + d * u)
}

/// A point of the index a pointer snaps to.
#[derive(Clone, Debug, PartialEq)]
pub struct SegmentHit {
    pub position: DVec2,
    pub kind: SnapKind,
    /// From the pointer, in the units of the query.
    pub distance: f64,
    /// The segment the point comes from; none for a centre.
    pub segment: Option<[DVec2; 2]>,
    /// The sheet of the segment, once the index is placed.
    pub sheet: Option<u64>,
}

impl SegmentHit {
    /// Points of the line work come before the foot of a perpendicular,
    /// which comes before anywhere along a segment.
    fn rank(&self) -> u8 {
        match &self.kind {
            k if *k == SnapKind::NEAREST => 0,
            k if *k == SnapKind::PERPENDICULAR => 1,
            _ => 2,
        }
    }
    fn beats(&self, other: &Self) -> bool {
        (self.rank(), other.distance) > (other.rank(), self.distance)
    }
}

/// An elliptical arc in the coordinates of one sheet: `radii` along the
/// axes turned by `rotation`, swept from `start` by `sweep` radians
/// (either sign; a full turn is a circle or ellipse).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EllipseArc {
    pub center: DVec2,
    pub radii: DVec2,
    pub rotation: f64,
    pub start: f64,
    pub sweep: f64,
}

fn turned(v: DVec2, angle: f64) -> DVec2 {
    let (s, c) = angle.sin_cos();
    DVec2::new(v.x * c - v.y * s, v.x * s + v.y * c)
}

impl EllipseArc {
    fn point(&self, angle: f64) -> DVec2 {
        let local = DVec2::new(self.radii.x * angle.cos(), self.radii.y * angle.sin());
        self.center + turned(local, self.rotation)
    }
    fn on_arc(&self, angle: f64) -> bool {
        let turn = std::f64::consts::TAU;
        let rel = if self.sweep >= 0. {
            (angle - self.start).rem_euclid(turn)
        } else {
            (self.start - angle).rem_euclid(turn)
        };
        rel <= self.sweep.abs() + 1e-9 || rel >= turn - 1e-9
    }
    fn quadrants(&self) -> [DVec2; 4] {
        let q = std::f64::consts::FRAC_PI_2;
        [
            self.point(0.),
            self.point(q),
            self.point(2. * q),
            self.point(3. * q),
        ]
    }
    fn tangent_angles(&self, anchor: DVec2) -> [f64; 2] {
        let local = turned(anchor - self.center, -self.rotation);
        let q = DVec2::new(local.x / self.radii.x, local.y / self.radii.y);
        let len = q.length();
        let at = q.y.atan2(q.x);
        let spread = if len >= 1. {
            (1. / len).acos()
        } else {
            f64::NAN
        };
        [at - spread, at + spread]
    }
    fn envelope(&self) -> AABB<[f64; 2]> {
        let mut points = vec![self.point(self.start), self.point(self.start + self.sweep)];
        let (sin, cos) = self.rotation.sin_cos();
        let x = [self.radii.x * cos, -self.radii.y * sin];
        let y = [self.radii.x * sin, self.radii.y * cos];
        for angle in [
            x[1].atan2(x[0]),
            x[1].atan2(x[0]) + std::f64::consts::PI,
            y[1].atan2(y[0]),
            y[1].atan2(y[0]) + std::f64::consts::PI,
        ] {
            if self.on_arc(angle) {
                points.push(self.point(angle));
            }
        }
        let mut lower = points[0].to_array();
        let mut upper = lower;
        for p in points.iter().map(|p| p.to_array()) {
            for i in 0..2 {
                lower[i] = lower[i].min(p[i]);
                upper[i] = upper[i].max(p[i]);
            }
        }
        AABB::from_corners(lower, upper)
    }
}

/// An arc with its envelope worked out once: bulk loading asks for the
/// envelope on every comparison, and queries on every visited leaf.
#[derive(Clone, Debug)]
struct IndexedArc {
    arc: EllipseArc,
    envelope: AABB<[f64; 2]>,
}

impl RTreeObject for IndexedArc {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        self.envelope
    }
}

/// An immutable spatial index of line segments, and of the centres of the
/// circles and arcs among them, in the coordinates of one sheet. Building
/// it is the only cost that grows with the sheet.
#[derive(Clone, Debug, Default)]
pub struct SegmentIndex {
    tree: RTree<Seg>,
    centers: RTree<[f64; 2]>,
    arcs: RTree<IndexedArc>,
    arc_centers: RTree<[f64; 2]>,
}

/// A closed loop of segments, in the coordinates of the index.
#[derive(Clone, Debug, PartialEq)]
pub struct Loop {
    /// One point per segment, in order around the loop.
    pub points: Vec<DVec2>,
    /// The loop's segments, each oriented along the loop.
    pub segments: Vec<[DVec2; 2]>,
}

/// The most segments a loop search gathers around its starting segment.
const MAX_LOOP_SEGMENTS: usize = 512;
/// Candidate cycles through the starting segment examined for one holding
/// the cursor, and the edge steps spent finding them, per pointer move.
const MAX_LOOP_CYCLES: usize = 64;
const MAX_LOOP_STEPS: usize = 8192;

fn loop_node(
    nodes: &mut Vec<DVec2>,
    fresh: &mut Vec<usize>,
    p: DVec2,
    gap: f64,
    exclude: Option<usize>,
) -> usize {
    let mut best: Option<(usize, f64)> = None;
    for (i, n) in nodes.iter().enumerate() {
        if Some(i) == exclude {
            continue;
        }
        let d = n.distance_squared(p);
        if d <= gap * gap && best.is_none_or(|(_, seen)| d < seen) {
            best = Some((i, d));
        }
    }
    if let Some((i, _)) = best {
        return i;
    }
    nodes.push(p);
    fresh.push(nodes.len() - 1);
    nodes.len() - 1
}

fn loop_add(
    nodes: &mut Vec<DVec2>,
    fresh: &mut Vec<usize>,
    segs: &mut Vec<[DVec2; 2]>,
    ends: &mut Vec<[usize; 2]>,
    seg: [DVec2; 2],
    gap: f64,
) {
    let a = loop_node(nodes, fresh, seg[0], gap, None);
    let b = loop_node(nodes, fresh, seg[1], gap, Some(a));
    segs.push(seg);
    ends.push([a, b]);
}

fn loop_inside(points: &[DVec2], at: DVec2) -> bool {
    let mut inside = false;
    for i in 0..points.len() {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        if (a.y > at.y) != (b.y > at.y) && at.x < a.x + (at.y - a.y) * (b.x - a.x) / (b.y - a.y) {
            inside = !inside;
        }
    }
    inside
}

impl SegmentIndex {
    pub fn new(segments: impl IntoIterator<Item = [DVec2; 2]>) -> Self {
        Self {
            tree: RTree::bulk_load(segments.into_iter().map(Seg).collect()),
            centers: RTree::new(),
            arcs: RTree::new(),
            arc_centers: RTree::new(),
        }
    }
    /// The straight sides of polylines, closing those marked closed.
    pub fn from_polylines<'a>(lines: impl IntoIterator<Item = (&'a [DVec2], bool)>) -> Self {
        let sides = lines.into_iter().flat_map(|(points, closed)| {
            let last = points.len().saturating_sub(usize::from(!closed));
            (0..last).map(move |i| [points[i], points[(i + 1) % points.len()]])
        });
        Self::new(sides)
    }
    /// Centres to snap to, as of circles and arcs.
    pub fn centers(mut self, centers: impl IntoIterator<Item = DVec2>) -> Self {
        self.centers = RTree::bulk_load(centers.into_iter().map(|c| c.to_array()).collect());
        self
    }
    /// Arcs to snap to: their true centres, the points where they meet
    /// their axes, and the points where a line from the gesture's anchor
    /// touches them.
    pub fn arcs(mut self, arcs: impl IntoIterator<Item = EllipseArc>) -> Self {
        let arcs: Vec<EllipseArc> = arcs
            .into_iter()
            .filter(|a| a.radii.x > 0. && a.radii.y > 0. && a.sweep != 0.)
            .collect();
        self.arc_centers = RTree::bulk_load(arcs.iter().map(|a| a.center.to_array()).collect());
        self.arcs = RTree::bulk_load(
            arcs.into_iter()
                .map(|arc| IndexedArc {
                    envelope: arc.envelope(),
                    arc,
                })
                .collect(),
        );
        self
    }
    pub fn len(&self) -> usize {
        self.tree.size()
    }
    pub fn is_empty(&self) -> bool {
        self.tree.size() == 0
            && self.centers.size() == 0
            && self.arcs.size() == 0
            && self.arc_centers.size() == 0
    }
    pub fn bounds(&self) -> WorldRect {
        let both = [
            self.tree.root().envelope(),
            self.centers.root().envelope(),
            self.arcs.root().envelope(),
            self.arc_centers.root().envelope(),
        ];
        both.into_iter()
            .filter(|b| b.lower()[0] <= b.upper()[0])
            .map(|b| WorldRect::new(b.lower().into(), b.upper().into()))
            .fold(WorldRect::EMPTY, WorldRect::union)
    }
    /// The segments within `radius` of `at`, nearest first, with their
    /// distances; at most sixteen.
    pub fn near(&self, at: DVec2, radius: f64) -> Vec<([DVec2; 2], f64)> {
        self.tree
            .nearest_neighbor_iter_with_distance_2(&at.to_array())
            .take_while(|(_, d)| *d <= radius * radius)
            .take(NEAR)
            .map(|(seg, d)| (seg.0, d.sqrt()))
            .collect()
    }
    /// The closed loop of segments at `at`, if it has one: a cycle through
    /// the segment nearest `at` holding `at` when one exists, else the
    /// shortest such cycle, gathering only segments joined end to end
    /// across gaps no wider than `radius`. Offered only when `at` lies
    /// inside the loop or within `radius` of it.
    pub fn loop_at(&self, at: DVec2, radius: f64) -> Option<Loop> {
        let gap = radius;
        let start = self
            .tree
            .nearest_neighbor_iter_with_distance_2(&at.to_array())
            .map(|(s, _)| s.0)
            .find(|s| s[0] != s[1])?;
        let (mut nodes, mut fresh, mut segs, mut ends) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        loop_add(&mut nodes, &mut fresh, &mut segs, &mut ends, start, gap);
        let mut expanded = 0;
        while expanded < fresh.len() {
            let node = nodes[fresh[expanded]];
            expanded += 1;
            let reach =
                AABB::from_corners([node.x - gap, node.y - gap], [node.x + gap, node.y + gap]);
            for seg in self.tree.locate_in_envelope_intersecting(&reach) {
                let seg = seg.0;
                if seg[0] == seg[1]
                    || segs.iter().any(|e| *e == seg || *e == [seg[1], seg[0]])
                    || !nodes.iter().any(|n| {
                        n.distance_squared(seg[0]) <= gap * gap
                            || n.distance_squared(seg[1]) <= gap * gap
                    })
                {
                    continue;
                }
                loop_add(&mut nodes, &mut fresh, &mut segs, &mut ends, seg, gap);
                if segs.len() > MAX_LOOP_SEGMENTS {
                    return None;
                }
            }
        }
        let mut adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); nodes.len()];
        for (i, [a, b]) in ends.iter().enumerate() {
            adj[*a].push((i, *b));
            adj[*b].push((i, *a));
        }
        let (from_node, to_node) = (ends[0][1], ends[0][0]);
        if from_node == to_node {
            return None;
        }
        let build = |path: &[(usize, usize, usize)]| -> Option<(Vec<DVec2>, Vec<[DVec2; 2]>, f64)> {
            let mut cycle: Vec<[DVec2; 2]> = Vec::with_capacity(path.len() + 1);
            let mut on_cycle: Vec<usize> = Vec::new();
            let mut orient = |seg: usize, from: usize| {
                let s = segs[seg];
                cycle.push(if ends[seg][0] == from {
                    s
                } else {
                    [s[1], s[0]]
                });
                on_cycle.push(ends[seg][0]);
                on_cycle.push(ends[seg][1]);
            };
            orient(0, ends[0][0]);
            for &(seg, from, _) in path {
                orient(seg, from);
            }
            on_cycle.sort_unstable();
            on_cycle.dedup();
            if cycle.len() < 3 || on_cycle.len() < 3 {
                return None;
            }
            let points: Vec<DVec2> = cycle.iter().map(|s| s[0]).collect();
            let area = signed_area(&points).abs();
            (area != 0.).then_some((points, cycle, area))
        };
        let mut parent: Vec<Option<(usize, usize)>> = vec![None; nodes.len()];
        let mut queue = vec![from_node];
        parent[from_node] = Some((usize::MAX, usize::MAX));
        let mut head = 0;
        while head < queue.len() && parent[to_node].is_none() {
            let node = queue[head];
            head += 1;
            for &(seg, other) in &adj[node] {
                if seg != 0 && parent[other].is_none() {
                    parent[other] = Some((node, seg));
                    queue.push(other);
                }
            }
        }
        parent[to_node]?;
        let mut shortest = Vec::new();
        let mut node = to_node;
        while node != from_node {
            let (prev, seg) = parent[node]?;
            shortest.push((seg, prev, node));
            node = prev;
        }
        shortest.reverse();
        let mut chosen = build(&shortest);
        let mut visited = vec![false; nodes.len()];
        let mut stack: Vec<(usize, usize)> = vec![(from_node, 0)];
        let mut path: Vec<(usize, usize, usize)> = Vec::new();
        let mut containing: Option<(Vec<DVec2>, Vec<[DVec2; 2]>, f64)> = None;
        let mut cycles = 0;
        let mut steps = 0;
        visited[from_node] = true;
        while !stack.is_empty() && cycles < MAX_LOOP_CYCLES && steps < MAX_LOOP_STEPS {
            let (node, idx) = *stack.last().unwrap();
            if node == to_node {
                cycles += 1;
                if let Some(candidate) = build(&path)
                    && loop_inside(&candidate.0, at)
                    && containing
                        .as_ref()
                        .is_none_or(|(_, _, area)| candidate.2 < *area)
                {
                    containing = Some(candidate);
                }
                stack.pop();
                visited[node] = false;
                path.pop();
                continue;
            }
            if idx < adj[node].len() {
                stack.last_mut().unwrap().1 += 1;
                steps += 1;
                let (seg, other) = adj[node][idx];
                if seg == 0 || visited[other] {
                    continue;
                }
                visited[other] = true;
                path.push((seg, node, other));
                stack.push((other, 0));
            } else {
                stack.pop();
                visited[node] = false;
                if !stack.is_empty() {
                    path.pop();
                }
            }
        }
        if containing.is_some() {
            chosen = containing;
        }
        let (points, cycle, _) = chosen?;
        let near = cycle
            .iter()
            .map(|s| closest(at, *s).distance_squared(at))
            .fold(f64::INFINITY, f64::min)
            <= radius * radius;
        (near || loop_inside(&points, at)).then_some(Loop {
            points,
            segments: cycle,
        })
    }
    /// The best snap within `radius` of `at` among the kinds `wants`: the
    /// nearest endpoint, crossing, midpoint or centre; else the foot of the
    /// perpendicular from `from`; else the closest point of a segment.
    pub fn snap(
        &self,
        at: DVec2,
        radius: f64,
        from: Option<DVec2>,
        wants: &dyn Fn(&SnapKind) -> bool,
    ) -> Option<SegmentHit> {
        let mut best: Option<SegmentHit> = None;
        self.gather(at, radius, from, wants, &mut |hit| {
            if best.as_ref().is_none_or(|b| hit.beats(b)) {
                best = Some(hit);
            }
        });
        best
    }
    /// Every snap within `radius` of `at` among the kinds `wants`, nearest
    /// first, each point once per kind.
    pub fn candidates(
        &self,
        at: DVec2,
        radius: f64,
        from: Option<DVec2>,
        wants: &dyn Fn(&SnapKind) -> bool,
    ) -> Vec<SegmentHit> {
        let mut all: Vec<SegmentHit> = Vec::new();
        self.gather(at, radius, from, wants, &mut |hit| {
            let same =
                |h: &SegmentHit| h.kind == hit.kind && h.position.distance(hit.position) < 1e-9;
            if !all.iter().any(same) {
                all.push(hit);
            }
        });
        all.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then(b.rank().cmp(&a.rank()))
        });
        all
    }
    fn gather(
        &self,
        at: DVec2,
        radius: f64,
        from: Option<DVec2>,
        wants: &dyn Fn(&SnapKind) -> bool,
        sink: &mut dyn FnMut(SegmentHit),
    ) {
        let near = self.near(at, radius);
        let mut offer = |position: DVec2, kind: SnapKind, segment: Option<[DVec2; 2]>| {
            let distance = position.distance(at);
            if distance <= radius {
                sink(SegmentHit {
                    position,
                    kind,
                    distance,
                    segment,
                    sheet: None,
                });
            }
        };
        if wants(&SnapKind::ENDPOINT) {
            for (seg, _) in &near {
                offer(seg[0], SnapKind::ENDPOINT, Some(*seg));
                offer(seg[1], SnapKind::ENDPOINT, Some(*seg));
            }
        }
        if wants(&SnapKind::INTERSECTION) {
            for (i, (s, _)) in near.iter().enumerate() {
                for (t, _) in &near[i + 1..] {
                    if let Some(cross) = crossing(*s, *t) {
                        offer(cross, SnapKind::INTERSECTION, Some(*s));
                    }
                }
            }
        }
        if wants(&SnapKind::MIDPOINT) {
            for (seg, _) in &near {
                offer((seg[0] + seg[1]) / 2., SnapKind::MIDPOINT, Some(*seg));
            }
        }
        if wants(&SnapKind::CENTER)
            && let Some(center) = self.centers.nearest_neighbor(&at.to_array())
        {
            offer(DVec2::from_array(*center), SnapKind::CENTER, None);
        }
        if wants(&SnapKind::CENTER)
            && let Some(center) = self.arc_centers.nearest_neighbor(&at.to_array())
        {
            offer(DVec2::from_array(*center), SnapKind::CENTER, None);
        }
        if (wants(&SnapKind::QUADRANT) || wants(&SnapKind::TANGENT)) && self.arcs.size() > 0 {
            let reach = AABB::from_corners(
                [at.x - radius, at.y - radius],
                [at.x + radius, at.y + radius],
            );
            for indexed in self.arcs.locate_in_envelope_intersecting(&reach) {
                let arc = &indexed.arc;
                if wants(&SnapKind::QUADRANT) {
                    for (angle, point) in [0., 1., 2., 3.]
                        .map(|n| n * std::f64::consts::FRAC_PI_2)
                        .into_iter()
                        .zip(arc.quadrants())
                    {
                        if arc.on_arc(angle) {
                            offer(point, SnapKind::QUADRANT, None);
                        }
                    }
                }
                if wants(&SnapKind::TANGENT)
                    && let Some(anchor) = from
                {
                    for angle in arc.tangent_angles(anchor) {
                        if arc.on_arc(angle) {
                            offer(arc.point(angle), SnapKind::TANGENT, None);
                        }
                    }
                }
            }
        }
        if let Some(from) = from.filter(|_| wants(&SnapKind::PERPENDICULAR)) {
            for (seg, _) in &near {
                let foot = closest(from, *seg);
                let square = (foot - from).dot(seg[1] - seg[0]).abs();
                // The clamped foot is a true foot only off the ends, and an
                // anchor on the segment has none.
                if foot != from
                    && square <= 1e-9 * (foot - from).length() * (seg[1] - seg[0]).length()
                {
                    offer(foot, SnapKind::PERPENDICULAR, Some(*seg));
                }
            }
        }
        if let Some((seg, _)) = near.first().filter(|_| wants(&SnapKind::NEAREST)) {
            offer(closest(at, *seg), SnapKind::NEAREST, Some(*seg));
        }
    }
}

/// A sheet's index and where the sheet lies in the world.
#[derive(Clone, Debug)]
pub(crate) struct Placed {
    pub sheet: u64,
    pub index: Arc<SegmentIndex>,
    pub to_world: DAffine2,
}

impl Placed {
    /// The best snap of this sheet for a world point and radius.
    pub fn snap(
        &self,
        at: DVec2,
        radius: f64,
        from: Option<DVec2>,
        wants: &dyn Fn(&SnapKind) -> bool,
    ) -> Option<SegmentHit> {
        let to_sheet = self.to_world.inverse();
        let scale = linear_scale(&to_sheet);
        let from = from.map(|f| to_sheet.transform_point2(f));
        let local = to_sheet.transform_point2(at);
        let hit = self.index.snap(local, radius * scale, from, wants)?;
        Some(self.in_world(hit, scale))
    }
    /// Every snap of this sheet for a world point and radius, nearest first.
    pub fn candidates(
        &self,
        at: DVec2,
        radius: f64,
        from: Option<DVec2>,
        wants: &dyn Fn(&SnapKind) -> bool,
    ) -> Vec<SegmentHit> {
        let to_sheet = self.to_world.inverse();
        let scale = linear_scale(&to_sheet);
        let from = from.map(|f| to_sheet.transform_point2(f));
        let local = to_sheet.transform_point2(at);
        let hits = self.index.candidates(local, radius * scale, from, wants);
        hits.into_iter().map(|h| self.in_world(h, scale)).collect()
    }
    /// The closed loop of this sheet at a world point, in world coordinates.
    pub fn loop_at(&self, at: DVec2, radius: f64) -> Option<Loop> {
        let to_sheet = self.to_world.inverse();
        let scale = linear_scale(&to_sheet);
        let local = to_sheet.transform_point2(at);
        let found = self.index.loop_at(local, radius * scale)?;
        Some(Loop {
            points: found
                .points
                .iter()
                .map(|p| self.to_world.transform_point2(*p))
                .collect(),
            segments: found
                .segments
                .iter()
                .map(|s| s.map(|p| self.to_world.transform_point2(p)))
                .collect(),
        })
    }
    fn in_world(&self, hit: SegmentHit, scale: f64) -> SegmentHit {
        SegmentHit {
            position: self.to_world.transform_point2(hit.position),
            distance: hit.distance / scale.max(f64::MIN_POSITIVE),
            segment: hit
                .segment
                .map(|s| s.map(|p| self.to_world.transform_point2(p))),
            sheet: Some(self.sheet),
            kind: hit.kind,
        }
    }
}

/// The best snap over several sheets.
pub(crate) fn snap_placed(
    sheets: &[Placed],
    at: DVec2,
    radius: f64,
    from: Option<DVec2>,
    wants: &dyn Fn(&SnapKind) -> bool,
) -> Option<SegmentHit> {
    sheets
        .iter()
        .filter_map(|sheet| sheet.snap(at, radius, from, wants))
        .reduce(|best, hit| if hit.beats(&best) { hit } else { best })
}

/// Every snap over several sheets, nearest first.
pub(crate) fn snap_candidates_placed(
    sheets: &[Placed],
    at: DVec2,
    radius: f64,
    from: Option<DVec2>,
    wants: &dyn Fn(&SnapKind) -> bool,
) -> Vec<SegmentHit> {
    let mut all: Vec<SegmentHit> = sheets
        .iter()
        .flat_map(|sheet| sheet.candidates(at, radius, from, wants))
        .collect();
    all.sort_by(|a, b| {
        a.distance
            .total_cmp(&b.distance)
            .then(b.rank().cmp(&a.rank()))
    });
    all
}

/// The loop nearest `at` over several sheets, in world coordinates.
pub(crate) fn loop_pick(sheets: &[Placed], at: DVec2, radius: f64) -> Option<Loop> {
    sheets
        .iter()
        .filter_map(|sheet| sheet.loop_at(at, radius))
        .min_by(|a, b| {
            let near = |found: &Loop| {
                found
                    .segments
                    .iter()
                    .map(|s| closest(at, *s).distance_squared(at))
                    .fold(f64::INFINITY, f64::min)
            };
            near(a).total_cmp(&near(b))
        })
}

/// Snaps to the segments given to the canvas with
/// `CanvasView::set_segments`: endpoints, crossings, midpoints and centres,
/// then the perpendicular from the gesture's anchor, then the nearest point.
#[derive(Clone, Debug, Default)]
pub struct SegmentSnap {
    sheets: Vec<Placed>,
    from: Option<DVec2>,
}

impl SnapProvider<Space2d> for SegmentSnap {
    fn prepare(&mut self, cx: &CanvasState) {
        self.sheets = cx.segments.clone();
        self.from = cx.snap_anchor();
    }
    fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
        let radius = query.radius * query.units_per_pixel;
        let wants = |kind: &SnapKind| query.wants(kind);
        for (source, point) in query.points.iter().enumerate() {
            let Some(hit) = snap_placed(&self.sheets, *point, radius, self.from, &wants) else {
                continue;
            };
            let foot = hit.kind == SnapKind::PERPENDICULAR;
            out.push(Snap {
                position: hit.position,
                priority: i32::from(hit.rank()) * 10 + 10,
                kind: hit.kind,
                axes: Axes::ALL,
                distance: hit.distance / query.units_per_pixel.max(f64::MIN_POSITIVE),
                source,
                guide: self.from.filter(|_| foot).map(|from| [from, hit.position]),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A square of side 10 with one diagonal, and a circle's centre beside it.
    fn index() -> SegmentIndex {
        let square = [
            DVec2::ZERO,
            DVec2::new(10., 0.),
            DVec2::new(10., 10.),
            DVec2::new(0., 10.),
        ];
        let diagonal = [DVec2::ZERO, DVec2::new(10., 10.)];
        let cross = [DVec2::new(0., 4.), DVec2::new(10., 4.)];
        SegmentIndex::from_polylines([
            (&square[..], true),
            (&diagonal[..], false),
            (&cross[..], false),
        ])
        .centers([DVec2::new(20., 5.)])
    }

    #[test]
    fn the_strongest_kind_in_reach_wins() {
        let index = index();
        assert_eq!(index.len(), 6);
        let all = |_: &SnapKind| true;
        // (pointer, anchor, kinds wanted, snapped point, kind)
        type Row<'a> = (
            DVec2,
            Option<DVec2>,
            &'a [SnapKind],
            Option<(DVec2, SnapKind)>,
        );
        let rows: [Row; 10] = [
            (
                DVec2::new(9.6, 0.3),
                None,
                &[],
                Some((DVec2::new(10., 0.), SnapKind::ENDPOINT)),
            ),
            (
                DVec2::new(5.2, -0.4),
                None,
                &[],
                Some((DVec2::new(5., 0.), SnapKind::MIDPOINT)),
            ),
            (
                DVec2::new(4.3, 3.8),
                None,
                &[],
                Some((DVec2::new(4., 4.), SnapKind::INTERSECTION)),
            ),
            (
                DVec2::new(19.7, 5.2),
                None,
                &[],
                Some((DVec2::new(20., 5.), SnapKind::CENTER)),
            ),
            (
                DVec2::new(10.3, 7.2),
                Some(DVec2::new(3., 7.)),
                &[],
                Some((DVec2::new(10., 7.), SnapKind::PERPENDICULAR)),
            ),
            (
                DVec2::new(10.3, 8.),
                None,
                &[],
                Some((DVec2::new(10., 8.), SnapKind::NEAREST)),
            ),
            // An anchor on the segment has no perpendicular to it.
            (
                DVec2::new(10.3, 7.2),
                Some(DVec2::new(10., 7.)),
                &[],
                Some((DVec2::new(10., 7.2), SnapKind::NEAREST)),
            ),
            (
                DVec2::new(9.6, 0.3),
                None,
                &[SnapKind::NEAREST],
                Some((DVec2::new(9.6, 0.), SnapKind::NEAREST)),
            ),
            (DVec2::new(14., 8.), None, &[], None),
            (DVec2::new(9.6, 0.3), None, &[SnapKind::CENTER], None),
        ];
        for (at, from, kinds, expected) in rows {
            let wants = |kind: &SnapKind| kinds.is_empty() || kinds.contains(kind);
            let hit = index
                .snap(at, 1., from, &wants)
                .map(|h| (h.position, h.kind));
            match (&hit, &expected) {
                (Some((p, k)), Some((q, l))) => {
                    assert!(p.distance(*q) < 1e-9 && k == l, "{at}: {hit:?}")
                }
                _ => assert_eq!(hit, expected, "{at}"),
            }
        }
        // A sheet placed in the world answers in world coordinates and pixels.
        let placed = Placed {
            sheet: 1,
            index: Arc::new(index),
            to_world: DAffine2::from_scale_angle_translation(
                DVec2::splat(2.),
                std::f64::consts::FRAC_PI_2,
                DVec2::new(100., 0.),
            ),
        };
        let hit = placed.snap(DVec2::new(99.5, 19.4), 2., None, &all);
        let hit = hit.unwrap_or_else(|| panic!("a corner is in reach"));
        assert!(
            hit.position.distance(DVec2::new(100., 20.)) < 1e-9,
            "{hit:?}"
        );
        assert!((hit.distance - 0.5f64.hypot(0.6)).abs() < 1e-9, "{hit:?}");
    }

    #[test]
    fn candidates_list_every_point_once_nearest_first() {
        let index = index();
        let all = |_: &SnapKind| true;
        // (pointer, radius, kinds in order)
        let rows: [(DVec2, f64, &[SnapKind]); 3] = [
            (
                DVec2::new(0.2, 0.2),
                1.,
                &[
                    SnapKind::NEAREST,
                    SnapKind::ENDPOINT,
                    SnapKind::INTERSECTION,
                ],
            ),
            (
                DVec2::new(4.2, 3.9),
                1.5,
                &[
                    SnapKind::NEAREST,
                    SnapKind::INTERSECTION,
                    SnapKind::MIDPOINT,
                    SnapKind::MIDPOINT,
                ],
            ),
            (DVec2::new(14., 8.), 1., &[]),
        ];
        for (at, radius, kinds) in rows {
            let found = index.candidates(at, radius, None, &all);
            let got: Vec<_> = found.iter().map(|h| h.kind.clone()).collect();
            assert_eq!(got, kinds, "{at}");
            assert!(found.windows(2).all(|w| w[0].distance <= w[1].distance));
            let best = index.snap(at, radius, None, &all);
            assert!(best.is_none_or(|b| found.iter().any(|h| h.position == b.position)));
        }
    }

    #[test]
    fn arcs_offer_centre_quadrant_and_tangent() {
        let circle = EllipseArc {
            center: DVec2::new(20., 5.),
            radii: DVec2::splat(10.),
            rotation: 0.,
            start: 0.,
            sweep: std::f64::consts::TAU,
        };
        let small = EllipseArc {
            start: std::f64::consts::FRAC_PI_6,
            sweep: std::f64::consts::FRAC_PI_3,
            ..circle
        };
        let ellipse = EllipseArc {
            center: DVec2::ZERO,
            radii: DVec2::new(10., 5.),
            ..circle
        };
        let index = |arc: EllipseArc| SegmentIndex::new([]).arcs([arc]);
        // (arc, pointer, anchor, kinds wanted, snapped point and kind)
        type Row = (
            EllipseArc,
            DVec2,
            Option<DVec2>,
            &'static [SnapKind],
            Option<(DVec2, SnapKind)>,
        );
        let rows: [Row; 10] = [
            (
                circle,
                DVec2::new(20.3, 5.2),
                None,
                &[SnapKind::CENTER],
                Some((DVec2::new(20., 5.), SnapKind::CENTER)),
            ),
            (
                circle,
                DVec2::new(29.8, 5.3),
                None,
                &[SnapKind::QUADRANT],
                Some((DVec2::new(30., 5.), SnapKind::QUADRANT)),
            ),
            (
                circle,
                DVec2::new(20.2, 14.8),
                None,
                &[SnapKind::QUADRANT],
                Some((DVec2::new(20., 15.), SnapKind::QUADRANT)),
            ),
            (
                circle,
                DVec2::new(25.2, 13.5),
                Some(DVec2::new(40., 5.)),
                &[SnapKind::TANGENT],
                Some((DVec2::new(25., 5. + 75f64.sqrt()), SnapKind::TANGENT)),
            ),
            // The quadrant point at angle zero is not on an arc from 30 degrees.
            (
                small,
                DVec2::new(29.8, 5.2),
                None,
                &[SnapKind::QUADRANT],
                None,
            ),
            // Neither tangent point of an anchor below is on that arc.
            (
                small,
                DVec2::new(28.7, 0.2),
                Some(DVec2::new(20., -15.)),
                &[SnapKind::TANGENT],
                None,
            ),
            // A tangent snap needs the anchor a gesture started from.
            (
                circle,
                DVec2::new(25.1, 13.7),
                None,
                &[SnapKind::TANGENT],
                None,
            ),
            // An anchor inside the circle touches it nowhere.
            (
                circle,
                DVec2::new(25.1, 13.7),
                Some(DVec2::new(21., 5.)),
                &[SnapKind::TANGENT],
                None,
            ),
            (
                ellipse,
                DVec2::new(0.2, 4.8),
                None,
                &[SnapKind::QUADRANT],
                Some((DVec2::new(0., 5.), SnapKind::QUADRANT)),
            ),
            (
                ellipse,
                DVec2::new(5.1, 4.2),
                Some(DVec2::new(20., 0.)),
                &[SnapKind::TANGENT],
                Some((DVec2::new(5., 4.330_127_018_922_194), SnapKind::TANGENT)),
            ),
        ];
        for (arc, at, from, kinds, expected) in rows {
            let wants = |kind: &SnapKind| kinds.contains(kind);
            let hit = index(arc)
                .snap(at, 1., from, &wants)
                .map(|h| (h.position, h.kind));
            match (&hit, &expected) {
                (Some((p, k)), Some((q, l))) => {
                    assert!(
                        p.distance(*q) < 1e-9 && k == l,
                        "{at}: {hit:?} != {expected:?}"
                    )
                }
                _ => assert_eq!(hit, expected, "{at}"),
            }
        }
        // A placed sheet turns and scales its arcs with the sheet.
        let placed = Placed {
            sheet: 1,
            index: Arc::new(index(EllipseArc {
                center: DVec2::ZERO,
                radii: DVec2::splat(10.),
                rotation: 0.,
                start: 0.,
                sweep: std::f64::consts::TAU,
            })),
            to_world: DAffine2::from_scale_angle_translation(
                DVec2::splat(2.),
                std::f64::consts::FRAC_PI_2,
                DVec2::new(100., 0.),
            ),
        };
        let all = |_: &SnapKind| true;
        for (at, kind, expected) in [
            (
                DVec2::new(100.5, 19.5),
                SnapKind::QUADRANT,
                DVec2::new(100., 20.),
            ),
            (
                DVec2::new(100.4, 0.3),
                SnapKind::CENTER,
                DVec2::new(100., 0.),
            ),
        ] {
            let hit = placed.snap(at, 2., None, &all);
            let hit = hit.unwrap_or_else(|| panic!("an arc snap is in reach at {at}"));
            assert_eq!(hit.kind, kind, "{at}");
            assert!(hit.position.distance(expected) < 1e-9, "{hit:?}");
        }
    }

    #[test]
    fn arc_envelope_covers_the_true_extent() {
        let q = std::f64::consts::FRAC_PI_2;
        let rows: [EllipseArc; 5] = [
            // Radii 10x1 turned 45 degrees, swept a quarter turn: the true
            // ymax is 7.106 at about 6 degrees, past the endpoints at 7.071.
            EllipseArc {
                center: DVec2::ZERO,
                radii: DVec2::new(10., 1.),
                rotation: std::f64::consts::FRAC_PI_4,
                start: 0.,
                sweep: q,
            },
            EllipseArc {
                center: DVec2::new(3., -2.),
                radii: DVec2::new(10., 3.),
                rotation: 0.7,
                start: 0.,
                sweep: std::f64::consts::TAU,
            },
            EllipseArc {
                center: DVec2::ZERO,
                radii: DVec2::new(5., 2.),
                rotation: -0.4,
                start: 1.,
                sweep: -2.,
            },
            EllipseArc {
                center: DVec2::ZERO,
                radii: DVec2::new(10., 5.),
                rotation: 0.,
                start: 0.3,
                sweep: 1.2,
            },
            EllipseArc {
                center: DVec2::new(-1., 4.),
                radii: DVec2::splat(4.),
                rotation: 1.1,
                start: 2.,
                sweep: 2.5,
            },
        ];
        for arc in rows {
            let env = arc.envelope();
            for i in 0..=360 {
                let p = arc.point(arc.start + arc.sweep * i as f64 / 360.);
                assert!(
                    p.x >= env.lower()[0] - 1e-9
                        && p.x <= env.upper()[0] + 1e-9
                        && p.y >= env.lower()[1] - 1e-9
                        && p.y <= env.upper()[1] + 1e-9,
                    "{arc:?} at {p}: outside {env:?}"
                );
            }
        }
        let bulge = EllipseArc {
            center: DVec2::ZERO,
            radii: DVec2::new(10., 1.),
            rotation: std::f64::consts::FRAC_PI_4,
            start: 0.,
            sweep: q,
        };
        assert!(bulge.envelope().upper()[1] > 7.10, "{:?}", bulge.envelope());
    }

    #[test]
    fn loops_close_across_small_gaps_only() {
        let p = DVec2::new;
        let square = [p(0., 0.), p(10., 0.), p(10., 10.), p(0., 10.)];
        let closed = || SegmentIndex::from_polylines([(&square[..], true)]);
        let gapped = |drop: f64| {
            SegmentIndex::new([
                [p(0., 0.), p(10., 0.)],
                [p(10., drop), p(10., 10.)],
                [p(10., 10.), p(0., 10.)],
                [p(0., 10.), p(0., 0.)],
            ])
        };
        let open = || SegmentIndex::from_polylines([(&square[..], false)]);
        let short_start = || {
            SegmentIndex::new([
                [p(0., 0.), p(3., 0.)],
                [p(3., 0.), p(20., 0.)],
                [p(20., 0.), p(20., 10.)],
                [p(20., 10.), p(0., 10.)],
                [p(0., 10.), p(0., 0.)],
            ])
        };
        let two_rooms = || {
            SegmentIndex::new([
                [p(20., 0.), p(20., 20.)],
                [p(0., 0.), p(20., 0.)],
                [p(20., 20.), p(0., 20.)],
                [p(0., 10.), p(0., 0.)],
                [p(0., 20.), p(0., 10.)],
                [p(20., 0.), p(30., 0.)],
                [p(30., 0.), p(30., 20.)],
                [p(30., 20.), p(20., 20.)],
            ])
        };
        let sides = |points: &[DVec2]| -> Vec<[DVec2; 2]> {
            (0..points.len())
                .map(|i| [points[i], points[(i + 1) % points.len()]])
                .collect()
        };
        let norm = |segs: &[[DVec2; 2]]| -> Vec<[(f64, f64); 2]> {
            let mut out: Vec<[(f64, f64); 2]> = segs
                .iter()
                .map(|s| {
                    let mut ends = [(s[0].x, s[0].y), (s[1].x, s[1].y)];
                    ends.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
                    ends
                })
                .collect();
            out.sort_by(|a, b| {
                a[0].0
                    .total_cmp(&b[0].0)
                    .then(a[0].1.total_cmp(&b[0].1))
                    .then(a[1].0.total_cmp(&b[1].0))
                    .then(a[1].1.total_cmp(&b[1].1))
            });
            out
        };
        let points_of = |found: &Loop| -> Vec<(f64, f64)> {
            let mut out: Vec<(f64, f64)> = found.points.iter().map(|q| (q.x, q.y)).collect();
            out.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            out
        };
        // (index, pointer, radius, loop segments and points when offered)
        type Row = (
            SegmentIndex,
            DVec2,
            f64,
            Option<(Vec<[DVec2; 2]>, Vec<DVec2>)>,
        );
        let gap_points = vec![p(0., 0.), p(10., 1.5), p(10., 10.), p(0., 10.)];
        let gap_sides = vec![
            [p(0., 0.), p(10., 0.)],
            [p(10., 1.5), p(10., 10.)],
            [p(10., 10.), p(0., 10.)],
            [p(0., 10.), p(0., 0.)],
        ];
        let short_sides = vec![
            [p(0., 0.), p(3., 0.)],
            [p(3., 0.), p(20., 0.)],
            [p(20., 0.), p(20., 10.)],
            [p(20., 10.), p(0., 10.)],
            [p(0., 10.), p(0., 0.)],
        ];
        let short_points = vec![p(0., 0.), p(3., 0.), p(20., 0.), p(20., 10.), p(0., 10.)];
        let room_sides = vec![
            [p(20., 0.), p(20., 20.)],
            [p(0., 0.), p(20., 0.)],
            [p(20., 20.), p(0., 20.)],
            [p(0., 10.), p(0., 0.)],
            [p(0., 20.), p(0., 10.)],
        ];
        let room_points = vec![p(0., 0.), p(0., 10.), p(0., 20.), p(20., 0.), p(20., 20.)];
        let rows: [Row; 8] = [
            (
                closed(),
                p(5., 0.2),
                1.,
                Some((sides(&square), square.to_vec())),
            ),
            (
                closed(),
                p(5., 5.),
                1.,
                Some((sides(&square), square.to_vec())),
            ),
            (gapped(1.5), p(5., 0.2), 2., Some((gap_sides, gap_points))),
            (gapped(3.), p(5., 0.2), 2., None),
            (open(), p(5., 0.2), 1., None),
            (closed(), p(50., 50.), 1., None),
            // The nearest segment is shorter than the gap.
            (
                short_start(),
                p(1.5, 0.2),
                4.,
                Some((short_sides, short_points)),
            ),
            // Inside the larger room near the shared wall, not the smaller
            // adjacent room whose cycle through the wall is shorter.
            (
                two_rooms(),
                p(19., 10.),
                2.,
                Some((room_sides, room_points)),
            ),
        ];
        for (index, at, radius, expected) in rows {
            let found = index.loop_at(at, radius);
            match (&found, &expected) {
                (Some(found), Some((segs, points))) => {
                    assert_eq!(norm(&found.segments), norm(segs), "{at}");
                    let mut want: Vec<(f64, f64)> = points.iter().map(|q| (q.x, q.y)).collect();
                    want.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
                    assert_eq!(points_of(found), want, "{at}");
                }
                _ => assert_eq!(found.is_some(), expected.is_some(), "{at}"),
            }
        }
    }

    /// A million segments of a jittered grid of short strokes; prints the
    /// build time and the time of one snap query. Run with
    /// `cargo test -p graphite-ui-canvas --release million -- --ignored --nocapture`.
    #[test]
    #[ignore = "a benchmark: run explicitly"]
    fn a_million_segments_answer_within_a_millisecond() {
        const SIDE: usize = 1000;
        let segments = (0..SIDE * SIDE).map(|i| {
            let at = DVec2::new((i % SIDE) as f64, (i / SIDE) as f64) * 10.;
            let turn = (i * 7919 % 628) as f64 / 100.;
            [at, at + DVec2::from_angle(turn) * 14.]
        });
        let start = Instant::now();
        let index = SegmentIndex::new(segments);
        let build = start.elapsed().as_secs_f64() * 1e3;
        let all = |_: &SnapKind| true;
        const QUERIES: usize = 100_000;
        let at = |q: usize| DVec2::new((q * 7907 % 9973) as f64, (q * 6151 % 9949) as f64) + 0.37;
        let mut hits = 0;
        let snap = latencies(QUERIES, |q| {
            let at = at(q);
            hits += usize::from(index.snap(at, 6., Some(at + 50.), &all).is_some());
        });
        eprintln!(
            "{} segments: built in {build:.0} ms; snap {snap}, {hits} of {QUERIES} hit",
            index.len()
        );
        let mut found = 0;
        let candidates = latencies(QUERIES, |q| {
            let at = at(q);
            found += index.candidates(at, 6., Some(at + 50.), &all).len();
        });
        eprintln!("candidates {candidates}, {found} found");
        assert!(
            candidates.mean < 1000.,
            "mean candidates query {candidates}"
        );
        assert!(hits > QUERIES / 2, "{hits} hits");
        assert!(snap.mean < 1000., "mean query {snap}");
    }

    /// Microseconds per call of `run` over `n` calls.
    struct Latency {
        mean: f64,
        p99: f64,
        p999: f64,
        worst: f64,
    }
    impl std::fmt::Display for Latency {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(
                f,
                "mean {:.2} us, p99 {:.1} us, p99.9 {:.1} us, worst {:.0} us",
                self.mean, self.p99, self.p999, self.worst
            )
        }
    }
    fn latencies(n: usize, mut run: impl FnMut(usize)) -> Latency {
        let mut micros: Vec<f64> = (0..n)
            .map(|q| {
                let one = Instant::now();
                run(q);
                one.elapsed().as_secs_f64() * 1e6
            })
            .collect();
        let mean = micros.iter().sum::<f64>() / n as f64;
        micros.sort_by(f64::total_cmp);
        let at = |p: f64| micros[((n as f64 * p) as usize).min(n - 1)];
        Latency {
            mean,
            p99: at(0.99),
            p999: at(0.999),
            worst: micros[n - 1],
        }
    }
}
