use glam::{DAffine2, DVec2};

/// An axis-aligned rectangle in world units; `EMPTY` holds nothing and grows
/// by [`Self::include`] and [`Self::union`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldRect {
    pub min: DVec2,
    pub max: DVec2,
}

impl Default for WorldRect {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl WorldRect {
    pub const EMPTY: Self = Self {
        min: DVec2::splat(f64::INFINITY),
        max: DVec2::splat(f64::NEG_INFINITY),
    };

    /// The rectangle spanning two corners in any order.
    pub fn new(a: DVec2, b: DVec2) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }
    pub fn from_center(center: DVec2, size: DVec2) -> Self {
        Self::new(center - size.abs() / 2., center + size.abs() / 2.)
    }
    pub fn from_points(points: impl IntoIterator<Item = DVec2>) -> Self {
        points.into_iter().fold(Self::EMPTY, Self::include)
    }
    pub fn is_empty(&self) -> bool {
        !(self.min.x <= self.max.x && self.min.y <= self.max.y)
    }
    pub fn size(&self) -> DVec2 {
        if self.is_empty() {
            DVec2::ZERO
        } else {
            self.max - self.min
        }
    }
    pub fn center(&self) -> DVec2 {
        (self.min + self.max) / 2.
    }
    pub fn include(self, point: DVec2) -> Self {
        Self {
            min: self.min.min(point),
            max: self.max.max(point),
        }
    }
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
    pub fn intersect(self, other: Self) -> Self {
        Self {
            min: self.min.max(other.min),
            max: self.max.min(other.max),
        }
    }
    pub fn intersects(&self, other: &Self) -> bool {
        !self.intersect(*other).is_empty()
    }
    pub fn contains(&self, point: DVec2) -> bool {
        point.cmpge(self.min).all() && point.cmple(self.max).all()
    }
    pub fn contains_rect(&self, other: &Self) -> bool {
        !other.is_empty() && self.contains(other.min) && self.contains(other.max)
    }
    /// Grown by `by` on every side; a negative amount shrinks it.
    pub fn inflate(self, by: f64) -> Self {
        if self.is_empty() {
            return self;
        }
        Self {
            min: self.min - by,
            max: self.max + by,
        }
    }
    pub fn corners(&self) -> [DVec2; 4] {
        [
            self.min,
            DVec2::new(self.max.x, self.min.y),
            self.max,
            DVec2::new(self.min.x, self.max.y),
        ]
    }
    /// The bounds of this rectangle after `transform`.
    pub fn transform(&self, transform: &DAffine2) -> Self {
        if self.is_empty() {
            return *self;
        }
        Self::from_points(self.corners().map(|c| transform.transform_point2(c)))
    }
    /// The distance from `point` to the rectangle; zero inside.
    pub fn distance(&self, point: DVec2) -> f64 {
        let outside = (self.min - point).max(point - self.max).max(DVec2::ZERO);
        outside.length()
    }
}

/// How much a transform scales lengths, on average over directions.
pub(crate) fn linear_scale(transform: &DAffine2) -> f64 {
    transform.matrix2.determinant().abs().sqrt()
}

/// The distance from `p` to the segment `a`..`b`.
pub(crate) fn segment_distance(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let t = if ab.length_squared() > 0. {
        ((p - a).dot(ab) / ab.length_squared()).clamp(0., 1.)
    } else {
        0.
    };
    p.distance(a + ab * t)
}

/// The centre and radius of the circle through three points; `None` when
/// they lie on a line.
pub(crate) fn circle_through(a: DVec2, b: DVec2, c: DVec2) -> Option<(DVec2, f64)> {
    let (ab, ac) = (b - a, c - a);
    let across = 2. * ab.perp_dot(ac);
    if across.abs() <= 1e-12 * ab.length() * ac.length() {
        return None;
    }
    let (p, q) = (ab.length_squared(), ac.length_squared());
    let offset = DVec2::new(ac.y * p - ab.y * q, ab.x * q - ac.x * p) / across;
    Some((a + offset, offset.length()))
}

/// The signed area of a closed loop: positive when it turns from +x to +y.
pub(crate) fn signed_area(points: &[DVec2]) -> f64 {
    let n = points.len();
    (0..n)
        .map(|i| points[i].perp_dot(points[(i + 1) % n]))
        .sum::<f64>()
        / 2.
}

