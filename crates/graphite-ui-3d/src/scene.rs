//! What a viewport draws: layers of point clouds, line sets and meshes. Every
//! geometry stores `f32` offsets from its own `f64` origin and sits behind
//! `Arc`s, so a scene clones cheaply for the render thread and precision does
//! not depend on where in the world the data is.
use crate::cloud::PointCloud;
use crate::glyph::{GlyphSet, GlyphStyle};
use crate::lines::{LineSet, LineStyle};
use crate::section::Section;
use crate::selection::SelectionSet;
use crate::solid::{CapStyle, Solid, SolidStyle};
use crate::source::{Geometry, GeometrySource};
use crate::terrain::{HeightGrid, HeightStyle};
use crate::texture::{Drape, TextureSlot};
use crate::volume::{Volume, VolumeStyle};
use glam::{DAffine3, DVec2, DVec3, Vec3};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// The most triangles in one chunk of a mesh.
pub const CHUNK_TRIANGLES: usize = 65_536;
/// Where `Edges::Feature` draws an edge: faces meeting more steeply.
pub const FEATURE_ANGLE: f32 = 0.5;

pub type Rgb = [u8; 3];

pub(crate) const NO_COLOR: Rgb = [128, 128, 128];

/// An axis-aligned box in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: DVec3,
    pub max: DVec3,
}

impl Aabb {
    pub const EMPTY: Self = Self {
        min: DVec3::INFINITY,
        max: DVec3::NEG_INFINITY,
    };

    pub fn from_points(points: impl IntoIterator<Item = DVec3>) -> Self {
        points.into_iter().fold(Self::EMPTY, |bounds, point| Self {
            min: bounds.min.min(point),
            max: bounds.max.max(point),
        })
    }
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.min.cmpgt(self.max).any()
    }
    pub fn center(&self) -> DVec3 {
        (self.min + self.max) * 0.5
    }
    /// Half the diagonal: the radius of the enclosing sphere.
    pub fn radius(&self) -> f64 {
        (self.max - self.min).length() * 0.5
    }
    pub fn corners(&self) -> [DVec3; 8] {
        let pick = |i: usize, axis: usize| {
            if i >> axis & 1 == 0 {
                self.min[axis]
            } else {
                self.max[axis]
            }
        };
        std::array::from_fn(|i| DVec3::new(pick(i, 0), pick(i, 1), pick(i, 2)))
    }
    /// The box around this one moved by `transform`.
    pub fn transformed(&self, transform: DAffine3) -> Self {
        if self.is_empty() {
            return *self;
        }
        Self::from_points(self.corners().map(|c| transform.transform_point3(c)))
    }
}

/// Local bounds of `f32` offsets, placed at an origin.
pub(crate) fn local_bounds(points: impl IntoIterator<Item = Vec3>, origin: DVec3) -> Aabb {
    let (min, max) = points
        .into_iter()
        .fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(min, max), p| {
            (min.min(p), max.max(p))
        });
    Aabb {
        min: origin + min.as_dvec3(),
        max: origin + max.as_dvec3(),
    }
}

/// Offsets from a chosen origin: the centre of the points' bounds.
pub(crate) fn offsets(points: &[DVec3]) -> (DVec3, Vec<Vec3>) {
    let origin = Aabb::from_points(points.iter().copied()).center();
    let origin = if origin.is_finite() {
        origin
    } else {
        DVec3::ZERO
    };
    (
        origin,
        points.iter().map(|p| (*p - origin).as_vec3()).collect(),
    )
}

/// Entries in a ramp's table, as renderers receive it.
pub const RAMP_STEPS: usize = 256;

/// A colour ramp a value is mapped through: a built-in one, or stops of
/// your own, such as a `graphite_ui::ColorRamp` converted with `into`.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Ramp {
    Viridis,
    Turbo,
    Terrain,
    Gray,
    /// Colours at positions in `0..=1`, in order; see [`Ramp::custom`].
    Custom(Arc<[(f32, Rgb)]>),
}

impl Ramp {
    /// A ramp through `stops`, given in any order; positions are clamped to
    /// `0..=1`. One stop gives a flat ramp and none a black to white one.
    pub fn custom(stops: impl IntoIterator<Item = (f32, Rgb)>) -> Self {
        let mut stops: Vec<(f32, Rgb)> = stops
            .into_iter()
            .map(|(at, color)| (at.clamp(0., 1.), color))
            .collect();
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        match stops.as_slice() {
            [] => stops = vec![(0., [0; 3]), (1., [255; 3])],
            [(_, color)] => stops = vec![(0., *color), (1., *color)],
            _ => {}
        }
        Self::Custom(stops.into())
    }

    fn stops(&self) -> Cow<'_, [(f32, Rgb)]> {
        let even = |colors: &[u32]| -> Cow<'_, [(f32, Rgb)]> {
            let last = (colors.len() - 1) as f32;
            let rgb = |c: u32| [(c >> 16) as u8, (c >> 8) as u8, c as u8];
            let at = |(index, color): (usize, &u32)| (index as f32 / last, rgb(*color));
            colors.iter().enumerate().map(at).collect()
        };
        match self {
            Self::Viridis => even(&[
                0x440154, 0x472d7b, 0x3b528b, 0x2c728e, 0x21918c, 0x28ae80, 0x5ec962, 0xaddc30,
                0xfde725,
            ]),
            Self::Turbo => even(&[
                0x30123b, 0x4662d7, 0x36aaf9, 0x1ae4b6, 0x72fe5e, 0xc7ef34, 0xfaba39, 0xf66b19,
                0xca2a04, 0x7a0403,
            ]),
            Self::Terrain => even(&[
                0x2f6b4f, 0x5c9a56, 0xa9c66a, 0xe6d9a2, 0xc09a6b, 0x8d6748, 0xf4f1ec,
            ]),
            Self::Gray => even(&[0x1e1e1e, 0xf2f2f2]),
            Self::Custom(stops) => Cow::Borrowed(stops),
        }
    }

    /// The colour at `t`, clamped to `0..=1`.
    pub fn color(&self, t: f32) -> Rgb {
        let stops = self.stops();
        let t = t.clamp(0., 1.);
        let next = stops.iter().position(|(at, _)| *at > t);
        let (low, high) = match next {
            Some(0) => (stops[0], stops[0]),
            Some(index) => (stops[index - 1], stops[index]),
            None => (stops[stops.len() - 1], stops[stops.len() - 1]),
        };
        let mix = if high.0 > low.0 {
            (t - low.0) / (high.0 - low.0)
        } else {
            0.
        };
        std::array::from_fn(|channel| {
            let (a, b) = (f32::from(low.1[channel]), f32::from(high.1[channel]));
            (a + (b - a) * mix).round() as u8
        })
    }

    /// The ramp sampled at [`RAMP_STEPS`] even steps.
    pub fn table(&self) -> Vec<Rgb> {
        (0..RAMP_STEPS)
            .map(|step| self.color(step as f32 / (RAMP_STEPS - 1) as f32))
            .collect()
    }
    /// [`Self::table`], made once for each built-in ramp and each custom
    /// ramp's stops while they live, so that every item drawn with a ramp
    /// shares its table and a GPU uploads it once.
    pub(crate) fn shared_table(&self) -> Arc<[Rgb]> {
        type Custom = Vec<(std::sync::Weak<[(f32, Rgb)]>, Arc<[Rgb]>)>;
        static BUILT_IN: [OnceLock<Arc<[Rgb]>>; 4] = [const { OnceLock::new() }; 4];
        static CUSTOM: std::sync::Mutex<Custom> = std::sync::Mutex::new(Vec::new());
        let built_in = |at: usize| BUILT_IN[at].get_or_init(|| self.table().into()).clone();
        match self {
            Self::Viridis => built_in(0),
            Self::Turbo => built_in(1),
            Self::Terrain => built_in(2),
            Self::Gray => built_in(3),
            Self::Custom(stops) => {
                let mut custom = CUSTOM
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                custom.retain(|(held, _)| held.strong_count() > 0);
                let found = custom
                    .iter()
                    .find(|(held, _)| std::ptr::addr_eq(held.as_ptr(), Arc::as_ptr(stops)));
                if let Some((_, table)) = found {
                    return table.clone();
                }
                let table: Arc<[Rgb]> = self.table().into();
                custom.push((Arc::downgrade(stops), table.clone()));
                table
            }
        }
    }
}

