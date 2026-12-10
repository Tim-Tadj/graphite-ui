//! Solids and their caps: a solid is a mesh proven closed, and a cap is its
//! cross-section on a section plane, sliced from its triangles, chained
//! into loops and filled with holes. Caps are derived geometry: ordinary
//! mesh and line layers, so both renderers draw them alike and they can be
//! picked, snapped to and measured.
use crate::lines::{LineSet, LineStyle, Polyline};
use crate::scene::{Aabb, ColorBy, Content, Layer, LayerId, Mesh, MeshStyle, Rgb, Scene, Shading};
use crate::section::Section;
use crate::source::GeometrySource;
use glam::{DAffine3, DVec2, DVec3, DVec4, Vec3};
use lyon_tessellation::math::{Point, point};
use lyon_tessellation::path::Path;
use lyon_tessellation::{BuffersBuilder, FillOptions, FillTessellator, FillVertex, VertexBuffers};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

/// Why a mesh is not a solid: an edge of its vertex indices that does not
/// join exactly two faces wound the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SolidError {
    Empty,
    /// The edge borders one face only.
    Open([u32; 2]),
    /// The edge runs the same way in two faces, or joins more than two.
    Inconsistent([u32; 2]),
}

impl fmt::Display for SolidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the mesh has no triangles"),
            Self::Open([a, b]) => write!(f, "edge {a}-{b} borders one face only"),
            Self::Inconsistent([a, b]) => {
                write!(
                    f,
                    "edge {a}-{b} is wound the same way twice or shared by more than two faces"
                )
            }
        }
    }
}

impl std::error::Error for SolidError {}

/// A closed mesh: every edge joins exactly two faces with consistent
/// winding, so a plane through it has a well defined inside.
#[derive(Clone, Debug)]
pub struct Solid {
    mesh: Arc<Mesh>,
}

impl Solid {
    pub fn new(mesh: impl Into<Arc<Mesh>>) -> Result<Self, SolidError> {
        let mesh = mesh.into();
        if mesh.is_empty() {
            return Err(SolidError::Empty);
        }
        let mut edges: HashMap<[u32; 2], u32> = HashMap::with_capacity(mesh.len() * 3);
        for &[a, b, c] in mesh.triangles() {
            for edge in [[a, b], [b, c], [c, a]] {
                *edges.entry(edge).or_default() += 1;
            }
        }
        for (&[a, b], &count) in &edges {
            match edges.get(&[b, a]) {
                _ if count > 1 => return Err(SolidError::Inconsistent([a, b])),
                None => return Err(SolidError::Open([a, b])),
                Some(_) => {}
            }
        }
        Ok(Self { mesh })
    }
    pub fn mesh(&self) -> &Arc<Mesh> {
        &self.mesh
    }
    /// The cap `section` cuts in it, placed by `place`: fill, hatch and
    /// outline layers, as the viewport draws them, to export or measure.
    pub fn cap(&self, section: &Section, place: DAffine3, style: &CapStyle) -> Vec<Layer> {
        let source = CapSource {
            layer: LayerId::default(),
            name: "cap".into(),
            from: CapFrom::Solid(self.mesh.clone()),
            place,
            index: 0,
            section: *section,
            style: style.clone(),
        };
        Cap::build(source).layers
    }
}

/// Parallel lines over a cap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hatch {
    pub color: Rgb,
    /// World units between lines.
    pub spacing: f64,
    /// The lines' turn in the cut plane, in radians.
    pub angle: f64,
    /// Pixels.
    pub width: f32,
}

/// How cut faces are drawn.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct CapStyle {
    pub fill: Rgb,
    pub hatch: Option<Hatch>,
    pub outline: Option<LineStyle>,
}

impl Default for CapStyle {
    fn default() -> Self {
        Self {
            fill: [200, 80, 70],
            hatch: None,
            outline: Some(LineStyle::new([60, 30, 30], 1.5)),
        }
    }
}

