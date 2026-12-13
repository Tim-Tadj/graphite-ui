//! The planner: a pure function from a scene and a view to the draw list
//! both renderers draw. It culls chunks by their bounds, thins point chunks
//! to their footprint and to the frame's budget, resolves styles to ramp
//! tables, assigns pick ids and fits the depth range to what is left.
use crate::camera::{Camera, Projection};
use crate::glyph::GlyphDraw;
use crate::lines::{CHUNK_SEGMENTS, LineSet, LineUnit};
use crate::render::Span;
use crate::scene::{
    Aabb, CHUNK_TRIANGLES, ColorBy, Content, Layer, LayerId, Mesh, Rgb, Scene, Shading,
};
use crate::section::Cuts;
use crate::selection::Ranges;
use crate::source::{Geometry, NodeId, Refine, SourceNode};
use crate::terrain::LEVELS;
use crate::texture::{MAX_SLOTS, TextureDraw};
use crate::volume::{LevelView, VolumeDraw, VolumeMode, VolumeStyle, slice_polygon};
use glam::{DAffine3, DVec2, DVec3};
use graphite_ui_view::{
    Budgets, CacheKey, Capabilities, Cause, Degraded, LoadStatus, LodPolicy, PlanMode, Quality,
    SourceCache, Support,
};
use std::collections::BinaryHeap;
use std::sync::Arc;

/// Splats of a thinned frame grow by the root of the thinning, to at most
/// this, so a moving view stays filled.
const MAX_GROWTH: f32 = 2.5;
/// Frame pixels beyond the edge where a chunk still counts as seen: the
/// widest splat.
const MARGIN: f64 = 32.;

/// The capability a renderer declares `Reduced` when it ray-marches only at
/// rest and at a fraction of the pixels, as the CPU does.
pub const RAY_MARCH: &str = "ray-march";

/// What drawing one element of each kind costs, in the units the `Pacer`
/// learns per millisecond.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct CostModel {
    pub point: f64,
    pub segment: f64,
    pub triangle: f64,
    /// One glyph: a few dozen instanced triangles.
    pub glyph: f64,
    /// One slice through a volume, or one volume's ray-march.
    pub volume: f64,
    /// A thinned frame keeps at least this many points, so a view stays
    /// legible and a frame's fixed cost is not mistaken for a slow one.
    pub min_points: usize,
}

impl Default for CostModel {
    fn default() -> Self {
        Self {
            point: 1.,
            segment: 2.,
            triangle: 2.,
            glyph: 24.,
            volume: 100_000.,
            min_points: 250_000,
        }
    }
}

/// The pass an item is drawn in; passes run in this order over one depth
/// buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Pass {
    /// Points, then surfaces, glyphs and slices.
    Opaque,
    Lines,
    /// Layers with an opacity below one, blended by weight over what the
    /// passes before left, in any order.
    Transparent,
    /// Ray-marched volumes, ending at what the passes before left.
    Volumes,
}

/// A colouring resolved for drawing: ramps are tables of
/// [`RAMP_STEPS`](crate::RAMP_STEPS) colours over a known range.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Coloring {
    Uniform(Rgb),
    /// The geometry's own colours.
    Own,
    /// World Z.
    Height {
        table: Arc<[Rgb]>,
        range: [f64; 2],
    },
    /// The attribute at `index` among the geometry's attributes.
    Attribute {
        index: usize,
        table: Arc<[Rgb]>,
        range: [f64; 2],
    },
    /// Each glyph's vector length.
    Magnitude {
        table: Arc<[Rgb]>,
        range: [f64; 2],
    },
}

/// A line style resolved for drawing: lengths in frame pixels, or in world
/// units where flagged.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineDraw {
    /// The width in `DrawStyle::size` is in world units.
    pub world_width: bool,
    /// On and off lengths in turn; all zero is solid.
    pub dashes: [f32; 4],
    pub world_dashes: bool,
    /// Arrowheads at the start and end of each polyline.
    pub arrows: [bool; 2],
    /// A head's length, in the width's unit.
    pub arrow_length: f32,
}

/// A style resolved for drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawStyle {
    pub color: Coloring,
    /// A point's diameter or a line's width, in frame pixels unless the
    /// line's width is in world units.
    pub size: f32,
    pub shading: Shading,
    pub opacity: f32,
    pub line: LineDraw,
    pub glyph: GlyphDraw,
    pub volume: VolumeDraw,
    /// Textures laid over a surface in order, at most [`MAX_SLOTS`].
    pub textures: Arc<[TextureDraw]>,
}

/// One chunk of one layer's geometry, ready to draw.
#[derive(Clone, Debug)]
pub struct DrawItem {
    /// The layer's index in the planned scene, and its id.
    pub layer: usize,
    pub id: LayerId,
    pub name: Arc<str>,
    /// The source node it came from, for a streamed layer.
    pub node: Option<NodeId>,
    /// The layer's instance it draws, if the layer has instances.
    pub instance: Option<usize>,
    pub geometry: Geometry,
    /// A point cloud's chunk, a line set's, whose segments start at
    /// `chunk * CHUNK_SEGMENTS`, or a mesh's, at `chunk * CHUNK_TRIANGLES`.
    pub chunk: usize,
    /// How many elements to draw: a prefix of a point chunk, all of others.
    pub count: usize,
    pub pass: Pass,
    /// From the chunk's offsets to the world less the eye, so renderers stay
    /// in `f32` near the eye wherever the data is.
    pub eye_relative: DAffine3,
    pub style: DrawStyle,
    /// The pick id of its first element.
    pub pick_base: u32,
    pub pickable: bool,
    /// Whether the list's cuts may remove part of it; chunks they keep
    /// whole are not tested.
    pub clipped: bool,
    /// Which of a mesh's coarser levels it draws, nought for the mesh.
    pub lod: usize,
    /// Its layer's data changes often, so renderers rewrite it in place.
    pub dynamic: bool,
}

impl DrawItem {
    /// The layer's index of the element in `slot` of this item.
    pub fn element(&self, slot: usize) -> usize {
        match &self.geometry {
            Geometry::Points(cloud) => cloud.chunks()[self.chunk].index(slot),
            Geometry::Glyphs(glyphs) => glyphs.points().chunks()[self.chunk].index(slot),
            Geometry::Lines(_) => self.chunk * CHUNK_SEGMENTS + slot,
            Geometry::Mesh(_) | Geometry::Solid(_) => self.chunk * CHUNK_TRIANGLES + slot,
            Geometry::Volume(_) => slot,
        }
    }
}

impl DrawItem {
    /// In a height grid's tile, the group naming the cell under the
    /// triangle in `slot`, and the tile's stride level.
    pub(crate) fn cell(&self, slot: usize) -> Option<(u64, usize)> {
        let (Geometry::Mesh(mesh), Some(NodeId(node))) = (&self.geometry, self.node) else {
            return None;
        };
        let group = mesh.group(self.chunk * CHUNK_TRIANGLES + slot)?;
        Some((group, (node >> 32) as usize))
    }
}

/// Elements and chunks of one kind.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KindStats {
    /// In visible layers.
    pub elements: usize,
    /// Planned to draw.
    pub planned: usize,
    pub chunks: usize,
    pub culled: usize,
    /// Planned to draw.
    pub drawn_chunks: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlanStats {
    pub points: KindStats,
    pub lines: KindStats,
    pub meshes: KindStats,
    pub glyphs: KindStats,
    /// Slices and ray-marches.
    pub volumes: KindStats,
    /// Cost units planned.
    pub cost: f64,
    /// Cost units of visible elements left out to fit the budget.
    pub deferred_cost: f64,
    /// The share of the points and glyphs in view that are drawn, 0 to 1.
    pub share: f64,
    pub rested: bool,
    /// Set by whoever timed the plan.
    pub plan_ms: f32,
}

/// The frame a plan is for, with its depth range once planned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlanView {
    pub camera: Camera,
    /// The frame in device pixels, and device pixels per logical pixel.
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    /// The perspective near plane, fitted to the planned items.
    pub near: f64,
    /// The nearest and farthest depth of the planned items.
    pub depth: [f64; 2],
}

impl PlanView {
    pub fn new(camera: Camera, width: u32, height: u32, scale: f32) -> Self {
        Self {
            camera,
            width,
            height,
            scale,
            near: 1.,
            depth: [1., 1.],
        }
    }
    fn size(&self) -> DVec2 {
        DVec2::new(self.width.into(), self.height.into())
    }
}

/// What a frame draws: the view, the items in drawing order with their pick
/// spans, statistics, what was left out and the source nodes wanted.
#[derive(Clone, Debug)]
pub struct DrawList {
    pub view: PlanView,
    pub items: Vec<DrawItem>,
    /// One per item, in the same order.
    pub spans: Vec<Span>,
    /// Ids below this are points, which take and cast eye-dome shade.
    pub lit_below: u32,
    pub stats: PlanStats,
    pub quality: Quality,
    /// Source nodes to load, most important first.
    pub wanted: Vec<NodeKey>,
    /// Source nodes whose children the planner would descend into, once
    /// they are listed.
    pub listing: Vec<NodeKey>,
    /// The scene's sections, for items marked `clipped`.
    pub cuts: Cuts,
    /// Selected pick ids, one bit each, 32 to a word; empty when nothing
    /// is selected.
    pub selected: Arc<[u32]>,
    /// Ray-marches left for the view at rest: not drawn, but still picked.
    pub unmarched: Vec<DrawItem>,
}

