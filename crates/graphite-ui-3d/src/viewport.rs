//! The viewport entity: it owns the camera, routes input through its tools
//! and bindings to a camera controller, keeps renders in flight off the UI
//! thread and shows the latest frame.
use crate::backend::AutoRenderer;
use crate::bookmark::Bookmark;
use crate::camera::{Camera, Projection, StandardView, turntable};
use crate::cube::{self, CubeState};
use crate::grid::{self, Grid};
use crate::lines::LineSet;
use crate::measure::Measurement;
use crate::nav::{MOVES, Overlay, Space3d, ToolContext, actions3d, presets3d};
use crate::overlay;
use crate::plan::{Coloring, Pass as DrawPass};
use crate::plan::{DrawList, NodeKey, NodeLookup, PlanView, Planner};
use crate::render::item_cuts;
use crate::render::{
    Antialias, Cancel, CpuAntialias, EyeDome, Frame, FrameStats, Highlight, Lighting, Picks,
    RenderRequest, RenderSettings, Renderer, elapsed_ms, span_of,
};
use crate::scene::{Content, Layer, LayerId, Mesh, Rgb, Scene};
use crate::section::Section;
use crate::selection::{
    Occlusion, Outline, Region, SelectGranularity, SelectionSet, select_region,
};
use crate::snapping::{ElementSnap, PrioritySnap};
use crate::snapshot::{self, Overlays, Snapshot, SnapshotContent};
use crate::software::pixel_ray;
use crate::solid::{self, Cap, CapFrom, Caps, Loops};
use crate::source::{Geometry, NodeId, SourceNode};
use crate::volume::{March, Volume, box_span, iso_of, isosurface, offsets_of};
use glam::{DAffine3, DVec2, DVec3, Vec2, Vec3};
use graphite_ui::RunCommand;
use graphite_ui::gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Corners, DispatchPhase, Entity, EventEmitter,
    FocusHandle, Focusable, Hitbox, HitboxBehavior, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, KeyUpEvent, Keystroke, ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, OperatingSystem, ParentElement, PinchEvent, Pixels, Point, Render, RenderImage,
    RenderOnce, Rgba, ScrollEvent, SharedString, Styled, Task, ViewElement, Window, canvas, div,
    point, px,
};
use graphite_ui::strings::Text;
use graphite_ui::theme::palette;
use graphite_ui_view::{
    Action, ActionParams, BudgetPolicy, CachePolicy, CameraController, CancelStep, Capabilities,
    Cause, Clock, Containment, DefaultClassifier, Degraded, DeviceClassifier, Flow, FrameHook,
    GpuPreference, Inertia, InputPreset, InputRouter, Job, ModifierPolicy, Modifiers, PacedBudget,
    Pacer, Phase, PlanMode, Quality, QualityBadge, RenderBackend, ScaleBar, SelectGesture,
    SelectOp, SelectionPolicy, Snap, SnapKind, SnapQuery, Snapping, SnapshotOptions, SourceCache,
    StatsOverlay, Tool, ToolEvent, ToolStack, Transition, ViewInfo, ViewInput, ViewQueries,
    ZoomControl, actions, easing, run_hooks,
};
use image::RgbaImage;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const PICK_RADIUS: f32 = 4.;
/// Pixels within which the pointer snaps.
const SNAP_RADIUS: f64 = 10.;
/// What a move command run once moves, in sixtieths of a second of a held key.
const MOVE_STEP: f64 = 6.;
/// Commands that ease to their view rather than jump.
const EASED: [&str; 11] = [
    actions::FIT,
    actions::CENTER,
    actions::ZOOM_IN,
    actions::ZOOM_OUT,
    actions3d::VIEW_TOP,
    actions3d::VIEW_BOTTOM,
    actions3d::VIEW_FRONT,
    actions3d::VIEW_BACK,
    actions3d::VIEW_LEFT,
    actions3d::VIEW_RIGHT,
    actions3d::VIEW_ISOMETRIC,
];
/// Frames whose pixels may be on their way back at once; each holds a
/// thread, a staging buffer and an id target.
const IN_FLIGHT: usize = 2;

/// A palette colour as a layer or background colour.
pub fn rgb(color: Hsla) -> Rgb {
    let color = Rgba::from(color);
    [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as u8)
}

/// What part of a layer a pick found, by its index in the layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Element {
    Point(usize),
    /// A segment by its index in the line set, and the polyline it is in.
    Segment {
        index: usize,
        polyline: usize,
    },
    Triangle(usize),
    /// A glyph by its index in its set.
    Glyph(usize),
    /// A grid point of a volume by its index, `x + nx * (y + ny * z)`.
    Voxel(usize),
    /// A triangle of the cap a section cuts in a solid, by the section's
    /// index in the scene.
    Cap {
        section: usize,
        triangle: usize,
    },
    /// A cell of a height grid by its index, `column + row * (columns -
    /// 1)`; the pick's position is on the grid's own heights, before any
    /// exaggeration.
    Cell {
        index: usize,
        column: usize,
        row: usize,
    },
}

/// An element under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    pub layer: LayerId,
    /// The source node it was loaded with, in a streamed layer.
    pub node: Option<NodeId>,
    pub element: Element,
    /// The layer's instance it is in, if the layer has instances.
    pub instance: Option<usize>,
    /// The caller's id for what was picked, such as a polyline's.
    pub id: Option<u64>,
    /// The point itself, or where the pointer meets a segment or triangle.
    pub position: DVec3,
    /// A triangle's unit normal in the world.
    pub normal: Option<DVec3>,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ViewportEvent {
    CameraChanged(Camera),
    /// A click on an element.
    Picked(Pick),
    Hovered(Option<Pick>),
    /// A new frame is on screen.
    FramePresented(FrameStats),
    /// The renderer was chosen, or moved to the CPU after losing the GPU.
    BackendChanged(RenderBackend),
    /// What the frame on screen left out changed; see [`Viewport3d::quality`].
    QualityChanged(Quality),
    /// A bound action the view does not handle itself.
    Action(Action),
    /// The clock moved to this time.
    TimeChanged(f64),
    /// A measuring tool finished a measurement.
    Measured(Measurement),
    SelectionChanged(SelectionSet),
    /// A tool moved, turned or flipped the scene's sections.
    SectionsChanged(Vec<Section>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportOptions {
    /// The most device pixels a frame may have; a larger viewport is drawn
    /// smaller and stretched.
    pub max_pixels: usize,
    /// What a frame may cost while the view is changing; a scene too large
    /// for it is thinned until the view rests.
    pub frame_budget_ms: f32,
    /// What the GPU keeps of the scene's data; the least recently drawn
    /// goes first.
    pub gpu_memory_bytes: usize,
    /// How long the view stays still before a frame that was thinned,
    /// left anything out or drawn rough is drawn again in full.
    pub rest_ms: f32,
    /// The GPU where a hardware adapter allows (`Auto`, which the
    /// environment's [`RENDERER_VAR`](crate::RENDERER_VAR) may override),
    /// or either backend forced; for the default renderer only.
    pub renderer: GpuPreference,
    pub eye_dome: Option<EyeDome>,
    pub antialias: Antialias,
    pub lighting: Lighting,
    /// How the selection is drawn; `None` follows the theme's accent.
    pub highlight: Option<Highlight>,
    /// `None` follows the theme.
    pub background: Option<Rgb>,
    /// The view cube in the top right corner.
    pub gizmo: bool,
    /// The view cube's face labels for +X, -X, +Y, -Y, +Z and -Z; `None`
    /// names them Right, Left, Back, Front, Top and Bottom.
    pub axis_labels: Option<[&'static str; 6]>,
    /// A grid on a plane, stepped to the view.
    pub grid: Option<Grid>,
    pub legend: bool,
    pub stats: bool,
    pub zoom_control: bool,
    pub scale_bar: bool,
    /// The world unit, such as `m`, written on the scale bar.
    pub unit: &'static str,
    /// A warning badge in `ViewportPane` while frames are drawn on the CPU.
    pub backend_badge: bool,
    /// How much of what it hits a click or region selects.
    pub granularity: SelectGranularity,
    /// Whether regions select hidden elements.
    pub occlusion: Occlusion,
}

impl Default for ViewportOptions {
    fn default() -> Self {
        Self {
            max_pixels: 3_000_000,
            frame_budget_ms: 25.,
            gpu_memory_bytes: 1 << 30,
            rest_ms: 120.,
            renderer: GpuPreference::Auto,
            eye_dome: Some(EyeDome::default()),
            antialias: Antialias::default(),
            lighting: Lighting::default(),
            highlight: None,
            background: None,
            gizmo: true,
            axis_labels: None,
            grid: None,
            legend: true,
            stats: true,
            zoom_control: true,
            scale_bar: true,
            unit: "",
            backend_badge: true,
            granularity: SelectGranularity::Element,
            occlusion: Occlusion::All,
        }
    }
}

impl ViewportOptions {
    /// What frames are drawn with, around a background.
    fn settings(&self, background: Rgb) -> RenderSettings {
        let accent = rgb(palette().accent);
        let highlight = self.highlight.unwrap_or(Highlight {
            tint: accent,
            outline: accent,
            ..Highlight::default()
        });
        RenderSettings {
            highlight,
            antialias: self.antialias,
            lighting: self.lighting,
            ..RenderSettings::new(background, self.eye_dome)
        }
    }
}

/// The frame size for a viewport of `logical` pixels: device resolution,
/// scaled down evenly to stay within `max_pixels`.
fn frame_size(logical: Vec2, scale: f32, max_pixels: usize) -> Option<(u32, u32)> {
    let device = logical * scale;
    if device.min_element() < 1. || max_pixels == 0 {
        return None;
    }
    let shrink = (max_pixels as f32 / (device.x * device.y)).sqrt().min(1.);
    let side = |length: f32| ((length * shrink).round() as u32).max(1);
    Some((side(device.x), side(device.y)))
}

#[derive(Clone, Copy, PartialEq)]
struct Extent {
    logical: Vec2,
    /// The window's device pixels per logical pixel.
    scale: f32,
    width: u32,
    height: u32,
}

impl Extent {
    fn new(logical: Vec2, scale: f32, max_pixels: usize) -> Option<Self> {
        let (width, height) = frame_size(logical, scale, max_pixels)?;
        Some(Self {
            logical,
            scale,
            width,
            height,
        })
    }
    /// Frame pixels per logical pixel.
    fn ratio(&self) -> f32 {
        self.width as f32 / self.logical.x
    }
}

struct Shown {
    image: Arc<RenderImage>,
    picks: Box<dyn Picks>,
    /// Frames are numbered as started, as their readbacks may finish out of
    /// order.
    sequence: u64,
    list: Arc<DrawList>,
    scene: Arc<Scene>,
    stats: FrameStats,
    /// Only a painted image has a texture to release.
    painted: bool,
}

impl Shown {
    fn camera(&self) -> Camera {
        self.list.view.camera
    }
}

/// A frame on its way: what it draws and how it was planned.
#[derive(Clone)]
struct Planned {
    request: RenderRequest,
    scene: Arc<Scene>,
    mode: PlanMode,
}

/// A frame being submitted to the renderer; once submitted, its readback
/// runs on while the next frame is submitted.
struct Pass {
    cancel: Cancel,
    full: bool,
}

/// The default tool: it passes everything on to the bindings.
struct Navigate;

impl Tool<Space3d> for Navigate {
    fn id(&self) -> &str {
        "navigate"
    }
    fn event(&mut self, _: &ToolEvent<DVec3>, _: &mut ToolContext) -> Flow {
        Flow::Pass
    }
}

/// Loaded nodes and listed children, as the planner reads them.
struct Tree<'a> {
    nodes: &'a SourceCache<NodeKey, Geometry>,
    listed: &'a HashMap<NodeKey, Option<Arc<[SourceNode]>>>,
}

impl<'a> Tree<'a> {
    fn new(
        nodes: &'a SourceCache<NodeKey, Geometry>,
        listed: &'a HashMap<NodeKey, Option<Arc<[SourceNode]>>>,
    ) -> Self {
        Self { nodes, listed }
    }
}

impl NodeLookup for Tree<'_> {
    fn node(&self, key: &NodeKey) -> Option<Geometry> {
        self.nodes.node(key)
    }
    fn children(&self, key: &NodeKey) -> Option<Arc<[SourceNode]>> {
        self.listed.get(key)?.clone()
    }
    fn failed(&self, key: &NodeKey) -> bool {
        self.nodes.failed(key)
    }
}

/// What the controller may ask of the frame on screen.
struct Queries<'a> {
    shown: Option<&'a Shown>,
    extent: Option<Extent>,
    scene: &'a Scene,
    selection_center: Option<DVec3>,
    caps: &'a [Arc<Cap>],
}

impl Queries<'_> {
    /// The grid point where the ray-march under `at` first turns half
    /// opaque, nearer than `depth`.
    fn marched(&self, at: DVec2, depth: f32) -> Option<Pick> {
        let (shown, extent) = (self.shown?, self.extent?);
        let list = &shown.list;
        let item = list
            .items
            .iter()
            .find(|item| item.pass == DrawPass::Volumes)?;
        let (Geometry::Volume(volume), Coloring::Attribute { table, range, .. }) =
            (&item.geometry, &item.style.color)
        else {
            return None;
        };
        let view = &list.view;
        let size = Vec2::new(view.width as f32, view.height as f32);
        let projector = view
            .camera
            .projector(size, view.near)
            .placed(item.eye_relative);
        let (inverse, shift) = offsets_of(&projector);
        let (origin, direction) = pixel_ray(&projector, (at * f64::from(extent.ratio())).as_vec2());
        let (origin, direction) = (inverse * origin - shift, inverse * direction);
        let [enter, leave] = box_span(origin, direction, volume.extent());
        let (cuts, march) = (
            item_cuts(list, item),
            March::new(volume, &item.style.volume, table, *range),
        );
        let span = [enter.max(projector.near), leave.min(depth)];
        let t = march
            .run(origin, direction, span, 0., |p| cuts.keeps(p))
            .half?;
        let layer = shown.scene.layers().get(item.layer)?;
        let local = (origin + direction * t).as_dvec3() + volume.origin();
        let (element, position) = voxel(
            volume,
            layer.transform,
            layer.transform.transform_point3(local),
        )?;
        Some(Pick {
            layer: layer.id,
            node: None,
            instance: None,
            element,
            id: None,
            position,
            normal: None,
        })
    }
}