impl From<&graphite_ui::ColorRamp> for Ramp {
    fn from(ramp: &graphite_ui::ColorRamp) -> Self {
        let byte = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u8;
        Self::custom(ramp.stops().iter().map(|stop| {
            let color = graphite_ui::gpui_kit::Rgba::from(stop.color);
            (stop.position, [color.r, color.g, color.b].map(byte))
        }))
    }
}

impl From<graphite_ui::ColorRamp> for Ramp {
    fn from(ramp: graphite_ui::ColorRamp) -> Self {
        Self::from(&ramp)
    }
}

/// A value per point or vertex, such as intensity, with its cached range.
#[derive(Clone, Debug)]
pub struct Attribute {
    pub name: Arc<str>,
    pub values: Arc<[f32]>,
    pub range: [f32; 2],
}

impl Attribute {
    pub fn new(name: &str, values: impl Into<Arc<[f32]>>) -> Self {
        let values = values.into();
        let range = values
            .iter()
            .filter(|value| value.is_finite())
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], value| {
                [low.min(*value), high.max(*value)]
            });
        Self {
            name: name.into(),
            values,
            range,
        }
    }
}

/// How a layer is coloured. A `range` of `None` spans the scene's height,
/// or the attribute's own values.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ColorBy {
    Uniform(Rgb),
    /// The geometry's own colours; mid grey when it has none.
    Own,
    /// World Z through a ramp.
    Height {
        ramp: Ramp,
        range: Option<[f64; 2]>,
    },
    Attribute {
        name: Arc<str>,
        ramp: Ramp,
        range: Option<[f64; 2]>,
    },
    /// The length of each glyph's vector through a ramp; other kinds draw
    /// mid grey.
    Magnitude {
        ramp: Ramp,
        range: Option<[f64; 2]>,
    },
    /// Up to [`MAX_SLOTS`](crate::MAX_SLOTS) textures through a surface's
    /// UVs, laid over mid grey in order; other kinds draw mid grey.
    Texture(Arc<[TextureSlot]>),
}

/// Colours and named attributes shared by every kind of geometry.
#[derive(Clone, Debug, Default)]
struct Paint {
    colors: Option<Arc<[Rgb]>>,
    attributes: Vec<Attribute>,
}