impl CapStyle {
    pub fn new(fill: Rgb) -> Self {
        Self {
            fill,
            ..Self::default()
        }
    }
    pub fn hatch(mut self, hatch: Hatch) -> Self {
        self.hatch = Some(hatch);
        self
    }
    pub fn outline(mut self, outline: Option<LineStyle>) -> Self {
        self.outline = outline;
        self
    }
}

/// A solid's surfaces and its caps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SolidStyle {
    pub mesh: MeshStyle,
    pub cap: CapStyle,
}

impl SolidStyle {
    pub fn new(mesh: MeshStyle, cap: CapStyle) -> Self {
        Self { mesh, cap }
    }
}

/// Closed loops on a plane, in the coordinates of a placement, with the
/// plane's basis there.
pub(crate) struct Loops {
    pub(crate) loops: Vec<Vec<DVec3>>,
    pub(crate) basis: [DVec3; 3],
    pub(crate) center: DVec3,
}

/// The loops where `plane` (`normal·p + d`, world, kept where positive)
/// cuts `mesh` placed by `place`, or `None` when it misses.
pub(crate) fn slice(mesh: &Mesh, place: DAffine3, plane: DVec4) -> Option<Loops> {
    let world_bounds = mesh.bounds().transformed(place);
    let side = |p: DVec3| plane.truncate().dot(p) + plane.w;
    let corners = world_bounds.corners().map(side);
    if corners.iter().all(|d| *d >= 0.) || corners.iter().all(|d| *d < 0.) {
        return None;
    }
    // The plane in the mesh's offsets: distances there need no world maths.
    let local = place * DAffine3::from_translation(mesh.origin());
    let normal = local.matrix3.transpose() * plane.truncate();
    let shift = side(local.translation);
    let positions = mesh.positions();
    let distance = |i: u32| normal.dot(positions[i as usize].as_dvec3()) + shift;
    let triangles = mesh.triangles();
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(triangles.len() / 20_000 + 1);
    let per = triangles.len().div_ceil(workers);
    let one = |part: &[[u32; 3]]| {
        let mut found = Vec::new();
        for &[a, b, c] in part {
            let d = [distance(a), distance(b), distance(c)];
            let above = d.map(|d| d >= 0.);
            if above[0] == above[1] && above[1] == above[2] {
                continue;
            }
            let corner = [a, b, c];
            // The edge leaving the kept side, then the one entering it, so
            // that each crossing begins one segment and ends another.
            let (mut out, mut into) = (None, None);
            for i in 0..3 {
                let j = (i + 1) % 3;
                if above[i] && !above[j] {
                    out = Some((corner[i], corner[j], d[i], d[j]));
                } else if !above[i] && above[j] {
                    into = Some((corner[i], corner[j], d[i], d[j]));
                }
            }
            if let (Some(out), Some(into)) = (out, into) {
                found.push((out, into));
            }
        }
        found
    };
    let crossings: Vec<_> = if workers <= 1 {
        one(triangles)
    } else {
        std::thread::scope(|scope| {
            let handles: Vec<_> = triangles
                .chunks(per.max(1))
                .map(|part| scope.spawn(move || one(part)))
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    };
    let key = |(a, b, ..): (u32, u32, f64, f64)| if a < b { (a, b) } else { (b, a) };
    let at = |(a, b, da, db): (u32, u32, f64, f64)| {
        let (pa, pb) = (
            positions[a as usize].as_dvec3(),
            positions[b as usize].as_dvec3(),
        );
        pa + (pb - pa) * (da / (da - db))
    };
    let mut next: HashMap<(u32, u32), ((u32, u32), DVec3)> = HashMap::new();
    for (out, into) in &crossings {
        next.insert(key(*out), (key(*into), at(*into)));
    }
    let mut loops = Vec::new();
    while let Some(&start) = next.keys().next() {
        let mut ring = Vec::new();
        let mut current = start;
        while let Some((following, point)) = next.remove(&current) {
            ring.push(mesh.origin() + point);
            current = following;
        }
        if ring.len() >= 3 {
            loops.push(ring);
        }
    }
    let normal = normal.normalize_or(DVec3::Z);
    let u = normal.any_orthonormal_vector();
    let center = Aabb::from_points(loops.iter().flatten().copied()).center();
    Some(Loops {
        loops,
        basis: [u, normal.cross(u), normal],
        center,
    })
}

impl Loops {
    /// Exact loops on `plane`, in the coordinates they are given in.
    pub(crate) fn exact(loops: Vec<Vec<DVec3>>, plane: DVec4) -> Self {
        let normal = plane.truncate().normalize_or(DVec3::Z);
        let u = normal.any_orthonormal_vector();
        let center = Aabb::from_points(loops.iter().flatten().copied()).center();
        Self {
            loops: loops.into_iter().filter(|ring| ring.len() >= 3).collect(),
            basis: [u, normal.cross(u), normal],
            center,
        }
    }
    fn flat(&self, p: DVec3) -> DVec2 {
        let offset = p - self.center;
        DVec2::new(offset.dot(self.basis[0]), offset.dot(self.basis[1]))
    }
    fn lift(&self, p: DVec2, lift: f64) -> DVec3 {
        self.center + self.basis[0] * p.x + self.basis[1] * p.y + self.basis[2] * lift
    }

    /// The fill: loops triangulated even-odd, so holes and islands come out
    /// right, lifted `lift` off the plane towards the kept side.
    pub(crate) fn fill(&self, lift: f64) -> Option<Mesh> {
        let mut path = Path::builder();
        for ring in &self.loops {
            let mut points = ring.iter().map(|p| {
                let f = self.flat(*p);
                point(f.x as f32, f.y as f32)
            });
            path.begin(points.next()?);
            for p in points {
                path.line_to(p);
            }
            path.end(true);
        }
        let mut buffers: VertexBuffers<Point, u32> = VertexBuffers::new();
        FillTessellator::new()
            .tessellate_path(
                &path.build(),
                &FillOptions::even_odd(),
                &mut BuffersBuilder::new(&mut buffers, |v: FillVertex| v.position()),
            )
            .ok()?;
        if buffers.indices.is_empty() {
            return None;
        }
        let positions: Vec<DVec3> = buffers
            .vertices
            .iter()
            .map(|p| self.lift(DVec2::new(p.x.into(), p.y.into()), lift))
            .collect();
        let triangles: Vec<[u32; 3]> = buffers
            .indices
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]])
            .collect();
        let normals = vec![Vec3::Z; positions.len()];
        Some(Mesh::from_world(&positions, triangles).with_normals(normals))
    }

    /// Hatch lines clipped to the loops by the even-odd rule.
    pub(crate) fn hatch(&self, hatch: &Hatch, lift: f64) -> Vec<[DVec3; 2]> {
        let (sin, cos) = hatch.angle.sin_cos();
        let turn = |p: DVec2| DVec2::new(p.x * cos + p.y * sin, p.y * cos - p.x * sin);
        let back = |p: DVec2| DVec2::new(p.x * cos - p.y * sin, p.y * cos + p.x * sin);
        let edges: Vec<(DVec2, DVec2)> = self
            .loops
            .iter()
            .flat_map(|ring| {
                let flat: Vec<DVec2> = ring.iter().map(|p| turn(self.flat(*p))).collect();
                let n = flat.len();
                (0..n).map(move |i| (flat[i], flat[(i + 1) % n]))
            })
            .collect();
        let (low, high) = edges.iter().fold((f64::MAX, f64::MIN), |(l, h), (a, _)| {
            (l.min(a.y), h.max(a.y))
        });
        let spacing = hatch
            .spacing
            .max((high - low) / 2_000.)
            .max(f64::MIN_POSITIVE);
        let mut out = Vec::new();
        let mut y = (low / spacing).ceil() * spacing;
        while y <= high {
            let mut xs: Vec<f64> = edges
                .iter()
                .filter(|(a, b)| (a.y > y) != (b.y > y))
                .map(|(a, b)| a.x + (y - a.y) * (b.x - a.x) / (b.y - a.y))
                .collect();
            xs.sort_by(f64::total_cmp);
            for pair in xs.chunks_exact(2) {
                let ends = [pair[0], pair[1]].map(|x| self.lift(back(DVec2::new(x, y)), lift));
                out.push(ends);
            }
            y += spacing;
        }
        out
    }

    /// The loops as closed polylines, lifted like the fill.
    pub(crate) fn outline(&self, lift: f64) -> Vec<Polyline> {
        self.loops
            .iter()
            .map(|ring| {
                let points: Vec<DVec3> = ring
                    .iter()
                    .map(|p| self.lift(self.flat(*p), lift))
                    .collect();
                Polyline::new(points).closed()
            })
            .collect()
    }
}

