//! Line work: polylines and independent segments with caller ids, chunked
//! for culling, styled with widths, dashes and arrowheads in pixels or world
//! units, and built from arcs, circles, Béziers and splines to a chord
//! tolerance.
use crate::scene::{Aabb, NO_COLOR, Rgb, local_bounds, offsets};
use glam::{DQuat, DVec3, Vec3};
use std::sync::Arc;

/// The most segments in one chunk of a line set.
pub const CHUNK_SEGMENTS: usize = 16_384;
/// The most subdivisions a curve builder makes, whatever the tolerance.
const MAX_STEPS: usize = 4096;

pub(crate) const STARTS_RUN: u32 = 1;
pub(crate) const ENDS_RUN: u32 = 2;

/// A polyline in world coordinates, as a line set's builders take it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Polyline {
    pub points: Vec<DVec3>,
    pub closed: bool,
    /// The caller's id for it, reported by picks.
    pub id: Option<u64>,
}

impl Polyline {
    pub fn new(points: impl Into<Vec<DVec3>>) -> Self {
        Self {
            points: points.into(),
            ..Self::default()
        }
    }
    pub fn closed(mut self) -> Self {
        self.closed = true;
        self
    }
    pub fn id(mut self, id: u64) -> Self {
        self.id = Some(id);
        self
    }
    /// Appends `next`, dropping its first point where it repeats the last.
    pub fn then(mut self, next: Self) -> Self {
        let skip = usize::from(self.points.last() == next.points.first());
        self.points.extend(next.points.into_iter().skip(skip));
        self
    }
    /// An arc about `axis` through `center`, from `start` turning `sweep`
    /// radians, no further than `tolerance` from the true curve.
    pub fn arc(center: DVec3, start: DVec3, axis: DVec3, sweep: f64, tolerance: f64) -> Self {
        let (arm, axis) = (start - center, axis.normalize_or(DVec3::Z));
        let radius = arm.length();
        let step = if radius > tolerance && tolerance > 0. {
            2. * (1. - tolerance / radius).acos()
        } else {
            sweep.abs()
        };
        let steps = ((sweep.abs() / step.max(1e-9)).ceil() as usize).clamp(1, MAX_STEPS);
        Self::new(
            (0..=steps)
                .map(|at| {
                    let turn = DQuat::from_axis_angle(axis, sweep * at as f64 / steps as f64);
                    center + turn * arm
                })
                .collect::<Vec<_>>(),
        )
    }
    /// A closed circle about `axis`.
    pub fn circle(center: DVec3, radius: f64, axis: DVec3, tolerance: f64) -> Self {
        let axis = axis.normalize_or(DVec3::Z);
        let start = center + axis.any_orthonormal_vector() * radius;
        let mut circle = Self::arc(center, start, axis, std::f64::consts::TAU, tolerance);
        circle.points.pop();
        circle.closed()
    }
    /// A cubic Bézier through its first and last controls, split until each
    /// piece is flat to `tolerance`.
    pub fn bezier(controls: [DVec3; 4], tolerance: f64) -> Self {
        let mut points = vec![controls[0]];
        flatten(controls, tolerance.max(1e-9), 0, &mut points);
        Self::new(points)
    }
    /// A Catmull-Rom spline through `points`, to `tolerance`.
    pub fn spline(points: &[DVec3], tolerance: f64) -> Self {
        let at = |index: isize| points[index.clamp(0, points.len() as isize - 1) as usize];
        let spans = (0..points.len().saturating_sub(1) as isize).map(|i| {
            let (before, from, to, after) = (at(i - 1), at(i), at(i + 1), at(i + 2));
            Self::bezier(
                [
                    from,
                    from + (to - before) / 6.,
                    to - (after - from) / 6.,
                    to,
                ],
                tolerance,
            )
        });
        spans.fold(Self::new(points.get(..1).unwrap_or_default()), Self::then)
    }
}

fn flatten(c: [DVec3; 4], tolerance: f64, depth: usize, out: &mut Vec<DVec3>) {
    let chord = c[3] - c[0];
    let away = |p: DVec3| {
        let along = (p - c[0]).dot(chord) / chord.length_squared().max(f64::MIN_POSITIVE);
        (p - c[0] - chord * along.clamp(0., 1.)).length()
    };
    if depth >= 12 || away(c[1]).max(away(c[2])) <= tolerance {
        out.push(c[3]);
        return;
    }
    let mid = |a: DVec3, b: DVec3| (a + b) * 0.5;
    let (ab, bc, cd) = (mid(c[0], c[1]), mid(c[1], c[2]), mid(c[2], c[3]));
    let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
    let centre = mid(abc, bcd);
    flatten([c[0], ab, abc, centre], tolerance, depth + 1, out);
    flatten([centre, bcd, cd, c[3]], tolerance, depth + 1, out);
}

