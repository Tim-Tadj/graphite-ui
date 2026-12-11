//! The CPU renderer. Threads race points and triangles into the pick buffer,
//! where the nearest write wins, then one draws the lines; a second pass
//! turns each pixel's id into a colour, shading surfaces from the triangle
//! under the pixel and applying eye-dome lighting to points.
use crate::camera::Projector;
use crate::glyph::{GlyphDraw, Instance, TemplateCorner, local_eye, template};
use crate::lines::{CHUNK_SEGMENTS, ENDS_RUN, STARTS_RUN};
use crate::plan::{Coloring, DrawItem, LineDraw, RAY_MARCH};
use crate::render::{
    Cancel, EyeDome, Frame, FrameStats, FrameView, Highlight, LINE_BIAS, Lighting, PickBuffer,
    Picks, RenderRequest, Renderer, Span, blend_weight, chosen, dash_on, elapsed_ms, item_cuts,
    march_share,
};
use crate::scene::{CHUNK_TRIANGLES, Mesh, NO_COLOR, RAMP_STEPS, Rgb, Shading};
use crate::section::{LocalCuts, MAX_PLANES};
use crate::source::Geometry;
use crate::texture::{self, TextureDraw};
use crate::volume::{LevelView, March, Marched, VolumeMode, box_span, jitter, offsets_of};
use glam::{DAffine3, DMat3, Mat3, Vec2, Vec3, Vec3Swizzles, Vec4};
use graphite_ui_view::{Capabilities, CpuReason, RenderBackend, Support};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// Points examined per unit of work, triangles and glyphs per unit, and
/// rows shaded per unit: a multiple of every supersampling factor times
/// every march step, so no unit splits a pixel or a march block.
const CHUNK: usize = 1 << 14;
const TRIANGLES: usize = 1 << 11;
const GLYPHS: usize = 1 << 6;
const BAND: usize = 24;
pub(crate) const MAX_SPLAT: i32 = 128;
const DOME_GAIN: f32 = 300.;
const DOME_NEIGHBOURS: [(f32, f32); 8] = [
    (1., 0.),
    (-1., 0.),
    (0., 1.),
    (0., -1.),
    (0.7, 0.7),
    (-0.7, 0.7),
    (0.7, -0.7),
    (-0.7, -0.7),
];
/// Vertices snap to this fraction of a pixel, as GPU rasterisers do.
const SUBPIXEL: f32 = 256.;

pub(crate) type Bgr = [u8; 3];

fn bgr([r, g, b]: Rgb) -> Bgr {
    [b, g, r]
}

type Task = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shift {
    task: Option<Task>,
    round: u64,
    busy: usize,
    closed: bool,
}

#[derive(Default)]
struct Post {
    shift: Mutex<Shift>,
    called: Condvar,
    idle: Condvar,
}

impl Post {
    fn shift(&self) -> MutexGuard<'_, Shift> {
        self.shift.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn serve(&self) {
        let mut seen = 0;
        loop {
            let mut shift = self.shift();
            while shift.round == seen && !shift.closed {
                shift = self
                    .called
                    .wait(shift)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if shift.closed {
                break;
            }
            seen = shift.round;
            let task = shift.task.clone();
            drop(shift);
            if let Some(task) = task {
                task();
            }
            let mut shift = self.shift();
            shift.busy -= 1;
            if shift.busy == 0 {
                self.idle.notify_all();
            }
        }
    }
}

/// Threads that outlive a frame: starting them can cost more than drawing one.
struct Crew {
    post: Arc<Post>,
    workers: usize,
}

impl Crew {
    fn new(workers: usize) -> Self {
        let post = Arc::new(Post::default());
        for _ in 0..workers {
            let post = post.clone();
            std::thread::spawn(move || post.serve());
        }
        Self { post, workers }
    }

    /// Runs the task on every worker and on this thread, and returns once
    /// none of them holds it any more.
    fn run(&self, task: Task) {
        let mut shift = self.post.shift();
        shift.task = Some(task.clone());
        shift.round += 1;
        shift.busy = self.workers;
        drop(shift);
        self.post.called.notify_all();
        task();
        let mut shift = self.post.shift();
        while shift.busy > 0 {
            shift = self
                .post
                .idle
                .wait(shift)
                .unwrap_or_else(PoisonError::into_inner);
        }
        shift.task = None;
    }
}

impl Drop for Crew {
    fn drop(&mut self) {
        self.post.shift().closed = true;
        self.post.called.notify_all();
    }
}

/// The pixels a point or a step along a line covers: a disc as one column
/// span per row, relative to the pixel its centre falls in.
pub(crate) struct Splat {
    rows: Vec<(i32, i32, i32)>,
    /// Even diameters centre on a pixel corner rather than a pixel.
    nudge: f32,
    pub(crate) reach: f32,
}

impl Splat {
    pub(crate) fn new(diameter: f32) -> Self {
        let size = (diameter.round() as i32).clamp(1, MAX_SPLAT);
        let (half, lead) = (size as f32 * 0.5, size / 2);
        let rows = (0..size).map(|row| {
            let dy = row as f32 + 0.5 - half;
            let reach = (half * half - dy * dy).max(0.).sqrt();
            let first = (half - reach - 0.5).ceil() as i32;
            let last = (half + reach - 0.5).floor() as i32;
            (row - lead, first - lead, last + 1 - lead)
        });
        Self {
            rows: rows.collect(),
            nudge: if size % 2 == 0 { 0.5 } else { 0. },
            reach: size as f32,
        }
    }

    /// Returns whether the centre is inside the frame.
    #[inline(always)]
    fn stamp(&self, picks: &PickBuffer, x: f32, y: f32, key: u64) -> bool {
        let (width, height) = (picks.width() as i32, picks.height() as i32);
        let inside = |at: f32, size: i32, margin: f32| at >= -margin && at < size as f32 + margin;
        if !(inside(x, width, self.reach) && inside(y, height, self.reach)) {
            return false;
        }
        let (column, row) = (
            (x + self.nudge).floor() as i32,
            (y + self.nudge).floor() as i32,
        );
        for &(dy, first, last) in &self.rows {
            let row = row + dy;
            if row < 0 || row >= height {
                continue;
            }
            for column in (column + first).max(0)..(column + last).min(width) {
                picks.write(column as usize + row as usize * width as usize, key);
            }
        }
        inside(x, width, 0.) && inside(y, height, 0.)
    }
}

struct PointJob<'a> {
    positions: &'a [Vec3],
    base: u32,
    splat: Splat,
    projector: Projector,
    opacity: f32,
    cuts: LocalCuts,
}

struct LineJob<'a> {
    segments: &'a [[Vec3; 2]],
    marks: &'a [[u32; 2]],
    base: u32,
    size: f32,
    line: LineDraw,
    projector: Projector,
    opacity: f32,
    cuts: LocalCuts,
}

struct MeshJob<'a> {
    mesh: &'a Mesh,
    /// The chunk's triangles.
    first: usize,
    count: usize,
    base: u32,
    projector: Projector,
    opacity: f32,
    cuts: LocalCuts,
}

#[derive(Clone)]
struct GlyphJob<'a> {
    positions: &'a [Vec3],
    vectors: &'a [Vec3],
    base: u32,
    draw: GlyphDraw,
    template: &'a [TemplateCorner],
    eye: Vec4,
    projector: Projector,
    opacity: f32,
    cuts: LocalCuts,
}

/// A volume slice: a polygon coloured by sampling the volume under each
/// pixel.
struct SliceJob<'a> {
    polygon: &'a [Vec3],
    level: LevelView<'a>,
    base: u32,
    projector: Projector,
    opacity: f32,
    cuts: LocalCuts,
}

impl SliceJob<'_> {
    /// The value where the ray through `pixel` meets the slice's plane.
    #[inline(always)]
    fn sample(&self, pixel: Vec2) -> f32 {
        let local = [self.polygon[0], self.polygon[1], self.polygon[2]];
        let camera = local.map(|at| to_camera(&self.projector, at));
        ray_hit(pixel_ray(&self.projector, pixel), camera).map_or(f32::NAN, |(_, w)| {
            self.level
                .sample(local[0] * w[0] + local[1] * w[1] + local[2] * w[2])
        })
    }
}

/// A ray-marched volume, composited over each pixel as it is shaded.
struct MarchJob<'a> {
    march: March<'a>,
    projector: Projector,
    /// From camera space to the volume's offsets: `inverse * at - shift`.
    inverse: Mat3,
    shift: Vec3,
    extent: Vec3,
    factor: usize,
    cuts: LocalCuts,
}

impl MarchJob<'_> {
    /// The march for the block of pixels `factor` a side at `block`, ending
    /// at the nearest surface drawn in it, and where along the ray it starts.
    fn run(&self, picks: &PickBuffer, block: [usize; 2]) -> (f32, Marched) {
        let f = self.factor;
        let (width, height) = (picks.width(), picks.height());
        let mut end = f32::INFINITY;
        for y in block[1] * f..((block[1] + 1) * f).min(height) {
            for x in block[0] * f..((block[0] + 1) * f).min(width) {
                if let Some((depth, _)) = picks.cell(x + y * width) {
                    end = end.min(depth);
                }
            }
        }
        let centre = Vec2::new(block[0] as f32, block[1] as f32) * f as f32 + f as f32 * 0.5;
        let (origin, direction) = pixel_ray(&self.projector, centre);
        let (origin, direction) = (self.inverse * origin - self.shift, self.inverse * direction);
        let [enter, leave] = box_span(origin, direction, self.extent);
        let span = [enter.max(self.projector.near), leave.min(end)];
        let jitter = jitter(block[0] as u32, block[1] as u32);
        let marched = (self.march).run(origin, direction, span, jitter, |at| self.cuts.keeps(at));
        (span[0], marched)
    }
}

/// A disc of each diameter a step may take, from one pixel up.
fn splats() -> Vec<Splat> {
    (1..=MAX_SPLAT)
        .map(|size| Splat::new(size as f32))
        .collect()
}

/// The whole-pixel diameter a line step of `diameter` stamps, rounded half
/// up as the GPU rounds it.
#[inline(always)]
pub(crate) fn step_size(diameter: f32) -> usize {
    ((diameter + 0.5).floor() as i32).clamp(1, MAX_SPLAT) as usize
}

/// An item's positions, if a ramp may read them, and its own colours.
fn item_data(item: &DrawItem) -> (&[Vec3], Option<&[Rgb]>) {
    match &item.geometry {
        Geometry::Points(cloud) => {
            let chunk = &cloud.chunks()[item.chunk];
            (chunk.positions(), chunk.colors())
        }
        Geometry::Glyphs(glyphs) => {
            let chunk = &glyphs.points().chunks()[item.chunk];
            (chunk.positions(), chunk.colors())
        }
        Geometry::Mesh(_) | Geometry::Solid(_) => {
            let mesh = item.geometry.surface().expect("a surface");
            (mesh.positions(), mesh.colors())
        }
        Geometry::Lines(lines) => {
            let first = item.chunk * CHUNK_SEGMENTS;
            let colors = lines.colors().map(|c| &c[first..first + item.count]);
            (&[], colors)
        }
        Geometry::Volume(_) => (&[], None),
    }
}

