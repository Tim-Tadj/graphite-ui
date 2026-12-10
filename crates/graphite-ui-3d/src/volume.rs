//! Volumes: scalar values on a regular grid, drawn as slices through it,
//! as isosurfaces extracted from it, or ray-marched through a transfer
//! function. Values sit at grid points from the origin; samples between them
//! are trilinear, and a sample that touches no-data is no-data. The grid is
//! split into bricks of [`BRICK`] cells with the range of each, so empty
//! space is skipped, and halved into a pyramid of coarser levels.
use crate::camera::Projector;
use crate::scene::{Aabb, MeshStyle, Ramp, Rgb};
use glam::{DVec3, Mat3, Vec3};
use std::collections::HashMap;
use std::sync::Arc;

/// Cells along each side of a brick.
pub const BRICK: usize = 32;
/// The most steps, sampled or skipped, one ray takes.
pub(crate) const MAX_STEPS: usize = 4096;

/// A volume's values, in the type they came in.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum VolumeData {
    U8(Arc<[u8]>),
    U16(Arc<[u16]>),
    F32(Arc<[f32]>),
}

impl VolumeData {
    fn len(&self) -> usize {
        match self {
            Self::U8(values) => values.len(),
            Self::U16(values) => values.len(),
            Self::F32(values) => values.len(),
        }
    }
    #[inline(always)]
    fn get(&self, index: usize) -> f32 {
        match self {
            Self::U8(values) => f32::from(values[index]),
            Self::U16(values) => f32::from(values[index]),
            Self::F32(values) => values[index],
        }
    }
}

/// One level of the pyramid: its grid, its values when coarser than the
/// first, and each brick's range of finite values.
#[derive(Debug)]
pub(crate) struct Level {
    pub(crate) dims: [usize; 3],
    pub(crate) spacing: Vec3,
    /// `None` on the first level, which reads the volume's own data.
    pub(crate) values: Option<Arc<[f32]>>,
    pub(crate) bricks: [usize; 3],
    /// Low and high per brick; low above high when it holds only no-data.
    pub(crate) ranges: Arc<[[f32; 2]]>,
}

/// Values on a grid of `dims` points `spacing` apart from an origin.
#[derive(Debug)]
pub struct Volume {
    origin: DVec3,
    dims: [usize; 3],
    spacing: Vec3,
    data: VolumeData,
    no_data: Option<f32>,
    range: [f32; 2],
    levels: Arc<[Level]>,
}

