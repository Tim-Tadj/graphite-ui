//! The canvas entity: layers, view and input; it plans frames, keeps tiles
//! rasterising off the UI thread and paints tiles, native layers, labels
//! and the interactive layer.
use crate::commands::{ids, presets};
use crate::drawing::{Drawing, Painter};
use crate::edit::{Decorations, EditKind, EditRequest};
use crate::geom::WorldRect;
use crate::item::{HandleCursor, Item, ItemId, Part};
use crate::layer::{
    CanvasLayer, DrawQuery, DrawSink, ItemOp, LayerCache, LayerId, LayerProps, LoadCx, Placement,
    Wake,
};
use crate::native::{self, Batch, Painting};
use crate::paint::{Length, Paint, ShapeStyle, Stroke, Token};
use crate::plan::{Band, CanvasStats, Frame, LayerEntry, Plan, PlanInput, RasterPose, plan};
use crate::raster::{RasterJob, RasterLayer, Rasterizer, TilePixels};
use crate::ruler::RulerAxis;
use crate::segments::{Placed, SegmentIndex};
use crate::state::{CanvasEvent, CanvasState, ItemKey, Pick, Space2d, ViewConstraint, ViewLimits};
use crate::text_edit::editor_box;
use crate::tiles::{Revisions, TileGrid, TileKey};
use crate::tools::{PanTool, PointTool, SelectTool, ZoomTool, box_overlay};
use glam::{DAffine2, DVec2, IVec2};
use graphite_ui::Selection;
use graphite_ui::gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState};
use graphite_ui::gpui_kit::{
    AnyElement, App, AppContext, Bounds, BoxShadow, ContentMask, Context, Corners, CursorStyle,
    DispatchPhase, Entity, EventEmitter, FocusHandle, Focusable, Hitbox, HitboxBehavior,
    InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PinchEvent, Pixels, Point, Render,
    RenderImage, RenderOnce, ScrollEvent, SharedString, Styled, Subscription, Task, TextRun,
    ViewElement, Window, canvas, div, fill as gpui_fill, point, px, size,
};
use graphite_ui::strings::Text;
use graphite_ui::theme::{self, Palette, palette};
use graphite_ui::{CommandState, Commands, Edit, RunCommand, UndoStack};
use graphite_ui_view::{
    Action, CachePolicy, CameraController, Cancel, CancelStep, Clock, DefaultClassifier,
    DeviceClassifier, Flow, FrameHook, Inertia, InputPreset, InputRouter, Job, Load, LoadStatus,
    LodPolicy, Pacer, PacerOptions, PanZoom2d, Phase, Quality, QualityBadge, RenderBackend,
    ScaleBar, SelectGesture, SelectOp, SnapProvider, SnapshotOptions, SourceCache, StatsOverlay,
    Tool, ToolEvent, ToolStack, Transition, View2d, ViewInfo, ViewInput, ZoomControl, actions,
    easing, run_hooks,
};
use image::RgbaImage;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// World pixels drawn around each tile so strokes and text that overhang an
/// item's bounds are not cut at tile edges.
const TILE_OVERHANG: f64 = 64.;
/// While zooming, tiles of the last scale are stretched up to this ratio
/// before new ones are drawn.
const STRETCH_LIMIT: f64 = 2.;
/// Device pixels of the whole-view preview drawn while the view turns.
const PREVIEW_PIXELS: f64 = (1 << 20) as f64;
/// The logical size of the canvas's own minimap.
const MINIMAP: (f32, f32) = (200., 130.);
/// What one live raster of the whole view may take, for 60 frames a second.
const FRAME_MS: f64 = 16.;
/// A live zoom may defer at most this share of the view's items; beyond
/// it, tiles are stretched instead.
const MOST_DEFERRED: f64 = 0.75;
/// What a live raster may take of a frame on the UI thread, to gather its
/// drawings and to hand its image to GPUI; a view of more items or pixels
/// than that allows stretches its tiles.
const LIVE_UI_MS: f64 = 2.;
/// The most areas, and drawings in one, drawn again over stale tiles;
/// past either, what a change took away stays until its tiles are redrawn.
const MOST_PATCHES: usize = 8;
const MOST_PATCHED: usize = 512;
/// What one frame may spend gathering the drawings of new tiles, and again
/// handing finished tiles to GPUI, as a share of the display's frame and
/// within limits; the rest wait for the next frame.
const PACED_SHARE: f64 = 0.2;
const PACED_MS: (f64, f64) = (1.5, 4.);
/// Once the view has been still this many seconds, a frame may spend at
/// least `RESTING_MS` on each: no motion stutters, and a slow display's
/// frames would otherwise leave the view blurred for many of them.
const MOVED_S: f64 = 0.05;
const RESTING_MS: f64 = 8.;

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct CanvasOptions {
    /// Device pixels per tile side.
    pub tile_size: u32,
    pub lod: LodPolicy,
    /// Tile memory and loads in flight.
    pub cache: CachePolicy,
    /// Labels are hidden while the view's scale is below this.
    pub label_min_scale: f64,
    /// How long the view stays still before tiles are drawn at its exact scale.
    pub rest_ms: f64,
    pub background: Paint,
    pub stats: bool,
    /// A warning badge while the picture is lastingly reduced, such as
    /// while tiles are rasterised on the CPU.
    pub backend_badge: bool,
    /// Zoom out, in and fit buttons with the zoom, top right.
    pub zoom_control: bool,
    /// A scale bar of world units, bottom left; the string is its unit.
    pub scale_bar: Option<SharedString>,
    /// A [`Minimap`](crate::Minimap), bottom right above the statistics.
    pub minimap: bool,
    /// Moves, handle drags and resizes change layers that take
    /// transactions; off, they are only reported for the application to make.
    pub apply_edits: bool,
    /// Whether a zoom draws the whole view again each frame instead of
    /// stretching tiles: `None` does while the GPU and the UI thread keep up.
    pub live_zoom: Option<bool>,
    /// `VelloGpu` where a hardware adapter allows (`Auto`, which the
    /// environment's `GRAPHITE_CANVAS_RASTERIZER` may override), or either
    /// rasteriser forced.
    #[cfg(feature = "raster-gpu")]
    pub rasterizer: graphite_ui_view::GpuPreference,
}

impl Default for CanvasOptions {
    fn default() -> Self {
        let mut lod = LodPolicy::default();
        lod.max_labels = 1000;
        lod.legibility_pixels = 4.;
        let mut cache = CachePolicy::default();
        cache.budget_bytes = 256 << 20;
        cache.max_in_flight =
            std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 16));
        Self {
            tile_size: 512,
            lod,
            cache,
            label_min_scale: 0.,
            rest_ms: 150.,
            background: Paint::Token(Token::Background),
            stats: false,
            backend_badge: true,
            zoom_control: false,
            scale_bar: None,
            minimap: false,
            apply_edits: true,
            live_zoom: None,
            #[cfg(feature = "raster-gpu")]
            rasterizer: graphite_ui_view::GpuPreference::Auto,
        }
    }
}

impl CanvasOptions {
    pub fn tile_size(mut self, pixels: u32) -> Self {
        self.tile_size = pixels.clamp(64, 4096);
        self
    }
    pub fn lod(mut self, lod: LodPolicy) -> Self {
        self.lod = lod;
        self
    }
    pub fn stats(mut self, stats: bool) -> Self {
        self.stats = stats;
        self
    }
    pub fn zoom_control(mut self, shown: bool) -> Self {
        self.zoom_control = shown;
        self
    }
    /// Shows a scale bar labelled with `unit`, such as `mm`.
    pub fn scale_bar(mut self, unit: impl Into<SharedString>) -> Self {
        self.scale_bar = Some(unit.into());
        self
    }
    pub fn minimap(mut self, shown: bool) -> Self {
        self.minimap = shown;
        self
    }
    pub fn background(mut self, paint: impl Into<Paint>) -> Self {
        self.background = paint.into();
        self
    }
    pub fn live_zoom(mut self, live: bool) -> Self {
        self.live_zoom = Some(live);
        self
    }
    pub fn apply_edits(mut self, apply: bool) -> Self {
        self.apply_edits = apply;
        self
    }
    #[cfg(feature = "raster-gpu")]
    pub fn rasterizer(mut self, preference: graphite_ui_view::GpuPreference) -> Self {
        self.rasterizer = preference;
        self
    }
}

/// Keeps a canvas repainting as the pointer moves; see
/// [`CanvasView::watch_pointer`].
#[derive(Clone)]
pub struct PointerWatch {
    _held: Rc<()>,
}

/// One applied change to a layer and its inverse, as history keeps it.
type Steps = Rc<Vec<(LayerId, Vec<ItemOp>)>>;

/// What went into a tile or preview, summed over those on screen for
/// [`CanvasStats`].
#[derive(Clone, Copy, Debug, Default)]
struct Counts {
    drawn: usize,
    dropped: usize,
    simplified: usize,
    thinned: usize,
}

impl std::ops::AddAssign for Counts {
    fn add_assign(&mut self, other: Self) {
        self.drawn += other.drawn;
        self.dropped += other.dropped;
        self.simplified += other.simplified;
        self.thinned += other.thinned;
    }
}

/// A loaded tile: its image, or nothing when the tile is empty.
struct TileImage {
    image: Option<Arc<RenderImage>>,
    counts: Counts,
}

/// A tile the rasteriser finished, kept out of the cache until a frame has
/// the time to hand its image to GPUI.
struct Finished {
    key: TileKey,
    pixels: TilePixels,
    counts: Counts,
}

/// A tile set drawn whole for one view, shown while the view turns.
struct Preview {
    view: View2d,
    size: DVec2,
    /// The newest change it holds.
    revision: u64,
    /// Its device pixels while not yet painted: the first paint hands
    /// the image to GPUI.
    fresh: Option<f64>,
    image: Option<Arc<RenderImage>>,
    counts: Counts,
}

/// An item just added or changed, drawn over the tiles until they hold it.
struct Bridge {
    key: ItemKey,
    drawing: Arc<Drawing>,
    bounds: WorldRect,
    /// The change that the tiles under it must have been drawn at.
    revision: u64,
}

/// Where a change took something out of the tiles, drawn again from the
/// layers until the tiles are, so that what was removed leaves at once.
struct Patch {
    /// The layer that changed; `None` for every tile set.
    layer: Option<LayerId>,
    area: WorldRect,
    revision: u64,
}

/// A second planned view of the same layers, sharing the tile cache: the
/// whole extent at a minimap's size.
struct Overview {
    size: DVec2,
    view: View2d,
    plan: Option<Plan>,
}

/// A native drawing GPUI cannot draw, rasterised for one placement.
struct Sprite {
    /// Held so that its address, the key, is not reused.
    _drawing: Arc<Drawing>,
    /// Logical pixels within the canvas.
    rect: WorldRect,
    image: Arc<RenderImage>,
    used: bool,
}

type SpriteKey = (usize, [u64; 6], u32);

pub struct CanvasView {
    state: CanvasState,
    tools: ToolStack<Space2d>,
    preset: InputPreset,
    router: InputRouter,
    classifier: Box<dyn DeviceClassifier>,
    controller: Box<dyn CameraController<Space2d>>,
    constraint: Box<dyn ViewConstraint>,
    rasterizer: Arc<dyn Rasterizer>,
    backend: Option<RenderBackend>,
    options: CanvasOptions,
    focus: FocusHandle,
    next_layer: u32,
    tiles: SourceCache<TileKey, TileImage>,
    /// The newest tile loaded at each place, shown while a newer one draws.
    latest: HashMap<(u32, [u64; 4], IVec2), TileKey>,
    /// Images given to GPUI, so evicted ones leave its atlas.
    painted: HashMap<TileKey, Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    /// Loads the cache handed out whose drawings are not gathered yet.
    queued: VecDeque<Load<TileKey>>,
    finished: VecDeque<Finished>,
    /// The display's frame interval, which paced work is a share of.
    refresh: Option<Duration>,
    /// The view as last prepared, and when it last changed, in seconds.
    moved: (View2d, f64),
    /// Milliseconds GPUI takes to take in the pixels of one new tile,
    /// smoothed; and this frame's milliseconds and tiles' worth of them.
    upload_ms: (f64, f64, f64),
    revisions: Revisions,
    raster: RasterPose,
    rest: Option<Task<()>>,
    /// Draws again when a failed source load is due to be retried.
    retry: Option<(f64, Task<()>)>,
    previews: HashMap<u32, Preview>,
    previewing: HashSet<u32>,
    /// The tiles each tile set last showed whole, stretched under a new
    /// scale's tiles until those are all drawn.
    shown: HashMap<u32, (TileGrid, Vec<TileKey>)>,
    bridges: Vec<Bridge>,
    patches: Vec<Patch>,
    sprites: HashMap<SpriteKey, Sprite>,
    /// Images of native layers given to GPUI, and whether this frame showed them.
    images: HashMap<u64, (Arc<RenderImage>, bool)>,
    inertia: Inertia,
    /// The time of the last glide step, while the view glides.
    glide: Option<f64>,
    plan: Option<Plan>,
    pixel: f64,
    palette: Palette,
    fit_pending: bool,
    started: Instant,
    transition: Option<Transition<View2d>>,
    stats: CanvasStats,
    history: Option<Entity<UndoStack>>,
    _provide: Subscription,
    /// The view when a bound drag began, restored if it is cancelled.
    gesture_view: Option<View2d>,
    /// Where a bound zoom-rectangle or marquee drag began, in pixels.
    box_start: Option<DVec2>,
    quality: Quality,
    raster_times: (f64, usize),
    /// Milliseconds this frame took on the UI thread before its paint.
    frame_work: f64,
    /// Learns how many items a whole-view raster draws per millisecond.
    pacer: Pacer,
    /// Items in view at the last whole-view raster, and how many of them
    /// it left out to fit the frame.
    view_items: (usize, usize),
    /// Milliseconds the UI thread took per item to gather the last whole-view raster.
    gather_rate: f64,
    /// Milliseconds per device pixel the last new whole-view image took to paint.
    upload_rate: f64,
    minimap: Option<Entity<crate::Minimap>>,
    pointer: Option<DVec2>,
    /// Shared with each [`PointerWatch`]; pointer moves repaint only while one is held.
    pointer_watch: Rc<()>,
    /// A guide being dragged off a ruler: across that ruler's axis, through a world point.
    guide: Option<(RulerAxis, DVec2)>,
    /// Planned while a [`Minimap`](crate::Minimap) shows the canvas.
    overview: Option<Overview>,
    /// The canvas's top left in the window when last painted.
    window_origin: DVec2,
    /// Buttons held down over the canvas, whoever handled the press.
    pressed: usize,
    /// The application's pointer, shown where no tool sets one.
    cursor: Option<HandleCursor>,
    /// The in-place text editor, made at its first use.
    editor: Option<(Entity<InputState>, Subscription)>,
    /// The editor was opened and takes its text and focus at the next render.
    editor_fresh: bool,
    /// The editor closed; focus returns to the canvas if it held it.
    refocus: bool,
    hooks: Vec<Box<dyn FrameHook<Space2d>>>,
    clock: Clock,
    /// When hooks last ran while asking for frames.
    hooked: Option<f64>,
    /// Given to layers, whose own threads ask for a frame through it.
    wake: Wake,
    _woken: Task<()>,
}

impl EventEmitter<CanvasEvent> for CanvasView {}