/// A node of a streamed layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeKey {
    pub layer: LayerId,
    pub node: NodeId,
}

impl CacheKey for NodeKey {}

/// The loaded nodes of streamed layers, as the planner reads them.
pub trait NodeLookup {
    fn node(&self, key: &NodeKey) -> Option<Geometry>;
    /// The children of a node, once listed.
    fn children(&self, _key: &NodeKey) -> Option<Arc<[SourceNode]>> {
        None
    }
    /// Whether the node's last load failed.
    fn failed(&self, _key: &NodeKey) -> bool {
        false
    }
}

impl NodeLookup for () {
    fn node(&self, _: &NodeKey) -> Option<Geometry> {
        None
    }
}

impl NodeLookup for SourceCache<NodeKey, Geometry> {
    fn node(&self, key: &NodeKey) -> Option<Geometry> {
        self.get(key).cloned()
    }
    fn failed(&self, key: &NodeKey) -> bool {
        matches!(self.status(key), Some(LoadStatus::Failed(_)))
    }
}

/// The kinds, as statistics and capabilities name them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Points,
    Lines,
    Meshes,
    Glyphs,
    Volumes,
}

impl Kind {
    fn of(geometry: &Geometry) -> Self {
        match geometry {
            Geometry::Points(_) => Self::Points,
            Geometry::Lines(_) => Self::Lines,
            Geometry::Mesh(_) | Geometry::Solid(_) => Self::Meshes,
            Geometry::Glyphs(_) => Self::Glyphs,
            Geometry::Volume(_) => Self::Volumes,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Points => "points",
            Self::Lines => "lines",
            Self::Meshes => "meshes",
            Self::Glyphs => "glyphs",
            Self::Volumes => "volumes",
        }
    }
    fn stats(self, stats: &mut PlanStats) -> &mut KindStats {
        match self {
            Self::Points => &mut stats.points,
            Self::Lines => &mut stats.lines,
            Self::Meshes => &mut stats.meshes,
            Self::Glyphs => &mut stats.glyphs,
            Self::Volumes => &mut stats.volumes,
        }
    }
}

/// The capability name of a kind of geometry: `points`, `lines`, `meshes`,
/// `glyphs` or `volumes`. A renderer that marches volumes at less than full
/// fidelity also declares [`RAY_MARCH`] `Reduced`.
pub fn kind(geometry: &Geometry) -> &'static str {
    Kind::of(geometry).name()
}

/// Where a box falls in a frame: `None` when out of view, else the frame
/// pixels it covers, at most the whole frame, and its larger side in
/// pixels.
fn footprint(camera: &Camera, size: DVec2, bounds: &Aabb) -> Option<(f64, f64)> {
    let [right, up, forward] = camera.basis();
    let focal = camera.pixels_per_unit(1., size);
    let perspective = camera.projection == Projection::Perspective;
    let (mut low, mut high) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
    let mut behind = 0;
    for corner in bounds.corners() {
        let offset = corner - camera.eye;
        let depth = offset.dot(forward);
        if perspective && depth <= 0. {
            behind += 1;
            continue;
        }
        let scale = if perspective { focal / depth } else { focal };
        let at = size * 0.5 + DVec2::new(offset.dot(right), -offset.dot(up)) * scale;
        (low, high) = (low.min(at), high.max(at));
    }
    let whole = size.x * size.y;
    match behind {
        8 => return None,
        0 => {}
        _ => return Some((whole, f64::INFINITY)),
    }
    let out = high.cmplt(DVec2::splat(-MARGIN)).any() || low.cmpgt(size + MARGIN).any();
    if out {
        return None;
    }
    let seen = (high.min(size) - low.max(DVec2::ZERO)).max(DVec2::ONE);
    Some(((seen.x * seen.y).min(whole), (high - low).max_element()))
}

/// The pixels a node's geometric error spans at its nearest, or `None` when
/// it is out of view.
fn error_pixels(camera: &Camera, size: DVec2, node: &SourceNode, place: DAffine3) -> Option<f64> {
    projected(camera, size, &node.bounds, node.error, place)
}

/// How many pixels `error` in `bounds` spans at their nearest, or `None`
/// out of view.
fn projected(
    camera: &Camera,
    size: DVec2,
    bounds: &Aabb,
    error: f64,
    place: DAffine3,
) -> Option<f64> {
    let world = bounds.transformed(place);
    footprint(camera, size, &world)?;
    let reach = world.radius();
    let depth = (camera.depth(world.center()) - reach).max(reach * 1e-3);
    let stretch = place.matrix3.x_axis.length().max(1e-12);
    Some(error * stretch * camera.pixels_per_unit(depth.max(1e-9), size))
}

/// A streamed layer's walk down its tree: what it draws, what it wants
/// loaded or listed, and whether anything it needs is missing.
struct Descent<'a> {
    layer: LayerId,
    place: DAffine3,
    camera: &'a Camera,
    size: DVec2,
    threshold: f64,
    nodes: &'a dyn NodeLookup,
    drawn: Vec<(Option<NodeId>, Geometry)>,
    wanted: Vec<(f64, NodeKey)>,
    listing: Vec<NodeKey>,
    missing: bool,
    /// A node it needs failed to load.
    failed: bool,
    /// Draw units it may spend, the cost of a geometry, and whether
    /// refining stopped short of the error for want of them.
    budget: f64,
    cost: &'a dyn Fn(&Geometry) -> f64,
    over: bool,
}

impl Descent<'_> {
    fn key(&self, node: &SourceNode) -> NodeKey {
        NodeKey {
            layer: self.layer,
            node: node.id,
        }
    }
    /// Draws `node` if it is loaded, else asks for it.
    fn take(&mut self, node: &SourceNode, error: f64) -> bool {
        let key = self.key(node);
        match self.nodes.node(&key).map(Geometry::drawn) {
            Some(geometry) => {
                self.drawn.push((Some(node.id), geometry));
                true
            }
            None => {
                self.wait(error, key);
                false
            }
        }
    }
    /// Asks for a node again, noting whether it is late or has failed.
    fn wait(&mut self, error: f64, key: NodeKey) {
        if self.nodes.failed(&key) {
            self.failed = true;
        } else {
            self.missing = true;
        }
        self.wanted.push((error, key));
    }
    /// The draw cost of a loaded node, nought while it loads.
    fn cost(&self, node: &SourceNode) -> f64 {
        self.nodes
            .node(&self.key(node))
            .map_or(0., |g| (self.cost)(&g))
    }
    /// Refines the node whose error shows most first, while its error
    /// shows and its loaded children fit the budget; a replaced node stays
    /// until all of its children in view are loaded.
    fn visit(&mut self, root: &SourceNode) {
        let mut queue = BinaryHeap::new();
        let mut spent = 0.;
        if let Some(error) = error_pixels(self.camera, self.size, root, self.place) {
            spent += self.cost(root);
            queue.push(Queued(error, *root));
        }
        while let Some(Queued(error, node)) = queue.pop() {
            let key = self.key(&node);
            let finer = error > self.threshold;
            let children = finer.then(|| self.nodes.children(&key)).flatten();
            if finer && children.is_none() {
                self.listing.push(key);
            }
            let Some(children) = children.filter(|children| !children.is_empty()) else {
                self.take(&node, error);
                continue;
            };
            let seen: Vec<(f64, &SourceNode)> = children
                .iter()
                .filter_map(|child| {
                    Some((
                        error_pixels(self.camera, self.size, child, self.place)?,
                        child,
                    ))
                })
                .collect();
            let added: f64 = seen.iter().map(|(_, child)| self.cost(child)).sum();
            let own = if node.refine == Refine::Add {
                0.
            } else {
                self.cost(&node)
            };
            if spent + added - own > self.budget {
                self.over = true;
                self.take(&node, error);
                continue;
            }
            if node.refine == Refine::Add {
                self.take(&node, error);
            } else {
                let waiting: Vec<(f64, NodeKey)> = seen
                    .iter()
                    .map(|(error, child)| (*error, self.key(child)))
                    .filter(|(_, key)| self.nodes.node(key).is_none())
                    .collect();
                if !waiting.is_empty() {
                    waiting
                        .into_iter()
                        .for_each(|(error, key)| self.wait(error, key));
                    self.take(&node, error);
                    continue;
                }
            }
            spent += added - own;
            for (error, child) in seen {
                queue.push(Queued(error, *child));
            }
        }
    }
}

/// A node waiting in the descent, by its error in pixels.
struct Queued(f64, SourceNode);

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.0.total_cmp(&other.0).is_eq()
    }
}
impl Eq for Queued {}
impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Queued {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// A chunk that is in view, before the budget is applied.
struct Candidate {
    layer: usize,
    node: Option<NodeId>,
    instance: Option<usize>,
    pickable: bool,
    area: f64,
    clipped: bool,
    geometry: Geometry,
    chunk: usize,
    len: usize,
    want: usize,
    kind: Kind,
    bounds: Aabb,
    eye_relative: DAffine3,
    style: Arc<(DrawStyle, f32)>,
    lod: usize,
    /// Picked but not drawn.
    unmarched: bool,
}

/// Turns scenes into draw lists. Every number it reads is in `lod` and
/// `costs`; it holds no state, so the same input always gives the same plan.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Planner {
    pub lod: LodPolicy,
    pub costs: CostModel,
}

impl Planner {
    pub fn new(lod: LodPolicy, costs: CostModel) -> Self {
        Self { lod, costs }
    }

