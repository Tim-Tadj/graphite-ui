//! Geometry a layer loads on demand: a tree of nodes, each with bounds, a
//! geometric error and content of any kind, in the spirit of 3D Tiles. The
//! viewport asks for the nodes it wants and draws those that have arrived;
//! the rest are reported `Pending`. Where the data comes from is the
//! source's business.
use crate::cloud::PointCloud;
use crate::glyph::GlyphSet;
use crate::lines::LineSet;
use crate::scene::{Aabb, Mesh};
use crate::solid::Solid;
use crate::volume::Volume;
use glam::{DVec3, DVec4};
use graphite_ui::gpui_kit::BackgroundExecutor;
use graphite_ui_view::Job;
use std::fmt::Debug;
use std::sync::Arc;

/// Identifies a node within its source.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u64);

/// Whether a node's children replace it when drawn or add to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Refine {
    #[default]
    Replace,
    Add,
}

/// One node of a source's tree, before its content is loaded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SourceNode {
    pub id: NodeId,
    pub bounds: Aabb,
    /// How far, in world units, its content may be from the full detail.
    pub error: f64,
    pub refine: Refine,
}

/// One geometry of any kind, behind `Arc`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Geometry {
    Points(Arc<PointCloud>),
    Lines(Arc<LineSet>),
    Mesh(Arc<Mesh>),
    Glyphs(Arc<GlyphSet>),
    /// Values on a grid, drawn by its layer's `VolumeStyle`.
    Volume(Arc<Volume>),
    /// A closed mesh: drawn as its surface and, where sections cut it,
    /// capped from its triangles until the source's exact loops arrive.
    Solid(Arc<Solid>),
}

impl Geometry {
    pub fn bounds(&self) -> Aabb {
        match self {
            Self::Points(cloud) => cloud.bounds(),
            Self::Lines(lines) => lines.bounds(),
            Self::Mesh(mesh) => mesh.bounds(),
            Self::Glyphs(glyphs) => glyphs.bounds(),
            Self::Volume(volume) => volume.bounds(),
            Self::Solid(solid) => solid.mesh().bounds(),
        }
    }
    /// Points, segments, glyphs, triangles or grid points.
    pub fn len(&self) -> usize {
        match self {
            Self::Points(cloud) => cloud.len(),
            Self::Lines(lines) => lines.segments().len(),
            Self::Mesh(mesh) => mesh.len(),
            Self::Glyphs(glyphs) => glyphs.len(),
            Self::Volume(volume) => volume.len(),
            Self::Solid(solid) => solid.mesh().len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// What it weighs in memory, for a cache's budget.
    pub fn bytes(&self) -> usize {
        match self {
            Self::Points(cloud) => cloud.len() * 20,
            Self::Lines(lines) => lines.segments().len() * 28,
            Self::Mesh(mesh) => {
                let uvs = mesh.uvs().map_or(0, |uvs| uvs.len() * 8);
                mesh.positions().len() * 28 + mesh.len() * 12 + uvs
            }
            Self::Glyphs(glyphs) => glyphs.len() * 32,
            Self::Volume(volume) => volume.level_bytes(0),
            Self::Solid(solid) => Self::Mesh(solid.mesh().clone()).bytes(),
        }
    }
    /// A mesh's or a solid's surface.
    pub fn surface(&self) -> Option<&Arc<Mesh>> {
        match self {
            Self::Mesh(mesh) => Some(mesh),
            Self::Solid(solid) => Some(solid.mesh()),
            _ => None,
        }
    }
    /// What is drawn: a solid's surface stands for it.
    pub(crate) fn drawn(self) -> Self {
        match self {
            Self::Solid(solid) => Self::Mesh(solid.mesh().clone()),
            other => other,
        }
    }
}

/// A tree of nodes loaded asynchronously. Every call returns a [`Job`], so
/// a source may read files, query a server or compute, off the UI thread.
pub trait GeometrySource: Debug + Send + Sync + 'static {
    /// The top of the tree, known without loading anything.
    fn root(&self) -> SourceNode;
    fn children(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>>;
    fn load(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Geometry>;
    /// The bounds of the element a caller id names, for fitting and selection
    /// over nodes that are not loaded.
    fn locate(&self, _id: u64, executor: &BackgroundExecutor) -> Job<Option<Aabb>> {
        Job::spawn(executor, |_| Some(None))
    }
    /// The exact closed loops where `plane` cuts the source's solids, in
    /// the source's coordinates; the plane is `normal·p + d` there, kept
    /// where positive. `None` when the source cannot section, as by
    /// default; a job that ends without loops has failed.
    fn section(
        &self,
        _plane: DVec4,
        _executor: &BackgroundExecutor,
    ) -> Option<Job<Vec<Vec<DVec3>>>> {
        None
    }
    /// The viewport's clock moved to `time` seconds: the nodes whose
    /// content or children changed, to load again. None by default.
    fn set_time(&self, _time: f64) -> Vec<NodeId> {
        Vec::new()
    }
}

/// A source over geometry already in memory: a root and children added in
/// any shape of tree.
#[derive(Clone, Debug)]
pub struct MemorySource {
    nodes: Vec<(SourceNode, Option<NodeId>, Geometry)>,
}

impl MemorySource {
    /// A tree of one node holding `geometry`.
    pub fn new(geometry: Geometry) -> Self {
        let root = SourceNode {
            id: NodeId(0),
            bounds: geometry.bounds(),
            error: 0.,
            refine: Refine::Replace,
        };
        Self {
            nodes: vec![(root, None, geometry)],
        }
    }
    /// Adds a node under `parent` and returns its id.
    pub fn add(
        &mut self,
        parent: NodeId,
        error: f64,
        refine: Refine,
        geometry: Geometry,
    ) -> NodeId {
        let id = NodeId(self.nodes.len() as u64);
        let node = SourceNode {
            id,
            bounds: geometry.bounds(),
            error,
            refine,
        };
        self.nodes.push((node, Some(parent), geometry));
        id
    }
    /// Replaces the root's description, such as its error, keeping its
    /// geometry and children.
    pub fn set_root(&mut self, root: SourceNode) {
        self.nodes[0].0 = root;
    }
    pub(crate) fn geometry(&self, node: NodeId) -> Option<Geometry> {
        let (_, _, geometry) = self.nodes.get(node.0 as usize)?;
        Some(geometry.clone())
    }
}

impl GeometrySource for MemorySource {
    fn root(&self) -> SourceNode {
        self.nodes[0].0
    }
    fn children(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>> {
        let found = self
            .nodes
            .iter()
            .filter(|(_, parent, _)| *parent == Some(node))
            .map(|(child, ..)| *child)
            .collect();
        Job::spawn(executor, move |_| Some(found))
    }
    fn load(&self, node: NodeId, executor: &BackgroundExecutor) -> Job<Geometry> {
        let geometry = self.geometry(node);
        Job::spawn(executor, move |_| geometry)
    }
}