/// The values of an item's attribute `index`.
pub(crate) fn item_values(item: &DrawItem, index: usize) -> Option<&[f32]> {
    match &item.geometry {
        Geometry::Points(cloud) => cloud.chunks()[item.chunk].values(index),
        Geometry::Glyphs(glyphs) => glyphs.points().chunks()[item.chunk].values(index),
        Geometry::Mesh(_) | Geometry::Solid(_) => {
            let mesh = item.geometry.surface()?;
            mesh.attributes().get(index).map(|a| &*a.values)
        }
        Geometry::Lines(_) | Geometry::Volume(_) => None,
    }
}

/// The values a ramp maps: a height from each position, or an attribute.
pub(crate) enum Values<'a> {
    /// World Z less the ramp's low end, as `row · offset + shift`.
    Height {
        positions: &'a [Vec3],
        row: Vec3,
        shift: f32,
    },
    Field(&'a [f32]),
    /// The length of each vector.
    Magnitude(&'a [Vec3]),
}

pub(crate) enum Paint<'a> {
    Flat(Bgr),
    Each(&'a [Rgb]),
    Ramp {
        values: Values<'a>,
        table: &'a [Rgb],
        low: f32,
        scale: f32,
    },
}

impl<'a> Paint<'a> {
    /// How an item is coloured in a frame whose eye is at height `eye_z`.
    pub(crate) fn of(item: &'a DrawItem, eye_z: f64) -> Self {
        let (positions, colors) = item_data(item);
        let mapped = |values, table: &'a [Rgb], low: f64, [from, to]: [f64; 2]| Self::Ramp {
            values,
            table,
            low: low as f32,
            scale: ((RAMP_STEPS - 1) as f64 / (to - from).max(f64::MIN_POSITIVE)) as f32,
        };
        let missing = Self::Flat(bgr(NO_COLOR));
        match &item.style.color {
            Coloring::Uniform(color) => Self::Flat(bgr(*color)),
            Coloring::Own => colors.map_or(missing, Self::Each),
            Coloring::Height { table, range } => {
                let placement = item.eye_relative;
                let m = placement.matrix3;
                let row = glam::DVec3::new(m.x_axis.z, m.y_axis.z, m.z_axis.z).as_vec3();
                let shift = (placement.translation.z + eye_z - range[0]) as f32;
                let values = Values::Height {
                    positions,
                    row,
                    shift,
                };
                mapped(values, table, 0., *range)
            }
            Coloring::Attribute {
                index,
                table,
                range,
            } => match (item_values(item, *index), &item.geometry) {
                (Some(values), _) => mapped(Values::Field(values), table, range[0], *range),
                (None, Geometry::Volume(_)) => mapped(Values::Field(&[]), table, range[0], *range),
                (None, _) => missing,
            },
            Coloring::Magnitude { table, range } => match item_vectors(item) {
                Some(vectors) => mapped(Values::Magnitude(vectors), table, range[0], *range),
                None => missing,
            },
        }
    }

    #[inline(always)]
    fn lookup(table: &[Rgb], value: f32, low: f32, scale: f32) -> Bgr {
        bgr(table[(((value - low) * scale) as usize).min(table.len() - 1)])
    }

    /// The ramp's colour for `value`.
    #[inline(always)]
    fn of_value(&self, value: f32) -> Bgr {
        match self {
            Self::Ramp {
                table, low, scale, ..
            } => Self::lookup(table, value, *low, *scale),
            _ => self.color(0),
        }
    }

    #[inline(always)]
    fn color(&self, index: usize) -> Bgr {
        match self {
            Self::Flat(color) => *color,
            Self::Each(colors) => bgr(colors[index]),
            Self::Ramp {
                values,
                table,
                low,
                scale,
            } => {
                let value = match values {
                    Values::Height {
                        positions,
                        row,
                        shift,
                    } => positions[index].dot(*row) + shift,
                    Values::Field(values) => values[index],
                    Values::Magnitude(vectors) => vectors[index].length(),
                };
                Self::lookup(table, value, *low, *scale)
            }
        }
    }

    /// A glyph's colour where its offset is `at`: a height from there,
    /// anything else from the glyph's own value.
    fn at_glyph(&self, slot: usize, at: Vec3) -> Vec3 {
        let channels = |color: Bgr| Vec3::from(color.map(f32::from));
        match self {
            Self::Ramp {
                values: Values::Height { row, shift, .. },
                table,
                low,
                scale,
            } => channels(Self::lookup(table, at.dot(*row) + shift, *low, *scale)),
            _ => channels(self.color(slot)),
        }
    }

    /// The colour inside a triangle at `weights` of its `corners`, where
    /// the offset is `at`.
    fn blend(&self, corners: [u32; 3], weights: [f32; 3], at: Vec3) -> Vec3 {
        let mix = |value: &dyn Fn(usize) -> Vec3| {
            (0..3).fold(Vec3::ZERO, |sum, k| {
                sum + value(corners[k] as usize) * weights[k]
            })
        };
        let channels = |color: Bgr| Vec3::from(color.map(f32::from));
        match self {
            Self::Flat(color) => channels(*color),
            Self::Each(colors) => mix(&|i| channels(bgr(colors[i]))),
            Self::Ramp {
                values,
                table,
                low,
                scale,
            } => {
                let value = match values {
                    Values::Height { row, shift, .. } => at.dot(*row) + shift,
                    Values::Field(values) => mix(&|i| Vec3::splat(values[i])).x,
                    Values::Magnitude(vectors) => mix(&|i| Vec3::splat(vectors[i].length())).x,
                };
                channels(Self::lookup(table, value, *low, *scale))
            }
        }
    }
}

/// A glyph's vectors, in drawing order.
pub(crate) fn item_vectors(item: &DrawItem) -> Option<&[Vec3]> {
    match &item.geometry {
        Geometry::Glyphs(glyphs) => glyphs.points().chunks()[item.chunk].vectors(),
        _ => None,
    }
}

/// The camera's right, up and forward as seen by normals in a layer's own
/// coordinates: the dot of a normal with each is its camera-space normal.
pub(crate) fn normal_axes(placement: DAffine3, basis: [glam::DVec3; 3]) -> [Vec3; 3] {
    let inverse = if placement.matrix3.determinant().abs() > f64::MIN_POSITIVE {
        placement.matrix3.inverse()
    } else {
        DMat3::IDENTITY
    };
    basis.map(|axis| (inverse * axis).as_vec3())
}

/// The lighting of an item whose normals [`normal_axes`] turns to the eye.
#[derive(Clone, Copy)]
struct Light {
    axes: [Vec3; 3],
    lighting: Lighting,
}

impl Light {
    /// How much of its colour a surface of `normal` keeps.
    #[inline(always)]
    fn of(&self, normal: Vec3) -> f32 {
        let [right, up, forward] = self.axes;
        (self.lighting).of(Vec3::new(
            right.dot(normal),
            up.dot(normal),
            forward.dot(normal),
        ))
    }
}

/// A triangle's corners in camera space: x right, y up, z the depth.
#[inline(always)]
fn to_camera(projector: &Projector, local: Vec3) -> Vec3 {
    Vec3::new(
        local.dot(projector.right) + projector.shift.x,
        local.dot(projector.up) + projector.shift.y,
        local.dot(projector.forward) + projector.shift.z,
    )
}

/// The ray through the centre of `pixel`, in camera space.
#[inline(always)]
pub(crate) fn pixel_ray(p: &Projector, pixel: Vec2) -> (Vec3, Vec3) {
    let across = (pixel - p.center) / p.scale;
    let across = Vec3::new(across.x, -across.y, 0.);
    if p.perspective {
        (Vec3::ZERO, across + Vec3::Z)
    } else {
        (across, Vec3::Z)
    }
}

/// Where a ray meets the plane of a triangle in camera space: how far
/// along, and the corners' weights there, which are negative outside.
#[inline(always)]
fn ray_hit((origin, direction): (Vec3, Vec3), [a, b, c]: [Vec3; 3]) -> Option<(f32, [f32; 3])> {
    let (edge_b, edge_c) = (b - a, c - a);
    let h = direction.cross(edge_c);
    let det = edge_b.dot(h);
    if det.abs() <= f32::MIN_POSITIVE {
        return None;
    }
    let s = origin - a;
    let q = s.cross(edge_b);
    let along_b = s.dot(h) / det;
    let along_c = direction.dot(q) / det;
    Some((
        edge_c.dot(q) / det,
        [1. - along_b - along_c, along_b, along_c],
    ))
}

/// Weights clamped into the triangle and summing to one.
#[inline(always)]
fn inside(raw: [f32; 3]) -> [f32; 3] {
    let raw = raw.map(|w| w.max(0.));
    let sum = raw.iter().sum::<f32>().max(f32::MIN_POSITIVE);
    raw.map(|w| w / sum)
}

/// A lit colour: `base` channels times the light, rounded.
#[inline(always)]
fn shaded(base: Vec3, lit: f32) -> Bgr {
    let shaded = base * lit + 0.5;
    [shaded.x as u8, shaded.y as u8, shaded.z as u8]
}

struct Surface<'a> {
    mesh: &'a Mesh,
    /// The chunk's first triangle.
    first: usize,
    projector: Projector,
    light: Light,
    shading: Shading,
    textures: &'a [TextureDraw],
}

impl Surface<'_> {
    /// The colour of `triangle` at the centre of pixel `x, y`, from where
    /// the ray through it meets the triangle.
    fn color(&self, paint: &Paint, triangle: usize, pixel: Vec2) -> Bgr {
        let p = &self.projector;
        let corners = self.mesh.triangles()[self.first + triangle];
        let local = corners.map(|corner| self.mesh.positions()[corner as usize]);
        let camera = local.map(|at| to_camera(p, at));
        let weights =
            ray_hit(pixel_ray(p, pixel), camera).map_or([1. / 3.; 3], |(_, raw)| inside(raw));
        let at = (0..3).fold(Vec3::ZERO, |sum, k| sum + local[k] * weights[k]);
        let mut base = paint.blend(corners, weights, at);
        if !self.textures.is_empty() {
            let uvs = self.mesh.uvs().unwrap_or(&[]);
            let mix = |w: [f32; 3]| {
                let uv = |k: usize| uvs.get(corners[k] as usize).copied().unwrap_or_default();
                let sum = (0..3).fold(Vec2::ZERO, |sum, k| sum + uv(k) * w[k]);
                (sum, (0..3).fold(Vec3::ZERO, |sum, k| sum + local[k] * w[k]))
            };
            let here = mix(weights);
            // How far the UV moves to the next pixel each way, on the
            // triangle's plane, as the GPU's derivatives see it.
            let across = [Vec2::X, Vec2::Y].map(|step| {
                let (mesh, local) =
                    ray_hit(pixel_ray(p, pixel + step), camera).map_or(here, |(_, raw)| mix(raw));
                (mesh - here.0, local - here.1)
            });
            let rgb = texture::blend(base.zyx(), self.textures, here, across);
            base = rgb.zyx();
        }
        let lit = match self.shading {
            Shading::Unlit => 1.,
            Shading::Flat => self
                .light
                .of((local[1] - local[0]).cross(local[2] - local[0])),
            Shading::Smooth => {
                let normals = self.mesh.normals();
                let normal = (0..3).fold(Vec3::ZERO, |sum, k| {
                    sum + normals[corners[k] as usize] * weights[k]
                });
                self.light.of(normal)
            }
        };
        shaded(base, lit)
    }
}