    fn unit(&self, kind: Kind) -> f64 {
        match kind {
            Kind::Points => self.costs.point,
            Kind::Lines => self.costs.segment,
            Kind::Meshes => self.costs.triangle,
            Kind::Glyphs => self.costs.glyph,
            Kind::Volumes => self.costs.volume,
        }
    }

    /// The draw list for `scene` seen as `view`. `Interactive` plans fit
    /// `budgets.draw_units`, thinning point chunks; `Rested` plans draw
    /// everything up to that cap and report what it cut.
    pub fn plan(
        &self,
        scene: &Scene,
        view: PlanView,
        budgets: &Budgets,
        capabilities: &Capabilities,
        mode: PlanMode,
        nodes: &dyn NodeLookup,
    ) -> DrawList {
        let (camera, size) = (&view.camera, view.size());
        let interactive = mode == PlanMode::Interactive;
        let height = scene.height_range();
        let mut stats = PlanStats {
            rested: !interactive,
            ..PlanStats::default()
        };
        let (mut quality, mut wanted, mut listing, mut candidates) =
            (Quality::default(), Vec::new(), Vec::new(), Vec::new());
        let (cuts, left) = Cuts::resolve(scene.sections(), camera.eye);
        if left > 0 {
            quality.push("sections".to_owned(), Degraded::Reduced, Cause::Capability);
        }
        for (index, layer) in scene.layers().iter().enumerate() {
            if !layer.visible || layer.opacity <= 0. {
                continue;
            }
            let geometries = match (&layer.content, layer.geometry()) {
                (Content::Source { source, .. }, _) => {
                    let mut descent = Descent {
                        layer: layer.id,
                        place: layer.transform,
                        camera,
                        size,
                        threshold: self.lod.pixel_error,
                        nodes,
                        drawn: Vec::new(),
                        wanted: Vec::new(),
                        listing: Vec::new(),
                        missing: false,
                        failed: false,
                        budget: budgets.draw_units,
                        cost: &|geometry: &Geometry| {
                            geometry.len() as f64 * self.unit(Kind::of(geometry))
                        },
                        over: false,
                    };
                    descent.visit(&source.root());
                    if descent.over {
                        quality.push(layer.name.to_string(), Degraded::Reduced, Cause::Budget);
                    }
                    if descent.missing {
                        quality.push(layer.name.to_string(), Degraded::Pending, Cause::Source);
                    }
                    if descent.failed {
                        quality.push(layer.name.to_string(), Degraded::Reduced, Cause::Source);
                    }
                    wanted.extend(descent.wanted);
                    listing.extend(descent.listing);
                    descent.drawn
                }
                (Content::HeightGrid { grid, style }, _) => {
                    let lift = (style.exaggeration.abs() as f32).max(f32::MIN_POSITIVE);
                    let places: Vec<DAffine3> = layer
                        .placements()
                        .map(|(_, place)| place * stretch(&layer.content))
                        .collect();
                    if !grid.is_prepared() {
                        quality.push(layer.name.to_string(), Degraded::Pending, Cause::Source);
                    }
                    (0..grid.tile_count())
                        .filter_map(|tile| {
                            let (bounds, errors) = grid.tile(tile);
                            // Unprepared, a tile is drawn at its coarsest.
                            let fits = |place: &DAffine3| {
                                projected(camera, size, &bounds, 0., *place)?;
                                let Some(errors) = errors else {
                                    return Some(LEVELS - 1);
                                };
                                let error = |k: usize| f64::from(errors[k] * lift);
                                (0..errors.len()).rev().find(|&k| {
                                    projected(camera, size, &bounds, error(k), *place)
                                        .is_some_and(|e| e <= self.lod.pixel_error)
                                })
                            };
                            let level = places.iter().filter_map(fits).min()?;
                            let node = NodeId(tile as u64 | (level as u64) << 32);
                            Some((Some(node), Geometry::Mesh(grid.tile_mesh(tile, level))))
                        })
                        .collect()
                }
                (
                    Content::Volume {
                        style: VolumeStyle::Iso { values, .. },
                        ..
                    },
                    _,
                ) => {
                    let mut drawn = Vec::new();
                    for value in values {
                        let node = crate::volume::iso_node(*value, 0);
                        let key = NodeKey {
                            layer: layer.id,
                            node,
                        };
                        match nodes.node(&key) {
                            Some(geometry) => drawn.push((Some(node), geometry)),
                            None => wanted.push((f64::INFINITY, key)),
                        }
                    }
                    if drawn.len() < values.len() {
                        quality.push(layer.name.to_string(), Degraded::Pending, Cause::Source);
                    }
                    drawn
                }
                (_, geometry) => geometry
                    .map(|geometry| (None, geometry))
                    .into_iter()
                    .collect(),
            };
            // A terrain's tiles share one style.
            let mut shared: Option<Arc<(DrawStyle, f32)>> = None;
            for (node, geometry) in geometries {
                let kind = Kind::of(&geometry);
                match capabilities.support(kind.name()) {
                    Support::Unsupported => {
                        let name = layer.name.to_string();
                        quality.push(name, Degraded::Unsupported, Cause::Capability);
                        continue;
                    }
                    Support::Reduced => {
                        let name = layer.name.to_string();
                        quality.push(name, Degraded::Reduced, Cause::Capability);
                    }
                    Support::Full => {}
                }
                let style = match (&shared, &layer.content) {
                    (Some(style), Content::HeightGrid { .. }) => style.clone(),
                    _ => Arc::new(self.style(layer, &geometry, height, view.scale)),
                };
                shared = Some(style.clone());
                let own = surface_style(layer);
                let own_edge = (own.edge_width, own.edge_color);
                let edges = |mesh: &Mesh| match (&layer.content, node) {
                    (Content::HeightGrid { grid, .. }, Some(NodeId(node))) => {
                        let (tile, level) =
                            ((node & u64::from(u32::MAX)) as usize, (node >> 32) as usize);
                        grid.tile_edges(tile, level, own.edges)
                    }
                    _ => mesh.edges(own.edges),
                };
                let drapes: Vec<_> = scene
                    .drapes()
                    .iter()
                    .filter(|drape| drape.layers.contains(&layer.id))
                    .collect();
                if geometry.surface().is_some() && style.0.textures.len() + drapes.len() > MAX_SLOTS
                {
                    let name = layer.name.to_string();
                    quality.push(name, Degraded::Reduced, Cause::Capability);
                }
                let (lod, waiting) = (std::cell::Cell::new(0), std::cell::Cell::new(0.));
                let unmarched = std::cell::Cell::new(false);
                for (instance, place) in layer.placements() {
                    let place = place * stretch(&layer.content);
                    let mut add = |kind: Kind,
                                   geometry: &Geometry,
                                   chunk: usize,
                                   bounds: Aabb,
                                   len: usize,
                                   origin,
                                   style: &Arc<(DrawStyle, f32)>,
                                   pickable: bool| {
                        let counts = kind.stats(&mut stats);
                        counts.elements += len;
                        counts.chunks += 1;
                        let world = bounds.transformed(place);
                        let seen = footprint(camera, size, &world).filter(|&(_, extent)| {
                            len > 0 && (kind != Kind::Lines || extent >= self.lod.drop_pixels)
                        });
                        let cut = (layer.clipped && !cuts.is_empty())
                            .then(|| cuts.classify(&world.corners().map(|c| c - camera.eye)));
                        let (Some((area, _)), false) =
                            (seen, cut.is_some_and(|(removed, _)| removed))
                        else {
                            counts.culled += 1;
                            return;
                        };
                        let thinned = (area * self.lod.density).ceil() as usize;
                        let spacing = f64::from(style.0.glyph.spacing);
                        let want = if interactive && kind == Kind::Points {
                            len.min(thinned.max(1))
                        } else if kind == Kind::Glyphs && spacing > 0. {
                            len.min(((area / (spacing * spacing)).ceil() as usize).max(1))
                        } else {
                            len
                        };
                        candidates.push(Candidate {
                            layer: index,
                            node,
                            instance,
                            pickable,
                            area,
                            clipped: cut.is_some_and(|(_, kept)| !kept),
                            geometry: geometry.clone(),
                            chunk,
                            len,
                            want,
                            kind,
                            bounds: world,
                            eye_relative: DAffine3::from_translation(-camera.eye)
                                * place
                                * DAffine3::from_translation(origin),
                            style: style.clone(),
                            lod: lod.get(),
                            unmarched: unmarched.get(),
                        });
                    };
                    let pickable = layer.pickable;
                    match &geometry {
                        Geometry::Points(cloud) => {
                            for (chunk, part) in cloud.chunks().iter().enumerate() {
                                let (bounds, len) = (part.bounds(), part.len());
                                add(
                                    kind,
                                    &geometry,
                                    chunk,
                                    bounds,
                                    len,
                                    part.origin(),
                                    &style,
                                    pickable,
                                );
                            }
                        }
                        Geometry::Lines(lines) => {
                            add_lines(&mut add, &geometry, lines, &style, pickable);
                        }
                        Geometry::Mesh(_) | Geometry::Solid(_) => {
                            let full = geometry.surface().expect("a surface");
                            let coarser =
                                full.lods()
                                    .iter()
                                    .enumerate()
                                    .rev()
                                    .find(|(_, (_, error))| {
                                        projected(camera, size, &full.bounds(), *error, place)
                                            .is_some_and(|e| e <= self.lod.pixel_error)
                                    });
                            let (level, geometry) = match coarser {
                                Some((at, (mesh, _))) => (at + 1, Geometry::Mesh(mesh.clone())),
                                None => (0, geometry.clone()),
                            };
                            lod.set(level);
                            let mesh = geometry.surface().expect("a surface");
                            let style =
                                if drapes.is_empty() {
                                    style.clone()
                                } else {
                                    let to_eye = DAffine3::from_translation(-camera.eye)
                                        * place
                                        * DAffine3::from_translation(mesh.origin());
                                    let mut own = (*style).clone();
                                    own.0.textures =
                                        own.0
                                            .textures
                                            .iter()
                                            .cloned()
                                            .chain(drapes.iter().map(|d| {
                                                TextureDraw::of_drape(d, to_eye, camera.eye)
                                            }))
                                            .take(MAX_SLOTS)
                                            .collect();
                                    Arc::new(own)
                                };
                            for chunk in 0..mesh.chunk_count() {
                                let len =
                                    (mesh.len() - chunk * CHUNK_TRIANGLES).min(CHUNK_TRIANGLES);
                                let bounds = mesh.chunk_bounds(chunk);
                                add(
                                    kind,
                                    &geometry,
                                    chunk,
                                    bounds,
                                    len,
                                    mesh.origin(),
                                    &style,
                                    pickable,
                                );
                            }
                            // Edges are drawn over their faces but picked as them.
                            if let Some(edges) = edges(mesh) {
                                let mut own = (*style).clone();
                                own.0.color = Coloring::Uniform(own_edge.1);
                                own.0.shading = Shading::Unlit;
                                own.0.line = LineDraw::default();
                                own.0.textures = Arc::new([]);
                                let width = own_edge.0 * view.scale;
                                (own.0.size, own.1) = (width, width);
                                let lines = Geometry::Lines(edges.clone());
                                add_lines(&mut add, &lines, &edges, &Arc::new(own), false);
                            }
                            lod.set(0);
                        }
                        Geometry::Volume(volume) => {
                            let origin = volume.origin();
                            let placed = place * DAffine3::from_translation(origin);
                            let slices = match &layer.content {
                                Content::Volume {
                                    style: VolumeStyle::Slices { slices, .. },
                                    ..
                                } => slices.as_slice(),
                                _ => &[],
                            };
                            if style.0.volume.mode == VolumeMode::Slice {
                                for (index, slice) in slices.iter().enumerate() {
                                    let point = placed.inverse().transform_point3(slice.point);
                                    let normal = placed.matrix3.transpose() * slice.normal;
                                    let polygon = slice_polygon(
                                        volume.extent(),
                                        point.as_vec3(),
                                        normal.as_vec3(),
                                    );
                                    if polygon.is_empty() {
                                        continue;
                                    }
                                    let bounds =
                                        crate::scene::local_bounds(polygon.iter().copied(), origin);
                                    let mut own = (*style).clone();
                                    own.0.volume.polygon = polygon.into();
                                    add(
                                        kind,
                                        &geometry,
                                        index,
                                        bounds,
                                        1,
                                        origin,
                                        &Arc::new(own),
                                        pickable,
                                    );
                                }
                                continue;
                            }
                            let mut own = (*style).clone();
                            let name = layer.name.to_string();
                            match capabilities.support(RAY_MARCH) {
                                Support::Unsupported => {
                                    quality.push(name, Degraded::Unsupported, Cause::Capability);
                                    continue;
                                }
                                Support::Reduced if interactive => {
                                    quality.push(name, Degraded::Reduced, Cause::CpuBackend);
                                    // The march waits for the view to rest.
                                    waiting.set(waiting.get() + self.unit(Kind::Volumes));
                                    let outline = LineSet::bounding_box(volume.bounds());
                                    let mut box_style = own.clone();
                                    let color = match &own.0.color {
                                        Coloring::Attribute { table, .. } => table[table.len() / 2],
                                        _ => crate::scene::NO_COLOR,
                                    };
                                    box_style.0.color = Coloring::Uniform(color);
                                    box_style.0.size = view.scale;
                                    box_style.0.volume = VolumeDraw::default();
                                    let lines = Geometry::Lines(Arc::new(outline.clone()));
                                    let box_style = Arc::new(box_style);
                                    add_lines(&mut add, &lines, &outline, &box_style, pickable);
                                    unmarched.set(true);
                                }
                                Support::Reduced => {
                                    quality.push(name, Degraded::Reduced, Cause::CpuBackend);
                                    own.0.volume.factor = 2;
                                }
                                Support::Full => {}
                            }
                            if interactive {
                                own.0.volume.factor = 2;
                                own.0.volume.step *= 2.;
                            }
                            add(
                                kind,
                                &geometry,
                                0,
                                volume.bounds(),
                                1,
                                origin,
                                &Arc::new(own),
                                pickable,
                            );
                            unmarched.set(false);
                        }
                        Geometry::Glyphs(glyphs) => {
                            let glyph = &style.0.glyph;
                            let reach = if glyph.world {
                                f64::from(glyph.max.max(glyph.size))
                            } else {
                                0.
                            };
                            for (chunk, part) in glyphs.points().chunks().iter().enumerate() {
                                let mut bounds = part.bounds();
                                if !bounds.is_empty() {
                                    bounds.min -= DVec3::splat(reach);
                                    bounds.max += DVec3::splat(reach);
                                }
                                add(
                                    kind,
                                    &geometry,
                                    chunk,
                                    bounds,
                                    part.len(),
                                    part.origin(),
                                    &style,
                                    pickable,
                                );
                            }
                        }
                    }
                }
                stats.deferred_cost += waiting.get();
            }
        }
        wanted.sort_by(|a: &(f64, NodeKey), b| b.0.total_cmp(&a.0));
        let wanted: Vec<NodeKey> = wanted.into_iter().map(|(_, key)| key).collect();

        // Meshes and lines are never thinned: chunks that overspend the
        // budget wait. While the view moves the largest mesh chunks on
        // screen go first; lines take what is left, the smallest waiting.
        let (unmarched, mut candidates): (Vec<Candidate>, Vec<Candidate>) =
            candidates.into_iter().partition(|c| c.unmarched);
        let mut deferred = vec![false; candidates.len()];
        let mut spare = budgets.draw_units;
        for (kind, defers) in [(Kind::Meshes, interactive), (Kind::Lines, true)] {
            let mut order: Vec<usize> = (0..candidates.len())
                .filter(|&at| candidates[at].kind == kind)
                .collect();
            order.sort_by(|&a, &b| candidates[b].area.total_cmp(&candidates[a].area));
            for at in order {
                let cost = candidates[at].len as f64 * self.unit(kind);
                if defers && cost > spare {
                    deferred[at] = true;
                    stats.deferred_cost += cost;
                    let name = scene.layers()[candidates[at].layer].name.to_string();
                    quality.push(name, Degraded::Deferred, Cause::Budget);
                } else {
                    spare -= cost;
                }
            }
        }
        let mut kept = deferred.iter();
        candidates.retain(|_| !kept.next().copied().unwrap_or(false));

        let thins = |kind: Kind| matches!(kind, Kind::Points | Kind::Glyphs);
        let (thinnable, fixed): (Vec<&Candidate>, Vec<&Candidate>) =
            candidates.iter().partition(|c| thins(c.kind));
        let fixed_cost: f64 = fixed.iter().map(|c| c.len as f64 * self.unit(c.kind)).sum();
        let floor = self.costs.min_points as f64 * self.costs.point;
        let affordable = (budgets.draw_units - fixed_cost).max(floor);
        let point_cost: f64 = thinnable
            .iter()
            .map(|c| c.want as f64 * self.unit(c.kind))
            .sum();
        let share = if point_cost > affordable {
            affordable / point_cost
        } else {
            1.
        };
        let growth = if interactive {
            (share.recip().sqrt() as f32).min(MAX_GROWTH)
        } else {
            1.
        };

        let marched = |c: &Candidate| c.style.0.volume.mode == VolumeMode::March;
        let see_through = |c: &Candidate| c.style.0.opacity < 1. && !marched(c);
        let order = |c: &Candidate| match c.kind {
            _ if see_through(c) => 3,
            Kind::Points => 0,
            Kind::Volumes if marched(c) => 4,
            Kind::Meshes | Kind::Glyphs | Kind::Volumes => 1,
            Kind::Lines => 2,
        };
        let mut sorted: Vec<&Candidate> = candidates.iter().collect();
        sorted.sort_by_key(|c| order(c));
        let item = |candidate: &Candidate, style, count, pass, pick_base| {
            let layer = &scene.layers()[candidate.layer];
            DrawItem {
                layer: candidate.layer,
                id: layer.id,
                name: layer.name.clone(),
                node: candidate.node,
                instance: candidate.instance,
                geometry: candidate.geometry.clone(),
                chunk: candidate.chunk,
                count,
                pass,
                eye_relative: candidate.eye_relative,
                style,
                pick_base,
                pickable: candidate.pickable,
                clipped: candidate.clipped,
                lod: candidate.lod,
                dynamic: layer.dynamic,
            }
        };
        let (mut items, mut spans) = (Vec::new(), Vec::new());
        let (mut base, mut lit_below) = (0_u32, 0_u32);
        let mut drawn = Aabb::EMPTY;
        let mut cut_layers = Vec::new();
        for candidate in sorted {
            let count = if thins(candidate.kind) {
                ((candidate.want as f64 * share).ceil() as usize).clamp(1, candidate.len)
            } else {
                candidate.len
            };
            let unit = self.unit(candidate.kind);
            stats.deferred_cost += candidate.want.saturating_sub(count) as f64 * unit;
            if count < candidate.want && !cut_layers.contains(&candidate.layer) {
                cut_layers.push(candidate.layer);
            }
            let Some(end) = u32::try_from(count).ok().and_then(|n| base.checked_add(n)) else {
                let name = scene.layers()[candidate.layer].name.to_string();
                quality.push(name, Degraded::Deferred, Cause::GpuLimit);
                continue;
            };
            let (resolved, size) = &*candidate.style;
            let mut style = resolved.clone();
            style.size = if candidate.kind == Kind::Points {
                size * growth
            } else {
                *size
            };
            stats.cost += count as f64 * unit;
            let counts = candidate.kind.stats(&mut stats);
            counts.planned += count;
            counts.drawn_chunks += 1;
            drawn = drawn.union(candidate.bounds);
            spans.push(Span {
                item: items.len(),
                base,
                len: end - base,
                pickable: candidate.pickable,
            });
            let pass = match candidate.kind {
                _ if see_through(candidate) => Pass::Transparent,
                Kind::Lines => Pass::Lines,
                Kind::Volumes if marched(candidate) => Pass::Volumes,
                _ => Pass::Opaque,
            };
            items.push(item(candidate, style, count, pass, base));
            base = end;
            if candidate.kind == Kind::Points && !see_through(candidate) {
                lit_below = end;
            }
        }
        if !interactive {
            for layer in cut_layers {
                let name = scene.layers()[layer].name.to_string();
                quality.push(name, Degraded::Reduced, Cause::Budget);
            }
        }
        stats.share = share.min(1.);
        let selected = selected_ids(scene, &items);
        DrawList {
            view: fitted(view, &drawn),
            items,
            spans,
            lit_below,
            stats,
            quality,
            wanted,
            listing,
            cuts,
            selected,
            unmarched: (unmarched.iter())
                .map(|c| {
                    let style = DrawStyle {
                        size: c.style.1,
                        ..c.style.0.clone()
                    };
                    item(c, style, c.len, Pass::Volumes, 0)
                })
                .collect(),
        }
    }

