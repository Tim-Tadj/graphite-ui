//! The canvas entity: layers, view and input; it plans frames, keeps tiles
//! rasterising off the UI thread and paints tiles, native layers, labels
//! and the interactive layer.
use crate::drawing::Drawing;
use crate::geom::WorldRect;
use crate::layer::{CanvasLayer, DrawQuery, DrawSink, LayerCache, LayerId, LayerProps};
use crate::native::{self, Batch, Painting};
use crate::paint::{Paint, Token};
use crate::plan::{Band, CanvasStats, Frame, LayerEntry, Plan, PlanInput, RasterPose, plan};
use crate::raster::{RasterJob, RasterLayer, Rasterizer, TilePixels, VelloCpu};
use crate::state::{CanvasEvent, CanvasState, ItemKey, Pick, Space2d, ViewConstraint, ViewLimits};
use crate::tiles::{Revisions, TileGrid, TileKey};
use crate::tools::SelectTool;
use glam::{DAffine2, DVec2, IVec2};
use graphite_ui::RunCommand;
use graphite_ui::Selection;
use graphite_ui::gpui_kit::{
    AnyElement, App, AppContext, Bounds, ContentMask, Context, Corners, DispatchPhase, Entity,
    EventEmitter, FocusHandle, Focusable, Hitbox, HitboxBehavior, InteractiveElement, IntoElement,
    KeyDownEvent, KeyUpEvent, ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PinchEvent, Pixels, Point, Render, RenderImage, RenderOnce, ScrollEvent,
    SharedString, Styled, Task, ViewElement, Window, canvas, div, point, px, size,
};
use graphite_ui::strings::Text;
use graphite_ui::text::{self, TextExt};
use graphite_ui::theme::{self, Palette, palette};
use graphite_ui_view::{
    Action, CachePolicy, CameraController, Cancel, DefaultClassifier, DeviceClassifier, Flow,
    Inertia, InputPreset, InputRouter, Load, LodPolicy, PanZoom2d, Phase, Quality, SelectOp,
    SourceCache, ToolEvent, ToolStack, Transition, View2d, ViewInfo, ViewInput, actions, easing,
};
use image::RgbaImage;
use std::collections::{HashMap, HashSet};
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
    pub fn background(mut self, paint: impl Into<Paint>) -> Self {
        self.background = paint.into();
        self
    }
}

/// A loaded tile: its image, or nothing when the tile is empty.
type TileImage = Option<Arc<RenderImage>>;

/// A tile set drawn whole for one view, shown while the view turns.
struct Preview {
    view: View2d,
    size: DVec2,
    image: Option<Arc<RenderImage>>,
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
    options: CanvasOptions,
    focus: FocusHandle,
    next_layer: u32,
    tiles: SourceCache<TileKey, TileImage>,
    /// The newest tile loaded at each place, shown while a newer one draws.
    latest: HashMap<(u32, [u64; 4], IVec2), TileKey>,
    /// Images given to GPUI, so evicted ones leave its atlas.
    painted: HashMap<TileKey, Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    revisions: Revisions,
    raster: RasterPose,
    rest: Option<Task<()>>,
    previews: HashMap<u32, Preview>,
    previewing: HashSet<u32>,
    sprites: HashMap<SpriteKey, Sprite>,
    inertia: Inertia,
    /// The time of the last glide step, while the view glides.
    glide: Option<f64>,
    plan: Option<Plan>,
    pixel: f64,
    palette: Palette,
    fit_pending: bool,
    started: Instant,
    transition: Option<Transition<View2d>>,
    hover: Option<Pick>,
    stats: CanvasStats,
    quality: Quality,
    raster_times: (f64, usize),
    pointer: Option<DVec2>,
    /// Buttons held down over the canvas, whoever handled the press.
    pressed: usize,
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
            {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let options = CanvasOptions::default();
        let preset = InputPreset::default();
        let mut state = CanvasState {
            containment: preset.containment,
            ..CanvasState::default()
        };
        let tools = ToolStack::new(Box::new(SelectTool::new()));
        state.dirty = false;
        Self {
            state,
            tools,
            controller: Box::new(PanZoom2d::new(preset.nav)),
            preset,
            router: InputRouter::new(),
            classifier: Box::new(DefaultClassifier),
            constraint: Box::new(ViewLimits::default()),
            rasterizer: Arc::new(VelloCpu::default()),
            tiles: SourceCache::new(options.cache),
            options,
            focus: cx.focus_handle(),
            next_layer: 0,
            latest: HashMap::new(),
            painted: HashMap::new(),
            retired: Vec::new(),
            revisions: Revisions::default(),
            raster: RasterPose::of(&View2d::default()),
            rest: None,
            previews: HashMap::new(),
            previewing: HashSet::new(),
            sprites: HashMap::new(),
            inertia: Inertia::default(),
            glide: None,
            plan: None,
            pixel: 1.,
            palette: palette(),
            fit_pending: true,
            started: Instant::now(),
            transition: None,
            hover: None,
            stats: CanvasStats::default(),
            quality: Quality::default(),
            raster_times: (0., 0),
            pointer: None,
            pressed: 0,
        }
    }