impl Volume {
    /// Values row by row along X, then Y, then Z.
    ///
    /// # Panics
    /// When a side has fewer than two points or there is not one value per
    /// point.
    pub fn new(dims: [usize; 3], spacing: Vec3, data: VolumeData) -> Self {
        assert!(dims.iter().all(|&n| n >= 2), "two points or more a side");
        assert_eq!(
            data.len(),
            dims.iter().product::<usize>(),
            "one value per point"
        );
        let mut volume = Self {
            origin: DVec3::ZERO,
            dims,
            spacing,
            data,
            no_data: None,
            range: [0., 0.],
            levels: Arc::new([]),
        };
        volume.prepare();
        volume
    }
    /// The range and the pyramid, made where the volume is, so that drawing
    /// it never waits for them.
    fn prepare(&mut self) {
        self.range = self.finite_range();
        self.levels = Arc::new([]);
        self.levels = self.pyramid();
    }
    pub fn with_origin(mut self, origin: DVec3) -> Self {
        self.origin = origin;
        self
    }
    /// A value that counts as missing, besides NaN.
    pub fn with_no_data(mut self, value: f32) -> Self {
        self.no_data = Some(value);
        self.prepare();
        self
    }
    fn finite_range(&self) -> [f32; 2] {
        (0..self.data.len())
            .map(|index| self.read(index))
            .filter(|value| value.is_finite())
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], v| {
                [low.min(v), high.max(v)]
            })
    }
    pub fn origin(&self) -> DVec3 {
        self.origin
    }
    pub fn dims(&self) -> [usize; 3] {
        self.dims
    }
    pub fn spacing(&self) -> Vec3 {
        self.spacing
    }
    pub fn data(&self) -> &VolumeData {
        &self.data
    }
    pub fn no_data(&self) -> Option<f32> {
        self.no_data
    }
    /// The range of its finite values.
    pub fn range(&self) -> [f32; 2] {
        self.range
    }
    /// The far corner of the grid from its origin.
    pub fn extent(&self) -> Vec3 {
        Vec3::from(self.dims.map(|n| (n - 1) as f32)) * self.spacing
    }
    pub fn bounds(&self) -> Aabb {
        Aabb {
            min: self.origin,
            max: self.origin + self.extent().as_dvec3(),
        }
    }
    /// The number of grid points.
    pub fn len(&self) -> usize {
        self.data.len()
    }
    pub fn is_empty(&self) -> bool {
        self.data.len() == 0
    }
    #[inline(always)]
    fn read(&self, index: usize) -> f32 {
        let value = self.data.get(index);
        if Some(value) == self.no_data {
            f32::NAN
        } else {
            value
        }
    }
    /// The value at grid point `at`, NaN where it is missing.
    pub fn value(&self, [x, y, z]: [usize; 3]) -> Option<f32> {
        let [nx, ny, nz] = self.dims;
        (x < nx && y < ny && z < nz).then(|| self.read(x + nx * (y + ny * z)))
    }
    /// The grid point nearest `local` offsets, if it lies in the box.
    pub fn nearest(&self, local: Vec3) -> Option<[usize; 3]> {
        let inside = local.cmpge(Vec3::ZERO).all() && local.cmple(self.extent()).all();
        inside.then(|| {
            let grid = (local / self.spacing).round();
            std::array::from_fn(|axis| (grid[axis] as usize).min(self.dims[axis] - 1))
        })
    }
    pub(crate) fn levels(&self) -> &Arc<[Level]> {
        &self.levels
    }
    /// Each level halves the one before until a side would drop below two
    /// points.
    fn pyramid(&self) -> Arc<[Level]> {
        {
            let mut levels = vec![self.level(self.dims, self.spacing, None)];
            loop {
                let last = levels.last().expect("a level");
                if last.dims.iter().any(|&n| n <= 2) {
                    break;
                }
                let dims = last.dims.map(|n| n.div_ceil(2));
                let spacing = Vec3::from(std::array::from_fn::<f32, 3, _>(|axis| {
                    self.extent()[axis] / (dims[axis] - 1) as f32
                }));
                let source = LevelView::new(self, last);
                let values: Arc<[f32]> = (0..dims.iter().product::<usize>())
                    .map(|index| {
                        let at = [
                            index % dims[0],
                            index / dims[0] % dims[1],
                            index / dims[0] / dims[1],
                        ];
                        let mut sum = (0., 0);
                        for corner in 0..8 {
                            let child: [usize; 3] = std::array::from_fn(|axis| {
                                (at[axis] * 2 + (corner >> axis & 1)).min(last.dims[axis] - 1)
                            });
                            let value = source.point(child);
                            if value.is_finite() {
                                sum = (sum.0 + value, sum.1 + 1);
                            }
                        }
                        if sum.1 == 0 {
                            f32::NAN
                        } else {
                            sum.0 / sum.1 as f32
                        }
                    })
                    .collect();
                levels.push(self.level(dims, spacing, Some(values)));
            }
            levels.into()
        }
    }
    fn level(&self, dims: [usize; 3], spacing: Vec3, values: Option<Arc<[f32]>>) -> Level {
        let bricks = dims.map(|n| (n - 1).div_ceil(BRICK));
        let mut level = Level {
            dims,
            spacing,
            values,
            bricks,
            ranges: Arc::new([]),
        };
        let view = LevelView::new(self, &level);
        let ranges = (0..bricks.iter().product::<usize>())
            .map(|brick| {
                let b = [
                    brick % bricks[0],
                    brick / bricks[0] % bricks[1],
                    brick / bricks[0] / bricks[1],
                ];
                let span =
                    |axis: usize| b[axis] * BRICK..=((b[axis] + 1) * BRICK).min(dims[axis] - 1);
                let mut range = [f32::INFINITY, f32::NEG_INFINITY];
                for z in span(2) {
                    for y in span(1) {
                        for x in span(0) {
                            let value = view.point([x, y, z]);
                            if value.is_finite() {
                                range = [range[0].min(value), range[1].max(value)];
                            }
                        }
                    }
                }
                range
            })
            .collect();
        level.ranges = ranges;
        level
    }
    /// The finest level whose values fit in `bytes`, as a GPU stores them.
    pub(crate) fn level_within(&self, bytes: usize) -> usize {
        let levels = self.levels();
        (0..levels.len())
            .find(|&at| self.level_bytes(at) <= bytes)
            .unwrap_or(levels.len() - 1)
    }
    /// The bytes level `at` takes as the GPU stores it: the first level in
    /// its own type, packed into words, and coarser ones as `f32`.
    pub(crate) fn level_bytes(&self, at: usize) -> usize {
        let level = &self.levels()[at];
        let points: usize = level.dims.iter().product();
        let width = match (&level.values, &self.data) {
            (None, VolumeData::U8(_)) => 1,
            (None, VolumeData::U16(_)) => 2,
            _ => 4,
        };
        (points * width).next_multiple_of(4)
    }
}