    /// A layer's style for `geometry`, and its size before any growth.
    fn style(
        &self,
        layer: &Layer,
        geometry: &Geometry,
        height: [f64; 2],
        scale: f32,
    ) -> (DrawStyle, f32) {
        let source = match &layer.content {
            Content::Source { style, .. } => Some(style),
            _ => None,
        };
        let points = |own: Option<&crate::scene::PointStyle>| {
            own.or(source.map(|s| &s.points))
                .cloned()
                .unwrap_or_default()
        };
        let magnitudes = match geometry {
            Geometry::Glyphs(glyphs) => {
                let [low, high] = glyphs.magnitude_range();
                Some(if low <= high {
                    [low.into(), high.into()]
                } else {
                    [0., 1.]
                })
            }
            _ => None,
        };
        let resolve = |color: &ColorBy,
                       index: &dyn Fn(&str) -> Option<usize>,
                       own_range: &dyn Fn(usize) -> Option<[f64; 2]>| {
            let table = crate::scene::Ramp::shared_table;
            match color {
                ColorBy::Uniform(rgb) => Coloring::Uniform(*rgb),
                ColorBy::Own => Coloring::Own,
                ColorBy::Height { ramp, range } => Coloring::Height {
                    table: table(ramp),
                    range: range.unwrap_or(height),
                },
                ColorBy::Attribute { name, ramp, range } => match index(name) {
                    Some(index) => Coloring::Attribute {
                        index,
                        table: table(ramp),
                        range: range.or_else(|| own_range(index)).unwrap_or([0., 1.]),
                    },
                    None => Coloring::Uniform(crate::scene::NO_COLOR),
                },
                ColorBy::Texture(_) => Coloring::Uniform(crate::scene::NO_COLOR),
                ColorBy::Magnitude { ramp, range } => match magnitudes {
                    Some(own) => Coloring::Magnitude {
                        table: table(ramp),
                        range: range.unwrap_or(own),
                    },
                    None => Coloring::Uniform(crate::scene::NO_COLOR),
                },
            }
        };
        let mut line = LineDraw::default();
        let mut glyph = GlyphDraw::default();
        let mut volume_draw = VolumeDraw::default();
        let mut textures: Arc<[TextureDraw]> = Arc::new([]);
        let (color, size, shading) = match (geometry, &layer.content) {
            (Geometry::Points(cloud), content) => {
                let style = points(match content {
                    Content::Points { style, .. } => Some(style),
                    _ => None,
                });
                let range = |index: usize| {
                    let name = cloud.attribute_names().nth(index)?;
                    cloud.attribute_range(name).map(|r| r.map(f64::from))
                };
                let index = |name: &str| cloud.attribute_index(name);
                let color = resolve(&style.color, &index, &range);
                (color, style.size * scale, Shading::Unlit)
            }
            (Geometry::Mesh(_) | Geometry::Solid(_), _) => {
                let mesh = geometry.surface().expect("a surface");
                let style = surface_style(layer);
                let range =
                    |index: usize| mesh.attributes().get(index).map(|a| a.range.map(f64::from));
                let index = |name: &str| mesh.attributes().iter().position(|a| &*a.name == name);
                if let ColorBy::Texture(slots) = &style.color {
                    textures = slots
                        .iter()
                        .take(MAX_SLOTS)
                        .map(TextureDraw::of_mesh)
                        .collect();
                }
                (resolve(&style.color, &index, &range), 0., style.shading)
            }
            (Geometry::Lines(lines), content) => {
                let style = match content {
                    Content::Lines { style, .. } => *style,
                    _ => source.map(|s| s.lines).unwrap_or_default(),
                };
                let color = match lines.colors() {
                    Some(_) => Coloring::Own,
                    None => Coloring::Uniform(style.color),
                };
                let to_frame = |unit: LineUnit| match unit {
                    LineUnit::Pixels => scale,
                    LineUnit::World => 1.,
                };
                let (width, dashes) = (to_frame(style.unit), to_frame(style.dashes.unit));
                line = LineDraw {
                    world_width: style.unit == LineUnit::World,
                    dashes: style.dashes.lengths.map(|length| length * dashes),
                    world_dashes: style.dashes.unit == LineUnit::World,
                    arrows: [style.arrows.start, style.arrows.end],
                    arrow_length: style.arrows.length * width,
                };
                (color, style.width * width, Shading::Unlit)
            }
            (Geometry::Glyphs(glyphs), content) => {
                let style = match content {
                    Content::Glyphs { style, .. } => style.clone(),
                    _ => crate::glyph::GlyphStyle::default(),
                };
                let cloud = glyphs.points();
                let range = |index: usize| {
                    let name = cloud.attribute_names().nth(index)?;
                    cloud.attribute_range(name).map(|r| r.map(f64::from))
                };
                let index = |name: &str| cloud.attribute_index(name);
                let unit = match style.unit {
                    LineUnit::Pixels => scale,
                    LineUnit::World => 1.,
                };
                glyph = GlyphDraw {
                    shape: style.shape,
                    world: style.unit == LineUnit::World,
                    size: style.size * unit,
                    scale: style.scale * unit,
                    min: style.min * unit,
                    max: style.max.max(style.min) * unit,
                    spacing: style.spacing * scale,
                };
                let shading = if style.shape == crate::glyph::GlyphShape::LineArrow {
                    Shading::Unlit
                } else {
                    Shading::Smooth
                };
                (resolve(&style.color, &index, &range), glyph.size, shading)
            }
            (Geometry::Volume(volume), content) => {
                let style = match content {
                    Content::Volume { style, .. } => style.clone(),
                    _ => VolumeStyle::default(),
                };
                let [low, high] = volume.range().map(f64::from);
                let own = if low <= high { [low, high] } else { [0., 1.] };
                let (ramp, range, function) = match &style {
                    VolumeStyle::RayMarch(function) => {
                        (function.ramp.clone(), function.range, Some(function))
                    }
                    VolumeStyle::Slices { ramp, range, .. } => (ramp.clone(), *range, None),
                    _ => (crate::scene::Ramp::Gray, None, None),
                };
                let range = range.unwrap_or(own);
                let steps = crate::scene::RAMP_STEPS;
                let alpha: Arc<[u8]> = (0..steps)
                    .map(|step| {
                        let at = step as f32 / (steps - 1) as f32;
                        function.map_or(u8::MAX, |f| (f.alpha(at) * 255.).round() as u8)
                    })
                    .collect();
                let (view, level) = LevelView::at(volume, 0);
                let scale = (steps - 1) as f64 / (range[1] - range[0]).max(f64::MIN_POSITIVE);
                let unit = view.spacing.min_element();
                volume_draw = VolumeDraw {
                    mode: if function.is_some() {
                        VolumeMode::March
                    } else {
                        VolumeMode::Slice
                    },
                    level: 0,
                    polygon: Arc::new([]),
                    step: unit * 0.5,
                    factor: 1,
                    occupied: if function.is_some() {
                        crate::volume::occupied(level, &alpha, range[0], scale)
                    } else {
                        Arc::new([])
                    },
                    alpha,
                    unit,
                };
                let table = ramp.shared_table();
                let color = Coloring::Attribute {
                    index: 0,
                    table,
                    range,
                };
                (color, 0., Shading::Unlit)
            }
        };
        let style = DrawStyle {
            color,
            size,
            shading,
            opacity: layer.opacity.clamp(0., 1.),
            line,
            glyph,
            volume: volume_draw,
            textures,
        };
        (style, size)
    }
}

