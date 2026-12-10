//! The viewport entity: it owns the camera, routes input through its tools
//! and bindings to a camera controller, keeps renders in flight off the UI
//! thread and shows the latest frame.
use crate::backend::AutoRenderer;
use crate::bookmark::Bookmark;
use crate::camera::{Camera, Projection, StandardView, turntable};
use crate::cube::{self, CubeState};
use crate::grid::{self, Grid};
use crate::lines::{CHUNK_SEGMENTS, LineSet};
use crate::nav::{Space3d, ToolContext, actions3d, presets3d};
use crate::overlay;
use crate::plan::{DrawList, NodeKey, NodeLookup, PlanView, Planner};
use crate::render::{
    Cancel, EyeDome, Frame, FrameStats, Picks, RenderRequest, RenderSettings, Renderer, elapsed_ms,
};
use crate::scene::{Content, LayerId, Rgb, Scene};
use crate::snapshot::{self, Overlays, Snapshot, SnapshotContent};
use crate::source::{Geometry, NodeId, SourceNode};
use glam::{DVec2, DVec3, Vec2};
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
    Action, BudgetPolicy, CameraController, Capabilities, DefaultClassifier, DeviceClassifier,
    Flow, Inertia, InputPreset, InputRouter, Job, PacedBudget, Pacer, Phase, PlanMode, Quality,
    RenderBackend, ScaleBar, SnapshotOptions, SourceCache, Tool, ToolEvent, ToolStack, Transition,
    ViewInfo, ViewInput, ViewQueries, ZoomControl, actions, easing,
};
use image::RgbaImage;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const PICK_RADIUS: f32 = 4.;
/// How long the view rests before a thinned frame is drawn in full.
const REFINE_DELAY: Duration = Duration::from_millis(120);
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
}

/// An element under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    pub layer: LayerId,
    /// The source node it was loaded with, in a streamed layer.
    pub node: Option<NodeId>,
    pub element: Element,
    /// The caller's id for what was picked, such as a polyline's.
    pub id: Option<u64>,
    /// The point itself, or where the pointer meets a segment or triangle.
    pub position: DVec3,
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
    pub eye_dome: Option<EyeDome>,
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
}