impl Paint {
    fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attributes.iter().find(|field| &*field.name == name)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointStyle {
    pub color: ColorBy,
    /// The splat diameter in logical pixels.
    pub size: f32,
}

impl Default for PointStyle {
    fn default() -> Self {
        Self {
            color: ColorBy::Own,
            size: 2.,
        }
    }
}

/// What a ramp-coloured layer needs for its legend.
#[derive(Clone, Debug, PartialEq)]
pub struct Legend {
    pub title: Arc<str>,
    pub ramp: Ramp,
    pub range: [f64; 2],
}

/// Indexed triangles with a normal per vertex, and optional colours and
/// attributes per vertex. A TIN is a mesh; so is a height grid.
#[derive(Clone, Debug)]
pub struct Mesh {
    origin: DVec3,
    positions: Arc<[Vec3]>,
    normals: Arc<[Vec3]>,
    triangles: Arc<[[u32; 3]]>,
    paint: Paint,
    uvs: Option<Arc<[glam::Vec2]>>,
    groups: Arc<[(u32, u64)]>,
    /// Coarser levels from the caller, each with its error in world units.
    lods: Arc<[(Arc<Mesh>, f64)]>,
    bounds: Aabb,
    /// Offset bounds of each run of `CHUNK_TRIANGLES`.
    chunks: Arc<[[Vec3; 2]]>,
    /// Edges derived on first use, one set per `Edges` mode.
    edges: Arc<[OnceLock<Arc<LineSet>>; 3]>,
}

impl Mesh {
    /// Triangles over vertices at these offsets from the world origin, with
    /// smooth normals weighted by triangle area.
    ///
    /// # Panics
    /// When a triangle names a vertex that is not there.
    pub fn new(positions: impl Into<Arc<[Vec3]>>, triangles: impl Into<Arc<[[u32; 3]]>>) -> Self {
        let (positions, triangles) = (positions.into(), triangles.into());
        let count = positions.len();
        let mut normals = vec![Vec3::ZERO; count];
        for triangle in triangles.iter() {
            assert!(
                triangle.iter().all(|&corner| (corner as usize) < count),
                "a triangle names a missing vertex"
            );
            let [a, b, c] = triangle.map(|corner| positions[corner as usize]);
            let normal = (b - a).cross(c - a);
            for corner in triangle {
                normals[*corner as usize] += normal;
            }
        }
        let normals: Vec<Vec3> = normals
            .into_iter()
            .map(|normal| normal.normalize_or(Vec3::Z))
            .collect();
        let bounds = local_bounds(
            triangles.iter().flatten().map(|&i| positions[i as usize]),
            DVec3::ZERO,
        );
        let chunks: Vec<[Vec3; 2]> = triangles
            .chunks(CHUNK_TRIANGLES)
            .map(|part| {
                let b = local_bounds(
                    part.iter().flatten().map(|&i| positions[i as usize]),
                    DVec3::ZERO,
                );
                [b.min.as_vec3(), b.max.as_vec3()]
            })
            .collect();
        Self {
            origin: DVec3::ZERO,
            positions,
            normals: normals.into(),
            triangles,
            paint: Paint::default(),
            uvs: None,
            groups: Arc::new([]),
            lods: Arc::new([]),
            bounds,
            chunks: chunks.into(),
            edges: Arc::default(),
        }
    }
    /// Vertices in world coordinates, stored as offsets from their centre.
    pub fn from_world(positions: &[DVec3], triangles: impl Into<Arc<[[u32; 3]]>>) -> Self {
        let (origin, offsets) = offsets(positions);
        Self::new(offsets, triangles).with_origin(origin)
    }
    /// A height grid: `columns` by `rows` heights, row by row from `origin`
    /// along +X then +Y, `spacing` apart. A NaN height is a hole: the
    /// cells around it are left out.
    ///
    /// # Panics
    /// When there is not one height per grid point.
    pub fn grid(
        origin: DVec3,
        spacing: DVec2,
        [columns, rows]: [usize; 2],
        heights: &[f32],
    ) -> Self {
        assert_eq!(heights.len(), columns * rows, "one height per grid point");
        let positions: Vec<Vec3> = heights
            .iter()
            .enumerate()
            .map(|(at, height)| {
                let (x, y) = ((at % columns) as f64, (at / columns) as f64);
                let z = if height.is_nan() { 0. } else { *height };
                Vec3::new((x * spacing.x) as f32, (y * spacing.y) as f32, z)
            })
            .collect();
        let corner = |x: usize, y: usize| (x + y * columns) as u32;
        let triangles: Vec<[u32; 3]> = (0..rows.saturating_sub(1))
            .flat_map(|y| (0..columns.saturating_sub(1)).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)]
                    .iter()
                    .all(|&(x, y)| !heights[x + y * columns].is_nan())
            })
            .flat_map(|(x, y)| {
                let [a, b, c, d] = [
                    corner(x, y),
                    corner(x + 1, y),
                    corner(x, y + 1),
                    corner(x + 1, y + 1),
                ];
                [[a, b, d], [a, d, c]]
            })
            .collect();
        let span = |n: usize| (n.saturating_sub(1)).max(1) as f32;
        let uvs: Vec<glam::Vec2> = (0..columns * rows)
            .map(|at| {
                let (x, y) = ((at % columns) as f32, (at / columns) as f32);
                glam::Vec2::new(x / span(columns), 1. - y / span(rows))
            })
            .collect();
        Self::new(positions, triangles)
            .with_origin(origin)
            .with_uvs(uvs)
    }
    /// Several meshes as one, or `None` for none.
    pub(crate) fn merged(meshes: &[Mesh]) -> Option<Self> {
        let first = meshes.first()?;
        let origin = first.origin();
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        for mesh in meshes {
            let base = positions.len() as u32;
            let shift = (mesh.origin() - origin).as_vec3();
            positions.extend(mesh.positions().iter().map(|p| *p + shift));
            triangles.extend(mesh.triangles().iter().map(|t| t.map(|i| i + base)));
        }
        let normals = vec![Vec3::Z; positions.len()];
        Some(
            Self::new(positions, triangles)
                .with_origin(origin)
                .with_normals(normals),
        )
    }
    pub fn with_origin(mut self, origin: DVec3) -> Self {
        self.bounds.min += origin - self.origin;
        self.bounds.max += origin - self.origin;
        self.origin = origin;
        self.edges = Arc::default();
        self
    }
    /// Splits vertices where faces meet at more than `angle` radians, so
    /// each side of a crease takes its own normal; colours, attributes and
    /// groups follow the split.
    pub fn with_crease(self, angle: f32) -> Self {
        let face = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|i| self.positions[i as usize]);
            (b - a).cross(c - a)
        };
        let limit = angle.cos();
        // Each vertex's smoothing groups: the first face's direction, the
        // summed normal and the new vertex.
        let mut groups: Vec<Vec<(Vec3, Vec3, u32)>> = vec![Vec::new(); self.positions.len()];
        let (mut from, mut triangles) = (Vec::new(), Vec::with_capacity(self.len()));
        for triangle in self.triangles.iter() {
            let normal = face(triangle);
            let direction = normal.normalize_or_zero();
            triangles.push(triangle.map(|corner| {
                let found = groups[corner as usize]
                    .iter_mut()
                    .find(|(first, ..)| first.dot(direction) >= limit);
                match found {
                    Some((_, sum, vertex)) => {
                        *sum += normal;
                        *vertex
                    }
                    None => {
                        from.push(corner);
                        let vertex = from.len() as u32 - 1;
                        groups[corner as usize].push((direction, normal, vertex));
                        vertex
                    }
                }
            }));
        }
        let mut normals = vec![Vec3::Z; from.len()];
        for (_, sum, vertex) in groups.iter().flatten() {
            normals[*vertex as usize] = sum.normalize_or(Vec3::Z);
        }
        let pick =
            |values: &[Vec3]| -> Vec<Vec3> { from.iter().map(|&i| values[i as usize]).collect() };
        let mut split = Self::new(pick(&self.positions), triangles)
            .with_origin(self.origin)
            .with_normals(normals)
            .with_groups(self.groups.clone());
        if let Some(colors) = &self.paint.colors {
            split = split.with_colors(from.iter().map(|&i| colors[i as usize]).collect::<Vec<_>>());
        }
        if let Some(uvs) = &self.uvs {
            split = split.with_uvs(from.iter().map(|&i| uvs[i as usize]).collect::<Vec<_>>());
        }
        split.lods = self.lods.clone();
        for attribute in &self.paint.attributes {
            let values: Vec<f32> = from.iter().map(|&i| attribute.values[i as usize]).collect();
            split = split.with_scalar(&attribute.name, values);
        }
        split
    }
    /// The number of chunks of up to `CHUNK_TRIANGLES` triangles.
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }
    pub fn chunk_bounds(&self, index: usize) -> Aabb {
        let [min, max] = self.chunks[index];
        Aabb {
            min: self.origin + min.as_dvec3(),
            max: self.origin + max.as_dvec3(),
        }
    }
    /// The unit normal of triangle `index`, in the mesh's axes.
    pub fn face_normal(&self, index: usize) -> Option<Vec3> {
        let [a, b, c] = self
            .triangles
            .get(index)?
            .map(|i| self.positions[i as usize]);
        Some((b - a).cross(c - a).normalize_or_zero())
    }
    /// The edges `mode` draws, derived once and shared by every layer
    /// showing this mesh. Vertices at the same place count as one, so a
    /// mesh split at its creases still has inner edges.
    pub fn edges(&self, mode: Edges) -> Option<Arc<LineSet>> {
        let slot = match mode {
            Edges::None => return None,
            Edges::Feature => 0,
            Edges::Boundary => 1,
            Edges::All => 2,
        };
        Some(
            self.edges[slot]
                .get_or_init(|| Arc::new(self.derive_edges(mode)))
                .clone(),
        )
    }
    fn derive_edges(&self, mode: Edges) -> LineSet {
        let key = |i: u32| self.positions[i as usize].to_array().map(f32::to_bits);
        // Each edge once, by its welded ends: the faces that share it.
        let mut shared: HashMap<[[u32; 3]; 2], (usize, Vec3, bool)> = HashMap::new();
        let mut order = Vec::new();
        for (index, triangle) in self.triangles.iter().enumerate() {
            let normal = self.face_normal(index).unwrap_or(Vec3::ZERO);
            for k in 0..3 {
                let (a, b) = (triangle[k], triangle[(k + 1) % 3]);
                let (ka, kb) = (key(a), key(b));
                if ka == kb {
                    continue;
                }
                let welded = if ka < kb { [ka, kb] } else { [kb, ka] };
                let entry = shared.entry(welded).or_insert_with(|| {
                    order.push((welded, [a, b]));
                    (0, normal, false)
                });
                entry.0 += 1;
                entry.2 |= entry.1.dot(normal) < FEATURE_ANGLE.cos();
            }
        }
        let segments: Vec<[Vec3; 2]> = order
            .into_iter()
            .filter(|(welded, _)| {
                let (faces, _, creased) = shared[welded];
                match mode {
                    Edges::All => true,
                    Edges::Boundary => faces == 1,
                    _ => faces == 1 || creased,
                }
            })
            .map(|(_, ends)| ends.map(|i| self.positions[i as usize]))
            .collect();
        LineSet::new(segments).with_origin(self.origin)
    }
    /// # Panics
    /// When there is not one normal per vertex.
    pub fn with_normals(mut self, normals: impl Into<Arc<[Vec3]>>) -> Self {
        let normals = normals.into();
        assert_eq!(normals.len(), self.positions.len(), "one normal per vertex");
        self.normals = normals;
        self
    }
    /// # Panics
    /// When there is not one colour per vertex.
    pub fn with_colors(mut self, colors: impl Into<Arc<[Rgb]>>) -> Self {
        let colors = colors.into();
        assert_eq!(colors.len(), self.positions.len(), "one colour per vertex");
        self.paint.colors = Some(colors);
        self
    }
    /// # Panics
    /// When there is not one value per vertex.
    pub fn with_scalar(mut self, name: &str, values: impl Into<Arc<[f32]>>) -> Self {
        let attribute = Attribute::new(name, values);
        assert_eq!(
            attribute.values.len(),
            self.positions.len(),
            "one value per vertex"
        );
        self.paint.attributes.push(attribute);
        self
    }
    /// Texture coordinates, one per vertex, for `ColorBy::Texture`; a
    /// height grid has them from its corners.
    ///
    /// # Panics
    /// When there is not one per vertex.
    pub fn with_uvs(mut self, uvs: impl Into<Arc<[glam::Vec2]>>) -> Self {
        let uvs = uvs.into();
        assert_eq!(uvs.len(), self.positions.len(), "one UV per vertex");
        self.uvs = Some(uvs);
        self
    }
    pub fn uvs(&self) -> Option<&[glam::Vec2]> {
        self.uvs.as_deref()
    }
    pub(crate) fn shared_uvs(&self) -> Option<&Arc<[glam::Vec2]>> {
        self.uvs.as_ref()
    }
    /// Coarser versions of this mesh, each with how far, in world units, it
    /// may stray from this one; a frame draws the coarsest whose error shows
    /// as no more than the planner's pixel error. The library does not
    /// simplify meshes itself, and picks report the level drawn.
    pub fn with_lods(mut self, lods: impl IntoIterator<Item = (Mesh, f64)>) -> Self {
        let mut lods: Vec<(Arc<Mesh>, f64)> = lods
            .into_iter()
            .map(|(mesh, error)| (Arc::new(mesh), error))
            .collect();
        lods.sort_by(|a, b| a.1.total_cmp(&b.1));
        self.lods = lods.into();
        self
    }
    /// The coarser levels, finest first.
    pub fn lods(&self) -> &[(Arc<Mesh>, f64)] {
        &self.lods
    }
    /// Face groups: runs of triangles, each starting at its first triangle
    /// and named by a caller id that picks report, such as a model's face.
    ///
    /// # Panics
    /// When the starts do not ascend.
    pub fn with_groups(mut self, groups: impl Into<Arc<[(u32, u64)]>>) -> Self {
        let groups = groups.into();
        assert!(
            groups.windows(2).all(|pair| pair[0].0 < pair[1].0),
            "group starts ascend"
        );
        self.groups = groups;
        self
    }
    pub fn groups(&self) -> &[(u32, u64)] {
        &self.groups
    }
    /// The caller id of the group triangle `index` is in.
    pub fn group(&self, index: usize) -> Option<u64> {
        let after = self
            .groups
            .partition_point(|(start, _)| *start as usize <= index);
        let (_, id) = self.groups.get(after.checked_sub(1)?)?;
        (index < self.len()).then_some(*id)
    }
    pub fn origin(&self) -> DVec3 {
        self.origin
    }
    /// Vertex offsets from the origin.
    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }
    pub fn normals(&self) -> &[Vec3] {
        &self.normals
    }
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }
    /// Triangle `index` in world coordinates.
    pub fn triangle(&self, index: usize) -> Option<[DVec3; 3]> {
        let corners = self.triangles.get(index)?;
        Some(corners.map(|corner| self.origin + self.positions[corner as usize].as_dvec3()))
    }
    pub fn colors(&self) -> Option<&[Rgb]> {
        self.paint.colors.as_deref()
    }
    pub fn attributes(&self) -> &[Attribute] {
        &self.paint.attributes
    }
    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.paint.attribute(name)
    }
    pub(crate) fn shared_positions(&self) -> &Arc<[Vec3]> {
        &self.positions
    }
    pub(crate) fn shared_normals(&self) -> &Arc<[Vec3]> {
        &self.normals
    }
    pub(crate) fn shared_triangles(&self) -> &Arc<[[u32; 3]]> {
        &self.triangles
    }
    pub(crate) fn shared_colors(&self) -> Option<&Arc<[Rgb]>> {
        self.paint.colors.as_ref()
    }
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
    /// The number of triangles.
    pub fn len(&self) -> usize {
        self.triangles.len()
    }
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }
}

