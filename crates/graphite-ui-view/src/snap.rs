use crate::space::ViewSpace;
use glam::{DVec2, DVec3};
use std::borrow::Cow;

/// An open id for a kind of snap; applications add their own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SnapKind(pub Cow<'static, str>);

impl SnapKind {
    pub const GRID: Self = Self(Cow::Borrowed("grid"));
    pub const VERTEX: Self = Self(Cow::Borrowed("vertex"));
    pub const ENDPOINT: Self = Self(Cow::Borrowed("endpoint"));
    pub const MIDPOINT: Self = Self(Cow::Borrowed("midpoint"));
    pub const CENTER: Self = Self(Cow::Borrowed("center"));
    pub const INTERSECTION: Self = Self(Cow::Borrowed("intersection"));
    /// The foot of a perpendicular from the point a gesture started at.
    pub const PERPENDICULAR: Self = Self(Cow::Borrowed("perpendicular"));
    /// The closest point of a line or curve.
    pub const NEAREST: Self = Self(Cow::Borrowed("nearest"));
    pub const GUIDE: Self = Self(Cow::Borrowed("guide"));
    /// A point where an arc meets one of its axes.
    pub const QUADRANT: Self = Self(Cow::Borrowed("quadrant"));
    /// A point where a line from the gesture's anchor touches an arc.
    pub const TANGENT: Self = Self(Cow::Borrowed("tangent"));
}

/// A world point snapping works on, axis by axis.
pub trait SnapPoint: Copy {
    const AXES: usize;
    fn axis(&self, i: usize) -> f64;
    fn set_axis(&mut self, i: usize, value: f64);
}

impl SnapPoint for DVec2 {
    const AXES: usize = 2;
    fn axis(&self, i: usize) -> f64 {
        self[i]
    }
    fn set_axis(&mut self, i: usize, value: f64) {
        self[i] = value;
    }
}

impl SnapPoint for DVec3 {
    const AXES: usize = 3;
    fn axis(&self, i: usize) -> f64 {
        self[i]
    }
    fn set_axis(&mut self, i: usize, value: f64) {
        self[i] = value;
    }
}

/// The axes a snap holds, as bits: an alignment guide holds one, a vertex all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Axes(pub u8);

impl Axes {
    pub const ALL: Self = Self(u8::MAX);
    pub const fn only(axis: usize) -> Self {
        Self(1 << axis)
    }
    pub const fn holds(self, axis: usize) -> bool {
        self.0 & (1 << axis) != 0
    }
}

/// A candidate: where proposed point `source` would go.
#[derive(Clone, Debug, PartialEq)]
pub struct Snap<P> {
    pub position: P,
    pub kind: SnapKind,
    pub axes: Axes,
    /// Higher wins a tie on distance.
    pub priority: i32,
    /// Pixels from the proposed point.
    pub distance: f64,
    /// Index into [`SnapQuery::points`].
    pub source: usize,
    /// A line to draw while the snap holds.
    pub guide: Option<[P; 2]>,
}

/// What is being placed: one point, or several moved together.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapQuery<P> {
    pub points: Vec<P>,
    /// Pixels within which a snap counts.
    pub radius: f64,
    /// World units per pixel at the points.
    pub units_per_pixel: f64,
    /// Kinds wanted; empty for all.
    pub kinds: Vec<SnapKind>,
}

impl<P> SnapQuery<P> {
    pub fn wants(&self, kind: &SnapKind) -> bool {
        self.kinds.is_empty() || self.kinds.contains(kind)
    }
}

/// Offers snaps for a query: grid, geometry, guides, the application's own.
pub trait SnapProvider<S: ViewSpace> {
    /// Called as a gesture starts, to gather what it snaps to from the view.
    fn prepare(&mut self, _cx: &S::Cx) {}
    fn snaps(&self, query: &SnapQuery<S::Point>, out: &mut Vec<Snap<S::Point>>);
}

/// The chosen move: add `offset` to every proposed point.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapped<P> {
    pub offset: P,
    /// The snap used for each axis, if any.
    pub used: Vec<Option<Snap<P>>>,
}

impl<P: SnapPoint> Snapped<P> {
    pub fn apply(&self, point: P) -> P {
        let mut out = point;
        for i in 0..P::AXES {
            out.set_axis(i, point.axis(i) + self.offset.axis(i));
        }
        out
    }
}

/// Picks the snap per axis.
pub trait SnapResolver<P> {
    fn resolve(&self, query: &SnapQuery<P>, snaps: &[Snap<P>]) -> Snapped<P>;
}

/// Per axis, the nearest snap in pixels within the radius, then the highest priority.
#[derive(Clone, Copy, Debug, Default)]
pub struct NearestSnap;

impl<P: SnapPoint> SnapResolver<P> for NearestSnap {
    fn resolve(&self, query: &SnapQuery<P>, snaps: &[Snap<P>]) -> Snapped<P> {
        let mut offset = query.points.first().copied().map(|mut p| {
            (0..P::AXES).for_each(|i| p.set_axis(i, 0.));
            p
        });
        let mut used = vec![None; P::AXES];
        for (axis, slot) in used.iter_mut().enumerate() {
            let best = snaps
                .iter()
                .filter(|s| s.axes.holds(axis) && s.distance <= query.radius)
                .filter(|s| s.source < query.points.len())
                .min_by(|a, b| {
                    a.distance
                        .total_cmp(&b.distance)
                        .then(b.priority.cmp(&a.priority))
                });
            if let (Some(snap), Some(offset)) = (best, offset.as_mut()) {
                let from = query.points[snap.source].axis(axis);
                offset.set_axis(axis, snap.position.axis(axis) - from);
                *slot = Some(snap.clone());
            }
        }
        let offset = offset.unwrap_or_else(|| panic!("a snap query needs a point"));
        Snapped { offset, used }
    }
}

