//! Placement of captions beside lines and inside areas, clear of obstacles
//! and of each other: pure geometry, deterministic, so every viewer of a
//! saved result places the same captions in the same spots.
use crate::geom::{WorldRect, label_point};
use glam::DVec2;

/// What a caption belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LabelTarget<'a> {
    /// Beside a polyline: parallel to one of its segments, upright, above
    /// it, sliding along it and then stepping away from it to stay clear.
    Along(&'a [DVec2]),
    /// Inside a closed polygon at its [`label_point`], or outside on a
    /// leader when it does not fit.
    Inside(&'a [DVec2]),
}

/// One caption to place: its target and the size of its box, in world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelRequest<'a> {
    pub target: LabelTarget<'a>,
    pub size: DVec2,
}

impl<'a> LabelRequest<'a> {
    pub fn along(points: &'a [DVec2], size: DVec2) -> Self {
        Self {
            target: LabelTarget::Along(points),
            size,
        }
    }
    pub fn inside(polygon: &'a [DVec2], size: DVec2) -> Self {
        Self {
            target: LabelTarget::Inside(polygon),
            size,
        }
    }
}

/// Where a caption goes: drawn centred (`Align::Center`, `Baseline::Middle`)
/// at `center`, turned by `rotation`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelPlacement {
    pub center: DVec2,
    pub size: DVec2,
    /// Radians from the x axis, turning as the y axis runs, in `-π/2..π/2`
    /// so the text never reads upside down.
    pub rotation: f64,
    /// From the target to the caption's nearest edge, when the caption sits
    /// away from it.
    pub leader: Option<[DVec2; 2]>,
    /// `false` when every spot tried met an obstacle; the caption then sits
    /// at its first choice.
    pub clear: bool,
}

impl LabelPlacement {
    /// The corners of the caption's box, from its top left as read.
    pub fn corners(&self) -> [DVec2; 4] {
        Oriented::new(self.center, DVec2::from_angle(self.rotation), self.size).corners()
    }
}

/// Places each caption in order, clear of `obstacles`, of the lines and
/// areas they label and of the captions placed before it.
pub fn place_labels(requests: &[LabelRequest], obstacles: &[WorldRect]) -> Vec<LabelPlacement> {
    let reach = requests
        .iter()
        .map(|r| r.size.abs().max_element())
        .fold(0., f64::max);
    let targets = requests.iter().flat_map(|r| match r.target {
        LabelTarget::Along(points) | LabelTarget::Inside(points) => points.iter().copied(),
    });
    let bounds = obstacles
        .iter()
        .fold(WorldRect::from_points(targets), |b, r| b.union(*r));
    let mut taken = Taken::new(bounds, obstacles.len() + requests.len(), reach);
    for rect in obstacles.iter().filter(|rect| !rect.is_empty()) {
        taken.insert(Oriented::new(rect.center(), DVec2::X, rect.size()));
    }
    requests
        .iter()
        .map(|request| {
            let placement = place(request, &taken);
            let placed = Oriented::new(
                placement.center,
                DVec2::from_angle(placement.rotation),
                placement.size,
            );
            taken.insert(placed);
            placement
        })
        .collect()
}

/// How many steps away from its line a caption takes before a leader.
const LEVELS: usize = 3;
/// How many rings of spots around its anchor a leadered caption tries.
const RINGS: usize = 8;
/// The directions, in the caption's frame (y down), of the ring spots.
const RING: [(f64, f64); 8] = [
    (1., 0.),
    (-1., 0.),
    (0., -1.),
    (1., -1.),
    (-1., -1.),
    (0., 1.),
    (1., 1.),
    (-1., 1.),
];

fn place(request: &LabelRequest, taken: &Taken) -> LabelPlacement {
    let size = Some(request.size.abs())
        .filter(|s| s.is_finite())
        .unwrap_or_default();
    let gap = 0.3 * size.y;
    let free = |b: &Oriented| {
        let clearance = b.grown(gap / 2.);
        !taken.any_overlapping(&clearance)
    };
    let mut first = None;
    let mut keep = |b: Oriented, leader: Option<[DVec2; 2]>, ok: bool| {
        let placement = LabelPlacement {
            center: b.center,
            size,
            rotation: b.axis.to_angle(),
            leader,
            clear: true,
        };
        first.get_or_insert(placement);
        ok.then_some(placement)
    };
    let found = match request.target {
        LabelTarget::Along(points) => along(points, size, gap, &free, &mut keep),
        LabelTarget::Inside(polygon) => inside(polygon, size, gap, &free, &mut keep),
    };
    found.unwrap_or_else(|| LabelPlacement {
        clear: false,
        ..first.expect("every target tries at least one spot")
    })
}