/// What a cap is drawn from: a solid layer, its placement, and one of the
/// scene's sections.
#[derive(Clone, Debug)]
pub(crate) struct CapSource {
    pub(crate) layer: LayerId,
    pub(crate) name: Arc<str>,
    pub(crate) from: CapFrom,
    pub(crate) place: DAffine3,
    pub(crate) index: usize,
    pub(crate) section: Section,
    pub(crate) style: CapStyle,
}

/// What a cap is cut from: a solid's mesh, sliced here, or a source that
/// may answer with exact loops; until it does, or when it cannot, its
/// loaded solids are sliced instead.
#[derive(Clone, Debug)]
pub(crate) enum CapFrom {
    Solid(Arc<Mesh>),
    Source {
        source: Arc<dyn GeometrySource>,
        solids: Arc<[Arc<Mesh>]>,
    },
}

impl CapFrom {
    /// Whether `other` cuts the same thing; an exact cap does not depend on
    /// which of a source's solids are loaded.
    fn same(&self, other: &Self, exact: bool) -> bool {
        let meshes = |a: &[Arc<Mesh>], b: &[Arc<Mesh>]| {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
        };
        match (self, other) {
            (Self::Solid(a), Self::Solid(b)) => Arc::ptr_eq(a, b),
            (
                Self::Source { source, solids },
                Self::Source {
                    source: other,
                    solids: theirs,
                },
            ) => Arc::ptr_eq(source, other) && (exact || meshes(solids, theirs)),
            _ => false,
        }
    }
    /// The meshes sliced for the cap.
    fn meshes(&self) -> &[Arc<Mesh>] {
        match self {
            Self::Solid(mesh) => std::slice::from_ref(mesh),
            Self::Source { solids, .. } => solids,
        }
    }
}