/// The grid point of `volume` nearest `world`, and where it is.
fn voxel(volume: &Volume, transform: DAffine3, world: DVec3) -> Option<(Element, DVec3)> {
    let local = transform.inverse().transform_point3(world) - volume.origin();
    let [x, y, z] = volume.nearest(local.as_vec3())?;
    let [nx, ny, _] = volume.dims();
    let at =
        volume.origin() + (volume.spacing() * Vec3::new(x as f32, y as f32, z as f32)).as_dvec3();
    Some((
        Element::Voxel(x + nx * (y + ny * z)),
        transform.transform_point3(at),
    ))
}

impl Queries<'_> {
    fn hit(&self, at: DVec2) -> Option<(&Shown, crate::render::Hit, DVec3)> {
        let (shown, extent) = (self.shown?, self.extent?);
        let ratio = f64::from(extent.ratio());
        let pixel = (at * ratio).floor();
        let radius = (f64::from(PICK_RADIUS) * ratio).round() as i32;
        let hit = shown.picks.pick(pixel.x as i32, pixel.y as i32, radius)?;
        let world = shown
            .camera()
            .unproject(at, f64::from(hit.depth), extent.logical.as_dvec2());
        Some((shown, hit, world))
    }
    fn pick(&self, at: DVec2) -> Option<Pick> {
        let hit = self.hit(at);
        let depth = hit.as_ref().map_or(f32::INFINITY, |(_, hit, _)| hit.depth);
        if let Some(pick) = self.marched(at, depth) {
            return Some(pick);
        }
        let (shown, hit, world) = hit?;
        let item = shown.list.items.get(hit.item)?;
        if let Geometry::Mesh(mesh) = &item.geometry
            && let Some(cap) =
                (self.caps.iter()).find(|c| c.fill().is_some_and(|f| Arc::ptr_eq(f, mesh)))
        {
            let triangle = item.element(hit.index);
            return Some(Pick {
                layer: cap.source.layer,
                node: None,
                instance: None,
                element: Element::Cap {
                    section: cap.source.index,
                    triangle,
                },
                id: None,
                position: world,
                normal: world_normal(mesh, triangle, item.eye_relative),
            });
        }
        let layer = shown.scene.layers().get(item.layer)?;
        let place = layer.placement(item.instance);
        let (mut id, mut normal) = (None, None);
        let index = item.element(hit.index);
        let (element, position) = match &item.geometry {
            Geometry::Points(cloud) => {
                let local = cloud.position(index)?;
                (Element::Point(index), place.transform_point3(local))
            }
            Geometry::Glyphs(glyphs) => {
                let local = glyphs.position(index)?;
                (Element::Glyph(index), place.transform_point3(local))
            }
            Geometry::Lines(lines) => {
                let polyline = lines.polyline_of(index)?;
                id = lines.id(polyline);
                (Element::Segment { index, polyline }, world)
            }
            Geometry::Mesh(_) | Geometry::Solid(_) => {
                let mesh = item.geometry.surface()?;
                id = mesh.group(index);
                normal = world_normal(mesh, index, item.eye_relative);
                match &layer.content {
                    Content::HeightGrid { grid, style } => {
                        let lift = DVec3::new(1., 1., style.exaggeration);
                        let flat = place.inverse().transform_point3(world) / lift;
                        let ([column, row], at) = grid.cell_at(flat)?;
                        let index = column + row * (grid.dims()[0] - 1);
                        let cell = Element::Cell { index, column, row };
                        (cell, place.transform_point3(at))
                    }
                    _ => (Element::Triangle(index), world),
                }
            }
            Geometry::Volume(volume) => voxel(volume, place, world)?,
        };
        Some(Pick {
            layer: layer.id,
            node: item.node,
            instance: item.instance,
            element,
            id,
            position,
            normal,
        })
    }
}

/// Triangle `index`'s unit normal in the world, from its item's placement.
fn world_normal(mesh: &Mesh, index: usize, place: DAffine3) -> Option<DVec3> {
    let local = mesh.face_normal(index)?.as_dvec3();
    let normal = place.matrix3.inverse().transpose() * local;
    (normal.length_squared() > 0.).then(|| normal.normalize())
}

impl Queries<'_> {
    /// The elements drawn inside `region` in the frame on screen, read
    /// back from the frame's ids over the region's bounds only.
    fn seen(&self, region: &Region) -> Option<SelectionSet> {
        let (shown, extent) = (self.shown?, self.extent?);
        let ratio = f64::from(extent.ratio());
        let outline = Outline::new(region.outline());
        let (low, high) = (outline.points.iter())
            .fold((DVec2::MAX, DVec2::MIN), |(l, h), p| (l.min(*p), h.max(*p)));
        let frame = DVec2::new(f64::from(extent.width), f64::from(extent.height));
        let from = (low * ratio).floor().max(DVec2::ZERO);
        let to = (high * ratio).ceil().min(frame);
        let size = (to - from).max(DVec2::ZERO);
        let (origin, size) = (
            [from.x as i32, from.y as i32],
            [size.x as i32, size.y as i32],
        );
        let ids = shown.picks.ids(origin, size)?;
        let mut found: HashMap<LayerId, Vec<usize>> = HashMap::new();
        for (cell, id) in ids.into_iter().enumerate() {
            let (column, row) = (cell as i32 % size[0], cell as i32 / size[0]);
            let pixel = DVec2::new(f64::from(origin[0] + column), f64::from(origin[1] + row));
            let Some(span) = span_of(&shown.list.spans, id).filter(|span| span.pickable) else {
                continue;
            };
            if !outline.holds((pixel + 0.5) / ratio) {
                continue;
            }
            let item = &shown.list.items[span.item];
            let slot = (id - span.base) as usize;
            let found = found.entry(item.id).or_default();
            match (
                shown.scene.layers().get(item.layer).map(|l| &l.content),
                item.cell(slot),
            ) {
                (Some(Content::HeightGrid { grid, .. }), Some((cell, level))) => {
                    found.extend(grid.cells(cell, level));
                }
                _ => found.push(item.element(slot)),
            }
        }
        let mut set = SelectionSet::new();
        for (layer, indices) in found {
            set.insert(layer, indices);
        }
        Some(set)
    }
}

impl ViewQueries<Space3d> for Queries<'_> {
    fn size(&self) -> DVec2 {
        self.extent
            .map_or(DVec2::ONE, |extent| extent.logical.as_dvec2())
    }
    fn point_at(&self, screen: DVec2) -> Option<DVec3> {
        self.hit(screen).map(|(.., world)| world)
    }
    fn bounds(&self) -> Option<[DVec3; 2]> {
        let bounds = self.scene.bounds();
        (!bounds.is_empty()).then_some([bounds.min, bounds.max])
    }
    fn selection_center(&self) -> Option<DVec3> {
        self.selection_center
    }
}

pub struct Viewport3d {
    scene: Arc<Scene>,
    camera: Camera,
    options: ViewportOptions,
    renderer: Arc<Mutex<Box<dyn Renderer>>>,
    /// Whether `renderer` is the default one, which follows
    /// `ViewportOptions::renderer`.
    auto_renderer: bool,
    focus: FocusHandle,
    extent: Option<Extent>,
    fit_pending: bool,
    background: Rgb,
    /// Bumped by every change a frame depends on.
    revision: u64,
    /// The revision of the latest frame started.
    requested: u64,
    job: Option<Pass>,
    refine: Option<Task<()>>,
    /// Height grids being prepared off the UI thread, by their key.
    preparing: Vec<usize>,
    shown: Option<Shown>,
    sequence: u64,
    /// Frames submitted whose pixels are not back yet.
    reading: usize,
    backend: Option<RenderBackend>,
    /// Replaced images whose textures the next paint releases.
    retired: Vec<Arc<RenderImage>>,
    spare: Option<Box<dyn Picks>>,
    planner: Planner,
    budget: Box<dyn BudgetPolicy>,
    pacer: Pacer,
    capabilities: Capabilities,
    /// Loaded nodes of streamed layers.
    nodes: SourceCache<NodeKey, Geometry>,
    /// The children of source nodes, once listed; `None` while listing.
    listed: HashMap<NodeKey, Option<Arc<[SourceNode]>>>,
    /// Counts scene replacements; every scene numbers its layers from one,
    /// so a listing started for an earlier scene must not land in this one.
    scene_generation: u64,
    transition: Option<Transition<Camera>>,
    inertia: Inertia,
    /// While gliding: when it last stepped and the action it continues.
    glide: Option<(f64, Action)>,
    quality: Quality,
    preset: InputPreset,
    router: InputRouter,
    classifier: Box<dyn DeviceClassifier>,
    controller: Box<dyn CameraController<Space3d>>,
    tools: ToolStack<Space3d>,
    tool_cx: ToolContext,
    started: Instant,
    clock: Clock,
    /// When the playing clock last moved on.
    played: Option<f64>,
    /// The clock revision last reported.
    time_seen: u64,
    hooks: Vec<Box<dyn FrameHook<Space3d>>>,
    /// The hooks asked for another frame, or one was added.
    hooks_more: bool,
    /// The clock revision streamed layers were last told.
    sources_seen: u64,
    /// The clock revision the hooks last ran at.
    hooks_seen: u64,
    /// Keys held for move commands, and the command each holds.
    held_moves: Vec<(String, &'static str)>,
    /// Whether Shift is down, which hurries held moves.
    shift: bool,
    snapping: Snapping<Space3d>,
    snap_on: bool,
    /// What the active tool draws.
    overlay: Overlay,
    measurements: Vec<Measurement>,
    selection: SelectionSet,
    /// Where the selection's middle is.
    selected_center: Option<DVec3>,
    caps: Caps,
    capping: Option<Task<()>>,
    /// The caps the latest frame drew, and the solids whose caps it lacked.
    drawn_caps: Arc<[Arc<Cap>]>,
    caps_pending: Vec<Arc<str>>,
    caps_failed: Vec<Arc<str>>,
    selecting: Option<Task<()>>,
    hover: Option<Pick>,
    /// Where the pointer is over the viewport, in logical pixels.
    pointer: Option<Vec2>,
    /// When the controller last moved on by itself, while it does.
    ticked: Option<f64>,
    /// An orbit drag is on, so the pivot is marked.
    orbiting: bool,
    pub(crate) cube: CubeState,
    /// Grid lines by step, kept so that their upload is reused.
    grid_lines: Vec<(u64, Arc<LineSet>)>,
}

impl EventEmitter<ViewportEvent> for Viewport3d {}

impl Focusable for Viewport3d {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Viewport3d {
    /// A viewport fitted to `scene` once it has a size, drawn on the GPU, or
    /// by the [`SoftwareRenderer`](crate::SoftwareRenderer) when there is no
    /// usable GPU; see [`Self::backend`].
    pub fn new(scene: Scene, cx: &mut Context<Self>) -> Self {
        Self {
            auto_renderer: true,
            ..Self::with_renderer(scene, Box::new(AutoRenderer::default()), cx)
        }
    }

