//! Glyphs: a marker at each of many points, turned along its vector and
//! sized by its length, such as the arrows of a vector field. They are
//! stored as point chunks, shuffled so that a prefix thins them evenly, and
//! drawn as instances of one small mesh per shape.
use crate::camera::Projector;
use crate::cloud::PointCloud;
use crate::lines::LineUnit;
use crate::scene::{Aabb, ColorBy, Ramp, Rgb};
use glam::{DAffine3, DVec3, Vec3, Vec4};
use std::sync::{Arc, OnceLock};

/// A shape's head is this many widths long.
pub(crate) const HEAD: f32 = 1.2;
const SHAFT: f32 = 0.16;
const LINE_SHAFT: f32 = 0.08;
const AROUND: usize = 12;

/// The marker drawn at each glyph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum GlyphShape {
    /// A shaft and a cone, lit.
    #[default]
    Arrow,
    /// A cone from its base at the point to its tip, lit.
    Cone,
    /// A flat arrow turned to face the eye, unlit, like a line with a head.
    LineArrow,
    /// A ball at the point, its size not its length set by the vector.
    Sphere,
}

/// How glyphs look: shape, colour, width, and length from each vector's
/// magnitude, all in `unit`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct GlyphStyle {
    pub shape: GlyphShape,
    pub color: ColorBy,
    /// The width of a head, or a sphere's diameter.
    pub size: f32,
    pub unit: LineUnit,
    /// Length is the magnitude times `scale`, clamped to `min..=max`.
    pub scale: f32,
    pub min: f32,
    pub max: f32,
    /// Glyphs are thinned to about one per square of this many logical
    /// pixels; zero draws them all.
    pub spacing: f32,
}

impl Default for GlyphStyle {
    fn default() -> Self {
        Self {
            shape: GlyphShape::Arrow,
            color: ColorBy::Magnitude {
                ramp: Ramp::Viridis,
                range: None,
            },
            size: 6.,
            unit: LineUnit::Pixels,
            scale: 20.,
            min: 0.,
            max: 60.,
            spacing: 0.,
        }
    }
}

impl GlyphStyle {
    pub fn new(shape: GlyphShape, color: ColorBy) -> Self {
        Self {
            shape,
            color,
            ..Self::default()
        }
    }
    pub fn size(mut self, size: f32, unit: LineUnit) -> Self {
        self.size = size;
        self.unit = unit;
        self
    }
    /// Length from magnitude: `magnitude * scale`, clamped to `min..=max`.
    pub fn length(mut self, scale: f32, min: f32, max: f32) -> Self {
        self.scale = scale;
        self.min = min;
        self.max = max.max(min);
        self
    }
    pub fn spacing(mut self, pixels: f32) -> Self {
        self.spacing = pixels.max(0.);
        self
    }
}

/// Points with a vector each, and optional colours and named values, kept
/// in shuffled chunks as a [`PointCloud`] keeps them.
#[derive(Clone, Debug)]
pub struct GlyphSet {
    points: PointCloud,
    magnitudes: [f32; 2],
}

