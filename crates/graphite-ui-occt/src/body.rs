//! A kernel shape and what the viewport draws of it.
use crate::ffi::bridge;
use cxx::UniquePtr;
use glam::{DVec3, DVec4};
use graphite_ui_3d::{Aabb, Element, Geometry, LineSet, Mesh, Pick, PointCloud, Polyline, Solid};
use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

/// What the kernel reported when it could not do what was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OcctError(pub String);

impl fmt::Display for OcctError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for OcctError {}

impl From<cxx::Exception> for OcctError {
    fn from(error: cxx::Exception) -> Self {
        Self(error.what().to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TopoKind {
    Face,
    Edge,
    Vertex,
}

/// A face, edge or vertex of a body, by its index in the kernel's map of
/// that kind, which only the shape decides: it is the same at every level
/// of tessellation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TopoId {
    pub kind: TopoKind,
    pub index: u32,
}

impl TopoId {
    pub fn face(index: u32) -> Self {
        Self {
            kind: TopoKind::Face,
            index,
        }
    }
    pub fn edge(index: u32) -> Self {
        Self {
            kind: TopoKind::Edge,
            index,
        }
    }
    pub fn vertex(index: u32) -> Self {
        Self {
            kind: TopoKind::Vertex,
            index,
        }
    }
    /// The caller id it travels as in face groups and polyline ids.
    pub fn to_id(self) -> u64 {
        let kind = match self.kind {
            TopoKind::Face => 0,
            TopoKind::Edge => 1,
            TopoKind::Vertex => 2,
        };
        kind << 32 | u64::from(self.index)
    }
    pub fn from_id(id: u64) -> Option<Self> {
        let index = u32::try_from(id & u64::from(u32::MAX)).ok()?;
        let kind = match id >> 32 {
            0 => TopoKind::Face,
            1 => TopoKind::Edge,
            2 => TopoKind::Vertex,
            _ => return None,
        };
        Some(Self { kind, index })
    }
    /// The triangles of this face in `mesh`, a tessellation of its body, to
    /// select or highlight it.
    pub fn triangles(self, mesh: &Mesh) -> Option<std::ops::Range<usize>> {
        let groups = mesh.groups();
        let at = groups.iter().position(|(_, id)| *id == self.to_id())?;
        let end = groups
            .get(at + 1)
            .map_or(mesh.len(), |(start, _)| *start as usize);
        Some(groups[at].0 as usize..end)
    }
}

/// A body at one chord tolerance: its faces as a solid, or as a mesh when
/// the shape is not closed, its edges as polylines and its vertices as
/// points, each tagged with its [`TopoId`].
#[derive(Clone, Debug)]
pub struct BodyMesh {
    pub faces: Geometry,
    /// Faces the kernel could not mesh at this tolerance.
    pub missing_faces: u32,
}

/// An exact section outline and the face it cuts.
#[derive(Clone, Debug, PartialEq)]
pub struct Outline {
    pub points: Vec<DVec3>,
    pub face: Option<TopoId>,
}

/// An immutable kernel shape. Cloning shares it; operations make new
/// bodies and never change their inputs.
#[derive(Clone)]
pub struct Body {
    shape: Arc<UniquePtr<bridge::Shape>>,
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Body")
            .field("faces", &self.count(TopoKind::Face))
            .field("edges", &self.count(TopoKind::Edge))
            .finish()
    }
}

fn path_str(path: &Path) -> Result<&str, OcctError> {
    path.to_str()
        .ok_or_else(|| OcctError(format!("{} is not UTF-8", path.display())))
}

fn points(flat: &[f64]) -> impl Iterator<Item = DVec3> + '_ {
    flat.chunks_exact(3).map(|p| DVec3::new(p[0], p[1], p[2]))
}

fn kind_code(kind: TopoKind) -> u8 {
    match kind {
        TopoKind::Face => 0,
        TopoKind::Edge => 1,
        TopoKind::Vertex => 2,
    }
}