/// Polylines and independent segments from an origin; an independent
/// segment is a polyline of one. Split into chunks of at most
/// [`CHUNK_SEGMENTS`] with bounds, so the planner can cull them.
#[derive(Clone, Debug)]
pub struct LineSet {
    origin: DVec3,
    segments: Arc<[[Vec3; 2]]>,
    /// Per segment: the distance along its polyline to its start, as bits,
    /// and whether it starts or ends the polyline.
    marks: Arc<[[u32; 2]]>,
    /// The first segment of each polyline, ascending.
    runs: Arc<[u32]>,
    ids: Option<Arc<[u64]>>,
    colors: Option<Arc<[Rgb]>>,
    /// Chunk bounds as offsets from the origin.
    chunks: Arc<[[Vec3; 2]]>,
    bounds: Aabb,
}

impl LineSet {
    /// Independent segments at these offsets from the world origin.
    pub fn new(segments: impl Into<Arc<[[Vec3; 2]]>>) -> Self {
        let segments = segments.into();
        let runs: Vec<u32> = (0..segments.len() as u32).collect();
        Self::build(segments, runs, None)
    }

    fn build(segments: Arc<[[Vec3; 2]]>, runs: Vec<u32>, ids: Option<Arc<[u64]>>) -> Self {
        let mut marks = vec![[0, 0]; segments.len()];
        let ends = runs.iter().skip(1).copied().chain([segments.len() as u32]);
        for (&first, end) in runs.iter().zip(ends) {
            let mut along = 0_f32;
            for index in first as usize..end as usize {
                let mut flags = 0;
                if index == first as usize {
                    flags |= STARTS_RUN;
                }
                if index + 1 == end as usize {
                    flags |= ENDS_RUN;
                }
                marks[index] = [along.to_bits(), flags];
                along += segments[index][0].distance(segments[index][1]);
            }
        }
        let chunks: Vec<[Vec3; 2]> = segments
            .chunks(CHUNK_SEGMENTS)
            .map(|part| {
                let b = local_bounds(part.iter().flatten().copied(), DVec3::ZERO);
                [b.min.as_vec3(), b.max.as_vec3()]
            })
            .collect();
        Self {
            origin: DVec3::ZERO,
            bounds: local_bounds(segments.iter().flatten().copied(), DVec3::ZERO),
            segments,
            marks: marks.into(),
            runs: runs.into(),
            ids,
            colors: None,
            chunks: chunks.into(),
        }
    }

    /// Independent segments in world coordinates, stored as offsets from
    /// their centre.
    pub fn from_world(segments: &[[DVec3; 2]]) -> Self {
        Self::from_polylines(segments.iter().map(|ends| Polyline::new(ends.to_vec())))
    }