impl GlyphSet {
    /// Glyphs at these offsets from the world origin.
    ///
    /// # Panics
    /// When there is not one vector per position.
    pub fn new(positions: impl Into<Arc<[Vec3]>>, vectors: impl Into<Arc<[Vec3]>>) -> Self {
        let vectors: Arc<[Vec3]> = vectors.into();
        let points = PointCloud::new(positions).with_vectors(&vectors);
        let magnitudes = vectors
            .iter()
            .map(|v| v.length())
            .filter(|m| m.is_finite())
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], m| {
                [low.min(m), high.max(m)]
            });
        Self { points, magnitudes }
    }
    /// Glyphs in world coordinates, stored as offsets from their centre.
    pub fn from_world(points: &[DVec3], vectors: impl Into<Arc<[Vec3]>>) -> Self {
        let (origin, offsets) = crate::scene::offsets(points);
        Self::new(offsets, vectors).with_origin(origin)
    }
    pub fn with_origin(mut self, origin: DVec3) -> Self {
        self.points = self.points.with_origin(origin);
        self
    }
    /// # Panics
    /// When there is not one colour per glyph.
    pub fn with_colors(mut self, colors: impl Into<Arc<[Rgb]>>) -> Self {
        self.points = self.points.with_colors(colors);
        self
    }
    /// # Panics
    /// When there is not one value per glyph.
    pub fn with_scalar(mut self, name: &str, values: impl Into<Arc<[f32]>>) -> Self {
        self.points = self.points.with_scalar(name, values);
        self
    }
    /// Positions, colours and values, in chunks; each chunk's vectors are
    /// in [`PointChunk::vectors`](crate::PointChunk::vectors).
    pub fn points(&self) -> &PointCloud {
        &self.points
    }
    /// The range of the vectors' finite lengths.
    pub fn magnitude_range(&self) -> [f32; 2] {
        self.magnitudes
    }
    /// Glyph `index`'s vector.
    pub fn vector(&self, index: usize) -> Option<Vec3> {
        let (chunk, slot) = self.points.locate(index)?;
        Some(self.points.chunks()[chunk].vectors()?[slot])
    }
    pub fn position(&self, index: usize) -> Option<DVec3> {
        self.points.position(index)
    }
    /// Where the glyphs stand; heads reach past it by their length.
    pub fn bounds(&self) -> Aabb {
        self.points.bounds()
    }
    pub fn len(&self) -> usize {
        self.points.len()
    }
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
}

/// A glyph style resolved for drawing: sizes in frame pixels, or in world
/// units where flagged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphDraw {
    pub shape: GlyphShape,
    pub world: bool,
    pub size: f32,
    pub scale: f32,
    pub min: f32,
    pub max: f32,
    /// Frame pixels a glyph is given when thinned to a spacing; zero for
    /// all of them.
    pub spacing: f32,
}

impl Default for GlyphDraw {
    fn default() -> Self {
        Self {
            shape: GlyphShape::Arrow,
            world: false,
            size: 0.,
            scale: 0.,
            min: 0.,
            max: 0.,
            spacing: 0.,
        }
    }
}

/// One corner of a shape's mesh: across and up in widths, along as a share
/// of the length plus widths, and a normal whose `w` says how it bends with
/// the glyph's proportions.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TemplateCorner {
    pub(crate) at: Vec4,
    pub(crate) normal: Vec4,
}

/// Parts of a shape, as a corner's normal `w`: plain, a head's cone, a
/// whole-length cone, and a sphere's, which alone may reach below the point.
const PLAIN: f32 = 0.;
const HEAD_CONE: f32 = 1.;
const WHOLE_CONE: f32 = 2.;
const BALL: f32 = 3.;

fn corner(x: f32, y: f32, share: f32, widths: f32, normal: Vec3, part: f32) -> TemplateCorner {
    TemplateCorner {
        at: Vec4::new(x, y, share, widths),
        normal: normal.extend(part),
    }
}

fn ring(at: usize) -> (f32, f32) {
    let turn = at as f32 / AROUND as f32 * std::f32::consts::TAU;
    (turn.cos(), turn.sin())
}

/// A disc of `radius` facing `facing` along the axis, at `share` and
/// `widths`.
fn disc(out: &mut Vec<TemplateCorner>, radius: f32, share: f32, widths: f32, facing: f32) {
    let normal = Vec3::Z * facing;
    for at in 0..AROUND {
        let ((ax, ay), (bx, by)) = (ring(at), ring(at + 1));
        out.extend([
            corner(0., 0., share, widths, normal, PLAIN),
            corner(ax * radius, ay * radius, share, widths, normal, PLAIN),
            corner(bx * radius, by * radius, share, widths, normal, PLAIN),
        ]);
    }
}

/// A cone from a ring of `radius` at `base` to the tip at the full length.
fn cone(out: &mut Vec<TemplateCorner>, radius: f32, base: (f32, f32), part: f32) {
    for at in 0..AROUND {
        let ((ax, ay), (bx, by)) = (ring(at), ring(at + 1));
        let tip_turn = (at as f32 + 0.5) / AROUND as f32 * std::f32::consts::TAU;
        out.extend([
            corner(
                ax * radius,
                ay * radius,
                base.0,
                base.1,
                Vec3::new(ax, ay, 1.),
                part,
            ),
            corner(
                bx * radius,
                by * radius,
                base.0,
                base.1,
                Vec3::new(bx, by, 1.),
                part,
            ),
            corner(
                0.,
                0.,
                1.,
                0.,
                Vec3::new(tip_turn.cos(), tip_turn.sin(), 1.),
                part,
            ),
        ]);
    }
}