type Keep<'k> = dyn FnMut(Oriented, Option<[DVec2; 2]>, bool) -> Option<LabelPlacement> + 'k;

fn along(
    points: &[DVec2],
    size: DVec2,
    gap: f64,
    free: &dyn Fn(&Oriented) -> bool,
    keep: &mut Keep,
) -> Option<LabelPlacement> {
    // Only segments with a direction count: no zero, overflowing or NaN runs.
    let segments: Vec<(DVec2, DVec2, f64)> = points
        .windows(2)
        .filter(|pair| (pair[1] - pair[0]).try_normalize().is_some())
        .scan(0., |start, pair| {
            let at = *start;
            *start += pair[0].distance(pair[1]);
            Some((pair[0], pair[1], at))
        })
        .collect();
    let Some(&(a, b, _)) = segments.first() else {
        let at = points
            .iter()
            .copied()
            .find(|p| p.is_finite())
            .unwrap_or_default();
        return ring(at, DVec2::X, size, gap, &|b| free(b), keep, |_| at);
    };
    let total: f64 = segments.iter().map(|&(a, b, _)| a.distance(b)).sum();
    let middle = total / 2.;
    let clear_of_line = |b: &Oriented| !segments.iter().any(|&(a, c, _)| b.meets_segment(a, c));

    // Stations along segments the caption fits beside, nearest the middle first.
    let step = (size.x / 2.).max(total / 64.);
    let mut stations = Vec::new();
    for (index, &(a, b, start)) in segments.iter().enumerate() {
        let room = a.distance(b) - size.x;
        if room < 0. {
            continue;
        }
        let low = start + size.x / 2.;
        let count = (room / step).ceil().clamp(1., 64.);
        stations.extend((0..=count as usize).map(|i| (low + room * i as f64 / count, index)));
        stations.push((middle.clamp(low, low + room), index));
    }
    stations.sort_by(|p, q| {
        (p.0 - middle)
            .abs()
            .total_cmp(&(q.0 - middle).abs())
            .then(p.0.total_cmp(&q.0))
    });
    stations.dedup_by(|p, q| (p.0 - q.0).abs() < 1e-9 && p.1 == q.1);

    for level in 0..LEVELS {
        let offset = gap + size.y / 2. + level as f64 * (size.y + gap);
        for side in [1., -1.] {
            for &(station, index) in &stations {
                let (a, b, start) = segments[index];
                let direction = (b - a).normalize();
                let axis = upright(direction);
                let center = a + direction * (station - start) + above(axis) * side * offset;
                let spot = Oriented::new(center, axis, size);
                if let Some(found) = keep(spot, None, clear_of_line(&spot) && free(&spot)) {
                    return Some(found);
                }
            }
        }
    }

    let (anchor, axis) = segments
        .iter()
        .find(|(a, b, start)| start + a.distance(*b) >= middle)
        .map(|&(a, b, start)| {
            let direction = (b - a).normalize();
            (a + direction * (middle - start), upright(direction))
        })
        .unwrap_or((a, upright((b - a).normalize())));
    let nearest = |p: DVec2| {
        segments
            .iter()
            .map(|&(a, b, _)| nearest_on_segment(p, a, b))
            .min_by(|p0, p1| p0.distance(p).total_cmp(&p1.distance(p)))
            .unwrap_or(anchor)
    };
    ring(
        anchor,
        axis,
        size,
        gap,
        &|b| clear_of_line(b) && free(b),
        keep,
        nearest,
    )
}