    /// Polylines in world coordinates, with their ids if any has one.
    pub fn from_polylines(polylines: impl IntoIterator<Item = Polyline>) -> Self {
        let polylines: Vec<Polyline> = polylines
            .into_iter()
            .filter(|line| line.points.len() > 1)
            .collect();
        let all: Vec<DVec3> = polylines.iter().flat_map(|l| l.points.clone()).collect();
        let (origin, _) = offsets(&all);
        let (mut segments, mut runs) = (Vec::new(), Vec::new());
        for line in &polylines {
            runs.push(segments.len() as u32);
            let local: Vec<Vec3> = line
                .points
                .iter()
                .map(|p| (*p - origin).as_vec3())
                .collect();
            segments.extend(local.windows(2).map(|pair| [pair[0], pair[1]]));
            if let (true, [first, .., last]) = (line.closed, local.as_slice()) {
                segments.push([*last, *first]);
            }
        }
        let ids = polylines
            .iter()
            .any(|line| line.id.is_some())
            .then(|| polylines.iter().map(|l| l.id.unwrap_or(0)).collect());
        Self::build(segments.into(), runs, ids).with_origin(origin)
    }
    pub fn with_origin(mut self, origin: DVec3) -> Self {
        self.bounds = local_bounds(self.segments.iter().flatten().copied(), origin);
        self.origin = origin;
        self
    }
    /// # Panics
    /// When there is not one colour per segment.
    pub fn with_colors(mut self, colors: impl Into<Arc<[Rgb]>>) -> Self {
        let colors = colors.into();
        assert_eq!(colors.len(), self.segments.len(), "one colour per segment");
        self.colors = Some(colors);
        self
    }
    /// # Panics
    /// When there is not one id per polyline.
    pub fn with_ids(mut self, ids: impl Into<Arc<[u64]>>) -> Self {
        let ids = ids.into();
        assert_eq!(ids.len(), self.runs.len(), "one id per polyline");
        self.ids = Some(ids);
        self
    }
    pub fn polyline(points: &[DVec3], closed: bool) -> Self {
        let line = Polyline::new(points.to_vec());
        Self::from_polylines([if closed { line.closed() } else { line }])
    }
    /// A square grid in the XY plane through `center`, `step` apart.
    pub fn grid(center: DVec3, half_extent: f64, step: f64) -> Self {
        let count = (half_extent / step).floor() as i32;
        let reach = (f64::from(count) * step) as f32;
        let segments: Vec<[Vec3; 2]> = (-count..=count)
            .flat_map(|line| {
                let at = (f64::from(line) * step) as f32;
                [
                    [Vec3::new(at, -reach, 0.), Vec3::new(at, reach, 0.)],
                    [Vec3::new(-reach, at, 0.), Vec3::new(reach, at, 0.)],
                ]
            })
            .collect();
        Self::new(segments).with_origin(center)
    }
    /// The X, Y and Z axes from `origin`, coloured by `colors` in that order.
    pub fn axes(origin: DVec3, length: f64, colors: [Rgb; 3]) -> Self {
        let segments = [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| [Vec3::ZERO, axis * length as f32]);
        Self::new(segments).with_origin(origin).with_colors(colors)
    }
    /// The twelve edges of `bounds`.
    pub fn bounding_box(bounds: Aabb) -> Self {
        let center = bounds.center();
        let corners = bounds.corners().map(|corner| (corner - center).as_vec3());
        let segments: Vec<[Vec3; 2]> = (0..8)
            .flat_map(|from| (0..3).map(move |axis| (from, from | 1 << axis)))
            .filter(|(from, to)| from != to)
            .map(|(from, to)| [corners[from], corners[to]])
            .collect();
        Self::new(segments).with_origin(center)
    }
    pub fn origin(&self) -> DVec3 {
        self.origin
    }
    /// Offsets from the origin.
    pub fn segments(&self) -> &[[Vec3; 2]] {
        &self.segments
    }
    /// Segment `index` in world coordinates.
    pub fn segment(&self, index: usize) -> Option<[DVec3; 2]> {
        let ends = self.segments.get(index)?;
        Some(ends.map(|end| self.origin + end.as_dvec3()))
    }
    /// The number of polylines, counting each independent segment as one.
    pub fn polylines(&self) -> usize {
        self.runs.len()
    }
    /// The polyline segment `index` belongs to.
    pub fn polyline_of(&self, index: usize) -> Option<usize> {
        (index < self.segments.len())
            .then(|| self.runs.partition_point(|&first| first as usize <= index) - 1)
    }
    /// The segments of polyline `index`.
    pub fn polyline_segments(&self, index: usize) -> std::ops::Range<usize> {
        let first = self.runs.get(index).map_or(0, |&f| f as usize);
        let end = self
            .runs
            .get(index + 1)
            .map_or(self.segments.len(), |&e| e as usize);
        first..end
    }
    /// The caller's id for polyline `index`.
    pub fn id(&self, polyline: usize) -> Option<u64> {
        self.ids.as_ref()?.get(polyline).copied()
    }
    pub fn colors(&self) -> Option<&[Rgb]> {
        self.colors.as_deref()
    }
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
    /// The bounds of chunk `index`, which holds segments from
    /// `index * CHUNK_SEGMENTS`.
    pub fn chunk_bounds(&self, index: usize) -> Aabb {
        let [min, max] = self.chunks[index];
        Aabb {
            min: self.origin + min.as_dvec3(),
            max: self.origin + max.as_dvec3(),
        }
    }
    pub(crate) fn shared_segments(&self) -> &Arc<[[Vec3; 2]]> {
        &self.segments
    }
    pub(crate) fn shared_marks(&self) -> &Arc<[[u32; 2]]> {
        &self.marks
    }
    pub(crate) fn shared_colors(&self) -> Option<&Arc<[Rgb]>> {
        self.colors.as_ref()
    }
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
}

/// What a line's width and dash lengths are measured in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineUnit {
    /// Logical pixels: the same on screen at any distance.
    #[default]
    Pixels,
    /// World units: thinner and shorter with distance.
    World,
}