impl Focusable for CanvasView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl CanvasView {
    /// An empty canvas with the standard preset, the select tool and
    /// `VelloCpu`; it fits its content once it has a size.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for image in this
                .retired
                .drain(..)
                .chain(this.painted.drain().map(|(_, image)| image))
                .chain(this.images.drain().map(|(_, (image, _))| image))
            {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let options = CanvasOptions::default();
        let preset = presets::default();
        let mut state = CanvasState {
            containment: preset.containment,
            bindings: preset.bindings.clone(),
            nudge: (preset.nudge, preset.nudge_far),
            ..CanvasState::default()
        };
        let tools = ToolStack::new(Box::new(SelectTool::new()));
        state.dirty = false;
        let wake = Wake::default();
        let asked = wake.clone();
        let woken = cx.spawn(async move |this, cx| {
            loop {
                asked.asked().await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let focus = cx.focus_handle();
        let weak = cx.weak_entity();
        let provide = Commands::provide(&focus, cx, move |id, _, cx| {
            weak.upgrade()?.read(cx).command_state(id, cx)
        });
        Self {
            state,
            tools,
            controller: Box::new(PanZoom2d::new(preset.nav)),
            preset,
            router: InputRouter::new(),
            classifier: Box::new(DefaultClassifier),
            constraint: Box::new(ViewLimits::default()),
            rasterizer: default_rasterizer(),
            backend: None,
            tiles: SourceCache::new(options.cache),
            options,
            focus,
            next_layer: 0,
            latest: HashMap::new(),
            painted: HashMap::new(),
            retired: Vec::new(),
            queued: VecDeque::new(),
            finished: VecDeque::new(),
            refresh: None,
            moved: (View2d::default(), 0.),
            upload_ms: (0.5, 0., 0.),
            revisions: Revisions::default(),
            raster: RasterPose::of(&View2d::default()),
            rest: None,
            retry: None,
            previews: HashMap::new(),
            previewing: HashSet::new(),
            shown: HashMap::new(),
            bridges: Vec::new(),
            patches: Vec::new(),
            gather_rate: 0.,
            upload_rate: 0.,
            sprites: HashMap::new(),
            images: HashMap::new(),
            inertia: Inertia::default(),
            glide: None,
            plan: None,
            pixel: 1.,
            palette: palette(),
            fit_pending: true,
            started: Instant::now(),
            transition: None,
            stats: CanvasStats::default(),
            history: None,
            _provide: provide,
            gesture_view: None,
            box_start: None,
            quality: Quality::default(),
            raster_times: (0., 0),
            frame_work: 0.,
            pacer: Pacer::new(cautious_pacer()),
            view_items: (0, 0),
            minimap: None,
            pointer: None,
            pointer_watch: Rc::new(()),
            guide: None,
            overview: None,
            window_origin: DVec2::ZERO,
            pressed: 0,
            cursor: None,
            editor: None,
            editor_fresh: false,
            refocus: false,
            hooks: Vec::new(),
            clock: Clock::default(),
            hooked: None,
            wake,
            _woken: woken,
        }
    }

    /// Adds a layer above the others.
    pub fn with_layer(mut self, props: LayerProps, layer: impl CanvasLayer) -> Self {
        self.push_layer(props, Box::new(layer));
        self
    }
    pub fn with_options(mut self, options: CanvasOptions) -> Self {
        self.tiles.set_policy(options.cache);
        let before = std::mem::replace(&mut self.options, options);
        self.follow_preference(&before);
        self
    }
    pub fn with_view(mut self, view: View2d) -> Self {
        self.state.view = view;
        self.raster = RasterPose::of(&view);
        self.fit_pending = false;
        self
    }
    pub fn with_preset(mut self, preset: InputPreset) -> Self {
        self.set_preset(preset);
        self
    }
    pub fn with_rasterizer(mut self, rasterizer: Arc<dyn Rasterizer>) -> Self {
        self.rasterizer = rasterizer;
        self.reset_tiles();
        self
    }
    /// Records applied edits in `history` as undoable steps, one per gesture.
    pub fn with_history(mut self, history: Entity<UndoStack>) -> Self {
        self.history = Some(history);
        self
    }
    pub fn set_history(&mut self, history: Option<Entity<UndoStack>>) {
        self.history = history;
    }
    pub fn history(&self) -> Option<&Entity<UndoStack>> {
        self.history.as_ref()
    }

    pub fn add_layer(
        &mut self,
        props: LayerProps,
        layer: impl CanvasLayer,
        cx: &mut Context<Self>,
    ) -> LayerId {
        let id = self.push_layer(props, Box::new(layer));
        self.invalidate(cx);
        id
    }
    pub fn remove_layer(&mut self, id: LayerId, cx: &mut Context<Self>) -> bool {
        let before = self.state.layers.len();
        self.state.layers.retain(|l| l.id != id);
        self.state.selection.retain(|(layer, _)| *layer != id);
        self.invalidate(cx);
        before != self.state.layers.len()
    }
    pub fn layers(&self) -> &[LayerEntry] {
        &self.state.layers
    }
    pub fn layer_props(&self, id: LayerId) -> Option<&LayerProps> {
        self.state.layer(id).map(|l| &l.props)
    }
    pub fn set_layer_props(&mut self, id: LayerId, props: LayerProps, cx: &mut Context<Self>) {
        if let Some(entry) = self.state.layers.iter_mut().find(|l| l.id == id) {
            entry.props = props;
            self.invalidate(cx);
        }
    }
    /// Runs `hook` before each plan; the canvas repaints on its own only
    /// while a hook asks for another frame.
    pub fn add_frame_hook(
        &mut self,
        hook: impl FrameHook<Space2d> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.hooks.push(Box::new(hook));
        cx.notify();
    }
    /// The playback time hooks read.
    pub fn clock(&self) -> &Clock {
        &self.clock
    }
    pub fn update_clock(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Clock)) {
        edit(&mut self.clock);
        cx.notify();
    }
    /// A layer as its own type, to read.
    pub fn layer<T: CanvasLayer>(&self, id: LayerId) -> Option<&T> {
        let entry = self.state.layer(id)?;
        (entry.layer.as_ref() as &dyn std::any::Any).downcast_ref()
    }
    /// Changes a layer as its own type; only the tiles its changes touch are redrawn.
    pub fn update_layer<T: CanvasLayer, R>(
        &mut self,
        id: LayerId,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let entry = self.state.layers.iter_mut().find(|l| l.id == id)?;
        let layer = (entry.layer.as_mut() as &mut dyn std::any::Any).downcast_mut::<T>()?;
        let result = edit(layer);
        self.collect_changes();
        self.plan = None;
        cx.notify();
        Some(result)
    }

    pub fn view(&self) -> &View2d {
        &self.state.view
    }
    pub fn set_view(&mut self, view: View2d, cx: &mut Context<Self>) {
        self.transition = None;
        self.fit_pending = false;
        self.apply_view(view, cx);
    }
    /// Eases to `view` over the preset's transition time, or jumps there
    /// while motion is reduced.
    pub fn zoom_to(&mut self, view: View2d, cx: &mut Context<Self>) {
        self.fit_pending = false;
        if graphite_ui::motion::reduced(cx) {
            self.transition = None;
            self.apply_view(view, cx);
            return;
        }
        let now = self.now();
        let ms = self.preset.nav.transition_ms;
        self.transition = Some(Transition::new(
            self.state.view,
            view,
            now,
            ms,
            easing::ease_in_out_cubic,
        ));
        cx.notify();
    }
    /// Shows `rect` whole.
    pub fn fit_rect(&mut self, rect: WorldRect, cx: &mut Context<Self>) {
        if rect.is_empty() {
            return;
        }
        let mut view = self.state.view;
        view.fit([rect.min, rect.max], self.state.size, &self.preset.nav);
        self.zoom_to(view, cx);
    }
    /// Shows every visible layer whole.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.fit_rect(self.state.bounds(), cx);
    }
    /// Shows the given items whole.
    pub fn fit_items(&mut self, items: &[ItemKey], cx: &mut Context<Self>) {
        let rect = items
            .iter()
            .filter_map(|key| self.state.item_bounds(*key))
            .fold(WorldRect::EMPTY, WorldRect::union);
        self.fit_rect(rect, cx);
    }
    pub fn world_to_screen(&self, world: DVec2) -> DVec2 {
        self.state.to_screen(world)
    }
    pub fn screen_to_world(&self, screen: DVec2) -> DVec2 {
        self.state.to_world(screen)
    }
    /// An image of the canvas through its rasteriser, off the UI thread: the
    /// view, or `options.region` of it, fitted into `options.size` logical
    /// pixels times `options.scale`. Every visible layer is drawn with its
    /// text; the selection and tool overlays are not, and content still
    /// loading is drawn as it stands.
    pub fn snapshot(&self, options: &SnapshotOptions, cx: &App) -> Job<RgbaImage> {
        let size = self.state.size;
        let [left, top, w, h] = options.region.unwrap_or([0., 0., size.x, size.y]);
        let frame = DVec2::new(w, h).max(DVec2::ONE);
        let logical = options
            .size
            .map_or(frame, |(w, h)| DVec2::new(w.into(), h.into()));
        let scale = options.scale.max(0.01);
        let fit = (logical / frame).min_element() * scale;
        let to_pixels = DAffine2::from_scale(DVec2::splat(fit))
            * DAffine2::from_translation(-DVec2::new(left, top))
            * view_transform(&self.state.view, size);
        let device = (logical * scale).round().max(DVec2::ONE);
        let to_world = to_pixels.inverse();
        let corners = [DVec2::ZERO, device.with_y(0.), device, device.with_x(0.)]
            .map(|c| to_world.transform_point2(c));
        let region = WorldRect::from_points(corners);
        let mut layers = Vec::new();
        if !options.transparent {
            let mut painter = Painter::new();
            let fill = crate::paint::ShapeStyle::filled(self.options.background);
            painter.polygon(&corners, &fill);
            layers.push(RasterLayer {
                opacity: 1.,
                drawings: vec![Arc::new(painter.finish())],
            });
        }
        for entry in self.state.layers.iter().filter(|e| e.props.visible) {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region,
                pixels_per_unit: fit / scale * self.state.view.scale,
                lod: &self.options.lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
            };
            entry.layer.draw(&query, &mut sink);
            layers.push(RasterLayer {
                opacity: entry.props.opacity,
                drawings: sink.drawings,
            });
        }
        let job = RasterJob {
            width: device.x as u32,
            height: device.y as u32,
            to_pixels,
            pixel: scale,
            turn: self.state.view.screen_turn(),
            layers,
            palette: self.palette,
            family: theme::ui_family(),
            native_text: false,
            legibility: self.options.lod.legibility_pixels,
            min_dash: self.options.lod.min_dash_pixels,
        };
        let rasterizer = self.rasterizer.clone();
        Job::spawn(cx.background_executor(), move |context| {
            let pixels = rasterizer.rasterize(&job, &context.cancel)?;
            let mut rgba = pixels.bgra;
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            RgbaImage::from_raw(pixels.width, pixels.height, rgba)
        })
    }
    /// The pointer shown over the canvas where no tool or handle sets one:
    /// a hand over a link, an I-beam over text; `None` for the usual arrow.
    pub fn set_cursor(&mut self, cursor: Option<HandleCursor>, cx: &mut Context<Self>) {
        if self.cursor != cursor {
            self.cursor = cursor;
            cx.notify();
        }
    }
    /// The pointer the canvas shows: a tool's or a handle's, else the one
    /// `set_cursor` gave; `None` for the usual arrow.
    pub fn cursor(&self) -> Option<HandleCursor> {
        self.state.cursor.or(self.cursor)
    }
    /// The pointer's last position over the canvas, relative to its top left.
    pub fn pointer(&self) -> Option<DVec2> {
        self.pointer
    }
    /// Shows where a guide dragged off an `axis` ruler would go, through
    /// `world`; `None` hides it.
    pub fn preview_guide(&mut self, guide: Option<(RulerAxis, DVec2)>, cx: &mut Context<Self>) {
        if self.guide != guide {
            self.guide = guide;
            cx.notify();
        }
    }
    /// The guide being dragged off a ruler, if any.
    pub fn guide_preview(&self) -> Option<(RulerAxis, DVec2)> {
        self.guide
    }
    /// While the watch is held, a pointer move notifies the canvas's
    /// observers, as a ruler's marker needs; otherwise it repaints nothing.
    pub fn watch_pointer(&self) -> PointerWatch {
        PointerWatch {
            _held: self.pointer_watch.clone(),
        }
    }
    /// The canvas's top left in the window, in logical pixels, as last
    /// painted, so that controls beside it can map their pointer onto it.
    pub fn window_origin(&self) -> DVec2 {
        self.window_origin
    }
    /// The item under a point of the canvas, relative to its top left.
    pub fn pick(&self, screen: DVec2) -> Option<Pick> {
        self.state.pick(screen)
    }
    pub fn selection(&self) -> &Selection<ItemKey> {
        &self.state.selection
    }
    pub fn select(&mut self, op: SelectOp, items: &[ItemKey], cx: &mut Context<Self>) {
        self.state.select(op, items);
        self.flush(cx);
    }
    pub fn state(&self) -> &CanvasState {
        &self.state
    }
    /// The tools: replace the default, push modal ones, add always-on ones.
    pub fn tools_mut(&mut self) -> (&mut ToolStack<Space2d>, &mut CanvasState) {
        (&mut self.tools, &mut self.state)
    }
    pub fn preset(&self) -> &InputPreset {
        &self.preset
    }
    pub fn set_preset(&mut self, preset: InputPreset) {
        self.controller = Box::new(PanZoom2d::new(preset.nav));
        self.state.containment = preset.containment;
        self.state.bindings = preset.bindings.clone();
        self.state.nudge = (preset.nudge, preset.nudge_far);
        self.preset = preset;
    }
    /// Snapping: its providers, resolver and switch.
    pub fn snapping_mut(&mut self) -> &mut graphite_ui_view::Snapping<Space2d> {
        &mut self.state.snapping
    }
    pub fn add_snap_provider(&mut self, provider: impl SnapProvider<Space2d> + 'static) {
        self.state.snapping.providers.push(Box::new(provider));
    }
    /// Replaces the overlay of selection, hover and handles.
    pub fn set_decorations(&mut self, decorations: Box<dyn Decorations>, cx: &mut Context<Self>) {
        self.state.decorations = decorations;
        cx.notify();
    }
    pub fn set_controller(&mut self, controller: Box<dyn CameraController<Space2d>>) {
        self.controller = controller;
    }
    pub fn set_constraint(&mut self, constraint: Box<dyn ViewConstraint>) {
        self.constraint = constraint;
    }
    pub fn set_classifier(&mut self, classifier: Box<dyn DeviceClassifier>) {
        self.classifier = classifier;
    }
    pub fn set_rasterizer(&mut self, rasterizer: Arc<dyn Rasterizer>, cx: &mut Context<Self>) {
        self.rasterizer = rasterizer;
        self.reset_tiles();
        self.invalidate(cx);
    }
    /// What rasterised the last tile; `None` before the first.
    pub fn backend(&self) -> Option<&RenderBackend> {
        self.backend.as_ref()
    }
    pub fn rasterizer(&self) -> &Arc<dyn Rasterizer> {
        &self.rasterizer
    }
    pub fn options(&self) -> &CanvasOptions {
        &self.options
    }
    pub fn update_options(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut CanvasOptions),
    ) {
        let before = self.options.clone();
        change(&mut self.options);
        self.tiles.set_policy(self.options.cache);
        self.follow_preference(&before);
        self.reset_tiles();
        self.invalidate(cx);
    }
    pub fn stats(&self) -> CanvasStats {
        self.stats
    }
    /// Runs a command of [`commands`](crate::commands) by id; `false` for
    /// one it does not know. Undo and redo need a window and run through
    /// [`RunCommand`].
    pub fn run_command(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        // A shortcut wins the key before the canvas sees it, so the tool is
        // offered what the command's usual key means to a gesture.
        let key = match id {
            ids::ACTIVATE | ids::EDIT_TEXT => Some("enter"),
            ids::DELETE => Some("backspace"),
            _ => None,
        };
        if key.is_some_and(|key| self.tool_key(key, Default::default(), cx)) {
            return true;
        }
        let size = self.state.size;
        let keys: Vec<ItemKey> = self.state.selection.rows().iter().copied().collect();
        let nudge = |x: f64, y: f64, far: bool| Some((DVec2::new(x, y), far));
        let step = match id {
            ids::NUDGE_LEFT => nudge(-1., 0., false),
            ids::NUDGE_RIGHT => nudge(1., 0., false),
            ids::NUDGE_UP => nudge(0., -1., false),
            ids::NUDGE_DOWN => nudge(0., 1., false),
            ids::NUDGE_LEFT_FAR => nudge(-1., 0., true),
            ids::NUDGE_RIGHT_FAR => nudge(1., 0., true),
            ids::NUDGE_UP_FAR => nudge(0., -1., true),
            ids::NUDGE_DOWN_FAR => nudge(0., 1., true),
            _ => None,
        };
        if let Some((dir, far)) = step {
            let editable = keys.iter().all(|k| self.state.is_editable(*k));
            if keys.is_empty() || !editable {
                return true;
            }
            let by = self.state.nudge_offset(dir, far);
            let request = EditRequest::new(keys, EditKind::Move(by), Text::CanvasNudge.get())
                .merge("canvas.nudge");
            self.state.request_edit(request);
            self.flush(cx);
            return true;
        }
        match id {
            actions::FIT => self.fit(cx),
            ids::TOOL_SELECT => {
                while self.tools.pop(&mut self.state).is_some() {}
                self.flush(cx);
            }
            actions::CANCEL => {
                self.cancel(cx);
            }
            actions::FIT_SELECTION => self.fit_items(&keys, cx),
            actions::TOGGLE_SNAP => {
                self.state.snap_enabled = !self.state.snap_enabled;
                cx.notify();
            }
            ids::SELECT_ALL => {
                let all = self.state.region(
                    WorldRect::new(DVec2::splat(-f64::MAX), DVec2::splat(f64::MAX)),
                    graphite_ui_view::Containment::Touching,
                );
                self.state.select(SelectOp::Replace, &all);
                self.flush(cx);
            }
            ids::DELETE | ids::DUPLICATE if !keys.is_empty() => {
                let kind = if id == ids::DELETE {
                    EditKind::Delete
                } else {
                    EditKind::Duplicate(self.state.nudge_offset(DVec2::ONE, true))
                };
                let label = if id == ids::DELETE {
                    Text::CanvasDelete
                } else {
                    Text::CanvasDuplicate
                };
                self.state
                    .request_edit(EditRequest::new(keys, kind, label.get()));
                self.flush(cx);
            }
            ids::DELETE | ids::DUPLICATE => {}
            ids::NEXT | ids::PREVIOUS => self.traverse(id == ids::NEXT, cx),
            ids::ACTIVATE => {
                if let [key] = keys[..]
                    && let Some(bounds) = self.state.item_bounds(key)
                {
                    let pick = Pick {
                        layer: key.0,
                        item: key.1,
                        part: crate::item::Part::BODY,
                        world: bounds.center(),
                    };
                    self.state.emit(CanvasEvent::Activated(pick));
                    self.flush(cx);
                }
            }
            ids::EDIT_TEXT => self.edit_or_activate(None, cx),
            ids::TOOL_PAN => self.set_tool(Box::new(PanTool::default()), cx),
            ids::TOOL_ZOOM => self.set_tool(Box::new(ZoomTool::default()), cx),
            ids::TOOL_POINT => {
                self.tools
                    .push(Box::new(PointTool::default()), &mut self.state);
                self.flush(cx);
            }
            actions::ZOOM_IN
            | actions::ZOOM_OUT
            | actions::ACTUAL
            | actions::ROTATE_LEFT
            | actions::ROTATE_RIGHT
            | actions::ROTATE_RESET
            | actions::PAN_LEFT
            | actions::PAN_RIGHT
            | actions::PAN_UP
            | actions::PAN_DOWN => {
                let action = Action::new(id.to_owned(), Phase::Once, size / 2.);
                let before = self.state.view;
                self.navigate(&action, cx);
                let after = self.state.view;
                if after != before
                    && !graphite_ui::motion::reduced(cx)
                    && self.preset.nav.transition_ms > 0.
                {
                    // Steps ease like fit does.
                    self.state.view = before;
                    self.zoom_to(after, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Whether the canvas answers `id` now, and whether it is checked.
    pub fn command_state(&self, id: &str, cx: &App) -> Option<CommandState> {
        let selected = !self.state.selection.is_empty();
        let history = self.history.as_ref().map(|h| h.read(cx));
        let state = |enabled| {
            Some(CommandState {
                enabled,
                checked: None,
            })
        };
        match id {
            ids::DELETE
            | ids::DUPLICATE
            | actions::FIT_SELECTION
            | ids::ACTIVATE
            | ids::EDIT_TEXT => state(selected),
            ids::NUDGE_LEFT
            | ids::NUDGE_RIGHT
            | ids::NUDGE_UP
            | ids::NUDGE_DOWN
            | ids::NUDGE_LEFT_FAR
            | ids::NUDGE_RIGHT_FAR
            | ids::NUDGE_UP_FAR
            | ids::NUDGE_DOWN_FAR => state(selected),
            ids::UNDO => state(history.is_some_and(|h| h.can_undo())),
            ids::REDO => state(history.is_some_and(|h| h.can_redo())),
            actions::TOGGLE_SNAP => Some(CommandState {
                enabled: true,
                checked: Some(self.state.snap_enabled),
            }),
            ids::TOOL_SELECT | ids::TOOL_PAN | ids::TOOL_ZOOM | ids::TOOL_POINT => {
                let active = self.tools.active().id();
                let tool = match id {
                    ids::TOOL_SELECT => "canvas.select",
                    ids::TOOL_PAN => "canvas.pan",
                    ids::TOOL_ZOOM => "canvas.zoom",
                    _ => "canvas.point",
                };
                Some(CommandState {
                    enabled: true,
                    checked: Some(active == tool),
                })
            }
            _ => None,
        }
    }

    /// Offers a key to the tools, as Enter ends a path being drawn and
    /// Backspace takes its last point back; `false` when none took it. For
    /// an application whose own shortcut or focus keeps the key from the canvas.
    pub fn tool_key(
        &mut self,
        key: &str,
        modifiers: graphite_ui_view::Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let event = ToolEvent {
            world: None,
            input: ViewInput::KeyDown {
                key: key.to_owned().into(),
                modifiers,
            },
            time: self.now(),
        };
        let taken = self.tools.dispatch(&event, &mut self.state) != Flow::Pass;
        self.flush(cx);
        taken
    }

    /// Makes `tool` the active one over the default.
    pub fn set_tool(&mut self, tool: Box<dyn Tool<Space2d>>, cx: &mut Context<Self>) {
        self.tools.set_tool(tool, &mut self.state);
        self.flush(cx);
    }

    /// One step of `view.cancel`: a drag of the bindings, a glide or the
    /// tool's gesture; then the text editor; then the tool; then the selection.
    pub fn cancel(&mut self, cx: &mut Context<Self>) -> CancelStep {
        let mut bound = false;
        for action in self.router.cancel() {
            bound = true;
            self.navigate(&action, cx);
        }
        if bound || self.glide.is_some() {
            self.glide = None;
            self.inertia.stop();
            self.box_start = None;
            self.state.set_overlay(None);
            if let Some(view) = self.gesture_view.take() {
                self.apply_view(view, cx);
            }
            self.flush(cx);
            return CancelStep::Gesture;
        }
        // Closing the text editor counts as the gesture in progress.
        if self.cancel_text_edit(cx) {
            return CancelStep::Gesture;
        }
        let step = self.tools.cancel(&mut self.state);
        if step == CancelStep::Selection {
            self.state.clear_selection();
        }
        self.flush(cx);
        step
    }

    /// Opens the in-place editor on the text `part` of an item names;
    /// `false` when it names none or its layer is locked.
    pub fn edit_text(&mut self, key: ItemKey, part: Part, cx: &mut Context<Self>) -> bool {
        if !self.state.is_editable(key) {
            return false;
        }
        self.cancel_text_edit(cx);
        if !self.state.open_editor(key, part) {
            return false;
        }
        self.editor_fresh = true;
        self.flush(cx);
        true
    }
    /// The item and part whose text is being edited.
    pub fn text_editing(&self) -> Option<(ItemKey, Part)> {
        let editing = self.state.editing.as_ref()?;
        Some((editing.lifted.key, editing.text.part))
    }
    /// The text in the open editor, if it differs from the text it opened with.
    fn typed(&self, cx: &App) -> Option<SharedString> {
        let editing = self.state.editing.as_ref()?;
        // Until its first render the editor still holds the text of the last edit.
        let (input, _) = self.editor.as_ref().filter(|_| !self.editor_fresh)?;
        Some(input.read(cx).value()).filter(|text| *text != editing.text.text)
    }
    /// Whether the open editor's text differs from the text it opened
    /// with: what a commit would report. `false` while none is open.
    pub fn text_edit_changed(&self, cx: &App) -> bool {
        self.typed(cx).is_some()
    }
    /// Closes the editor and reports a changed text as `CanvasEvent::TextEdited`.
    pub fn commit_text_edit(&mut self, cx: &mut Context<Self>) -> bool {
        let typed = self.typed(cx);
        let Some(editing) = self.state.close_editor() else {
            return false;
        };
        self.refocus = true;
        if let Some(text) = typed {
            self.state.emit(CanvasEvent::TextEdited {
                item: editing.lifted.key,
                part: editing.text.part,
                text,
            });
        }
        self.flush(cx);
        true
    }
    /// Closes the editor and drops what was typed; `false` when none was open.
    pub fn cancel_text_edit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.state.close_editor().is_none() {
            return false;
        }
        self.refocus = true;
        self.flush(cx);
        true
    }

    /// Edits the text of `pick`, or of the one selected item, else activates it.
    fn edit_or_activate(&mut self, pick: Option<Pick>, cx: &mut Context<Self>) {
        let pick = pick.or_else(|| {
            let keys: Vec<ItemKey> = self.state.selection.rows().iter().copied().collect();
            let [key] = keys[..] else {
                return None;
            };
            let bounds = self.state.item_bounds(key)?;
            Some(Pick {
                layer: key.0,
                item: key.1,
                part: Part::BODY,
                world: bounds.center(),
            })
        });
        let Some(pick) = pick else {
            return;
        };
        if !self.edit_text(pick.key(), pick.part, cx) {
            self.state.emit(CanvasEvent::Activated(pick));
        }
    }

    /// Selects the item after or before the selected one in draw order,
    /// across layers, and brings it into view.
    fn traverse(&mut self, forward: bool, cx: &mut Context<Self>) {
        let current = self.state.selection.rows().iter().next_back().copied();
        let order: Vec<LayerId> = self
            .state
            .layers
            .iter()
            .filter(|e| e.props.visible && e.props.pickable && !e.props.locked)
            .map(|e| e.id)
            .collect();
        let order: Vec<LayerId> = if forward {
            order
        } else {
            order.into_iter().rev().collect()
        };
        let start = current.and_then(|c| order.iter().position(|l| *l == c.0));
        let mut found = None;
        for (i, layer) in order.iter().enumerate() {
            let from = match start {
                Some(s) if i < s => continue,
                Some(s) if i == s => current.map(|c| c.1),
                _ => None,
            };
            if let Some(entry) = self.state.layer(*layer)
                && let Some(id) = entry.layer.next_item(from, forward)
            {
                found = Some((*layer, id));
                break;
            }
        }
        let Some(key) = found else {
            return;
        };
        self.state.select(SelectOp::Replace, &[key]);
        if let Some(bounds) = self.state.item_bounds(key)
            && !self.state.visible().contains_rect(&bounds)
        {
            let mut view = self.state.view;
            view.center = bounds.center();
            self.zoom_to(view, cx);
        }
        self.flush(cx);
    }

    /// Applies an edit to the layers that take transactions, records it in
    /// the history and reports it; `false` when nothing changed.
    pub fn apply_edit(&mut self, request: &EditRequest, cx: &mut Context<Self>) -> bool {
        let mut per_layer: Vec<(LayerId, Vec<ItemOp>)> = Vec::new();
        for key in &request.items {
            let Some((item, placement)) = self.state.item(*key) else {
                continue;
            };
            let op = match &request.kind {
                EditKind::Handle { part, to } => {
                    let local = placement.transform.inverse().transform_point2(*to);
                    let Some(reshaped) = item.with_handle(*part, local) else {
                        continue;
                    };
                    ItemOp::set(key.1, reshaped, placement)
                }
                EditKind::Move(_) | EditKind::Scale { .. } => {
                    let Some(transform) = request.transform() else {
                        continue;
                    };
                    let mut placed = placement;
                    placed.transform = transform * placement.transform;
                    ItemOp::set(key.1, item, placed)
                }
                _ => continue,
            };
            match per_layer.iter_mut().find(|(l, _)| *l == key.0) {
                Some((_, ops)) => ops.push(op),
                None => per_layer.push((key.0, vec![op])),
            }
        }
        let mut forward = Vec::new();
        let mut inverse = Vec::new();
        for (layer, ops) in per_layer {
            if let Some(undo) = self.apply_transaction(layer, &ops, cx) {
                forward.push((layer, ops));
                inverse.push((layer, undo));
            }
        }
        if forward.is_empty() {
            return false;
        }
        inverse.reverse();
        self.record(
            request.label.clone(),
            request.merge.clone(),
            forward,
            inverse,
            cx,
        );
        self.state.emit(CanvasEvent::Edited(request.clone()));
        true
    }

    /// Pushes applied transactions and their inverses as one history step.
    fn record(
        &mut self,
        label: SharedString,
        merge: Option<SharedString>,
        forward: Vec<(LayerId, Vec<ItemOp>)>,
        inverse: Vec<(LayerId, Vec<ItemOp>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = &self.history else {
            return;
        };
        let (redo, undo): (Steps, Steps) = (Rc::new(forward), Rc::new(inverse));
        let (on_undo, on_redo) = (cx.weak_entity(), cx.weak_entity());
        let mut edit = Edit::new(
            label,
            move |_, cx| {
                on_undo.update(cx, |this, cx| this.replay(&undo, cx)).ok();
            },
            move |_, cx| {
                on_redo.update(cx, |this, cx| this.replay(&redo, cx)).ok();
            },
        );
        if let Some(key) = merge {
            edit = edit.merge_key(key);
        }
        history.update(cx, |stack, cx| stack.push(edit, cx));
    }

    /// Adds an item to a layer that takes transactions under an id the
    /// layer has free, as one history step named `label`; `None` when the
    /// layer takes no new items.
    pub fn insert_item(
        &mut self,
        layer: LayerId,
        item: Arc<dyn Item>,
        placement: Placement,
        label: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) -> Option<ItemId> {
        let id = self.state.layer(layer)?.layer.free_id()?;
        let ops = vec![ItemOp::set(id, item, placement)];
        let undo = self.apply_transaction(layer, &ops, cx)?;
        self.record(
            label.into(),
            None,
            vec![(layer, ops)],
            vec![(layer, undo)],
            cx,
        );
        Some(id)
    }

    /// Gives snapping the line work of a sheet, replacing what the sheet
    /// had: an index in the sheet's own coordinates and the transform that
    /// places the sheet in the world. `SegmentSnap` looks in every sheet.
    pub fn set_segments(&mut self, sheet: u64, index: Arc<SegmentIndex>, to_world: DAffine2) {
        self.state.segments.retain(|placed| placed.sheet != sheet);
        self.state.segments.push(Placed {
            sheet,
            index,
            to_world,
        });
        self.regather_snaps();
    }
    /// Forgets a sheet's line work; `false` when it had none.
    pub fn remove_segments(&mut self, sheet: u64) -> bool {
        let before = self.state.segments.len();
        self.state.segments.retain(|placed| placed.sheet != sheet);
        self.regather_snaps();
        self.state.segments.len() != before
    }
    /// Providers gather as a gesture starts, so line work that changes
    /// under a tool already up would otherwise wait for its next point.
    fn regather_snaps(&mut self) {
        self.state.prepare_snapping(self.state.snap_anchor());
    }
    /// The size of the canvas in logical pixels, as last laid out.
    pub fn viewport_size(&self) -> DVec2 {
        self.state.size
    }

    fn replay(&mut self, steps: &[(LayerId, Vec<ItemOp>)], cx: &mut Context<Self>) {
        for (layer, ops) in steps {
            self.apply_transaction(*layer, ops, cx);
        }
        self.flush(cx);
    }

    /// Applies one transaction to a layer and returns its inverse; `None`
    /// when the layer takes no edits.
    pub fn apply_transaction(
        &mut self,
        layer: LayerId,
        ops: &[ItemOp],
        cx: &mut Context<Self>,
    ) -> Option<Vec<ItemOp>> {
        let entry = self.state.layers.iter_mut().find(|l| l.id == layer)?;
        let inverse = entry.layer.apply(ops)?;
        self.collect_changes();
        self.plan = None;
        cx.notify();
        Some(inverse)
    }

    fn push_layer(&mut self, props: LayerProps, layer: Box<dyn CanvasLayer>) -> LayerId {
        let id = LayerId(self.next_layer);
        self.next_layer += 1;
        self.state.layers.push(LayerEntry { id, props, layer });
        self.revisions.all();
        self.plan = None;
        id
    }
    /// Replaces the rasteriser when the options now ask for another.
    fn follow_preference(&mut self, before: &CanvasOptions) {
        #[cfg(feature = "raster-gpu")]
        if self.options.rasterizer != before.rasterizer {
            self.rasterizer = rasterizer_for(self.options.rasterizer);
            self.backend = None;
            self.reset_tiles();
        }
        #[cfg(not(feature = "raster-gpu"))]
        let _ = before;
    }
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
    /// Whether zooms are drawn live: the GPU rasterises tiles and the
    /// pacer affords enough of the view's items each frame.
    fn live(&self) -> bool {
        let gpu = matches!(self.backend, Some(RenderBackend::Gpu { .. }));
        let items = self.view_items.0 as f64;
        let affordable = self.pacer.affordable(FRAME_MS) >= items * (1. - MOST_DEFERRED);
        match self.options.live_zoom {
            Some(live) => live && gpu,
            None => {
                let pixels = self.state.size.element_product() * self.pixel * self.pixel;
                // Until a whole view was painted, tiles tell what its upload costs.
                let tile = f64::from(self.options.tile_size).powi(2);
                let upload_rate = if self.upload_rate > 0. {
                    self.upload_rate
                } else {
                    self.upload_ms.0 / tile
                };
                let ui_ms = items * self.gather_rate + pixels * upload_rate;
                gpu && affordable && ui_ms <= LIVE_UI_MS
            }
        }
    }
    /// Plans again at `at`, so failed source tiles are retried on their
    /// backoff even while nothing else changes.
    fn schedule_retry(&mut self, at: Option<f64>, cx: &mut Context<Self>) {
        let Some(at) = at else {
            self.retry = None;
            return;
        };
        if self.retry.as_ref().is_some_and(|(due, _)| *due == at) {
            return;
        }
        let delay = Duration::from_secs_f64(retry_delay(at, self.now()));
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                this.retry = None;
                this.plan = None;
                cx.notify();
            })
            .ok();
        });
        self.retry = Some((at, task));
    }
    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.revisions.all();
        self.plan = None;
        cx.notify();
    }
    fn reset_tiles(&mut self) {
        self.tiles = SourceCache::new(self.options.cache);
        self.queued.clear();
        self.finished.clear();
        self.latest.clear();
        self.shown.clear();
        self.retired
            .extend(self.painted.drain().map(|(_, image)| image));
        self.retired.extend(
            self.previews
                .drain()
                .filter_map(|(_, preview)| preview.image),
        );
        self.retired
            .extend(self.sprites.drain().map(|(_, sprite)| sprite.image));
        self.plan = None;
    }
    /// Turns what layers changed into tile revisions.
    fn collect_changes(&mut self) {
        for entry in &mut self.state.layers {
            let fresh = entry.layer.fresh_items();
            let dirty = entry.layer.take_dirty();
            let raster = entry
                .props
                .cache
                .unwrap_or_else(|| entry.layer.default_cache())
                == LayerCache::Raster;
            let cx = crate::item::PaintCx::default();
            let mut bridged = WorldRect::EMPTY;
            for id in fresh.into_iter().filter(|_| raster && entry.props.visible) {
                let key = (entry.id, id);
                self.bridges.retain(|bridge| bridge.key != key);
                let drawn = entry.layer.item_drawing(id, &cx);
                if let Some((drawing, bounds)) = drawn.zip(entry.layer.item_bounds(id)) {
                    bridged = bridged.union(bounds);
                    self.bridges.push(Bridge {
                        key,
                        drawing,
                        bounds,
                        // The region below takes the next revision.
                        revision: self.revisions.latest() + 1,
                    });
                }
            }
            if dirty != crate::layer::Dirty::None {
                let (layer, items) = (entry.id, &entry.layer);
                self.bridges
                    .retain(|b| b.key.0 != layer || items.item_bounds(b.key.1).is_some());
            }
            match dirty {
                crate::layer::Dirty::None => {}
                crate::layer::Dirty::Region(rect) if raster => {
                    self.revisions.region(rect);
                    // Beyond what was added lies what was removed or moved away.
                    if entry.props.visible && rect != bridged {
                        self.patches.push(Patch {
                            layer: Some(entry.id),
                            area: rect,
                            revision: self.revisions.latest(),
                        });
                    }
                }
                crate::layer::Dirty::Region(_) => {}
                crate::layer::Dirty::All if raster => self.revisions.all(),
                crate::layer::Dirty::All => {}
            }
            if dirty != crate::layer::Dirty::None {
                self.plan = None;
            }
        }
    }

    fn apply_view(&mut self, view: View2d, cx: &mut Context<Self>) {
        let view = self.constraint.constrain(view, self.state.size);
        let before = self.state.view;
        if view == before {
            return;
        }
        self.state.view = view;
        self.follow_raster(cx);
        self.plan = None;
        self.state.emit(CanvasEvent::ViewChanged(view));
        self.flush(cx);
    }

    /// Keeps the tiles' pose within reach of the view: a zoom stretches tiles
    /// up to a limit, a turn shows previews; at rest tiles take the exact pose.
    fn follow_raster(&mut self, cx: &mut Context<Self>) {
        let view = self.state.view;
        let ratio = view.scale / self.raster.scale;
        if !(1. / STRETCH_LIMIT..=STRETCH_LIMIT).contains(&ratio) {
            self.raster.scale = view.scale;
        }
        if self.raster == RasterPose::of(&view) {
            self.rest = None;
            return;
        }
        let delay = Duration::from_secs_f64(self.options.rest_ms.max(0.) / 1e3);
        self.rest = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                this.raster = RasterPose::of(&this.state.view);
                this.plan = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Runs and emits what tools and the state queued, and repaints when needed.
    fn flush(&mut self, cx: &mut Context<Self>) {
        for action in std::mem::take(&mut self.state.actions) {
            self.run_action(action, cx);
        }
        if let Some(rect) = self.state.fit_request.take() {
            self.fit_rect(rect, cx);
        }
        for (mut drawn, item, layer) in std::mem::take(&mut self.state.drawn) {
            if let Some(layer) = layer.filter(|_| self.options.apply_edits) {
                let label = Text::CanvasDraw.fill(&[("shape", &drawn.kind.label().get())]);
                let id = self.insert_item(layer, item, Placement::default(), label, cx);
                drawn.item = id.map(|id| (layer, id));
            }
            self.state.emit(CanvasEvent::Drawn(drawn));
        }
        for request in std::mem::take(&mut self.state.requests) {
            let applies = matches!(
                request.kind,
                EditKind::Move(_) | EditKind::Handle { .. } | EditKind::Scale { .. }
            );
            if !(applies && self.options.apply_edits && self.apply_edit(&request, cx)) {
                self.state.emit(CanvasEvent::EditRequested(request));
            }
        }
        self.state.sync_stateful();
        for rect in std::mem::take(&mut self.state.stale) {
            self.revisions.region(rect);
            self.patches.push(Patch {
                layer: None,
                area: rect,
                revision: self.revisions.latest(),
            });
            self.plan = None;
        }
        for event in std::mem::take(&mut self.state.events) {
            cx.emit(event);
        }
        if std::mem::take(&mut self.state.dirty) {
            cx.notify();
        }
    }

    fn navigate(&mut self, action: &Action, cx: &mut Context<Self>) {
        if !self.controller.actions().contains(&&*action.id) {
            return;
        }
        if let Some(next) = self
            .controller
            .navigate(&self.state.view, action, &self.state)
        {
            self.apply_view(next, cx);
        }
    }

    /// Handles input as the pointer and keys deliver it, in pixels from the
    /// canvas's top left: for scripted tours, tests and captures.
    pub fn input(&mut self, input: ViewInput, cx: &mut Context<Self>) {
        self.handle(input, cx);
    }

    fn handle(&mut self, input: ViewInput, cx: &mut Context<Self>) {
        self.transition = None;
        if matches!(input, ViewInput::Down { .. } | ViewInput::Scroll(_)) {
            self.glide = None;
            self.inertia.stop();
        }
        if let Some(at) = input.position()
            && self.pointer.replace(at) != Some(at)
            && Rc::strong_count(&self.pointer_watch) > 1
        {
            cx.notify();
        }
        if matches!(input, ViewInput::Down { .. }) {
            // A press on the canvas leaves the text editor, as a loss of focus does.
            self.commit_text_edit(cx);
        }
        match input {
            ViewInput::Down { .. } => self.pressed += 1,
            ViewInput::Up { .. } => self.pressed = self.pressed.saturating_sub(1),
            _ => {}
        }
        self.state.held = self.router.held().to_vec();
        let event = ToolEvent {
            world: input.position().map(|p| self.state.to_world(p)),
            input: input.clone(),
            time: self.now(),
        };
        let keyed = matches!(
            input,
            ViewInput::KeyDown { .. } | ViewInput::KeyUp { .. } | ViewInput::Modifiers(_)
        );
        if let (
            Some(world),
            ViewInput::Down { .. } | ViewInput::Move { .. } | ViewInput::Up { .. },
        ) = (event.world, &input)
        {
            // Pushed without asking for a repaint: a move alone changes nothing drawn.
            let input = input.clone();
            self.state
                .events
                .push(CanvasEvent::Pointer { input, world });
        }
        let passed = self.tools.dispatch(&event, &mut self.state) == Flow::Pass;
        // Held keys reach the bindings even when a tool took them, so that
        // holding a key suspends snapping during a drag.
        if passed || keyed {
            let actions = self.router.handle(
                &input,
                &self.preset.bindings,
                self.classifier.as_ref(),
                &self.preset.input,
            );
            for action in actions {
                if passed || action.id == actions::SNAP_OFF {
                    self.run_action(action, cx);
                }
            }
        }
        if let ViewInput::Move { position, .. } = input
            && self.pressed == 0
        {
            let hover = self.state.pick(position);
            let target = |pick: &Option<Pick>| pick.map(|p| (p.key(), p.part));
            // Moving within one item is not a change of hover.
            let changed = target(&hover) != target(&self.state.hover);
            self.state.hover = hover;
            if changed {
                self.state.emit(CanvasEvent::Hovered(hover));
            }
        }
        self.flush(cx);
    }

    /// Does what a binding or a tool asked.
    fn run_action(&mut self, action: Action, cx: &mut Context<Self>) {
        match action.phase {
            Phase::Begin => self.gesture_view = Some(self.state.view),
            Phase::End | Phase::Cancel | Phase::Once => {}
            Phase::Update => {}
        }
        match &*action.id {
            actions::CONTEXT => {
                let pick = self.state.pick(action.position);
                self.state.emit(CanvasEvent::ContextMenu {
                    pick,
                    position: action.position,
                });
            }
            actions::SELECT => {
                let op = self
                    .state
                    .selection_policy
                    .op(action.modifiers, &SelectGesture::Click);
                match self.state.pick(action.position) {
                    Some(pick) => {
                        self.state.select(op, &[pick.key()]);
                        self.state.emit(CanvasEvent::Clicked(pick));
                    }
                    None if op == SelectOp::Replace => _ = self.state.clear_selection(),
                    None => {}
                }
            }
            ids::ACTIVATE => {
                if let Some(pick) = self.state.pick(action.position) {
                    self.state.emit(CanvasEvent::Activated(pick));
                }
            }
            ids::EDIT_TEXT => {
                if let Some(pick) = self.state.pick(action.position) {
                    self.edit_or_activate(Some(pick), cx);
                }
            }
            actions::SNAP_OFF => {
                self.state.snap_held = action.phase == Phase::Begin;
            }
            actions::TOGGLE_SNAP => {}
            actions::ZOOM_RECT | actions::MARQUEE => self.box_drag(&action),
            actions::PAN if action.params.glide => {
                let now = self.now();
                match action.phase {
                    Phase::Begin => self.inertia.stop(),
                    Phase::Update => self.inertia.track(now, action.delta),
                    Phase::End
                        if !graphite_ui::motion::reduced(cx)
                            && self.inertia.release(now, &self.preset.nav) =>
                    {
                        self.glide = Some(now);
                        cx.notify();
                    }
                    _ => {}
                }
                self.navigate(&action, cx);
            }
            id if self.controller.actions().contains(&id) => self.navigate(&action, cx),
            _ => self
                .state
                .emit(CanvasEvent::Action(action.id.to_string().into())),
        }
        if matches!(action.phase, Phase::End | Phase::Cancel) {
            self.gesture_view = None;
        }
    }

    /// A zoom-rectangle or marquee drag of the bindings: a box while it
    /// moves, then a fit or a selection.
    fn box_drag(&mut self, action: &Action) {
        match action.phase {
            Phase::Begin => self.box_start = Some(action.position - action.delta),
            Phase::Update => {}
            Phase::Cancel => {
                self.box_start = None;
                self.state.set_overlay(None);
                return;
            }
            Phase::End | Phase::Once => {
                let Some(from) = self.box_start.take() else {
                    return;
                };
                self.state.set_overlay(None);
                let to = self.pointer.unwrap_or(action.position);
                let corners = [from, to, DVec2::new(from.x, to.y), DVec2::new(to.x, from.y)];
                let rect = WorldRect::from_points(corners.map(|c| self.state.to_world(c)));
                if action.id == actions::ZOOM_RECT {
                    self.state.request_fit(rect);
                } else {
                    let gesture = SelectGesture::Box { from, to };
                    let containment = self.state.containment.resolve(&gesture);
                    let hits = self.state.region(rect, containment);
                    self.state.select(SelectOp::Replace, &hits);
                }
                return;
            }
        }
        if let Some(from) = self.box_start {
            let overlay = box_overlay(from, action.position, false, &self.state);
            self.state.set_overlay(Some(overlay));
        }
    }

    fn prepaint(&mut self, bounds: Bounds<Pixels>, pixel: f32, cx: &mut Context<Self>) {
        let began = Instant::now();
        self.prepare(bounds, pixel, cx);
        self.frame_work += began.elapsed().as_secs_f64() * 1e3;
    }

    fn prepare(&mut self, bounds: Bounds<Pixels>, pixel: f32, cx: &mut Context<Self>) {
        let size = DVec2::new(
            f64::from(f32::from(bounds.size.width)),
            f64::from(f32::from(bounds.size.height)),
        );
        let pixel = f64::from(pixel);
        if size != self.state.size || pixel != self.pixel {
            if size != self.state.size {
                cx.emit(CanvasEvent::Resized(size.max(DVec2::ONE)));
            }
            self.state.size = size.max(DVec2::ONE);
            self.pixel = pixel;
            self.plan = None;
            if std::mem::take(&mut self.fit_pending) {
                let bounds = self.state.bounds();
                if !bounds.is_empty() {
                    let mut view = self.state.view;
                    view.fit([bounds.min, bounds.max], self.state.size, &self.preset.nav);
                    self.state.view = self.constraint.constrain(view, self.state.size);
                    self.raster = RasterPose::of(&self.state.view);
                }
            }
        }
        if self.plan.is_none() {
            let start = Instant::now();
            let made = plan(&PlanInput {
                layers: &self.state.layers,
                frame: Frame {
                    view: self.state.view,
                    size: self.state.size,
                    pixel: self.pixel,
                },
                raster: self.raster,
                tile_size: self.options.tile_size,
                revisions: &self.revisions,
                lod: &self.options.lod,
                label_min_scale: self.options.label_min_scale,
                pointer: self.pointer,
                live: self.live(),
                hidden: &self.state.hidden,
            });
            let mut stats = made.stats;
            stats.plan_ms = start.elapsed().as_secs_f64() * 1e3;
            stats.tiles_uploaded = self.stats.tiles_uploaded;
            stats.items_drawn = self.stats.items_drawn;
            stats.items_dropped = self.stats.items_dropped;
            stats.items_simplified = self.stats.items_simplified;
            stats.tile_labels_thinned = self.stats.tile_labels_thinned;
            stats.raster_ms = self.stats.raster_ms;
            let mut quality = made.quality.clone();
            let mut retry_at: Option<f64> = None;
            for entry in self.state.layers.iter().filter(|e| e.props.visible) {
                let loading = entry.layer.loading();
                retry_at = retry_at
                    .into_iter()
                    .chain(loading.retry_at)
                    .reduce(f64::min);
                stats.source_pending += loading.pending;
                stats.source_failed += loading.failed;
                let name = entry.props.name.to_string();
                if loading.pending > 0 {
                    quality.push(
                        name.clone(),
                        graphite_ui_view::Degraded::Pending,
                        graphite_ui_view::Cause::Source,
                    );
                }
                if let Some(error) = loading.error.filter(|_| loading.failed > 0) {
                    quality.push(
                        name,
                        graphite_ui_view::Degraded::Reduced,
                        graphite_ui_view::Cause::Other(error.into()),
                    );
                }
            }
            self.stats = stats;
            self.quality = quality;
            self.plan = Some(made);
            self.schedule_retry(retry_at, cx);
            if let Some(overview) = &mut self.overview {
                overview.plan = None;
            }
        }
        self.plan_overview();
        let wanted: Vec<TileKey> = self
            .plan
            .iter()
            .chain(self.overview.iter().filter_map(|o| o.plan.as_ref()))
            .flat_map(|p| &p.bands)
            .flat_map(|band| match band {
                Band::Tiles { keys, .. } => keys.as_slice(),
                Band::Native { .. } => &[],
            })
            .copied()
            .collect();
        let now = self.now();
        if self.moved.0 != self.state.view {
            self.moved = (self.state.view, now);
        }
        let paced = paced_ms(self.refresh, now - self.moved.1);
        let tile = f64::from(self.options.tile_size).powi(2);
        let load_cx = LoadCx {
            now,
            pointer: self
                .pointer
                .map(|at| self.state.view.to_world(at, self.state.size)),
            pixel: self.pixel,
            wake: self.wake.clone(),
            image_pixels: Some((paced / self.upload_ms.0.max(1e-6) * tile) as u64),
        };
        for entry in &mut self.state.layers {
            for work in entry.layer.loads(&load_cx) {
                let done = cx.background_spawn(async move { work() });
                cx.spawn(async move |this, cx| {
                    done.await;
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
                .detach();
            }
        }
        self.admit(paced);
        let loads = self.tiles.plan(&wanted, now);
        self.queued.extend(loads);
        let began = Instant::now();
        while let Some(load) = self.queued.pop_front() {
            if load.cancel.is_cancelled() {
                continue;
            }
            self.start_tile(load, cx);
            if began.elapsed().as_secs_f64() * 1e3 >= paced {
                break;
            }
        }
        if !self.queued.is_empty() || !self.finished.is_empty() {
            self.wake.wake();
        }
        if self.plan.as_ref().is_some_and(|p| p.preview) {
            self.start_previews(cx);
        }
        let evicted: Vec<TileKey> = self
            .painted
            .keys()
            .filter(|key| self.tiles.status(key).is_none())
            .copied()
            .collect();
        for key in evicted {
            self.retired.extend(self.painted.remove(&key));
        }
        self.latest
            .retain(|_, key| self.tiles.status(key).is_some());
        let waiting: usize = self.finished.iter().map(|t| t.pixels.bgra.len()).sum();
        self.stats.cache_bytes = self.tiles.bytes() + waiting;
    }

    /// Lets finished tiles into the cache, as many as this frame can hand
    /// to GPUI within `paced` milliseconds, and always one.
    fn admit(&mut self, paced: f64) {
        let now = self.now();
        let tiles = &self.tiles;
        self.finished
            .retain(|tile| tiles.status(&tile.key) == Some(LoadStatus::Pending));
        let mut room = admitted(paced, self.upload_ms.0);
        while room > 0
            && let Some(tile) = self.finished.pop_front()
        {
            // Another raster of it came first.
            if self.tiles.status(&tile.key) != Some(LoadStatus::Pending) {
                continue;
            }
            let (key, counts, bytes) = (tile.key, tile.counts, tile.pixels.bgra.len());
            let Some(image) = image_of(tile.pixels) else {
                continue;
            };
            let image = Some(image);
            self.tiles
                .finish(&key, Ok((TileImage { image, counts }, bytes)), now);
            if self.tiles.get(&key).is_some() {
                self.latest.insert(key.place(), key);
                room -= 1;
            }
        }
    }

    fn start_tile(&mut self, load: Load<TileKey>, cx: &mut Context<Self>) {
        let overview = self.overview.as_ref().and_then(|o| o.plan.as_ref());
        let Some(plan) = self
            .plan
            .iter()
            .chain(overview)
            .find(|plan| load.key.on(&plan.grid))
        else {
            return;
        };
        let Some(layers) = plan.bands.iter().find_map(|band| match band {
            Band::Tiles { set, layers, .. } if *set == load.key.set => Some(layers),
            _ => None,
        }) else {
            return;
        };
        let grid = plan.grid;
        let region = grid
            .tile_bounds(load.key.at)
            .inflate(TILE_OVERHANG / grid.scale);
        let layers = layers.clone();
        let (raster_layers, counts) = self.raster_layers(&layers, region, grid.scale);
        let items = counts.drawn;
        let key = load.key;
        if raster_layers.is_empty() {
            let empty = TileImage {
                image: None,
                counts,
            };
            self.tiles.finish(&key, Ok((empty, 0)), self.now());
            self.latest.insert(key.place(), key);
            return;
        }
        let job = RasterJob {
            width: grid.size,
            height: grid.size,
            to_pixels: grid.tile_transform(key.at),
            pixel: grid.pixel,
            turn: grid.turn(),
            layers: raster_layers,
            palette: self.palette,
            family: theme::ui_family(),
            native_text: true,
            legibility: self.options.lod.legibility_pixels,
            min_dash: self.options.lod.min_dash_pixels,
        };
        let rasterizer = self.rasterizer.clone();
        let cancel = load.cancel;
        let work = cx.background_spawn(async move {
            let start = Instant::now();
            let pixels = rasterizer.rasterize(&job, &cancel);
            (pixels, start.elapsed().as_secs_f64() * 1e3)
        });
        cx.spawn(async move |this, cx| {
            let (pixels, ms) = work.await;
            this.update(cx, |this, cx| {
                if pixels.is_some() {
                    this.pacer.record(items as f64, ms, ms);
                }
                this.finish_tile(key, pixels, counts, ms, cx)
            })
            .ok();
        })
        .detach();
    }

    /// The drawings of a tile set's layers over `region`, as the rasteriser takes them.
    fn raster_layers(
        &self,
        layers: &[usize],
        region: WorldRect,
        ppu: f64,
    ) -> (Vec<RasterLayer>, Counts) {
        let (mut raster_layers, mut counts) = (Vec::new(), Counts::default());
        for &index in layers {
            let entry = &self.state.layers[index];
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region,
                pixels_per_unit: ppu,
                lod: &self.options.lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: self.state.hidden.get(&entry.id).map_or(&[], Vec::as_slice),
            };
            entry.layer.draw(&query, &mut sink);
            counts += Counts {
                drawn: sink.len(),
                dropped: sink.dropped,
                simplified: sink.simplified,
                thinned: sink.over_limit,
            };
            if !sink.is_empty() {
                raster_layers.push(RasterLayer {
                    opacity: entry.props.opacity,
                    drawings: sink.drawings,
                });
            }
        }
        (raster_layers, counts)
    }

    fn job(&self, width: u32, height: u32, to_pixels: DAffine2, pixel: f64) -> RasterJob {
        RasterJob {
            width,
            height,
            to_pixels,
            pixel,
            turn: self.state.view.screen_turn(),
            layers: Vec::new(),
            palette: self.palette,
            family: theme::ui_family(),
            native_text: true,
            legibility: self.options.lod.legibility_pixels,
            min_dash: self.options.lod.min_dash_pixels,
        }
    }

    /// Draws each tile set whole for the current view, while it turns or
    /// zooms live.
    fn start_previews(&mut self, cx: &mut Context<Self>) {
        let (view, size) = (self.state.view, self.state.size);
        let sets: Vec<(u32, Vec<usize>)> = self
            .plan
            .iter()
            .flat_map(|plan| &plan.bands)
            .filter_map(|band| match band {
                Band::Tiles { set, layers, .. } => Some((*set, layers.clone())),
                Band::Native { .. } => None,
            })
            .filter(|(set, _)| {
                !self.previewing.contains(set)
                    && !self
                        .previews
                        .get(set)
                        .is_some_and(|p| p.view == view && p.size == size)
            })
            .collect();
        if sets.is_empty() {
            return;
        }
        let live = self.plan.as_ref().is_some_and(|p| p.preview) && self.live();
        let q = if live {
            self.pixel
        } else {
            self.pixel
                .min((PREVIEW_PIXELS / (size.x * size.y)).sqrt())
                .max(0.05)
        };
        let pixels = (size * q).ceil().min(DVec2::splat(f64::from(u16::MAX)));
        let area = pixels.element_product();
        let to_pixels = DAffine2::from_scale(DVec2::splat(q)) * view_transform(&view, size);
        let visible = Frame {
            view,
            size,
            pixel: self.pixel,
        }
        .visible()
        .inflate(TILE_OVERHANG / view.scale);
        let budget = match self.options.live_zoom {
            Some(true) => usize::MAX,
            _ => self.pacer.affordable(FRAME_MS) as usize,
        };
        let revision = self.revisions.latest();
        for (set, layers) in sets {
            let began = Instant::now();
            let mut job = self.job(pixels.x as u32, pixels.y as u32, to_pixels, q);
            let mut counts;
            (job.layers, counts) = self.raster_layers(&layers, visible, view.scale);
            let items = counts.drawn;
            let deferred = defer_smallest(&mut job.layers, budget, &view_transform(&view, size));
            self.view_items = (items, deferred);
            if items > 0 {
                self.gather_rate = began.elapsed().as_secs_f64() * 1e3 / items as f64;
            }
            counts.drawn -= deferred;
            let drawn = (items - deferred) as f64;
            self.previewing.insert(set);
            let rasterizer = self.rasterizer.clone();
            let work = cx.background_spawn(async move {
                if job.layers.is_empty() {
                    return (None, 0.);
                }
                let start = Instant::now();
                let pixels = rasterizer.rasterize(&job, &Cancel::default());
                (pixels, start.elapsed().as_secs_f64() * 1e3)
            });
            cx.spawn(async move |this, cx| {
                let (pixels, ms) = work.await;
                this.update(cx, |this, cx| {
                    this.pacer.record(drawn, ms, ms);
                    this.previewing.remove(&set);
                    let image = pixels.and_then(image_of);
                    let preview = Preview {
                        view,
                        size,
                        revision,
                        fresh: Some(area),
                        image,
                        counts,
                    };
                    let old = this.previews.insert(set, preview);
                    this.retired.extend(old.and_then(|p| p.image));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// Rasterises a native drawing GPUI cannot draw and paints it; the
    /// sprite is kept while the drawing and its placement stay the same.
    fn paint_sprite(
        &mut self,
        drawing: &Arc<Drawing>,
        painting: &Painting,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let to_screen = painting.to_screen;
        let mut margin: f64 = 16.;
        for (text, _, style, index) in drawing.texts() {
            let full = drawing.to_output(index, &to_screen, 1.);
            let (_, size) = drawing.text_on_screen(style, index, &full, painting.turn, 1.);
            margin = margin.max(size * (text.chars().count() as f64 * 0.7 + 1.));
        }
        let frame = WorldRect::new(DVec2::ZERO, self.state.size);
        let rect = drawing
            .bounds()
            .transform(&to_screen)
            .inflate(margin)
            .intersect(frame);
        if rect.is_empty() {
            return;
        }
        let mut linear = [0; 6];
        for (slot, value) in linear.iter_mut().zip(to_screen.to_cols_array()) {
            *slot = value.to_bits();
        }
        let key = (
            Arc::as_ptr(drawing) as usize,
            linear,
            painting.opacity.to_bits(),
        );
        if !self.sprites.contains_key(&key) {
            let p = self.pixel;
            let (low, high) = ((rect.min * p).floor(), (rect.max * p).ceil());
            let size = (high - low).max(DVec2::ONE);
            let to_pixels = DAffine2::from_translation(-low)
                * DAffine2::from_scale(DVec2::splat(p))
                * to_screen;
            let mut job = self.job(size.x as u32, size.y as u32, to_pixels, p);
            job.turn = painting.turn;
            job.native_text = false;
            job.layers = vec![RasterLayer {
                opacity: painting.opacity,
                drawings: vec![drawing.clone()],
            }];
            let Some(image) = self
                .rasterizer
                .rasterize(&job, &Cancel::default())
                .and_then(image_of)
            else {
                return;
            };
            self.stats.sprites += 1;
            self.sprites.insert(
                key,
                Sprite {
                    _drawing: drawing.clone(),
                    rect: WorldRect::new(low / p, (low + size) / p),
                    image,
                    used: false,
                },
            );
        }
        let Some(sprite) = self.sprites.get_mut(&key) else {
            return;
        };
        sprite.used = true;
        let at = sprite.rect.min;
        let extent = sprite.rect.size();
        let place = Bounds::new(
            point(
                bounds.origin.x + px(at.x as f32),
                bounds.origin.y + px(at.y as f32),
            ),
            size(px(extent.x as f32), px(extent.y as f32)),
        );
        window
            .paint_image(
                place,
                place,
                Corners::default(),
                sprite.image.clone(),
                0,
                false,
            )
            .ok();
    }

    fn finish_tile(
        &mut self,
        key: TileKey,
        pixels: Option<TilePixels>,
        counts: Counts,
        ms: f64,
        cx: &mut Context<Self>,
    ) {
        let backend = self.rasterizer.backend();
        if self.backend.as_ref() != Some(&backend) {
            self.backend = Some(backend.clone());
            cx.emit(CanvasEvent::BackendChanged(backend));
        }
        let Some(pixels) = pixels else {
            let now = self.now();
            self.tiles.finish(&key, Err(String::from("cancelled")), now);
            return;
        };
        self.finished.push_back(Finished {
            key,
            pixels,
            counts,
        });
        let (total, count) = self.raster_times;
        self.raster_times = (total + ms, count + 1);
        self.stats.raster_ms = self.raster_times.0 / self.raster_times.1 as f64;
        cx.notify();
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let start = Instant::now();
        self.window_origin = DVec2::new(
            f32::from(bounds.origin.x).into(),
            f32::from(bounds.origin.y).into(),
        );
        for image in self.retired.drain(..) {
            window.drop_image(image).ok();
        }
        self.refresh = window.refresh_interval(cx);
        let Some(plan) = self.plan.take() else {
            return;
        };
        let palette = self.palette;
        let min_dash = self.options.lod.min_dash_pixels;
        let painting = |opacity| Painting {
            to_screen: plan.to_screen,
            turn: plan.turn,
            origin: bounds.origin,
            palette: &palette,
            opacity,
            min_dash,
            recolor: None,
        };
        let (mut drawn, mut stretched, mut pending, mut uploaded, mut previews) = (0, 0, 0, 0, 0);
        let mut counts = Counts::default();
        // What the tiles on screen lack of the newest changes: everything
        // older than a revision, or the areas of tiles still drawing.
        let (mut held_from, mut waiting_areas) = (u64::MAX, Vec::new());
        let mut new_previews: Vec<(u32, f64)> = Vec::new();
        self.stats.sprites = 0;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (index, band) in plan.bands.iter().enumerate() {
                match band {
                    Band::Tiles {
                        set, keys, visible, ..
                    } => {
                        let missing = keys.iter().any(|key| self.tiles.get(key).is_none());
                        let preview = self.previews.get(set).filter(|p| {
                            p.size == self.state.size
                                && (plan.preview || (missing && p.view == self.state.view))
                        });
                        let mut shown_preview = None;
                        if let Some(Preview {
                            image: Some(image),
                            view,
                            size,
                            counts,
                            ..
                        }) = preview
                        {
                            let frame = image_at(bounds, preview_rect(view, *size, &self.state));
                            if window
                                .paint_image(
                                    frame,
                                    frame,
                                    Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                )
                                .is_ok()
                            {
                                previews += 1;
                                shown_preview = Some(*counts);
                                new_previews
                                    .extend(preview.and_then(|p| p.fresh).map(|p| (*set, p)));
                            }
                        }
                        pending += usize::from(plan.preview && preview.is_none());
                        if plan.preview {
                            held_from = held_from.min(preview.map_or(0, |p| p.revision));
                        }
                        let seen = &keys[..*visible];
                        let blank: Vec<IVec2> = seen
                            .iter()
                            .filter(|key| {
                                let stale = self.latest.get(&key.place());
                                let tile = self.tiles.get(key);
                                tile.or(stale.and_then(|k| self.tiles.get(k))).is_none()
                            })
                            .map(|key| key.at)
                            .collect();
                        let kept = self.shown.get(set).filter(|_| !plan.preview);
                        let whole = blank.is_empty() && !seen.is_empty();
                        if whole && kept.is_none_or(|(_, old)| old != seen) {
                            self.shown.insert(*set, (plan.grid, seen.to_vec()));
                        }
                        let (stretch, offset) = (plan.stretch, plan.offset);
                        let (mut shown, waiting, mut fresh, in_tiles) =
                            self.paint_tiles(&plan.grid, stretch, offset, keys, bounds, window);
                        // Where a tile of a new scale is not drawn yet, the
                        // last scale's tiles stay up, stretched.
                        let last = self.shown.get(set).filter(|_| !plan.preview);
                        let last = last.filter(|(grid, _)| plan.grid.rescaled(grid)).cloned();
                        for (at, (grid, old)) in blank.into_iter().zip(last.iter().cycle()) {
                            let area = plan.grid.tile_bounds(at);
                            let under = |key: &&TileKey| grid.tile_bounds(key.at).intersects(&area);
                            let under: Vec<TileKey> = old.iter().filter(under).copied().collect();
                            let mask = tile_rect(&plan.grid, stretch, offset, at, bounds);
                            let (stretch, offset) =
                                grid.placement(&self.state.view, self.state.size);
                            window.with_content_mask(
                                Some(ContentMask { bounds: mask }),
                                |window| {
                                    let (more, _, new, _) = self
                                        .paint_tiles(grid, stretch, offset, &under, bounds, window);
                                    shown += more;
                                    fresh += new;
                                },
                            );
                        }
                        if !plan.preview {
                            let stale: Vec<WorldRect> = seen
                                .iter()
                                .filter(|key| self.tiles.get(key).is_none())
                                .map(|key| plan.grid.tile_bounds(key.at))
                                .collect();
                            self.paint_patches(&plan, index, &stale, bounds, &painting, window, cx);
                        }
                        if !self.bridges.is_empty() || !self.patches.is_empty() {
                            let lacking = keys.iter().filter(|key| self.tiles.get(key).is_none());
                            waiting_areas.extend(lacking.map(|key| plan.grid.tile_bounds(key.at)));
                        }
                        // Tiles over a preview show part of what it holds.
                        counts += shown_preview.unwrap_or(in_tiles);
                        drawn += shown;
                        stretched += if plan.stretch != 1. { shown } else { 0 };
                        pending += waiting;
                        uploaded += fresh;
                        // A tile set's labels sit above it and below what follows.
                        for label in plan.labels.iter().filter(|l| l.band == index) {
                            native::paint_label(label, &painting(1.), window, cx);
                        }
                    }
                    Band::Native { layer, drawings } => {
                        let painting = painting(self.state.layers[*layer].props.opacity);
                        window.paint_layer(bounds, |window| {
                            self.paint_native(drawings, &painting, Some(bounds), window, cx)
                        });
                    }
                }
            }
            let reach = TILE_OVERHANG / plan.grid.scale;
            self.patches.truncate(MOST_PATCHES);
            self.patches.retain(|patch| {
                let under = patch.area.inflate(reach);
                patch.revision > held_from || waiting_areas.iter().any(|a| a.intersects(&under))
            });
            self.bridges.retain(|bridge| {
                let under = bridge.bounds.inflate(reach);
                bridge.revision > held_from || waiting_areas.iter().any(|a| a.intersects(&under))
            });
            for (id, image) in self.paint_interactive(&painting(1.), window, cx) {
                self.images.insert(id, (image, true));
            }
        });
        let retired = &mut self.retired;
        self.images.retain(|_, (image, shown)| {
            std::mem::take(shown) || {
                retired.push(image.clone());
                false
            }
        });
        let unused: Vec<SpriteKey> = self
            .sprites
            .iter_mut()
            .filter_map(|(key, sprite)| (!std::mem::take(&mut sprite.used)).then_some(*key))
            .collect();
        for key in unused {
            self.retired
                .extend(self.sprites.remove(&key).map(|s| s.image));
        }
        self.plan = Some(plan);
        self.stats.tiles_drawn = drawn;
        self.stats.items_bridged = self.bridges.len();
        self.stats.areas_patched = self.patches.len();
        self.stats.items_drawn = counts.drawn;
        self.stats.items_dropped = counts.dropped;
        self.stats.items_simplified = counts.simplified;
        self.stats.tile_labels_thinned = counts.thinned;
        self.stats.tiles_stretched = stretched;
        self.stats.tiles_pending = pending;
        self.stats.tiles_uploaded += uploaded;
        let usual = self.upload_ms.0;
        let spent = std::mem::take(&mut self.upload_ms.1);
        let tiles = std::mem::take(&mut self.upload_ms.2);
        if tiles > 0. {
            // One slow upload does not hold back the frames after it.
            let each = (spent / tiles).min(usual * 4.);
            self.upload_ms.0 = usual + (each - usual) * 0.2;
        }
        self.stats.previews = previews;
        self.stats.paint_ms = start.elapsed().as_secs_f64() * 1e3;
        let pixels: f64 = new_previews.iter().map(|(_, pixels)| pixels).sum();
        if pixels > 0. {
            self.upload_rate = self.stats.paint_ms / pixels;
        }
        for (set, _) in new_previews {
            if let Some(preview) = self.previews.get_mut(&set) {
                preview.fresh = None;
            }
        }
        self.stats.frame_ms = std::mem::take(&mut self.frame_work) + self.stats.paint_ms;
    }

    /// Shows the canvas on a minimap of `size` logical pixels, or on none.
    pub(crate) fn set_overview_size(&mut self, size: Option<DVec2>, cx: &mut Context<Self>) {
        if self.overview.as_ref().map(|o| o.size) == size {
            return;
        }
        self.overview = size.map(|size| Overview {
            size: size.max(DVec2::ONE),
            view: View2d::default(),
            plan: None,
        });
        cx.notify();
    }
    pub(crate) fn overview_size(&self) -> Option<DVec2> {
        self.overview.as_ref().map(|o| o.size)
    }
    /// The minimap's view of the whole extent, once planned.
    pub(crate) fn overview_view(&self) -> Option<View2d> {
        let overview = self.overview.as_ref()?;
        overview.plan.as_ref().map(|_| overview.view)
    }
    /// Plans the minimap: every visible layer's extent at its size, turned
    /// as the tiles are, without labels.
    fn plan_overview(&mut self) {
        if self.overview.as_ref().is_none_or(|o| o.plan.is_some()) {
            return;
        }
        let mut extent = self.state.bounds();
        if extent.is_empty() {
            // Nothing drawn yet: the view itself, so the outline has a place.
            extent = WorldRect::from_points(self.view_corners());
        }
        let Some(overview) = &mut self.overview else {
            return;
        };
        let pose = View2d {
            rotation: self.raster.rotation,
            aspect: self.raster.aspect,
            ..self.state.view
        };
        overview.view = fit_turned(extent, overview.size, pose);
        overview.plan = Some(plan(&PlanInput {
            layers: &self.state.layers,
            frame: Frame {
                view: overview.view,
                size: overview.size,
                pixel: self.pixel,
            },
            raster: RasterPose::of(&overview.view),
            tile_size: self.options.tile_size,
            revisions: &self.revisions,
            lod: &self.options.lod,
            label_min_scale: f64::INFINITY,
            pointer: None,
            live: false,
            hidden: &self.state.hidden,
        }));
    }
    /// Paints the minimap's tiles and native layers into `bounds`, then the
    /// outline of the canvas's view.
    pub(crate) fn paint_overview(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(overview) = self.overview.as_mut() else {
            return;
        };
        let Some(plan) = overview.plan.take() else {
            return;
        };
        let (palette, min_dash) = (self.palette, self.options.lod.min_dash_pixels);
        let fill = self.options.background.resolve(&palette);
        let painting = |opacity| Painting {
            to_screen: plan.to_screen,
            turn: plan.turn,
            origin: bounds.origin,
            palette: &palette,
            opacity,
            min_dash,
            recolor: None,
        };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            window.paint_quad(gpui_fill(bounds, fill));
            for band in &plan.bands {
                match band {
                    Band::Tiles { keys, .. } => {
                        let (stretch, offset) = (plan.stretch, plan.offset);
                        self.paint_tiles(&plan.grid, stretch, offset, keys, bounds, window);
                    }
                    Band::Native { layer, drawings } => {
                        let painting = painting(self.state.layers[*layer].props.opacity);
                        // Too small here to need what only a sprite draws.
                        self.paint_native(drawings, &painting, None, window, cx);
                    }
                }
            }
            let corners = self.view_corners();
            let mut painter = Painter::new();
            let outline = ShapeStyle::filled(Paint::Faded(Token::Accent, 0.12))
                .stroke(Stroke::new(Token::Accent, Length::Pixels(1.5)));
            painter.polygon(&corners, &outline);
            let mut batch = Batch::new();
            native::paint_drawing(&painter.finish(), &painting(1.), &mut batch, window, cx);
            batch.finish(window);
        });
        if let Some(overview) = self.overview.as_mut() {
            overview.plan = Some(plan);
        }
    }
    /// The corners of the canvas's view, in world units.
    pub(crate) fn view_corners(&self) -> [DVec2; 4] {
        let size = self.state.size;
        [DVec2::ZERO, size.with_y(0.), size, size.with_x(0.)].map(|c| self.state.to_world(c))
    }

    /// Paints the tiles of `keys`, each from the newest at its place while
    /// it draws: how many were drawn, are pending and were new to GPUI,
    /// and what the drawn ones hold.
    fn paint_tiles(
        &mut self,
        grid: &TileGrid,
        stretch: f64,
        offset: DVec2,
        keys: &[TileKey],
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) -> (usize, usize, usize, Counts) {
        let (mut drawn, mut pending, mut uploaded) = (0, 0, 0);
        let mut counts = Counts::default();
        for key in keys {
            let exact = self.tiles.get(key);
            let shown = exact.or_else(|| {
                let stale = self.latest.get(&key.place())?;
                self.tiles.get(stale)
            });
            pending += usize::from(exact.is_none());
            let Some(TileImage {
                image: Some(image),
                counts: held,
            }) = shown
            else {
                continue;
            };
            let tile = tile_rect(grid, stretch, offset, key.at, bounds);
            let key = if exact.is_some() {
                *key
            } else {
                self.latest[&key.place()]
            };
            let began = Instant::now();
            if window
                .paint_image(tile, tile, Corners::default(), image.clone(), 0, false)
                .is_ok()
            {
                drawn += 1;
                counts += *held;
                if self.painted.insert(key, image.clone()).is_none() {
                    uploaded += 1;
                    self.upload_ms.1 += began.elapsed().as_secs_f64() * 1e3;
                    self.upload_ms.2 += 1.;
                }
            }
        }
        (drawn, pending, uploaded, counts)
    }

    /// Paints drawings at once; with `sprites`, the canvas's bounds, those
    /// that need one are drawn through a sprite, and otherwise left out.
    fn paint_native(
        &mut self,
        drawings: &[Arc<Drawing>],
        painting: &Painting,
        sprites: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let began = Instant::now();
        let mut batch = Batch::new();
        for drawing in drawings {
            match sprites.filter(|_| native::needs_sprite(drawing, painting)) {
                Some(bounds) => self.paint_sprite(drawing, painting, bounds, window),
                None if native::needs_sprite(drawing, painting) => {}
                None => native::paint_drawing(drawing, painting, &mut batch, window, cx),
            }
        }
        // New images time GPUI's uploads too, the rest of the drawing with them.
        let mut fresh = 0.;
        for (id, image) in std::mem::take(&mut batch.images) {
            let size = image.size(0);
            if self.images.insert(id, (image, true)).is_none() {
                fresh += f64::from(size.width.0) * f64::from(size.height.0);
            }
        }
        if fresh > 0. {
            self.upload_ms.1 += began.elapsed().as_secs_f64() * 1e3;
            self.upload_ms.2 += fresh / f64::from(self.options.tile_size).powi(2);
        }
        batch.finish(window);
    }

    /// Draws again, from the layers, the patches of tile band `index` that
    /// lie on a tile of `stale`: the background, the bands below, then the
    /// band's own items, all within the patch.
    #[allow(clippy::too_many_arguments)]
    fn paint_patches<'a>(
        &mut self,
        plan: &Plan,
        index: usize,
        stale: &[WorldRect],
        bounds: Bounds<Pixels>,
        painting: &dyn Fn(f32) -> Painting<'a>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Band::Tiles { layers, .. } = &plan.bands[index] else {
            return;
        };
        let reach = TILE_OVERHANG / plan.grid.scale;
        let fill = self.options.background.resolve(&self.palette);
        let mut at = 0;
        while let Some(patch) = self.patches.get(at) {
            at += 1;
            let area = patch.area.inflate(reach);
            let own = |id| layers.iter().any(|l| self.state.layers[*l].id == id);
            if !patch.layer.is_none_or(own) || !stale.iter().any(|tile| tile.intersects(&area)) {
                continue;
            }
            let (drawn, _) = self.raster_layers(layers, area, plan.grid.scale);
            if drawn.iter().map(|l| l.drawings.len()).sum::<usize>() > MOST_PATCHED {
                at -= 1;
                self.patches.remove(at);
                continue;
            }
            let on_screen = area.corners().map(|c| plan.to_screen.transform_point2(c));
            let mask = image_at(bounds, WorldRect::from_points(on_screen)).intersect(&bounds);
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                window.paint_quad(gpui_fill(mask, fill));
                for (below, band) in plan.bands[..index].iter().enumerate() {
                    match band {
                        Band::Tiles { keys, .. } => {
                            let (stretch, offset) = (plan.stretch, plan.offset);
                            self.paint_tiles(&plan.grid, stretch, offset, keys, bounds, window);
                            for label in plan.labels.iter().filter(|l| l.band == below) {
                                native::paint_label(label, &painting(1.), window, cx);
                            }
                        }
                        Band::Native { layer, drawings } => {
                            let painting = painting(self.state.layers[*layer].props.opacity);
                            self.paint_native(drawings, &painting, Some(bounds), window, cx);
                        }
                    }
                }
                for layer in &drawn {
                    let painting = painting(layer.opacity);
                    self.paint_native(&layer.drawings, &painting, Some(bounds), window, cx);
                }
            });
        }
    }

    /// Lifted items, the selection overlay and handles, then the active tool's overlay.
    fn paint_interactive(
        &self,
        painting: &Painting,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<(u64, Arc<RenderImage>)> {
        let mut batch = Batch::new();
        for bridge in &self.bridges {
            let lifted = self.state.hidden.get(&bridge.key.0);
            if lifted.is_none_or(|ids| ids.binary_search(&bridge.key.1).is_err()) {
                native::paint_drawing(&bridge.drawing, painting, &mut batch, window, cx);
            }
        }
        let edited = self.state.editing.as_ref().map(|e| &e.lifted);
        let mut gesture: Vec<ItemKey> = self.state.lifted();
        gesture.extend(edited.map(|l| l.key));
        let stateful = self.state.stateful.iter().map(|(l, _)| l);
        for lifted in stateful
            .filter(|l| !gesture.contains(&l.key))
            .chain(&self.state.lifted)
            .chain(edited)
        {
            let moved = Painting {
                to_screen: painting.to_screen * lifted.transform,
                ..*painting
            };
            native::paint_drawing(&lifted.drawing, &moved, &mut batch, window, cx);
        }
        let mut painter = Painter::new();
        self.state
            .decorations
            .paint(&self.state.decoration_cx(), &mut painter);
        native::paint_drawing(&painter.finish(), painting, &mut batch, window, cx);
        if let Some(overlay) = &self.state.overlay {
            native::paint_drawing(overlay, painting, &mut batch, window, cx);
        }
        if let Some((axis, at)) = self.guide {
            let seen = self.state.visible();
            let [a, b] = match axis {
                RulerAxis::X => [DVec2::new(seen.min.x, at.y), DVec2::new(seen.max.x, at.y)],
                RulerAxis::Y => [DVec2::new(at.x, seen.min.y), DVec2::new(at.x, seen.max.y)],
            };
            let mut painter = Painter::new();
            painter.line(a, b, &Stroke::new(Token::Accent, Length::Pixels(1.)));
            native::paint_drawing(&painter.finish(), painting, &mut batch, window, cx);
        }
        let images = std::mem::take(&mut batch.images);
        batch.finish(window);
        images
    }

    /// The text editor over the label it edits, at the label's size on
    /// screen; it follows the view and grows with what is typed.
    fn editor_element(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editing_key = self.text_editing().map(|(key, _)| key);
        if editing_key.is_some_and(|key| self.state.item(key).is_none()) {
            self.cancel_text_edit(cx);
        }
        if std::mem::take(&mut self.refocus)
            && let Some((input, _)) = &self.editor
            && input.focus_handle(cx).is_focused(window)
        {
            window.focus(&self.focus, cx);
        }
        let editing = self.state.editing.as_ref()?;
        let (text, placement) = (editing.text.clone(), editing.placement);
        let input = match &self.editor {
            Some((input, _)) => input.clone(),
            None => {
                let input = cx.new(|cx| InputState::new(window, cx));
                let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                    // Only a real loss of focus commits, not one the editor regains.
                    if matches!(event, InputEvent::Blur)
                        && !input.focus_handle(cx).is_focused(window)
                    {
                        this.commit_text_edit(cx);
                    } else if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                });
                self.editor = Some((input.clone(), events));
                input
            }
        };
        if std::mem::take(&mut self.editor_fresh) {
            input.update(cx, |state, cx| {
                state.set_value(text.text.clone(), window, cx);
                state.focus(window, cx);
                state.select_all(window, cx);
            });
        }
        let value = input.read(cx).value();
        let to_screen = self.plan.as_ref().map_or_else(
            || view_transform(&self.state.view, self.state.size),
            |p| p.to_screen,
        );
        let turn = self.state.view.screen_turn();
        let size = editor_box(&text, &placement, &to_screen, turn, 0.).size;
        let font = native::font(text.style.family.as_ref(), window);
        let color = text.style.paint.resolve(&self.palette);
        let run = TextRun {
            len: value.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window
            .text_system()
            .shape_line(value, px(size as f32), &[run], None);
        let width = f64::from(f32::from(shaped.width));
        let line = editor_box(&text, &placement, &to_screen, turn, width);
        let ring = vec![BoxShadow {
            color: self.palette.accent,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        }];
        let (commit, cancel) = (cx.entity(), cx.entity());
        let field = Styled::h(
            Input::new(&input).appearance(false),
            px(line.line_height as f32),
        )
        .w_full()
        .p(px(0.))
        .font_family(font.family)
        .text_size(px(line.size as f32))
        .line_height(px(line.line_height as f32))
        .text_color(color);
        Some(
            div()
                .absolute()
                .left(px(line.origin.x as f32))
                .top(px(line.origin.y as f32))
                .w(px((width + line.size) as f32))
                .h(px(line.line_height as f32))
                .bg(self.palette.surface)
                .shadow(ring)
                .occlude()
                .on_action(move |_: &Enter, _, cx| {
                    commit.update(cx, |this, cx| this.commit_text_edit(cx));
                })
                .on_action(move |_: &Escape, _, cx| {
                    cancel.update(cx, |this, cx| this.cancel_text_edit(cx));
                })
                .child(field)
                .into_any_element(),
        )
    }

    fn stats_line(&self) -> SharedString {
        let s = &self.stats;
        Text::CanvasStats.fill(&[
            ("items", &s.items_drawn),
            ("tiles", &format!("{}/{}", s.tiles_drawn, s.tiles_wanted)),
            ("labels", &s.labels_drawn),
            ("ms", &format!("{:.1}", s.plan_ms + s.paint_ms)),
        ])
    }
}