/// How a surface is lit: one headlight and a hemisphere of ambient light
/// from the top of the frame, on both faces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Shading {
    /// One normal per triangle.
    Flat,
    /// Normals interpolated across each triangle.
    #[default]
    Smooth,
    /// The colour as it is.
    Unlit,
}

/// Which edges of a surface are drawn as lines over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Edges {
    #[default]
    None,
    /// Boundaries and creases where faces meet more steeply than
    /// [`FEATURE_ANGLE`].
    Feature,
    /// Edges of one face only: outlines and the rims of holes.
    Boundary,
    /// Every triangle edge: a wireframe.
    All,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct MeshStyle {
    pub color: ColorBy,
    pub shading: Shading,
    pub edges: Edges,
    pub edge_color: Rgb,
    /// In logical pixels.
    pub edge_width: f32,
}

impl Default for MeshStyle {
    fn default() -> Self {
        Self {
            color: ColorBy::Own,
            shading: Shading::Smooth,
            edges: Edges::None,
            edge_color: [40, 40, 40],
            edge_width: 1.,
        }
    }
}

impl MeshStyle {
    pub fn new(color: ColorBy, shading: Shading) -> Self {
        Self {
            color,
            shading,
            ..Self::default()
        }
    }
    pub fn edges(mut self, edges: Edges, color: Rgb, width: f32) -> Self {
        (self.edges, self.edge_color, self.edge_width) = (edges, color, width);
        self
    }
}