fn arrow() -> Vec<TemplateCorner> {
    let mut out = Vec::new();
    disc(&mut out, SHAFT, 0., 0., -1.);
    for at in 0..AROUND {
        let ((ax, ay), (bx, by)) = (ring(at), ring(at + 1));
        let (na, nb) = (Vec3::new(ax, ay, 0.), Vec3::new(bx, by, 0.));
        let low = |x: f32, y: f32, n| corner(x * SHAFT, y * SHAFT, 0., 0., n, PLAIN);
        let high = |x: f32, y: f32, n| corner(x * SHAFT, y * SHAFT, 1., -HEAD, n, PLAIN);
        out.extend([low(ax, ay, na), low(bx, by, nb), high(bx, by, nb)]);
        out.extend([low(ax, ay, na), high(bx, by, nb), high(ax, ay, na)]);
    }
    disc(&mut out, 0.5, 1., -HEAD, -1.);
    cone(&mut out, 0.5, (1., -HEAD), HEAD_CONE);
    out
}

fn cone_shape() -> Vec<TemplateCorner> {
    let mut out = Vec::new();
    disc(&mut out, 0.5, 0., 0., -1.);
    cone(&mut out, 0.5, (0., 0.), WHOLE_CONE);
    out
}

fn line_arrow() -> Vec<TemplateCorner> {
    let up = Vec3::Y;
    let at = |x: f32, share: f32, widths: f32| corner(x, 0., share, widths, up, PLAIN);
    vec![
        at(-LINE_SHAFT, 0., 0.),
        at(LINE_SHAFT, 0., 0.),
        at(LINE_SHAFT, 1., -HEAD),
        at(-LINE_SHAFT, 0., 0.),
        at(LINE_SHAFT, 1., -HEAD),
        at(-LINE_SHAFT, 1., -HEAD),
        at(-0.5, 1., -HEAD),
        at(0.5, 1., -HEAD),
        at(0., 1., 0.),
    ]
}

/// An icosahedron split once: 80 faces on a ball of diameter one.
fn sphere() -> Vec<TemplateCorner> {
    let t = (1. + 5_f32.sqrt()) / 2.;
    let points = [
        (-1., t, 0.),
        (1., t, 0.),
        (-1., -t, 0.),
        (1., -t, 0.),
        (0., -1., t),
        (0., 1., t),
        (0., -1., -t),
        (0., 1., -t),
        (t, 0., -1.),
        (t, 0., 1.),
        (-t, 0., -1.),
        (-t, 0., 1.),
    ]
    .map(|(x, y, z)| Vec3::new(x, y, z).normalize());
    let faces: [[usize; 3]; 20] = [
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    let mut out = Vec::new();
    for [a, b, c] in faces {
        let [a, b, c] = [points[a], points[b], points[c]];
        let [ab, bc, ca] = [a + b, b + c, c + a].map(Vec3::normalize);
        for [p, q, r] in [[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]] {
            for v in [p, q, r] {
                out.push(corner(v.x * 0.5, v.y * 0.5, 0., v.z * 0.5, v, BALL));
            }
        }
    }
    out
}

/// A shape's triangles, three corners each, made once.
pub(crate) fn template(shape: GlyphShape) -> &'static Arc<[TemplateCorner]> {
    static SHAPES: [OnceLock<Arc<[TemplateCorner]>>; 4] = [const { OnceLock::new() }; 4];
    let (slot, make): (usize, fn() -> Vec<TemplateCorner>) = match shape {
        GlyphShape::Arrow => (0, arrow),
        GlyphShape::Cone => (1, cone_shape),
        GlyphShape::LineArrow => (2, line_arrow),
        GlyphShape::Sphere => (3, sphere),
    };
    SHAPES[slot].get_or_init(|| make().into())
}