/// vello on the GPU where the `raster-gpu` feature is on, else on the CPU.
fn default_rasterizer() -> Arc<dyn Rasterizer> {
    #[cfg(feature = "raster-gpu")]
    return rasterizer_for(graphite_ui_view::GpuPreference::Auto);
    #[cfg(not(feature = "raster-gpu"))]
    Arc::new(crate::raster::VelloCpu::default())
}

#[cfg(feature = "raster-gpu")]
fn rasterizer_for(preference: graphite_ui_view::GpuPreference) -> Arc<dyn Rasterizer> {
    use graphite_ui_view::GpuPreference;
    match preference {
        GpuPreference::Auto => Arc::new(crate::gpu::VelloGpu::default()),
        forced => Arc::new(crate::gpu::VelloGpu::new(
            forced,
            Arc::new(crate::text::SystemText::new()),
        )),
    }
}

impl ViewInfo for CanvasView {
    fn zoom(&self) -> f64 {
        self.state.view.scale
    }
    fn units_per_pixel(&self) -> Option<f64> {
        Some(1. / self.state.view.scale)
    }
    fn quality(&self) -> Quality {
        let mut quality = self.quality.clone();
        if self.stats.items_dropped + self.stats.items_simplified > 0 {
            quality.push(
                "items",
                graphite_ui_view::Degraded::Reduced,
                graphite_ui_view::Cause::Other("lod".into()),
            );
        }
        if self.plan.as_ref().is_some_and(|p| p.preview) && self.view_items.1 > 0 {
            quality.push(
                "items",
                graphite_ui_view::Degraded::Deferred,
                graphite_ui_view::Cause::Budget,
            );
        }
        if let Some(RenderBackend::Cpu(_)) = self.backend {
            quality.push(
                "raster",
                graphite_ui_view::Degraded::Reduced,
                graphite_ui_view::Cause::CpuBackend,
            );
        }
        if self.stats.tiles_pending > 0 {
            quality.push(
                "tiles",
                graphite_ui_view::Degraded::Pending,
                graphite_ui_view::Cause::Other("raster".into()),
            );
        }
        quality
    }
    fn stats(&self) -> Vec<(SharedString, SharedString)> {
        vec![(SharedString::default(), self.stats_line())]
    }
}