/// The styles a streamed layer draws its nodes with, by kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceStyle {
    pub points: PointStyle,
    pub lines: LineStyle,
    pub mesh: MeshStyle,
    /// Caps from the exact loops a source's `section` answers.
    pub cap: CapStyle,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Content {
    Points {
        cloud: Arc<PointCloud>,
        style: PointStyle,
    },
    Lines {
        lines: Arc<LineSet>,
        style: LineStyle,
    },
    Mesh {
        mesh: Arc<Mesh>,
        style: MeshStyle,
    },
    /// Markers turned along vectors, such as a vector field's arrows.
    Glyphs {
        glyphs: Arc<GlyphSet>,
        style: GlyphStyle,
    },
    /// Values on a grid: slices, isosurfaces or a ray-march.
    Volume {
        volume: Arc<Volume>,
        style: VolumeStyle,
    },
    /// A closed mesh, capped where sections cut it.
    Solid {
        solid: Arc<Solid>,
        style: SolidStyle,
    },
    /// Geometry loaded on demand from a tree of nodes.
    Source {
        source: Arc<dyn GeometrySource>,
        style: SourceStyle,
    },
    /// Terrain heights, drawn in tiles whose detail follows the view.
    HeightGrid {
        grid: Arc<HeightGrid>,
        style: HeightStyle,
    },
}

impl Content {
    /// The colouring of its points or surfaces, for kinds that take one.
    pub fn color(&self) -> Option<&ColorBy> {
        match self {
            Self::Points { style, .. } => Some(&style.color),
            Self::Mesh { style, .. } => Some(&style.color),
            Self::Solid { style, .. } => Some(&style.mesh.color),
            Self::Glyphs { style, .. } => Some(&style.color),
            Self::Source { style, .. } => Some(&style.points.color),
            Self::HeightGrid { style, .. } => Some(&style.color),
            Self::Lines { .. } | Self::Volume { .. } => None,
        }
    }
    /// The range of attribute `name`'s values.
    fn attribute_range(&self, name: &str) -> Option<[f32; 2]> {
        match self {
            Self::Points { cloud, .. } => cloud.attribute_range(name),
            Self::Glyphs { glyphs, .. } => glyphs.points().attribute_range(name),
            Self::Mesh { .. } | Self::Solid { .. } => Some(self.mesh()?.attribute(name)?.range),
            _ => None,
        }
    }
    /// The surface of a mesh or a solid.
    pub fn mesh(&self) -> Option<&Arc<Mesh>> {
        match self {
            Self::Mesh { mesh, .. } => Some(mesh),
            Self::Solid { solid, .. } => Some(solid.mesh()),
            _ => None,
        }
    }
}

/// Identifies a layer in its scene, whatever its index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LayerId(pub u64);

/// One copy of a layer's geometry: where it goes, after the layer's own
/// transform, and the caller's id for it, which picks report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Instance {
    pub transform: DAffine3,
    pub id: u64,
}

impl Instance {
    pub fn new(transform: DAffine3, id: u64) -> Self {
        Self { transform, id }
    }
}

/// One geometry, or a source of it, with its style, placement and flags.
#[derive(Clone, Debug)]
pub struct Layer {
    /// Given by the scene when the layer is added.
    pub id: LayerId,
    pub name: Arc<str>,
    /// A path for a layer panel's tree, `/` between levels; empty at the top.
    pub group: Arc<str>,
    pub visible: bool,
    /// Reference geometry, such as a grid: left out of fitting and picking.
    pub reference: bool,
    pub pickable: bool,
    /// From 0, not drawn, to 1, opaque; between, it is blended with what is
    /// behind it, in any order.
    pub opacity: f32,
    /// Geometry replaced often, such as a simulation's: chunks it replaces
    /// are rewritten in place on the GPU rather than uploaded anew.
    pub dynamic: bool,
    /// Whether the scene's sections cut it.
    pub clipped: bool,
    /// Moves the geometry in the world; changing it uploads nothing.
    pub transform: DAffine3,
    /// Copies of the geometry, sharing its upload; `None` draws it once.
    pub instances: Option<Arc<[Instance]>>,
    pub content: Content,
}