/// A shape's corners as the GPU reads them, eight floats each.
pub(crate) fn template_floats(shape: GlyphShape) -> &'static Arc<[[f32; 8]]> {
    static SHAPES: [OnceLock<Arc<[[f32; 8]]>>; 4] = [const { OnceLock::new() }; 4];
    let slot = match shape {
        GlyphShape::Arrow => 0,
        GlyphShape::Cone => 1,
        GlyphShape::LineArrow => 2,
        GlyphShape::Sphere => 3,
    };
    SHAPES[slot].get_or_init(|| {
        let corners = template(shape).iter();
        corners
            .map(|c| {
                let [a, b] = [c.at.to_array(), c.normal.to_array()];
                [a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]]
            })
            .collect()
    })
}

/// Two axes across `axis`, the same on every backend: Duff and others'
/// branchless basis.
#[inline(always)]
pub(crate) fn across(axis: Vec3) -> (Vec3, Vec3) {
    let sign = 1_f32.copysign(axis.z);
    let a = -1. / (sign + axis.z);
    let b = axis.x * axis.y * a;
    (
        Vec3::new(1. + sign * axis.x * axis.x * a, sign * b, -sign * axis.x),
        Vec3::new(b, sign + axis.y * axis.y * a, -axis.y),
    )
}

/// Where the eye is in an item's own offsets, `w` one; or, in an
/// orthographic view, the way towards it, `w` zero.
pub(crate) fn local_eye(placement: DAffine3, forward: DVec3, perspective: bool) -> Vec4 {
    let Some(inverse) =
        (placement.matrix3.determinant().abs() > f64::MIN_POSITIVE).then(|| placement.inverse())
    else {
        return Vec4::new(0., 0., -1., 0.);
    };
    if perspective {
        inverse.transform_point3(DVec3::ZERO).as_vec3().extend(1.)
    } else {
        inverse.transform_vector3(-forward).as_vec3().extend(0.)
    }
}

/// One glyph placed: its point, its axes and its length and width in its
/// item's offsets.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Instance {
    pub(crate) base: Vec3,
    pub(crate) axis: Vec3,
    pub(crate) side: Vec3,
    pub(crate) up: Vec3,
    pub(crate) length: f32,
    pub(crate) width: f32,
}

impl Instance {
    /// The glyph at `base` along `vector`, or `None` when it has no
    /// direction or length, or stands behind the eye at a pixel size.
    #[inline(always)]
    pub(crate) fn new(
        draw: &GlyphDraw,
        projector: &Projector,
        eye: Vec4,
        base: Vec3,
        vector: Vec3,
    ) -> Option<Self> {
        let magnitude = vector.length();
        if !magnitude.is_finite() || !base.is_finite() {
            return None;
        }
        let mut length = (magnitude * draw.scale).clamp(draw.min, draw.max);
        let mut width = draw.size;
        if !draw.world {
            let depth = projector.depth(base);
            if depth.is_nan() || depth < projector.near {
                return None;
            }
            let per_unit = crate::software::per_unit(projector, depth);
            length /= per_unit;
            width /= per_unit;
        }
        if draw.shape == GlyphShape::Sphere {
            return (width > 0.).then_some(Self {
                base,
                axis: Vec3::Z,
                side: Vec3::X,
                up: Vec3::Y,
                length,
                width,
            });
        }
        if magnitude.is_nan() || magnitude <= 0. || length.is_nan() || length <= 0. {
            return None;
        }
        let axis = vector / magnitude;
        let (mut side, mut up) = across(axis);
        if draw.shape == GlyphShape::LineArrow {
            let towards = if eye.w > 0. {
                eye.truncate() - base
            } else {
                eye.truncate()
            };
            let facing = axis.cross(towards);
            if facing.length_squared() > 0. {
                side = facing.normalize();
                up = axis.cross(side);
            }
        }
        Some(Self {
            base,
            axis,
            side,
            up,
            length,
            width,
        })
    }