/// One level of a volume, read as both renderers read it.
#[derive(Clone, Copy)]
pub(crate) struct LevelView<'a> {
    volume: &'a Volume,
    pub(crate) dims: [usize; 3],
    pub(crate) spacing: Vec3,
    values: Option<&'a [f32]>,
}

impl<'a> LevelView<'a> {
    pub(crate) fn new(volume: &'a Volume, level: &'a Level) -> Self {
        Self {
            volume,
            dims: level.dims,
            spacing: level.spacing,
            values: level.values.as_deref(),
        }
    }
    pub(crate) fn at(volume: &'a Volume, level: usize) -> (Self, &'a Level) {
        let level = &volume.levels()[level];
        (Self::new(volume, level), level)
    }
    #[inline(always)]
    pub(crate) fn point(&self, [x, y, z]: [usize; 3]) -> f32 {
        let index = x + self.dims[0] * (y + self.dims[1] * z);
        match self.values {
            Some(values) => values[index],
            None => self.volume.read(index),
        }
    }
    /// The trilinear value at `local` offsets, or NaN outside the grid or
    /// next to no-data.
    #[inline(always)]
    pub(crate) fn sample(&self, local: Vec3) -> f32 {
        let grid = local / self.spacing;
        let last = Vec3::from(self.dims.map(|n| (n - 1) as f32));
        if !(grid.cmpge(Vec3::ZERO).all() && grid.cmple(last).all()) {
            return f32::NAN;
        }
        let low = grid.floor().min(last - 1.);
        let f = grid - low;
        let [x, y, z] = low.to_array().map(|v| v as usize);
        let mut sum = 0.;
        for corner in 0..8_usize {
            let (dx, dy, dz) = (corner & 1, corner >> 1 & 1, corner >> 2);
            let value = self.point([x + dx, y + dy, z + dz]);
            let weight = (if dx == 1 { f.x } else { 1. - f.x })
                * (if dy == 1 { f.y } else { 1. - f.y })
                * (if dz == 1 { f.z } else { 1. - f.z });
            if weight == 0. {
                continue;
            }
            if value.is_nan() {
                return f32::NAN;
            }
            sum += value * weight;
        }
        sum
    }
}

/// A plane through a volume, in world coordinates, coloured through the
/// volume style's ramp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slice {
    pub point: DVec3,
    pub normal: DVec3,
}

impl Slice {
    pub fn new(point: DVec3, normal: DVec3) -> Self {
        Self { point, normal }
    }
    /// The plane across `axis` (0 for X, 1 for Y, 2 for Z) at `at`.
    pub fn axis(axis: usize, at: f64) -> Self {
        let mut point = DVec3::ZERO;
        point[axis] = at;
        let mut normal = DVec3::ZERO;
        normal[axis.min(2)] = 1.;
        Self { point, normal }
    }
}

/// A ramp with an opacity curve over a range of values, for ray-marching.
#[derive(Clone, Debug, PartialEq)]
pub struct TransferFunction {
    pub ramp: Ramp,
    /// Opacity at positions in `0..=1` of the range, in order; a sample's
    /// opacity is for one step of the finest spacing.
    pub opacity: Arc<[(f32, f32)]>,
    /// `None` spans the volume's own values.
    pub range: Option<[f64; 2]>,
}

impl Default for TransferFunction {
    fn default() -> Self {
        Self {
            ramp: Ramp::Viridis,
            opacity: Arc::new([(0., 0.), (1., 0.2)]),
            range: None,
        }
    }
}