/// How a layer draws a surface: its own, a solid's, an isosurface's or a
/// source's mesh style.
fn surface_style(layer: &Layer) -> crate::scene::MeshStyle {
    match &layer.content {
        Content::Mesh { style, .. } => style.clone(),
        Content::Solid { style, .. } => style.mesh.clone(),
        Content::Volume {
            style: VolumeStyle::Iso { surface, .. },
            ..
        } => surface.clone(),
        Content::Source { style, .. } => style.mesh.clone(),
        Content::HeightGrid { style, .. } => style.mesh(),
        _ => crate::scene::MeshStyle::default(),
    }
}

/// A height grid's exaggeration, about world zero.
fn stretch(content: &Content) -> DAffine3 {
    match content {
        Content::HeightGrid { style, .. } => {
            DAffine3::from_scale(DVec3::new(1., 1., style.exaggeration))
        }
        _ => DAffine3::IDENTITY,
    }
}

type Add<'a> =
    dyn FnMut(Kind, &Geometry, usize, Aabb, usize, DVec3, &Arc<(DrawStyle, f32)>, bool) + 'a;

/// Offers each chunk of a line set; `geometry` is the set itself.
fn add_lines(
    add: &mut Add,
    geometry: &Geometry,
    lines: &LineSet,
    style: &Arc<(DrawStyle, f32)>,
    pickable: bool,
) {
    let total = lines.segments().len();
    for chunk in 0..lines.chunk_count() {
        let len = (total - chunk * CHUNK_SEGMENTS).min(CHUNK_SEGMENTS);
        let bounds = lines.chunk_bounds(chunk);
        add(
            Kind::Lines,
            geometry,
            chunk,
            bounds,
            len,
            lines.origin(),
            style,
            pickable,
        );
    }
}