/// Glyphs as the shading pass sees them: each pixel's glyph is placed again
/// and the ray through the pixel finds the nearest of its triangles.
struct GlyphSurface<'a> {
    job: GlyphJob<'a>,
    light: Light,
    shading: Shading,
}

/// The triangle a pixel's ray meets best so far: its key, its corners'
/// offsets and normals, and the ray's weights.
type Nearest = ((bool, f32), [(Vec3, Vec3); 3], [f32; 3]);

/// Ray weights within this of a triangle's edge count as on it.
const ON_EDGE: f32 = 1e-3;

/// The glyph a shading thread placed last, as neighbouring pixels mostly
/// show the same one: its shader and slot, and each corner's offset,
/// camera position and normal.
#[derive(Default)]
struct Placed {
    key: Option<(usize, usize)>,
    corners: Vec<(Vec3, Vec3, Vec3)>,
}

impl GlyphSurface<'_> {
    fn color(
        &self,
        paint: &Paint,
        (shader, slot): (usize, usize),
        pixel: Vec2,
        placed: &mut Placed,
    ) -> Bgr {
        let job = &self.job;
        let p = &job.projector;
        if placed.key != Some((shader, slot)) {
            placed.key = Some((shader, slot));
            placed.corners.clear();
            let at = (job.positions[slot], job.vectors[slot]);
            if let Some(glyph) = Instance::new(&job.draw, p, job.eye, at.0, at.1) {
                placed.corners.extend(job.template.iter().map(|corner| {
                    let (local, normal) = glyph.place(corner);
                    (local, to_camera(p, local), normal)
                }));
            }
        }
        let ray = pixel_ray(p, pixel);
        let mut best: Option<Nearest> = None;
        for triangle in placed.corners.chunks_exact(3) {
            let camera = [triangle[0].1, triangle[1].1, triangle[2].1];
            let placed = [0, 1, 2].map(|k| (triangle[k].0, triangle[k].2));
            let Some((along, raw)) = ray_hit(ray, camera) else {
                continue;
            };
            let outside = raw.iter().fold(0_f32, |most, w| most.max(-w));
            let key = if outside <= ON_EDGE {
                (false, along)
            } else {
                (true, outside)
            };
            if best.as_ref().is_none_or(|(known, ..)| key < *known) {
                best = Some((key, placed, raw));
            }
        }
        let Some((_, placed, raw)) = best else {
            return bgr(NO_COLOR);
        };
        let weights = inside(raw);
        let blend =
            |of: &dyn Fn(usize) -> Vec3| (0..3).fold(Vec3::ZERO, |sum, k| sum + of(k) * weights[k]);
        let at = blend(&|k| placed[k].0);
        let lit = match self.shading {
            Shading::Unlit => 1.,
            Shading::Flat => {
                (self.light).of((placed[1].0 - placed[0].0).cross(placed[2].0 - placed[0].0))
            }
            Shading::Smooth => self.light.of(blend(&|k| placed[k].1)),
        };
        shaded(paint.at_glyph(slot, at), lit)
    }
}

enum Surfaced<'a> {
    Mesh(Surface<'a>),
    Glyphs(GlyphSurface<'a>),
    Slice(SliceJob<'a>),
}

struct Shader<'a> {
    span: Span,
    paint: Paint<'a>,
    surface: Option<Surfaced<'a>>,
    opacity: f32,
}

/// `log2` of a positive float from its bits, within 0.01.
#[inline(always)]
fn fast_log2(value: f32) -> f32 {
    let bits = value.to_bits();
    let exponent = (bits >> 23) as f32 - 127.;
    let mantissa = (bits & 0x7f_ffff) as f32 * (1. / 8_388_608.);
    exponent + mantissa + 0.346_607 * mantissa * (1. - mantissa)
}

pub(crate) struct Dome {
    pub(crate) offsets: [(i32, i32); 8],
    pub(crate) gain: f32,
    /// Ids below this are points. Meshes and lines get the ids above, and
    /// neither take shade nor cast it.
    lit_below: u32,
    /// An orthographic view compares depths directly, at this scale.
    pub(crate) linear: Option<f32>,
}

impl Dome {
    pub(crate) fn new(settings: EyeDome, scale: f32, view: &FrameView, lit_below: u32) -> Self {
        let radius = (settings.radius * scale).max(1.);
        Self {
            offsets: DOME_NEIGHBOURS
                .map(|(x, y)| ((x * radius).round() as i32, (y * radius).round() as i32)),
            gain: settings.strength * DOME_GAIN / DOME_NEIGHBOURS.len() as f32,
            lit_below,
            linear: (!view.projector.is_perspective())
                .then(|| 1. / (view.focus * std::f32::consts::LN_2)),
        }
    }

    #[inline(always)]
    fn term(&self, depth: f32) -> f32 {
        match self.linear {
            Some(scale) => depth * scale,
            None => fast_log2(depth),
        }
    }

    /// How much of its colour the pixel keeps.
    #[inline(always)]
    fn light(&self, picks: &PickBuffer, x: i32, y: i32, depth: f32) -> f32 {
        let (width, height) = (picks.width() as i32, picks.height() as i32);
        let own = self.term(depth);
        let mut behind = 0.;
        for (dx, dy) in self.offsets {
            let (x, y) = (x + dx, y + dy);
            if x < 0 || y < 0 || x >= width || y >= height {
                continue;
            }
            match picks.cell((x + y * width) as usize) {
                Some((depth, id)) if id < self.lit_below => {
                    behind += (own - self.term(depth)).max(0.);
                }
                _ => {}
            }
        }
        (-behind * self.gain).exp()
    }
}

#[derive(Clone, Copy)]
enum Work {
    /// A points job and the first point to take.
    Points(usize, usize),
    /// A mesh job and the first triangle to take.
    Triangles(usize, usize),
    /// A glyph job and the first glyph to take.
    Glyphs(usize, usize),
    /// A slice.
    Slice(usize),
}

/// A frame's layers, resolved for drawing. Every thread resolves its own.
struct Pass<'a> {
    points: Vec<PointJob<'a>>,
    lines: Vec<LineJob<'a>>,
    meshes: Vec<MeshJob<'a>>,
    glyphs: Vec<GlyphJob<'a>>,
    slices: Vec<SliceJob<'a>>,
    marches: Vec<MarchJob<'a>>,
    shaders: Vec<Shader<'a>>,
    work: Vec<Work>,
    /// Work and lines of see-through layers, drawn after the rest.
    glass_work: Vec<Work>,
    glass_lines: Vec<LineJob<'a>>,
    /// The frame's depth range, which blend weights are normalised over.
    depths: [f32; 2],
    background: Bgr,
    alpha: u8,
    dome: Option<Dome>,
    splats: Vec<Splat>,
    selected: &'a [u32],
    tint: Bgr,
    outline: Bgr,
    reach: i32,
}