impl Body {
    fn wrap(shape: UniquePtr<bridge::Shape>) -> Self {
        Self {
            shape: Arc::new(shape),
        }
    }
    fn shape(&self) -> &bridge::Shape {
        (*self.shape).as_ref().expect("made non-null")
    }
    pub fn read_step(path: impl AsRef<Path>) -> Result<Self, OcctError> {
        Ok(Self::wrap(bridge::read_step(path_str(path.as_ref())?)?))
    }
    pub fn read_brep(path: impl AsRef<Path>) -> Result<Self, OcctError> {
        Ok(Self::wrap(bridge::read_brep(path_str(path.as_ref())?)?))
    }
    pub fn write_brep(&self, path: impl AsRef<Path>) -> Result<(), OcctError> {
        Ok(bridge::write_brep(self.shape(), path_str(path.as_ref())?)?)
    }
    /// A box from `low` with sides `size`: a primitive for examples and tests.
    pub fn cuboid(low: DVec3, size: DVec3) -> Result<Self, OcctError> {
        let shape = bridge::make_box(low.x, low.y, low.z, size.x, size.y, size.z)?;
        Ok(Self::wrap(shape))
    }
    /// A cylinder standing on `base` along +Z.
    pub fn cylinder(base: DVec3, radius: f64, height: f64) -> Result<Self, OcctError> {
        let shape = bridge::make_cylinder(base.x, base.y, base.z, radius, height)?;
        Ok(Self::wrap(shape))
    }
    pub fn sphere(center: DVec3, radius: f64) -> Result<Self, OcctError> {
        let shape = bridge::make_sphere(center.x, center.y, center.z, radius)?;
        Ok(Self::wrap(shape))
    }
    fn boolean(&self, other: &Self, op: u8) -> Result<Self, OcctError> {
        Ok(Self::wrap(bridge::boolean(
            self.shape(),
            other.shape(),
            op,
        )?))
    }
    /// The kernel's union, run on the calling thread; wrap it in a `Job`
    /// to keep it off the UI thread.
    pub fn union(&self, other: &Self) -> Result<Self, OcctError> {
        self.boolean(other, 0)
    }
    pub fn subtract(&self, other: &Self) -> Result<Self, OcctError> {
        self.boolean(other, 1)
    }
    pub fn intersect(&self, other: &Self) -> Result<Self, OcctError> {
        self.boolean(other, 2)
    }
    pub fn count(&self, kind: TopoKind) -> u32 {
        bridge::count(self.shape(), kind_code(kind))
    }
    pub fn volume(&self) -> f64 {
        bridge::volume(self.shape())
    }
    /// Whether the kernel's checker finds the shape sound.
    pub fn is_valid(&self) -> bool {
        bridge::is_valid(self.shape())
    }
    fn extent(&self, kind: u8, index: u32) -> Option<Aabb> {
        let e = bridge::extent(self.shape(), kind, index);
        e.found.then(|| Aabb {
            min: DVec3::new(e.min_x, e.min_y, e.min_z),
            max: DVec3::new(e.max_x, e.max_y, e.max_z),
        })
    }
    pub fn bounds(&self) -> Aabb {
        self.extent(0, u32::MAX).unwrap_or(Aabb::EMPTY)
    }
    /// The bounds of one face, edge or vertex, to fit or frame it.
    pub fn bounds_of(&self, id: TopoId) -> Option<Aabb> {
        self.extent(kind_code(id.kind), id.index)
    }

    /// The faces meshed within `tolerance` of the surface and `angle`
    /// radians between neighbouring normals. Points on edges are shared
    /// by the faces that meet there, so a closed body yields a [`Solid`]
    /// with one face group per face.
    pub fn mesh(&self, tolerance: f64, angle: f64) -> Result<BodyMesh, OcctError> {
        let faces = bridge::tessellate(self.shape(), tolerance, angle)?;
        let mut welded: Vec<DVec3> = Vec::new();
        let mut seen: HashMap<[u64; 3], u32> = HashMap::new();
        let index: Vec<u32> = points(&faces.positions)
            .map(|p| {
                // -0 and +0 are one place.
                let key = (p + DVec3::ZERO).to_array().map(f64::to_bits);
                *seen.entry(key).or_insert_with(|| {
                    welded.push(p);
                    welded.len() as u32 - 1
                })
            })
            .collect();
        let (mut triangles, mut groups) = (Vec::new(), Vec::new());
        for (run, &face) in faces.faces.iter().enumerate() {
            let start = faces.starts[run] as usize;
            let end = faces
                .starts
                .get(run + 1)
                .map_or(faces.triangles.len() / 3, |e| *e as usize);
            groups.push((triangles.len() as u32, TopoId::face(face).to_id()));
            for t in start..end {
                let corners = [0, 1, 2].map(|k| index[faces.triangles[t * 3 + k] as usize]);
                let [a, b, c] = corners;
                if a != b && b != c && c != a {
                    triangles.push(corners);
                }
            }
        }
        // Faces whose triangles all collapsed leave an empty group.
        groups.dedup_by(|later, earlier| {
            later.0 == earlier.0 && {
                *earlier = *later;
                true
            }
        });
        let mesh = Arc::new(Mesh::from_world(&welded, triangles).with_groups(groups));
        let faces_geometry = match Solid::new(mesh.clone()) {
            Ok(solid) => Geometry::Solid(Arc::new(solid)),
            Err(_) => Geometry::Mesh(mesh),
        };
        Ok(BodyMesh {
            faces: faces_geometry,
            missing_faces: faces.missing,
        })
    }