    pub fn with_renderer(
        scene: Scene,
        renderer: Box<dyn Renderer>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            let shown = this.shown.take().map(|shown| shown.image);
            for image in this.retired.drain(..).chain(shown) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let preset = presets3d::cad();
        Self {
            scene: Arc::new(scene),
            camera: Camera::default(),
            options: ViewportOptions::default(),
            renderer: Arc::new(Mutex::new(renderer)),
            auto_renderer: false,
            focus: cx.focus_handle(),
            extent: None,
            fit_pending: true,
            background: rgb(palette().sunken),
            revision: 0,
            requested: 0,
            job: None,
            refine: None,
            preparing: Vec::new(),
            shown: None,
            sequence: 0,
            reading: 0,
            backend: None,
            retired: Vec::new(),
            spare: None,
            planner: Planner::default(),
            budget: Box::new(PacedBudget::default()),
            pacer: Pacer::default(),
            capabilities: Capabilities::default(),
            nodes: SourceCache::default(),
            listed: HashMap::new(),
            scene_generation: 0,
            transition: None,
            inertia: Inertia::default(),
            glide: None,
            quality: Quality::default(),
            controller: presets3d::controller(&preset),
            preset,
            router: InputRouter::new(),
            classifier: Box::new(DefaultClassifier),
            tools: ToolStack::new(Box::new(Navigate)),
            tool_cx: ToolContext::default(),
            started: Instant::now(),
            clock: Clock::default(),
            played: None,
            time_seen: 0,
            hooks: Vec::new(),
            hooks_more: false,
            hooks_seen: 0,
            sources_seen: 0,
            held_moves: Vec::new(),
            shift: false,
            snapping: Snapping {
                providers: vec![Box::new(ElementSnap::new())],
                resolver: Box::new(PrioritySnap),
                suspended: false,
            },
            snap_on: true,
            overlay: Overlay::default(),
            measurements: Vec::new(),
            selection: SelectionSet::new(),
            selected_center: None,
            caps: Caps::default(),
            capping: None,
            drawn_caps: Arc::new([]),
            caps_pending: Vec::new(),
            caps_failed: Vec::new(),
            selecting: None,
            hover: None,
            pointer: None,
            ticked: None,
            orbiting: false,
            cube: CubeState::default(),
            grid_lines: Vec::new(),
        }
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }
    pub fn set_scene(&mut self, scene: Scene, cx: &mut Context<Self>) {
        self.scene = Arc::new(scene);
        self.nodes.clear();
        self.listed.clear();
        self.scene_generation += 1;
        self.invalidate(cx);
    }
    /// Changes layers in place: visibility, styles, or the layers themselves.
    pub fn update_scene(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Scene)) {
        change(Arc::make_mut(&mut self.scene));
        self.invalidate(cx);
    }
    pub fn camera(&self) -> &Camera {
        &self.camera
    }
    pub fn set_camera(&mut self, camera: Camera, cx: &mut Context<Self>) {
        self.fit_pending = false;
        self.move_camera(cx, |current, _| *current = camera);
    }
    pub fn options(&self) -> &ViewportOptions {
        &self.options
    }
    pub fn update_options(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ViewportOptions),
    ) {
        let asked = self.options.renderer;
        change(&mut self.options);
        if self.auto_renderer && self.options.renderer != asked {
            let renderer = AutoRenderer::new(self.options.renderer);
            self.renderer = Arc::new(Mutex::new(Box::new(renderer)));
            self.spare = None;
        }
        self.extent = self
            .extent
            .and_then(|extent| Extent::new(extent.logical, extent.scale, self.options.max_pixels));
        self.invalidate(cx);
    }
    /// Centres the visible data and backs off until all of it is in view.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.run_command(actions::FIT, cx);
    }
    /// Turns to a standard view about the middle of the frame.
    pub fn look(&mut self, view: StandardView, cx: &mut Context<Self>) {
        use actions3d::*;
        let id = match view {
            StandardView::Top => VIEW_TOP,
            StandardView::Bottom => VIEW_BOTTOM,
            StandardView::Front => VIEW_FRONT,
            StandardView::Back => VIEW_BACK,
            StandardView::Left => VIEW_LEFT,
            StandardView::Right => VIEW_RIGHT,
            _ => VIEW_ISOMETRIC,
        };
        self.run_command(id, cx);
    }
    /// Switches projection, keeping the scale in the middle of the frame.
    pub fn set_projection(&mut self, projection: Projection, cx: &mut Context<Self>) {
        if self.camera.projection != projection {
            self.run_command(actions3d::PROJECTION, cx);
        }
    }
    /// Runs a view command, such as [`actions::FIT`] or one of
    /// [`actions3d`], about the middle of the frame; `false` when the view
    /// has no such command.
    pub fn run_command(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        if id == actions::CANCEL {
            self.prepare_tool_cx();
            if self.tools.cancel(&mut self.tool_cx) == CancelStep::Selection {
                self.set_selection(SelectionSet::new(), cx);
            }
            self.finish_tool_cx(cx);
            return true;
        }
        if id == actions::TOGGLE_SNAP {
            self.snap_on = !self.snap_on;
            cx.notify();
            return true;
        }
        if let Some(&(_, axis, back)) = MOVES.iter().find(|(m, ..)| *m == id) {
            if !self.controller.actions().contains(&actions::MOVE) {
                return false;
            }
            let mut action = self.held_move(axis, back, Phase::Update);
            action.amount = if back { -MOVE_STEP } else { MOVE_STEP };
            self.act(action, cx);
            return true;
        }
        if !self.controller.actions().contains(&id) {
            return false;
        }
        let size = self.size();
        self.navigate(&Action::new(id.to_owned(), Phase::Once, size / 2.), cx);
        true
    }
    pub fn preset(&self) -> &InputPreset {
        &self.preset
    }
    /// Replaces the bindings, the shortcuts and the controller, which is the
    /// one the preset names with its options; the camera stays where it is.
    pub fn set_preset(&mut self, preset: InputPreset) {
        self.controller = presets3d::controller(&preset);
        self.preset = preset;
    }
    /// Replaces the controller; the camera stays where it is.
    pub fn set_controller(&mut self, controller: Box<dyn CameraController<Space3d>>) {
        self.controller = controller;
        self.ticked = None;
    }
    /// Eases the camera to `camera` over `ms`, turning the shortest way;
    /// any input stops it where it is. Reduced motion jumps.
    pub fn fly_to(&mut self, camera: Camera, ms: f64, cx: &mut Context<Self>) {
        self.fit_pending = false;
        if ms > 0. && !graphite_ui::motion::reduced(cx) {
            let now = self.now();
            let easing = easing::ease_in_out_cubic;
            self.transition = Some(Transition::new(self.camera, camera, now, ms, easing));
            cx.notify();
        } else {
            self.transition = None;
            self.move_camera(cx, |current, _| *current = camera);
        }
    }
    /// Flies to look at the middle of the frame from `direction`, with +Z
    /// up and north at the top when looking straight down or up.
    pub fn look_from(&mut self, direction: DVec3, cx: &mut Context<Self>) {
        let Some(direction) = direction.try_normalize() else {
            return;
        };
        let size = self.size();
        let queries = self.queries();
        let target = queries.point_at(size / 2.).unwrap_or_else(|| {
            let depth = queries
                .bounds()
                .map(|[low, high]| self.camera.depth((low + high) / 2.))
                .filter(|depth| *depth > 0.)
                .unwrap_or(10.);
            self.camera.unproject(size / 2., depth, size)
        });
        let heading = if direction.truncate().length() < 1e-9 {
            StandardView::Top.angles().0
        } else {
            direction.y.atan2(direction.x)
        };
        let mut next = self.camera;
        next.set_axes(turntable(heading, direction.z.asin()));
        next.eye = target - next.forward() * self.camera.depth(target).abs();
        self.fly_to(next, self.preset.nav.transition_ms, cx);
    }
    /// Runs an action as if a binding had produced it: through the
    /// controller, or as `ViewportEvent::Action` when it has none such.
    pub fn perform(&mut self, action: Action, cx: &mut Context<Self>) {
        self.transition = None;
        self.act(action, cx);
    }
    /// Feeds a six-axis motion device or its buttons, such as a 3D mouse,
    /// through the bindings; see `presets3d::motion`.
    pub fn motion(&mut self, input: MotionInput, cx: &mut Context<Self>) {
        let position = self.size() / 2.;
        let modifiers = Default::default();
        let input = match input {
            MotionInput::Axes(axes) => ViewInput::Motion { axes, modifiers },
            MotionInput::Button { index, pressed } => {
                let button = graphite_ui_view::Button::Device(index);
                match pressed {
                    true => ViewInput::Down {
                        button,
                        position,
                        modifiers,
                        clicks: 1,
                    },
                    false => ViewInput::Up {
                        button,
                        position,
                        modifiers,
                    },
                }
            }
        };
        self.handle(input, cx);
    }
    /// The view as a bookmark: camera, clock time, sections and hidden layers.
    pub fn bookmark(&self, name: impl Into<String>) -> Bookmark {
        Bookmark {
            time: Some(self.clock.time()),
            sections: self.scene.sections().to_vec(),
            hidden: self
                .scene
                .layers()
                .iter()
                .filter(|layer| !layer.visible)
                .map(|layer| layer.id)
                .collect(),
            ..Bookmark::new(name, self.camera)
        }
    }
    /// Shows a bookmark's layers and sections, sets its time and flies to
    /// its camera.
    pub fn apply_bookmark(&mut self, bookmark: &Bookmark, cx: &mut Context<Self>) {
        if let Some(time) = bookmark.time {
            self.set_time(time, cx);
        }
        self.update_scene(cx, |scene| {
            scene.set_sections(bookmark.sections.clone());
            for layer in scene.layers_mut() {
                layer.visible = !bookmark.hidden.contains(&layer.id);
            }
        });
        self.fly_to(bookmark.camera, self.preset.nav.transition_ms, cx);
    }
    pub fn set_classifier(&mut self, classifier: Box<dyn DeviceClassifier>) {
        self.classifier = classifier;
    }
    /// The playback time frame hooks animate by.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }
    pub fn set_time(&mut self, time: f64, cx: &mut Context<Self>) {
        self.change_clock(cx, |clock| clock.seek(time));
    }
    pub fn play(&mut self, cx: &mut Context<Self>) {
        self.change_clock(cx, Clock::play);
    }
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        self.change_clock(cx, Clock::pause);
    }
    pub fn set_rate(&mut self, rate: f64, cx: &mut Context<Self>) {
        self.change_clock(cx, |clock| clock.set_rate(rate));
    }
    /// Adds a hook that runs before frames with the clock and may change the
    /// scene and camera through its [`ToolContext`]; frames go on while any
    /// hook asks for them or the clock plays.
    pub fn add_hook(&mut self, hook: Box<dyn FrameHook<Space3d>>, cx: &mut Context<Self>) {
        self.hooks.push(hook);
        self.hooks_more = true;
        cx.notify();
    }
    pub fn clear_hooks(&mut self) {
        self.hooks.clear();
    }
    /// The snap providers, resolver and suspend switch, to add to or replace.
    pub fn snapping_mut(&mut self) -> &mut Snapping<Space3d> {
        &mut self.snapping
    }
    /// Whether tools snap; `view.toggle_snap` switches it.
    pub fn snaps(&self) -> bool {
        self.snap_on
    }
    /// The best snap within a few pixels of `at`, relative to the
    /// viewport's top left, among `kinds` (all when empty), computed from
    /// the scene's geometry.
    pub fn snap_at(&mut self, at: Point<Pixels>, kinds: &[SnapKind]) -> Option<Snap<DVec3>> {
        let at = DVec2::new(f32::from(at.x).into(), f32::from(at.y).into());
        self.snap_near(at, kinds)
    }
    /// Measurements the application keeps, drawn with their readouts.
    pub fn set_measurements(&mut self, measurements: Vec<Measurement>, cx: &mut Context<Self>) {
        self.measurements = measurements;
        self.invalidate(cx);
    }
    pub fn measurements(&self) -> &[Measurement] {
        &self.measurements
    }
    pub fn selection(&self) -> &SelectionSet {
        &self.selection
    }
    /// Replaces the selection, which renderers tint in the accent colour.
    pub fn set_selection(&mut self, selection: SelectionSet, cx: &mut Context<Self>) {
        if selection == self.selection {
            return;
        }
        self.selected_center = selection.center(&self.scene);
        self.selection = selection.clone();
        cx.emit(ViewportEvent::SelectionChanged(selection));
        self.invalidate(cx);
    }
    /// Selects what `region` holds, off the UI thread, combined with the
    /// selection by `op`; a directional `containment` follows the preset's.
    pub fn select_region(
        &mut self,
        region: Region,
        containment: Containment,
        op: SelectOp,
        cx: &mut Context<Self>,
    ) {
        let (scene, camera, size) = (self.scene.clone(), self.camera, self.size());
        let containment = match containment {
            Containment::Directional => self.preset.containment,
            other => other,
        };
        let seen = (self.options.occlusion == Occlusion::VisibleOnly)
            .then(|| self.queries().seen(&region))
            .flatten();
        let granularity = self.options.granularity;
        let job = cx.background_executor().spawn(async move {
            let hits = select_region(&scene, &camera, size, &region, containment);
            let hits = match seen {
                Some(seen) => hits.intersect(&seen),
                None => hits,
            };
            hits.widen(&scene, granularity)
        });
        self.selecting = Some(cx.spawn(async move |this, cx| {
            let hits = job.await;
            this.update(cx, |this, cx| {
                let mut next = this.selection.clone();
                next.apply(op, &hits);
                this.set_selection(next, cx);
            })
            .ok();
        }));
    }
    /// Replaces the planner, which sets what is drawn at each distance and
    /// what each element costs.
    pub fn set_planner(&mut self, planner: Planner, cx: &mut Context<Self>) {
        self.planner = planner;
        self.invalidate(cx);
    }
    /// Replaces how much a frame may draw, upload and load: by default what
    /// the frame budget affords while moving, and everything at rest.
    pub fn set_budget(&mut self, budget: Box<dyn BudgetPolicy>, cx: &mut Context<Self>) {
        self.budget = budget;
        self.invalidate(cx);
    }
    /// How many bytes of streamed nodes stay loaded, how many load at once
    /// and how failed loads retry.
    pub fn node_limits(&self) -> &CachePolicy {
        self.nodes.policy()
    }
    pub fn set_node_limits(&mut self, limits: CachePolicy, cx: &mut Context<Self>) {
        self.nodes.set_policy(limits);
        self.invalidate(cx);
    }
    /// An image of the view drawn in full, at any size: the frame alone, or
    /// with the legend, scale bar and view cube drawn in. Elements
    /// laid over the viewport by the application are not included.
    pub fn snapshot(
        &self,
        options: &SnapshotOptions,
        content: SnapshotContent,
        cx: &App,
    ) -> Job<Snapshot> {
        let logical = self
            .extent
            .map_or(Vec2::new(800., 600.), |extent| extent.logical);
        let (width, height) = options
            .size
            .unwrap_or((logical.x.round() as u32, logical.y.round() as u32));
        let scale = options.scale.max(0.01) as f32;
        let device = |length: u32| ((length as f32 * scale).round() as u32).max(1);
        let (frame_width, frame_height) = (device(width), device(height));
        let view = PlanView::new(self.camera, frame_width, frame_height, scale);
        let mut scene = (*self.scene).clone();
        scene.set_selection(self.selection.clone());
        let (caps, missing) = self.caps.lookup(&self.wanted_caps());
        let built: Vec<Cap> = missing.into_iter().map(Cap::build).collect();
        let fresh = built.iter().flat_map(|cap| cap.layers.iter().cloned());
        let older = caps.iter().filter(|cap| {
            !built
                .iter()
                .any(|b| b.source.layer == cap.source.layer && b.source.index == cap.source.index)
        });
        for layer in older.flat_map(|cap| cap.layers.clone()).chain(fresh) {
            scene.push(layer);
        }
        if let Some(grid) = self.options.grid {
            let size = DVec2::new(f64::from(width), f64::from(height));
            let ink = rgb(palette().border_strong);
            for layer in grid.layers(&self.camera, size, ink, self.background, grid::level) {
                scene.push(layer);
            }
        }
        let budgets = self
            .budget
            .budgets(&self.pacer, PlanMode::Rested, f64::INFINITY);
        let list = self.planner.plan(
            &scene,
            view,
            &budgets,
            &self.capabilities,
            PlanMode::Rested,
            &Tree::new(&self.nodes, &self.listed),
        );
        let area = options
            .region
            .map_or([0, 0, frame_width, frame_height], |region| {
                let [left, top, right, bottom] = [
                    region[0],
                    region[1],
                    region[0] + region[2],
                    region[1] + region[3],
                ]
                .map(|edge| (edge * f64::from(scale)).round().max(0.) as u32);
                let (right, bottom) = (right.min(frame_width), bottom.min(frame_height));
                let (left, top) = (
                    left.min(right.saturating_sub(1)),
                    top.min(bottom.saturating_sub(1)),
                );
                [left, top, (right - left).max(1), (bottom - top).max(1)]
            });
        let mut left_out = Vec::new();
        let overlays = (content == SnapshotContent::Composited).then(|| {
            self.overlays(
                options,
                f64::from(logical.y) / f64::from(height),
                &mut left_out,
            )
        });
        let settings = RenderSettings {
            transparent: options.transparent,
            ..self.options.settings(self.background)
        };
        let renderer = self.renderer.clone();
        Job::spawn(cx.background_executor(), move |_| {
            let cancel = Cancel::default();
            let (mut image, quality, backend) =
                snapshot::render(&renderer, Arc::new(list), settings, area, &cancel)?;
            if let Some(overlays) = overlays {
                snapshot::composite(&mut image, &overlays, scale);
            }
            Some(Snapshot {
                image,
                backend,
                quality,
                left_out,
            })
        })
    }
    /// What a composited snapshot draws, for a frame `taller` times the
    /// view's height in logical pixels.
    fn overlays(
        &self,
        options: &SnapshotOptions,
        taller: f64,
        left_out: &mut Vec<String>,
    ) -> Overlays {
        let shown = [
            ("legend", self.options.legend),
            ("scale_bar", self.options.scale_bar),
            ("gizmo", self.options.gizmo),
            ("stats", self.options.stats),
            ("zoom_control", self.options.zoom_control),
        ];
        let wanted = |id: &str| match &options.overlays {
            Some(ids) => ids.iter().any(|wanted| wanted == id),
            None => shown.iter().any(|(name, on)| *name == id && *on),
        };
        left_out.extend(
            ["stats", "zoom_control"]
                .into_iter()
                .filter(|id| wanted(id))
                .map(str::to_owned),
        );
        let bar = ScaleBar::new(self.units_per_pixel().map(|units| units * taller))
            .unit(self.options.unit);
        let p = palette();
        let note = self.focus_note();
        let scale_bar = bar.reading().filter(|_| wanted("scale_bar"));
        Overlays {
            legend: self.scene.legend().filter(|_| wanted("legend")),
            scale_bar: scale_bar.map(|(pixels, label)| match &note {
                Some(note) => (pixels, format!("{label} {note}")),
                None => (pixels, label.to_string()),
            }),
            cube: wanted("gizmo").then(|| snapshot::CubeOverlay {
                camera: self.camera,
                labels: self.cube_labels().map(|label| label.to_string()),
                edge: rgb(p.border_strong),
            }),
            ink: rgb(p.text),
            card: rgb(p.surface),
        }
    }
    /// The tools that see input before the bindings, and what they act on.
    pub fn tools_mut(&mut self) -> (&mut ToolStack<Space3d>, &mut ToolContext) {
        (&mut self.tools, &mut self.tool_cx)
    }
    /// What draws the frames, once the first has been submitted.
    pub fn backend(&self) -> Option<&RenderBackend> {
        self.backend.as_ref()
    }
    /// The statistics of the frame on screen.
    pub fn stats(&self) -> Option<FrameStats> {
        self.shown.as_ref().map(|shown| shown.stats)
    }
    /// What the frame on screen left out or drew with less fidelity.
    pub fn quality(&self) -> &Quality {
        &self.quality
    }
    /// Where `world` is drawn, relative to the viewport's top left corner, or
    /// `None` when it is out of view. It follows the frame on screen, so an
    /// element placed there stays on its point while the camera moves.
    pub fn screen_position(&self, world: DVec3) -> Option<Point<Pixels>> {
        let size = self.extent?.logical.as_dvec2();
        let camera = self
            .shown
            .as_ref()
            .map_or(self.camera, |shown| shown.camera());
        let at = camera.project(world, size)?.truncate();
        (at.cmpge(DVec2::ZERO).all() && at.cmple(size).all())
            .then(|| point(px(at.x as f32), px(at.y as f32)))
    }
    /// The element drawn at a position relative to the viewport's top left.
    pub fn pick_at(&self, position: Point<Pixels>) -> Option<Pick> {
        let at = DVec2::new(f32::from(position.x).into(), f32::from(position.y).into());
        self.queries().pick(at)
    }

    fn queries(&self) -> Queries<'_> {
        Queries {
            shown: self.shown.as_ref(),
            extent: self.extent,
            scene: &self.scene,
            selection_center: self.selected_center,
            caps: &self.drawn_caps,
        }
    }

    /// The labels of the view cube's faces.
    fn cube_labels(&self) -> [SharedString; 6] {
        let labels = self.options.axis_labels;
        labels.map_or_else(cube_labels, |l| l.map(SharedString::from))
    }

    /// The point the scale bar measures at: what is drawn in the middle of
    /// the frame, else the pivot if in view, else the middle of the scene.
    fn focus(&self) -> Option<DVec3> {
        let size = self.size();
        let queries = self.queries();
        let in_view = |p: &DVec3| {
            self.camera.project(*p, size).is_some_and(|p| {
                let p = p.truncate();
                p.cmpge(DVec2::ZERO).all() && p.cmple(size).all()
            })
        };
        queries
            .point_at(size / 2.)
            .or_else(|| self.controller.pivot().filter(in_view))
            .or_else(|| queries.bounds().map(|[low, high]| (low + high) / 2.))
    }

    /// What the scale bar adds in perspective, where its length holds only
    /// at one depth.
    fn focus_note(&self) -> Option<SharedString> {
        (self.camera.projection == Projection::Perspective).then(|| Text::Viewport3dAtFocus.get())
    }

    /// The move action of a held key or one step.
    fn held_move(&self, axis: usize, back: bool, phase: Phase) -> Action {
        Action::new(actions::MOVE, phase, self.size() / 2.)
            .modifiers(Modifiers {
                shift: self.shift,
                ..Modifiers::NONE
            })
            .params(ActionParams::default().axis(Some(axis)).invert(back))
    }

    /// Starts or ends a move command held on `key`; `false` when `id` is
    /// not a move the controller takes.
    fn hold(&mut self, key: &str, id: &str, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(&(id, axis, back)) = MOVES.iter().find(|(m, ..)| *m == id) else {
            return false;
        };
        if !self.controller.actions().contains(&actions::MOVE) {
            return false;
        }
        let held = self.held_moves.iter().position(|(k, _)| k == key);
        match (down, held) {
            (true, None) => {
                self.held_moves.push((key.to_owned(), id));
                self.transition = None;
                self.act(self.held_move(axis, back, Phase::Begin), cx);
            }
            (false, Some(at)) => {
                self.held_moves.remove(at);
                self.act(self.held_move(axis, back, Phase::End), cx);
            }
            _ => {}
        }
        true
    }

    /// Tells held moves when Shift goes down or up.
    fn set_shift(&mut self, shift: bool, cx: &mut Context<Self>) {
        if shift == self.shift {
            return;
        }
        self.shift = shift;
        let first = self.held_moves.first().map(|(_, id)| *id);
        if let Some(&(_, axis, back)) = first.and_then(|id| MOVES.iter().find(|(m, ..)| *m == id)) {
            self.act(self.held_move(axis, back, Phase::Update), cx);
        }
    }

    /// Ends every held move, as when the view loses the keyboard.
    fn release_moves(&mut self, cx: &mut Context<Self>) {
        let held: Vec<_> = self.held_moves.clone();
        for (key, id) in held {
            self.hold(&key, id, false, cx);
        }
    }

    fn change_clock(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Clock)) {
        change(&mut self.clock);
        if self.tell_sources() {
            self.invalidate(cx);
        }
        self.report_time(cx);
        cx.notify();
    }

    fn report_time(&mut self, cx: &mut Context<Self>) {
        if self.clock.revision() != self.time_seen {
            self.time_seen = self.clock.revision();
            cx.emit(ViewportEvent::TimeChanged(self.clock.time()));
        }
    }

    /// Fills the context tools and hooks see.
    fn prepare_tool_cx(&mut self) {
        let size = self.size();
        let cx = &mut self.tool_cx;
        cx.camera = self.camera;
        cx.size = size;
        cx.hover = self.hover;
        cx.pointer = self.pointer.map(Vec2::as_dvec2);
        cx.scene = self.scene.clone();
        cx.unit = self.options.unit;
        cx.caps = self.drawn_caps.clone();
    }

    /// Takes back what a tool or hook changed: scene, camera, overlay,
    /// events and region requests.
    fn finish_tool_cx(&mut self, cx: &mut Context<Self>) {
        let scene = std::mem::take(&mut self.tool_cx.scene);
        if !Arc::ptr_eq(&scene, &self.scene) {
            self.scene = scene;
            self.invalidate(cx);
        }
        let camera = self.tool_cx.camera;
        if camera != self.camera {
            self.transition = None;
            self.move_camera(cx, |current, _| *current = camera);
        }
        if let Some(overlay) = self.tool_cx.take_overlay() {
            self.overlay = overlay;
            self.invalidate(cx);
        }
        for event in std::mem::take(&mut self.tool_cx.events) {
            cx.emit(event);
        }
        if let Some(request) = self.tool_cx.take_region() {
            self.select_region(request.region, request.containment, request.op, cx);
        }
    }

    /// Tells streamed layers the clock's time once per change, and forgets
    /// the nodes they say changed, so only those load again; `true` when
    /// any did.
    fn tell_sources(&mut self) -> bool {
        if self.clock.revision() == self.sources_seen {
            return false;
        }
        let mut changed = false;
        self.sources_seen = self.clock.revision();
        let time = self.clock.time();
        for layer in self.scene.layers() {
            let Content::Source { source, .. } = &layer.content else {
                continue;
            };
            for node in source.set_time(time) {
                let key = NodeKey {
                    layer: layer.id,
                    node,
                };
                self.nodes.invalidate(&key);
                self.listed.remove(&key);
                changed = true;
            }
        }
        changed
    }
    /// Fits the view to the element a streamed layer's caller id names,
    /// once its source has located it, loaded or not.
    pub fn fit_located(&mut self, layer: LayerId, id: u64, cx: &mut Context<Self>) {
        let Some(found) = self.scene.get(layer) else {
            return;
        };
        let Content::Source { source, .. } = &found.content else {
            return;
        };
        let place = found.transform;
        let job = source.locate(id, cx.background_executor());
        cx.spawn(async move |this, cx| {
            let Some(bounds) = job.await.flatten().filter(|b| !b.is_empty()) else {
                return;
            };
            this.update(cx, |this, cx| {
                let world = bounds.transformed(place);
                let mut next = this.camera;
                next.fit(world.center(), world.radius(), this.size());
                this.fly_to(next, this.preset.nav.transition_ms, cx);
            })
            .ok();
        })
        .detach();
    }
    /// Runs the frame hooks when the clock moved or one asked; `true` when
    /// any wants another frame.
    fn run_frame_hooks(&mut self, cx: &mut Context<Self>) -> bool {
        let due = self.hooks_more || self.clock.revision() != self.hooks_seen;
        if self.hooks.is_empty() || !due {
            return false;
        }
        self.hooks_seen = self.clock.revision();
        self.prepare_tool_cx();
        self.hooks_more = run_hooks(&mut self.hooks, &self.clock, &mut self.tool_cx);
        self.finish_tool_cx(cx);
        self.hooks_more
    }

    fn snap_near(&mut self, at: DVec2, kinds: &[SnapKind]) -> Option<Snap<DVec3>> {
        let size = self.size();
        let (hover, world) = {
            let queries = self.queries();
            (queries.pick(at), queries.point_at(at)?)
        };
        self.prepare_tool_cx();
        (self.tool_cx.hover, self.tool_cx.pointer) = (hover, Some(at));
        self.snapping.prepare(&self.tool_cx);
        self.tool_cx.scene = Arc::default();
        let depth = self.camera.depth(world);
        let query = SnapQuery {
            points: vec![world],
            radius: SNAP_RADIUS,
            units_per_pixel: self.camera.pixels_per_unit(depth, size).recip(),
            kinds: kinds.to_vec(),
        };
        self.snapping.snap(&query).used.into_iter().flatten().next()
    }

    fn size(&self) -> DVec2 {
        self.extent
            .map_or(DVec2::ONE, |extent| extent.logical.as_dvec2())
    }

    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Runs `action` through the controller; a view command eases to its
    /// view unless motion is reduced, and the next one starts from there.
    fn navigate(&mut self, action: &Action, cx: &mut Context<Self>) {
        let queries = Queries {
            shown: self.shown.as_ref(),
            extent: self.extent,
            scene: &self.scene,
            selection_center: self.selected_center,
            caps: &self.drawn_caps,
        };
        let from = self
            .transition
            .as_ref()
            .map_or(self.camera, |transition| *transition.target());
        let Some(next) = self.controller.navigate(&from, action, &queries) else {
            return;
        };
        let eased = action.phase == Phase::Once && EASED.contains(&&*action.id);
        let ms = if eased {
            self.preset.nav.transition_ms
        } else {
            0.
        };
        self.fly_to(next, ms, cx);
    }

    /// Steps a transition or glide to `now`; `true` while one goes on.
    fn animate(&mut self, now: f64, reduced: bool, cx: &mut Context<Self>) -> bool {
        let mut more = false;
        if let Some(transition) = &self.transition {
            let done = reduced || transition.done(now);
            let next = if reduced {
                *transition.target()
            } else {
                transition.sample(now)
            };
            if done {
                self.transition = None;
            }
            more |= !done;
            self.move_camera(cx, |camera, _| *camera = next);
        }
        if let Some((last, mut action)) = self.glide.take() {
            match self.inertia.step(now - last, &self.preset.nav) {
                Some(delta) if !reduced => {
                    action.delta = delta;
                    action.position += delta;
                    self.navigate(&action, cx);
                    self.glide = Some((now, action));
                    more = true;
                }
                _ => self.inertia.stop(),
            }
        }
        let queries = Queries {
            shown: self.shown.as_ref(),
            extent: self.extent,
            scene: &self.scene,
            selection_center: self.selected_center,
            caps: &self.drawn_caps,
        };
        let dt = now - self.ticked.unwrap_or(now);
        match self.controller.tick(&self.camera, dt, &queries) {
            Some(next) => {
                self.ticked = Some(now);
                self.fit_pending = false;
                self.move_camera(cx, |camera, _| *camera = next);
                more = true;
            }
            None => self.ticked = None,
        }
        if self.clock.is_playing() && !reduced {
            let dt = now - self.played.unwrap_or(now);
            self.played = Some(now);
            self.clock.advance(dt);
            if self.tell_sources() {
                self.invalidate(cx);
            }
            self.report_time(cx);
            more = true;
        } else {
            self.played = None;
        }
        more | self.run_frame_hooks(cx)
    }

    /// The scene a frame draws: the application's, with the grid, the
    /// selection, measurements and the active tool's layers on top.
    fn drawn_scene(&mut self, camera: &Camera, size: DVec2) -> Arc<Scene> {
        let unit = self.options.unit;
        let extra: Vec<Layer> = (self.drawn_caps.iter())
            .flat_map(|cap| cap.layers.iter().cloned())
            .chain((self.measurements.iter()).flat_map(|m| m.overlay(DVec3::Z, unit).layers))
            .chain(self.overlay.layers.iter().cloned())
            .collect();
        let Some(grid) = self.options.grid else {
            if extra.is_empty() && self.selection.is_empty() {
                return self.scene.clone();
            }
            let mut scene = (*self.scene).clone();
            scene.set_selection(self.selection.clone());
            for layer in extra {
                scene.push(layer);
            }
            return Arc::new(scene);
        };
        let cache = &mut self.grid_lines;
        let lines = |step: f64| {
            let key = step.to_bits();
            if let Some((_, lines)) = cache.iter().find(|(k, _)| *k == key) {
                return lines.clone();
            }
            let lines = grid::level(step);
            cache.insert(0, (key, lines.clone()));
            cache.truncate(4);
            lines
        };
        let ink = rgb(palette().border_strong);
        let layers = grid.layers(camera, size, ink, self.background, lines);
        let mut scene = (*self.scene).clone();
        scene.set_selection(self.selection.clone());
        for layer in layers.into_iter().chain(extra) {
            scene.push(layer);
        }
        Arc::new(scene)
    }

    /// The solids a source layer drew in the last frame, to slice its caps
    /// from until its exact loops arrive.
    fn loaded_solids(&self, layer: LayerId) -> Vec<Arc<Mesh>> {
        let mut out: Vec<Arc<Mesh>> = Vec::new();
        let items = self.shown.iter().flat_map(|shown| shown.list.items.iter());
        for item in items.filter(|item| item.id == layer) {
            let Some(node) = item.node else { continue };
            if let Some(Geometry::Solid(solid)) = self.nodes.get(&NodeKey { layer, node })
                && !out.iter().any(|m| Arc::ptr_eq(m, solid.mesh()))
            {
                out.push(solid.mesh().clone());
            }
        }
        out
    }

    fn wanted_caps(&self) -> Vec<solid::CapSource> {
        solid::wanted(&self.scene, &|layer| self.loaded_solids(layer))
    }

    /// Picks the caps the scene's sections cut in its solids from those
    /// built, and builds the rest off the UI thread; meanwhile an older cap
    /// of the same solid and section stands in, and the solid is reported
    /// pending. A source's loaded solids are sliced first, and its exact
    /// loops replace that cap when they arrive.
    fn refresh_caps(&mut self, cx: &mut Context<Self>) {
        let wanted = self.wanted_caps();
        let (drawn, missing) = self.caps.lookup(&wanted);
        self.caps_failed = (drawn.iter())
            .filter(|cap| cap.failed)
            .map(|cap| cap.source.name.clone())
            .collect();
        self.drawn_caps = drawn.into();
        self.caps_pending = missing.iter().map(|m| m.name.clone()).collect();
        if missing.is_empty() || self.capping.is_some() {
            return;
        }
        let executor = cx.background_executor().clone();
        // A source sections each cut face in its own coordinates.
        let asked: Vec<_> = (missing.iter())
            .filter_map(|cap| {
                let CapFrom::Source { source, .. } = &cap.from else {
                    return None;
                };
                let jobs: Vec<_> = (cap.section.cap_planes().into_iter())
                    .filter_map(|plane| {
                        let local = solid::local_plane(plane, cap.place);
                        Some((local, source.section(local, &executor)?))
                    })
                    .collect();
                (!jobs.is_empty()).then(|| (cap.clone(), jobs))
            })
            .collect();
        let job =
            executor.spawn(async move { missing.into_iter().map(Cap::build).collect::<Vec<_>>() });
        self.capping = Some(cx.spawn(async move |this, cx| {
            let sliced = job.await;
            this.update(cx, |this, cx| {
                this.caps.store(sliced, &this.wanted_caps());
                this.invalidate(cx);
            })
            .ok();
            let mut built = Vec::new();
            for (source, jobs) in asked {
                let (mut loops, mut failed) = (Vec::new(), false);
                for (plane, job) in jobs {
                    match job.await {
                        Some(rings) => loops.push(Loops::exact(rings, plane)),
                        None => failed = true,
                    }
                }
                let cap = if failed {
                    Cap {
                        failed,
                        ..Cap::build(source)
                    }
                } else {
                    Cap {
                        exact: true,
                        ..Cap::assemble(source, loops)
                    }
                };
                built.push(cap);
            }
            this.update(cx, |this, cx| {
                if !built.is_empty() {
                    this.caps.store(built, &this.wanted_caps());
                }
                this.capping = None;
                this.invalidate(cx);
            })
            .ok();
        }));
    }

    /// The frame's logical size.
    pub(crate) fn frame_size(&self) -> DVec2 {
        self.size()
    }

    fn move_camera(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Camera, DVec2)) {
        let before = self.camera;
        let size = self.size();
        change(&mut self.camera, size);
        if self.camera != before {
            cx.emit(ViewportEvent::CameraChanged(self.camera));
            self.invalidate(cx);
            self.view_changed();
        }
    }

    /// Lets tools redraw overlays sized on screen; the caller invalidates.
    fn view_changed(&mut self) {
        self.prepare_tool_cx();
        self.tools.view_changed(&mut self.tool_cx);
        self.tool_cx.scene = Arc::default();
        if let Some(overlay) = self.tool_cx.take_overlay() {
            self.overlay = overlay;
        }
    }

    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        self.refine = None;
        match &self.job {
            // An interactive frame is left to finish, so that a moving view
            // keeps showing frames; a refinement is abandoned.
            Some(job) if job.full => job.cancel.cancel(),
            Some(_) => {}
            None => self.resume(cx),
        }
        cx.notify();
    }

    /// Starts a frame for the latest revision once the renderer is free and
    /// fewer than [`IN_FLIGHT`] frames are on their way back.
    fn resume(&mut self, cx: &mut Context<Self>) {
        if self.job.is_none() && self.reading < IN_FLIGHT && self.revision != self.requested {
            self.start(false, cx);
        }
    }

    fn resize(&mut self, logical: Vec2, scale: f32, cx: &mut Context<Self>) {
        let extent = Extent::new(logical, scale, self.options.max_pixels);
        if extent == self.extent {
            return;
        }
        self.extent = extent;
        if std::mem::take(&mut self.fit_pending) {
            let bounds = self.scene.bounds();
            if !bounds.is_empty() {
                self.camera
                    .fit(bounds.center(), bounds.radius(), logical.as_dvec2());
                cx.emit(ViewportEvent::CameraChanged(self.camera));
            }
        }
        self.invalidate(cx);
        self.view_changed();
    }

    /// Prepares the scene's height grids off the UI thread, each once, and
    /// draws again when one is ready; until then they draw coarse.
    fn prepare_grids(&mut self, cx: &mut Context<Self>) {
        for layer in self.scene.layers() {
            let Content::HeightGrid { grid, .. } = &layer.content else {
                continue;
            };
            let key = grid.key();
            if grid.is_prepared() || self.preparing.contains(&key) {
                continue;
            }
            self.preparing.push(key);
            let grid = grid.clone();
            let job = cx
                .background_executor()
                .spawn(async move { grid.prepare() });
            cx.spawn(async move |this, cx| {
                job.await;
                this.update(cx, |this, cx| {
                    this.preparing.retain(|held| *held != key);
                    this.invalidate(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    fn start(&mut self, full: bool, cx: &mut Context<Self>) {
        let Some(extent) = self.extent else {
            return;
        };
        let mode = if full {
            PlanMode::Rested
        } else {
            PlanMode::Interactive
        };
        let target_ms = f64::from(self.options.frame_budget_ms);
        let budgets = self.budget.budgets(&self.pacer, mode, target_ms);
        let view = PlanView::new(self.camera, extent.width, extent.height, extent.ratio());
        self.refresh_caps(cx);
        self.prepare_grids(cx);
        let scene = self.drawn_scene(&self.camera.clone(), extent.logical.as_dvec2());
        let planning = Instant::now();
        let mut list = self.planner.plan(
            &scene,
            view,
            &budgets,
            &self.capabilities,
            mode,
            &Tree::new(&self.nodes, &self.listed),
        );
        list.stats.plan_ms = elapsed_ms(planning);
        for name in &self.caps_pending {
            list.quality.push(
                name.to_string(),
                Degraded::Pending,
                Cause::Other("caps".into()),
            );
        }
        // A source that could not section keeps the cap sliced from its
        // triangles.
        for name in &self.caps_failed {
            list.quality
                .push(name.to_string(), Degraded::Reduced, Cause::Source);
        }
        self.load(&list.wanted, cx);
        self.list(&list.listing, cx);
        let settings = RenderSettings {
            upload_bytes: budgets.upload_bytes,
            memory_bytes: self.options.gpu_memory_bytes,
            ..self.options.settings(self.background)
        };
        let request = RenderRequest {
            pointer: self.pointer.map(|at| at * extent.ratio()),
            ..RenderRequest::new(Arc::new(list), settings)
        };
        let planned = Planned {
            request: request.clone(),
            scene,
            mode,
        };
        let (cancel, revision) = (Cancel::default(), self.revision);
        self.requested = revision;
        self.sequence += 1;
        let sequence = self.sequence;
        let submit = cx.background_spawn({
            let (renderer, cancel, spare, request) = (
                self.renderer.clone(),
                cancel.clone(),
                self.spare.take(),
                request.clone(),
            );
            async move {
                let mut renderer = renderer.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(spare) = spare {
                    renderer.recycle(spare);
                }
                let pending = renderer.submit(&request, &cancel);
                (pending, renderer.backend(), renderer.capabilities())
            }
        });
        // Detached: a superseded frame is stopped by its `Cancel`, and one
        // that outlives the viewport finds no entity to update.
        cx.spawn(async move |this, cx| {
            let (pending, backend, capabilities) = submit.await;
            let submitted = pending.is_some();
            this.update(cx, |this, cx| {
                this.capabilities = capabilities;
                this.submitted(backend, submitted, cx)
            })
            .ok();
            let Some(pending) = pending else {
                return;
            };
            let frame = cx
                .background_executor()
                .spawn(async move { pending.wait() })
                .await;
            this.update(cx, |this, cx| {
                this.finished(frame, planned, revision, sequence, cx)
            })
            .ok();
        })
        .detach();
        self.job = Some(Pass { cancel, full });
    }

    /// Lists the children of the nodes the latest plan would descend into;
    /// each list that lands redraws.
    fn list(&mut self, keys: &[NodeKey], cx: &mut Context<Self>) {
        for key in keys {
            if self.listed.contains_key(key) {
                continue;
            }
            let layer = self.scene.layers().iter().find(|l| l.id == key.layer);
            let Some(Content::Source { source, .. }) = layer.map(|layer| &layer.content) else {
                continue;
            };
            self.listed.insert(*key, None);
            let (key, job) = (*key, source.children(key.node, cx.background_executor()));
            let generation = self.scene_generation;
            cx.spawn(async move |this, cx| {
                let children = job.await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    if this.scene_generation != generation {
                        return;
                    }
                    if let Some(slot) = this.listed.get_mut(&key) {
                        *slot = Some(children.into());
                        this.invalidate(cx);
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Starts the loads the latest plan wants; each one that lands redraws.
    fn load(&mut self, wanted: &[NodeKey], cx: &mut Context<Self>) {
        let now = self.now();
        for load in self.nodes.plan(wanted, now) {
            let layer = self.scene.layers().iter().find(|l| l.id == load.key.layer);
            let executor = cx.background_executor();
            let job = match layer.map(|layer| &layer.content) {
                Some(Content::Source { source, .. }) => source.load(load.key.node, executor),
                Some(Content::Volume { volume, .. }) => {
                    let (volume, (value, level)) = (volume.clone(), iso_of(load.key.node));
                    Job::spawn(executor, move |job| {
                        let cancelled = || job.is_cancelled();
                        let progress = |share| job.progress.set(share);
                        let mesh = isosurface(&volume, level, value, &cancelled, &progress)?;
                        Some(Geometry::Mesh(Arc::new(mesh)))
                    })
                }
                _ => {
                    self.nodes
                        .finish(&load.key, Err("no such layer".into()), now);
                    continue;
                }
            };
            cx.spawn(async move |this, cx| {
                let geometry = job.await;
                this.update(cx, |this, cx| {
                    if load.cancel.is_cancelled() {
                        return;
                    }
                    let loaded = geometry.map(|geometry| {
                        let bytes = geometry.bytes();
                        (geometry, bytes)
                    });
                    let now = this.now();
                    let result = loaded.ok_or_else(|| "the load failed".to_owned());
                    this.nodes.finish(&load.key, result, now);
                    this.invalidate(cx);
                })
                .ok();
            })
            .detach();
        }
    }

    /// The renderer is free: the next frame may be submitted while this one
    /// is read back.
    fn submitted(&mut self, backend: RenderBackend, submitted: bool, cx: &mut Context<Self>) {
        self.job = None;
        self.reading += usize::from(submitted);
        if self.backend.as_ref() != Some(&backend) {
            self.backend = Some(backend.clone());
            cx.emit(ViewportEvent::BackendChanged(backend));
            cx.notify();
        }
        self.resume(cx);
    }

    fn finished(
        &mut self,
        frame: Option<Frame>,
        planned: Planned,
        revision: u64,
        sequence: u64,
        cx: &mut Context<Self>,
    ) {
        self.reading -= 1;
        let current = self.revision == revision && self.job.is_none();
        let rested = planned.mode == PlanMode::Rested;
        match frame {
            Some(frame) => self.present(frame, planned, sequence, cx),
            // Lost on the way back, not superseded: the renderer has moved
            // to the CPU if the GPU is gone, so draw it again.
            None if current => return self.start(rested, cx),
            None => {}
        }
        self.resume(cx);
        // A frame that thinned or left anything out is drawn in full
        // once the view rests.
        let wanted = self.rest_samples();
        let partial = self.shown.as_ref().is_some_and(|shown| {
            let (plan, points) = (&shown.stats.plan, &shown.stats.plan.points);
            let rough = (1..wanted).contains(&shown.stats.samples);
            plan.deferred_cost > 0.
                || points.planned < points.elements
                || shown.stats.waiting > 0
                || rough
        });
        if current && !rested && self.job.is_none() && self.reading == 0 && partial {
            let rest = Duration::from_secs_f32(self.options.rest_ms.max(0.) / 1e3);
            self.refine = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(rest).await;
                this.update(cx, |this, cx| {
                    if this.job.is_none() && this.reading < IN_FLIGHT {
                        this.start(true, cx);
                    }
                })
                .ok();
            }));
        }
    }

    /// Samples a side the renderer draws a view at rest with; frames report
    /// zero when they do not say.
    fn rest_samples(&self) -> u32 {
        let antialias = self.options.antialias;
        let cpu = self.backend.as_ref().is_some_and(RenderBackend::is_cpu);
        if cpu && antialias.cpu == CpuAntialias::Never {
            1
        } else {
            antialias.samples.side()
        }
    }

    fn present(&mut self, frame: Frame, planned: Planned, sequence: u64, cx: &mut Context<Self>) {
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.sequence > sequence)
        {
            return;
        }
        let Some(pixels) = RgbaImage::from_raw(frame.width, frame.height, frame.bgra) else {
            return;
        };
        let stats = &frame.stats;
        self.pacer.record(
            stats.plan.cost,
            f64::from(stats.draw_ms),
            f64::from(stats.total_ms),
        );
        if frame.quality != self.quality {
            self.quality = frame.quality.clone();
            cx.emit(ViewportEvent::QualityChanged(self.quality.clone()));
        }
        let replaced = self.shown.replace(Shown {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
            picks: frame.picks,
            sequence,
            list: planned.request.list,
            scene: planned.scene,
            stats: frame.stats,
            painted: false,
        });
        if let Some(replaced) = replaced {
            self.spare = Some(replaced.picks);
            if replaced.painted {
                self.retired.push(replaced.image);
            }
        }
        // The replaced frame may have held the last scene using some data.
        crate::gpu::evict();
        cx.emit(ViewportEvent::FramePresented(frame.stats));
        cx.notify();
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        if let Some(shown) = &mut self.shown {
            let image = shown.image.clone();
            shown.painted |= window
                .paint_image(bounds, bounds, Corners::default(), image, 0, false)
                .is_ok();
        }
        for image in self.retired.drain(..) {
            window.drop_image(image).ok();
        }
    }

    fn handle(&mut self, input: ViewInput, cx: &mut Context<Self>) {
        if matches!(
            input,
            ViewInput::Down { .. }
                | ViewInput::Scroll(_)
                | ViewInput::Pinch { .. }
                | ViewInput::KeyDown { .. }
                | ViewInput::Motion { .. }
        ) {
            self.transition = None;
            self.glide = None;
            self.inertia.stop();
        }
        if let Some(at) = input.position() {
            self.pointer = Some(at.as_vec2());
        }
        let snapping =
            self.snap_on && !self.snapping.suspended && self.tools.active().id() != "navigate";
        let snap = match input.position() {
            Some(at) if snapping => self.snap_near(at, &[]),
            _ => None,
        };
        if snap != self.tool_cx.snap {
            cx.notify();
        }
        self.prepare_tool_cx();
        self.tool_cx.snap = snap;
        let event = ToolEvent {
            world: input.position().and_then(|at| self.queries().point_at(at)),
            input: input.clone(),
            time: self.clock.time(),
        };
        let flow = self.tools.dispatch(&event, &mut self.tool_cx);
        self.finish_tool_cx(cx);
        let routed = self.router.handle(
            &input,
            &self.preset.bindings,
            self.classifier.as_ref(),
            &self.preset.input,
        );
        if flow == Flow::Pass {
            for action in routed {
                self.act(action, cx);
            }
        }
        if let ViewInput::Move { position, .. } = input
            && !self.router.is_pressed()
        {
            let hover = self.queries().pick(position);
            if hover != self.hover {
                self.hover = hover;
                cx.emit(ViewportEvent::Hovered(hover));
            }
        }
    }

    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        match &*action.id {
            actions::SELECT => {
                let pick = self.queries().pick(action.position);
                if let Some(pick) = pick {
                    cx.emit(ViewportEvent::Picked(pick));
                }
                let op = ModifierPolicy::default().op(action.modifiers, &SelectGesture::Click);
                let hits = pick.map_or_else(SelectionSet::new, |pick| {
                    SelectionSet::from_pick(&pick).widen(&self.scene, self.options.granularity)
                });
                let mut next = self.selection.clone();
                if next.apply(op, &hits) {
                    self.set_selection(next, cx);
                }
            }
            actions::SNAP_OFF => {
                self.snapping.suspended = matches!(action.phase, Phase::Begin | Phase::Update);
            }
            id if self.controller.actions().contains(&id) => {
                if action.params.glide {
                    self.track_glide(&action, cx);
                }
                if id == actions::ORBIT {
                    self.orbiting = matches!(action.phase, Phase::Begin | Phase::Update);
                }
                self.navigate(&action, cx);
                // A held key moves the view from the next frame on.
                cx.notify();
            }
            _ if action.phase != Phase::Update => cx.emit(ViewportEvent::Action(action)),
            _ => {}
        }
    }

    /// Follows a drag whose binding glides, and carries it on past release.
    fn track_glide(&mut self, action: &Action, cx: &mut Context<Self>) {
        let now = self.now();
        match action.phase {
            Phase::Begin => self.inertia.stop(),
            Phase::Update => self.inertia.track(now, action.delta),
            Phase::End
                if !graphite_ui::motion::reduced(cx)
                    && self.inertia.release(now, &self.preset.nav) =>
            {
                let mut carried = action.clone();
                carried.phase = Phase::Update;
                self.glide = Some((now, carried));
                cx.notify();
            }
            _ => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.set_shift(event.keystroke.modifiers.shift, cx);
        let mut plain = event.keystroke.clone();
        plain.modifiers.shift = false;
        let command = self.preset.keymap.iter().find_map(|(id, keys)| {
            let moves = MOVES.iter().any(|(m, ..)| **m == *id);
            keys.iter()
                .any(|keys| {
                    same_stroke(keys, &event.keystroke) || (moves && same_stroke(keys, &plain))
                })
                .then(|| id.to_owned())
        });
        if let Some(id) = command {
            let key = event.keystroke.key.clone();
            let held = event.is_held && self.held_moves.iter().any(|(k, _)| *k == key);
            if held || self.hold(&key, &id, true, cx) || self.run_command(&id, cx) {
                cx.stop_propagation();
                return;
            }
        }
        self.handle(event.into(), cx);
    }

    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.clone();
        if let Some((_, id)) = self.held_moves.iter().find(|(k, _)| *k == key).cloned() {
            self.hold(&key, id, false, cx);
            return;
        }
        self.handle(event.into(), cx);
    }
}

/// Input from a six-axis motion device, such as a 3D mouse, which the
/// application reads with its own driver.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum MotionInput {
    /// Translation along X, Y and Z, then rotation about them, scaled so
    /// that one unit is about a pixel of drag.
    Axes([f64; 6]),
    Button {
        index: u8,
        pressed: bool,
    },
}

/// The view cube's face names in the current locale.
fn cube_labels() -> [SharedString; 6] {
    [
        Text::Viewport3dRight,
        Text::Viewport3dLeft,
        Text::Viewport3dBack,
        Text::Viewport3dFront,
        Text::Viewport3dTop,
        Text::Viewport3dBottom,
    ]
    .map(Text::get)
}

/// Whether `keys`, one stroke in keystroke syntax, is `stroke`.
fn same_stroke(keys: &str, stroke: &Keystroke) -> bool {
    let host = if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    };
    let parsed = Keystroke::parse_with_os(keys, host).ok();
    parsed.is_some_and(|parsed| parsed.key == stroke.key && parsed.modifiers == stroke.modifiers)
}

impl ViewInfo for Viewport3d {
    /// Pixels per world unit in the middle of the frame.
    fn zoom(&self) -> f64 {
        self.units_per_pixel().map_or(1., f64::recip)
    }
    /// World units per pixel at the focus: what is drawn in the middle of
    /// the frame, else the pivot, else the middle of the scene.
    fn units_per_pixel(&self) -> Option<f64> {
        let size = self.size();
        let depth = self.camera.depth(self.focus()?);
        (depth > 0. || self.camera.projection == Projection::Orthographic)
            .then(|| self.camera.pixels_per_unit(depth, size).recip())
    }
    fn quality(&self) -> Quality {
        self.quality.clone()
    }
    /// The last frame's counts and time, as one line.
    fn stats(&self) -> Vec<(SharedString, SharedString)> {
        let line = self
            .shown
            .as_ref()
            .map(|shown| overlay::stats_line(&shown.stats));
        line.map(|line| (SharedString::default(), line.into()))
            .into_iter()
            .collect()
    }
}

fn listen(view: &Entity<Viewport3d>, hitbox: &Hitbox, window: &mut Window) {
    let origin = hitbox.bounds.origin;
    let relative = move |mut input: ViewInput, at: Point<Pixels>| {
        let at = DVec2::new(
            f32::from(at.x - origin.x).into(),
            f32::from(at.y - origin.y).into(),
        );
        match &mut input {
            ViewInput::Scroll(sample) => sample.position = at,
            ViewInput::Pinch { position, .. }
            | ViewInput::Down { position, .. }
            | ViewInput::Move { position, .. }
            | ViewInput::Up { position, .. } => *position = at,
            _ => {}
        }
        input
    };
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            window.capture_pointer(area.id);
            let focus = target.read(cx).focus.clone();
            window.focus(&focus, cx);
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            cx.stop_propagation();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        let hovered = area.is_hovered(window);
        if phase == DispatchPhase::Bubble && (hovered || target.read(cx).router.is_pressed()) {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx);
                if !hovered {
                    this.pointer = None;
                }
            });
        }
    });
    let target = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).router.is_pressed() {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            window.release_pointer();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.should_handle_scroll(window) {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            cx.stop_propagation();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            cx.stop_propagation();
        }
    });
}