fn inside(
    polygon: &[DVec2],
    size: DVec2,
    gap: f64,
    free: &dyn Fn(&Oriented) -> bool,
    keep: &mut Keep,
) -> Option<LabelPlacement> {
    let pole = label_point(polygon);
    let edges = || (0..polygon.len()).map(|i| (polygon[i], polygon[(i + 1) % polygon.len()]));
    let within = |b: &Oriented| {
        polygon.len() >= 3
            && crate::geom::polygon_contains(polygon, b.center)
            && !edges().any(|(a, c)| b.grown(gap / 2.).meets_segment(a, c))
    };
    let step = size.y / 2.;
    for ring in 0..4 {
        let directions: &[(f64, f64)] = if ring == 0 { &[(0., 0.)] } else { &RING };
        for &(x, y) in directions {
            let spot = Oriented::new(pole + DVec2::new(x, y) * step * ring as f64, DVec2::X, size);
            if let Some(found) = keep(spot, None, within(&spot) && free(&spot)) {
                return Some(found);
            }
        }
    }
    let outside = |b: &Oriented| {
        !crate::geom::polygon_contains(polygon, b.center)
            && !edges().any(|(a, c)| b.grown(gap / 2.).meets_segment(a, c))
    };
    ring(
        pole,
        DVec2::X,
        size,
        gap,
        &|b| outside(b) && free(b),
        keep,
        |_| pole,
    )
}

/// Spots around `anchor` in growing rings, each joined back by a leader
/// from the point `from` gives for the spot's centre.
fn ring(
    anchor: DVec2,
    axis: DVec2,
    size: DVec2,
    gap: f64,
    valid: &dyn Fn(&Oriented) -> bool,
    keep: &mut Keep,
    from: impl Fn(DVec2) -> DVec2,
) -> Option<LabelPlacement> {
    for level in 0..RINGS {
        let reach = gap + level as f64 * (size.y + gap);
        for (x, y) in RING {
            let local = DVec2::new(x * (size.x / 2. + reach), y * (size.y / 2. + reach));
            let spot = Oriented::new(anchor + axis.rotate(local), axis, size);
            let start = from(spot.center);
            if let Some(found) = keep(spot, Some([start, spot.nearest(start)]), valid(&spot)) {
                return Some(found);
            }
        }
    }
    None
}

/// The reading direction of text laid along `direction`: never upside down,
/// and reading upward on a vertical line.
fn upright(direction: DVec2) -> DVec2 {
    if direction.x.abs() <= 1e-12 {
        DVec2::NEG_Y
    } else if direction.x < 0. {
        -direction
    } else {
        direction
    }
}

/// The side above text read along `axis`, with y running down.
fn above(axis: DVec2) -> DVec2 {
    -axis.perp()
}

fn nearest_on_segment(p: DVec2, a: DVec2, b: DVec2) -> DVec2 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared()).clamp(0., 1.);
    a + ab * t
}

/// A box turned so its x axis runs along `axis`.
#[derive(Clone, Copy, Debug)]
struct Oriented {
    center: DVec2,
    axis: DVec2,
    half: DVec2,
}

impl Oriented {
    fn new(center: DVec2, axis: DVec2, size: DVec2) -> Self {
        Self {
            center,
            axis,
            half: size.abs() / 2.,
        }
    }
    fn grown(self, by: f64) -> Self {
        Self {
            half: self.half + by,
            ..self
        }
    }
    fn local(&self, p: DVec2) -> DVec2 {
        DVec2::new(self.axis.x, -self.axis.y).rotate(p - self.center)
    }
    fn corners(&self) -> [DVec2; 4] {
        let h = self.half;
        [(-h.x, -h.y), (h.x, -h.y), (h.x, h.y), (-h.x, h.y)]
            .map(|c| self.center + self.axis.rotate(DVec2::from(c)))
    }
    fn bounds(&self) -> WorldRect {
        let reach = self.axis.abs() * self.half.x + self.axis.perp().abs() * self.half.y;
        WorldRect::new(self.center - reach, self.center + reach)
    }
    fn nearest(&self, p: DVec2) -> DVec2 {
        let local = self.local(p).clamp(-self.half, self.half);
        self.center + self.axis.rotate(local)
    }
    /// Whether the two boxes share more than an edge, by separating axes.
    fn overlaps(&self, other: &Self) -> bool {
        let between = other.center - self.center;
        [self.axis, self.axis.perp(), other.axis, other.axis.perp()]
            .iter()
            .all(|&n| {
                let reach = |b: &Self| {
                    b.half.x * b.axis.dot(n).abs() + b.half.y * b.axis.perp().dot(n).abs()
                };
                between.dot(n).abs() < reach(self) + reach(other) - 1e-9
            })
    }
    /// Whether the segment `a`..`b` passes through the box, by clipping it
    /// to the box in the box's frame.
    fn meets_segment(&self, a: DVec2, b: DVec2) -> bool {
        let (p, q) = (self.local(a), self.local(b));
        let d = q - p;
        let (mut low, mut high) = (0f64, 1f64);
        for axis in 0..2 {
            let (start, run, half) = (p[axis], d[axis], self.half[axis]);
            if run.abs() < 1e-12 {
                if start.abs() > half {
                    return false;
                }
                continue;
            }
            let (t0, t1) = ((-half - start) / run, (half - start) / run);
            low = low.max(t0.min(t1));
            high = high.min(t0.max(t1));
            if low > high {
                return false;
            }
        }
        true
    }
}