fn cursor_style(cursor: HandleCursor) -> CursorStyle {
    match cursor {
        HandleCursor::Move => CursorStyle::ClosedHand,
        HandleCursor::ResizeRow => CursorStyle::ResizeUpDown,
        HandleCursor::ResizeColumn => CursorStyle::ResizeLeftRight,
        HandleCursor::ResizeDown => CursorStyle::ResizeUpLeftDownRight,
        HandleCursor::ResizeUp => CursorStyle::ResizeUpRightDownLeft,
        HandleCursor::Hand => CursorStyle::PointingHand,
        HandleCursor::Text => CursorStyle::IBeam,
        _ => CursorStyle::Crosshair,
    }
}

/// World to the canvas's logical pixels for `view`.
pub(crate) fn view_transform(view: &View2d, size: DVec2) -> DAffine2 {
    let linear = TileGrid::for_view(view, 1, 1.).linear();
    DAffine2::from_mat2_translation(linear, size / 2. - linear * view.center)
}

/// Where a whole-view raster made for `view` lies on the canvas now: moved
/// and scaled with the view, or over the whole canvas while it turns.
fn preview_rect(view: &View2d, size: DVec2, state: &CanvasState) -> WorldRect {
    let now = &state.view;
    let level = (view.rotation, view.aspect, view.y_up) == (now.rotation, now.aspect, now.y_up);
    if !level {
        return WorldRect::new(DVec2::ZERO, state.size);
    }
    let [a, b] = [DVec2::ZERO, size].map(|c| state.to_screen(view.to_world(c, size)));
    WorldRect::from_points([a, b])
}