impl CapSource {
    /// Whether `other` draws the same cap.
    fn same(&self, other: &Self, exact: bool) -> bool {
        self.slot() == other.slot()
            && self.from.same(&other.from, exact)
            && self.place == other.place
            && self.section == other.section
            && self.style == other.style
    }
    pub(crate) fn slot(&self) -> (LayerId, usize) {
        (self.layer, self.index)
    }
}

/// The caps `scene` wants: every visible, clipped solid or source by every
/// section; `solids` gives the solids a source layer has loaded.
pub(crate) fn wanted(scene: &Scene, solids: &dyn Fn(LayerId) -> Vec<Arc<Mesh>>) -> Vec<CapSource> {
    let mut out = Vec::new();
    for layer in scene.layers() {
        let (from, style) = match &layer.content {
            Content::Solid { solid, style } => (CapFrom::Solid(solid.mesh().clone()), &style.cap),
            Content::Source { source, style } => {
                let source = source.clone();
                let solids = solids(layer.id).into();
                (CapFrom::Source { source, solids }, &style.cap)
            }
            _ => continue,
        };
        if !layer.visible || !layer.clipped || layer.opacity <= 0. {
            continue;
        }
        for (index, section) in scene.sections().iter().enumerate() {
            out.push(CapSource {
                layer: layer.id,
                name: layer.name.clone(),
                from: from.clone(),
                place: layer.transform,
                index,
                section: *section,
                style: style.clone(),
            });
        }
    }
    out
}

