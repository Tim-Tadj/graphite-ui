//! The canvas entity: layers, view and input; it plans frames, keeps tiles
//! rasterising off the UI thread and paints tiles, native layers, labels
//! and the interactive layer.
use crate::commands::presets;
use crate::drawing::{Drawing, Painter};
use crate::edit::Decorations;
use crate::geom::WorldRect;
use crate::item::HandleCursor;
use crate::layer::{
    CanvasLayer, DrawQuery, DrawSink, ItemOp, LayerBlend, LayerId, LayerProps, Wake,
};
use crate::paint::{Paint, Token};
use crate::plan::{CanvasStats, LayerEntry, Plan, RasterPose, groups};
use crate::raster::{RasterJob, RasterLayer, Rasterizer, TilePixels};
use crate::ruler::RulerAxis;
use crate::state::{CanvasEvent, CanvasState, ItemKey, Pick, Space2d, ViewConstraint, ViewLimits};
use crate::tiles::{Revisions, TileGrid, TileKey};
use crate::tools::SelectTool;
use glam::{DAffine2, DVec2, IVec2};
use graphite_ui::Selection;
use graphite_ui::gpui_kit::component::input::{InputState, TextareaState};
use graphite_ui::gpui_kit::{
    App, Bounds, Context, CursorStyle, Entity, EventEmitter, FocusHandle, Focusable, Pixels,
    RenderImage, SharedString, Subscription, Task, point, px, size,
};
use graphite_ui::theme::{self, Palette, palette};
use graphite_ui::{Commands, UndoStack};
use graphite_ui_view::{
    CachePolicy, CameraController, Clock, DefaultClassifier, DeviceClassifier, FrameHook, Inertia,
    InputPreset, InputRouter, Job, Load, LodPolicy, Pacer, PacerOptions, PanZoom2d, Quality,
    RenderBackend, SelectOp, SnapProvider, SnapshotOptions, SourceCache, ToolStack, Transition,
    View2d, ViewInfo, easing,
};
use image::RgbaImage;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
mod commands;
mod element;
mod lifecycle;
mod paint;
mod pipeline;
mod prompt;
#[cfg(test)]
mod tests;
pub use self::element::CanvasPane;
#[cfg(test)]
pub(crate) use self::lifecycle::KeyTap;
pub use self::prompt::{Anchor, InlineEntry};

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

/// The in-place editor: one line for a label, several for text in a box.
#[derive(Clone)]
enum Editor {
    Line(Entity<InputState>),
    Lines(Entity<TextareaState>),
}

impl Editor {
    fn value(&self, cx: &App) -> SharedString {
        match self {
            Self::Line(input) => input.read(cx).value(),
            Self::Lines(area) => area.read(cx).value(),
        }
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Line(input) => input.focus_handle(cx),
            Self::Lines(area) => area.focus_handle(cx),
        }
    }
}

/// History steps made inside [`CanvasView::transact`], recorded as one.
struct Pending {
    label: SharedString,
    forward: Vec<(LayerId, Vec<ItemOp>)>,
    /// In the order to apply them: the latest change's inverse first.
    inverse: Vec<(LayerId, Vec<ItemOp>)>,
}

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

struct LiftSprite {
    /// The drawings, in paint order, held so their addresses, the cache
    /// key, are not reused.
    drawings: Vec<Arc<Drawing>>,
    linear: [u64; 6],
    opacity: u32,
    pixel: u64,
    /// Logical pixels within the canvas, before the drag's shift.
    rect: WorldRect,
    image: Arc<RenderImage>,
    used: bool,
}