impl Default for ViewportOptions {
    fn default() -> Self {
        Self {
            max_pixels: 3_000_000,
            frame_budget_ms: 25.,
            gpu_memory_bytes: 1 << 30,
            eye_dome: Some(EyeDome::default()),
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
}

/// What the controller may ask of the frame on screen.
struct Queries<'a> {
    shown: Option<&'a Shown>,
    extent: Option<Extent>,
    scene: &'a Scene,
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
        let (shown, hit, world) = self.hit(at)?;
        let item = shown.list.items.get(hit.item)?;
        let layer = shown.scene.layers().get(item.layer)?;
        let mut id = None;
        let (element, position) = match &item.geometry {
            Geometry::Points(cloud) => {
                let index = cloud.chunks().get(item.chunk)?.index(hit.index);
                let local = cloud.position(index)?;
                (
                    Element::Point(index),
                    layer.transform.transform_point3(local),
                )
            }
            Geometry::Lines(lines) => {
                let index = item.chunk * CHUNK_SEGMENTS + hit.index;
                let polyline = lines.polyline_of(index)?;
                id = lines.id(polyline);
                (Element::Segment { index, polyline }, world)
            }
            Geometry::Mesh(_) => (Element::Triangle(hit.index), world),
        };
        Some(Pick {
            layer: layer.id,
            node: item.node,
            element,
            id,
            position,
        })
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
}

pub struct Viewport3d {
    scene: Arc<Scene>,
    camera: Camera,
    options: ViewportOptions,
    renderer: Arc<Mutex<Box<dyn Renderer>>>,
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
    clock: Instant,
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
        Self::with_renderer(scene, Box::new(AutoRenderer::default()), cx)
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
            focus: cx.focus_handle(),
            extent: None,
            fit_pending: true,
            background: rgb(palette().sunken),
            revision: 0,
            requested: 0,
            job: None,
            refine: None,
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
            clock: Instant::now(),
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
        self.listed.clear();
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
        change(&mut self.options);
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
            self.tools.cancel(&mut self.tool_cx);
            return true;
        }
        if !self.controller.actions().contains(&id) {
            return false;
        }
        let size = self.size();
        self.navigate(
            &Action {
                id: id.to_owned().into(),
                phase: Phase::Once,
                delta: DVec2::ZERO,
                amount: 0.,
                position: size / 2.,
                modifiers: Default::default(),
                device: None,
                params: Default::default(),
            },
            cx,
        );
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
    /// The view as a bookmark: camera, sections and hidden layers.
    pub fn bookmark(&self, name: impl Into<String>) -> Bookmark {
        Bookmark {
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
    /// Shows a bookmark's layers and sections and flies to its camera.
    pub fn apply_bookmark(&mut self, bookmark: &Bookmark, cx: &mut Context<Self>) {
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
    /// The loaded nodes of streamed layers, to read or change their limits.
    pub fn nodes_mut(&mut self) -> &mut SourceCache<NodeKey, Geometry> {
        &mut self.nodes
    }
    /// An image of the view drawn in full, at any size: the frame alone, or
    /// with the legend, scale bar and orientation axes drawn in. Elements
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
            ..RenderSettings::new(self.background, self.options.eye_dome)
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
        Overlays {
            legend: self.scene.legend().filter(|_| wanted("legend")),
            scale_bar: bar
                .reading()
                .filter(|_| wanted("scale_bar"))
                .map(|(pixels, label)| (pixels, label.to_string())),
            axes: wanted("gizmo").then(|| (self.camera, overlay::axis_colors().map(rgb))),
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
        }
    }

    fn size(&self) -> DVec2 {
        self.extent
            .map_or(DVec2::ONE, |extent| extent.logical.as_dvec2())
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    /// Runs `action` through the controller; a view command eases to its
    /// view unless motion is reduced, and the next one starts from there.
    fn navigate(&mut self, action: &Action, cx: &mut Context<Self>) {
        let queries = Queries {
            shown: self.shown.as_ref(),
            extent: self.extent,
            scene: &self.scene,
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
        more
    }

    /// The scene a frame draws: the application's, with the grid on top.
    fn drawn_scene(&mut self, camera: &Camera, size: DVec2) -> Arc<Scene> {
        let Some(grid) = self.options.grid else {
            return self.scene.clone();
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
        for layer in layers {
            scene.push(layer);
        }
        Arc::new(scene)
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
        self.load(&list.wanted, cx);
        self.list(&list.listing, cx);
        let settings = RenderSettings {
            upload_bytes: budgets.upload_bytes,
            memory_bytes: self.options.gpu_memory_bytes,
            ..RenderSettings::new(self.background, self.options.eye_dome)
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
            cx.spawn(async move |this, cx| {
                let children = job.await.unwrap_or_default();
                this.update(cx, |this, cx| {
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
            let Some(Content::Source { source, .. }) = layer.map(|layer| &layer.content) else {
                self.nodes
                    .finish(&load.key, Err("no such layer".into()), now);
                continue;
            };
            let job = source.load(load.key.node, cx.background_executor());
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
        let partial = self.shown.as_ref().is_some_and(|shown| {
            let (plan, points) = (&shown.stats.plan, &shown.stats.plan.points);
            plan.deferred_cost > 0. || points.planned < points.elements || shown.stats.waiting > 0
        });
        if current && !rested && self.job.is_none() && self.reading == 0 && partial {
            self.refine = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(REFINE_DELAY).await;
                this.update(cx, |this, cx| {
                    if this.job.is_none() && this.reading < IN_FLIGHT {
                        this.start(true, cx);
                    }
                })
                .ok();
            }));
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
        self.tool_cx.camera = self.camera;
        self.tool_cx.size = self.size();
        self.tool_cx.hover = self.hover;
        let event = ToolEvent {
            world: input.position().and_then(|at| self.queries().point_at(at)),
            input: input.clone(),
            time: self.clock.elapsed().as_secs_f64(),
        };
        let flow = self.tools.dispatch(&event, &mut self.tool_cx);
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
                if let Some(pick) = self.queries().pick(action.position) {
                    cx.emit(ViewportEvent::Picked(pick));
                }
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
                let carried = Action {
                    phase: Phase::Update,
                    ..action.clone()
                };
                self.glide = Some((now, carried));
                cx.notify();
            }
            _ => {}
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let command = self.preset.keymap.iter().find_map(|(id, keys)| {
            keys.iter()
                .any(|keys| same_stroke(keys, &event.keystroke))
                .then(|| id.to_owned())
        });
        if let Some(id) = command
            && self.run_command(&id, cx)
        {
            cx.stop_propagation();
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
    fn units_per_pixel(&self) -> Option<f64> {
        let size = self.size();
        let queries = self.queries();
        let middle = queries
            .point_at(size / 2.)
            .or_else(|| queries.bounds().map(|[low, high]| (low + high) / 2.))?;
        let depth = self.camera.depth(middle);
        (depth > 0. || self.camera.projection == Projection::Orthographic)
            .then(|| self.camera.pixels_per_unit(depth, size).recip())
    }
    fn quality(&self) -> Quality {
        self.quality.clone()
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
                overlay::scale_bar(ScaleBar::new(self.units_per_pixel()).unit(self.options.unit))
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
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| this.handle(event.into(), cx)))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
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
            .children(shown.filter(|_| self.options.gizmo).map(|_| {
                let labels = self.options.axis_labels;
                let labels = labels.map_or_else(cube_labels, |l| l.map(SharedString::from));
                cube::view_cube(cx.entity(), &self.camera, labels, self.cube)
            }))
            .children(pivot)
            .children(
                shown
                    .filter(|_| self.options.legend)
                    .and_then(|shown| shown.scene.legend())
                    .map(|legend| overlay::legend(&legend)),
            )
            .children(
                shown
                    .filter(|_| self.options.stats)
                    .map(|shown| overlay::stats(&shown.stats)),
            )
            .children(scale_bar)
            .children(zoom)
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
        let badge = match view.backend() {
            Some(RenderBackend::Cpu(reason)) if view.options.backend_badge => {
                Some(overlay::cpu_badge(*reason))
            }
            _ => None,
        };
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
            element: Element::Point(14 * 21 + 13),
            id: None,
            position: corner,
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
    fn keys_motion_bookmarks_and_the_grid_reach_the_camera(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        view.update(cx, |view, cx| {
            let saved = view.bookmark("start");
            let layer = view.scene().layers()[1].id;

            let mut game = presets3d::game();
            game.nav.transition_ms = 0.;
            view.set_preset(game);
            let before = *view.camera();
            let key = |down| match down {
                true => ViewInput::KeyDown {
                    key: "w".into(),
                    modifiers: graphite_ui_view::Modifiers::NONE,
                },
                false => ViewInput::KeyUp { key: "w".into() },
            };
            view.handle(key(true), cx);
            let now = view.now();
            assert!(view.animate(now, false, cx) && view.animate(now + 0.5, false, cx));
            let ahead = (view.camera().eye - before.eye).dot(before.forward());
            assert!(ahead > 0., "W walks forward");
            view.handle(key(false), cx);
            assert!(!view.animate(now + 1., false, cx), "and stops on release");

            view.set_preset(presets3d::cad());
            let turned = *view.camera();
            view.motion(MotionInput::Axes([0., 0., 0., 0., 40., 0.]), cx);
            assert_ne!(
                view.camera().orientation,
                turned.orientation,
                "a twist orbits"
            );

            view.update_scene(cx, |scene| scene.get_mut(layer).unwrap().visible = false);
            view.apply_bookmark(&saved, cx);
            view.animate(view.now() + 1., false, cx);
            assert_eq!(*view.camera(), saved.camera);
            assert!(view.scene().get(layer).unwrap().visible);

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