/// Milliseconds one frame of a display refreshing every `interval` may
/// spend on each paced kind of work, the view having been still `still` seconds.
fn paced_ms(interval: Option<Duration>, still: f64) -> f64 {
    let frame = interval.map_or(FRAME_MS, |interval| interval.as_secs_f64() * 1e3);
    let moving = (frame * PACED_SHARE).clamp(PACED_MS.0, PACED_MS.1);
    if still < MOVED_S {
        moving
    } else {
        moving.max(RESTING_MS)
    }
}

/// How many new tiles a frame takes in when each costs `each` milliseconds
/// to hand to GPUI: at least one, so the tiles always arrive.
fn admitted(paced_ms: f64, each: f64) -> usize {
    ((paced_ms / each.max(1e-6)) as usize).max(1)
}

/// A pacer that affords next to nothing until tiles have been timed, so
/// that zooms stretch tiles until the rasteriser shows it keeps up.
fn cautious_pacer() -> PacerOptions {
    let mut options = PacerOptions::default();
    options.initial_units_per_ms = 1.;
    options.initial_overhead_ms = 0.;
    options
}

/// Leaves out the drawings smallest on screen until at most `budget`
/// remain, keeping draw order; how many it left out.
pub(crate) fn defer_smallest(
    layers: &mut [RasterLayer],
    budget: usize,
    to_screen: &DAffine2,
) -> usize {
    let total: usize = layers.iter().map(|l| l.drawings.len()).sum();
    if total <= budget {
        return 0;
    }
    let mut sizes: Vec<f64> = layers
        .iter()
        .flat_map(|l| &l.drawings)
        .map(|d| on_screen(d, to_screen))
        .collect();
    let cut = total - budget;
    let (_, smallest_kept, _) = sizes.select_nth_unstable_by(cut, f64::total_cmp);
    let floor = *smallest_kept;
    // Ties at the floor are kept in order until the budget is spent.
    let mut room = budget - sizes.iter().filter(|s| **s > floor).count();
    for layer in layers.iter_mut() {
        layer.drawings.retain(|d| {
            let size = on_screen(d, to_screen);
            size > floor
                || (size == floor && room > 0 && {
                    room -= 1;
                    true
                })
        });
    }
    cut
}

