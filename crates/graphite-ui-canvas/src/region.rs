//! Selection regions: a box or lasso in world units, and how one covers the
//! drawn shape of an item, stroke included.
use crate::geom::{WorldRect, linear_scale, polygon_contains};
use crate::paint::{Length, Stroke};
use glam::{DAffine2, DVec2};
use graphite_ui_view::Containment;

/// How much of an item's drawn shape a selection region covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cover {
    Outside,
    /// Touched but not held: some of it is inside, or its stroke meets the outline.
    Crossing,
    Inside,
}

impl Cover {
    /// Whether a region selects it: `Touching` takes anything touched,
    /// otherwise only what lies wholly inside.
    pub fn selects(self, containment: Containment) -> bool {
        match containment {
            Containment::Touching => self != Self::Outside,
            _ => self == Self::Inside,
        }
    }
}

/// Logical pixels beyond its bounds that an item's stroke may reach and still
/// be met by a region: the margin layers look in.
pub(crate) const REACH: f64 = 16.;

/// A closed box or lasso outline in world units, its edges banded by height
/// so that an item meets only the few edges near it.
pub struct SelectRegion {
    points: Vec<DVec2>,
    bounds: WorldRect,
    /// Set when the outline is an upright rectangle, answered directly.
    upright: bool,
    units_per_pixel: f64,
    low: f64,
    band: f64,
    /// Edge `i` runs from point `i` to the next, closing back to the first.
    bands: Vec<Vec<u32>>,
}

impl SelectRegion {
    /// A closed outline through `points`, back to the first; `units_per_pixel`
    /// sizes strokes drawn in pixels.
    pub fn new(points: Vec<DVec2>, units_per_pixel: f64) -> Self {
        let bounds = WorldRect::from_points(points.iter().copied());
        let count = (points.len() / 4).clamp(1, 64);
        let height = bounds.size().y;
        let band = if height > 0. {
            height / count as f64
        } else {
            1.
        };
        let upright = points.len() == 4
            && bounds.size().min_element() > 0.
            && (0..4).all(|i| {
                let (a, b) = (points[i], points[(i + 1) % 4]);
                a.x == b.x || a.y == b.y
            });
        let mut region = Self {
            upright,
            bands: vec![Vec::new(); count],
            low: bounds.min.y,
            band,
            points,
            bounds,
            units_per_pixel,
        };
        for i in 0..region.points.len() {
            let (a, b) = region.edge(i);
            for band in region.band_of(a.y.min(b.y))..=region.band_of(a.y.max(b.y)) {
                region.bands[band].push(i as u32);
            }
        }
        region
    }
    pub fn rect(rect: WorldRect, units_per_pixel: f64) -> Self {
        Self::new(rect.corners().to_vec(), units_per_pixel)
    }
    pub fn points(&self) -> &[DVec2] {
        &self.points
    }
    pub fn bounds(&self) -> WorldRect {
        self.bounds
    }
    pub fn units_per_pixel(&self) -> f64 {
        self.units_per_pixel
    }
    /// How far beyond an item's bounds its stroke is still looked for.
    pub(crate) fn reach(&self) -> f64 {
        REACH * self.units_per_pixel
    }
    /// The region as an item placed by `to_world` sees it.
    pub fn placed(&self, to_world: DAffine2) -> RegionCx<'_> {
        let identity = to_world == DAffine2::IDENTITY;
        RegionCx {
            region: self,
            identity,
            scale: if identity {
                1.
            } else {
                linear_scale(&to_world)
            },
            to_world,
        }
    }
    /// Whether a world point is inside, by the even-odd rule.
    pub fn contains(&self, p: DVec2) -> bool {
        if !self.bounds.contains(p) {
            return false;
        }
        if self.upright {
            return true;
        }
        let mut inside = false;
        for &i in &self.bands[self.band_of(p.y)] {
            let (a, b) = self.edge(i as usize);
            if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                inside = !inside;
            }
        }
        inside
    }
    /// Whether the world segment `a`..`b` comes within `reach` of the outline.
    fn meets(&self, a: DVec2, b: DVec2, reach: f64) -> bool {
        let span = WorldRect::new(a, b).inflate(reach);
        if !span.intersects(&self.bounds) {
            return false;
        }
        if self.upright {
            let r = self.bounds;
            let held = r.inflate(-reach);
            let deep = |p: DVec2| p.cmpgt(held.min).all() && p.cmplt(held.max).all();
            if deep(a) && deep(b) {
                return false;
            }
            return crosses_rect(a, b, &r)
                || r.distance(a).min(r.distance(b)) <= reach
                || r.corners()
                    .iter()
                    .any(|c| crate::geom::segment_distance(*c, a, b) <= reach);
        }
        let bands = self.band_of(span.min.y)..=self.band_of(span.max.y);
        self.bands[bands].iter().flatten().any(|&i| {
            let (c, d) = self.edge(i as usize);
            WorldRect::new(c, d).intersects(&span) && segments_distance(a, b, c, d) <= reach
        })
    }
    fn edge(&self, i: usize) -> (DVec2, DVec2) {
        (self.points[i], self.points[(i + 1) % self.points.len()])
    }
    fn band_of(&self, y: f64) -> usize {
        let at = ((y - self.low) / self.band).floor();
        (at.max(0.) as usize).min(self.bands.len() - 1)
    }
}

/// A selection region as one item sees it: its placement into world units.
pub struct RegionCx<'a> {
    region: &'a SelectRegion,
    to_world: DAffine2,
    identity: bool,
    scale: f64,
}