impl Layer {
    fn new(name: &str, content: Content) -> Self {
        Self {
            id: LayerId::default(),
            name: name.into(),
            group: "".into(),
            visible: true,
            reference: false,
            pickable: true,
            opacity: 1.,
            dynamic: false,
            clipped: true,
            transform: DAffine3::IDENTITY,
            instances: None,
            content,
        }
    }
    pub fn points(name: &str, cloud: impl Into<Arc<PointCloud>>, style: PointStyle) -> Self {
        let cloud = cloud.into();
        Self::new(name, Content::Points { cloud, style })
    }
    pub fn lines(name: &str, lines: impl Into<Arc<LineSet>>, style: LineStyle) -> Self {
        let lines = lines.into();
        Self::new(name, Content::Lines { lines, style })
    }
    pub fn mesh(name: &str, mesh: impl Into<Arc<Mesh>>, style: MeshStyle) -> Self {
        let mesh = mesh.into();
        Self::new(name, Content::Mesh { mesh, style })
    }
    pub fn glyphs(name: &str, glyphs: impl Into<Arc<GlyphSet>>, style: GlyphStyle) -> Self {
        let glyphs = glyphs.into();
        Self::new(name, Content::Glyphs { glyphs, style })
    }
    pub fn volume(name: &str, volume: impl Into<Arc<Volume>>, style: VolumeStyle) -> Self {
        let volume = volume.into();
        Self::new(name, Content::Volume { volume, style })
    }
    pub fn solid(name: &str, solid: impl Into<Arc<Solid>>, style: SolidStyle) -> Self {
        let solid = solid.into();
        Self::new(name, Content::Solid { solid, style })
    }
    /// A layer whose geometry `source` loads on demand.
    pub fn source(name: &str, source: Arc<dyn GeometrySource>, style: SourceStyle) -> Self {
        Self::new(name, Content::Source { source, style })
    }
    pub fn height_grid(name: &str, grid: impl Into<Arc<HeightGrid>>, style: HeightStyle) -> Self {
        let grid = grid.into();
        Self::new(name, Content::HeightGrid { grid, style })
    }
    /// Reference geometry: not fitted to and not picked.
    pub fn reference(mut self) -> Self {
        self.reference = true;
        self.pickable = false;
        self
    }
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }
    pub fn group(mut self, group: &str) -> Self {
        self.group = group.into();
        self
    }
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0., 1.);
        self
    }
    pub fn dynamic(mut self, dynamic: bool) -> Self {
        self.dynamic = dynamic;
        self
    }
    pub fn clipped(mut self, clipped: bool) -> Self {
        self.clipped = clipped;
        self
    }
    pub fn transform(mut self, transform: DAffine3) -> Self {
        self.transform = transform;
        self
    }
    pub fn instances(mut self, instances: impl Into<Arc<[Instance]>>) -> Self {
        self.instances = Some(instances.into());
        self
    }
    /// Where instance `instance`, or the geometry itself, is placed.
    pub fn placement(&self, instance: Option<usize>) -> DAffine3 {
        let own = instance.and_then(|at| self.instances.as_deref()?.get(at));
        own.map_or(self.transform, |copy| self.transform * copy.transform)
    }
    /// Every placement drawn: one per instance, or the layer's own.
    pub fn placements(&self) -> impl Iterator<Item = (Option<usize>, DAffine3)> + '_ {
        let count = self.instances.as_deref().map(<[Instance]>::len);
        let copies = (0..count.unwrap_or(0)).map(|at| (Some(at), self.placement(Some(at))));
        let own = count.is_none().then_some((None, self.transform));
        own.into_iter().chain(copies)
    }
    /// The geometry it holds, or `None` for a source.
    pub fn geometry(&self) -> Option<Geometry> {
        match &self.content {
            Content::Points { cloud, .. } => Some(Geometry::Points(cloud.clone())),
            Content::Lines { lines, .. } => Some(Geometry::Lines(lines.clone())),
            Content::Mesh { mesh, .. } => Some(Geometry::Mesh(mesh.clone())),
            Content::Glyphs { glyphs, .. } => Some(Geometry::Glyphs(glyphs.clone())),
            Content::Volume { volume, .. } => Some(Geometry::Volume(volume.clone())),
            Content::Solid { solid, .. } => Some(Geometry::Mesh(solid.mesh().clone())),
            Content::Source { .. } | Content::HeightGrid { .. } => None,
        }
    }
    pub fn bounds(&self) -> Aabb {
        let local = match &self.content {
            Content::Source { source, .. } => source.root().bounds,
            Content::HeightGrid { grid, style } => grid
                .bounds()
                .transformed(DAffine3::from_scale(DVec3::new(1., 1., style.exaggeration))),
            _ => self.geometry().map_or(Aabb::EMPTY, |g| g.bounds()),
        };
        self.placements().fold(Aabb::EMPTY, |bounds, (_, place)| {
            bounds.union(local.transformed(place))
        })
    }
    /// The number of points, segments, glyphs or triangles; nought for a
    /// source.
    pub fn len(&self) -> usize {
        match &self.content {
            Content::HeightGrid { grid, .. } => grid.len(),
            _ => self.geometry().map_or(0, |geometry| geometry.len()),
        }
    }
    pub fn is_empty(&self) -> bool {
        match &self.content {
            Content::Source { .. } => false,
            Content::HeightGrid { grid, .. } => grid.is_empty(),
            _ => self.len() == 0,
        }
    }
    /// Where element `index` is in the world: a point, the middle of a
    /// segment or of a triangle.
    pub fn position(&self, index: usize) -> Option<DVec3> {
        let local = match &self.content {
            Content::Points { cloud, .. } => cloud.position(index)?,
            Content::Glyphs { glyphs, .. } => glyphs.position(index)?,
            Content::Volume { volume, .. } => {
                let [nx, ny, _] = volume.dims();
                let grid = [index % nx, index / nx % ny, index / nx / ny];
                volume.origin() + (Vec3::from(grid.map(|v| v as f32)) * volume.spacing()).as_dvec3()
            }
            Content::Lines { lines, .. } => {
                let [a, b] = lines.segment(index)?;
                (a + b) * 0.5
            }
            Content::Mesh { .. } | Content::Solid { .. } => {
                let [a, b, c] = self.content.mesh()?.triangle(index)?;
                (a + b + c) / 3.
            }
            Content::HeightGrid { grid, style } => {
                let [columns, _] = grid.dims();
                let (x, y) = (index % (columns - 1), index / (columns - 1));
                let centre = grid.origin()
                    + DVec3::new(
                        (x as f64 + 0.5) * grid.spacing().x,
                        (y as f64 + 0.5) * grid.spacing().y,
                        0.,
                    );
                let (_, at) = grid.cell_at(centre)?;
                DVec3::new(at.x, at.y, at.z * style.exaggeration)
            }
            Content::Source { .. } => return None,
        };
        Some(self.transform.transform_point3(local))
    }
    pub fn point_style_mut(&mut self) -> Option<&mut PointStyle> {
        match &mut self.content {
            Content::Points { style, .. } => Some(style),
            Content::Source { style, .. } => Some(&mut style.points),
            _ => None,
        }
    }
    pub fn line_style_mut(&mut self) -> Option<&mut LineStyle> {
        match &mut self.content {
            Content::Lines { style, .. } => Some(style),
            Content::Source { style, .. } => Some(&mut style.lines),
            _ => None,
        }
    }
    pub fn glyph_style_mut(&mut self) -> Option<&mut GlyphStyle> {
        match &mut self.content {
            Content::Glyphs { style, .. } => Some(style),
            _ => None,
        }
    }
    pub fn mesh_style_mut(&mut self) -> Option<&mut MeshStyle> {
        match &mut self.content {
            Content::Mesh { style, .. } => Some(style),
            Content::Solid { style, .. } => Some(&mut style.mesh),
            Content::Source { style, .. } => Some(&mut style.mesh),
            _ => None,
        }
    }
}