/// The bits of the pick ids `scene`'s selection holds among `items`; the
/// elements of streamed nodes are selected only with their whole layer,
/// and a terrain tile's triangles with any grid cell under them.
fn selected_ids(scene: &Scene, items: &[DrawItem]) -> Arc<[u32]> {
    let selection = scene.selection();
    let Some(last) = items.last().filter(|_| !selection.is_empty()) else {
        return Arc::new([]);
    };
    let total = last.pick_base as usize + last.count;
    let mut bits = vec![0_u32; total.div_ceil(32)];
    for item in items {
        let whole = selection.contains_layer(item.id);
        let grid = match scene.layers().get(item.layer).map(|layer| &layer.content) {
            Some(Content::HeightGrid { grid, .. }) => Some(grid),
            _ => None,
        };
        let ranges = selection
            .elements(item.id)
            .filter(|_| (item.node.is_none() || grid.is_some()) && item.pickable);
        if !whole && ranges.is_none() {
            continue;
        }
        if let (false, Some(ranges), Geometry::Points(cloud)) = (whole, ranges, &item.geometry)
            && !ranges.overlaps(cloud.chunks()[item.chunk].span())
        {
            continue;
        }
        for slot in 0..item.count {
            let held = |r: &Ranges| match grid {
                Some(grid) => item
                    .cell(slot)
                    .is_some_and(|(cell, level)| grid.holds(r, cell, level)),
                None => r.contains(item.element(slot)),
            };
            if whole || ranges.is_some_and(held) {
                let id = item.pick_base as usize + slot;
                bits[id >> 5] |= 1 << (id & 31);
            }
        }
    }
    bits.into()
}

/// `view` with its near plane and depth range fitted to `drawn`.
fn fitted(mut view: PlanView, drawn: &Aabb) -> PlanView {
    let (nearest, farthest) = if drawn.is_empty() {
        (1., 1.)
    } else {
        let depths = drawn.corners().map(|corner| view.camera.depth(corner));
        depths.iter().fold((f64::MAX, f64::MIN), |(low, high), d| {
            (low.min(*d), high.max(*d))
        })
    };
    view.near = Camera::fitted_near(nearest, farthest);
    view.depth = [nearest, farthest];
    view
}