impl RegionCx<'_> {
    pub fn region(&self) -> &SelectRegion {
        self.region
    }
    pub fn to_world(&self) -> DAffine2 {
        self.to_world
    }
    /// One logical pixel in item units.
    pub fn pixel(&self) -> f64 {
        self.region.units_per_pixel / self.scale.max(1e-300)
    }
    /// Half the width of a stroke in item units; zero without one.
    pub fn half_width(&self, stroke: Option<&Stroke>) -> f64 {
        match stroke.map(|s| s.width) {
            Some(Length::World(width)) => width / 2.,
            Some(Length::Pixels(width)) => width / 2. * self.pixel(),
            None => 0.,
        }
    }
    /// How the region covers outlines in item units: points, open or closed
    /// polylines, the closed ones with their interior when `filled`, each
    /// stroked `half_width` to either side.
    pub fn cover(&self, contours: &[(&[DVec2], bool)], filled: bool, half_width: f64) -> Cover {
        let reach = half_width * self.scale;
        let place = |p: DVec2| {
            if self.identity {
                p
            } else {
                self.to_world.transform_point2(p)
            }
        };
        let (mut count, mut inside) = (0, 0);
        for &(points, closed) in contours {
            let Some(&first) = points.first() else {
                continue;
            };
            let first = place(first);
            let mut last = first;
            for &p in &points[1.min(points.len() - 1)..] {
                let p = place(p);
                if self.region.meets(last, p, reach) {
                    return Cover::Crossing;
                }
                last = p;
            }
            if closed && points.len() > 2 && self.region.meets(last, first, reach) {
                return Cover::Crossing;
            }
            count += 1;
            inside += usize::from(self.region.contains(first));
        }
        match inside {
            0 if filled => {
                // No edge meets the outline, so the region is wholly inside a fill or apart.
                let Some(&probe) = self.region.points.first() else {
                    return Cover::Outside;
                };
                let local = if self.identity {
                    probe
                } else {
                    self.to_world.inverse().transform_point2(probe)
                };
                let held = contours
                    .iter()
                    .any(|(points, closed)| *closed && polygon_contains(points, local));
                if held {
                    Cover::Crossing
                } else {
                    Cover::Outside
                }
            }
            0 => Cover::Outside,
            n if n == count => Cover::Inside,
            _ => Cover::Crossing,
        }
    }
    /// How the region covers a rectangle in item units.
    pub fn cover_rect(&self, rect: &WorldRect, filled: bool, half_width: f64) -> Cover {
        if rect.is_empty() {
            return Cover::Outside;
        }
        self.cover(&[(&rect.corners(), true)], filled, half_width)
    }
}

/// Whether the segment `a`..`b` passes through the rectangle.
fn crosses_rect(a: DVec2, b: DVec2, rect: &WorldRect) -> bool {
    let (mut low, mut high) = (0f64, 1f64);
    let d = b - a;
    for axis in 0..2 {
        if d[axis] == 0. {
            if a[axis] < rect.min[axis] || a[axis] > rect.max[axis] {
                return false;
            }
            continue;
        }
        let t0 = (rect.min[axis] - a[axis]) / d[axis];
        let t1 = (rect.max[axis] - a[axis]) / d[axis];
        low = low.max(t0.min(t1));
        high = high.min(t0.max(t1));
    }
    low <= high
}

/// The distance between the segments `a`..`b` and `c`..`d`; zero where they cross.
fn segments_distance(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> f64 {
    let side = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
    let (d1, d2) = (side(c, d, a), side(c, d, b));
    let (d3, d4) = (side(a, b, c), side(a, b, d));
    if d1 * d2 < 0. && d3 * d4 < 0. {
        return 0.;
    }
    use crate::geom::segment_distance as to;
    to(a, c, d)
        .min(to(b, c, d))
        .min(to(c, a, b))
        .min(to(d, a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_answer_containment_and_edge_distance() {
        let box_ = SelectRegion::rect(WorldRect::new(DVec2::ZERO, DVec2::splat(10.)), 1.);
        // A concave U: the notch between x 4 and 6 above y 2 is outside.
        let u = SelectRegion::new(
            [
                (0., 0.),
                (10., 0.),
                (10., 10.),
                (6., 10.),
                (6., 2.),
                (4., 2.),
                (4., 10.),
                (0., 10.),
            ]
            .map(|(x, y)| DVec2::new(x, y))
            .to_vec(),
            1.,
        );
        // (region, point, inside)
        for (name, region, at, inside) in [
            ("box centre", &box_, (5., 5.), true),
            ("box outside", &box_, (11., 5.), false),
            ("u arm", &u, (2., 8.), true),
            ("u notch", &u, (5., 8.), false),
            ("u base", &u, (5., 1.), true),
        ] {
            assert_eq!(region.contains(DVec2::new(at.0, at.1)), inside, "{name}");
        }
        // (segment, reach, meets)
        for (a, b, reach, meets) in [
            ((2., 2.), (8., 8.), 0., false),
            ((5., 5.), (15., 5.), 0., true),
            ((11., 2.), (11., 8.), 0.5, false),
            ((11., 2.), (11., 8.), 1., true),
            ((5., 5.), (5., 5.), 4., false),
        ] {
            let (a, b) = (DVec2::new(a.0, a.1), DVec2::new(b.0, b.1));
            assert_eq!(box_.meets(a, b, reach), meets, "{a}..{b} within {reach}");
        }
    }
}