impl Render for Viewport3d {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = self
            .options
            .background
            .unwrap_or_else(|| rgb(palette().sunken));
        if background != self.background {
            self.background = background;
            self.invalidate(cx);
        }
        if !self.focus.is_focused(window) && !self.router.held().is_empty() {
            for action in self.router.cancel() {
                self.act(action, cx);
            }
        }
        if !self.focus.is_focused(window) && !self.held_moves.is_empty() {
            self.release_moves(cx);
        }
        let (now, reduced) = (self.now(), graphite_ui::motion::reduced(cx));
        if self.animate(now, reduced, cx) {
            window.request_animation_frame();
        }
        let zoom = self.options.zoom_control.then(|| {
            let view = cx.entity();
            overlay::zoom_control(
                ZoomControl::new("viewport-zoom").on_command(move |id, _, cx| {
                    view.update(cx, |view, cx| view.run_command(id, cx));
                }),
            )
        });
        let scale_bar = self
            .shown
            .as_ref()
            .filter(|_| self.options.scale_bar)
            .map(|_| {
                let bar = ScaleBar::new(self.units_per_pixel()).unit(self.options.unit);
                overlay::scale_bar(bar, self.focus_note())
            });
        let (sized, painted) = (cx.entity(), cx.entity());
        let surface = canvas(
            move |bounds, window, cx| {
                let logical = Vec2::new(bounds.size.width.into(), bounds.size.height.into());
                let scale = window.scale_factor();
                sized.update(cx, |this, cx| this.resize(logical, scale, cx));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                painted.update(cx, |this, _| this.paint(bounds, window));
                listen(&painted, &hitbox, window);
            },
        )
        .absolute()
        .size_full();
        let [red, green, blue] = self.background;
        let pivot = self
            .controller
            .pivot()
            .filter(|_| self.orbiting)
            .and_then(|pivot| self.screen_position(pivot))
            .map(overlay::pivot_marker);
        let shown = self.shown.as_ref();
        let labels: Vec<_> = (self.measurements.iter())
            .flat_map(|m| m.overlay(DVec3::Z, self.options.unit).labels)
            .chain(self.overlay.labels.iter().cloned())
            .filter_map(|(world, text)| Some(overlay::label(self.screen_position(world)?, text)))
            .collect();
        let marker = (self.tool_cx.snap.as_ref())
            .filter(|_| self.tools.active().id() != "navigate")
            .and_then(|snap| self.screen_position(snap.position))
            .map(overlay::snap_marker);
        let outline = (self.overlay.outline.len() > 1)
            .then(|| overlay::outline(self.overlay.outline.clone()));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.set_shift(event.modifiers.shift, cx);
                this.handle(event.into(), cx)
            }))
            .on_action(cx.listener(|this, action: &RunCommand, _, cx| {
                if !this.run_command(&action.id, cx) {
                    cx.propagate();
                }
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(Rgba {
                r: f32::from(red) / 255.,
                g: f32::from(green) / 255.,
                b: f32::from(blue) / 255.,
                a: 1.,
            })
            .child(surface)
            .children(
                shown.filter(|_| self.options.gizmo).map(|_| {
                    cube::view_cube(cx.entity(), &self.camera, self.cube_labels(), self.cube)
                }),
            )
            .children(pivot)
            .children(outline)
            .children(labels)
            .children(marker)
            .child(overlay::corners(
                zoom,
                shown
                    .filter(|_| self.options.legend)
                    .and_then(|shown| shown.scene.legend())
                    .map(|legend| overlay::legend(&legend)),
                scale_bar,
                shown
                    .filter(|_| self.options.stats)
                    .map(|_| StatsOverlay::new(ViewInfo::stats(self))),
            ))
    }
}

/// A viewport with elements laid over it. Children are positioned by the
/// caller, relative to the viewport; one that takes clicks should
/// `occlude()` so the viewport does not act on them too.
pub struct ViewportPane {
    view: Entity<Viewport3d>,
    children: Vec<AnyElement>,
    anchored: Vec<(DVec3, AnyElement)>,
}

impl ViewportPane {
    pub fn new(view: &Entity<Viewport3d>) -> Self {
        Self {
            view: view.clone(),
            children: Vec::new(),
            anchored: Vec::new(),
        }
    }
    /// Puts the top left corner of `element` where `world` is drawn, and
    /// leaves it out while that point is out of view.
    pub fn anchor(mut self, world: DVec3, element: impl IntoElement) -> Self {
        self.anchored.push((world, element.into_any_element()));
        self
    }
}

impl IntoElement for ViewportPane {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl ParentElement for ViewportPane {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ViewportPane {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let view = self.view.read(cx);
        // Drawing on the CPU is a lasting reduction even where every kind
        // keeps its features, so the badge shows it.
        let badge = view.options.backend_badge.then(|| {
            let mut quality = view.quality().clone();
            let cpu = match view.backend() {
                Some(RenderBackend::Cpu(reason)) => Some(*reason),
                _ => None,
            };
            if cpu.is_some() {
                quality.push("renderer", Degraded::Reduced, Cause::CpuBackend);
            }
            let mut badge = QualityBadge::new("viewport-quality", quality);
            if let Some(reason) = cpu {
                badge = badge
                    .label(Text::Viewport3dCpu.get())
                    .tip(Text::Viewport3dCpuTip.fill(&[("reason", &reason.describe())]));
            }
            let margin = px(graphite_ui::theme::metrics().s8);
            div().absolute().top(margin).left(margin).child(badge)
        });
        let anchored: Vec<_> = self
            .anchored
            .into_iter()
            .filter_map(|(world, element)| {
                let at = view.screen_position(world)?;
                Some(div().absolute().left(at.x).top(at.y).child(element))
            })
            .collect();
        div()
            .relative()
            .size_full()
            .child(self.view)
            .children(badge)
            .children(anchored)
            .children(self.children)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::PointCloud;
    use crate::nav::Orbit;
    use crate::scene::{Layer, Mesh, MeshStyle, PointStyle};
    use graphite_ui::gpui_kit::{
        Modifiers, MouseButton, ScrollDelta, TestAppContext, VisualTestContext,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    type Events = Rc<RefCell<Vec<ViewportEvent>>>;

    /// A plate of points a unit apart around the origin, over a surface.
    fn plate() -> Scene {
        let points = (-10..=10)
            .flat_map(|x| (-10..=10).map(move |y| DVec3::new(f64::from(x), f64::from(y), 0.)));
        let cloud = PointCloud::from_world(&points.collect::<Vec<_>>());
        let corner = DVec3::new(-10.5, -10.5, -0.01);
        let floor = Mesh::grid(corner, DVec2::splat(21.), [2, 2], &[0.; 4]);
        Scene::new()
            .with(Layer::points("plate", cloud, PointStyle::default()))
            .with(Layer::mesh("floor", floor, MeshStyle::default()))
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<Viewport3d>, Events, &mut VisualTestContext) {
        cx.update(graphite_ui::init);
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut view = Viewport3d::new(plate(), cx);
            let mut preset = view.preset().clone();
            preset.nav.transition_ms = 0.;
            view.set_preset(preset);
            view
        });
        let events = Events::default();
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, event: &ViewportEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        settle(cx);
        (view, events, cx)
    }

    #[gpui::test]
    fn corner_overlays_never_overlap(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        view.update(cx, |view, cx| {
            view.update_scene(cx, |scene| {
                let height = crate::scene::ColorBy::Height {
                    ramp: crate::scene::Ramp::Viridis,
                    range: None,
                };
                scene.layers_mut()[0]
                    .point_style_mut()
                    .expect("points")
                    .color = height;
            })
        });
        let names = [
            "viewport-zoom",
            "viewport-scale-bar",
            "viewport-legend",
            "viewport-stats",
        ];
        for (width, height) in [(1280., 800.), (640., 400.), (420., 300.)] {
            cx.simulate_resize(graphite_ui::gpui_kit::size(px(width), px(height)));
            settle(cx);
            let bounds = names.map(|name| cx.debug_bounds(name).expect(name));
            for (i, a) in bounds.iter().enumerate() {
                for (j, b) in bounds.iter().enumerate().skip(i + 1) {
                    assert!(
                        !a.intersects(b),
                        "{} and {} at {width}x{height}: {a:?} {b:?}",
                        names[i],
                        names[j]
                    );
                }
            }
        }
    }

    #[test]
    fn frames_keep_device_resolution_up_to_the_cap() {
        for (logical, scale, max_pixels, expected) in [
            (Vec2::new(640., 400.), 2., 3_000_000, Some((1280, 800))),
            (Vec2::new(640., 400.), 1.5, 3_000_000, Some((960, 600))),
            (Vec2::new(1920., 1200.), 2., 2_304_000, Some((1920, 1200))),
            (Vec2::new(1000., 10.), 1., 100, Some((100, 1))),
            (Vec2::new(0., 400.), 1., 3_000_000, None),
            (Vec2::new(640., 400.), 1., 0, None),
        ] {
            assert_eq!(
                frame_size(logical, scale, max_pixels),
                expected,
                "{logical} at {scale}"
            );
        }
    }

    #[gpui::test]
    fn replaced_frames_release_their_textures(cx: &mut TestAppContext) {
        let (view, events, cx) = open(cx);
        let image = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| {
                view.shown.as_ref().expect("a frame").image.clone()
            })
        };
        let in_atlas = |image: &Arc<RenderImage>, cx: &mut VisualTestContext| {
            cx.update(|window, _| window.has_image_atlas_entry(image))
        };
        let mut images = vec![image(cx)];
        assert!(in_atlas(&images[0], cx));
        for step in 1..=6 {
            view.update(cx, |view, cx| {
                view.move_camera(cx, |camera, _| camera.eye.x += 0.1)
            });
            settle(cx);
            images.push(image(cx));
            let (old, new) = (&images[step - 1], &images[step]);
            assert_ne!(old.id, new.id, "move {step} drew a frame");
            assert!(in_atlas(new, cx) && !in_atlas(old, cx), "move {step}");
            assert_eq!(
                Arc::strong_count(old),
                1,
                "only the test holds frame {step}"
            );
        }
        assert!(view.read_with(cx, |view, _| view.retired.is_empty()));
        let presented = |event: &ViewportEvent| matches!(event, ViewportEvent::FramePresented(_));
        let frames = events
            .borrow()
            .iter()
            .filter(|event| presented(event))
            .count();
        assert_eq!(frames, 6, "one frame per move");
    }

    #[gpui::test]
    fn no_frame_starts_while_two_are_on_their_way_back(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        for (reading, starts) in [(0, true), (1, true), (IN_FLIGHT, false)] {
            let started = view.update(cx, |view, cx| {
                view.reading += reading;
                view.move_camera(cx, |camera, _| camera.eye.y += 0.1);
                let started = view.job.is_some();
                view.reading -= reading;
                view.resume(cx);
                started
            });
            assert_eq!(started, starts, "with {reading} in flight");
            settle(cx);
            let caught_up = view.read_with(cx, |view, _| view.requested == view.revision);
            assert!(caught_up, "a held frame starts once one comes back");
        }
    }

    #[gpui::test]
    fn the_clock_drives_frame_hooks_that_change_the_scene_and_camera(cx: &mut TestAppContext) {
        /// Hides the floor from time 2 on and lifts the eye with the time.
        struct Animate(LayerId);
        impl FrameHook<Space3d> for Animate {
            fn before_plan(&mut self, clock: &Clock, cx: &mut ToolContext) -> bool {
                let hide = clock.time() >= 2.;
                if let Some(layer) = Arc::make_mut(&mut cx.scene).get_mut(self.0) {
                    layer.visible = !hide;
                }
                cx.camera.eye.z = 50. + clock.time();
                clock.is_playing()
            }
        }
        let (view, events, cx) = open(cx);
        view.update(cx, |view, cx| {
            let floor = view.scene().layers()[1].id;
            view.add_hook(Box::new(Animate(floor)), cx);
            let now = view.now();
            assert!(
                !view.animate(now, false, cx),
                "a paused clock asks no frames"
            );
            assert_eq!(view.camera().eye.z, 50.);
            for (time, visible) in [(1., true), (3., false)] {
                view.set_time(time, cx);
                view.animate(now, false, cx);
                assert_eq!(view.scene().get(floor).unwrap().visible, visible);
                assert_eq!(view.camera().eye.z, 50. + time);
            }
            view.set_rate(2., cx);
            view.play(cx);
            assert!(view.animate(now, false, cx));
            assert!(
                view.animate(now + 0.5, false, cx),
                "frames go on while playing"
            );
            assert_eq!(view.clock().time(), 4.);
            assert_eq!(view.camera().eye.z, 54.);
            view.pause(cx);
        });
        let times: Vec<f64> = (events.borrow().iter())
            .filter_map(|event| match event {
                ViewportEvent::TimeChanged(time) => Some(*time),
                _ => None,
            })
            .collect();
        assert_eq!(times, [1., 3., 3., 3., 4., 4.]);
    }

    #[gpui::test]
    fn view_commands_ease_unless_motion_is_reduced(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        view.update(cx, |view, cx| {
            let mut preset = view.preset().clone();
            preset.nav.transition_ms = 250.;
            view.set_preset(preset);
            for reduced in [false, true] {
                view.move_camera(cx, |camera, _| camera.eye.x += 3.);
                let before = *view.camera();
                view.look(StandardView::Top, cx);
                let target = *view.transition.as_ref().expect("eases").target();
                assert_eq!(*view.camera(), before, "it starts where it was");
                let now = view.now();
                let later = if reduced { now } else { now + 0.125 };
                assert_eq!(view.animate(later, reduced, cx), !reduced);
                let moved = *view.camera() != before && *view.camera() != target;
                assert_eq!(moved, !reduced, "half way, unless reduced");
                view.animate(now + 1., reduced, cx);
                assert_eq!(*view.camera(), target);
                assert!(view.transition.is_none());
            }
        });
    }

    #[gpui::test]
    fn snapshots_draw_at_their_size_and_list_what_they_leave_out(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        let mut options = SnapshotOptions::default();
        (options.size, options.scale, options.transparent) = (Some((300, 200)), 2., true);
        for (content, left_out) in [
            (SnapshotContent::Frame, &[][..]),
            (SnapshotContent::Composited, &["stats", "zoom_control"][..]),
        ] {
            let job = view.update(cx, |view, cx| view.snapshot(&options, content, cx));
            let taken = Rc::new(RefCell::new(None));
            let into = taken.clone();
            cx.update(|_, cx| {
                cx.spawn(async move |_| *into.borrow_mut() = job.await)
                    .detach()
            });
            cx.run_until_parked();
            let snapshot = taken.borrow_mut().take().expect("a snapshot");
            assert_eq!(snapshot.image.dimensions(), (600, 400));
            assert_eq!(snapshot.left_out, left_out, "{content:?}");
            assert_eq!(
                snapshot.image.get_pixel(0, 0)[3],
                0,
                "the background is clear"
            );
        }
    }

    #[gpui::test]
    fn a_replaced_cloud_leaves_the_gpu(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        let old = view.read_with(cx, |view, _| match &view.scene().layers()[0].content {
            Content::Points { cloud, .. } => Arc::downgrade(cloud.chunks()[0].shared_positions()),
            _ => unreachable!("the plate is points"),
        });
        // The weak handle keeps the address from being reused by new data.
        let key = old.as_ptr().cast::<u8>() as usize;
        let on_gpu = view.read_with(cx, |view, _| {
            matches!(view.backend(), Some(RenderBackend::Gpu { .. }))
        });
        assert_eq!(crate::gpu::cached(key), on_gpu, "uploaded while shown");
        view.update(cx, |view, cx| view.set_scene(plate(), cx));
        settle(cx);
        assert_eq!(old.strong_count(), 0, "nothing holds the old cloud");
        assert!(!crate::gpu::cached(key), "its upload is evicted");
    }

    #[gpui::test]
    fn pointer_wheel_and_keys_drive_the_camera(cx: &mut TestAppContext) {
        let (view, events, cx) = open(cx);
        let camera = |cx: &mut VisualTestContext| view.read_with(cx, |view, _| *view.camera());
        let on_screen = |world: DVec3, cx: &mut VisualTestContext| {
            let at = view.read_with(cx, |view, _| view.screen_position(world).expect("in view"));
            DVec2::new(f32::from(at.x).into(), f32::from(at.y).into())
        };
        let under = |at: DVec2, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| view.queries().point_at(at).expect("plate"))
        };
        let middle = view.read_with(cx, |view, _| view.size() / 2.);
        let none = Modifiers::default();
        let start = middle + DVec2::new(-60., 40.);
        let at = |p: DVec2| point(px(p.x as f32), px(p.y as f32));
        let (from, to) = (at(start), at(start + DVec2::new(50., -20.)));
        let drag = |button, modifiers, cx: &mut VisualTestContext| {
            cx.simulate_mouse_down(from, button, modifiers);
            cx.simulate_mouse_move(to, button, modifiers);
            cx.simulate_mouse_up(to, button, modifiers);
            settle(cx);
        };

        let orbit = Orbit::default();
        let (fitted, pivot) = (camera(cx), under(start, cx));
        drag(MouseButton::Left, none, cx);
        let ((heading, elevation), turned) = (orbit.angles(&fitted), orbit.angles(&camera(cx)));
        let rate = orbit.options.radians_per_pixel;
        assert!((turned.0 - (heading - 50. * rate)).abs() < 1e-9);
        assert!((turned.1 - (elevation - 20. * rate)).abs() < 1e-9);
        assert!(
            on_screen(pivot, cx).distance(start) < 0.5,
            "it turns about the press"
        );

        for button in [MouseButton::Right, MouseButton::Middle] {
            let (before, grabbed) = (camera(cx), under(start, cx));
            drag(button, none, cx);
            let after = camera(cx);
            assert_eq!(after.orientation, before.orientation, "{button:?} pans");
            let travel = on_screen(grabbed, cx) - start;
            assert!(
                travel.distance(DVec2::new(50., -20.)) < 0.5,
                "{button:?} moved {travel}"
            );
        }

        cx.simulate_keystrokes("7 f");
        settle(cx);
        assert!(
            camera(cx).forward().distance(DVec3::NEG_Z) < 1e-9,
            "7 looks down"
        );
        assert!(on_screen(DVec3::ZERO, cx).distance(middle) < 0.5, "F fits");
        cx.simulate_keystrokes("5");
        assert_eq!(camera(cx).projection, Projection::Orthographic);
        cx.simulate_keystrokes("5 1");
        assert_eq!(camera(cx).projection, Projection::Perspective);
        assert!(
            camera(cx).forward().distance(DVec3::Y) < 1e-9,
            "1 looks north"
        );
        cx.simulate_keystrokes("7 f");
        settle(cx);

        let corner = DVec3::new(4., 3., 0.);
        let at = on_screen(corner, cx);
        let position = point(px(at.x as f32), px(at.y as f32));
        let distance = camera(cx).depth(corner);
        events.borrow_mut().clear();
        cx.simulate_mouse_move(position, None, none);
        cx.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..ScrollEvent::default()
        });
        settle(cx);
        assert!((camera(cx).depth(corner) - distance / 1.2).abs() < 1e-6);
        let slip = on_screen(corner, cx).distance(at);
        assert!(slip < 1., "the point under the cursor moved {slip} px");

        let held = on_screen(corner, cx);
        let held = point(px(held.x as f32), px(held.y as f32));
        cx.simulate_click(held, none);
        let layer = view.read_with(cx, |view, _| view.scene().layers()[0].id);
        let pick = Pick {
            layer,
            node: None,
            instance: None,
            element: Element::Point(14 * 21 + 13),
            id: None,
            position: corner,
            normal: None,
        };
        let found = |wanted: &ViewportEvent| events.borrow().contains(wanted);
        assert!(
            found(&ViewportEvent::Hovered(Some(pick))),
            "{:?}",
            events.borrow()
        );
        assert!(found(&ViewportEvent::Picked(pick)));

        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: held,
            modifiers: none,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_mouse_up(held, MouseButton::Left, none);
        settle(cx);
        assert!(
            on_screen(corner, cx).distance(middle) < 0.5,
            "a double click centres"
        );
    }

    #[gpui::test]
    fn tools_measure_on_snapped_points_and_select_by_region_and_click(cx: &mut TestAppContext) {
        use crate::measure::{MeasureKind, MeasureTool};
        use crate::selection::SelectTool;
        let (view, events, cx) = open(cx);
        view.update(cx, |view, cx| {
            view.look(StandardView::Top, cx);
            view.fit(cx);
        });
        settle(cx);
        let none = Modifiers::default();
        let screen = |world: DVec3, nudge: f32, cx: &mut VisualTestContext| {
            let at = view.read_with(cx, |view, _| view.screen_position(world).expect("in view"));
            point(at.x + px(nudge), at.y + px(nudge))
        };
        let set_tool = |tool: Box<dyn Tool<Space3d>>, cx: &mut VisualTestContext| {
            view.update(cx, |view, _| {
                let (tools, tool_cx) = view.tools_mut();
                tools.set_tool(tool, tool_cx);
            })
        };

        set_tool(Box::new(MeasureTool::new(MeasureKind::Distance)), cx);
        let (a, b) = (DVec3::ZERO, DVec3::new(3., 4., 0.));
        for corner in [a, b] {
            let near = screen(corner, 2., cx);
            cx.simulate_mouse_move(near, None, none);
            cx.simulate_click(near, none);
        }
        let measured: Vec<_> = (events.borrow().iter())
            .filter_map(|event| match event {
                ViewportEvent::Measured(m) => Some(m.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(measured.len(), 1, "two clicks measure once");
        assert_eq!(
            measured[0].points,
            [a, b],
            "the clicks snapped to the points"
        );
        assert_eq!(measured[0].length(), 5.);

        set_tool(Box::new(SelectTool::new()), cx);
        view.update(cx, |view, cx| {
            view.update_options(cx, |o| {
                o.occlusion = crate::selection::Occlusion::VisibleOnly
            })
        });
        settle(cx);
        let (low, high) = (DVec3::new(-2.5, -2.5, 0.), DVec3::new(2.5, 2.5, 0.));
        let (from, to) = (screen(low, 0., cx), screen(high, 0., cx));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        settle(cx);
        let plate = view.read_with(cx, |view, _| view.scene().layers()[0].id);
        let selected = |cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| {
                let set = view.selection();
                (set.elements(plate).map_or(0, |r| r.len()), set.len())
            })
        };
        assert_eq!(selected(cx), (25, 25), "a window holds 5 by 5 points");
        let corner = view.read_with(cx, |view, _| view.selected_center);
        assert_eq!(
            corner,
            Some(DVec3::ZERO),
            "the selection's middle is a pivot"
        );

        for (step, expected) in [(1, (25, 25)), (2, (0, 0))] {
            view.update(cx, |view, cx| view.run_command(actions::CANCEL, cx));
            assert_eq!(
                selected(cx),
                expected,
                "cancel {step}: the tool, then the selection"
            );
        }
        let at = screen(DVec3::new(1., 1., 0.), 0., cx);
        cx.simulate_click(at, none);
        assert_eq!(selected(cx), (1, 1), "a click selects what it hits");
        let changes = (events.borrow().iter())
            .filter(|event| matches!(event, ViewportEvent::SelectionChanged(_)))
            .count();
        assert_eq!(changes, 3);
    }

    use crate::source::{GeometrySource, NodeId, SourceNode};
    use glam::DVec4;
    use graphite_ui::gpui_kit::BackgroundExecutor;

    /// A source of one solid whose `section` answers exactly, fails or is
    /// not offered.
    /// A one-node source that counts its loads, changes from time 5 and
    /// locates id 7 far from its root.
    #[derive(Debug, Default)]
    struct Timed {
        loads: std::sync::atomic::AtomicUsize,
    }

    impl GeometrySource for Timed {
        fn root(&self) -> SourceNode {
            SourceNode {
                id: NodeId(0),
                bounds: crate::scene::Aabb::from_points([DVec3::ZERO, DVec3::ONE]),
                error: 0.,
                refine: crate::source::Refine::Replace,
            }
        }
        fn children(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>> {
            Job::spawn(executor, |_| Some(Vec::new()))
        }
        fn load(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Geometry> {
            self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mesh = Mesh::grid(DVec3::ZERO, DVec2::ONE, [2, 2], &[0.; 4]);
            Job::spawn(executor, move |_| Some(Geometry::Mesh(Arc::new(mesh))))
        }
        fn locate(
            &self,
            id: u64,
            executor: &BackgroundExecutor,
        ) -> Job<Option<crate::scene::Aabb>> {
            let at = DVec3::new(100., 100., 0.);
            let found = (id == 7).then(|| crate::scene::Aabb::from_points([at - 1., at + 1.]));
            Job::spawn(executor, move |_| Some(found))
        }
        fn set_time(&self, time: f64) -> Vec<NodeId> {
            if time >= 5. {
                vec![NodeId(0)]
            } else {
                Vec::new()
            }
        }
    }

    #[gpui::test]
    fn sources_reload_what_the_clock_changes_and_fit_what_they_locate(cx: &mut TestAppContext) {
        use std::sync::atomic::Ordering;
        let (view, _, cx) = open(cx);
        let source = Arc::new(Timed::default());
        let id = view.update(cx, |view, cx| {
            let mut id = LayerId::default();
            view.update_scene(cx, |scene| {
                id = scene.push(Layer::source("timed", source.clone(), Default::default()));
            });
            id
        });
        // Time, then the loads so far.
        for (time, loads) in [(None, 1), (Some(1.), 1), (Some(5.), 2), (Some(5.), 2)] {
            if let Some(time) = time {
                view.update(cx, |view, cx| view.set_time(time, cx));
            }
            settle(cx);
            assert_eq!(source.loads.load(Ordering::SeqCst), loads, "{time:?}");
        }
        view.update(cx, |view, cx| view.fit_located(id, 7, cx));
        settle(cx);
        view.read_with(cx, |view, _| {
            let at = view
                .screen_position(DVec3::new(100., 100., 0.))
                .expect("in view");
            let at = DVec2::new(f64::from(f32::from(at.x)), f64::from(f32::from(at.y)));
            let centre = view.size() / 2.;
            assert!(at.distance(centre) < 1., "{at} is not centred at {centre}");
        });
    }

    #[gpui::test]
    fn a_new_scene_never_draws_the_nodes_of_the_last(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        let sourced = |x: f64| {
            let floor = Mesh::grid(DVec3::new(x, 0., 0.), DVec2::splat(1.), [2, 2], &[0.; 4]);
            let source = crate::source::MemorySource::new(Geometry::Mesh(Arc::new(floor)));
            Scene::new().with(Layer::source(
                "streamed",
                Arc::new(source),
                Default::default(),
            ))
        };
        let (a, b) = (sourced(0.), sourced(2.));
        let key = NodeKey {
            layer: b.layers()[0].id,
            node: NodeId(0),
        };
        let at = |view: &Viewport3d| view.nodes.get(&key).map(|g| g.bounds().min.x);
        view.update(cx, |view, cx| view.set_scene(a, cx));
        settle(cx);
        view.read_with(cx, |view, _| assert_eq!(at(view), Some(0.)));
        view.update(cx, |view, cx| view.set_scene(b, cx));
        view.read_with(cx, |view, _| {
            assert_eq!(at(view), None, "the last scene's node")
        });
        settle(cx);
        view.read_with(cx, |view, _| assert_eq!(at(view), Some(2.)));
    }

    #[derive(Debug)]
    struct Sectioned {
        solid: Arc<crate::solid::Solid>,
        answer: Option<bool>,
    }

    impl GeometrySource for Sectioned {
        fn root(&self) -> SourceNode {
            let bounds = self.solid.mesh().bounds();
            SourceNode {
                id: NodeId(0),
                bounds,
                error: 0.,
                refine: crate::source::Refine::Replace,
            }
        }
        fn children(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Vec<SourceNode>> {
            Job::spawn(executor, |_| Some(Vec::new()))
        }
        fn load(&self, _: NodeId, executor: &BackgroundExecutor) -> Job<Geometry> {
            let solid = Geometry::Solid(self.solid.clone());
            Job::spawn(executor, move |_| Some(solid))
        }
        fn section(&self, _: DVec4, executor: &BackgroundExecutor) -> Option<Job<Vec<Vec<DVec3>>>> {
            let exact = self.answer?;
            let square = [(-4., -4.), (4., -4.), (4., 4.), (-4., 4.)]
                .map(|(x, y)| DVec3::new(x, y, 3.))
                .to_vec();
            Some(Job::spawn(executor, move |_| exact.then(|| vec![square])))
        }
    }

    #[gpui::test]
    fn sections_cap_solids_that_picks_name(cx: &mut TestAppContext) {
        use crate::scene::SourceStyle;
        use crate::solid::{CapStyle, Solid, SolidStyle};
        let (view, _, cx) = open(cx);
        let block = crate::solid::tests::cube(DVec3::new(-4., -4., 1.), DVec3::new(4., 4., 5.));
        let solid = Arc::new(Solid::new(block).expect("closed"));
        let style = SolidStyle::new(MeshStyle::default(), CapStyle::new([200, 60, 60]));
        let sourced = |answer| {
            let source = Arc::new(Sectioned {
                solid: solid.clone(),
                answer,
            });
            Layer::source("block", source, SourceStyle::default())
        };
        // Content; then whether the cap is exact and whether it failed.
        for (case, layer, exact, failed) in [
            (
                "solid",
                Layer::solid("block", solid.clone(), style),
                false,
                false,
            ),
            ("exact source", sourced(Some(true)), true, false),
            ("failing source", sourced(Some(false)), false, true),
            ("source without sections", sourced(None), false, false),
        ] {
            let id = view.update(cx, |view, cx| {
                let mut id = LayerId::default();
                view.update_scene(cx, |scene| {
                    *scene = plate();
                    id = scene.push(layer);
                    scene.set_sections([Section::plane(DVec3::Z * 3., -DVec3::Z)]);
                });
                view.look(StandardView::Top, cx);
                view.fit(cx);
                id
            });
            for _ in 0..4 {
                settle(cx);
            }
            view.read_with(cx, |view, _| {
                let pending = view.quality().0.iter().any(|d| d.layer == "block");
                assert_eq!(pending, failed, "{case}: only a failure is reported");
                let cap = view.drawn_caps.first().expect(case);
                assert_eq!((cap.exact, cap.failed), (exact, failed), "{case}");
                let at = view.screen_position(DVec3::new(1., 1., 3.));
                let pick = view.pick_at(at.expect("in view"));
                let element = pick.filter(|p| p.layer == id).map(|p| p.element);
                assert!(
                    matches!(element, Some(Element::Cap { section: 0, .. })),
                    "{case}: {pick:?}"
                );
                let normal = pick.and_then(|p| p.normal).expect(case);
                assert!((normal.z.abs() - 1.).abs() < 1e-9, "{case}: {normal}");
            });
        }
    }

    #[gpui::test]
    fn volumes_load_their_isosurfaces_and_pick_their_grid_points(cx: &mut TestAppContext) {
        use crate::volume::{Slice, TransferFunction, VolumeData, VolumeStyle, iso_node};
        let (view, _, cx) = open(cx);
        let n = 17;
        let values: Vec<f32> = (0..n * n * n)
            .map(|i| Vec3::new((i % n) as f32, (i / n % n) as f32, (i / n / n) as f32))
            .map(|p| p.distance(Vec3::splat(8.)))
            .collect();
        let volume = Arc::new(
            Volume::new([n; 3], Vec3::ONE, VolumeData::F32(values.into()))
                .with_origin(DVec3::new(-8., -8., 2.)),
        );
        let opaque =
            TransferFunction::new(crate::scene::Ramp::Gray, [(0., 1.), (0.35, 1.), (0.36, 0.)]);
        let centre = |z: usize| Element::Voxel(8 + n * (8 + n * z));
        // Style, the point picked from above, and what is found there.
        for (style, top, found) in [
            (
                VolumeStyle::Iso {
                    values: vec![6.],
                    surface: MeshStyle::default(),
                },
                16.,
                &[Element::Triangle(0)][..],
            ),
            (
                VolumeStyle::Slices {
                    slices: vec![Slice::axis(2, 10.)],
                    ramp: crate::scene::Ramp::Gray,
                    range: None,
                },
                10.,
                &[centre(8)],
            ),
            (
                VolumeStyle::RayMarch(opaque),
                15.,
                &[centre(12), centre(13)],
            ),
        ] {
            let case = format!("{style:?}");
            let id = view.update(cx, |view, cx| {
                let mut id = LayerId::default();
                view.update_scene(cx, |scene| {
                    *scene = plate();
                    id = scene.push(Layer::volume("ball", volume.clone(), style.clone()));
                });
                view.look(StandardView::Top, cx);
                view.fit(cx);
                id
            });
            for _ in 0..4 {
                settle(cx);
            }
            view.read_with(cx, |view, _| {
                let pending = |d: &graphite_ui_view::Degradation| d.what == Degraded::Pending;
                assert!(!view.quality().0.iter().any(pending), "{case}");
                let at = view
                    .screen_position(DVec3::new(0., 0., top))
                    .expect("in view");
                let pick = view.pick_at(at).filter(|p| p.layer == id).expect(&case);
                let element = match pick.element {
                    Element::Triangle(_) => Element::Triangle(0),
                    other => other,
                };
                assert!(found.contains(&element), "{case}: {pick:?}");
                if let VolumeStyle::Iso { .. } = style {
                    assert_eq!(pick.node, Some(iso_node(6., 0)), "{case}");
                }
            });
        }
    }

    #[gpui::test]
    fn keys_motion_bookmarks_and_the_grid_reach_the_camera(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        view.update(cx, |view, cx| {
            let saved = view.bookmark("start");
            let layer = view.scene().layers()[1].id;

            let mut game = presets3d::game();
            game.nav.transition_ms = 0.;
            view.set_preset(game);
            let before = *view.camera();
            let forward = actions3d::MOVE_FORWARD;
            assert!(view.hold("w", forward, true, cx));
            let now = view.now();
            assert!(view.animate(now, false, cx) && view.animate(now + 0.5, false, cx));
            let ahead = |view: &Viewport3d| (view.camera().eye - before.eye).dot(before.forward());
            assert!(ahead(view) > 0., "W walks forward");
            view.hold("w", forward, false, cx);
            assert!(!view.animate(now + 1., false, cx), "and stops on release");
            let walked = ahead(view);
            assert!(view.run_command(forward, cx));
            assert!(ahead(view) > walked, "the command steps once");

            view.set_preset(presets3d::cad());
            let turned = *view.camera();
            view.motion(MotionInput::Axes([0., 0., 0., 0., 40., 0.]), cx);
            assert_ne!(
                view.camera().orientation,
                turned.orientation,
                "a twist orbits"
            );

            view.update_scene(cx, |scene| scene.get_mut(layer).unwrap().visible = false);
            view.set_time(30., cx);
            view.apply_bookmark(&saved, cx);
            view.animate(view.now() + 1., false, cx);
            assert_eq!(*view.camera(), saved.camera);
            assert!(view.scene().get(layer).unwrap().visible);
            assert_eq!(view.clock().time(), 0., "the bookmark's time");

            view.look_from(DVec3::Z, cx);
            view.animate(view.now() + 1., false, cx);
            assert!(view.camera().forward().distance(DVec3::NEG_Z) < 1e-9);

            let camera = *view.camera();
            let shown = view.drawn_scene(&camera, view.size()).layers().len();
            view.update_options(cx, |options| options.grid = Some(Grid::default()));
            let drawn = view.drawn_scene(&camera, view.size());
            let grid = &drawn.layers()[shown..];
            assert_eq!(grid.len(), 2, "two levels of grid");
            assert!(grid.iter().all(|layer| layer.reference && !layer.pickable));
            assert_eq!(
                drawn.bounds(),
                view.scene().bounds(),
                "the grid is not fitted"
            );
        });
    }
}