impl TransferFunction {
    pub fn new(ramp: Ramp, opacity: impl IntoIterator<Item = (f32, f32)>) -> Self {
        let mut stops: Vec<(f32, f32)> = opacity
            .into_iter()
            .map(|(at, alpha)| (at.clamp(0., 1.), alpha.clamp(0., 1.)))
            .collect();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self {
            ramp,
            opacity: stops.into(),
            range: None,
        }
    }
    pub fn range(mut self, range: [f64; 2]) -> Self {
        self.range = Some(range);
        self
    }
    /// The opacity at `t` of the range.
    pub fn alpha(&self, t: f32) -> f32 {
        let stops = &self.opacity;
        let Some(first) = stops.first() else {
            return 0.;
        };
        let next = stops.iter().position(|(at, _)| *at > t);
        let (low, high) = match next {
            Some(0) => (*first, *first),
            Some(index) => (stops[index - 1], stops[index]),
            None => (stops[stops.len() - 1], stops[stops.len() - 1]),
        };
        if high.0 > low.0 {
            low.1 + (high.1 - low.1) * (t - low.0) / (high.0 - low.0)
        } else {
            low.1
        }
    }
}

/// How a volume is drawn.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum VolumeStyle {
    /// Planes through it, each sample coloured through `ramp`; no-data
    /// shows what is behind.
    Slices {
        slices: Vec<Slice>,
        ramp: Ramp,
        range: Option<[f64; 2]>,
    },
    /// Surfaces where the values cross each of `values`, extracted off the
    /// UI thread and drawn as meshes carrying a `value` attribute.
    Iso {
        values: Vec<f32>,
        surface: MeshStyle,
    },
    /// Rays marched through it front to back, ending at what is opaque.
    RayMarch(TransferFunction),
}

impl Default for VolumeStyle {
    fn default() -> Self {
        Self::RayMarch(TransferFunction::default())
    }
}

/// How a volume item is drawn: a slice or a ray-march.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum VolumeMode {
    #[default]
    Slice,
    March,
}

/// A volume style resolved for drawing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VolumeDraw {
    pub mode: VolumeMode,
    /// The pyramid level to read.
    pub level: usize,
    /// A slice's triangles, in the volume's offsets.
    pub polygon: Arc<[Vec3]>,
    /// The march step, in offsets.
    pub step: f32,
    /// Each march sample covers this many frame pixels a side.
    pub factor: u32,
    /// Bricks of the level that the transfer function may show, one bit
    /// each.
    pub occupied: Arc<[u32]>,
    /// The opacity of each ramp step, for one step of the finest spacing.
    pub alpha: Arc<[u8]>,
    /// The finest spacing's shortest side, which opacities are for.
    pub unit: f32,
}

/// The triangles of the part of a slice inside a box from the origin to
/// `extent`, given as a point and normal in the box's offsets.
pub(crate) fn slice_polygon(extent: Vec3, point: Vec3, normal: Vec3) -> Vec<Vec3> {
    let normal = normal.normalize_or_zero();
    if normal == Vec3::ZERO {
        return Vec::new();
    }
    let corners: [Vec3; 8] = std::array::from_fn(|i| {
        Vec3::new(
            if i & 1 == 0 { 0. } else { extent.x },
            if i & 2 == 0 { 0. } else { extent.y },
            if i & 4 == 0 { 0. } else { extent.z },
        )
    });
    let side = |p: Vec3| (p - point).dot(normal);
    let mut hits = Vec::new();
    for a in 0..8 {
        for axis in 0..3 {
            let b = a | 1 << axis;
            if b == a {
                continue;
            }
            let (da, db) = (side(corners[a]), side(corners[b]));
            if (da <= 0.) != (db <= 0.) {
                hits.push(corners[a] + (corners[b] - corners[a]) * (da / (da - db)));
            }
        }
    }
    if hits.len() < 3 {
        return Vec::new();
    }
    let centre = hits.iter().copied().sum::<Vec3>() / hits.len() as f32;
    let (u, v) = crate::glyph::across(normal);
    hits.sort_by(|a, b| {
        let angle = |p: &Vec3| (*p - centre).dot(v).atan2((*p - centre).dot(u));
        angle(a).total_cmp(&angle(b))
    });
    (1..hits.len() - 1)
        .flat_map(|k| [hits[0], hits[k], hits[k + 1]])
        .collect()
}

/// A brick's bit, by the brick a point in it falls in.
pub(crate) fn brick_of(level: &LevelView, local: Vec3, bricks: [usize; 3]) -> usize {
    let cell = (local / level.spacing / BRICK as f32).floor();
    let at: [usize; 3] =
        std::array::from_fn(|axis| (cell[axis].max(0.) as usize).min(bricks[axis] - 1));
    at[0] + bricks[0] * (at[1] + bricks[1] * at[2])
}