/// The larger side of a drawing's bounds on screen, in pixels.
fn on_screen(drawing: &Drawing, to_screen: &DAffine2) -> f64 {
    drawing.bounds().transform(to_screen).size().max_element()
}

/// `pose` turned and stretched as it is, centred on `bounds` and scaled so
/// that all of it fits `size` with a margin.
fn fit_turned(bounds: WorldRect, size: DVec2, pose: View2d) -> View2d {
    let mut view = View2d {
        center: bounds.center(),
        scale: 1.,
        ..pose
    };
    if bounds.is_empty() {
        return view;
    }
    let corners = [
        bounds.min,
        DVec2::new(bounds.max.x, bounds.min.y),
        bounds.max,
        DVec2::new(bounds.min.x, bounds.max.y),
    ];
    let seen = WorldRect::from_points(corners.map(|c| view.to_screen(c, size)));
    view.scale = (size * 0.9 / seen.size().max(DVec2::splat(1e-12))).min_element();
    view
}

/// Where the tile `at` of `grid` lies within `bounds`, on whole device pixels.
fn tile_rect(
    grid: &TileGrid,
    stretch: f64,
    offset: DVec2,
    at: IVec2,
    bounds: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let side = f64::from(grid.size);
    let corner = |by: IVec2| ((at + by).as_dvec2() * side * stretch + offset).round() / grid.pixel;
    image_at(
        bounds,
        WorldRect::new(corner(IVec2::ZERO), corner(IVec2::ONE)),
    )
}

/// A rectangle of logical pixels within `bounds`.
fn image_at(bounds: Bounds<Pixels>, rect: WorldRect) -> Bounds<Pixels> {
    Bounds::new(
        point(
            bounds.origin.x + px(rect.min.x as f32),
            bounds.origin.y + px(rect.min.y as f32),
        ),
        size(px(rect.size().x as f32), px(rect.size().y as f32)),
    )
}

fn image_of(pixels: TilePixels) -> Option<Arc<RenderImage>> {
    let image = RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

fn listen(view: &Entity<CanvasView>, hitbox: &Hitbox, window: &mut Window) {
    let origin = hitbox.bounds.origin;
    let local = move |p: Point<Pixels>| {
        DVec2::new(
            f32::from(p.x - origin.x).into(),
            f32::from(p.y - origin.y).into(),
        )
    };
    let relative = move |mut input: ViewInput, at: Point<Pixels>| {
        let at = local(at);
        match &mut input {
            ViewInput::Scroll(s) => s.position = at,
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
        if phase == DispatchPhase::Bubble
            && (area.is_hovered(window) || target.read(cx).pressed > 0)
        {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
        }
    });
    let target = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).pressed > 0 {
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

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let began = Instant::now();
        let current = palette();
        if current != self.palette {
            self.palette = current;
            self.revisions.all();
            self.plan = None;
        }
        if !self.hooks.is_empty() {
            let now = self.now();
            self.clock
                .advance(self.hooked.map_or(0., |then| now - then));
            let more = run_hooks(&mut self.hooks, &self.clock, &mut self.state);
            self.hooked = more.then_some(now);
            if more {
                window.request_animation_frame();
            }
        }
        self.collect_changes();
        if let Some(transition) = &self.transition {
            let now = self.now();
            let (view, done) = (transition.sample(now), transition.done(now));
            if done {
                self.transition = None;
            } else {
                window.request_animation_frame();
            }
            let view = self.constraint.constrain(view, self.state.size);
            if view != self.state.view {
                self.state.view = view;
                if done {
                    self.raster = RasterPose::of(&view);
                } else {
                    self.follow_raster(cx);
                }
                self.plan = None;
                cx.emit(CanvasEvent::ViewChanged(view));
            }
        }
        if let Some(last) = self.glide {
            let now = self.now();
            match self.inertia.step(now - last, &self.preset.nav) {
                Some(delta) if !graphite_ui::motion::reduced(cx) => {
                    self.glide = Some(now);
                    let mut next = self.state.view;
                    next.pan(delta);
                    self.apply_view(next, cx);
                    window.request_animation_frame();
                }
                _ => {
                    self.glide = None;
                    self.inertia.stop();
                }
            }
        }
        let (sized, painted) = (cx.entity(), cx.entity());
        let surface = canvas(
            move |bounds, window, cx| {
                let pixel = window.scale_factor();
                sized.update(cx, |this, cx| this.prepaint(bounds, pixel, cx));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                painted.update(cx, |this, cx| this.paint(bounds, window, cx));
                if let Some(cursor) = painted.read(cx).cursor() {
                    window.set_cursor_style(cursor_style(cursor), &hitbox);
                }
                listen(&painted, &hitbox, window);
            },
        )
        .absolute()
        .size_full();
        let editor = self.editor_element(window, cx);
        self.frame_work = began.elapsed().as_secs_f64() * 1e3;
        if self.options.minimap != self.minimap.is_some() {
            let canvas = cx.entity();
            self.minimap =
                (self.options.minimap).then(|| cx.new(|cx| crate::Minimap::new(&canvas, cx)));
        }
        let minimap = self
            .minimap
            .clone()
            .map(|map| div().occlude().w(px(MINIMAP.0)).h(px(MINIMAP.1)).child(map));
        let background = self.options.background.resolve(&self.palette);
        let metrics = theme::metrics();
        let stats = self
            .options
            .stats
            .then(|| StatsOverlay::new(ViewInfo::stats(self)));
        let badge = self.options.backend_badge.then(|| {
            let mut badge = QualityBadge::new("canvas-quality", ViewInfo::quality(self));
            if let Some(RenderBackend::Cpu(reason)) = &self.backend {
                badge = badge
                    .label(Text::CanvasCpu.get())
                    .tip(Text::CanvasCpuTip.fill(&[("reason", &reason.describe())]));
            }
            badge
        });
        let zoom = self.options.zoom_control.then(|| {
            let canvas = cx.entity();
            let control = ZoomControl::new("canvas-zoom")
                .zoom(self.state.view.scale)
                .on_command(move |id, _, cx| {
                    canvas.update(cx, |canvas, cx| canvas.run_command(id, cx));
                });
            div().occlude().child(control)
        });
        let scale_bar = self.options.scale_bar.clone().map(|unit| {
            let bar = ScaleBar::new(Some(1. / self.state.view.scale)).unit(unit);
            div()
                .px(px(metrics.s8))
                .py(px(metrics.s4))
                .rounded(px(metrics.radius))
                .border_1()
                .border_color(self.palette.border)
                .bg(self.palette.surface)
                .child(bar)
        });
        div()
            .track_focus(&self.focus)
            // Keys typed into the text editor are not the canvas's.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.state.editing.is_none() {
                    this.handle(event.into(), cx)
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if this.state.editing.is_none() {
                    this.handle(event.into(), cx)
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                if this.state.editing.is_none() {
                    this.handle(event.into(), cx)
                }
            }))
            .on_action(cx.listener(|this, action: &RunCommand, window, cx| {
                let undo = action.id == ids::UNDO;
                if let Some(history) = this
                    .history
                    .clone()
                    .filter(|_| undo || action.id == ids::REDO)
                {
                    // The step updates this canvas, so it runs once this update is done.
                    window.defer(cx, move |window, cx| {
                        if undo {
                            UndoStack::undo(&history, window, cx);
                        } else {
                            UndoStack::redo(&history, window, cx);
                        }
                    });
                } else if !this.run_command(&action.id, cx) {
                    cx.propagate();
                }
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(background)
            .child(surface)
            .children(editor)
            .child(corners(badge, zoom, scale_bar, minimap, stats))
    }
}

/// The canvas's own overlays in its corners, in rows and columns so that
/// none covers another at any size: a long statistics line shrinks the
/// space between, and the minimap stands above the statistics.
fn corners(
    top_left: Option<impl IntoElement>,
    top_right: Option<impl IntoElement>,
    bottom_left: Option<impl IntoElement>,
    minimap: Option<impl IntoElement>,
    stats: Option<impl IntoElement>,
) -> impl IntoElement {
    fn slot(name: &'static str, element: Option<impl IntoElement>) -> Option<impl IntoElement> {
        element.map(|element| div().debug_selector(|| name.into()).child(element))
    }
    let gap = px(theme::metrics().s8);
    let row = || div().flex().flex_none().gap(gap);
    div()
        .absolute()
        .size_full()
        .p(gap)
        .flex()
        .flex_col()
        .justify_between()
        .child(
            row()
                .items_start()
                .children(slot("canvas-badge", top_left))
                .child(div().flex_1())
                .children(slot("canvas-zoom", top_right)),
        )
        .child(
            row()
                .items_end()
                .children(slot("canvas-scale-bar", bottom_left))
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(theme::metrics().s4))
                        .children(slot("canvas-minimap", minimap))
                        .children(slot("canvas-stats", stats)),
                ),
        )
}

/// A canvas with GPUI elements laid over it: free children positioned by the
/// caller, and children anchored to world points that follow the view.
pub struct CanvasPane {
    view: Entity<CanvasView>,
    children: Vec<AnyElement>,
    anchored: Vec<(DVec2, AnyElement)>,
}

impl CanvasPane {
    pub fn new(view: &Entity<CanvasView>) -> Self {
        Self {
            view: view.clone(),
            children: Vec::new(),
            anchored: Vec::new(),
        }
    }
    /// Puts the top left corner of `element` where `world` is drawn; it is
    /// left out while that point is off the canvas.
    pub fn anchor(mut self, world: DVec2, element: impl IntoElement) -> Self {
        self.anchored.push((world, element.into_any_element()));
        self
    }
}