/// A complete plan of `scene`, for renderer tests.
#[cfg(test)]
pub(crate) fn rested(scene: &Scene, camera: Camera, (width, height): (u32, u32)) -> Arc<DrawList> {
    let budgets = Budgets {
        draw_units: f64::INFINITY,
        upload_bytes: usize::MAX,
        loads: 8,
    };
    let view = PlanView::new(camera, width, height, 1.);
    let caps = Capabilities::default();
    let planner = Planner::default();
    Arc::new(planner.plan(scene, view, &budgets, &caps, PlanMode::Rested, &()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cloud::PointCloud;
    use crate::lines::{LineSet, LineStyle};
    use crate::scene::PointStyle;
    use crate::source::MemorySource;
    use glam::{DVec3, Vec3};
    use std::time::Duration;

    pub(crate) fn lattice(side: usize, at: DVec3) -> PointCloud {
        let positions: Vec<Vec3> = (0..side * side)
            .map(|i| Vec3::new((i % side) as f32 * 0.01, (i / side) as f32 * 0.01, 0.))
            .collect();
        PointCloud::new(positions).with_origin(at)
    }

    fn looking_down(at: DVec3, distance: f64) -> PlanView {
        let camera = Camera::look_at(at + DVec3::Z * distance, at, DVec3::Y);
        PlanView::new(camera, 800, 600, 1.)
    }

    fn budget(draw_units: f64) -> Budgets {
        Budgets {
            draw_units,
            upload_bytes: usize::MAX,
            loads: 8,
        }
    }

    #[test]
    fn plans_cull_thin_and_fit_the_budget_and_report_what_rested_plans_cut() {
        let near = lattice(1000, DVec3::ZERO);
        let behind = lattice(10, DVec3::new(0., 0., 100.));
        let scene = Scene::new()
            .with(Layer::points("near", near, PointStyle::default()))
            .with(Layer::points("behind", behind, PointStyle::default()))
            .with(Layer::lines(
                "box",
                LineSet::new(vec![[Vec3::ZERO, Vec3::X]]),
                LineStyle::default(),
            ));
        let view = looking_down(DVec3::new(5., 5., 0.), 20.);
        let mut dense = LodPolicy::default();
        dense.density = f64::INFINITY;
        let (planner, footprint) = (
            Planner::new(dense, CostModel::default()),
            Planner::default(),
        );
        let run = |planner: &Planner, units, mode| {
            let caps = Capabilities::default();
            planner.plan(&scene, view, &budget(units), &caps, mode, &())
        };
        use PlanMode::{Interactive, Rested};
        let thinned = run(&footprint, f64::INFINITY, Interactive).stats;
        assert!(thinned.points.planned < 200_000, "{thinned:?}");
        assert_eq!(
            thinned.deferred_cost, 0.,
            "thinning to the footprint defers nothing"
        );
        for (units, mode, planned, deferred, reported) in [
            (f64::INFINITY, Rested, 1_000_000, false, false),
            (300_000., Rested, 300_000, true, true),
            (f64::INFINITY, Interactive, 1_000_000, false, false),
            (300_000., Interactive, 300_000, true, false),
            (1_000., Interactive, 250_000, true, false),
        ] {
            let list = run(&planner, units, mode);
            let case = format!("{units} {mode:?}");
            let points = list.stats.points;
            assert_eq!(points.chunks, 16 + 1, "{case}");
            assert_eq!(points.culled, 1, "{case}: the cloud above the eye");
            assert!(
                points.planned.abs_diff(planned) < 20,
                "{case}: {}",
                points.planned
            );
            assert_eq!(list.stats.deferred_cost > 0., deferred, "{case}");
            assert_eq!(
                !list.quality.is_full(),
                reported,
                "{case}: {:?}",
                list.quality
            );
            assert_eq!(list.items.len(), 16 + 1, "{case}");
            assert_eq!(list.items.last().unwrap().pass, Pass::Lines);
            assert_eq!(list.lit_below as usize, points.planned);
            assert!(
                list.spans
                    .windows(2)
                    .all(|w| w[0].base + w[0].len == w[1].base)
            );
            assert!(
                list.view.depth[0] >= 19.9 && list.view.depth[1] <= 20.1,
                "{case}"
            );
        }
        let few = run(&planner, 1_000., Interactive);
        assert!(few.items[0].style.size > 2., "thinned points grow");
    }

    /// Loaded nodes and listed children by node id, for every layer.
    struct Tree {
        loaded: Vec<(u64, Geometry)>,
        listed: Vec<(u64, Vec<SourceNode>)>,
        failed: Vec<u64>,
    }

    impl NodeLookup for Tree {
        fn node(&self, key: &NodeKey) -> Option<Geometry> {
            let found = self.loaded.iter().find(|(id, _)| *id == key.node.0);
            found.map(|(_, geometry)| geometry.clone())
        }
        fn children(&self, key: &NodeKey) -> Option<Arc<[SourceNode]>> {
            let found = self.listed.iter().find(|(id, _)| *id == key.node.0);
            found.map(|(_, children)| children.as_slice().into())
        }
        fn failed(&self, key: &NodeKey) -> bool {
            self.failed.contains(&key.node.0)
        }
    }

    #[test]
    fn sources_descend_by_error_and_keep_parents_until_children_land() {
        let cloud = Geometry::Points(Arc::new(lattice(10, DVec3::ZERO)));
        let node = |id, error, refine| SourceNode {
            id: NodeId(id),
            bounds: cloud.bounds(),
            error,
            refine,
        };
        let view = looking_down(DVec3::ZERO, 5.);
        let planner = Planner::default();
        let children = vec![node(1, 0., Refine::Replace), node(2, 0., Refine::Replace)];
        let all = [0, 1, 2].map(|id| (id, cloud.clone())).to_vec();
        let (rough, fine, add) = (1., 1e-6, Refine::Add);
        use Degraded::Pending;
        // Root error, refine, loaded, listed: drawn, wanted, listing, and
        // what is reported, with node 2 failing in the last row.
        for (error, refine, loaded, listed, drawn, wanted, listing, report) in [
            (
                rough,
                Refine::Replace,
                vec![],
                false,
                vec![],
                vec![0],
                vec![0],
                Some(Pending),
            ),
            (
                fine,
                Refine::Replace,
                all[..1].to_vec(),
                false,
                vec![0],
                vec![],
                vec![],
                None,
            ),
            (
                rough,
                Refine::Replace,
                all[..1].to_vec(),
                false,
                vec![0],
                vec![],
                vec![0],
                None,
            ),
            (
                rough,
                Refine::Replace,
                all[..2].to_vec(),
                true,
                vec![0],
                vec![2],
                vec![],
                Some(Pending),
            ),
            (
                rough,
                Refine::Replace,
                all.clone(),
                true,
                vec![1, 2],
                vec![],
                vec![],
                None,
            ),
            (
                rough,
                add,
                all.clone(),
                true,
                vec![0, 1, 2],
                vec![],
                vec![],
                None,
            ),
            (
                rough,
                Refine::Replace,
                all[..2].to_vec(),
                true,
                vec![0],
                vec![2],
                vec![],
                Some(Degraded::Reduced),
            ),
        ] {
            let failed = if report == Some(Degraded::Reduced) {
                vec![2]
            } else {
                vec![]
            };
            let mut source = MemorySource::new(cloud.clone());
            let root = node(0, error, refine);
            source.set_root(root);
            let mut scene = Scene::new();
            scene.push(Layer::source(
                "streamed",
                Arc::new(source),
                Default::default(),
            ));
            let tree = Tree {
                loaded,
                failed,
                listed: if listed {
                    vec![(0, children.clone())]
                } else {
                    vec![]
                },
            };
            let budgets = budget(f64::INFINITY);
            let caps = Capabilities::default();
            let list = planner.plan(&scene, view, &budgets, &caps, PlanMode::Rested, &tree);
            let case = format!("{error} {refine:?} listed {listed}");
            let ids = |keys: &[NodeKey]| keys.iter().map(|k| k.node.0).collect::<Vec<_>>();
            let shown: Vec<u64> = list
                .items
                .iter()
                .filter_map(|i| i.node)
                .map(|n| n.0)
                .collect();
            assert_eq!(shown, drawn, "{case}");
            assert_eq!(ids(&list.wanted), wanted, "{case}");
            assert_eq!(ids(&list.listing), listing, "{case}");
            let found: Vec<_> = list.quality.0.iter().map(|d| (d.what, &d.cause)).collect();
            let expected: Vec<_> = report
                .into_iter()
                .map(|what| (what, &Cause::Source))
                .collect();
            assert_eq!(found, expected, "{case}");
        }
        // A budget short of both children keeps the root and says why.
        let mut source = MemorySource::new(cloud.clone());
        source.set_root(node(0, rough, Refine::Replace));
        let scene = Scene::new().with(Layer::source(
            "streamed",
            Arc::new(source),
            Default::default(),
        ));
        let tree = Tree {
            loaded: all.clone(),
            listed: vec![(0, children.clone())],
            failed: vec![],
        };
        let root = cloud.len() as f64 * planner.costs.point;
        let caps = Capabilities::default();
        let list = planner.plan(
            &scene,
            view,
            &budget(root * 1.5),
            &caps,
            PlanMode::Rested,
            &tree,
        );
        let shown: Vec<_> = list.items.iter().filter_map(|i| i.node).collect();
        assert_eq!(shown, [NodeId(0)]);
        assert_eq!(list.quality.0[0].cause, Cause::Budget);
        let mut scene = Scene::new();
        scene.push(Layer::source(
            "streamed",
            Arc::new(MemorySource::new(cloud.clone())),
            Default::default(),
        ));
        let without = Capabilities::default().with("points", Support::Unsupported);
        let tree = Tree {
            loaded: all,
            listed: vec![],
            failed: vec![],
        };
        let refused = planner.plan(
            &scene,
            view,
            &budget(f64::INFINITY),
            &without,
            PlanMode::Rested,
            &tree,
        );
        assert!(refused.items.is_empty());
        assert_eq!(refused.quality.0[0].cause, Cause::Capability);
    }

    #[test]
    fn line_chunks_are_never_thinned_but_wait_for_budget_and_drop_below_a_pixel() {
        let long = LineSet::new(vec![[Vec3::ZERO, Vec3::X]; CHUNK_SEGMENTS + 10]);
        let speck = LineSet::new(vec![[Vec3::ZERO, Vec3::X * 1e-5]]).with_origin(DVec3::Y);
        let scene = Scene::new()
            .with(Layer::lines("long", long, LineStyle::default()))
            .with(Layer::lines("speck", speck, LineStyle::default()));
        let view = looking_down(DVec3::ZERO, 20.);
        let caps = Capabilities::default();
        for (units, planned, deferred) in [
            (f64::INFINITY, CHUNK_SEGMENTS + 10, false),
            (100., 10, true),
        ] {
            let list = Planner::default().plan(
                &scene,
                view,
                &budget(units),
                &caps,
                PlanMode::Interactive,
                &(),
            );
            let lines = list.stats.lines;
            assert_eq!((lines.chunks, lines.culled), (3, 1), "{units}: the speck");
            assert_eq!(lines.planned, planned, "{units}");
            let waiting = list.quality.0.iter().any(|d| d.what == Degraded::Deferred);
            assert_eq!(waiting, deferred, "{units}");
        }
    }

    #[test]
    fn mesh_chunks_wait_largest_first_and_instances_and_edges_add_items() {
        use crate::scene::{Edges, Instance, Mesh, MeshStyle};
        let grid = |side: usize, at: DVec3| {
            Mesh::grid(
                at,
                glam::DVec2::splat(0.1),
                [side, side],
                &vec![0.; side * side],
            )
        };
        // Two chunks across most of the frame, and a small patch.
        let (big, small) = (grid(200, DVec3::new(-10., -8., 0.)), grid(10, DVec3::ZERO));
        let edged = MeshStyle::default().edges(Edges::Boundary, [0, 0, 0], 1.);
        let copies: Vec<Instance> = (0..3)
            .map(|at| Instance::new(DAffine3::from_translation(DVec3::X * f64::from(at)), 9))
            .collect();
        let scene = Scene::new()
            .with(Layer::mesh("big", big.clone(), MeshStyle::default()))
            .with(Layer::mesh("small", small.clone(), edged).instances(copies));
        let view = looking_down(DVec3::ZERO, 30.);
        let caps = Capabilities::default();
        let first = (CHUNK_TRIANGLES as f64 * 2.).ceil();
        // Mode, budget, then triangles drawn and whether any waited.
        let all = big.len() + 3 * small.len();
        for (mode, units, planned, waited) in [
            (PlanMode::Interactive, f64::INFINITY, all, false),
            (PlanMode::Interactive, first + 1., CHUNK_TRIANGLES, true),
            (PlanMode::Rested, first + 1., all, true),
        ] {
            let list = Planner::default().plan(&scene, view, &budget(units), &caps, mode, &());
            assert_eq!(list.stats.meshes.planned, planned, "{mode:?} {units}");
            let waiting = list.quality.0.iter().any(|d| d.what == Degraded::Deferred);
            assert_eq!(waiting, waited, "{mode:?} {units}");
        }
        let list = Planner::default().plan(
            &scene,
            view,
            &budget(f64::INFINITY),
            &caps,
            PlanMode::Rested,
            &(),
        );
        let small_items: Vec<_> = list.items.iter().filter(|i| &*i.name == "small").collect();
        let kinds: Vec<_> = small_items
            .iter()
            .map(|i| (i.instance, kind(&i.geometry), i.pickable))
            .collect();
        let expected: Vec<_> = [("meshes", true), ("lines", false)]
            .into_iter()
            .flat_map(|(kind, pickable)| (0..3).map(move |at| (Some(at), kind, pickable)))
            .collect();
        assert_eq!(kinds, expected);
        assert_eq!(scene.layers()[1].bounds().max.x, small.bounds().max.x + 2.);
    }

    #[test]
    fn glyphs_thin_to_their_spacing_always_and_to_the_budget_as_points_do() {
        use crate::glyph::{GlyphSet, GlyphStyle};
        let side = 150;
        let positions: Vec<Vec3> = (0..side * side)
            .map(|i| Vec3::new((i % side) as f32, (i / side) as f32, 0.) * 0.01)
            .collect();
        let glyphs = GlyphSet::new(positions, vec![Vec3::X; side * side]);
        let view = looking_down(DVec3::new(0.75, 0.75, 0.), 20.);
        use PlanMode::{Interactive, Rested};
        // Spacing, budget, mode: thinned, reported.
        for (spacing, units, mode, thinned, reported) in [
            (0., f64::INFINITY, Rested, false, false),
            (20., f64::INFINITY, Rested, true, false),
            (0., 1_000., Interactive, true, false),
            (0., 1_000., Rested, true, true),
        ] {
            let style = GlyphStyle::default().spacing(spacing);
            let scene = Scene::new().with(Layer::glyphs("field", glyphs.clone(), style));
            let caps = Capabilities::default();
            let list = Planner::default().plan(&scene, view, &budget(units), &caps, mode, &());
            let case = format!("{spacing} {units} {mode:?}");
            let planned = list.stats.glyphs.planned;
            assert_eq!(planned < glyphs.len(), thinned, "{case}: {planned}");
            assert!(planned > 0, "{case}");
            assert_eq!(!list.quality.is_full(), reported, "{case}");
            assert_eq!(list.items[0].pass, Pass::Opaque);
        }
    }

    #[test]
    fn a_selected_terrain_cell_selects_the_triangles_over_it_at_any_stride() {
        use crate::terrain::{HeightGrid, HeightStyle};
        let side = 300;
        // A ripple's height, the selected cell, whether tiles are coarse.
        for (ripple, [x, y], coarse) in [(0., [20, 2], true), (3., [150, 140], false)] {
            let heights: Vec<f32> = (0..side * side)
                .map(|at| ((at % side) as f32 * 0.7).sin() * ripple)
                .collect();
            let grid = HeightGrid::new(DVec3::ZERO, DVec2::ONE, [side, side], heights);
            let layer = Layer::height_grid("terrain", grid.clone(), HeightStyle::default());
            let mut scene = Scene::new().with(layer);
            let mut selection = crate::selection::SelectionSet::new();
            selection.insert(LayerId(1), [x + y * (side - 1)]);
            scene.set_selection(selection);
            let camera = looking_down(DVec3::splat(150.), 200.).camera;
            // Until its strides are measured, a grid draws coarse and waits.
            let waiting = rested(&scene, camera, (800, 600));
            let coarsest = (waiting.items.iter()).all(|i| i.node.is_some_and(|n| n.0 >> 32 == 7));
            let pending = waiting
                .quality
                .0
                .iter()
                .any(|d| d.what == Degraded::Pending);
            assert!(coarsest && pending && !waiting.items.is_empty());
            grid.prepare();
            let list = rested(&scene, camera, (800, 600));
            let centre = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
            let (mut held, mut levels) = (0, Vec::new());
            for item in &list.items {
                let Geometry::Mesh(mesh) = &item.geometry else {
                    continue;
                };
                levels.push(item.node.map_or(0, |n| n.0 >> 32));
                for slot in 0..item.count {
                    let id = item.pick_base + slot as u32;
                    let chosen = crate::render::chosen(&list.selected, id);
                    let corners = mesh.triangle(slot).expect("a triangle");
                    let (low, high) = corners.iter().fold((DVec2::MAX, DVec2::MIN), |(l, h), c| {
                        (l.min(c.truncate()), h.max(c.truncate()))
                    });
                    // Skirts stand upright, so their footprint is a line.
                    if (high - low).min_element() > 0. {
                        let over = low.cmple(centre).all() && high.cmpge(centre).all();
                        assert_eq!(chosen, over, "triangle {slot} from {low} to {high}");
                    }
                    held += usize::from(chosen);
                }
            }
            assert!(held >= 2, "{x} {y}");
            assert_eq!(levels.iter().any(|&l| l > 0), coarse, "{levels:?}");
        }
    }

    #[test]
    fn volumes_plan_by_style_and_report_what_falls_short() {
        use crate::volume::{Slice, TransferFunction, Volume, VolumeData, VolumeStyle, iso_node};
        use graphite_ui_view::Degradation;
        let volume = Arc::new(Volume::new(
            [8; 3],
            Vec3::ONE,
            VolumeData::F32(vec![1.; 512].into()),
        ));
        let surface = Geometry::Mesh(Arc::new(crate::scene::Mesh::new(
            vec![Vec3::ZERO; 3],
            vec![[0, 1, 2]],
        )));
        struct Iso(Geometry);
        impl NodeLookup for Iso {
            fn node(&self, key: &NodeKey) -> Option<Geometry> {
                (key.node == iso_node(2., 0)).then(|| self.0.clone())
            }
        }
        let view = looking_down(DVec3::splat(3.5), 30.);
        let march = VolumeStyle::RayMarch(TransferFunction::default());
        let iso = VolumeStyle::Iso {
            values: vec![2., 3.],
            surface: crate::scene::MeshStyle::default(),
        };
        let slices = VolumeStyle::Slices {
            slices: vec![Slice::axis(2, 3.), Slice::axis(0, 3.), Slice::axis(0, 30.)],
            ramp: crate::scene::Ramp::Gray,
            range: None,
        };
        let full = Capabilities::default();
        let reduced = Capabilities::default().with(RAY_MARCH, Support::Reduced);
        use PlanMode::{Interactive, Rested};
        // Style, capabilities, mode; then the items' passes and kinds, the
        // march's sampling factor and what is reported.
        for (style, caps, mode, kinds, factor, reported) in [
            (
                &slices,
                &full,
                Rested,
                [Kind::Volumes, Kind::Volumes].as_slice(),
                0,
                None,
            ),
            (&march, &full, Rested, &[Kind::Volumes], 1, None),
            (
                &march,
                &reduced,
                Rested,
                &[Kind::Volumes],
                2,
                Some((Degraded::Reduced, Cause::CpuBackend)),
            ),
            (
                &march,
                &reduced,
                Interactive,
                &[Kind::Lines],
                0,
                Some((Degraded::Reduced, Cause::CpuBackend)),
            ),
            (
                &iso,
                &full,
                Rested,
                &[Kind::Meshes],
                0,
                Some((Degraded::Pending, Cause::Source)),
            ),
        ] {
            let scene = Scene::new().with(Layer::volume("ball", volume.clone(), style.clone()));
            let list = Planner::default().plan(
                &scene,
                view,
                &budget(1e9),
                caps,
                mode,
                &Iso(surface.clone()),
            );
            let found: Vec<Kind> = list
                .items
                .iter()
                .map(|item| Kind::of(&item.geometry))
                .collect();
            let case = format!("{style:?} {mode:?}");
            assert!(found == kinds, "{case}");
            let marched = list.items.iter().find(|item| item.pass == Pass::Volumes);
            assert_eq!(
                marched.map_or(0, |item| item.style.volume.factor),
                factor,
                "{case}"
            );
            let reported_as = |d: &Degradation| (d.what, d.cause.clone());
            assert_eq!(list.quality.0.first().map(reported_as), reported, "{case}");
            if matches!(style, VolumeStyle::Iso { .. }) {
                assert_eq!(
                    list.wanted,
                    [NodeKey {
                        layer: scene.layers()[0].id,
                        node: iso_node(3., 0)
                    }]
                );
            }
        }
    }

    #[test]
    fn planning_ten_thousand_chunks_is_quick() {
        let chunks = (0..10_000).map(|i| {
            let at = DVec3::new((i % 100) as f64, (i / 100) as f64, 0.);
            crate::cloud::PointChunk::new(at, vec![Vec3::ZERO; 4])
        });
        let scene = Scene::new().with(Layer::points(
            "tiles",
            PointCloud::from_chunks(chunks),
            PointStyle::default(),
        ));
        let view = looking_down(DVec3::new(50., 50., 0.), 120.);
        let planner = Planner::default();
        // The mean of this thread's CPU time: other processes taking the
        // cores say nothing of the planner. Runs add up to a span many times
        // the clock's tick.
        let (started, mut runs) = (cpu_time(), 0);
        while runs < 5 || cpu_time() - started < Duration::from_millis(250) {
            let list = planner.plan(
                &scene,
                view,
                &budget(1e6),
                &Capabilities::default(),
                PlanMode::Interactive,
                &(),
            );
            assert_eq!(list.stats.points.chunks, 10_000);
            runs += 1;
        }
        let ms = (cpu_time() - started).as_secs_f64() * 1e3 / f64::from(runs);
        let limit = if cfg!(debug_assertions) { 50. } else { 1. };
        assert!(ms < limit, "{ms:.2} ms");
    }

    /// The CPU time of this thread.
    #[cfg(windows)]
    fn cpu_time() -> Duration {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> isize;
            fn GetThreadTimes(
                thread: isize,
                creation: *mut [u32; 2],
                exit: *mut [u32; 2],
                kernel: *mut [u32; 2],
                user: *mut [u32; 2],
            ) -> i32;
        }
        let mut times = [[0_u32; 2]; 4];
        let [creation, exit, kernel, user] = times.each_mut().map(std::ptr::from_mut);
        // SAFETY: the current thread's pseudo-handle and four FILETIMEs to write.
        let ok = unsafe { GetThreadTimes(GetCurrentThread(), creation, exit, kernel, user) };
        assert_ne!(ok, 0, "GetThreadTimes");
        let ticks = |[low, high]: [u32; 2]| u64::from(low) | u64::from(high) << 32;
        Duration::from_nanos((ticks(times[2]) + ticks(times[3])) * 100)
    }

    /// The CPU time of this thread.
    #[cfg(unix)]
    fn cpu_time() -> Duration {
        #[repr(C)]
        struct Timespec {
            seconds: std::ffi::c_long,
            nanos: std::ffi::c_long,
        }
        unsafe extern "C" {
            fn clock_gettime(clock: std::ffi::c_int, at: *mut Timespec) -> std::ffi::c_int;
        }
        const THREAD_CPU: std::ffi::c_int = if cfg!(target_vendor = "apple") { 16 } else { 3 };
        let mut at = Timespec {
            seconds: 0,
            nanos: 0,
        };
        // SAFETY: a valid clock id and a timespec to write.
        assert_eq!(
            unsafe { clock_gettime(THREAD_CPU, &mut at) },
            0,
            "clock_gettime"
        );
        Duration::new(at.seconds as u64, at.nanos as u32)
    }
}
