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