/// A drag that navigates above the tools: its button, the key its binding
/// holds, and whether that key came up, which ends the pan but not the press.
struct Navigation {
    button: graphite_ui_view::Button,
    key: Option<std::borrow::Cow<'static, str>>,
    ended: bool,
}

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
    /// What layers in tiles that cannot say what changed last drew.
    drawn: HashMap<LayerId, Vec<Arc<Drawing>>>,
    patches: Vec<Patch>,
    sprites: HashMap<SpriteKey, Sprite>,
    lift_sprite: Option<LiftSprite>,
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
    /// Seconds `now` reads in tests that must not race the wall clock.
    #[cfg(test)]
    frozen: Option<f64>,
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
    /// Where the last frame placed the world on screen: cells of a tint are
    /// rasterised only while it stays put, not each frame of a pan or zoom.
    last_to_screen: DAffine2,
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
    /// A middle or held-key drag that navigates above the tools.
    navigating: Option<Navigation>,
    /// How the armed tool behaves, and the last tool put away, to arm again.
    armed: lifecycle::Armed,
    last_tool: Option<(Box<dyn graphite_ui_view::Tool<Space2d>>, lifecycle::Armed)>,
    tap: lifecycle::KeyTap,
    /// The pointer is over the canvas, where a tool cursor shows.
    hovered: bool,
    /// Focus and window activation, whose loss abandons input.
    _focus_watch: Option<(graphite_ui::gpui_kit::WindowId, [Subscription; 2])>,
    /// The application's pointer, shown where no tool sets one.
    cursor: Option<HandleCursor>,
    /// The in-place text editor, made at its first use.
    editor: Option<(Editor, Subscription)>,
    /// Steps recorded since the outermost open [`Self::transact`] began.
    pending: Option<Pending>,
    /// The editor was opened and takes its text and focus at the next render.
    editor_fresh: bool,
    /// The editor closed; focus returns to the canvas if it held it.
    refocus: bool,
    /// An entry the application opened with [`Self::prompt_at`].
    prompt: Option<prompt::Prompt>,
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
                .chain(
                    this.previews
                        .drain()
                        .filter_map(|(_, preview)| preview.image),
                )
                .chain(this.sprites.drain().map(|(_, sprite)| sprite.image))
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
            drawn: HashMap::new(),
            patches: Vec::new(),
            gather_rate: 0.,
            upload_rate: 0.,
            last_to_screen: DAffine2::IDENTITY,
            sprites: HashMap::new(),
            lift_sprite: None,
            images: HashMap::new(),
            inertia: Inertia::default(),
            glide: None,
            plan: None,
            pixel: 1.,
            palette: palette(),
            fit_pending: true,
            started: Instant::now(),
            #[cfg(test)]
            frozen: None,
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
            navigating: None,
            armed: lifecycle::Armed::default(),
            last_tool: None,
            tap: lifecycle::KeyTap::default(),
            hovered: false,
            _focus_watch: None,
            cursor: None,
            editor: None,
            pending: None,
            editor_fresh: false,
            refocus: false,
            prompt: None,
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
        self.state.snap_epoch += 1;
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
        let Some(index) = self.state.layers.iter().position(|l| l.id == id) else {
            return;
        };
        let before = groups(&self.state.layers);
        self.state.layers[index].props = props;
        for group in groups(&self.state.layers) {
            let first = &self.state.layers[group[0]];
            // A blended layer's tiles hold how it mixes with the layers below.
            let over = group[0] > index && first.props.blend != LayerBlend::Normal;
            if over || group.contains(&index) || !before.contains(&group) {
                self.revisions.set(first.id.0);
            }
        }
        self.replan(cx);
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
        let index = self.state.layers.iter().position(|l| l.id == id)?;
        let entry = &mut self.state.layers[index];
        let layer = (entry.layer.as_mut() as &mut dyn std::any::Any).downcast_mut::<T>()?;
        let result = edit(layer);
        // A layer may change its items without reporting a dirty area.
        self.state.snap_layer_changed(index);
        self.collect_changes();
        self.plan = None;
        // Emits a selection that lost hidden items.
        self.flush(cx);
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
            layers.push(RasterLayer::new(vec![Arc::new(painter.finish())]));
        }
        for entry in self.state.layers.iter().filter(|e| e.props.visible) {
            let Some(region) = entry.props.clipped(region) else {
                continue;
            };
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region,
                pixels_per_unit: fit / scale * self.state.view.scale,
                lod: &self.options.lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
                part: false,
            };
            entry.layer.draw(&query, &mut sink);
            layers.push(RasterLayer::styled(&entry.props, sink.drawings));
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
    /// Every item under a point of the canvas, topmost first.
    pub fn picks(&self, screen: DVec2) -> Vec<Pick> {
        self.state.picks(screen)
    }
    /// The hit under a point below `current`, wrapping to the topmost.
    pub fn pick_below(&self, screen: DVec2, current: Pick) -> Option<Pick> {
        self.state.pick_below(screen, current)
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
        self.state.snap_stale.set(true);
        self.state.snapping.get_mut()
    }
    pub fn add_snap_provider(&mut self, provider: impl SnapProvider<Space2d> + 'static) {
        self.state.snap_stale.set(true);
        self.state
            .snapping
            .get_mut()
            .providers
            .push(Box::new(provider));
    }
    /// Sets which items selection may take and which go together.
    pub fn set_item_filter(&mut self, filter: Box<dyn crate::ItemFilter>) {
        self.state.item_filter = filter;
    }
    /// Replaces the overlay of selection, hover and handles.
    pub fn set_decorations(&mut self, decorations: Box<dyn Decorations>, cx: &mut Context<Self>) {
        self.state.decorations = decorations;
        *self.state.selection_tint.get_mut() = Default::default();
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
        HandleCursor::Grab => CursorStyle::OpenHand,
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

/// Seconds to wait before planning again for a layer that asked at `at`.
/// A time still ahead is kept to within a few milliseconds, so a short
/// settle holds. One already past was due in the plan that reported it:
/// a layer that keeps reporting it would otherwise spin the canvas.
fn retry_delay(at: f64, now: f64) -> f64 {
    let wait = at - now;
    if wait > 0. { wait.max(0.004) } else { 0.05 }
}