/// A world plane in the coordinates of a layer placed by `place`.
pub(crate) fn local_plane(plane: DVec4, place: DAffine3) -> DVec4 {
    let normal = place.matrix3.transpose() * plane.truncate();
    normal.extend(plane.truncate().dot(place.translation) + plane.w)
}

/// A built cap: its fill, hatch and outline layers, sliced from triangles
/// or, when `exact`, from a source's own loops. `failed` marks a source
/// that could not section, whose sliced cap is kept.
#[derive(Clone, Debug)]
pub(crate) struct Cap {
    pub(crate) source: CapSource,
    pub(crate) layers: Vec<Layer>,
    pub(crate) failed: bool,
    pub(crate) exact: bool,
}

impl Cap {
    /// Slices every face of the section through the solids.
    pub(crate) fn build(source: CapSource) -> Self {
        let planes = source.section.cap_planes();
        let loops = (source.from.meshes().iter())
            .flat_map(|mesh| planes.iter().filter_map(|p| slice(mesh, source.place, *p)))
            .collect();
        Self::assemble(source, loops)
    }

    /// The fill, hatch and outline of `loops`. The fill is lifted a hair
    /// off each plane so that its own cut keeps it, and the lines a little
    /// further so they sit on it.
    pub(crate) fn assemble(source: CapSource, loops: Vec<Loops>) -> Self {
        let (mut fill, mut hatch, mut outline) = (Vec::new(), Vec::new(), Vec::new());
        for loops in loops {
            let reach = (loops.loops.iter().flatten())
                .map(|p| p.distance(loops.center))
                .fold(0., f64::max);
            let lift = reach.max(1e-6) * 2e-5;
            if let Some(mesh) = loops.fill(lift) {
                fill.push(mesh);
            }
            if let Some(style) = &source.style.hatch {
                hatch.extend(loops.hatch(style, lift * 2.));
            }
            outline.extend(loops.outline(lift * 2.));
        }
        let (place, name, style) = (source.place, &*source.name, &source.style);
        let mut layers = Vec::new();
        if let Some(mesh) = Mesh::merged(&fill) {
            let fill = MeshStyle::new(ColorBy::Uniform(style.fill), Shading::Unlit);
            layers.push(Layer::mesh(name, mesh, fill).transform(place));
        }
        if let (Some(style), false) = (&style.hatch, hatch.is_empty()) {
            let lines = LineStyle::new(style.color, style.width);
            let set = LineSet::from_world(&hatch);
            layers.push(Layer::lines(name, set, lines).transform(place).reference());
        }
        if let (Some(style), false) = (style.outline, outline.is_empty()) {
            let set = LineSet::from_polylines(outline);
            layers.push(Layer::lines(name, set, style).transform(place).reference());
        }
        Self {
            source,
            layers,
            failed: false,
            exact: false,
        }
    }
    /// The fill, which picks and snaps report as the cap.
    pub(crate) fn fill(&self) -> Option<&Arc<Mesh>> {
        self.layers.first().and_then(|layer| match &layer.content {
            Content::Mesh { mesh, .. } => Some(mesh),
            _ => None,
        })
    }
}

/// Built caps kept between frames.
#[derive(Clone, Debug, Default)]
pub(crate) struct Caps {
    built: Vec<Arc<Cap>>,
}