/// Whether `p` is inside the closed polygon, by the even-odd rule.
pub(crate) fn polygon_contains(points: &[DVec2], p: DVec2) -> bool {
    let mut inside = false;
    let n = points.len();
    for i in 0..n {
        let (a, b) = (points[i], points[(i + n - 1) % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}

/// Whether the segment `a`..`b` passes through the rectangle.
pub(crate) fn crosses_rect(a: DVec2, b: DVec2, rect: &WorldRect) -> bool {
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

/// Whether a rectangle meets a closed polygon: holds a point of its inside or its outline.
pub(crate) fn rect_meets_polygon(rect: &WorldRect, points: &[DVec2]) -> bool {
    let n = points.len();
    (0..n).any(|i| crosses_rect(points[i], points[(i + 1) % n], rect))
        || (n > 2 && polygon_contains(points, rect.min))
}

/// The point of a closed polygon farthest from its edges (its pole of
/// inaccessibility), where an area's caption reads as belonging to it even
/// in a thin or concave shape; the centre of its bounds when it has no area,
/// the origin when it has no finite points.
pub fn label_point(polygon: &[DVec2]) -> DVec2 {
    let bounds = WorldRect::from_points(polygon.iter().copied().filter(|p| p.is_finite()));
    if bounds.is_empty() {
        return DVec2::ZERO;
    }
    let size = bounds.size();
    let precision = size.max_element() / 200.;
    if polygon.len() < 3 || size.min_element() <= 0. || !(precision.is_finite() && precision > 0.) {
        return bounds.center();
    }
    pole(polygon, bounds, precision).0
}

/// The pole of `polygon` within `precision` and its distance to the nearest
/// edge, by the cell search of Mapbox's polylabel.
fn pole(polygon: &[DVec2], bounds: WorldRect, precision: f64) -> (DVec2, f64) {
    use std::collections::BinaryHeap;

    struct Cell {
        center: DVec2,
        half: f64,
        distance: f64,
    }
    impl Cell {
        fn new(center: DVec2, half: f64, polygon: &[DVec2]) -> Self {
            let distance = signed_distance(polygon, center);
            Self {
                center,
                half,
                distance,
            }
        }
        /// The farthest from the edges any point of the cell can be.
        fn reach(&self) -> f64 {
            self.distance + self.half * std::f64::consts::SQRT_2
        }
    }
    impl PartialEq for Cell {
        fn eq(&self, other: &Self) -> bool {
            self.reach() == other.reach()
        }
    }
    impl Eq for Cell {}
    impl PartialOrd for Cell {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Cell {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            self.reach().total_cmp(&other.reach())
        }
    }

    // Bounded so a long sliver starts from at most a few hundred cells.
    let side = bounds
        .size()
        .min_element()
        .max(bounds.size().max_element() / 256.);
    let mut cells = BinaryHeap::new();
    let mut y = bounds.min.y;
    while y < bounds.max.y {
        let mut x = bounds.min.x;
        while x < bounds.max.x {
            cells.push(Cell::new(DVec2::new(x, y) + side / 2., side / 2., polygon));
            x += side;
        }
        y += side;
    }
    let mut best = Cell::new(centroid(polygon).unwrap_or(bounds.center()), 0., polygon);
    let middle = Cell::new(bounds.center(), 0., polygon);
    if middle.distance > best.distance {
        best = middle;
    }
    while let Some(cell) = cells.pop() {
        if cell.distance > best.distance {
            best = Cell::new(cell.center, 0., polygon);
        }
        // Written so a NaN distance ends the search too.
        if (cell.reach() - best.distance).partial_cmp(&precision)
            != Some(std::cmp::Ordering::Greater)
        {
            break;
        }
        let half = cell.half / 2.;
        for offset in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
            let center = cell.center + DVec2::from(offset) * half;
            cells.push(Cell::new(center, half, polygon));
        }
    }
    (best.center, best.distance)
}

/// The distance from `p` to the nearest edge of `polygon`: positive inside.
fn signed_distance(polygon: &[DVec2], p: DVec2) -> f64 {
    let n = polygon.len();
    let nearest = (0..n)
        .map(|i| segment_distance(p, polygon[i], polygon[(i + 1) % n]))
        .fold(f64::INFINITY, f64::min);
    if polygon_contains(polygon, p) {
        nearest
    } else {
        -nearest
    }
}

/// The centre of mass of a closed polygon; `None` when it has no area.
fn centroid(polygon: &[DVec2]) -> Option<DVec2> {
    let n = polygon.len();
    let (mut sum, mut twice_area) = (DVec2::ZERO, 0.);
    for i in 0..n {
        let (a, b) = (polygon[i], polygon[(i + 1) % n]);
        let cross = a.perp_dot(b);
        sum += (a + b) * cross;
        twice_area += cross;
    }
    Some(sum / (3. * twice_area)).filter(|c| twice_area != 0. && c.is_finite())
}