impl IntoElement for CanvasPane {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl ParentElement for CanvasPane {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for CanvasPane {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let view = self.view.read(cx);
        let frame = WorldRect::new(DVec2::ZERO, view.state.size);
        let anchored: Vec<_> = self
            .anchored
            .into_iter()
            .filter_map(|(world, element)| {
                let at = view.world_to_screen(world);
                frame.contains(at).then(|| {
                    div()
                        .absolute()
                        .left(px(at.x as f32))
                        .top(px(at.y as f32))
                        .child(element)
                })
            })
            .collect();
        div()
            .relative()
            .size_full()
            .child(self.view)
            .children(anchored)
            .children(self.children)
    }
}

/// Seconds to wait before planning again for a layer that asked at `at`.
/// A time still ahead is kept to within a few milliseconds, so a short
/// settle holds. One already past was due in the plan that reported it:
/// a layer that keeps reporting it would otherwise spin the canvas.
fn retry_delay(at: f64, now: f64) -> f64 {
    let wait = at - now;
    if wait > 0. { wait.max(0.004) } else { 0.05 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{ItemId, Rect};
    use crate::layer::ItemLayer;
    use crate::paint::{ShapeStyle, Stroke};
    use graphite_ui::UndoStack;
    use graphite_ui::gpui_kit::{
        Modifiers, MouseButton, ScrollDelta, TestAppContext, VisualTestContext,
    };

    #[test]
    fn live_frames_defer_the_smallest_and_previews_follow_the_view() {
        let square = |side: f64| {
            let mut painter = Painter::new();
            let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(side));
            painter.rect(rect, &ShapeStyle::filled(Token::Accent));
            Arc::new(painter.finish())
        };
        let layer = |sides: &[f64]| RasterLayer {
            opacity: 1.,
            drawings: sides.iter().map(|s| square(*s)).collect(),
        };
        let sides = |layers: &[RasterLayer]| -> Vec<Vec<f64>> {
            let side = |d: &Arc<Drawing>| d.bounds().size().x;
            layers
                .iter()
                .map(|l| l.drawings.iter().map(side).collect())
                .collect()
        };
        // (layers, budget, then what is left and how many were deferred)
        type Case = (Vec<Vec<f64>>, usize, Vec<Vec<f64>>, usize);
        let cases: [Case; 3] = [
            (vec![vec![1., 5.]], 5, vec![vec![1., 5.]], 0),
            (
                vec![vec![4., 1., 9.], vec![2., 8.]],
                3,
                vec![vec![4., 9.], vec![8.]],
                2,
            ),
            (vec![vec![3., 3., 3.]], 2, vec![vec![3., 3.]], 1),
        ];
        for (i, (given, budget, left, deferred)) in cases.into_iter().enumerate() {
            let mut layers: Vec<RasterLayer> = given.iter().map(|s| layer(s)).collect();
            let cut = defer_smallest(&mut layers, budget, &DAffine2::IDENTITY);
            assert_eq!((sides(&layers), cut), (left, deferred), "case {i}");
        }

        let state = CanvasState {
            size: DVec2::new(200., 100.),
            view: View2d {
                scale: 2.,
                ..View2d::default()
            },
            ..CanvasState::default()
        };
        let size = state.size;
        // (the view a preview was drawn for, then where it lies now)
        let cases = [
            (state.view, WorldRect::new(DVec2::ZERO, size)),
            (
                View2d::default(),
                WorldRect::new(DVec2::new(-100., -50.), DVec2::new(300., 150.)),
            ),
            (
                View2d {
                    rotation: 0.4,
                    ..View2d::default()
                },
                WorldRect::new(DVec2::ZERO, size),
            ),
        ];
        for (view, expected) in cases {
            assert_eq!(preview_rect(&view, size, &state), expected, "{view:?}");
        }
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn input_selects_zooms_and_pans(cx: &mut TestAppContext) {
        cx.update(graphite_ui::init);
        let mut layer = ItemLayer::new();
        for (id, x) in [(1, 0.), (2, 100.)] {
            let rect = WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 40., 40.));
            layer.insert(
                ItemId(id),
                Rect::new(rect, ShapeStyle::filled(Token::Accent)),
            );
        }
        let view = View2d {
            center: DVec2::new(70., 20.),
            ..View2d::default()
        };
        let (canvas, cx) = cx.add_window_view(|_, cx| {
            CanvasView::new(cx)
                .with_rasterizer(Arc::new(crate::raster::VelloCpu::default()))
                .with_view(view)
                .with_layer(LayerProps::new("items"), layer)
        });
        settle(cx);
        let read = |cx: &mut VisualTestContext| {
            canvas.read_with(cx, |c, _| (c.state.view, c.selection().rows().clone()))
        };
        let screen = |world: DVec2, cx: &mut VisualTestContext| {
            let at = canvas.read_with(cx, |c, _| c.world_to_screen(world));
            point(px(at.x as f32), px(at.y as f32))
        };
        let none = Modifiers::default();
        let key = |id| (LayerId(0), ItemId(id));

        let pressed = Rc::new(std::cell::Cell::new(None));
        let seen = pressed.clone();
        cx.update(|_, cx| {
            cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
                if let CanvasEvent::Pointer { input, world } = event
                    && matches!(input, ViewInput::Down { .. })
                {
                    seen.set(Some(*world));
                }
            })
            .detach()
        });
        let first = screen(DVec2::splat(20.), cx);
        cx.simulate_click(first, none);
        assert_eq!(
            read(cx).1.iter().copied().collect::<Vec<_>>(),
            vec![key(1)],
            "a click selects"
        );
        let world = pressed.get().expect("the press is reported");
        assert!(world.distance(DVec2::splat(20.)) < 1e-6, "in world units");
        let empty = screen(DVec2::new(70., 100.), cx);
        cx.simulate_click(empty, none);
        assert!(read(cx).1.is_empty(), "a click on nothing clears");

        let (from, to) = (
            screen(DVec2::new(-10., -10.), cx),
            screen(DVec2::new(150., 50.), cx),
        );
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(read(cx).1.len(), 2, "a box selects both");

        let anchor = DVec2::new(120., 30.);
        let at = screen(anchor, cx);
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..ScrollEvent::default()
        });
        settle(cx);
        let zoomed = read(cx).0;
        assert!(zoomed.scale > 1., "the wheel zooms in");
        let held = screen(anchor, cx);
        let slip = DVec2::new(
            f32::from(held.x - at.x).into(),
            f32::from(held.y - at.y).into(),
        )
        .length();
        assert!(slip < 0.5, "the point under the cursor moved {slip} px");

        let start = point(px(200.), px(200.));
        let end = point(px(230.), px(190.));
        cx.simulate_mouse_down(start, MouseButton::Middle, none);
        cx.simulate_mouse_move(end, MouseButton::Middle, none);
        cx.simulate_mouse_up(end, MouseButton::Middle, none);
        settle(cx);
        let panned = read(cx).0;
        let moved = (zoomed.center - panned.center) * zoomed.scale;
        assert!(
            moved.distance(DVec2::new(30., -10.)) < 1e-6,
            "middle drag pans {moved}"
        );
        let stats = canvas.read_with(cx, |c, _| c.stats());
        assert!(stats.tiles_wanted > 0 && stats.bands == 1, "{stats:?}");
        assert!(stats.items_drawn >= 2, "{stats:?}");
        // Past a tile's width only empty tiles start; the count is still
        // what is on screen.
        canvas.update(cx, |c, cx| {
            let mut next = *c.view();
            next.pan(DVec2::new(600., 0.));
            c.set_view(next, cx);
        });
        settle(cx);
        let stats = canvas.read_with(cx, |c, _| c.stats());
        assert!(stats.items_drawn >= 2, "{stats:?}");
    }

    #[gpui::test]
    fn corner_overlays_never_overlap(cx: &mut TestAppContext) {
        cx.update(graphite_ui::init);
        let options = CanvasOptions::default()
            .stats(true)
            .zoom_control(true)
            .scale_bar("mm")
            .minimap(true);
        let (_, cx) = cx.add_window_view(|_, cx| {
            CanvasView::new(cx)
                .with_options(options)
                .with_layer(LayerProps::new("items"), ItemLayer::new())
        });
        let names = [
            "canvas-zoom",
            "canvas-scale-bar",
            "canvas-minimap",
            "canvas-stats",
        ];
        for (width, height) in [(1280., 960.), (480., 260.)] {
            cx.simulate_resize(size(px(width), px(height)));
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

    /// Two 40 unit squares at x 0 and 100 in an editable layer, at scale 1.
    #[gpui::test]
    fn sources_load_off_the_ui_thread_and_hooks_run_while_they_ask(cx: &mut TestAppContext) {
        use crate::bitmap::{CanvasImage, ImageSampling};
        use crate::series::SampledLine;
        use crate::source::{SourceTile, TileContent, TileLayer, TilePyramid, TileSource};
        struct White(TilePyramid);
        impl TileSource for White {
            fn pyramid(&self) -> &TilePyramid {
                &self.0
            }
            fn load(&self, _: SourceTile, _: &Cancel) -> Result<TileContent, String> {
                let image = CanvasImage::from_rgba(2, 2, vec![255; 16]).ok_or("size")?;
                Ok(TileContent::Image(image, ImageSampling::Linear))
            }
        }
        struct Grow(LayerId);
        impl FrameHook<Space2d> for Grow {
            fn before_plan(&mut self, _: &Clock, state: &mut CanvasState) -> bool {
                let Some(line) = state.layer_mut::<SampledLine>(self.0) else {
                    return false;
                };
                let n = line.len();
                if n < 5 {
                    line.extend([DVec2::new(n as f64, 0.)]);
                }
                line.len() < 5
            }
        }
        cx.update(graphite_ui::init);
        let extent = WorldRect::new(DVec2::ZERO, DVec2::splat(1024.));
        let tiles = TileLayer::new(White(TilePyramid::halving(extent, 3, 256)));
        let line = SampledLine::new(Stroke::hairline(Token::Accent));
        let (canvas, cx) = cx.add_window_view(|_, cx| {
            CanvasView::new(cx)
                .with_layer(LayerProps::new("imagery"), tiles)
                .with_layer(LayerProps::new("series"), line)
        });
        canvas.update(cx, |c, cx| c.add_frame_hook(Grow(LayerId(1)), cx));
        for _ in 0..4 {
            settle(cx);
        }
        canvas.update(cx, |c, _| {
            let stats = c.stats();
            assert_eq!((stats.source_pending, stats.source_failed), (0, 0));
            assert!(c.quality().is_full(), "{:?}", c.quality());
            let line = c.layer::<SampledLine>(LayerId(1)).expect("the series");
            assert_eq!(line.len(), 5, "frames come while the hook asks");
        });
    }

    #[gpui::test]
    fn sheets_are_asked_of_their_source_and_answers_draw_again(cx: &mut TestAppContext) {
        use crate::bitmap::CanvasImage;
        use crate::sheets::{Sheet, SheetLayer, SheetReply, SheetRequest, SheetSource};
        use std::sync::Mutex;
        type Asked = Arc<Mutex<Vec<(SheetRequest, SheetReply)>>>;
        struct Queue(Asked);
        impl SheetSource for Queue {
            fn request(&self, request: SheetRequest, reply: SheetReply) {
                self.0.lock().unwrap().push((request, reply));
            }
        }
        cx.update(graphite_ui::init);
        let asked = Asked::default();
        let sheets = Sheet::column((0..500).map(|_| DVec2::new(400., 300.)), 20.);
        let layer = SheetLayer::new(Queue(asked.clone()), sheets);
        let (canvas, cx) = cx.add_window_view(|_, cx| {
            let view = View2d {
                center: DVec2::new(200., 150.),
                ..View2d::default()
            };
            CanvasView::new(cx)
                .with_layer(LayerProps::new("sheets"), layer)
                .with_view(view)
        });
        settle(cx);
        let pending = canvas.update(cx, |c, _| c.stats().source_pending);
        let waiting: Vec<_> = std::mem::take(&mut *asked.lock().unwrap());
        assert!(pending > 0 && waiting.len() < 40, "only sheets in view");
        // Answered off the UI thread, the canvas draws again by itself.
        let notified = Rc::new(std::cell::Cell::new(false));
        let seen = notified.clone();
        cx.update(|_, cx| cx.observe(&canvas, move |_, _| seen.set(true)).detach());
        let answers = cx.executor().spawn(async move {
            for (request, reply) in waiting {
                let bytes = vec![255; (request.width * request.height * 4) as usize];
                reply.finish(CanvasImage::from_bgra(request.width, request.height, bytes).unwrap());
            }
        });
        answers.detach();
        cx.run_until_parked();
        assert!(notified.get(), "it asked for a frame");
        settle(cx);
        canvas.update(cx, |c, _| {
            assert_eq!(c.stats().source_pending, 0);
            assert!(c.quality().is_full(), "{:?}", c.quality());
        });
    }

    #[gpui::test]
    fn ink_reports_timed_samples_and_commits_on_release(cx: &mut TestAppContext) {
        let (canvas, cx) = scene(cx);
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
                if matches!(
                    event,
                    CanvasEvent::InkSample(_) | CanvasEvent::InkCommitted(_)
                ) {
                    seen.borrow_mut().push(event.clone());
                }
            })
            .detach()
        });
        canvas.update(cx, |c, cx| {
            c.set_tool(Box::new(crate::ink::InkTool::default()), cx)
        });
        let none = Modifiers::none();
        let path = [(10., 60.), (30., 70.), (50., 65.)].map(|(x, y)| point(px(x), px(y)));
        cx.simulate_mouse_down(path[0], MouseButton::Left, none);
        cx.simulate_mouse_move(path[1], MouseButton::Left, none);
        cx.simulate_mouse_move(path[2], MouseButton::Left, none);
        cx.simulate_mouse_up(path[2], MouseButton::Left, none);
        let events = events.borrow();
        let samples = events
            .iter()
            .filter(|e| matches!(e, CanvasEvent::InkSample(_)))
            .count();
        let Some(CanvasEvent::InkCommitted(stroke)) = events.last() else {
            panic!("committed last: {events:?}");
        };
        assert_eq!(
            (samples, stroke.len()),
            (4, 3),
            "the release repeats the last point"
        );
        assert!(stroke.windows(2).all(|w| w[0].time <= w[1].time));
        canvas.update(cx, |c, _| assert!(c.state().overlay.is_none()));
    }

    fn scene(cx: &mut TestAppContext) -> (Entity<CanvasView>, &mut VisualTestContext) {
        cx.update(graphite_ui::init);
        let mut layer = ItemLayer::new();
        for (id, x) in [(1, 0.), (2, 100.)] {
            let rect = WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 40., 40.));
            layer.insert(
                ItemId(id),
                Rect::new(rect, ShapeStyle::filled(Token::Accent)),
            );
        }
        let view = View2d {
            center: DVec2::new(70., 20.),
            ..View2d::default()
        };
        let (canvas, cx) = cx.add_window_view(|_, cx| {
            CanvasView::new(cx)
                .with_view(view)
                .with_layer(LayerProps::new("items"), layer)
        });
        settle(cx);
        (canvas, cx)
    }

    #[gpui::test]
    fn snapshots_draw_a_region_at_any_size(cx: &mut TestAppContext) {
        let (canvas, cx) = scene(cx);
        let origin = canvas.read_with(cx, |c, _| c.world_to_screen(DVec2::ZERO));
        let accent = theme::palette().accent.to_rgb();
        // (transparent, then the alpha between the items)
        for (transparent, gap) in [(false, 255), (true, 0)] {
            let mut options = SnapshotOptions::default();
            options.region = Some([origin.x, origin.y, 140., 40.]);
            (options.size, options.scale, options.transparent) = (Some((70, 20)), 4., transparent);
            let job = cx.update(|_, cx| canvas.read(cx).snapshot(&options, cx));
            let taken = Rc::new(std::cell::RefCell::new(None));
            let into = taken.clone();
            cx.update(|_, cx| {
                cx.spawn(async move |_| *into.borrow_mut() = job.await)
                    .detach()
            });
            cx.run_until_parked();
            let image = taken.borrow_mut().take().expect("a snapshot");
            assert_eq!(image.dimensions(), (280, 80));
            // World (20, 20) is inside the first item; (70, 20) is between them.
            let item = image.get_pixel(40, 40).0;
            let expected = [accent.r, accent.g, accent.b].map(|c| (c * 255.).round() as u8);
            assert!(
                item[..3]
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| a.abs_diff(b) <= 2)
            );
            assert_eq!(image.get_pixel(140, 40).0[3], gap, "{transparent}");
        }
    }

    fn at(canvas: &Entity<CanvasView>, world: DVec2, cx: &mut VisualTestContext) -> Point<Pixels> {
        let p = canvas.read_with(cx, |c, _| c.world_to_screen(world));
        point(px(p.x as f32), px(p.y as f32))
    }

    fn bounds(canvas: &Entity<CanvasView>, id: u64, cx: &mut VisualTestContext) -> WorldRect {
        canvas.read_with(cx, |c, _| {
            c.state.item_bounds((LayerId(0), ItemId(id))).unwrap()
        })
    }

    #[gpui::test]
    fn gestures_edit_items_through_transactions_and_history(cx: &mut TestAppContext) {
        let (canvas, cx) = scene(cx);
        let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
                if matches!(
                    event,
                    CanvasEvent::Edited(_) | CanvasEvent::EditRequested(_)
                ) {
                    seen.borrow_mut().push(event.clone());
                }
            })
            .detach()
        });
        canvas.update(cx, |c, _| {
            c.set_history(Some(history.clone()));
            c.state.snap_enabled = false;
        });
        let none = Modifiers::default();
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let square =
            |x: f64, y: f64, side: DVec2| WorldRect::new(DVec2::new(x, y), DVec2::new(x, y) + side);
        let side = DVec2::splat(40.);
        // (name, select first, press, release, modifiers, item, its bounds after, event)
        type Case = (
            &'static str,
            Vec<u64>,
            DVec2,
            DVec2,
            Modifiers,
            u64,
            WorldRect,
            &'static str,
        );
        let cases: Vec<Case> = vec![
            (
                "drag an item moves it",
                vec![],
                DVec2::new(20., 20.),
                DVec2::new(50., 27.),
                none,
                1,
                square(30., 7., side),
                "edited",
            ),
            (
                "a corner handle reshapes it",
                vec![1],
                DVec2::new(70., 47.),
                DVec2::new(90., 60.),
                none,
                1,
                WorldRect::new(DVec2::new(30., 7.), DVec2::new(90., 60.)),
                "edited",
            ),
            (
                "the box of two resizes both",
                vec![1, 2],
                DVec2::new(140., 60.),
                DVec2::new(250., 60.),
                none,
                2,
                square(170., 0., DVec2::new(80., 40.)),
                "edited",
            ),
            (
                "alt drag asks for copies",
                vec![],
                DVec2::new(240., 20.),
                DVec2::new(240., 120.),
                alt,
                2,
                square(170., 0., DVec2::new(80., 40.)),
                "requested",
            ),
        ];
        for (name, select, from, to, modifiers, id, expected, event) in cases {
            canvas.update(cx, |c, cx| {
                let keys: Vec<ItemKey> = select.iter().map(|i| (LayerId(0), ItemId(*i))).collect();
                c.select(SelectOp::Replace, &keys, cx);
            });
            settle(cx);
            let (a, b) = (at(&canvas, from, cx), at(&canvas, to, cx));
            cx.simulate_mouse_down(a, MouseButton::Left, modifiers);
            cx.simulate_mouse_move(b, MouseButton::Left, modifiers);
            let lifted = canvas.read_with(cx, |c, _| {
                c.state.hidden.values().map(Vec::len).sum::<usize>()
            });
            assert!(lifted > 0, "{name}: lifted out of the tiles while dragged");
            cx.simulate_mouse_up(b, MouseButton::Left, modifiers);
            settle(cx);
            assert!(
                canvas.read_with(cx, |c, _| c.state.hidden.is_empty()),
                "{name}: back in the tiles"
            );
            let found = bounds(&canvas, id, cx);
            assert!(
                (found.min - expected.min).length() < 1e-6
                    && (found.max - expected.max).length() < 1e-6,
                "{name}: {found:?}"
            );
            let last = events.borrow().last().cloned();
            let kind = match last {
                Some(CanvasEvent::Edited(_)) => "edited",
                Some(CanvasEvent::EditRequested(_)) => "requested",
                _ => "none",
            };
            assert_eq!(kind, event, "{name}");
        }
        // Two nudges are one step; undo walks back gesture by gesture.
        canvas.update(cx, |c, cx| {
            c.select(SelectOp::Replace, &[(LayerId(0), ItemId(1))], cx);
            c.run_command(ids::NUDGE_RIGHT, cx);
            c.run_command(ids::NUDGE_RIGHT_FAR, cx);
        });
        assert_eq!(bounds(&canvas, 1, cx).min, DVec2::new(41., 7.));
        let steps = history.read_with(cx, |h, _| h.position());
        assert_eq!(steps, 4, "move, reshape, resize and one nudge step");
        for (undone, x) in [(1, 30.), (2, 30.), (3, 30.), (4, 0.)] {
            cx.update(|window, cx| UndoStack::undo(&history, window, cx));
            assert_eq!(bounds(&canvas, 1, cx).min.x, x, "after {undone} undos");
        }
        cx.update(|window, cx| UndoStack::redo(&history, window, cx));
        assert_eq!(bounds(&canvas, 1, cx).min.x, 30., "redo moves again");
    }

    /// Tiles that finish together reach GPUI a few a frame, each frame
    /// asking for the next, so no frame uploads a whole view of them; once
    /// the view rests, a slow display's frames take more of them.
    #[gpui::test]
    fn finished_tiles_are_uploaded_within_the_frame_budget(cx: &mut TestAppContext) {
        let hz = |hz: f64| Some(Duration::from_secs_f64(1. / hz));
        // (display, seconds the view has been still, milliseconds a new
        // tile costs, paced milliseconds, tiles a frame)
        for (interval, still, each, paced, tiles) in [
            (None, 0., 1., 3.2, 3),
            (hz(360.), 0., 0.5, 1.5, 3),
            (hz(360.), 0., 9., 1.5, 1),
            (hz(30.), 0., 0.25, 4., 16),
            (hz(30.), 0.04, 0.5, 4., 8),
            (hz(30.), 0.06, 0.5, 8., 16),
            (hz(360.), 1., 9., 8., 1),
            (None, 1., 1., 8., 8),
        ] {
            assert_eq!(paced_ms(interval, still), paced, "{interval:?} {still} s");
            assert_eq!(admitted(paced, each), tiles, "{interval:?} at {each} ms");
        }
        cx.update(graphite_ui::init);
        let mut layer = ItemLayer::new();
        let sheet = WorldRect::new(DVec2::ZERO, DVec2::splat(4000.));
        layer.insert(
            ItemId(1),
            Rect::new(sheet, ShapeStyle::filled(Token::Accent)),
        );
        let (canvas, cx) = cx.add_window_view(|_, cx| {
            let mut options = CanvasOptions::default().tile_size(256);
            options.cache.max_in_flight = 16;
            CanvasView::new(cx)
                .with_options(options)
                .with_layer(LayerProps::new("items"), layer)
        });
        settle(cx);
        let before = canvas.read_with(cx, |c, _| c.stats().tiles_uploaded);
        canvas.update(cx, |c, cx| {
            let mut view = *c.view();
            view.scale *= 3.;
            c.set_view(view, cx);
            c.upload_ms.0 = 1.;
            let area = c.state.size;
            let bounds = Bounds::new(
                point(px(0.), px(0.)),
                size(px(area.x as f32), px(area.y as f32)),
            );
            c.prepare(bounds, c.pixel as f32, cx);
            // Moving for as long as the test takes.
            c.moved.1 = f64::INFINITY;
            let asked: Vec<TileKey> = (c.plan.iter().flat_map(|plan| &plan.bands))
                .flat_map(|band| match band {
                    Band::Tiles { keys, .. } => keys.clone(),
                    Band::Native { .. } => Vec::new(),
                })
                .filter(|key| c.tiles.status(key) == Some(LoadStatus::Pending))
                .collect();
            assert!(asked.len() > 6, "{} tiles in flight", asked.len());
            for key in asked {
                let pixels = TilePixels {
                    width: 256,
                    height: 256,
                    bgra: vec![255; 256 * 256 * 4],
                };
                c.finish_tile(key, Some(pixels), Counts::default(), 0., cx);
            }
        });
        let (stats, held) = canvas.read_with(cx, |c, _| (c.stats(), c.tiles.bytes()));
        assert_eq!(stats.tiles_uploaded - before, 3, "one frame's share");
        let waiting = canvas.read_with(cx, |c, _| c.finished.len());
        assert!(waiting > 0);
        assert_eq!(
            stats.cache_bytes,
            held + waiting * 256 * 256 * 4,
            "tiles waiting count as held"
        );
        cx.run_until_parked();
        let stats = canvas.read_with(cx, |c, _| c.stats());
        assert!(stats.tiles_uploaded - before > 6 && stats.tiles_pending == 0);
    }

    /// The canvas reports each size it is laid out at, the first included,
    /// with no frame callback, and shows a tool's pointer before the
    /// application's.
    #[gpui::test]
    fn sizes_are_reported_and_the_cursor_shown_can_be_read(cx: &mut TestAppContext) {
        cx.update(graphite_ui::init);
        let sizes = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = sizes.clone();
        let (canvas, cx) = cx.add_window_view(|_, cx| {
            cx.subscribe(&cx.entity(), move |_, _, event: &CanvasEvent, _| {
                if let CanvasEvent::Resized(size) = event {
                    seen.borrow_mut().push(*size);
                }
            })
            .detach();
            CanvasView::new(cx)
        });
        cx.run_until_parked();
        let first = canvas.read_with(cx, |c, _| c.viewport_size());
        assert_eq!(*sizes.borrow(), [first]);
        cx.simulate_resize(size(px(640.), px(480.)));
        cx.run_until_parked();
        assert_eq!(*sizes.borrow(), [first, DVec2::new(640., 480.)]);

        use HandleCursor::{Hand, Move, Text};
        // (the application's, the tool's, shown)
        for (given, tool, shown) in [
            (None, None, None),
            (Some(Text), None, Some(Text)),
            (Some(Hand), Some(Move), Some(Move)),
            (None, Some(Move), Some(Move)),
        ] {
            canvas.update(cx, |c, cx| {
                c.set_cursor(given, cx);
                c.tools_mut().1.set_cursor(tool);
            });
            let cursor = canvas.read_with(cx, |c, _| c.cursor());
            assert_eq!(cursor, shown, "{given:?} under {tool:?}");
        }
    }

    #[test]
    fn a_wake_already_due_does_not_spin() {
        // (due, now, seconds waited)
        for (at, now, wait) in [
            (1.1, 1., 0.1),
            (1.002, 1., 0.004),
            (1., 1., 0.05),
            (0.5, 1., 0.05),
        ] {
            assert!((retry_delay(at, now) - wait).abs() < 1e-9, "{at} at {now}");
        }
    }

    #[gpui::test]
    fn shapes_and_measurements_land_on_snapped_points(cx: &mut TestAppContext) {
        use crate::draw::{DrawKind, DrawTool};
        use crate::measure::{Calibration, MeasureKind, MeasureTool};
        let (canvas, cx) = scene(cx);
        let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
        let events = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
                if matches!(event, CanvasEvent::Drawn(_) | CanvasEvent::Measured(_)) {
                    seen.borrow_mut().push(event.clone());
                }
            })
            .detach()
        });
        let p = DVec2::new;
        // One wall under the two squares of the scene, crossed by another.
        let walls = [[p(0., 60.), p(100., 60.)], [p(80., 50.), p(80., 90.)]];
        canvas.update(cx, |c, _| {
            c.set_history(Some(history.clone()));
            let index = Arc::new(SegmentIndex::new(walls));
            c.set_segments(7, index, DAffine2::IDENTITY);
        });
        settle(cx);
        let none = graphite_ui_view::Modifiers::NONE;
        let shift = graphite_ui_view::Modifiers::SHIFT;
        let alt = graphite_ui_view::Modifiers::ALT;
        type Step = (DVec2, graphite_ui_view::Modifiers, usize);
        // Presses and releases at world points; a release far from its
        // press is a drag. `clicks` of zero is the Enter key.
        let play =
            |tool: Option<Box<dyn Tool<Space2d>>>, steps: &[Step], cx: &mut VisualTestContext| {
                canvas.update(cx, |c, cx| {
                    if let Some(tool) = tool {
                        c.set_tool(tool, cx);
                    }
                    for &(world, modifiers, clicks) in steps {
                        let position = c.world_to_screen(world);
                        if clicks == 0 {
                            let key = "enter".into();
                            c.input(ViewInput::KeyDown { key, modifiers }, cx);
                            continue;
                        }
                        c.input(
                            ViewInput::Move {
                                position,
                                modifiers,
                            },
                            cx,
                        );
                        let button = graphite_ui_view::Button::Left;
                        c.input(
                            ViewInput::Down {
                                button,
                                position,
                                modifiers,
                                clicks,
                            },
                            cx,
                        );
                        c.input(
                            ViewInput::Up {
                                button,
                                position,
                                modifiers,
                            },
                            cx,
                        );
                    }
                });
                events.borrow().last().cloned()
            };
        let draw =
            |kind| Some(Box::new(DrawTool::new(kind).layer(LayerId(0))) as Box<dyn Tool<Space2d>>);
        // (kind, steps, points drawn)
        let shapes: Vec<(DrawKind, Vec<Step>, Vec<DVec2>)> = vec![
            (
                DrawKind::Line,
                vec![(p(1., 61.), none, 1), (p(50.5, 61.), none, 1)],
                vec![p(0., 60.), p(50., 60.)],
            ),
            (
                DrawKind::Line,
                vec![(p(79., 61.), none, 1), (p(60., 90.), shift, 1)],
                vec![p(80., 60.), p(55., 85.)],
            ),
            (
                DrawKind::Polygon,
                vec![
                    (p(10., 100.), none, 1),
                    (p(90., 100.), none, 1),
                    (p(90., 130.), none, 1),
                    (p(90., 130.), none, 2),
                ],
                vec![p(10., 100.), p(90., 100.), p(90., 130.)],
            ),
            (
                DrawKind::Rectangle,
                vec![(p(120., 100.), none, 1), (p(160., 70.), shift, 1)],
                vec![p(120., 100.), p(160., 60.)],
            ),
        ];
        for (i, (kind, steps, points)) in shapes.into_iter().enumerate() {
            let key = (LayerId(0), ItemId(3 + i as u64));
            let Some(CanvasEvent::Drawn(drawn)) = play(draw(kind), &steps, cx) else {
                panic!("{kind:?}: no shape drawn");
            };
            assert_eq!((drawn.kind, drawn.item), (kind, Some(key)));
            let off = drawn
                .points
                .iter()
                .zip(&points)
                .map(|(a, b)| a.distance(*b));
            assert!(
                drawn.points.len() == points.len() && off.fold(0., f64::max) < 1e-9,
                "{kind:?}: {:?}",
                drawn.points
            );
            let found = canvas.read_with(cx, |c, _| c.state.item_bounds(key));
            assert_eq!(found, Some(WorldRect::from_points(points)), "{kind:?}");
        }
        assert_eq!(history.read_with(cx, |h, _| h.position()), 4);
        let last = (LayerId(0), ItemId(6));
        cx.update(|window, cx| UndoStack::undo(&history, window, cx));
        assert!(canvas.read_with(cx, |c, _| c.state.item(last).is_none()));
        cx.update(|window, cx| UndoStack::redo(&history, window, cx));
        assert!(canvas.read_with(cx, |c, _| c.state.item(last).is_some()));

        // Line work that arrives while a tool is up snaps its next point.
        canvas.update(cx, |c, cx| {
            c.set_tool(draw(DrawKind::Line).expect("a tool"), cx);
            let late = Arc::new(SegmentIndex::new([[p(300., 300.), p(340., 300.)]]));
            c.set_segments(8, late, DAffine2::IDENTITY);
        });
        let steps = [(p(301., 301.), none, 1), (p(339.5, 301.), none, 1)];
        let Some(CanvasEvent::Drawn(drawn)) = play(None, &steps, cx) else {
            panic!("no line drawn");
        };
        assert_eq!(drawn.points, [p(300., 300.), p(340., 300.)]);

        // A shortcut that takes Backspace or Enter still reaches the path
        // being drawn, and the path shows at once, before its tiles do.
        let corners = [p(40., 200.), p(80., 200.), p(80., 240.)];
        settle(cx);
        play(
            draw(DrawKind::Polyline),
            &corners.map(|at| (at, none, 1)),
            cx,
        );
        canvas.update(cx, |c, cx| {
            assert!(c.run_command(ids::DELETE, cx), "a point is taken back");
            assert!(c.run_command(ids::EDIT_TEXT, cx), "the path ends");
            assert!(!c.tool_key("enter", none, cx), "no path is left to end");
        });
        let Some(CanvasEvent::Drawn(drawn)) = events.borrow().last().cloned() else {
            panic!("no path drawn");
        };
        assert_eq!(drawn.points, corners[..2]);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(canvas.read_with(cx, |c, _| c.stats().items_bridged), 1);
        settle(cx);
        assert_eq!(canvas.read_with(cx, |c, _| c.stats().items_bridged), 0);

        // A removed item leaves in the frame of its removal: where it was
        // is drawn from the layers until its tiles are drawn without it.
        let (layer, id) = drawn.item.expect("the path is in its layer");
        canvas.update(cx, |c, cx| {
            c.apply_transaction(layer, &[ItemOp::remove(id)], cx)
                .expect("the layer takes edits");
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(canvas.read_with(cx, |c, _| c.stats().areas_patched), 1);
        settle(cx);
        assert_eq!(canvas.read_with(cx, |c, _| c.stats().areas_patched), 0);

        let half = Calibration::uniform(0.5);
        let measure =
            |kind| Some(Box::new(MeasureTool::new(kind).scale(half)) as Box<dyn Tool<Space2d>>);
        let ring = |x: f64, y: f64, side: f64, close: graphite_ui_view::Modifiers| {
            vec![
                (p(x, y), none, 1),
                (p(x + side, y), none, 1),
                (p(x + side, y + side), none, 1),
                (p(x, y + side), none, 1),
                (p(x, y + side), close, 0),
            ]
        };
        // (kind, steps, points measured, holes, value)
        let measured: Vec<(MeasureKind, Vec<Step>, usize, usize, f64)> = vec![
            (
                MeasureKind::Length,
                vec![(p(1., 59.), none, 1), (p(80.6, 60.7), none, 1)],
                2,
                0,
                40.,
            ),
            (
                MeasureKind::Area,
                [ring(200., 200., 40., alt), ring(210., 210., 20., none)].concat(),
                4,
                1,
                300.,
            ),
            (
                MeasureKind::Count,
                vec![
                    (p(200., 300.), none, 1),
                    (p(210., 300.), none, 1),
                    (p(210., 300.), none, 0),
                ],
                2,
                0,
                2.,
            ),
        ];
        for (kind, steps, points, holes, value) in measured {
            let Some(CanvasEvent::Measured(m)) = play(measure(kind), &steps, cx) else {
                panic!("{kind:?}: nothing measured");
            };
            assert_eq!(
                (m.kind, m.points.len(), m.holes.len()),
                (kind, points, holes)
            );
            let got = m.value(&half).unwrap_or(f64::NAN);
            assert!((got - value).abs() < 1e-9, "{kind:?}: {got}");
        }
        canvas.update(cx, |c, _| assert!(c.state().overlay.is_none()));
    }

    #[gpui::test]
    fn moves_snap_and_cancel_walks_back(cx: &mut TestAppContext) {
        let (canvas, cx) = scene(cx);
        canvas.update(cx, |c, cx| {
            c.add_layer(
                LayerProps::new("grid"),
                crate::grid::GridLayer::default(),
                cx,
            );
        });
        settle(cx);
        let step = canvas
            .read_with(cx, |c, _| c.state.grid_step())
            .expect("a grid");
        let none = Modifiers::default();
        let (a, b) = (
            at(&canvas, DVec2::splat(20.), cx),
            at(&canvas, DVec2::new(20. + step + 2., 20.), cx),
        );
        cx.simulate_mouse_down(a, MouseButton::Left, none);
        cx.simulate_mouse_move(b, MouseButton::Left, none);
        cx.simulate_mouse_up(b, MouseButton::Left, none);
        settle(cx);
        assert_eq!(
            bounds(&canvas, 1, cx).min,
            DVec2::new(step, 0.),
            "snapped to the grid"
        );

        // (setup, expected step, then selected, then tools pushed)
        let middle = at(&canvas, DVec2::new(300., 300.), cx);
        let start = canvas.read_with(cx, |c, _| c.state.view);
        cx.simulate_mouse_down(middle, MouseButton::Middle, none);
        cx.simulate_mouse_move(
            point(middle.x + px(40.), middle.y),
            MouseButton::Middle,
            none,
        );
        assert_ne!(
            canvas.read_with(cx, |c, _| c.state.view),
            start,
            "a middle drag pans"
        );
        canvas.update(cx, |c, cx| {
            c.select(SelectOp::Replace, &[(LayerId(0), ItemId(1))], cx);
            c.run_command(ids::TOOL_ZOOM, cx);
        });
        for (step, view_back, tool, selected) in [
            (CancelStep::Gesture, true, "canvas.zoom", true),
            (CancelStep::Tool, true, "canvas.select", true),
            (CancelStep::Selection, true, "canvas.select", false),
        ] {
            let done = canvas.update(cx, |c, cx| c.cancel(cx));
            let (view, active, any) = canvas.read_with(cx, |c, _| {
                (
                    c.state.view,
                    c.tools.active().id().to_owned(),
                    !c.state.selection.is_empty(),
                )
            });
            assert_eq!(done, step);
            assert_eq!(view == start, view_back, "{step:?}");
            assert_eq!((active.as_str(), any), (tool, selected), "{step:?}");
        }
        cx.simulate_mouse_up(middle, MouseButton::Middle, none);
    }

    #[gpui::test]
    fn text_edits_in_place_and_reports_commits(cx: &mut TestAppContext) {
        let (canvas, cx) = scene(cx);
        let label = DVec2::new(20., 80.);
        let mut labels = ItemLayer::new();
        labels.insert(
            ItemId(7),
            crate::item::Label::new("Valve", label, Default::default()),
        );
        let key = canvas.update(cx, |c, cx| {
            (
                c.add_layer(LayerProps::new("labels"), labels, cx),
                ItemId(7),
            )
        });
        settle(cx);
        let edits = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = edits.clone();
        cx.update(|_, cx| {
            cx.subscribe(&canvas, move |_, event: &CanvasEvent, _| {
                if let CanvasEvent::TextEdited { item, text, .. } = event {
                    seen.borrow_mut().push((*item, text.to_string()));
                }
            })
            .detach()
        });
        let none = Modifiers::default();
        let double_click = |cx: &mut VisualTestContext| {
            let position = at(&canvas, label, cx);
            for click_count in [1, 2] {
                let (button, modifiers) = (MouseButton::Left, none);
                cx.simulate_event(MouseDownEvent {
                    button,
                    position,
                    modifiers,
                    click_count,
                    first_mouse: false,
                });
                cx.simulate_event(MouseUpEvent {
                    button,
                    position,
                    modifiers,
                    click_count,
                });
            }
        };
        let f2 = |cx: &mut VisualTestContext| {
            canvas.update(cx, |c, cx| {
                c.select(SelectOp::Replace, &[key], cx);
                c.run_command(ids::EDIT_TEXT, cx);
            });
        };
        let elsewhere = |cx: &mut VisualTestContext| {
            let position = at(&canvas, DVec2::new(160., 120.), cx);
            cx.simulate_click(position, none);
        };
        // (name, how it opens, what is typed, how it closes, the text reported)
        type Case = (
            &'static str,
            bool,
            Option<&'static str>,
            &'static str,
            Option<&'static str>,
        );
        let cases: [Case; 4] = [
            (
                "double click, type, Enter",
                true,
                Some("Gate valve"),
                "enter",
                Some("Gate valve"),
            ),
            ("F2 then Escape", false, Some("Check valve"), "escape", None),
            ("Enter on the same text", false, None, "enter", None),
            (
                "a click away commits",
                true,
                Some("Relief valve"),
                "click",
                Some("Relief valve"),
            ),
        ];
        for (name, by_mouse, typed, close, reported) in cases {
            edits.borrow_mut().clear();
            if by_mouse {
                double_click(cx);
            } else {
                f2(cx);
            }
            settle(cx);
            let (open, hidden) = canvas.read_with(cx, |c, _| {
                (
                    c.text_editing().map(|(k, _)| k),
                    c.state.hidden.contains_key(&key.0),
                )
            });
            assert_eq!(open, Some(key), "{name}: the editor opens");
            assert!(hidden, "{name}: the label leaves the plan");
            let changed =
                |cx: &mut VisualTestContext| canvas.read_with(cx, |c, cx| c.text_edit_changed(cx));
            assert!(!changed(cx), "{name}: untouched as it opens");
            if let Some(text) = typed {
                cx.simulate_input(text);
            }
            assert_eq!(
                changed(cx),
                typed.is_some(),
                "{name}: changed once typed in"
            );
            match close {
                "click" => elsewhere(cx),
                keys => cx.simulate_keystrokes(keys),
            }
            settle(cx);
            let (open, hidden) = canvas.read_with(cx, |c, _| {
                (c.text_editing(), c.state.hidden.contains_key(&key.0))
            });
            assert!(open.is_none() && !hidden, "{name}: closed and back");
            let expected: Vec<_> = reported.map(|t| (key, t.to_owned())).into_iter().collect();
            assert_eq!(*edits.borrow(), expected, "{name}");
            assert_eq!(
                canvas.read_with(cx, |c, _| c
                    .state
                    .item(key)
                    .map(|(i, _)| { i.editable_text(Part::BODY).map(|t| t.text) })),
                Some(Some("Valve".into())),
                "{name}: the canvas leaves the item to the application"
            );
        }
        // Until it has rendered, the editor holds the last edit's text: a
        // commit that early reports nothing.
        edits.borrow_mut().clear();
        let changed = canvas.update(cx, |c, cx| {
            c.edit_text(key, Part::BODY, cx);
            let changed = c.text_edit_changed(cx);
            c.commit_text_edit(cx);
            changed
        });
        settle(cx);
        assert!(!changed, "untouched before its first render");
        assert_eq!(*edits.borrow(), [], "committed before its first render");
        f2(cx);
        let step = canvas.update(cx, |c, cx| c.cancel(cx));
        assert_eq!(
            step,
            CancelStep::Gesture,
            "view.cancel closes the editor first"
        );
        assert!(canvas.read_with(cx, |c, _| c.text_editing().is_none()));
    }

    /// What the focused canvas tells menus and toolbars of each command, as
    /// the selection, the history, snapping and the tool change.
    #[gpui::test]
    fn command_state_follows_the_canvas(cx: &mut TestAppContext) {
        let (canvas, cx) = scene(cx);
        let history = cx.update(|_, cx| cx.new(|_| UndoStack::new()));
        cx.update(|window, cx| {
            Commands::register(crate::commands(&presets::default()), cx).detach();
            let focus = canvas.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        let one = [(LayerId(0), ItemId(1))];
        type Step = fn(&mut CanvasView, &[ItemKey], &mut Context<CanvasView>);
        let nothing: Step = |_, _, _| {};
        let select: Step = |c, keys, cx| c.select(SelectOp::Replace, keys, cx);
        let nudge: Step = |c, _, cx| _ = c.run_command(ids::NUDGE_RIGHT, cx);
        let snap_off: Step = |c, _, cx| _ = c.run_command(actions::TOGGLE_SNAP, cx);
        let pan: Step = |c, _, cx| _ = c.run_command(ids::TOOL_PAN, cx);
        // (after, command, enabled, checked)
        let rows: [(Step, &str, bool, Option<bool>); 12] = [
            (nothing, ids::DELETE, false, None),
            (nothing, ids::EDIT_TEXT, false, None),
            (nothing, ids::UNDO, false, None),
            (nothing, actions::TOGGLE_SNAP, true, Some(true)),
            (nothing, ids::TOOL_SELECT, true, Some(true)),
            (select, ids::DELETE, true, None),
            (select, ids::NUDGE_LEFT, true, None),
            (nudge, ids::UNDO, true, None),
            (nudge, ids::REDO, false, None),
            (snap_off, actions::TOGGLE_SNAP, true, Some(false)),
            (pan, ids::TOOL_PAN, true, Some(true)),
            (pan, ids::TOOL_SELECT, true, Some(false)),
        ];
        canvas.update(cx, |c, _| c.set_history(Some(history.clone())));
        for (step, id, enabled, checked) in rows {
            canvas.update(cx, |c, cx| step(c, &one, cx));
            let state = cx.update(|window, cx| {
                let focus = canvas.read(cx).focus.clone();
                Commands::state(id, Some(&focus), window, cx)
            });
            assert_eq!(
                state.map(|s| (s.enabled, s.checked)),
                Some((enabled, checked)),
                "{id}"
            );
        }
    }

    #[gpui::test]
    fn traversal_and_glide_under_reduced_motion(cx: &mut TestAppContext) {
        let (canvas, cx) = scene(cx);
        for (command, expected) in [(ids::NEXT, 1), (ids::NEXT, 2), (ids::PREVIOUS, 1)] {
            canvas.update(cx, |c, cx| c.run_command(command, cx));
            let rows = canvas.read_with(cx, |c, _| c.selection().rows().clone());
            assert_eq!(
                rows.into_iter().collect::<Vec<_>>(),
                vec![(LayerId(0), ItemId(expected))],
                "{command}"
            );
        }
        canvas.update(cx, |c, _| c.set_preset(presets::map()));
        let none = Modifiers::default();
        for reduced in [false, true] {
            cx.update(|_, cx| cx.set_reduce_motion(reduced));
            let from = point(px(300.), px(300.));
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            for i in 1..=5 {
                cx.simulate_mouse_move(
                    point(px(300. + 30. * i as f32), px(300.)),
                    MouseButton::Left,
                    none,
                );
            }
            cx.simulate_mouse_up(point(px(450.), px(300.)), MouseButton::Left, none);
            let gliding = canvas.read_with(cx, |c, _| c.glide.is_some());
            assert_eq!(
                gliding, !reduced,
                "a map pan glides unless motion is reduced"
            );
            canvas.update(cx, |c, cx| {
                c.cancel(cx);
                let target = View2d {
                    center: DVec2::new(500., 0.),
                    ..c.state.view
                };
                c.zoom_to(target, cx);
                assert_eq!(c.transition.is_some(), !reduced, "eases unless reduced");
                assert_eq!(c.state.view == target, reduced, "jumps when reduced");
            });
        }
    }
}
