//! The planner: a pure function from a scene and a view to the draw list
//! both renderers draw. It culls chunks by their bounds, thins point chunks
//! to their footprint and to the frame's budget, resolves styles to ramp
//! tables, assigns pick ids and fits the depth range to what is left.
use crate::camera::{Camera, Projection};
use crate::render::Span;
use crate::scene::{Aabb, ColorBy, Content, Layer, LayerId, Rgb, Scene, Shading};
use crate::source::{Geometry, NodeId};
use glam::{DAffine3, DVec2};
use graphite_ui_view::{
    Budgets, CacheKey, Capabilities, Cause, Degraded, LodPolicy, PlanMode, Quality, SourceCache,
    Support,
};
use std::sync::Arc;

/// Splats of a thinned frame grow by the root of the thinning, to at most
/// this, so a moving view stays filled.
const MAX_GROWTH: f32 = 2.5;
/// Frame pixels beyond the edge where a chunk still counts as seen: the
/// widest splat.
const MARGIN: f64 = 32.;

/// What drawing one element of each kind costs, in the units the `Pacer`
/// learns per millisecond.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct CostModel {
    pub point: f64,
    pub segment: f64,
    pub triangle: f64,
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
            min_points: 250_000,
        }
    }
}

/// The pass an item is drawn in; passes run in this order over one depth
/// buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Pass {
    /// Points, then surfaces.
    Opaque,
    Lines,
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
}

/// A style resolved for drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawStyle {
    pub color: Coloring,
    /// A point's diameter or a line's width, in frame pixels.
    pub size: f32,
    pub shading: Shading,
    pub opacity: f32,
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
    pub geometry: Geometry,
    /// A point cloud's chunk; nought for other kinds.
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
    pub clipped: bool,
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
    /// Cost units planned.
    pub cost: f64,
    /// Cost units of visible elements left out to fit the budget.
    pub deferred_cost: f64,
    /// The share of the points in view that are drawn, 0 to 1.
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
}

/// The kinds, as statistics and capabilities name them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Points,
    Lines,
    Meshes,
}

impl Kind {
    fn of(geometry: &Geometry) -> Self {
        match geometry {
            Geometry::Points(_) => Self::Points,
            Geometry::Lines(_) => Self::Lines,
            Geometry::Mesh(_) => Self::Meshes,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Points => "points",
            Self::Lines => "lines",
            Self::Meshes => "meshes",
        }
    }
    fn stats(self, stats: &mut PlanStats) -> &mut KindStats {
        match self {
            Self::Points => &mut stats.points,
            Self::Lines => &mut stats.lines,
            Self::Meshes => &mut stats.meshes,
        }
    }
}

/// The capability name of a kind of geometry: `points`, `lines` or
/// `meshes`.
pub fn kind(geometry: &Geometry) -> &'static str {
    Kind::of(geometry).name()
}

/// Where a box falls in a frame: `None` when out of view, else the frame
/// pixels it covers, at most the whole frame.
fn footprint(camera: &Camera, size: DVec2, bounds: &Aabb) -> Option<f64> {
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
        _ => return Some(whole),
    }
    let out = high.cmplt(DVec2::splat(-MARGIN)).any() || low.cmpgt(size + MARGIN).any();
    if out {
        return None;
    }
    let seen = (high.min(size) - low.max(DVec2::ZERO)).max(DVec2::ONE);
    Some((seen.x * seen.y).min(whole))
}

/// A chunk that is in view, before the budget is applied.
struct Candidate {
    layer: usize,
    node: Option<NodeId>,
    geometry: Geometry,
    chunk: usize,
    len: usize,
    want: usize,
    kind: Kind,
    bounds: Aabb,
    eye_relative: DAffine3,
    style: Arc<(DrawStyle, f32)>,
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
        let (mut quality, mut wanted, mut candidates) =
            (Quality::default(), Vec::new(), Vec::new());
        for (index, layer) in scene.layers().iter().enumerate() {
            if !layer.visible || layer.opacity <= 0. {
                continue;
            }
            let geometries = match (&layer.content, layer.geometry()) {
                (Content::Source { source, .. }, _) => {
                    let key = NodeKey {
                        layer: layer.id,
                        node: source.root().id,
                    };
                    wanted.push(key);
                    let loaded = nodes.node(&key);
                    if loaded.is_none() {
                        quality.push(layer.name.to_string(), Degraded::Pending, Cause::Source);
                    }
                    loaded.map(|geometry| (Some(key.node), geometry))
                }
                (_, geometry) => geometry.map(|geometry| (None, geometry)),
            };
            let Some((node, geometry)) = geometries else {
                continue;
            };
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
            let style = Arc::new(self.style(layer, &geometry, height, view.scale));
            let mut add = |chunk: usize, bounds: Aabb, len: usize, origin| {
                let counts = kind.stats(&mut stats);
                counts.elements += len;
                counts.chunks += 1;
                let world = bounds.transformed(layer.transform);
                let Some(area) = footprint(camera, size, &world).filter(|_| len > 0) else {
                    counts.culled += 1;
                    return;
                };
                let thinned = (area * self.lod.density).ceil() as usize;
                let want = if interactive && kind == Kind::Points {
                    len.min(thinned.max(1))
                } else {
                    len
                };
                candidates.push(Candidate {
                    layer: index,
                    node,
                    geometry: geometry.clone(),
                    chunk,
                    len,
                    want,
                    kind,
                    bounds: world,
                    eye_relative: DAffine3::from_translation(-camera.eye)
                        * layer.transform
                        * DAffine3::from_translation(origin),
                    style: style.clone(),
                });
            };
            match &geometry {
                Geometry::Points(cloud) => {
                    for (chunk, part) in cloud.chunks().iter().enumerate() {
                        add(chunk, part.bounds(), part.len(), part.origin());
                    }
                }
                Geometry::Lines(lines) => {
                    add(0, lines.bounds(), lines.segments().len(), lines.origin())
                }
                Geometry::Mesh(mesh) => add(0, mesh.bounds(), mesh.len(), mesh.origin()),
            }
        }