    /// A template corner placed, and its normal.
    #[inline(always)]
    pub(crate) fn place(&self, corner: &TemplateCorner) -> (Vec3, Vec3) {
        let (at, n) = (corner.at, corner.normal);
        let mut along = at.z * self.length + at.w * self.width;
        if n.w != BALL {
            along = along.max(0.);
        }
        let local = self.base
            + self.side * (at.x * self.width)
            + self.up * (at.y * self.width)
            + self.axis * along;
        let tall = if n.w == HEAD_CONE {
            self.length.min(HEAD * self.width)
        } else if n.w == WHOLE_CONE {
            self.length
        } else {
            1.
        };
        let radius = if n.w == HEAD_CONE || n.w == WHOLE_CONE {
            self.width * 0.5
        } else {
            1.
        };
        let normal = self.side * (n.x * tall) + self.up * (n.y * tall) + self.axis * (n.z * radius);
        (local, normal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_closed_where_lit_and_bases_are_square() {
        for (shape, triangles) in [
            (GlyphShape::Arrow, AROUND * 5),
            (GlyphShape::Cone, AROUND * 2),
            (GlyphShape::LineArrow, 3),
            (GlyphShape::Sphere, 80),
        ] {
            assert_eq!(template(shape).len(), triangles * 3, "{shape:?}");
            assert_eq!(template_floats(shape).len(), triangles * 3, "{shape:?}");
        }
        for axis in [Vec3::X, Vec3::NEG_Z, Vec3::new(0.3, -0.5, 0.8).normalize()] {
            let (side, up) = across(axis);
            for (a, b) in [(axis, side), (axis, up), (side, up)] {
                assert!(a.dot(b).abs() < 1e-6, "{axis}");
            }
            assert!((side.length() - 1.).abs() < 1e-6 && (up.length() - 1.).abs() < 1e-6);
        }
    }

    #[test]
    fn glyphs_take_their_length_from_magnitude_and_their_place_from_the_set() {
        let set = GlyphSet::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            vec![Vec3::Z * 2., Vec3::ZERO, Vec3::X * 10.],
        )
        .with_origin(DVec3::new(1e6, 0., 0.));
        assert_eq!(set.magnitude_range(), [0., 10.]);
        assert_eq!(set.vector(2), Some(Vec3::X * 10.));
        assert_eq!(set.position(1), Some(DVec3::new(1e6 + 1., 0., 0.)));
        let projector = Projector {
            right: Vec3::X,
            up: Vec3::Y,
            forward: Vec3::Z,
            shift: Vec3::new(0., 0., 10.),
            center: glam::Vec2::ZERO,
            size: glam::Vec2::splat(100.),
            scale: 100.,
            perspective: true,
            near: 0.1,
        };
        let eye = Vec4::new(0., 0., -10., 1.);
        let world = GlyphDraw {
            world: true,
            size: 0.5,
            scale: 1.,
            min: 0.25,
            max: 4.,
            ..GlyphDraw::default()
        };
        let pixels = GlyphDraw {
            world: false,
            size: 10.,
            ..world
        };
        // Draw, vector: length, width, or nothing.
        for (draw, vector, expected) in [
            (world, Vec3::Z * 2., Some((2., 0.5))),
            (world, Vec3::Z * 0.1, Some((0.25, 0.5))),
            (world, Vec3::Z * 9., Some((4., 0.5))),
            (world, Vec3::ZERO, None),
            (world, Vec3::NAN, None),
            (pixels, Vec3::Z * 2., Some((0.2, 1.))),
            (
                GlyphDraw {
                    shape: GlyphShape::Sphere,
                    ..world
                },
                Vec3::ZERO,
                Some((0.25, 0.5)),
            ),
        ] {
            let found = Instance::new(&draw, &projector, eye, Vec3::ZERO, vector)
                .map(|glyph| (glyph.length, glyph.width));
            assert_eq!(found, expected, "{draw:?} {vector}");
        }
        let glyph = Instance::new(&world, &projector, eye, Vec3::ZERO, Vec3::X * 2.).unwrap();
        let tips = template(GlyphShape::Arrow).iter().map(|c| glyph.place(c).0);
        let reach = tips.fold(0_f32, |far, at| far.max(at.x));
        assert!((reach - 2.).abs() < 1e-6, "the tip ends at the length");
    }
}