/// Snaps every axis to a grid of `spacing` world units from `origin`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSnap<P> {
    pub spacing: f64,
    pub origin: P,
    pub priority: i32,
}

impl<S: ViewSpace> SnapProvider<S> for GridSnap<S::Point>
where
    S::Point: SnapPoint,
{
    fn snaps(&self, query: &SnapQuery<S::Point>, out: &mut Vec<Snap<S::Point>>) {
        if self.spacing <= 0. || !query.wants(&SnapKind::GRID) {
            return;
        }
        for (source, point) in query.points.iter().enumerate() {
            let mut position = *point;
            let mut far = 0f64;
            for i in 0..S::Point::AXES {
                let origin = self.origin.axis(i);
                let snapped =
                    origin + ((point.axis(i) - origin) / self.spacing).round() * self.spacing;
                far = far.max((snapped - point.axis(i)).abs());
                position.set_axis(i, snapped);
            }
            out.push(Snap {
                position,
                kind: SnapKind::GRID,
                axes: Axes::ALL,
                priority: self.priority,
                distance: far / query.units_per_pixel.max(f64::MIN_POSITIVE),
                source,
                guide: None,
            });
        }
    }
}

/// A view's snapping: providers in order, a resolver and a suspend switch.
pub struct Snapping<S: ViewSpace> {
    pub providers: Vec<Box<dyn SnapProvider<S>>>,
    pub resolver: Box<dyn SnapResolver<S::Point>>,
    pub suspended: bool,
}

impl<S: ViewSpace> Default for Snapping<S>
where
    S::Point: SnapPoint,
{
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            resolver: Box::new(NearestSnap),
            suspended: false,
        }
    }
}

impl<S: ViewSpace> Snapping<S>
where
    S::Point: SnapPoint,
{
    /// Lets every provider gather what the coming gesture snaps to.
    pub fn prepare(&mut self, cx: &S::Cx) {
        self.providers.iter_mut().for_each(|p| p.prepare(cx));
    }
    /// The move for `query`; nothing moves while suspended. Panics on a query
    /// with no points.
    pub fn snap(&self, query: &SnapQuery<S::Point>) -> Snapped<S::Point> {
        let mut snaps = Vec::new();
        if !self.suspended {
            self.providers
                .iter()
                .for_each(|p| p.snaps(query, &mut snaps));
        }
        self.resolver.resolve(query, &snaps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Plane;
    impl ViewSpace for Plane {
        type Pose = ();
        type Point = DVec2;
        type Pick = ();
        type Cx = ();
    }

    /// A vertical guide at x = 10 holding only x.
    struct Guide;
    impl SnapProvider<Plane> for Guide {
        fn snaps(&self, query: &SnapQuery<DVec2>, out: &mut Vec<Snap<DVec2>>) {
            if !query.wants(&SnapKind::GUIDE) {
                return;
            }
            for (source, p) in query.points.iter().enumerate() {
                out.push(Snap {
                    position: DVec2::new(10., p.y),
                    kind: SnapKind::GUIDE,
                    axes: Axes::only(0),
                    priority: 5,
                    distance: (p.x - 10.).abs() / query.units_per_pixel,
                    source,
                    guide: Some([DVec2::new(10., -100.), DVec2::new(10., 100.)]),
                });
            }
        }
    }

    #[test]
    fn each_axis_takes_its_best_snap() {
        let mut snapping = Snapping::<Plane>::default();
        snapping.providers.push(Box::new(Guide));
        snapping.providers.push(Box::new(GridSnap {
            spacing: 4.,
            origin: DVec2::ZERO,
            priority: 0,
        }));
        let query = |points: Vec<DVec2>, kinds: Vec<SnapKind>| SnapQuery {
            points,
            radius: 8.,
            units_per_pixel: 0.5,
            kinds,
        };
        for (points, kinds, suspended, expected) in [
            (
                vec![DVec2::new(9.5, 3.3)],
                vec![],
                false,
                DVec2::new(10., 4.),
            ),
            (
                vec![DVec2::new(9.5, 3.3)],
                vec![SnapKind::GRID],
                false,
                DVec2::new(8., 4.),
            ),
            (
                vec![DVec2::new(30., 3.3)],
                vec![SnapKind::GUIDE],
                false,
                DVec2::new(30., 3.3),
            ),
            (
                vec![DVec2::new(9.5, 3.3)],
                vec![],
                true,
                DVec2::new(9.5, 3.3),
            ),
            (
                vec![DVec2::new(0.5, 0.), DVec2::new(9., 1.)],
                vec![SnapKind::GUIDE],
                false,
                DVec2::new(1.5, 0.),
            ),
        ] {
            snapping.suspended = suspended;
            let q = query(points.clone(), kinds);
            let snapped = snapping.snap(&q);
            assert!(
                (snapped.apply(points[0]) - expected).length() < 1e-9,
                "{points:?} {:?}",
                q.kinds
            );
        }
    }
}