/// Up to four lengths, on and off in turn from the start of each polyline;
/// all zero is a solid line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Dashes {
    pub lengths: [f32; 4],
    pub unit: LineUnit,
}

impl Dashes {
    pub const SOLID: Self = Self {
        lengths: [0.; 4],
        unit: LineUnit::Pixels,
    };
    /// On and off lengths in turn; the first four are kept.
    pub fn new(lengths: &[f32], unit: LineUnit) -> Self {
        let mut kept = [0.; 4];
        for (slot, length) in kept.iter_mut().zip(lengths) {
            *slot = length.max(0.);
        }
        Self {
            lengths: kept,
            unit,
        }
    }
}

/// Arrowheads at the ends of each polyline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrows {
    pub start: bool,
    pub end: bool,
    /// A head's length, in the width's unit; its base is half as wide.
    pub length: f32,
}

impl Default for Arrows {
    fn default() -> Self {
        Self {
            start: false,
            end: false,
            length: 12.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStyle {
    /// Used by segments without a colour of their own.
    pub color: Rgb,
    pub width: f32,
    pub unit: LineUnit,
    pub dashes: Dashes,
    pub arrows: Arrows,
}

impl Default for LineStyle {
    fn default() -> Self {
        Self {
            color: NO_COLOR,
            width: 1.,
            unit: LineUnit::Pixels,
            dashes: Dashes::SOLID,
            arrows: Arrows::default(),
        }
    }
}

impl LineStyle {
    pub fn new(color: Rgb, width: f32) -> Self {
        Self {
            color,
            width,
            ..Self::default()
        }
    }
    pub fn dashes(mut self, dashes: Dashes) -> Self {
        self.dashes = dashes;
        self
    }
    pub fn arrows(mut self, start: bool, end: bool) -> Self {
        (self.arrows.start, self.arrows.end) = (start, end);
        self
    }
    pub fn unit(mut self, unit: LineUnit) -> Self {
        self.unit = unit;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders_meet_their_tolerance_and_polylines_keep_runs_and_ids() {
        let (centre, tolerance) = (DVec3::new(500_000., 6_000_000., 0.), 0.01);
        let quarter = std::f64::consts::FRAC_PI_2;
        let start = centre + DVec3::X * 10.;
        let curves = [
            Polyline::arc(centre, start, DVec3::Z, quarter, tolerance),
            Polyline::circle(centre, 10., DVec3::Z, tolerance),
        ];
        for curve in &curves {
            for pair in curve.points.windows(2) {
                let middle = (pair[0] + pair[1]) * 0.5;
                let sag = 10. - middle.distance(centre);
                assert!((0.0..=tolerance + 1e-9).contains(&sag), "{sag}");
            }
        }
        assert!(curves[1].closed);
        let s = [DVec3::ZERO, DVec3::new(1., 2., 0.), DVec3::new(3., 0., 0.)];
        let spline = Polyline::spline(&s, 1e-3);
        assert!(
            s.iter().all(|p| spline.points.contains(p)),
            "through its points"
        );
        let bezier = Polyline::bezier([s[0], s[1], s[1], s[2]], 1e-3);
        assert_eq!(
            (bezier.points[0], *bezier.points.last().unwrap()),
            (s[0], s[2])
        );

        let set = LineSet::from_polylines([
            Polyline::new(s.to_vec()).id(7),
            Polyline::new(vec![DVec3::ZERO, DVec3::X]).closed(),
        ]);
        assert_eq!(set.segments().len(), 2 + 2);
        assert_eq!(set.polylines(), 2);
        let found: Vec<_> = (0..5).map(|s| set.polyline_of(s)).collect();
        assert_eq!(found, [Some(0), Some(0), Some(1), Some(1), None]);
        assert_eq!((set.id(0), set.id(1)), (Some(7), Some(0)));
        let flags: Vec<u32> = set.shared_marks().iter().map(|m| m[1]).collect();
        assert_eq!(flags, [STARTS_RUN, ENDS_RUN, STARTS_RUN, ENDS_RUN]);
        let along = f32::from_bits(set.shared_marks()[1][0]);
        assert!((along - 5_f32.sqrt()).abs() < 1e-5, "{along}");
        let many = LineSet::new(vec![[Vec3::ZERO, Vec3::X]; CHUNK_SEGMENTS + 1]);
        assert_eq!(
            (many.chunk_count(), many.polylines()),
            (2, CHUNK_SEGMENTS + 1)
        );
    }
}