/// Where a ray leaves the brick that `t` along it is in.
pub(crate) fn brick_exit(level: &LevelView, origin: Vec3, direction: Vec3, t: f32) -> f32 {
    let size = level.spacing * BRICK as f32;
    let at = origin + direction * t;
    let low = (at / size).floor() * size;
    let mut exit = f32::INFINITY;
    for axis in 0..3 {
        let d = direction[axis];
        if d > 0. {
            exit = exit.min((low[axis] + size[axis] - origin[axis]) / d);
        } else if d < 0. {
            exit = exit.min((low[axis] - origin[axis]) / d);
        }
    }
    exit
}

/// From an item's camera space to its offsets: `inverse * at - shift`.
pub(crate) fn offsets_of(projector: &Projector) -> (Mat3, Vec3) {
    let rows = Mat3::from_cols(projector.right, projector.up, projector.forward).transpose();
    let inverse = rows.inverse();
    (inverse, inverse * projector.shift)
}

/// Where a ray `origin + direction * t` is inside the box from the origin to
/// `extent`: `[enter, leave]`, empty when `leave < enter`.
#[inline(always)]
pub(crate) fn box_span(origin: Vec3, direction: Vec3, extent: Vec3) -> [f32; 2] {
    let mut span = [f32::NEG_INFINITY, f32::INFINITY];
    for axis in 0..3 {
        let (from, along) = (origin[axis], direction[axis]);
        if along == 0. {
            if !(0. ..=extent[axis]).contains(&from) {
                return [1., 0.];
            }
            continue;
        }
        let (a, b) = (-from / along, (extent[axis] - from) / along);
        span = [span[0].max(a.min(b)), span[1].min(a.max(b))];
    }
    span
}

/// The source node an isosurface of `value` at pyramid level `level` is
/// cached as, in the volume's layer.
pub(crate) fn iso_node(value: f32, level: usize) -> crate::source::NodeId {
    crate::source::NodeId(u64::from(value.to_bits()) << 8 | level as u64)
}

/// The value and level an isosurface node is for.
pub(crate) fn iso_of(node: crate::source::NodeId) -> (f32, usize) {
    (
        f32::from_bits((node.0 >> 8) as u32),
        (node.0 & 0xff) as usize,
    )
}

/// A pixel's jitter, `0..1`, from an integer hash both renderers compute.
#[inline(always)]
pub(crate) fn jitter(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    (h >> 8) as f32 / 16_777_216.
}

/// What a march finds along one ray: premultiplied colour and opacity, and
/// where opacity first passed one half.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Marched {
    pub(crate) color: Vec3,
    pub(crate) alpha: f32,
    pub(crate) half: Option<f32>,
}

/// One volume item's march, as both renderers run it.
pub(crate) struct March<'a> {
    pub(crate) level: LevelView<'a>,
    pub(crate) bricks: [usize; 3],
    pub(crate) occupied: &'a [u32],
    /// Colours in channel order with their opacities.
    pub(crate) table: Vec<[f32; 4]>,
    pub(crate) low: f32,
    pub(crate) scale: f32,
    pub(crate) step: f32,
    pub(crate) unit: f32,
}

impl<'a> March<'a> {
    /// The march of `draw` through `volume`, coloured through `table` over
    /// `range`.
    pub(crate) fn new(
        volume: &'a Volume,
        draw: &'a VolumeDraw,
        table: &[Rgb],
        range: [f64; 2],
    ) -> Self {
        let (level, at) = LevelView::at(volume, draw.level);
        let steps = table.len().max(1);
        Self {
            level,
            bricks: at.bricks,
            occupied: &draw.occupied,
            table: (0..steps)
                .map(|step| {
                    let [r, g, b] = table.get(step).copied().unwrap_or_default().map(f32::from);
                    let alpha = draw.alpha.get(step).copied().unwrap_or_default();
                    [r, g, b, f32::from(alpha) / 255.]
                })
                .collect(),
            low: range[0] as f32,
            scale: ((steps - 1) as f64 / (range[1] - range[0]).max(f64::MIN_POSITIVE)) as f32,
            step: draw.step,
            unit: draw.unit,
        }
    }
    /// Marches from `t0` to `t1` along `origin + direction * t`, the first
    /// sample `jitter` of a step in.
    pub(crate) fn run(
        &self,
        origin: Vec3,
        direction: Vec3,
        [t0, t1]: [f32; 2],
        jitter: f32,
        keeps: impl Fn(Vec3) -> bool,
    ) -> Marched {
        let length = direction.length();
        let mut out = Marched::default();
        if length.is_nan() || length <= 0. || t1.is_nan() || t0.is_nan() || t1 <= t0 {
            return out;
        }
        let step = self.step / length;
        let power = self.step / self.unit;
        let mut t = t0 + jitter * step;
        for _ in 0..MAX_STEPS {
            if t >= t1 || out.alpha >= 0.99 {
                break;
            }
            let at = origin + direction * t;
            let brick = brick_of(&self.level, at, self.bricks);
            if self.occupied[brick >> 5] >> (brick & 31) & 1 == 0 {
                let exit = brick_exit(&self.level, origin, direction, t);
                t += ((exit - t) / step).ceil().max(1.) * step;
                continue;
            }
            let value = self.level.sample(at);
            if value.is_finite() && keeps(at) {
                let index =
                    (((value - self.low) * self.scale).max(0.) as usize).min(self.table.len() - 1);
                let [r, g, b, a] = self.table[index];
                let a = 1. - (1. - a).powf(power);
                let share = (1. - out.alpha) * a;
                out.color += Vec3::new(r, g, b) * share;
                out.alpha += share;
                if out.half.is_none() && out.alpha >= 0.5 {
                    out.half = Some(t);
                }
            }
            t += step;
        }
        out
    }
}