/// The boxes already on the sheet, obstacles and placed captions, in a
/// grid of buckets: built in one pass, which an R-tree's bulk load is not,
/// so one caption against a thousand neighbours stays well under budget.
struct Taken {
    boxes: Vec<Oriented>,
    cells: Vec<Vec<u32>>,
    /// Boxes spanning too many cells, tested one by one.
    wide: Vec<u32>,
    origin: DVec2,
    cell: f64,
    columns: usize,
    rows: usize,
}

impl Taken {
    /// Most cells a box may span on each axis before it is kept as wide.
    const SPAN: usize = 16;

    /// Sized for about one box per cell over `bounds`, and cells no smaller
    /// than the largest caption.
    fn new(bounds: WorldRect, count: usize, reach: f64) -> Self {
        let size = bounds.size().max(DVec2::splat(1e-9));
        let cell = (size.x * size.y / count.max(1) as f64)
            .sqrt()
            .max(reach)
            .max(size.max_element() / 4096.);
        let columns = (size.x / cell).ceil().max(1.) as usize;
        let rows = (size.y / cell).ceil().max(1.) as usize;
        Self {
            boxes: Vec::with_capacity(count),
            cells: vec![Vec::new(); columns * rows],
            wide: Vec::new(),
            origin: if bounds.is_empty() {
                DVec2::ZERO
            } else {
                bounds.min
            },
            cell,
            columns,
            rows,
        }
    }
    /// The cells `rect` covers, clamped to the grid: clamping keeps any
    /// two overlapping ranges overlapping, so boxes off the grid still meet.
    fn span(
        &self,
        rect: WorldRect,
    ) -> (
        std::ops::RangeInclusive<usize>,
        std::ops::RangeInclusive<usize>,
    ) {
        let index = |v: f64, origin: f64, last: usize| {
            ((v - origin) / self.cell).floor().clamp(0., last as f64) as usize
        };
        let (x0, x1) = (
            index(rect.min.x, self.origin.x, self.columns - 1),
            index(rect.max.x, self.origin.x, self.columns - 1),
        );
        let (y0, y1) = (
            index(rect.min.y, self.origin.y, self.rows - 1),
            index(rect.max.y, self.origin.y, self.rows - 1),
        );
        (x0..=x1, y0..=y1)
    }
    fn insert(&mut self, b: Oriented) {
        let id = self.boxes.len() as u32;
        self.boxes.push(b);
        let (xs, ys) = self.span(b.bounds());
        if xs.clone().count() > Self::SPAN || ys.clone().count() > Self::SPAN {
            self.wide.push(id);
            return;
        }
        for y in ys {
            for x in xs.clone() {
                self.cells[y * self.columns + x].push(id);
            }
        }
    }
    fn any_overlapping(&self, b: &Oriented) -> bool {
        let meets = |&id: &u32| self.boxes[id as usize].overlaps(b);
        let (xs, ys) = self.span(b.bounds());
        self.wide.iter().any(meets)
            || ys.into_iter().any(|y| {
                xs.clone()
                    .any(|x| self.cells[y * self.columns + x].iter().any(meets))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::{polygon_contains, segment_distance};
    use std::f64::consts::FRAC_PI_2;

    fn v(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<DVec2> {
        vec![v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1)]
    }

    /// What each caption of a row must show beyond the rules every caption keeps.
    #[derive(Clone, Copy, Debug)]
    enum Expect {
        /// Beside its line on the side above as read, turned to `rotation`,
        /// between its ends, without a leader.
        Above(f64),
        /// Wholly inside its polygon, without a leader.
        Inside,
        /// Away from its target on a leader, not over the target.
        Leader,
    }

    enum Shape {
        Along(Vec<DVec2>),
        Inside(Vec<DVec2>),
    }

    struct Case {
        id: &'static str,
        shapes: Vec<(Shape, DVec2, Expect)>,
        obstacles: Vec<WorldRect>,
    }

    fn cases() -> Vec<Case> {
        let caption = v(30., 8.);
        let line = |a: DVec2, b: DVec2, expect| (Shape::Along(vec![a, b]), caption, expect);
        let ell = |w: f64| {
            vec![
                v(0., 0.),
                v(w, 0.),
                v(w, 100. - w),
                v(100., 100. - w),
                v(100., 100.),
                v(0., 100.),
            ]
        };
        let room = vec![
            v(0., 0.),
            v(120., 0.),
            v(120., 100.),
            v(80., 100.),
            v(80., 30.),
            v(40., 30.),
            v(40., 100.),
            v(0., 100.),
        ];
        let stacked = (0..10)
            .map(|i| {
                let y = 6. * i as f64;
                (
                    Shape::Along(vec![v(0., y), v(200., y)]),
                    v(40., 8.),
                    Expect::Above(0.),
                )
            })
            .collect();
        vec![
            Case {
                id: "UI-ME-401 length above its line, upright either way, vertical reads up",
                shapes: vec![
                    line(v(0., 0.), v(100., 0.), Expect::Above(0.)),
                    line(v(100., 50.), v(0., 50.), Expect::Above(0.)),
                    line(v(200., 0.), v(200., 100.), Expect::Above(-FRAC_PI_2)),
                    line(v(300., 100.), v(380., 20.), Expect::Above(-FRAC_PI_2 / 2.)),
                ],
                obstacles: vec![],
            },
            Case {
                id: "UI-ME-402 short segment moves outside on a leader",
                shapes: vec![line(v(0., 0.), v(10., 0.), Expect::Leader)],
                obstacles: vec![],
            },
            Case {
                id: "UI-ME-402 an obstacle over the middle slides the caption along",
                shapes: vec![line(v(0., 0.), v(100., 0.), Expect::Above(0.))],
                obstacles: vec![WorldRect::new(v(40., -20.), v(60., -1.))],
            },
            Case {
                id: "UI-ME-402 thin L-shaped area moves outside; a wide one keeps it inside",
                shapes: vec![
                    (Shape::Inside(ell(6.)), caption, Expect::Leader),
                    (Shape::Inside(ell(30.)), caption, Expect::Inside),
                ],
                obstacles: vec![],
            },
            Case {
                id: "UI-ME-401 concave room keeps its caption inside",
                shapes: vec![(Shape::Inside(room), caption, Expect::Inside)],
                obstacles: vec![],
            },
            Case {
                id: "UI-ME-402 tiny area moves outside on a leader",
                shapes: vec![(Shape::Inside(rect(0., 0., 4., 4.)), caption, Expect::Leader)],
                obstacles: vec![],
            },
            Case {
                id: "UI-ME-402 area with perimeter on one rectangle",
                shapes: vec![
                    (
                        Shape::Inside(rect(0., 0., 100., 60.)),
                        caption,
                        Expect::Inside,
                    ),
                    line(v(100., 60.), v(0., 60.), Expect::Above(0.)),
                ],
                obstacles: vec![],
            },
            Case {
                id: "UI-ME-402 ten stacked lengths slide along their lines",
                shapes: stacked,
                obstacles: vec![],
            },
        ]
    }

    fn line_extent(points: &[DVec2], p: DVec2) -> bool {
        points.windows(2).any(|s| {
            let ab = s[1] - s[0];
            (0. ..=1.).contains(&((p - s[0]).dot(ab) / ab.length_squared()))
        })
    }

    #[test]
    fn placement_table() {
        for case in cases() {
            let requests: Vec<LabelRequest> = case
                .shapes
                .iter()
                .map(|(shape, size, _)| match shape {
                    Shape::Along(points) => LabelRequest::along(points, *size),
                    Shape::Inside(polygon) => LabelRequest::inside(polygon, *size),
                })
                .collect();
            let placed = place_labels(&requests, &case.obstacles);
            assert_eq!(
                placed,
                place_labels(&requests, &case.obstacles),
                "{}",
                case.id
            );
            let boxes: Vec<Oriented> = placed
                .iter()
                .map(|p| Oriented::new(p.center, DVec2::from_angle(p.rotation), p.size))
                .collect();
            for (i, (p, (shape, _, expect))) in placed.iter().zip(&case.shapes).enumerate() {
                let at = format!("{}: caption {i} {p:?}", case.id);
                let b = boxes[i];
                assert!(p.clear, "{at}");
                assert!((-FRAC_PI_2..FRAC_PI_2).contains(&p.rotation), "{at}");
                assert!(!boxes[..i].iter().any(|o| o.overlaps(&b)), "{at}");
                let obstacle = |r: &WorldRect| Oriented::new(r.center(), DVec2::X, r.size());
                assert!(
                    !case.obstacles.iter().any(|r| obstacle(r).overlaps(&b)),
                    "{at}"
                );
                let (points, closed) = match shape {
                    Shape::Along(points) => (points, false),
                    Shape::Inside(polygon) => (polygon, true),
                };
                let count = if closed {
                    points.len()
                } else {
                    points.len() - 1
                };
                let meets =
                    (0..count).any(|j| b.meets_segment(points[j], points[(j + 1) % points.len()]));
                match *expect {
                    Expect::Above(rotation) => {
                        assert!(p.leader.is_none() && !meets, "{at}");
                        assert!((p.rotation - rotation).abs() < 1e-9, "{at}");
                        let foot = nearest_on_segment(p.center, points[0], points[1]);
                        assert!((p.center - foot).dot(above(b.axis)) > 0., "{at}");
                        assert!(b.corners().iter().all(|&c| line_extent(points, c)), "{at}");
                    }
                    Expect::Inside => {
                        assert!(p.leader.is_none() && !meets, "{at}");
                        assert!(polygon_contains(points, p.center), "{at}");
                    }
                    Expect::Leader => {
                        let [from, to] = p.leader.expect(&at);
                        assert!(!meets && from.distance(to) > 0., "{at}");
                        assert!(!closed || !polygon_contains(points, p.center), "{at}");
                    }
                }
            }
        }
    }

    #[test]
    fn label_point_is_deepest_inside() {
        let room = [
            v(0., 0.),
            v(120., 0.),
            v(120., 100.),
            v(80., 100.),
            v(80., 30.),
            v(40., 30.),
            v(40., 100.),
            v(0., 100.),
        ];
        let deep = |polygon: &[DVec2], p: DVec2| {
            let n = polygon.len();
            (0..n)
                .map(|i| segment_distance(p, polygon[i], polygon[(i + 1) % n]))
                .fold(f64::INFINITY, f64::min)
        };
        for (polygon, depth) in [
            (rect(0., 0., 100., 60.).as_slice(), 30.),
            (&room[..], 20.),
            (&rect(0., 0., 1000., 2.)[..], 1.),
        ] {
            let p = label_point(polygon);
            assert!(polygon_contains(polygon, p), "{p}");
            assert!(deep(polygon, p) >= 0.98 * depth, "{p} {depth}");
        }
    }

    /// Degenerate shapes and sizes end, without panicking, at finite upright spots.
    #[test]
    fn degenerate_inputs() {
        let (nan, inf) = (f64::NAN, f64::INFINITY);
        let shapes = [
            vec![],
            vec![v(1., 1.)],
            vec![v(0., 0.), v(5., 5.)],
            vec![v(0., 0.), v(1., 1.), v(2., 2.)],
            vec![v(0., 0.), v(2., 2.), v(2., 0.), v(0., 2.)],
            vec![v(0., 0.), v(nan, 0.), v(10., 10.)],
            vec![v(nan, nan); 3],
            vec![v(-inf, 0.), v(inf, 0.), v(0., 10.)],
            vec![v(0., 0.), v(1e-320, 0.), v(0., 1e-300)],
            vec![v(0., 0.), v(1e-13, 100.)],
            vec![v(0., 0.), v(-1e-13, -100.)],
        ];
        let obstacles = [
            WorldRect::new(v(nan, nan), v(1., 1.)),
            WorldRect::new(v(-inf, -inf), v(inf, inf)),
        ];
        for shape in &shapes {
            assert!(label_point(shape).is_finite(), "{shape:?}");
            for (size, obstacles) in [(v(30., 8.), &[][..]), (v(nan, inf), &obstacles[..])] {
                let requests = [
                    LabelRequest::inside(shape, size),
                    LabelRequest::along(shape, size),
                ];
                for p in place_labels(&requests, obstacles) {
                    assert!(p.center.is_finite(), "{shape:?} {p:?}");
                    assert!(
                        (-FRAC_PI_2..FRAC_PI_2).contains(&p.rotation),
                        "{shape:?} {p:?}"
                    );
                }
            }
        }
    }

    /// A repeatable stream of numbers in 0..1 (splitmix64).
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        }
        fn point(&mut self, within: f64) -> DVec2 {
            v(self.next(), self.next()) * within
        }
    }

    /// UI-ME-004 and the 1,000-against-10k case; run with
    /// `cargo test -p graphite-ui-canvas --release labels -- --ignored --nocapture`.
    #[test]
    #[ignore = "a benchmark: run explicitly"]
    fn timings() {
        let mut random = Random(11);
        let obstacles: Vec<WorldRect> = (0..10_000)
            .map(|_| {
                let at = random.point(10_000.);
                WorldRect::new(
                    at,
                    at + v(10. + random.next() * 30., 6. + random.next() * 6.),
                )
            })
            .collect();
        let shapes: Vec<(bool, Vec<DVec2>)> = (0..1_000)
            .map(|i| {
                let at = random.point(10_000.);
                if i % 3 == 0 {
                    let s = 20. + random.next() * 60.;
                    (true, rect(at.x, at.y, at.x + s, at.y + s * 0.7))
                } else {
                    (false, vec![at, at + random.point(160.) - 80.])
                }
            })
            .collect();
        let requests: Vec<LabelRequest> = shapes
            .iter()
            .map(|(closed, points)| {
                if *closed {
                    LabelRequest::inside(points, v(30., 8.))
                } else {
                    LabelRequest::along(points, v(30., 8.))
                }
            })
            .collect();
        let start = std::time::Instant::now();
        let placed = place_labels(&requests, &obstacles);
        let bulk = start.elapsed().as_secs_f64() * 1e3;
        let clear = placed.iter().filter(|p| p.clear).count();
        let leaders = placed.iter().filter(|p| p.leader.is_some()).count();
        let boxes: Vec<Oriented> = placed
            .iter()
            .map(|p| Oriented::new(p.center, DVec2::from_angle(p.rotation), p.size))
            .collect();
        for (i, b) in boxes.iter().enumerate() {
            let near = |o: &Oriented| o.overlaps(b);
            let obstacle = |r: &WorldRect| Oriented::new(r.center(), DVec2::X, r.size());
            assert!(
                !boxes[..i].iter().any(near),
                "caption {i} meets an earlier one"
            );
            assert!(
                !obstacles.iter().map(obstacle).any(|o| near(&o)),
                "caption {i}"
            );
        }

        let line = [v(0., 0.), v(200., 0.)];
        let neighbours: Vec<WorldRect> = (0..1_000)
            .map(|i| {
                let at = v((i % 40) as f64 * 40. - 600., (i / 40) as f64 * 14. - 175.);
                WorldRect::new(at, at + v(30., 8.))
            })
            .collect();
        let one = [LabelRequest::along(&line, v(30., 8.))];
        let runs = 200;
        let start = std::time::Instant::now();
        for _ in 0..runs {
            std::hint::black_box(place_labels(&one, &neighbours));
        }
        let single = start.elapsed().as_secs_f64() * 1e3 / runs as f64;
        println!(
            "labels: 1,000 against 10,000 obstacles {bulk:.2} ms ({clear} clear, {leaders} on \
             leaders); one against 1,000 neighbours {single:.3} ms"
        );
        assert!(single <= 0.5, "UI-ME-004: {single:.3} ms");
    }
}