/// An ordered list of layers, each with an id that survives reordering.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    layers: Vec<Layer>,
    next: u64,
    sections: Vec<Section>,
    selection: Arc<SelectionSet>,
    drapes: Vec<Drape>,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with(mut self, layer: Layer) -> Self {
        self.push(layer);
        self
    }
    /// Adds a layer on top and returns its id.
    pub fn push(&mut self, mut layer: Layer) -> LayerId {
        self.next += 1;
        layer.id = LayerId(self.next);
        self.layers.push(layer);
        LayerId(self.next)
    }
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }
    /// The sections that cut every layer marked `clipped`.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }
    pub fn set_sections(&mut self, sections: impl Into<Vec<Section>>) {
        self.sections = sections.into();
    }
    /// Textures projected onto chosen surface layers.
    pub fn drapes(&self) -> &[Drape] {
        &self.drapes
    }
    pub fn set_drapes(&mut self, drapes: impl Into<Vec<Drape>>) {
        self.drapes = drapes.into();
    }
    /// What renderers tint as selected.
    pub fn selection(&self) -> &SelectionSet {
        &self.selection
    }
    pub fn set_selection(&mut self, selection: impl Into<Arc<SelectionSet>>) {
        self.selection = selection.into();
    }
    pub fn layers_mut(&mut self) -> &mut [Layer] {
        &mut self.layers
    }
    pub fn find(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|layer| &*layer.name == name)
    }
    pub fn index_of(&self, id: LayerId) -> Option<usize> {
        self.layers.iter().position(|layer| layer.id == id)
    }
    pub fn get(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(self.index_of(id)?)
    }
    pub fn get_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        let index = self.index_of(id)?;
        self.layers.get_mut(index)
    }
    pub fn remove(&mut self, id: LayerId) -> Option<Layer> {
        Some(self.layers.remove(self.index_of(id)?))
    }
    /// Moves a layer to `index`, clamped to the end.
    pub fn move_to(&mut self, id: LayerId, index: usize) -> bool {
        let Some(layer) = self.remove(id) else {
            return false;
        };
        self.layers.insert(index.min(self.layers.len()), layer);
        true
    }
    fn shown(&self) -> impl Iterator<Item = &Layer> {
        self.layers.iter().filter(|layer| layer.visible)
    }
    /// The extent of the visible data; reference layers count only when
    /// nothing else is shown.
    pub fn bounds(&self) -> Aabb {
        let union = |reference: bool| {
            self.shown()
                .filter(|layer| layer.reference == reference && !layer.is_empty())
                .fold(Aabb::EMPTY, |bounds, layer| bounds.union(layer.bounds()))
        };
        let data = union(false);
        if data.is_empty() { union(true) } else { data }
    }
    /// The number of points in visible layers.
    pub fn point_count(&self) -> usize {
        self.count(|content| matches!(content, Content::Points { .. }))
    }
    /// The number of triangles in visible layers.
    pub fn triangle_count(&self) -> usize {
        self.count(|content| content.mesh().is_some())
    }
    fn count(&self, kind: impl Fn(&Content) -> bool) -> usize {
        self.shown()
            .filter(|layer| kind(&layer.content))
            .map(Layer::len)
            .sum()
    }
    /// The world Z range a `Height` colouring without a range spans.
    pub fn height_range(&self) -> [f64; 2] {
        let bounds = self.bounds();
        [bounds.min.z, bounds.max.z]
    }
    /// The ramp, range and title of the first visible ramp-coloured layer.
    pub fn legend(&self) -> Option<Legend> {
        let height = self.height_range();
        self.shown().find_map(|layer| match layer.content.color()? {
            ColorBy::Height { ramp, range } => Some(Legend {
                title: "Height".into(),
                ramp: ramp.clone(),
                range: range.unwrap_or(height),
            }),
            ColorBy::Attribute { name, ramp, range } => Some(Legend {
                title: name.clone(),
                ramp: ramp.clone(),
                range: range.or_else(|| {
                    let [low, high] = layer.content.attribute_range(name)?;
                    Some([low.into(), high.into()])
                })?,
            }),
            ColorBy::Magnitude { ramp, range } => Some(Legend {
                title: "Magnitude".into(),
                ramp: ramp.clone(),
                range: range.or_else(|| match &layer.content {
                    Content::Glyphs { glyphs, .. } => {
                        let [low, high] = glyphs.magnitude_range();
                        (low <= high).then(|| [low.into(), high.into()])
                    }
                    _ => None,
                })?,
            }),
            _ => None,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A unit block's eight corners and twelve outward triangles.
    pub(crate) fn block() -> Mesh {
        let corners: Vec<Vec3> = (0..8)
            .map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32))
            .collect();
        let faces = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let triangles: Vec<[u32; 3]> = faces
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .collect();
        Mesh::new(corners, triangles)
    }

    #[test]
    fn meshes_chunk_split_at_creases_and_derive_their_edges() {
        let grid = Mesh::grid(DVec3::ZERO, DVec2::ONE, [3, 3], &[0.; 9]);
        let creased = block().with_scalar("v", (0..8).map(|v| v as f32).collect::<Vec<_>>());
        let creased = creased.with_crease(0.5);
        // Mesh, vertices, then edges drawn by Feature, Boundary and All.
        for (name, mesh, vertices, edges) in [
            ("grid", grid, 9, [8, 8, 16]),
            ("block", block(), 8, [12, 0, 18]),
            ("creased block", creased.clone(), 24, [12, 0, 18]),
        ] {
            assert_eq!(mesh.positions().len(), vertices, "{name}");
            let found = [Edges::Feature, Edges::Boundary, Edges::All]
                .map(|mode| mesh.edges(mode).map_or(0, |e| e.segments().len()));
            assert_eq!(found, edges, "{name}");
            assert!(mesh.edges(Edges::None).is_none());
        }
        let face = creased.face_normal(0).unwrap();
        assert!(
            creased.triangles()[0]
                .iter()
                .all(|&v| creased.normals()[v as usize] == face)
        );
        let values = &creased.attribute("v").unwrap().values;
        assert!((0..24).all(|v| creased.positions()[v] == block().positions()[values[v] as usize]));
        let side = 182;
        let big = Mesh::grid(
            DVec3::new(5., 0., 0.),
            DVec2::ONE,
            [side, side],
            &vec![0.; side * side],
        );
        assert_eq!(big.chunk_count(), big.len().div_ceil(CHUNK_TRIANGLES));
        let joined = (0..big.chunk_count()).fold(Aabb::EMPTY, |b, c| b.union(big.chunk_bounds(c)));
        assert_eq!(joined, big.bounds());
    }

    #[test]
    fn ramps_interpolate_between_their_stops_and_clamp() {
        let custom = Ramp::custom([(1., [200, 0, 0]), (0.25, [0, 0, 100])]);
        let edited = graphite_ui::ColorRamp::new([
            (0., graphite_ui::gpui_kit::hsla(0., 0., 0., 1.)),
            (1., graphite_ui::gpui_kit::hsla(0., 0., 1., 1.)),
        ]);
        for (ramp, t, expected) in [
            (Ramp::Gray, 0., [0x1e, 0x1e, 0x1e]),
            (Ramp::Gray, 1., [0xf2, 0xf2, 0xf2]),
            (Ramp::Gray, 0.5, [0x88, 0x88, 0x88]),
            (Ramp::Gray, -3., [0x1e, 0x1e, 0x1e]),
            (Ramp::Gray, 7., [0xf2, 0xf2, 0xf2]),
            (Ramp::Viridis, 0., [0x44, 0x01, 0x54]),
            (Ramp::Viridis, 0.5, [0x21, 0x91, 0x8c]),
            (Ramp::Viridis, 1., [0xfd, 0xe7, 0x25]),
            (Ramp::Turbo, 1., [0x7a, 0x04, 0x03]),
            (custom.clone(), 0., [0, 0, 100]),
            (custom.clone(), 0.625, [100, 0, 50]),
            (custom, 1., [200, 0, 0]),
            (Ramp::custom([(0.5, [7, 8, 9])]), 0.9, [7, 8, 9]),
            (Ramp::from(&edited), 0.5, [128, 128, 128]),
        ] {
            assert_eq!(ramp.color(t), expected, "{ramp:?} at {t}");
        }
        assert_eq!(Ramp::Gray.table().len(), RAMP_STEPS);
    }

    #[test]
    fn bounds_cover_visible_placed_data_and_fall_back_to_reference_layers() {
        let far = DVec3::new(500_000., 6_000_000., 100.);
        let cloud = PointCloud::from_world(&[far, far + DVec3::new(2., 4., 6.)]);
        assert_eq!(cloud.origin(), far + DVec3::new(1., 2., 3.));
        let grid = LineSet::grid(DVec3::ZERO, 10., 5.);
        assert_eq!(grid.segments().len(), 10);
        assert_eq!(LineSet::bounding_box(cloud.bounds()).segments().len(), 12);
        let shift = DVec3::new(-500_000., -6_000_000., 0.);
        let mut scene = Scene::new()
            .with(
                Layer::points("cloud", cloud, PointStyle::default())
                    .transform(DAffine3::from_translation(shift)),
            )
            .with(Layer::lines("grid", grid, LineStyle::default()).reference());
        assert_eq!(scene.bounds().max, DVec3::new(2., 4., 106.));
        assert_eq!(scene.point_count(), 2);
        scene.layers_mut()[0].visible = false;
        assert_eq!(scene.bounds().max, DVec3::new(10., 10., 0.));
        scene.layers_mut()[1].visible = false;
        assert!(scene.bounds().is_empty());
    }

    #[test]
    fn layer_ids_survive_reordering_and_removal() {
        let layer = |name| Layer::lines(name, LineSet::new(Vec::new()), LineStyle::default());
        let mut scene = Scene::new().with(layer("a")).with(layer("b"));
        let c = scene.push(layer("c"));
        assert!(scene.move_to(c, 0));
        assert_eq!(scene.index_of(c), Some(0));
        let a = scene.layers()[1].id;
        assert_eq!(scene.remove(a).map(|l| l.name), Some("a".into()));
        let names: Vec<_> = scene.layers().iter().map(|l| &*l.name).collect();
        assert_eq!(names, ["c", "b"]);
        assert!(scene.get(a).is_none() && !scene.move_to(a, 0));
    }

    #[test]
    fn face_groups_name_their_triangles() {
        let flat = Mesh::grid(DVec3::ZERO, DVec2::ONE, [4, 2], &[0.; 8]);
        let grouped = flat.with_groups([(0, 7), (2, 9)]);
        for (triangle, id) in [
            (0, Some(7)),
            (1, Some(7)),
            (2, Some(9)),
            (5, Some(9)),
            (6, None),
        ] {
            assert_eq!(grouped.group(triangle), id, "{triangle}");
        }
        let ungrouped = Mesh::grid(DVec3::ZERO, DVec2::ONE, [2, 2], &[0.; 4]);
        assert_eq!(ungrouped.group(0), None);
    }

    #[test]
    fn a_height_grid_leaves_holes_and_faces_up() {
        let nan = f32::NAN;
        let heights = [0., 0., 0., 0., 1., nan, 0., 0., 0.];
        let mesh = Mesh::grid(DVec3::new(10., 20., 0.), DVec2::splat(2.), [3, 3], &heights);
        assert_eq!(
            mesh.len(),
            2 * 2,
            "the two cells touching the hole are left out"
        );
        assert_eq!(mesh.bounds().min, DVec3::new(10., 20., 0.));
        assert_eq!(mesh.triangle(0).unwrap()[0], DVec3::new(10., 20., 0.));
        let flat = Mesh::grid(DVec3::ZERO, DVec2::ONE, [2, 2], &[0.; 4]);
        assert!(flat.normals().iter().all(|n| n.distance(Vec3::Z) < 1e-6));
    }

    #[test]
    fn the_legend_resolves_the_range_a_ramp_spans() {
        let cloud = PointCloud::new(vec![Vec3::new(0., 0., -1.), Vec3::new(0., 0., 3.)])
            .with_scalar("Intensity", vec![0.25, 0.75]);
        let layer = |color| {
            let style = PointStyle { color, size: 2. };
            Scene::new().with(Layer::points("cloud", cloud.clone(), style))
        };
        let (ramp, name) = (Ramp::Viridis, Arc::<str>::from("Intensity"));
        let attribute = |name: &Arc<str>, range| ColorBy::Attribute {
            name: name.clone(),
            ramp: ramp.clone(),
            range,
        };
        for (color, expected) in [
            (ColorBy::Own, None),
            (
                ColorBy::Height {
                    ramp: ramp.clone(),
                    range: None,
                },
                Some(("Height", [-1., 3.])),
            ),
            (attribute(&name, None), Some(("Intensity", [0.25, 0.75]))),
            (
                attribute(&name, Some([0., 1.])),
                Some(("Intensity", [0., 1.])),
            ),
            (attribute(&"Missing".into(), None), None),
            (
                ColorBy::Magnitude {
                    ramp: ramp.clone(),
                    range: None,
                },
                None,
            ),
        ] {
            let legend = layer(color).legend();
            let found = legend.as_ref().map(|legend| (&*legend.title, legend.range));
            assert_eq!(found, expected);
        }
    }
}