/// The bricks a transfer function may show at a level: those whose range
/// meets a ramp step of non-zero opacity.
pub(crate) fn occupied(level: &Level, alpha: &[u8], low: f64, scale: f64) -> Arc<[u32]> {
    let mut bits = vec![0_u32; level.ranges.len().div_ceil(32).max(1)];
    let step = |value: f32| {
        ((f64::from(value) - low) * scale).clamp(0., (alpha.len() - 1) as f64) as usize
    };
    for (brick, [from, to]) in level.ranges.iter().enumerate() {
        if from <= to && alpha[step(*from)..=step(*to)].iter().any(|a| *a > 0) {
            bits[brick >> 5] |= 1 << (brick & 31);
        }
    }
    bits.into()
}

/// Corners of a cube cell, and its six tetrahedra around the main diagonal.
const TETRAHEDRA: [[usize; 4]; 6] = [
    [0, 1, 3, 7],
    [0, 3, 2, 7],
    [0, 2, 6, 7],
    [0, 6, 4, 7],
    [0, 4, 5, 7],
    [0, 5, 1, 7],
];

/// The surface where level `at`'s values cross `iso`, from the bricks whose
/// range holds it, as triangles whose corners are welded along grid edges
/// and whose normals face falling values; `None` when cancelled.
pub(crate) fn isosurface(
    volume: &Volume,
    at: usize,
    iso: f32,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(f32),
) -> Option<crate::scene::Mesh> {
    let (view, level) = LevelView::at(volume, at);
    let [nx, ny, _] = view.dims;
    let index = |[x, y, z]: [usize; 3]| (x + nx * (y + ny * z)) as u32;
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut triangles = Vec::new();
    let mut welded: HashMap<(u32, u32), u32> = HashMap::new();
    let gradient = |p: [usize; 3]| {
        let axis = |a: usize| {
            let (mut lo, mut hi) = (p, p);
            lo[a] = p[a].saturating_sub(1);
            hi[a] = (p[a] + 1).min(view.dims[a] - 1);
            let span = (hi[a] - lo[a]).max(1) as f32 * view.spacing[a];
            (view.point(hi) - view.point(lo)) / span
        };
        Vec3::new(axis(0), axis(1), axis(2))
    };
    let total = level.ranges.len().max(1);
    for (brick, [from, to]) in level.ranges.iter().enumerate() {
        if brick % 64 == 0 {
            if cancelled() {
                return None;
            }
            progress(brick as f32 / total as f32);
        }
        if !(*from <= iso && iso <= *to) {
            continue;
        }
        let b = [
            brick % level.bricks[0],
            brick / level.bricks[0] % level.bricks[1],
            brick / level.bricks[0] / level.bricks[1],
        ];
        let cells = |axis: usize| b[axis] * BRICK..((b[axis] + 1) * BRICK).min(view.dims[axis] - 1);
        for z in cells(2) {
            for y in cells(1) {
                for x in cells(0) {
                    let corners: [[usize; 3]; 8] =
                        std::array::from_fn(|c| [x + (c & 1), y + (c >> 1 & 1), z + (c >> 2)]);
                    let values = corners.map(|c| view.point(c));
                    if values.iter().any(|v| v.is_nan()) {
                        continue;
                    }
                    let above = values.map(|v| v >= iso);
                    if above.iter().all(|a| *a) || above.iter().all(|a| !*a) {
                        continue;
                    }
                    for tetra in TETRAHEDRA {
                        let inside: Vec<usize> =
                            tetra.iter().copied().filter(|&c| above[c]).collect();
                        let outside: Vec<usize> =
                            tetra.iter().copied().filter(|&c| !above[c]).collect();
                        let mut vertex = |a: usize, b: usize| {
                            let key = (
                                index(corners[a]).min(index(corners[b])),
                                index(corners[a]).max(index(corners[b])),
                            );
                            *welded.entry(key).or_insert_with(|| {
                                let share = (iso - values[a]) / (values[b] - values[a]);
                                let place =
                                    |c: [usize; 3]| Vec3::from(c.map(|v| v as f32)) * view.spacing;
                                positions.push(place(corners[a]).lerp(place(corners[b]), share));
                                normals
                                    .push(-gradient(corners[a]).lerp(gradient(corners[b]), share));
                                (positions.len() - 1) as u32
                            })
                        };
                        match (inside.len(), outside.len()) {
                            (1, 3) => {
                                let i = inside[0];
                                triangles.push([
                                    vertex(i, outside[0]),
                                    vertex(i, outside[1]),
                                    vertex(i, outside[2]),
                                ]);
                            }
                            (3, 1) => {
                                let o = outside[0];
                                triangles.push([
                                    vertex(inside[0], o),
                                    vertex(inside[2], o),
                                    vertex(inside[1], o),
                                ]);
                            }
                            (2, 2) => {
                                let (a, b, c, d) = (inside[0], inside[1], outside[0], outside[1]);
                                let [ac, ad, bc, bd] =
                                    [vertex(a, c), vertex(a, d), vertex(b, c), vertex(b, d)];
                                triangles.push([ac, ad, bd]);
                                triangles.push([ac, bd, bc]);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }
    // Wind every triangle to face falling values, as its normals do.
    for triangle in &mut triangles {
        let [a, b, c] = triangle.map(|i| positions[i as usize]);
        let facing = (b - a).cross(c - a);
        let normal: Vec3 = triangle.iter().map(|&i| normals[i as usize]).sum();
        if facing.dot(normal) < 0. {
            triangle.swap(1, 2);
        }
    }
    let count = positions.len();
    let normals: Vec<Vec3> = normals
        .into_iter()
        .map(|n| n.normalize_or(Vec3::Z))
        .collect();
    Some(
        crate::scene::Mesh::new(positions, triangles)
            .with_normals(normals)
            .with_scalar("value", vec![iso; count])
            .with_origin(volume.origin),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Distance from the centre of an `n`-point cube of unit spacing.
    fn ball(n: usize) -> Volume {
        let c = (n - 1) as f32 / 2.;
        let values: Vec<f32> = (0..n * n * n)
            .map(|i| {
                let p = Vec3::new((i % n) as f32, (i / n % n) as f32, (i / n / n) as f32);
                p.distance(Vec3::splat(c))
            })
            .collect();
        Volume::new([n; 3], Vec3::ONE, VolumeData::F32(values.into()))
    }

    #[test]
    fn samples_are_trilinear_inside_and_missing_outside_or_beside_no_data() {
        let values: Vec<u8> = (0..8).map(|i| i * 10).collect();
        let volume = Volume::new([2; 3], Vec3::new(2., 2., 2.), VolumeData::U8(values.into()))
            .with_no_data(70.);
        let (view, _) = LevelView::at(&volume, 0);
        assert_eq!(volume.range(), [0., 60.]);
        for (at, expected) in [
            (Vec3::ZERO, Some(0.)),
            (Vec3::new(1., 0., 0.), Some(5.)),
            (Vec3::new(2., 1., 0.), Some(20.)),
            (Vec3::new(1., 1., 1.), None),
            (Vec3::new(-0.1, 0., 0.), None),
            (Vec3::new(2.1, 0., 0.), None),
        ] {
            let sample = view.sample(at);
            assert_eq!(sample.is_finite().then_some(sample), expected, "{at}");
        }
    }

    #[test]
    fn levels_halve_and_bricks_bound_their_values() {
        let volume = ball(70);
        let levels = volume.levels();
        let dims: Vec<usize> = levels.iter().map(|level| level.dims[0]).collect();
        assert_eq!(dims, [70, 35, 18, 9, 5, 3, 2]);
        assert_eq!(levels[0].bricks, [3; 3]);
        let (view, level) = LevelView::at(&volume, 0);
        for z in 0..70 {
            let brick = brick_of(&view, Vec3::new(0., 0., z as f32), level.bricks);
            let [low, high] = level.ranges[brick];
            let value = view.point([0, 0, z]);
            assert!(low <= value && value <= high, "{z}");
        }
        assert_eq!(volume.level_within(usize::MAX), 0);
        assert_eq!(volume.level_within(36 * 36 * 36 * 4), 1);
        // The first level packs in its own type; coarser ones are floats.
        let n = 7 * 7 * 7;
        for (data, bytes) in [
            (VolumeData::U8(vec![0; n].into()), 344),
            (VolumeData::U16(vec![0; n].into()), 688),
            (VolumeData::F32(vec![0.; n].into()), 1372),
        ] {
            let volume = Volume::new([7; 3], Vec3::ONE, data);
            assert_eq!(
                [0, 1].map(|at| volume.level_bytes(at)),
                [bytes, 4 * 4 * 4 * 4]
            );
        }
    }

    #[test]
    fn isosurfaces_close_around_the_value_and_face_away_from_it() {
        let volume = ball(24);
        let mesh = isosurface(&volume, 0, 8., &|| false, &|_| {}).expect("not cancelled");
        assert!(mesh.len() > 500);
        let centre = Vec3::splat(11.5);
        for (index, normal) in mesh.normals().iter().enumerate() {
            let at = mesh.positions()[index];
            assert!((at.distance(centre) - 8.).abs() < 0.1, "{at}");
            assert!(normal.dot(at - centre) < 0., "falling values are inward");
        }
        assert!(isosurface(&volume, 0, 8., &|| true, &|_| {}).is_none());
        let none = isosurface(&volume, 0, 100., &|| false, &|_| {}).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn slices_are_the_box_cut_by_their_plane() {
        let extent = Vec3::new(4., 2., 1.);
        for (point, normal, triangles, area) in [
            (Vec3::new(1., 0., 0.), Vec3::X, 2, 2.),
            (Vec3::new(0., 0., 0.5), Vec3::Z, 2, 8.),
            (Vec3::new(2., 1., 0.5), Vec3::ONE, 2, 0.),
            (Vec3::new(9., 0., 0.), Vec3::X, 0, 0.),
        ] {
            let polygon = slice_polygon(extent, point, normal);
            assert_eq!(polygon.len(), triangles * 3, "{normal}");
            let found: f32 = polygon
                .chunks(3)
                .map(|t| (t[1] - t[0]).cross(t[2] - t[0]).length() / 2.)
                .sum();
            if area > 0. {
                assert!((found - area).abs() < 1e-4, "{normal}: {found}");
            }
        }
    }

    #[test]
    fn marches_skip_empty_bricks_without_moving_their_samples() {
        let volume = ball(70);
        let (view, level) = LevelView::at(&volume, 0);
        let function = TransferFunction::new(Ramp::Gray, [(0., 0.5), (0.2, 0.5), (0.21, 0.)]);
        let [low, high] = volume.range().map(f64::from);
        let scale = 255. / (high - low);
        let alpha: Vec<u8> = (0..256)
            .map(|i| (function.alpha(i as f32 / 255.) * 255.).round() as u8)
            .collect();
        let all: Arc<[u32]> = vec![u32::MAX; 1].into();
        let some = occupied(level, &alpha, low, scale);
        assert_ne!(some[0] & 0x7ff_ffff, 0x7ff_ffff, "corner bricks are empty");
        let march = |occupied: &[u32]| {
            March {
                level: view,
                bricks: level.bricks,
                occupied,
                table: alpha
                    .iter()
                    .map(|a| [1., 1., 1., f32::from(*a) / 255.])
                    .collect(),
                low: low as f32,
                scale: scale as f32,
                step: 0.5,
                unit: 1.,
            }
            .run(
                Vec3::new(0., 0., 0.),
                Vec3::new(1., 1., 1.),
                [0., 69.],
                0.3,
                |_| true,
            )
        };
        let (skipping, every) = (march(&some), march(&all));
        assert!((skipping.alpha - every.alpha).abs() < 1e-6 && every.alpha > 0.9);
        assert_eq!(skipping.half, every.half);
    }
}