impl Caps {
    /// The caps to draw for `wanted`, standing in an older cap of the same
    /// solid and section for one not built yet, and what is still to build.
    pub(crate) fn lookup(&self, wanted: &[CapSource]) -> (Vec<Arc<Cap>>, Vec<CapSource>) {
        let (mut drawn, mut missing) = (Vec::new(), Vec::new());
        for source in wanted {
            match (self.built.iter()).find(|cap| cap.source.same(source, cap.exact)) {
                Some(cap) => drawn.push(cap.clone()),
                None => {
                    let stale = self.built.iter().find(|c| c.source.slot() == source.slot());
                    drawn.extend(stale.cloned());
                    missing.push(source.clone());
                }
            }
        }
        (drawn, missing)
    }
    /// Keeps `built` and drops caps whose solid and section are no longer
    /// wanted, or that a newer cap replaced.
    pub(crate) fn store(&mut self, built: Vec<Cap>, wanted: &[CapSource]) {
        let fresh: Vec<Arc<Cap>> = built.into_iter().map(Arc::new).collect();
        self.built.retain(|old| {
            wanted.iter().any(|w| w.slot() == old.source.slot())
                && !fresh
                    .iter()
                    .any(|new| new.source.slot() == old.source.slot())
        });
        self.built.extend(fresh);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A closed box from `low` to `high`, wound outwards.
    pub(crate) fn cube(low: DVec3, high: DVec3) -> Mesh {
        let corner = |i: usize| {
            DVec3::new(
                if i & 1 == 0 { low.x } else { high.x },
                if i & 2 == 0 { low.y } else { high.y },
                if i & 4 == 0 { low.z } else { high.z },
            )
        };
        let positions: Vec<DVec3> = (0..8).map(corner).collect();
        let quads = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        let triangles: Vec<[u32; 3]> = quads
            .iter()
            .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]])
            .collect();
        Mesh::from_world(&positions, triangles)
    }

    #[test]
    fn only_closed_consistent_meshes_are_solids() {
        let closed = cube(DVec3::ZERO, DVec3::ONE);
        let mut open = closed.triangles().to_vec();
        open.pop();
        let mut flipped = closed.triangles().to_vec();
        flipped[0].swap(1, 2);
        let rebuilt = |t: Vec<[u32; 3]>| {
            let world: Vec<DVec3> = closed
                .positions()
                .iter()
                .map(|p| closed.origin() + p.as_dvec3())
                .collect();
            Mesh::from_world(&world, t)
        };
        for (mesh, ok, case) in [
            (closed.clone(), true, "closed"),
            (rebuilt(open), false, "open"),
            (rebuilt(flipped), false, "flipped"),
        ] {
            assert_eq!(Solid::new(mesh).is_ok(), ok, "{case}");
        }
    }

    /// A cube of `side` from `low` with a cavity of half its side in the
    /// middle: the inner box turned inside out.
    pub(crate) fn shell(low: DVec3, side: f64) -> Mesh {
        let outer = cube(low, low + DVec3::splat(side));
        let inner = cube(low + side / 4., low + side * 0.75);
        let turned = inner
            .triangles()
            .iter()
            .map(|[a, b, c]| [a + 8, c + 8, b + 8]);
        let triangles: Vec<[u32; 3]> = outer.triangles().iter().copied().chain(turned).collect();
        let points: Vec<DVec3> = [&outer, &inner]
            .iter()
            .flat_map(|m| m.positions().iter().map(|p| m.origin() + p.as_dvec3()))
            .collect();
        Mesh::from_world(&points, triangles)
    }

    #[test]
    fn caps_fill_nested_and_holed_sections() {
        let far = DVec3::new(500_000., 6_400_000., 20.);
        let outer = cube(far, far + DVec3::splat(4.));
        let shell = shell(far, 4.);
        assert!(Solid::new(shell.clone()).is_ok());
        let plane = |z: f64| DVec4::new(0., 0., -1., far.z + z);
        for (mesh, z, loops, area) in [
            (&outer, 2., 1, 16.),
            (&shell, 2., 2, 12.),
            (&shell, 0.5, 1, 16.),
            (&outer, 5., 0, 0.),
        ] {
            let sliced = slice(mesh, DAffine3::IDENTITY, plane(z));
            let count = sliced.as_ref().map_or(0, |s| s.loops.len());
            assert_eq!(count, loops, "{z}");
            let filled = sliced.and_then(|s| s.fill(0.));
            let covered: f64 = filled.map_or(0., |fill| {
                (0..fill.len())
                    .filter_map(|i| fill.triangle(i))
                    .map(|[a, b, c]| (b - a).cross(c - a).length() / 2.)
                    .sum()
            });
            assert!((covered - area).abs() < 1e-3, "{z}: area {covered}");
        }
    }
}