    /// Adds a layer above the others.
    pub fn with_layer(mut self, props: LayerProps, layer: impl CanvasLayer) -> Self {
        self.push_layer(props, Box::new(layer));
        self
    }
    pub fn with_options(mut self, options: CanvasOptions) -> Self {
        self.tiles.set_policy(options.cache);
        self.options = options;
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
    /// Eases to `view` over the preset's transition time.
    pub fn zoom_to(&mut self, view: View2d, cx: &mut Context<Self>) {
        self.fit_pending = false;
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
        self.preset = preset;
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
        change(&mut self.options);
        self.tiles.set_policy(self.options.cache);
        self.reset_tiles();
        self.invalidate(cx);
    }
    pub fn stats(&self) -> CanvasStats {
        self.stats
    }
    /// Runs a view command: fit, zoom in and out, actual size, cancel.
    pub fn run_command(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let size = self.state.size;
        let action = Action {
            id: id.to_owned().into(),
            phase: Phase::Once,
            delta: DVec2::ZERO,
            amount: 0.,
            position: size / 2.,
            modifiers: Default::default(),
            device: None,
            params: Default::default(),
        };
        match id {
            actions::FIT => self.fit(cx),
            actions::CANCEL => {
                if self.tools.cancel(&mut self.state) == graphite_ui_view::CancelStep::Selection {
                    self.state.clear_selection();
                }
                self.flush(cx);
            }
            actions::ZOOM_IN | actions::ZOOM_OUT | actions::ACTUAL => self.navigate(&action, cx),
            _ => return false,
        }
        true
    }

    fn push_layer(&mut self, props: LayerProps, layer: Box<dyn CanvasLayer>) -> LayerId {
        let id = LayerId(self.next_layer);
        self.next_layer += 1;
        self.state.layers.push(LayerEntry { id, props, layer });
        self.revisions.all();
        self.plan = None;
        id
    }
    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }
    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.revisions.all();
        self.plan = None;
        cx.notify();
    }
    fn reset_tiles(&mut self) {
        self.tiles = SourceCache::new(self.options.cache);
        self.latest.clear();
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
            let dirty = entry.layer.take_dirty();
            let raster = entry
                .props
                .cache
                .unwrap_or_else(|| entry.layer.default_cache())
                == LayerCache::Raster;
            match dirty {
                crate::layer::Dirty::None => {}
                crate::layer::Dirty::Region(rect) if raster => self.revisions.region(rect),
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

    /// Emits what tools and the state queued and repaints when needed.
    fn flush(&mut self, cx: &mut Context<Self>) {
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

    fn handle(&mut self, input: ViewInput, cx: &mut Context<Self>) {
        self.transition = None;
        if matches!(input, ViewInput::Down { .. } | ViewInput::Scroll(_)) {
            self.glide = None;
            self.inertia.stop();
        }
        if let Some(at) = input.position() {
            self.pointer = Some(at);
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
        if self.tools.dispatch(&event, &mut self.state) == Flow::Pass {
            let actions = self.router.handle(
                &input,
                &self.preset.bindings,
                self.classifier.as_ref(),
                &self.preset.input,
            );
            for action in actions {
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
                            .op(action.modifiers, &graphite_ui_view::SelectGesture::Click);
                        match self.state.pick(action.position) {
                            Some(pick) => _ = self.state.select(op, &[pick.key()]),
                            None if op == SelectOp::Replace => _ = self.state.clear_selection(),
                            None => {}
                        }
                    }
                    actions::SNAP_OFF | actions::TOGGLE_SNAP => {}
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
            }
        } else {
            // A tool took it; the router still tracks presses and held keys.
            if matches!(
                input,
                ViewInput::KeyDown { .. } | ViewInput::KeyUp { .. } | ViewInput::Modifiers(_)
            ) {
                self.router.handle(
                    &input,
                    &self.preset.bindings,
                    self.classifier.as_ref(),
                    &self.preset.input,
                );
            }
        }
        if let ViewInput::Move { position, .. } = input
            && self.pressed == 0
        {
            let hover = self.state.pick(position);
            if hover != self.hover {
                self.hover = hover;
                self.state.emit(CanvasEvent::Hovered(hover));
            }
        }
        self.flush(cx);
    }

    fn prepaint(&mut self, bounds: Bounds<Pixels>, pixel: f32, cx: &mut Context<Self>) {
        let size = DVec2::new(
            f64::from(f32::from(bounds.size.width)),
            f64::from(f32::from(bounds.size.height)),
        );
        let pixel = f64::from(pixel);
        if size != self.state.size || pixel != self.pixel {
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
            });
            let mut stats = made.stats;
            stats.plan_ms = start.elapsed().as_secs_f64() * 1e3;
            stats.tiles_uploaded = self.stats.tiles_uploaded;
            stats.items_drawn = self.stats.items_drawn;
            stats.items_dropped = self.stats.items_dropped;
            stats.raster_ms = self.stats.raster_ms;
            self.stats = stats;
            self.quality = made.quality.clone();
            self.plan = Some(made);
        }
        let wanted: Vec<TileKey> = self
            .plan
            .iter()
            .flat_map(|p| &p.bands)
            .flat_map(|band| match band {
                Band::Tiles { keys, .. } => keys.as_slice(),
                Band::Native { .. } => &[],
            })
            .copied()
            .collect();
        let now = self.now();
        let loads = self.tiles.plan(&wanted, now);
        if !loads.is_empty() {
            (self.stats.items_drawn, self.stats.items_dropped) = (0, 0);
        }
        for load in loads {
            self.start_tile(load, cx);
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
        self.stats.cache_bytes = self.tiles.bytes();
    }

    fn start_tile(&mut self, load: Load<TileKey>, cx: &mut Context<Self>) {
        let Some(plan) = &self.plan else {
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
        let raster_layers = self.raster_layers(&layers, region, grid.scale);
        let key = load.key;
        if raster_layers.is_empty() {
            self.tiles.finish(&key, Ok((None, 0)), self.now());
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
            this.update(cx, |this, cx| this.finish_tile(key, pixels, ms, cx))
                .ok();
        })
        .detach();
    }

    /// The drawings of a tile set's layers over `region`, as the rasteriser takes them.
    fn raster_layers(&mut self, layers: &[usize], region: WorldRect, ppu: f64) -> Vec<RasterLayer> {
        let mut raster_layers = Vec::new();
        for &index in layers {
            let entry = &self.state.layers[index];
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region,
                pixels_per_unit: ppu,
                lod: &self.options.lod,
                texts_only: false,
                max_texts: usize::MAX,
            };
            entry.layer.draw(&query, &mut sink);
            self.stats.items_drawn += sink.len();
            self.stats.items_dropped += sink.dropped;
            if !sink.is_empty() {
                raster_layers.push(RasterLayer {
                    opacity: entry.props.opacity,
                    drawings: sink.drawings,
                });
            }
        }
        raster_layers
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
        }
    }

    /// Draws each tile set whole for the current view, while it turns.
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
        let q = self
            .pixel
            .min((PREVIEW_PIXELS / (size.x * size.y)).sqrt())
            .max(0.05);
        let pixels = (size * q).ceil().min(DVec2::splat(f64::from(u16::MAX)));
        let to_pixels = DAffine2::from_scale(DVec2::splat(q)) * view_transform(&view, size);
        let visible = Frame {
            view,
            size,
            pixel: self.pixel,
        }
        .visible()
        .inflate(TILE_OVERHANG / view.scale);
        for (set, layers) in sets {
            let mut job = self.job(pixels.x as u32, pixels.y as u32, to_pixels, q);
            job.layers = self.raster_layers(&layers, visible, view.scale);
            self.previewing.insert(set);
            let rasterizer = self.rasterizer.clone();
            let work = cx.background_spawn(async move {
                if job.layers.is_empty() {
                    return None;
                }
                rasterizer.rasterize(&job, &Cancel::default())
            });
            cx.spawn(async move |this, cx| {
                let pixels = work.await;
                this.update(cx, |this, cx| {
                    this.previewing.remove(&set);
                    let image = pixels.and_then(image_of);
                    let old = this.previews.insert(set, Preview { view, size, image });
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
        ms: f64,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        let Some(pixels) = pixels else {
            self.tiles.finish(&key, Err(String::from("cancelled")), now);
            return;
        };
        let bytes = pixels.bgra.len();
        let Some(image) = image_of(pixels) else {
            return;
        };
        self.tiles.finish(&key, Ok((Some(image), bytes)), now);
        if self.tiles.get(&key).is_some() {
            self.latest.insert(key.place(), key);
        }
        let (total, count) = self.raster_times;
        self.raster_times = (total + ms, count + 1);
        self.stats.raster_ms = self.raster_times.0 / self.raster_times.1 as f64;
        cx.notify();
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let start = Instant::now();
        for image in self.retired.drain(..) {
            window.drop_image(image).ok();
        }
        let Some(plan) = self.plan.take() else {
            return;
        };
        let palette = self.palette;
        let painting = |opacity| Painting {
            to_screen: plan.to_screen,
            turn: plan.turn,
            origin: bounds.origin,
            palette: &palette,
            opacity,
        };
        let (mut drawn, mut stretched, mut pending, mut uploaded, mut previews) = (0, 0, 0, 0, 0);
        self.stats.sprites = 0;
        let side = f64::from(plan.grid.size);
        let image_at = |rect: WorldRect| {
            Bounds::new(
                point(
                    bounds.origin.x + px(rect.min.x as f32),
                    bounds.origin.y + px(rect.min.y as f32),
                ),
                size(px(rect.size().x as f32), px(rect.size().y as f32)),
            )
        };
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (index, band) in plan.bands.iter().enumerate() {
                match band {
                    Band::Tiles { set, keys, .. } => {
                        let missing = keys.iter().any(|key| self.tiles.get(key).is_none());
                        let preview = self.previews.get(set).filter(|p| {
                            p.size == self.state.size
                                && (plan.preview || (missing && p.view == self.state.view))
                        });
                        if let Some(Preview {
                            image: Some(image), ..
                        }) = preview
                        {
                            let frame = image_at(WorldRect::new(DVec2::ZERO, self.state.size));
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
                            }
                        }
                        pending += usize::from(plan.preview && preview.is_none());
                        for key in keys {
                            let exact = self.tiles.get(key);
                            let shown = exact.or_else(|| {
                                let stale = self.latest.get(&key.place())?;
                                self.tiles.get(stale)
                            });
                            pending += usize::from(exact.is_none());
                            let Some(Some(image)) = shown else {
                                continue;
                            };
                            let corner = |offset: IVec2| {
                                let device = (key.at + offset).as_dvec2() * side * plan.stretch
                                    + plan.offset;
                                device.round() / self.pixel
                            };
                            let tile =
                                image_at(WorldRect::new(corner(IVec2::ZERO), corner(IVec2::ONE)));
                            if window
                                .paint_image(
                                    tile,
                                    tile,
                                    Corners::default(),
                                    image.clone(),
                                    0,
                                    false,
                                )
                                .is_ok()
                            {
                                drawn += 1;
                                stretched += usize::from(plan.stretch != 1.);
                                if !self.painted.contains_key(key) {
                                    uploaded += 1;
                                }
                                let key = if exact.is_some() {
                                    *key
                                } else {
                                    self.latest[&key.place()]
                                };
                                self.painted.insert(key, image.clone());
                            }
                        }
                        // A tile set's labels sit above it and below what follows.
                        for label in plan.labels.iter().filter(|l| l.band == index) {
                            native::paint_label(label, &painting(1.), window, cx);
                        }
                    }
                    Band::Native { layer, drawings } => {
                        let painting = painting(self.state.layers[*layer].props.opacity);
                        window.paint_layer(bounds, |window| {
                            let mut batch = Batch::new();
                            for drawing in drawings {
                                if native::needs_sprite(drawing, &painting) {
                                    self.paint_sprite(drawing, &painting, bounds, window);
                                } else {
                                    native::paint_drawing(
                                        drawing, &painting, &mut batch, window, cx,
                                    );
                                }
                            }
                            batch.finish(window);
                        });
                    }
                }
            }
            self.paint_interactive(&painting(1.), window, cx);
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
        self.stats.tiles_stretched = stretched;
        self.stats.tiles_pending = pending;
        self.stats.tiles_uploaded += uploaded;
        self.stats.previews = previews;
        self.stats.paint_ms = start.elapsed().as_secs_f64() * 1e3;
    }

    /// Hover and selection outlines, then the active tool's overlay.
    fn paint_interactive(&self, painting: &Painting, window: &mut Window, cx: &mut App) {
        let p = painting.palette;
        let outline = |key: ItemKey, color, width, window: &mut Window| {
            if let Some(rect) = self.state.item_bounds(key) {
                let corners = rect
                    .corners()
                    .map(|c| painting.to_screen.transform_point2(c));
                native::outline(&corners, color, width, painting, window);
            }
        };
        for key in self.state.selection.rows() {
            outline(*key, p.accent, 2., window);
        }
        if let Some(hover) = self
            .hover
            .filter(|h| !self.state.selection.contains(h.key()))
        {
            outline(hover.key(), p.border_strong, 1., window);
        }
        if let Some(overlay) = &self.state.overlay {
            let mut batch = Batch::new();
            native::paint_drawing(overlay, painting, &mut batch, window, cx);
            batch.finish(window);
        }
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

impl ViewInfo for CanvasView {
    fn zoom(&self) -> f64 {
        self.state.view.scale
    }
    fn units_per_pixel(&self) -> Option<f64> {
        Some(1. / self.state.view.scale)
    }
    fn quality(&self) -> Quality {
        let mut quality = self.quality.clone();
        if self.stats.items_dropped > 0 {
            quality.push(
                "items",
                graphite_ui_view::Degraded::Reduced,
                graphite_ui_view::Cause::Other("lod".into()),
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

/// World to the canvas's logical pixels for `view`.
fn view_transform(view: &View2d, size: DVec2) -> DAffine2 {
    let linear = TileGrid::for_view(view, 1, 1.).linear();
    DAffine2::from_mat2_translation(linear, size / 2. - linear * view.center)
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
        let current = palette();
        if current != self.palette {
            self.palette = current;
            self.revisions.all();
            self.plan = None;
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
                listen(&painted, &hitbox, window);
            },
        )
        .absolute()
        .size_full();
        let background = self.options.background.resolve(&self.palette);
        let metrics = theme::metrics();
        let stats = self.options.stats.then(|| {
            div()
                .absolute()
                .bottom(px(metrics.s8))
                .right(px(metrics.s8))
                .px(px(metrics.s8))
                .py(px(metrics.s4))
                .rounded(px(metrics.radius))
                .border_1()
                .border_color(self.palette.border)
                .bg(self.palette.surface)
                .child(text::small(self.stats_line()).tabular())
        });
        div()
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, _, cx| this.handle(event.into(), cx)),
            )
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
            .bg(background)
            .child(surface)
            .children(stats)
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{ItemId, Rect};
    use crate::layer::ItemLayer;
    use crate::paint::ShapeStyle;
    use graphite_ui::gpui_kit::{
        Modifiers, MouseButton, ScrollDelta, TestAppContext, VisualTestContext,
    };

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

        let first = screen(DVec2::splat(20.), cx);
        cx.simulate_click(first, none);
        assert_eq!(
            read(cx).1.iter().copied().collect::<Vec<_>>(),
            vec![key(1)],
            "a click selects"
        );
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
    }
}