    /// Every edge as a polyline within `tolerance`, its id the edge's
    /// [`TopoId`].
    pub fn edges(&self, tolerance: f64, angle: f64) -> Result<LineSet, OcctError> {
        let lines = bridge::edges(self.shape(), tolerance, angle)?;
        Ok(LineSet::from_polylines(polylines(&lines, TopoId::edge)))
    }

    /// Every vertex, at its index.
    pub fn vertices(&self) -> PointCloud {
        let flat = bridge::vertices(self.shape());
        PointCloud::from_world(&points(&flat).collect::<Vec<_>>())
    }

    /// The kernel's exact section by `plane` (`normal·p + d`), as outlines
    /// within `tolerance`, each with the face it cuts.
    pub fn section(&self, plane: DVec4, tolerance: f64) -> Result<Vec<Outline>, OcctError> {
        let [a, b, c, d] = plane.to_array();
        let lines = bridge::section(self.shape(), a, b, c, d, tolerance)?;
        Ok((0..lines.ids.len())
            .map(|line| Outline {
                points: line_points(&lines, line).collect(),
                face: (lines.ids[line] != u32::MAX).then(|| TopoId::face(lines.ids[line])),
            })
            .collect())
    }

    /// The section's outlines joined end to end into closed loops, as a
    /// [`GeometrySource`](graphite_ui_3d::GeometrySource) answers `section`.
    pub fn section_loops(
        &self,
        plane: DVec4,
        tolerance: f64,
    ) -> Result<Vec<Vec<DVec3>>, OcctError> {
        let outlines = self.section(plane, tolerance)?;
        let close = (self.bounds().max - self.bounds().min).length() * 1e-7 + tolerance * 1e-3;
        Ok(chain(
            outlines.into_iter().map(|o| o.points).collect(),
            close,
        ))
    }

    /// The face, edge or vertex a pick on this body's layers names.
    pub fn resolve(&self, pick: &Pick) -> Option<TopoId> {
        match pick.element {
            Element::Triangle(_) | Element::Segment { .. } => TopoId::from_id(pick.id?),
            Element::Point(index) => {
                let index = u32::try_from(index).ok()?;
                (index < self.count(TopoKind::Vertex)).then(|| TopoId::vertex(index))
            }
            _ => None,
        }
    }
}

fn line_points(lines: &bridge::Polylines, line: usize) -> impl Iterator<Item = DVec3> + '_ {
    let (start, end) = (lines.starts[line] as usize, lines.starts[line + 1] as usize);
    points(&lines.points[start * 3..end * 3])
}

fn polylines<'a>(
    lines: &'a bridge::Polylines,
    id: fn(u32) -> TopoId,
) -> impl Iterator<Item = Polyline> + 'a {
    (0..lines.ids.len())
        .map(move |line| {
            Polyline::new(line_points(lines, line).collect::<Vec<_>>())
                .id(id(lines.ids[line]).to_id())
        })
        .filter(|line| line.points.len() >= 2)
}

/// Joins pieces whose ends meet within `close` into closed loops; pieces
/// that never close are dropped.
pub(crate) fn chain(mut pieces: Vec<Vec<DVec3>>, close: f64) -> Vec<Vec<DVec3>> {
    let near = |a: DVec3, b: DVec3| a.distance(b) <= close;
    let mut loops = Vec::new();
    while let Some(mut ring) = pieces.pop() {
        while ring.len() > 1 && !near(ring[0], ring[ring.len() - 1]) {
            let end = ring[ring.len() - 1];
            let Some(at) = pieces
                .iter()
                .position(|p| near(p[0], end) || near(p[p.len() - 1], end))
            else {
                break;
            };
            let mut next = pieces.swap_remove(at);
            if !near(next[0], end) {
                next.reverse();
            }
            ring.extend(next.into_iter().skip(1));
        }
        if ring.len() > 3 && near(ring[0], ring[ring.len() - 1]) {
            ring.pop();
            loops.push(ring);
        }
    }
    loops
}