        let (points, fixed): (Vec<&Candidate>, Vec<&Candidate>) =
            candidates.iter().partition(|c| c.kind == Kind::Points);
        let fixed_cost: f64 = fixed.iter().map(|c| c.len as f64 * self.unit(c.kind)).sum();
        let wanted_points: usize = points.iter().map(|c| c.want).sum();
        let floor = self.costs.min_points as f64 * self.costs.point;
        let affordable = (budgets.draw_units - fixed_cost).max(floor);
        let point_cost = wanted_points as f64 * self.costs.point;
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

        let order = |c: &Candidate| match c.kind {
            Kind::Points => 0,
            Kind::Meshes => 1,
            Kind::Lines => 2,
        };
        let mut sorted: Vec<&Candidate> = candidates.iter().collect();
        sorted.sort_by_key(|c| order(c));
        let (mut items, mut spans) = (Vec::new(), Vec::new());
        let (mut base, mut lit_below) = (0_u32, 0_u32);
        let mut drawn = Aabb::EMPTY;
        let mut cut_layers = Vec::new();
        for candidate in sorted {
            let count = if candidate.kind == Kind::Points {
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
            let layer = &scene.layers()[candidate.layer];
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
                pickable: layer.pickable,
            });
            items.push(DrawItem {
                layer: candidate.layer,
                id: layer.id,
                name: layer.name.clone(),
                node: candidate.node,
                geometry: candidate.geometry.clone(),
                chunk: candidate.chunk,
                count,
                pass: if candidate.kind == Kind::Lines {
                    Pass::Lines
                } else {
                    Pass::Opaque
                },
                eye_relative: candidate.eye_relative,
                style,
                pick_base: base,
                pickable: layer.pickable,
                clipped: layer.clipped,
            });
            base = end;
            if candidate.kind == Kind::Points {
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
        DrawList {
            view: fitted(view, &drawn),
            items,
            spans,
            lit_below,
            stats,
            quality,
            wanted,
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
        let resolve = |color: &ColorBy,
                       index: &dyn Fn(&str) -> Option<usize>,
                       own_range: &dyn Fn(usize) -> Option<[f64; 2]>| {
            let table = |ramp: &crate::scene::Ramp| Arc::<[Rgb]>::from(ramp.table());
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
            }
        };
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
            (Geometry::Mesh(mesh), content) => {
                let style = match content {
                    Content::Mesh { style, .. } => style.clone(),
                    _ => source.map(|s| s.mesh.clone()).unwrap_or_default(),
                };
                let range =
                    |index: usize| mesh.attributes().get(index).map(|a| a.range.map(f64::from));
                let index = |name: &str| mesh.attributes().iter().position(|a| &*a.name == name);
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
                (color, style.width * scale, Shading::Unlit)
            }
        };
        let style = DrawStyle {
            color,
            size,
            shading,
            opacity: layer.opacity.clamp(0., 1.),
        };
        (style, size)
    }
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
mod tests {
    use super::*;
    use crate::cloud::PointCloud;
    use crate::scene::{LineSet, LineStyle, PointStyle};
    use crate::source::MemorySource;
    use glam::{DVec3, Vec3};
    use std::time::Instant;

    fn lattice(side: usize, at: DVec3) -> PointCloud {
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

    #[test]
    fn sources_are_wanted_then_drawn_and_unsupported_kinds_reported() {
        let cloud = lattice(10, DVec3::ZERO);
        let source = Arc::new(MemorySource::new(Geometry::Points(Arc::new(cloud))));
        let mut scene = Scene::new();
        let id = scene.push(Layer::source("streamed", source, Default::default()));
        let view = looking_down(DVec3::ZERO, 5.);
        let planner = Planner::default();
        let full = Capabilities::default();
        let plan = |caps: &Capabilities, nodes: &dyn NodeLookup| {
            planner.plan(
                &scene,
                view,
                &budget(f64::INFINITY),
                caps,
                PlanMode::Rested,
                nodes,
            )
        };
        let waiting = plan(&full, &());
        assert_eq!(
            waiting.wanted,
            [NodeKey {
                layer: id,
                node: NodeId(0)
            }]
        );
        assert_eq!(waiting.quality.0[0].what, Degraded::Pending);
        struct Loaded(Geometry);
        impl NodeLookup for Loaded {
            fn node(&self, _: &NodeKey) -> Option<Geometry> {
                Some(self.0.clone())
            }
        }
        let loaded = Loaded(Geometry::Points(Arc::new(lattice(10, DVec3::ZERO))));
        let drawn = plan(&full, &loaded);
        assert!(drawn.quality.is_full() && drawn.items[0].node == Some(NodeId(0)));
        let without = full.with("points", Support::Unsupported);
        let refused = plan(&without, &loaded);
        assert!(refused.items.is_empty());
        assert_eq!(refused.quality.0[0].cause, Cause::Capability);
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
        let started = Instant::now();
        let list = planner.plan(
            &scene,
            view,
            &budget(1e6),
            &Capabilities::default(),
            PlanMode::Interactive,
            &(),
        );
        let ms = started.elapsed().as_secs_f64() * 1e3;
        assert_eq!(list.stats.points.chunks, 10_000);
        let limit = if cfg!(debug_assertions) { 50. } else { 1. };
        assert!(ms < limit, "{ms:.2} ms");
    }
}