impl<'a> Pass<'a> {
    fn new(request: &'a RenderRequest) -> Self {
        let view = FrameView::new(request);
        let list = &*request.list;
        let basis = list.view.camera.basis();
        let (mut points, mut lines, mut meshes, mut shaders) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (mut glyphs, mut slices, mut marches) = (Vec::new(), Vec::new(), Vec::new());
        for (item, span) in list.items.iter().zip(&list.spans) {
            let projector = view.placed(item);
            let paint = Paint::of(item, view.eye_z);
            let (base, opacity) = (span.base, item.style.opacity);
            let cuts = item_cuts(list, item);
            let mut surface = None;
            match &item.geometry {
                Geometry::Points(cloud) => points.push(PointJob {
                    positions: &cloud.chunks()[item.chunk].positions()[..item.count],
                    base,
                    splat: Splat::new(item.style.size),
                    projector,
                    opacity,
                    cuts,
                }),
                Geometry::Lines(set) => {
                    let first = item.chunk * CHUNK_SEGMENTS;
                    let range = first..first + item.count;
                    lines.push(LineJob {
                        segments: &set.segments()[range.clone()],
                        marks: &set.shared_marks()[range],
                        base,
                        size: item.style.size,
                        line: item.style.line,
                        projector,
                        opacity,
                        cuts,
                    });
                }
                Geometry::Mesh(_) | Geometry::Solid(_) => {
                    let mesh = item.geometry.surface().expect("a surface");
                    let first = item.chunk * CHUNK_TRIANGLES;
                    meshes.push(MeshJob {
                        mesh,
                        first,
                        count: item.count,
                        base,
                        projector,
                        opacity,
                        cuts,
                    });
                    surface = Some(Surfaced::Mesh(Surface {
                        mesh,
                        first,
                        projector,
                        light: Light {
                            axes: normal_axes(item.eye_relative, basis),
                            lighting: request.settings.lighting,
                        },
                        shading: item.style.shading,
                        textures: &item.style.textures,
                    }));
                }
                Geometry::Glyphs(set) => {
                    let chunk = &set.points().chunks()[item.chunk];
                    let job = GlyphJob {
                        positions: &chunk.positions()[..item.count],
                        vectors: chunk.vectors().unwrap_or_default(),
                        base,
                        draw: item.style.glyph,
                        template: template(item.style.glyph.shape),
                        eye: local_eye(item.eye_relative, basis[2], projector.perspective),
                        projector,
                        opacity,
                        cuts,
                    };
                    surface = Some(Surfaced::Glyphs(GlyphSurface {
                        job: job.clone(),
                        light: Light {
                            axes: normal_axes(item.eye_relative, basis),
                            lighting: request.settings.lighting,
                        },
                        shading: item.style.shading,
                    }));
                    glyphs.push(job);
                }
                Geometry::Volume(volume) => {
                    let draw = &item.style.volume;
                    let job = |polygon| SliceJob {
                        polygon,
                        level: LevelView::at(volume, draw.level).0,
                        base,
                        projector,
                        opacity,
                        cuts,
                    };
                    match draw.mode {
                        VolumeMode::Slice if draw.polygon.len() >= 3 => {
                            slices.push(job(&draw.polygon));
                            surface = Some(Surfaced::Slice(job(&draw.polygon)));
                        }
                        VolumeMode::March => {
                            if let Coloring::Attribute { table, range, .. } = &item.style.color {
                                let (inverse, shift) = offsets_of(&projector);
                                marches.push(MarchJob {
                                    march: March::new(volume, draw, table, *range),
                                    projector,
                                    inverse,
                                    shift,
                                    extent: volume.extent(),
                                    factor: draw.factor.max(1) as usize,
                                    cuts,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            shaders.push(Shader {
                span: *span,
                paint,
                surface,
                opacity,
            });
        }
        let point_work = points.iter().enumerate().flat_map(|(job, points)| {
            let starts = (0..points.positions.len()).step_by(CHUNK);
            starts.map(move |start| Work::Points(job, start))
        });
        let mesh_work = meshes.iter().enumerate().flat_map(|(job, mesh)| {
            let starts = (0..mesh.count).step_by(TRIANGLES);
            starts.map(move |start| Work::Triangles(job, start))
        });
        let glyph_work = glyphs.iter().enumerate().flat_map(|(job, glyphs)| {
            let starts = (0..glyphs.positions.len()).step_by(GLYPHS);
            starts.map(move |start| Work::Glyphs(job, start))
        });
        let slice_work = (0..slices.len()).map(Work::Slice);
        let see_through = |work: &Work| match *work {
            Work::Points(job, _) => points[job].opacity < 1.,
            Work::Triangles(job, _) => meshes[job].opacity < 1.,
            Work::Glyphs(job, _) => glyphs[job].opacity < 1.,
            Work::Slice(job) => slices[job].opacity < 1.,
        };
        let (glass_work, work): (Vec<Work>, Vec<Work>) =
            (point_work.chain(mesh_work).chain(glyph_work))
                .chain(slice_work)
                .partition(see_through);
        let (glass_lines, lines): (Vec<LineJob>, Vec<LineJob>) =
            lines.into_iter().partition(|job| job.opacity < 1.);
        Self {
            work,
            glass_work,
            glass_lines,
            depths: [view.depth_low, view.depth_span],
            points,
            lines,
            meshes,
            glyphs,
            slices,
            marches,
            shaders,
            background: bgr(request.settings.background),
            alpha: if request.settings.transparent {
                0
            } else {
                u8::MAX
            },
            splats: splats(),
            selected: &list.selected,
            tint: bgr(request.settings.highlight.tint),
            outline: bgr(request.settings.highlight.outline),
            reach: request.settings.highlight.reach(list.view.scale),
            dome: request
                .settings
                .eye_dome
                .map(|settings| Dome::new(settings, list.view.scale, &view, list.lit_below)),
        }
    }
}

impl Pass<'_> {
    /// The colour of element `id` drawn at `cell` and `depth`: shaded again
    /// from its surface, or its paint, lit by the dome below `lit_below`.
    #[inline(always)]
    fn color_of(
        &self,
        picks: &PickBuffer,
        cell: usize,
        (depth, id): (f32, u32),
        current: &mut usize,
        placed: &mut Placed,
    ) -> Bgr {
        let (pass, shaders, width) = (self, &self.shaders, picks.width());
        let current = &mut *current;

        if id.wrapping_sub(shaders[*current].span.base) >= shaders[*current].span.len {
            *current = shaders
                .iter()
                .position(|shader| id.wrapping_sub(shader.span.base) < shader.span.len)
                .unwrap_or(*current);
        }
        let shader = &shaders[*current];
        let index = (id - shader.span.base) as usize;
        let (x, y) = ((cell % width) as i32, (cell / width) as i32);
        let centre = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
        match &shader.surface {
            Some(Surfaced::Mesh(surface)) => {
                return surface.color(&shader.paint, index, centre);
            }
            Some(Surfaced::Glyphs(surface)) => {
                let at = (*current, index);
                return surface.color(&shader.paint, at, centre, placed);
            }
            Some(Surfaced::Slice(slice)) => {
                return shader.paint.of_value(slice.sample(centre));
            }
            None => {}
        }
        let color = shader.paint.color(index);
        match &pass.dome {
            Some(dome) if id < dome.lit_below => {
                let light = dome.light(picks, x, y, depth);
                color.map(|channel| (f32::from(channel) * light + 0.5) as u8)
            }
            _ => color,
        }
    }

    /// `color` under the see-through fragments of a cell nearer than the
    /// key `under`, blended by weight in any order: the sum of weighted
    /// colours over the sum of weights, over what shows through all of them.
    #[inline(always)]
    fn glazed(
        &self,
        under: u64,
        fragments: &[(u32, u64)],
        [b, g, r]: Bgr,
        alpha: u8,
        shade: &mut impl FnMut(u64) -> Bgr,
    ) -> (Bgr, u8) {
        let (mut sum, mut weights, mut reveal) = (Vec3::ZERO, 0_f32, 1_f32);
        for &(_, key) in fragments.iter().filter(|(_, key)| *key < under) {
            let (depth, id) = PickBuffer::unkey(key);
            let Some(shader) = self
                .shaders
                .iter()
                .find(|s| id.wrapping_sub(s.span.base) < s.span.len)
            else {
                continue;
            };
            let a = shader.opacity;
            let w = blend_weight(a, depth, self.depths);
            let [fb, fg, fr] = shade(key);
            sum += Vec3::new(fr.into(), fg.into(), fb.into()) / 255. * w;
            weights += w;
            reveal *= 1. - a;
        }
        if weights <= 0. {
            return ([b, g, r], alpha);
        }
        let mean = sum / weights * 255.;
        let mix = |own: u8, glass: f32| {
            (f32::from(own) * reveal + glass * (1. - reveal) + 0.5).min(255.) as u8
        };
        let alpha = (255. - (255. - f32::from(alpha)) * reveal + 0.5) as u8;
        ([mix(b, mean.z), mix(g, mean.y), mix(r, mean.x)], alpha)
    }

    /// A pixel's colour with the selection's tint or outline.
    #[inline(always)]
    fn highlighted(&self, picks: &PickBuffer, cell: usize, color: Bgr, alpha: u8) -> (Bgr, u8) {
        if self.selected.is_empty() {
            return (color, alpha);
        }
        let (width, height) = (picks.width() as i32, picks.height() as i32);
        let (x, y) = ((cell as i32) % width, (cell as i32) / width);
        let chosen = |x: i32, y: i32| {
            (0..width).contains(&x)
                && (0..height).contains(&y)
                && picks
                    .cell((x + y * width) as usize)
                    .is_some_and(|(_, id)| chosen(self.selected, id))
        };
        if chosen(x, y) {
            let mut mixed = color;
            for (channel, tint) in mixed.iter_mut().zip(self.tint) {
                *channel = Highlight::mix(*channel, tint);
            }
            return (mixed, alpha);
        }
        let near = (1..=self.reach)
            .any(|d| chosen(x + d, y) || chosen(x - d, y) || chosen(x, y + d) || chosen(x, y - d));
        if near {
            (self.outline, u8::MAX)
        } else {
            (color, alpha)
        }
    }
}

/// What the threads of one frame share.
struct Job {
    request: RenderRequest,
    cancel: Cancel,
    picks: PickBuffer,
    /// The nearest and every fragment of see-through layers, then those
    /// fragments by cell.
    glass: PickBuffer,
    fragments: OnceLock<Vec<(u32, u64)>>,
    /// Samples a side of each pixel of `bgra`.
    factor: usize,
    bgra: Mutex<Vec<u8>>,
    /// The next unit of work, of see-through work and the next band of
    /// rows to take.
    chunk: AtomicUsize,
    glass_chunk: AtomicUsize,
    band: AtomicUsize,
    splatted: Barrier,
    outlined: Barrier,
    glazed: Barrier,
    sorted: Barrier,
    shaded: Barrier,
    drawn: AtomicUsize,
    splatting: Instant,
    points_ms: OnceLock<f32>,
}

impl Job {
    /// One thread's share: all draw points and triangles, one of them draws
    /// the lines while the rest wait, then all shade.
    /// See-through layers are drawn after the rest into their own buffer,
    /// which keeps every fragment; the shading blends those in front, and
    /// their nearest are picked where they are nearer than the rest.
    fn work(&self) {
        let pass = Pass::new(&self.request);
        let drawn = self.splat(&pass, &pass.work, &self.chunk, &self.picks);
        self.drawn.fetch_add(drawn, Ordering::Relaxed);
        if self.splatted.wait().is_leader() {
            self.points_ms.get_or_init(|| elapsed_ms(self.splatting));
            for job in &pass.lines {
                draw_lines(job, &pass.splats, &self.picks);
            }
        }
        self.outlined.wait();
        let glassy = !pass.glass_work.is_empty() || !pass.glass_lines.is_empty();
        if glassy {
            let drawn = self.splat(&pass, &pass.glass_work, &self.glass_chunk, &self.glass);
            self.drawn.fetch_add(drawn, Ordering::Relaxed);
            if self.glazed.wait().is_leader() {
                for job in &pass.glass_lines {
                    draw_lines(job, &pass.splats, &self.glass);
                }
                let log = self.glass.log().map(|log| log.sorted());
                self.fragments.get_or_init(|| log.unwrap_or_default());
            }
            self.sorted.wait();
        }
        if !self.cancel.is_cancelled() {
            self.shade(&pass);
        }
        if glassy && self.shaded.wait().is_leader() {
            for cell in 0..self.picks.width() * self.picks.height() {
                self.picks.write(cell, self.glass.raw(cell));
            }
        }
    }

    /// Takes `work` until none is left, and returns how many points landed
    /// in the frame.
    fn splat(&self, pass: &Pass, work: &[Work], chunk: &AtomicUsize, picks: &PickBuffer) -> usize {
        let mut drawn = 0;
        while !self.cancel.is_cancelled() {
            let next = chunk.fetch_add(1, Ordering::Relaxed);
            match work.get(next) {
                None => break,
                Some(&Work::Triangles(job, start)) => {
                    draw_triangles(&pass.meshes[job], start, picks);
                }
                Some(&Work::Glyphs(job, start)) => {
                    draw_glyphs(&pass.glyphs[job], start, picks);
                }
                Some(&Work::Slice(job)) => draw_slice(&pass.slices[job], picks),
                Some(&Work::Points(job, start)) => {
                    let job = &pass.points[job];
                    let end = (start + CHUNK).min(job.positions.len());
                    for index in start..end {
                        if !job.cuts.keeps(job.positions[index]) {
                            continue;
                        }
                        if let Some(pixel) = job.projector.project(job.positions[index]) {
                            let key = PickBuffer::key(pixel.z, job.base + index as u32);
                            drawn += usize::from(job.splat.stamp(picks, pixel.x, pixel.y, key));
                        }
                    }
                }
            }
        }
        drawn
    }

    /// Takes bands of rows until none are left, and colours their pixels.
    fn shade(&self, pass: &Pass) {
        let picks = &self.picks;
        let (width, cells) = (picks.width(), picks.width() * picks.height());
        let mut rows = vec![0; width * BAND * 4];
        let mut current = 0;
        let mut placed = Placed::default();
        let mut marched: Vec<Vec<(f32, Marched)>> =
            pass.marches.iter().map(|_| Vec::new()).collect();
        let mut order = Vec::with_capacity(pass.marches.len());
        loop {
            let first = self.band.fetch_add(1, Ordering::Relaxed) * BAND * width;
            let band = first..(first + BAND * width).min(cells);
            if band.is_empty() {
                break;
            }
            let rows = &mut rows[..band.len() * 4];
            let top = first / width;
            let glass = self
                .fragments
                .get()
                .filter(|fragments| !fragments.is_empty());
            let mut next = glass.map_or(0, |f| f.partition_point(|&(at, _)| (at as usize) < first));
            for (job, marched) in pass.marches.iter().zip(&mut marched) {
                let f = job.factor;
                let across = width.div_ceil(f);
                marched.clear();
                for block in (0..band.len().div_ceil(width).div_ceil(f) * across)
                    .map(|k| [k % across, top / f + k / across])
                {
                    marched.push(job.run(picks, block));
                }
            }
            for (cell, pixel) in band.zip(rows.chunks_exact_mut(4)) {
                let alpha = if picks.cell(cell).is_some() {
                    u8::MAX
                } else {
                    pass.alpha
                };
                let color = picks.cell(cell).map_or(pass.background, |(depth, id)| {
                    pass.color_of(picks, cell, (depth, id), &mut current, &mut placed)
                });
                let (mut color, mut alpha) = pass.highlighted(picks, cell, color, alpha);
                if let Some(fragments) = glass {
                    while fragments
                        .get(next)
                        .is_some_and(|&(at, _)| (at as usize) < cell)
                    {
                        next += 1;
                    }
                    let end =
                        next + fragments[next..].partition_point(|&(at, _)| at as usize == cell);
                    let over = &fragments[next..end];
                    if !over.is_empty() {
                        let mut shade = |key| {
                            pass.color_of(
                                picks,
                                cell,
                                PickBuffer::unkey(key),
                                &mut current,
                                &mut placed,
                            )
                        };
                        (color, alpha) =
                            pass.glazed(picks.raw(cell), over, color, alpha, &mut shade);
                    }
                    next = end;
                }
                // Nearest first, ties in the order planned; the farthest
                // is composited first.
                order.clear();
                for (job, marched) in pass.marches.iter().zip(&marched) {
                    let f = job.factor;
                    let block = (cell % width) / f + (cell / width - top) / f * width.div_ceil(f);
                    order.push(marched[block]);
                }
                order.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (_, marched) in order.iter().rev() {
                    (color, alpha) = composite(marched, color, alpha);
                }
                pixel.copy_from_slice(&[color[0], color[1], color[2], alpha]);
            }
            let mut bgra = self.bgra.lock().unwrap_or_else(PoisonError::into_inner);
            let f = self.factor;
            let out = &mut bgra[first / (f * f) * 4..][..rows.len() / (f * f)];
            downsample(rows, width, f, out);
        }
    }
}

/// Each `factor`-a-side block of straight-alpha `fine` rows, `width`
/// wide, as one pixel of `out`: the mean, its colour weighted by alpha.
fn downsample(fine: &[u8], width: usize, factor: usize, out: &mut [u8]) {
    if factor == 1 {
        out.copy_from_slice(fine);
        return;
    }
    let (across, samples) = (width / factor, (factor * factor) as u32);
    for (at, pixel) in out.chunks_exact_mut(4).enumerate() {
        let (x, y) = (at % across * factor, at / across * factor);
        let (mut weighted, mut plain, mut alpha) = ([0_u32; 3], [0_u32; 3], 0);
        for row in y..y + factor {
            for sample in fine[(row * width + x) * 4..][..factor * 4].chunks_exact(4) {
                let a = u32::from(sample[3]);
                for channel in 0..3 {
                    weighted[channel] += u32::from(sample[channel]) * a;
                    plain[channel] += u32::from(sample[channel]);
                }
                alpha += a;
            }
        }
        for channel in 0..3 {
            pixel[channel] = match alpha {
                0 => (plain[channel] + samples / 2) / samples,
                _ => (weighted[channel] + alpha / 2) / alpha,
            } as u8;
        }
        pixel[3] = ((alpha + samples / 2) / samples) as u8;
    }
}

/// A march's premultiplied colour over a pixel's: `C + (1 - A) * under`.
#[inline(always)]
fn composite(marched: &Marched, [b, g, r]: Bgr, alpha: u8) -> (Bgr, u8) {
    if marched.alpha <= 0. {
        return ([b, g, r], alpha);
    }
    let keep = 1. - marched.alpha;
    let over = |march: f32, under: u8| (march + keep * f32::from(under) + 0.5).min(255.) as u8;
    let c = marched.color;
    let alpha = over(marched.alpha * 255., alpha);
    ([over(c.z, b), over(c.y, g), over(c.x, r)], alpha)
}

/// A triangle corner in camera space with its value for each cut plane.
#[derive(Clone, Copy)]
struct Corner {
    at: Vec3,
    cuts: [f32; MAX_PLANES],
}

impl Corner {
    fn lerp(self, to: Self, along: f32) -> Self {
        Self {
            at: self.at + (to.at - self.at) * along,
            cuts: std::array::from_fn(|i| self.cuts[i] + (to.cuts[i] - self.cuts[i]) * along),
        }
    }
}

/// The part of a triangle in front of the near plane, as up to four
/// corners.
fn clip_near(corners: [Corner; 3], near: f32) -> ([Corner; 4], usize) {
    let mut out = [corners[0]; 4];
    let mut count = 0;
    for k in 0..3 {
        let (from, to) = (corners[k], corners[(k + 1) % 3]);
        let (inside, next_inside) = (from.at.z >= near, to.at.z >= near);
        if inside {
            out[count] = from;
            count += 1;
        }
        if inside != next_inside {
            out[count] = from.lerp(to, (near - from.at.z) / (to.at.z - from.at.z));
            count += 1;
        }
    }
    (out, count)
}

/// Whether an edge from `a` to `b` owns the pixels exactly on it: the top
/// and left edges of a triangle wound as [`raster`] winds them.
#[inline(always)]
fn owns_edge(a: Vec2, b: Vec2) -> bool {
    (a.y == b.y && b.x > a.x) || b.y < a.y
}

#[inline(always)]
fn edge(a: Vec2, b: Vec2, p: Vec2) -> f32 {
    (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
}

/// Fills a triangle given in camera space, writing depth and `id` where
/// its pixel centres fall and the cuts keep it, with the top-left rule GPUs
/// use.
fn raster(
    corners: [Corner; 3],
    projector: &Projector,
    id: u32,
    picks: &PickBuffer,
    cuts: &LocalCuts,
    covers: &impl Fn(Vec2) -> bool,
) {
    let screen = corners.map(|corner| {
        let pixel = projector.screen_of(corner.at);
        (pixel * SUBPIXEL).round() / SUBPIXEL
    });
    let [a, mut b, mut c] = screen;
    let warp = |z: f32| if projector.perspective { z.recip() } else { z };
    let [mut ca, mut cb, mut cc] = corners;
    let mut area = edge(a, b, c);
    if area < 0. {
        (b, c, cb, cc) = (c, b, cc, cb);
        area = -area;
    }
    if area.is_nan() || area <= 0. {
        return;
    }
    let (width, height) = (picks.width() as i32, picks.height() as i32);
    let low = a.min(b).min(c).floor().max(Vec2::ZERO);
    let high = a
        .max(b)
        .max(c)
        .ceil()
        .min(Vec2::new(width as f32, height as f32));
    if low.x >= high.x || low.y >= high.y {
        return;
    }
    let owned = [owns_edge(b, c), owns_edge(c, a), owns_edge(a, b)];
    let inside = |w: f32, owns: bool| w > 0. || (w == 0. && owns);
    // Depth, and each cut's value over depth in perspective, are linear
    // across the screen.
    for corner in [&mut ca, &mut cb, &mut cc]
        .into_iter()
        .filter(|_| cuts.count > 0)
    {
        let scale = if projector.perspective {
            corner.at.z.recip()
        } else {
            1.
        } / area;
        corner.cuts = corner.cuts.map(|value| value * scale);
    }
    let (da, db, dc) = (
        warp(ca.at.z) / area,
        warp(cb.at.z) / area,
        warp(cc.at.z) / area,
    );
    for row in low.y as i32..high.y as i32 {
        for column in low.x as i32..high.x as i32 {
            let p = Vec2::new(column as f32 + 0.5, row as f32 + 0.5);
            let w = [edge(b, c, p), edge(c, a, p), edge(a, b, p)];
            if !(0..3).all(|k| inside(w[k], owned[k])) {
                continue;
            }
            let kept = cuts.count == 0
                || cuts.keeps_by(|i| w[0] * ca.cuts[i] + w[1] * cb.cuts[i] + w[2] * cc.cuts[i]);
            if !kept || !covers(p) {
                continue;
            }
            let depth = warp(w[0] * da + w[1] * db + w[2] * dc);
            let cell = column as usize + row as usize * width as usize;
            picks.write(cell, PickBuffer::key(depth, id));
        }
    }
}

/// Fills a triangle given in an item's offsets, clipped by the near plane.
#[inline(always)]
fn fill(
    local: [Vec3; 3],
    id: u32,
    projector: &Projector,
    cuts: &LocalCuts,
    picks: &PickBuffer,
    covers: &impl Fn(Vec2) -> bool,
) {
    let (planes, cut) = (&cuts.planes, cuts.count);
    let corners = local.map(|local| {
        let value = |i: usize| planes[i].truncate().dot(local) + planes[i].w;
        Corner {
            at: to_camera(projector, local),
            cuts: std::array::from_fn(|i| if i < cut { value(i) } else { 0. }),
        }
    });
    if !projector.perspective {
        raster(corners, projector, id, picks, cuts, covers);
        return;
    }
    let (clipped, count) = clip_near(corners, projector.near);
    for k in 1..count.saturating_sub(1) {
        let part = [clipped[0], clipped[k], clipped[k + 1]];
        raster(part, projector, id, picks, cuts, covers);
    }
}

fn draw_triangles(job: &MeshJob, start: usize, picks: &PickBuffer) {
    let (positions, triangles) = (job.mesh.positions(), job.mesh.triangles());
    let end = (start + TRIANGLES).min(job.count);
    let chunk = &triangles[job.first..job.first + job.count];
    for (index, triangle) in chunk[start..end].iter().enumerate() {
        let id = job.base + (start + index) as u32;
        let local = triangle.map(|corner| positions[corner as usize]);
        fill(local, id, &job.projector, &job.cuts, picks, &|_| true);
    }
}

/// Fills a slice where the volume has a value.
fn draw_slice(job: &SliceJob, picks: &PickBuffer) {
    let covers = |pixel: Vec2| job.sample(pixel).is_finite();
    for triangle in job.polygon.chunks_exact(3) {
        let local = [triangle[0], triangle[1], triangle[2]];
        fill(local, job.base, &job.projector, &job.cuts, picks, &covers);
    }
}

fn draw_glyphs(job: &GlyphJob, start: usize, picks: &PickBuffer) {
    let end = (start + GLYPHS).min(job.positions.len());
    for slot in start..end {
        let at = (job.positions[slot], job.vectors[slot]);
        let Some(glyph) = Instance::new(&job.draw, &job.projector, job.eye, at.0, at.1) else {
            continue;
        };
        let id = job.base + slot as u32;
        for triangle in job.template.chunks_exact(3) {
            let local = [0, 1, 2].map(|k| glyph.place(&triangle[k]).0);
            fill(local, id, &job.projector, &job.cuts, picks, &|_| true);
        }
    }
}

/// The part of `0..=1` along a segment that lies inside the frame, grown by
/// `margin`.
fn clip_to_frame(from: Vec2, to: Vec2, size: Vec2, margin: f32) -> Option<(f32, f32)> {
    let (mut enter, mut leave) = (0_f32, 1_f32);
    let delta = to - from;
    for axis in 0..2 {
        let (low, high) = (-margin - from[axis], size[axis] + margin - from[axis]);
        if delta[axis] == 0. {
            if low > 0. || high < 0. {
                return None;
            }
            continue;
        }
        let (a, b) = (low / delta[axis], high / delta[axis]);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    (enter <= leave).then_some((enter, leave))
}

/// A segment as drawn: projected, pulled in front of the near plane and
/// clipped to the frame grown by `margin`. Along the screen its depth, its
/// place along the segment and its distance in pixels from the polyline's
/// start interpolate linearly, each in the form stored here.
pub(crate) struct ScreenSegment {
    pub(crate) from: Vec2,
    pub(crate) to: Vec2,
    /// [`warp`](Self::warp)ed depths.
    pub(crate) depths: [f32; 2],
    /// The place along the segment, `0..=1`, times the warped depth in
    /// perspective.
    pub(crate) places: [f32; 2],
    /// Pixels from the start of the polyline, for dashes in pixels.
    pub(crate) pixels: [f32; 2],
    /// Whether each end is the segment's own, neither pulled nor clipped.
    pub(crate) whole: [bool; 2],
}

impl ScreenSegment {
    pub(crate) fn new(
        [a, b]: [Vec3; 2],
        along: f32,
        projector: &Projector,
        size: Vec2,
        margin: f32,
    ) -> Option<Self> {
        let near = projector.near * 1.001;
        let (depth_a, depth_b) = (projector.depth(a), projector.depth(b));
        if depth_a.is_nan() || depth_b.is_nan() || (depth_a < near && depth_b < near) {
            return None;
        }
        // A pulled end is placed at the near depth itself: recomputing it
        // from the moved point could round it behind a tiny near plane.
        let pull = |from: Vec3, to: Vec3, depth: f32, other: f32| {
            if depth < near {
                let share = (near - depth) / (other - depth);
                (projector.to_pixel(from + (to - from) * share, near), share)
            } else {
                (projector.to_pixel(from, depth), 0.)
            }
        };
        let (from, pulled_a) = pull(a, b, depth_a, depth_b);
        let (to, pulled_b) = pull(b, a, depth_b, depth_a);
        let (start, end) = (Vec2::new(from.x, from.y), Vec2::new(to.x, to.y));
        let (enter, leave) = clip_to_frame(start, end, size, margin)?;
        let (near_end, far_end) = (Self::warp(projector, from.z), Self::warp(projector, to.z));
        let depth = |at: f32| near_end + (far_end - near_end) * at;
        let (place_a, place_b) = (pulled_a, 1. - pulled_b);
        let (place_a, place_b) = if projector.perspective {
            (place_a * near_end, place_b * far_end)
        } else {
            (place_a, place_b)
        };
        let place = |at: f32| place_a + (place_b - place_a) * at;
        let screen = start.distance(end);
        let world = a.distance(b) * (1. - pulled_a - pulled_b);
        let per_unit = if world > 0. { screen / world } else { 0. };
        let first = (along + pulled_a * a.distance(b)) * per_unit;
        Some(Self {
            from: start + (end - start) * enter,
            to: start + (end - start) * leave,
            depths: [depth(enter), depth(leave)],
            places: [place(enter), place(leave)],
            pixels: [first + enter * screen, first + leave * screen],
            whole: [enter == 0. && pulled_a == 0., leave == 1. && pulled_b == 0.],
        })
    }

    /// Depth is linear along the screen in an orthographic view; its
    /// reciprocal is in perspective. The warp is its own inverse.
    pub(crate) fn warp(projector: &Projector, depth: f32) -> f32 {
        if projector.is_perspective() {
            depth.recip()
        } else {
            depth
        }
    }

    /// The warped depth and place along the segment at `at` of the way.
    #[inline(always)]
    fn at(&self, projector: &Projector, at: f32) -> (f32, f32) {
        let depth = self.depths[0] + (self.depths[1] - self.depths[0]) * at;
        let place = self.places[0] + (self.places[1] - self.places[0]) * at;
        let place = if projector.perspective {
            place / depth
        } else {
            place
        };
        (depth, place)
    }
}

/// Pixels per unit of offset at `depth`.
#[inline(always)]
pub(crate) fn per_unit(projector: &Projector, depth: f32) -> f32 {
    if projector.perspective {
        projector.scale / depth
    } else {
        projector.scale
    }
}

#[inline(always)]
pub(crate) fn biased(depth: f32) -> f32 {
    depth - depth.abs() * LINE_BIAS
}

fn draw_lines(job: &LineJob, splats: &[Splat], picks: &PickBuffer) {
    let projector = &job.projector;
    let size = Vec2::new(picks.width() as f32, picks.height() as f32);
    let line = &job.line;
    let width = |depth: f32| {
        if line.world_width {
            job.size * per_unit(projector, depth)
        } else {
            job.size
        }
    };
    let dashed = line.dashes.iter().any(|length| *length > 0.);
    for (index, (&[a, b], &[along, flags])) in job.segments.iter().zip(job.marks).enumerate() {
        let along = f32::from_bits(along);
        let Some(seen) = ScreenSegment::new([a, b], along, projector, size, MAX_SPLAT as f32)
        else {
            continue;
        };
        let id = job.base + index as u32;
        let length = a.distance(b);
        let path = seen.to - seen.from;
        let steps = path.abs().max_element().ceil().max(1.);
        for step in 0..=steps as usize {
            let t = step as f32 / steps;
            let (warped, place) = seen.at(projector, t);
            let depth = ScreenSegment::warp(projector, warped);
            if !job.cuts.keeps(a + (b - a) * place) {
                continue;
            }
            if dashed {
                let distance = if line.world_dashes {
                    along + place * length
                } else {
                    seen.pixels[0] + (seen.pixels[1] - seen.pixels[0]) * t
                };
                if !dash_on(line.dashes, distance) {
                    continue;
                }
            }
            let at = seen.from + path * t;
            let key = PickBuffer::key(biased(depth), id);
            let splat = &splats[step_size(width(depth)) - 1];
            splat.stamp(picks, at.x, at.y, key);
        }
        let ends = [(0, STARTS_RUN, a), (1, ENDS_RUN, b)];
        for (end, flag, point) in ends {
            let (tip, back) = if end == 0 {
                (seen.from, seen.to)
            } else {
                (seen.to, seen.from)
            };
            let towards = (tip - back).normalize_or_zero();
            let wanted = line.arrows[end] && flags & flag != 0 && seen.whole[end];
            if !wanted || towards == Vec2::ZERO || !job.cuts.keeps(point) {
                continue;
            }
            let depth = ScreenSegment::warp(projector, seen.depths[end]);
            let scale = if line.world_width {
                per_unit(projector, depth)
            } else {
                1.
            };
            let head = line.arrow_length * scale;
            let tip = tip + towards * width(depth) * 0.5;
            let base = tip - towards * head;
            let steps = (tip - base).abs().max_element().ceil().max(1.);
            let key = PickBuffer::key(biased(depth), id);
            for step in 0..=steps as usize {
                let t = step as f32 / steps;
                let at = base + (tip - base) * t;
                let splat = &splats[step_size(head * 0.5 + (1. - head * 0.5) * t) - 1];
                splat.stamp(picks, at.x, at.y, key);
            }
        }
    }
}

/// Renders with every core unless told otherwise, and keeps its threads and
/// its pick buffer between frames.
pub struct SoftwareRenderer {
    crew: Crew,
    spare: PickBuffer,
    /// The samples of an antialiased frame, which stay here.
    fine: PickBuffer,
}

impl Default for SoftwareRenderer {
    fn default() -> Self {
        Self::with_threads(std::thread::available_parallelism().map_or(1, usize::from))
    }
}

impl SoftwareRenderer {
    pub fn with_threads(threads: usize) -> Self {
        Self {
            crew: Crew::new(threads.saturating_sub(1)),
            spare: PickBuffer::default(),
            fine: PickBuffer::default(),
        }
    }

    /// The buffer a frame of `factor` samples a side draws into.
    fn buffer(&mut self, factor: u32) -> &mut PickBuffer {
        if factor == 1 {
            &mut self.spare
        } else {
            &mut self.fine
        }
    }
}

impl Renderer for SoftwareRenderer {
    fn render(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Frame> {
        let started = Instant::now();
        let factor = request.settings.cpu_samples(&request.list);
        let fine = request.supersampled(factor);
        let (width, height) = (fine.width as usize, fine.height as usize);
        let mut picks = std::mem::take(self.buffer(factor));
        picks.reset(width, height, request.list.spans.iter().copied());
        let mut glass = PickBuffer::logging();
        if request
            .list
            .items
            .iter()
            .any(|item| item.style.opacity < 1.)
        {
            glass.reset(width, height, []);
        }
        let threads = self.crew.workers + 1;
        let factor = factor as usize;
        let job = Arc::new(Job {
            request: fine,
            cancel: cancel.clone(),
            picks,
            glass,
            fragments: OnceLock::new(),
            factor,
            bgra: Mutex::new(vec![0; width * height * 4 / (factor * factor)]),
            chunk: AtomicUsize::new(0),
            glass_chunk: AtomicUsize::new(0),
            band: AtomicUsize::new(0),
            splatted: Barrier::new(threads),
            outlined: Barrier::new(threads),
            glazed: Barrier::new(threads),
            sorted: Barrier::new(threads),
            shaded: Barrier::new(threads),
            drawn: AtomicUsize::new(0),
            splatting: Instant::now(),
            points_ms: OnceLock::new(),
        });
        let work = job.clone();
        self.crew.run(Arc::new(move || work.work()));
        let job = Arc::into_inner(job)?;
        if cancel.is_cancelled() {
            *self.buffer(factor as u32) = job.picks;
            return None;
        }
        let picks = if factor == 1 {
            job.picks
        } else {
            let mut picks = std::mem::take(&mut self.spare);
            picks.downsample(&job.picks, factor);
            self.fine = job.picks;
            picks
        };
        Some(Frame {
            width: request.width,
            height: request.height,
            bgra: job
                .bgra
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner),
            picks: Box::new(picks),
            stats: FrameStats {
                plan: request.list.stats,
                drawn: job.drawn.into_inner(),
                draw_ms: job.points_ms.into_inner().unwrap_or_default(),
                total_ms: elapsed_ms(started),
                march_share: march_share(&request.list),
                samples: factor as u32,
                ..FrameStats::default()
            },
            quality: request.list.quality.clone(),
        })
    }

    fn recycle(&mut self, picks: Box<dyn Picks>) {
        if let Ok(picks) = (picks as Box<dyn std::any::Any>).downcast::<PickBuffer>() {
            self.spare = *picks;
        }
    }

    fn backend(&self) -> RenderBackend {
        RenderBackend::Cpu(CpuReason::Forced)
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default().with(RAY_MARCH, Support::Reduced)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, Projection, StandardView, turntable};
    use crate::cloud::PointCloud;
    use crate::lines::{Dashes, LineSet, LineStyle, LineUnit, Polyline};
    use crate::plan::{CostModel, DrawList, PlanView, Planner, rested};
    use crate::render::{Antialias, RenderSettings};
    use crate::scene::{ColorBy, Layer, LayerId, MeshStyle, PointStyle, Ramp, Scene};
    use crate::section::Section;
    use glam::DVec3;
    use graphite_ui_view::{Budgets, Capabilities, LodPolicy, PlanMode};
    use std::sync::Arc;

    const BACKGROUND: Rgb = [10, 20, 30];
    const SIZE: usize = 64;

    /// Looking down from ten units above `ground`.
    fn top_down(projection: Projection, ground: DVec3) -> Camera {
        let mut camera = Camera {
            projection,
            ..Camera::default()
        };
        let (heading, elevation) = StandardView::Top.angles();
        camera.set_axes(turntable(heading, elevation));
        camera.eye = ground + DVec3::Z * 10.;
        camera.height = camera.height_at(10.);
        camera
    }

    fn draw(list: Arc<DrawList>, eye_dome: Option<EyeDome>) -> Frame {
        // These check the samples that antialiasing averages.
        let settings = RenderSettings {
            antialias: Antialias::OFF,
            ..RenderSettings::new(BACKGROUND, eye_dome)
        };
        let request = RenderRequest::new(list, settings);
        SoftwareRenderer::with_threads(3)
            .render(&request, &Cancel::default())
            .expect("not cancelled")
    }

    fn render(scene: Scene, camera: Camera, eye_dome: Option<EyeDome>) -> (Frame, Arc<DrawList>) {
        let list = rested(&scene, camera, (SIZE as u32, SIZE as u32));
        (draw(list.clone(), eye_dome), list)
    }

    /// The layer and element a pick found.
    fn found(list: &DrawList, hit: crate::render::Hit) -> (usize, usize) {
        let item = &list.items[hit.item];
        (item.layer, item.element(hit.index))
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        let at = (x + y * SIZE) * 4;
        frame.bgra[at..at + 4].try_into().unwrap()
    }

    fn uniform(name: &str, points: Vec<Vec3>, color: Rgb, size: f32) -> Layer {
        let color = ColorBy::Uniform(color);
        Layer::points(name, PointCloud::new(points), PointStyle { color, size })
    }

    #[test]
    fn selected_elements_are_tinted_and_outlined() {
        let green = [20, 180, 60];
        let mut scene = Scene::new().with(uniform(
            "row",
            vec![Vec3::ZERO, Vec3::new(3., 3., 0.)],
            green,
            1.,
        ));
        let mut selection = crate::selection::SelectionSet::new();
        selection.insert(LayerId(1), [0]);
        scene.set_selection(selection);
        let (frame, _) = render(scene, top_down(Projection::Orthographic, DVec3::ZERO), None);
        let [tint, outline] = [Highlight::default().tint, Highlight::default().outline];
        let mixed: Vec<u8> = (green.iter().zip(tint).rev())
            .map(|(c, t)| Highlight::mix(*c, t))
            .collect();
        let c = SIZE / 2;
        for (x, y, expected, case) in [
            (c, c, [mixed[0], mixed[1], mixed[2], 255], "tinted"),
            (
                c + 2,
                c,
                [outline[2], outline[1], outline[0], 255],
                "outlined",
            ),
            (
                c,
                c - 1,
                [outline[2], outline[1], outline[0], 255],
                "outlined",
            ),
            (c + 3, c, [30, 20, 10, 255], "clear"),
        ] {
            assert_eq!(pixel(&frame, x, y), expected, "{case} at {x}, {y}");
        }
    }

    #[test]
    fn splats_are_centred_discs() {
        for (diameter, expected) in [
            (0.2, vec![(0, 0, 1)]),
            (2., vec![(-1, -1, 1), (0, -1, 1)]),
            (3., vec![(-1, -1, 2), (0, -1, 2), (1, -1, 2)]),
            (4., vec![(-2, -1, 1), (-1, -2, 2), (0, -2, 2), (1, -1, 1)]),
        ] {
            assert_eq!(Splat::new(diameter).rows, expected, "diameter {diameter}");
        }
    }

    #[test]
    fn the_nearer_point_wins_in_bgra_and_in_the_pick_buffer() {
        let (red, green) = ([200, 40, 30], [20, 180, 60]);
        for projection in [Projection::Perspective, Projection::Orthographic] {
            for flipped in [false, true] {
                let (low, high) = (Vec3::new(0., 0., -1.), Vec3::new(0., 0., 2.));
                let mut layers = [
                    uniform("low", vec![Vec3::new(3., 3., 0.), low], red, 1.),
                    uniform("high", vec![high], green, 1.),
                ];
                if flipped {
                    layers.reverse();
                }
                let high_layer = usize::from(!flipped);
                let scene = layers.into_iter().fold(Scene::new(), Scene::with);
                let (frame, list) = render(scene, top_down(projection, DVec3::ZERO), None);
                let centre = SIZE / 2;
                assert_eq!(
                    pixel(&frame, centre, centre),
                    [60, 180, 20, 255],
                    "{projection:?}"
                );
                assert_eq!(pixel(&frame, 1, 1), [30, 20, 10, 255], "background");
                let hit = frame.picks.pick(centre as i32, centre as i32, 0).unwrap();
                assert_eq!(found(&list, hit), (high_layer, 0));
                assert!((hit.depth - 8.).abs() < 1e-4, "depth {}", hit.depth);
                assert_eq!(frame.stats.plan.points.elements, 3);
                assert_eq!(frame.stats.drawn, 3);
            }
        }
    }

    #[test]
    fn colour_modes_map_points_through_their_colours_ramps_and_ranges() {
        let positions = vec![Vec3::new(-2., 0., 0.), Vec3::new(2., 0., 4.)];
        let cloud = PointCloud::new(positions)
            .with_colors(vec![[1, 2, 3], [4, 5, 6]])
            .with_scalar("Intensity", vec![0., 10.]);
        let viridis = Ramp::Viridis;
        let ramp = || viridis.clone();
        let name: Arc<str> = "Intensity".into();
        let reversed = |rgb: Rgb| [rgb[2], rgb[1], rgb[0], 255];
        let attribute = |range| ColorBy::Attribute {
            name: name.clone(),
            ramp: ramp(),
            range,
        };
        let custom = Ramp::custom([(0., [250, 0, 0]), (1., [0, 0, 250])]);
        for (color, left, right) in [
            (ColorBy::Own, [1, 2, 3], [4, 5, 6]),
            (
                ColorBy::Height {
                    ramp: ramp(),
                    range: None,
                },
                viridis.color(0.),
                viridis.color(1.),
            ),
            (
                ColorBy::Height {
                    ramp: ramp(),
                    range: Some([-4., 4.]),
                },
                viridis.color(0.5),
                viridis.color(1.),
            ),
            (attribute(None), viridis.color(0.), viridis.color(1.)),
            (
                attribute(Some([5., 20.])),
                viridis.color(0.),
                viridis.color(1. / 3.),
            ),
            (
                ColorBy::Height {
                    ramp: custom.clone(),
                    range: None,
                },
                custom.color(0.),
                custom.color(1.),
            ),
        ] {
            let style = PointStyle {
                color: color.clone(),
                size: 1.,
            };
            let scene = Scene::new().with(Layer::points("cloud", cloud.clone(), style));
            let camera = top_down(Projection::Orthographic, DVec3::ZERO);
            let (frame, _) = render(scene, camera, None);
            let lit: Vec<[u8; 4]> = (0..SIZE * SIZE)
                .map(|at| pixel(&frame, at / SIZE, at % SIZE))
                .filter(|pixel| *pixel != reversed(BACKGROUND))
                .collect();
            let close = |a: [u8; 4], b: Rgb| {
                let b = reversed(b);
                (0..4).all(|channel| a[channel].abs_diff(b[channel]) <= 2)
            };
            assert_eq!(lit.len(), 2, "{color:?}");
            assert!(
                close(lit[0], left) && close(lit[1], right),
                "{color:?}: {lit:?}"
            );
        }
    }

    #[test]
    fn surfaces_are_lit_picked_clipped_and_hidden_behind_nearer_points() {
        let base = [200, 100, 50];
        let square = |z: f32| {
            let corners = [(-2., -2.), (2., -2.), (-2., 2.), (2., 2.)];
            let positions: Vec<Vec3> = corners.map(|(x, y)| Vec3::new(x, y, z)).to_vec();
            Mesh::new(positions, vec![[0, 1, 3], [0, 3, 2]])
        };
        let lit = |light: f32| base.map(|c| (f32::from(c) * light + 0.5) as u8);
        let facing = Lighting::default().headlight + Lighting::default().ambient * 0.5;
        let far = DVec3::new(500_000., 6_000_000., 100.);
        for (projection, shading, ground, expected) in [
            (
                Projection::Perspective,
                Shading::Smooth,
                DVec3::ZERO,
                lit(facing),
            ),
            (
                Projection::Orthographic,
                Shading::Flat,
                DVec3::ZERO,
                lit(facing),
            ),
            (Projection::Perspective, Shading::Unlit, DVec3::ZERO, base),
            (Projection::Perspective, Shading::Smooth, far, lit(facing)),
        ] {
            let style = MeshStyle::new(ColorBy::Uniform(base), shading);
            let surface = Layer::mesh("floor", square(0.).with_origin(ground), style);
            let marker = uniform("marker", vec![Vec3::new(1.5, 1.5, 1.)], [9, 9, 9], 3.)
                .transform(glam::DAffine3::from_translation(ground));
            let scene = Scene::new().with(surface).with(marker);
            let (frame, list) = render(scene, top_down(projection, ground), None);
            let centre = SIZE / 2;
            let [b, g, r, _] = pixel(&frame, centre, centre);
            let case = format!("{projection:?} {shading:?} at {ground}");
            assert!(
                [r, g, b]
                    .iter()
                    .zip(expected)
                    .all(|(a, e)| a.abs_diff(e) <= 1),
                "{case}: {:?} not {expected:?}",
                [r, g, b]
            );
            let hit = frame.picks.pick(centre as i32 + 6, centre as i32 - 2, 0);
            let hit = hit.unwrap_or_else(|| panic!("{case}: the floor is picked"));
            assert_eq!(found(&list, hit), (0, 0), "{case}");
            assert!(
                (hit.depth - 10.).abs() < 1e-3,
                "{case}: depth {}",
                hit.depth
            );
            let corner = frame.picks.pick(centre as i32 - 6, centre as i32 - 2, 0);
            assert_eq!(corner.map(|hit| hit.index), Some(1), "{case}");
            let covered = (0..SIZE * SIZE)
                .filter(|at| {
                    frame
                        .picks
                        .pick((at % SIZE) as i32, (at / SIZE) as i32, 0)
                        .is_some()
                })
                .count();
            assert!(covered > 100, "{case}: {covered} pixels");
            let marker = [9, 9, 9, 255];
            assert!((0..SIZE * SIZE).any(|at| pixel(&frame, at % SIZE, at / SIZE) == marker));
        }

        let floor = Layer::mesh("floor", square(0.), MeshStyle::default());
        let mut camera = top_down(Projection::Perspective, DVec3::ZERO);
        let (heading, elevation) = StandardView::Front.angles();
        camera.set_axes(turntable(heading, elevation));
        camera.eye = DVec3::new(0., 0., 0.5);
        let (frame, _) = render(Scene::new().with(floor), camera, None);
        let drawn = |rows: std::ops::Range<usize>| {
            rows.flat_map(|y| (0..SIZE).map(move |x| (x, y)))
                .filter(|(x, y)| frame.picks.pick(*x as i32, *y as i32, 0).is_some())
                .count()
        };
        assert_eq!(drawn(0..SIZE / 2), 0, "the floor behind the eye is clipped");
        assert_eq!(
            drawn(SIZE - 1..SIZE),
            SIZE,
            "the floor under the eye is drawn"
        );

        let veiled = Layer::mesh("floor", square(0.), MeshStyle::default()).opacity(0.5);
        let camera = top_down(Projection::Orthographic, DVec3::ZERO);
        let (frame, _) = render(Scene::new().with(veiled), camera, None);
        let covered = (0..SIZE * SIZE)
            .filter(|at| {
                frame
                    .picks
                    .pick((at % SIZE) as i32, (at / SIZE) as i32, 0)
                    .is_some()
            })
            .count();
        let (all, _) = render(
            Scene::new().with(Layer::mesh("floor", square(0.), MeshStyle::default())),
            camera,
            None,
        );
        let whole = (0..SIZE * SIZE)
            .filter(|at| {
                all.picks
                    .pick((at % SIZE) as i32, (at / SIZE) as i32, 0)
                    .is_some()
            })
            .count();
        assert_eq!(covered, whole, "a see-through floor is picked everywhere");
        let centre = (SIZE / 2 * SIZE + SIZE / 2) * 4;
        for channel in 0..3 {
            let (half, solid) = (frame.bgra[centre + channel], all.bgra[centre + channel]);
            let mixed = (i32::from(solid) + i32::from(BACKGROUND[2 - channel]) + 1) / 2;
            assert!(
                (i32::from(half) - mixed).abs() <= 1,
                "channel {channel}: {half} {solid}"
            );
        }
    }

    #[test]
    fn budgets_thin_points_lines_draw_and_cancelled_renders_stop() {
        let row = |z: f32| (0..40).map(move |x| Vec3::new(x as f32 * 0.1 - 2., 0., z));
        let line = LineSet::new(vec![[Vec3::new(-3., -2., 0.), Vec3::new(3., -2., 0.)]]);
        let style = LineStyle::new([9, 9, 9], 1.);
        let scene = Scene::new()
            .with(uniform("row", row(0.).collect(), [255, 255, 255], 1.))
            .with(Layer::lines("line", line, style).reference());
        let camera = top_down(Projection::Orthographic, DVec3::ZERO);
        let (full, _) = render(scene.clone(), camera, None);
        let costs = CostModel {
            min_points: 0,
            ..CostModel::default()
        };
        let planner = Planner::new(LodPolicy::default(), costs);
        let budgets = Budgets {
            draw_units: 12.,
            upload_bytes: usize::MAX,
            loads: 0,
        };
        let view = PlanView::new(camera, SIZE as u32, SIZE as u32, 1.);
        let caps = Capabilities::default();
        let thin = planner.plan(&scene, view, &budgets, &caps, PlanMode::Interactive, &());
        let sparse = draw(Arc::new(thin), None);
        assert_eq!((full.stats.drawn, sparse.stats.drawn), (40, 10));
        assert!(sparse.stats.plan.deferred_cost > 0.);

        let line_row = (0..SIZE)
            .find(|y| pixel(&full, SIZE / 2, *y) == [9, 9, 9, 255])
            .expect("the line is drawn");
        assert!(
            line_row > SIZE / 2,
            "y is down: the line at -Y is below centre"
        );
        let drawn = (0..SIZE).filter(|x| pixel(&full, *x, line_row) == [9, 9, 9, 255]);
        assert!(drawn.count() > SIZE / 2);
        assert_eq!(full.picks.pick(SIZE as i32 / 2, line_row as i32, 0), None);

        let list = rested(&scene, camera, (8, 8));
        let request = RenderRequest::new(list, RenderSettings::new(BACKGROUND, None));
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(
            SoftwareRenderer::default()
                .render(&request, &cancel)
                .is_none()
        );
    }

    #[test]
    fn the_cpu_antialiases_the_frames_its_policy_names() {
        use crate::render::{CpuAntialias, Supersample};
        let camera = top_down(Projection::Orthographic, DVec3::ZERO);
        let still = rested(&Scene::new(), camera, (8, 8));
        let mut moving = (*still).clone();
        moving.stats.rested = false;
        let moving = Arc::new(moving);
        for (cpu, samples, at_rest, in_motion) in [
            (CpuAntialias::Never, Supersample::X4, 1, 1),
            (CpuAntialias::AtRest, Supersample::X3, 3, 1),
            (CpuAntialias::Always, Supersample::X2, 2, 2),
            (CpuAntialias::Always, Supersample::Off, 1, 1),
        ] {
            let settings = RenderSettings {
                antialias: Antialias { samples, cpu },
                ..RenderSettings::new(BACKGROUND, None)
            };
            for (list, expected) in [(&still, at_rest), (&moving, in_motion)] {
                let request = RenderRequest::new(list.clone(), settings);
                let frame = SoftwareRenderer::with_threads(2)
                    .render(&request, &Cancel::default())
                    .expect("not cancelled");
                let case = format!("{cpu:?} {samples:?}, rested {}", list.stats.rested);
                assert_eq!(frame.stats.samples, expected, "{case}");
                assert_eq!(frame.bgra.len(), 8 * 8 * 4, "{case}");
            }
        }
    }

    #[test]
    fn lines_take_their_width_dashes_arrows_and_sections() {
        let camera = top_down(Projection::Orthographic, DVec3::ZERO);
        let per_unit = camera.pixels_per_unit(10., glam::DVec2::splat(SIZE as f64)) as f32;
        let reach = f64::from(SIZE as f32 * 0.4 / per_unit);
        let ends = vec![DVec3::new(-reach, 0., 0.), DVec3::new(reach, 0., 0.)];
        let ink = [9, 9, 9];
        let solid = LineStyle::new(ink, 1.);
        let dashes = Dashes::new(&[4., 4.], LineUnit::Pixels);
        let world = LineStyle::new(ink, 4. / per_unit).unit(LineUnit::World);
        let cut = vec![Section::plane(DVec3::ZERO, DVec3::X)];
        for (case, style, sections, (low, high), thickest) in [
            ("solid", solid, vec![], (0.99, 1.), 1),
            ("wide", LineStyle::new(ink, 3.), vec![], (0.99, 1.), 3),
            ("world width", world, vec![], (0.99, 1.), 4),
            ("dashed", solid.dashes(dashes), vec![], (0.45, 0.55), 1),
            ("arrow", solid.arrows(false, true), vec![], (0.99, 1.), 6),
            ("cut", solid, cut, (0.45, 0.55), 1),
        ] {
            let lines = LineSet::from_polylines([Polyline::new(ends.clone())]);
            let mut scene = Scene::new().with(Layer::lines("line", lines, style));
            scene.set_sections(sections);
            let (frame, _) = render(scene, camera, None);
            let lit = |x: usize, y: usize| pixel(&frame, x, y) == [9, 9, 9, 255];
            let row = (0..SIZE)
                .max_by_key(|y| (0..SIZE).filter(|x| lit(*x, *y)).count())
                .unwrap();
            let inner = SIZE / 8..SIZE * 7 / 8;
            let share = inner.clone().filter(|x| lit(*x, row)).count() as f32 / inner.len() as f32;
            assert!((low..=high).contains(&share), "{case}: {share}");
            let widest = (0..SIZE)
                .map(|x| (0..SIZE).filter(|y| lit(x, *y)).count())
                .max();
            assert_eq!(widest, Some(thickest), "{case}");
        }
    }

    #[test]
    fn eye_dome_lighting_darkens_points_behind_their_neighbours_but_not_beside_lines() {
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let plate = |z: f32, from: i32, to: i32| {
                (from..to)
                    .flat_map(move |x| (-20..20).map(move |y| (x, y)))
                    .map(move |(x, y)| Vec3::new(x as f32 * 0.1, y as f32 * 0.1, z))
            };
            let points: Vec<Vec3> = plate(0., -20, 0).chain(plate(1., 0, 20)).collect();
            let (white, ink) = ([255, 255, 255], [9, 9, 9]);
            let scene = || {
                let wire = [Vec3::new(-1.6, -3., 0.2), Vec3::new(-1.6, 3., 0.2)];
                let style = LineStyle::new(ink, 1.);
                Scene::new()
                    .with(Layer::lines("wire", LineSet::new(vec![wire]), style))
                    .with(uniform("step", points.clone(), white, 3.))
            };
            let camera = top_down(projection, DVec3::ZERO);
            let (flat, _) = render(scene(), camera, None);
            let (lit, _) = render(scene(), camera, Some(EyeDome::default()));
            let centre = SIZE / 2;
            let brightness = |frame: &Frame, x: usize| pixel(frame, x, centre)[0];
            let step = (centre - 3..centre)
                .find(|x| brightness(&lit, *x) < 200)
                .unwrap_or_else(|| panic!("{projection:?}: no shade below the step"));
            assert_eq!(brightness(&flat, step), 255);
            assert_eq!(
                brightness(&lit, centre + 6),
                255,
                "the raised plate stays lit"
            );
            assert_eq!(brightness(&lit, centre - 6), 255, "flat ground stays lit");
            let wire = (0..centre)
                .find(|x| brightness(&lit, *x) == ink[0])
                .unwrap_or_else(|| panic!("{projection:?}: the wire keeps its colour"));
            let beside = [brightness(&lit, wire - 1), brightness(&lit, wire + 1)];
            assert_eq!(beside, [255, 255], "{projection:?}: a line casts no shade");
        }
    }

    #[test]
    fn glyphs_stand_along_their_vectors_coloured_by_length_and_picked_whole() {
        use crate::glyph::{GlyphSet, GlyphShape, GlyphStyle};
        use crate::lines::LineUnit;
        let at = [-2., 0., 2.].map(|x| DVec3::new(x, 0., 0.));
        let glyphs = GlyphSet::from_world(&at, vec![Vec3::Y, Vec3::ZERO, Vec3::Y * 2.]);
        let magnitude = ColorBy::Magnitude {
            ramp: Ramp::Gray,
            range: Some([0., 2.]),
        };
        let style = GlyphStyle::new(GlyphShape::Arrow, magnitude)
            .size(0.6, LineUnit::World)
            .length(1., 0., 10.);
        let scene = Scene::new().with(Layer::glyphs("field", glyphs, style));
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let camera = top_down(projection, DVec3::ZERO);
            let (frame, list) = render(scene.clone(), camera, None);
            let size = glam::DVec2::splat(SIZE as f64);
            let mut shades = Vec::new();
            // Where, and the glyph there: none past a tip or at no length.
            for (world, glyph) in [
                (DVec3::new(-2., 0.3, 0.), Some(0)),
                (DVec3::new(2., 0.3, 0.), Some(2)),
                (DVec3::new(2., 1.7, 0.), Some(2)),
                (DVec3::new(-2., 1.6, 0.), None),
                (DVec3::new(0., 0.3, 0.), None),
            ] {
                let p = camera.project(world, size).expect("in front");
                let (x, y) = (p.x as usize, p.y as usize);
                let hit = frame.picks.pick(x as i32, y as i32, 0);
                let case = format!("{projection:?} {world}");
                assert_eq!(hit.map(|h| found(&list, h).1), glyph, "{case}");
                let shown = pixel(&frame, x, y);
                assert_eq!(shown[..3] == bgr(BACKGROUND), glyph.is_none(), "{case}");
                shades.push(shown[1]);
            }
            assert!(
                shades[1] > shades[0] + 40,
                "the longer is lighter: {shades:?}"
            );
        }
    }

    #[test]
    fn fast_log2_tracks_log2() {
        for value in [1e-3_f32, 0.5, 1., 1.5, 3., 1000., 123_456.] {
            assert!((fast_log2(value) - value.log2()).abs() < 0.01, "{value}");
        }
    }
}
