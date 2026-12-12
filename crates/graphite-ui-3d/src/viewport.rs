//! The viewport entity: it owns the camera, routes input through its tools
//! and bindings to a camera controller, keeps renders in flight off the UI
//! thread and shows the latest frame.
use crate::backend::AutoRenderer;
use crate::bookmark::Bookmark;
use crate::camera::{Camera, Projection, StandardView, turntable};
use crate::cube::CubeState;
use crate::grid::Grid;
use crate::lines::LineSet;
use crate::measure::Measurement;
use crate::nav::{MOVES, Overlay, Space3d, ToolContext, actions3d, presets3d};
use crate::overlay;
use crate::plan::{DrawList, NodeKey, NodeLookup, Planner};
use crate::render::{
    Antialias, Cancel, EyeDome, FrameStats, Highlight, Lighting, Picks, RenderRequest,
    RenderSettings, Renderer,
};
use crate::scene::{LayerId, Rgb, Scene};
use crate::section::Section;
use crate::selection::{Occlusion, Region, SelectGranularity, SelectionSet, select_region};
use crate::snapping::{ElementSnap, PrioritySnap};
use crate::solid::{Cap, Caps};
use crate::source::{Geometry, NodeId, SourceNode};
use glam::{DVec2, DVec3, Vec2};
use graphite_ui::gpui_kit::{
    App, Context, EventEmitter, FocusHandle, Focusable, Hsla, Keystroke, OperatingSystem, Pixels,
    Point, RenderImage, Rgba, SharedString, Task, point, px,
};
use graphite_ui::strings::Text;
use graphite_ui::theme::palette;
use graphite_ui_view::{
    Action, BudgetPolicy, CachePolicy, CameraController, CancelStep, Capabilities, Clock,
    Containment, DefaultClassifier, DeviceClassifier, Flow, FrameHook, GpuPreference, Inertia,
    InputPreset, InputRouter, PacedBudget, Pacer, Phase, PlanMode, Quality, RenderBackend,
    SelectOp, Snap, SnapKind, Snapping, SourceCache, Tool, ToolEvent, ToolStack, Transition,
    ViewInfo, ViewInput, ViewQueries, actions, easing,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
mod capture;
mod element;
mod frame;
mod input;
mod queries;
#[cfg(test)]
mod tests;
pub use self::element::ViewportPane;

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
