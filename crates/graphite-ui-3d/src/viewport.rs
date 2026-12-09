//! The viewport entity: it owns the camera, turns input into camera moves,
//! keeps renders in flight off the UI thread and shows the latest frame.
use crate::backend::{AutoRenderer, RenderBackend};
use crate::camera::{Camera, Projection, StandardView};
use crate::overlay;
use crate::render::{
    Cancel, EyeDome, Frame, FrameStats, Pacer, Picks, RenderRequest, RenderSettings, Renderer,
};
use crate::scene::{Rgb, Scene};
use glam::{Vec2, Vec3};
use graphite_ui::gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Corners, DispatchPhase, Entity, EventEmitter,
    FocusHandle, Focusable, Hitbox, HitboxBehavior, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, RenderImage, RenderOnce, Rgba, ScrollEvent, Styled, Task, ViewElement, Window,
    canvas, div, point, px,
};
use graphite_ui::theme::palette;
use image::RgbaImage;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Radians of orbit per logical pixel dragged.
const ORBIT_SPEED: f32 = 0.008;
/// The distance kept per wheel notch towards the scene.
const ZOOM_STEP: f32 = 0.85;
const WHEEL_LINE: f32 = 20.;
/// A press that moves less than this is a click.
const CLICK_SLOP: f32 = 3.;
const PICK_RADIUS: f32 = 4.;
/// How long the view rests before a subsampled frame is refined.
const REFINE_DELAY: Duration = Duration::from_millis(120);
/// Frames whose pixels may be on their way back at once; each holds a
/// thread, a staging buffer and an id target.
const IN_FLIGHT: usize = 2;

/// A palette colour as a layer or background colour.
pub fn rgb(color: Hsla) -> Rgb {
    let color = Rgba::from(color);
    [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as u8)
}

/// An element under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    pub layer: usize,
    /// The point or segment within the layer.
    pub index: usize,
    pub position: Vec3,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewportEvent {
    CameraChanged(Camera),
    /// A click on an element.
    Picked(Pick),
    Hovered(Option<Pick>),
    /// A new frame is on screen.
    FramePresented(FrameStats),
    /// The renderer was chosen, or moved to the CPU after losing the GPU.
    BackendChanged(RenderBackend),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportOptions {
    /// The most device pixels a frame may have; a larger viewport is drawn
    /// smaller and stretched.
    pub max_pixels: usize,
    /// What a frame may cost while the view is changing; a cloud too large
    /// for it is subsampled until the view rests.
    pub frame_budget_ms: f32,
    pub eye_dome: Option<EyeDome>,
    /// `None` follows the theme.
    pub background: Option<Rgb>,
    pub gizmo: bool,
    pub legend: bool,
    pub stats: bool,
    /// A warning badge in `ViewportPane` while frames are drawn on the CPU.
    pub backend_badge: bool,
}

impl Default for ViewportOptions {
    fn default() -> Self {
        Self {
            max_pixels: 3_000_000,
            frame_budget_ms: 25.,
            eye_dome: Some(EyeDome::default()),
            background: None,
            gizmo: true,
            legend: true,
            stats: true,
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
    camera: Camera,
    scene: Arc<Scene>,
    stats: FrameStats,
    /// Only a painted image has a texture to release.
    painted: bool,
}

/// A frame being submitted to the renderer; once submitted, its readback
/// runs on while the next frame is submitted.
struct Job {
    cancel: Cancel,
    full: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum DragMode {
    Orbit,
    Pan,
}

struct Drag {
    mode: DragMode,
    button: MouseButton,
    last: Vec2,
    travelled: f32,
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
    job: Option<Job>,
    refine: Option<Task<()>>,
    shown: Option<Shown>,
    sequence: u64,
    /// Frames submitted whose pixels are not back yet.
    reading: usize,
    backend: Option<RenderBackend>,
    /// Replaced images whose textures the next paint releases.
    retired: Vec<Arc<RenderImage>>,
    spare: Option<Box<dyn Picks>>,
    pacer: Pacer,
    drag: Option<Drag>,
    hover: Option<Pick>,
    /// Where the pointer is over the viewport, in logical pixels.
    pointer: Option<Vec2>,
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
            pacer: Pacer::default(),
            drag: None,
            hover: None,
            pointer: None,
        }
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }
    pub fn set_scene(&mut self, scene: Scene, cx: &mut Context<Self>) {
        self.scene = Arc::new(scene);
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
        let bounds = self.scene.bounds();
        self.move_camera(cx, |camera, size| camera.fit(bounds, size));
    }
    pub fn look(&mut self, view: StandardView, cx: &mut Context<Self>) {
        self.move_camera(cx, |camera, _| camera.look(view));
    }
    pub fn set_projection(&mut self, projection: Projection, cx: &mut Context<Self>) {
        self.move_camera(cx, |camera, _| camera.projection = projection);
    }
    /// What draws the frames, once the first has been submitted.
    pub fn backend(&self) -> Option<&RenderBackend> {
        self.backend.as_ref()
    }
    /// The statistics of the frame on screen.
    pub fn stats(&self) -> Option<FrameStats> {
        self.shown.as_ref().map(|shown| shown.stats)
    }
    /// Where `world` is drawn, relative to the viewport's top left corner, or
    /// `None` when it is out of view. It follows the frame on screen, so an
    /// element placed there stays on its point while the camera moves.
    pub fn screen_position(&self, world: Vec3) -> Option<Point<Pixels>> {
        let size = self.extent?.logical;
        let camera = self
            .shown
            .as_ref()
            .map_or(self.camera, |shown| shown.camera);
        let at = camera.project(world, size)?;
        (at.cmpge(Vec2::ZERO).all() && at.cmple(size).all()).then(|| point(px(at.x), px(at.y)))
    }
    /// The element drawn at a position relative to the viewport's top left.
    pub fn pick_at(&self, position: Point<Pixels>) -> Option<Pick> {
        self.pick(Vec2::new(position.x.into(), position.y.into()))
    }

    fn pick(&self, at: Vec2) -> Option<Pick> {
        let (shown, ratio) = (self.shown.as_ref()?, self.extent?.ratio());
        let at = (at * ratio).floor();
        let radius = (PICK_RADIUS * ratio).round() as i32;
        let hit = shown.picks.pick(at.x as i32, at.y as i32, radius)?;
        Some(Pick {
            layer: hit.layer,
            index: hit.index,
            position: shown.scene.layers().get(hit.layer)?.position(hit.index)?,
        })
    }

    fn move_camera(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Camera, Vec2)) {
        let before = self.camera;
        change(
            &mut self.camera,
            self.extent.map_or(Vec2::ONE, |extent| extent.logical),
        );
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
            self.camera.fit(self.scene.bounds(), logical);
            cx.emit(ViewportEvent::CameraChanged(self.camera));
        }
        self.invalidate(cx);
    }

    fn start(&mut self, full: bool, cx: &mut Context<Self>) {
        let Some(extent) = self.extent else {
            return;
        };
        let stride = if full {
            1
        } else {
            let points = self.scene.point_count();
            self.pacer.stride(points, self.options.frame_budget_ms)
        };
        let request = RenderRequest {
            scene: self.scene.clone(),
            camera: self.camera,
            width: extent.width,
            height: extent.height,
            scale: extent.ratio(),
            stride,
            settings: RenderSettings {
                background: self.background,
                eye_dome: self.options.eye_dome,
            },
            pointer: self.pointer.map(|at| at * extent.ratio()),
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
                (pending, renderer.backend())
            }
        });
        // Detached: a superseded frame is stopped by its `Cancel`, and one
        // that outlives the viewport finds no entity to update.
        cx.spawn(async move |this, cx| {
            let (pending, backend) = submit.await;
            let submitted = pending.is_some();
            this.update(cx, |this, cx| this.submitted(backend, submitted, cx))
                .ok();
            let Some(pending) = pending else {
                return;
            };
            let frame = cx
                .background_executor()
                .spawn(async move { pending.wait() })
                .await;
            this.update(cx, |this, cx| {
                this.finished(frame, request, revision, sequence, cx)
            })
            .ok();
        })
        .detach();
        self.job = Some(Job {
            cancel,
            full: stride == 1,
        });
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
        request: RenderRequest,
        revision: u64,
        sequence: u64,
        cx: &mut Context<Self>,
    ) {
        self.reading -= 1;
        let current = self.revision == revision && self.job.is_none();
        match frame {
            Some(frame) => self.present(frame, request, sequence, cx),
            // Lost on the way back, not superseded: the renderer has moved
            // to the CPU if the GPU is gone, so draw it again.
            None if current => return self.start(request.stride == 1, cx),
            None => {}
        }
        self.resume(cx);
        if current
            && self.job.is_none()
            && self.reading == 0
            && self
                .shown
                .as_ref()
                .is_some_and(|shown| shown.stats.stride > 1)
        {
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

    fn present(
        &mut self,
        frame: Frame,
        request: RenderRequest,
        sequence: u64,
        cx: &mut Context<Self>,
    ) {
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
        self.pacer.record(&frame.stats);
        let replaced = self.shown.replace(Shown {
            image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
            picks: frame.picks,
            sequence,
            camera: request.camera,
            scene: request.scene,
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

    /// The world point a zoom at `at` holds still: the surface drawn there,
    /// or the point at the target's depth.
    fn anchor(&self, at: Vec2, size: Vec2) -> Vec3 {
        let drawn = self
            .shown
            .as_ref()
            .zip(self.extent)
            .and_then(|(shown, extent)| {
                let ratio = extent.ratio();
                let pixel = (at * ratio).floor();
                let radius = (PICK_RADIUS * ratio).round() as i32;
                let hit = shown.picks.pick(pixel.x as i32, pixel.y as i32, radius)?;
                Some(shown.camera.projector(size).unproject(at, hit.depth))
            });
        drawn.unwrap_or_else(|| {
            let projector = self.camera.projector(size);
            projector.unproject(at, projector.target_depth())
        })
    }

    fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        at: Vec2,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        if event.button == MouseButton::Left && event.click_count == 2 {
            if let Some(pick) = self.pick(at) {
                self.move_camera(cx, |camera, _| camera.target = pick.position);
            }
            return;
        }
        let mode = match event.button {
            MouseButton::Left if !event.modifiers.shift => DragMode::Orbit,
            MouseButton::Left | MouseButton::Middle | MouseButton::Right => DragMode::Pan,
            _ => return,
        };
        self.drag = Some(Drag {
            mode,
            button: event.button,
            last: at,
            travelled: 0.,
        });
    }

    fn mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        at: Vec2,
        hovered: bool,
        cx: &mut Context<Self>,
    ) {
        self.pointer = hovered.then_some(at);
        let Some(drag) = &mut self.drag else {
            let hover = if hovered { self.pick(at) } else { None };
            if hover != self.hover {
                self.hover = hover;
                cx.emit(ViewportEvent::Hovered(hover));
            }
            return;
        };
        if event.pressed_button != Some(drag.button) {
            self.drag = None;
            return;
        }
        let (mode, delta) = (drag.mode, at - drag.last);
        drag.last = at;
        drag.travelled += delta.length();
        self.move_camera(cx, |camera, size| match mode {
            DragMode::Orbit => camera.orbit(Vec2::new(-delta.x, delta.y) * ORBIT_SPEED),
            DragMode::Pan => camera.pan(delta, size),
        });
    }

    /// Returns whether a drag ended.
    fn mouse_up(&mut self, event: &MouseUpEvent, at: Vec2, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.drag.take_if(|drag| drag.button == event.button) else {
            return false;
        };
        if drag.button == MouseButton::Left
            && drag.travelled < CLICK_SLOP
            && let Some(pick) = self.pick(at)
        {
            cx.emit(ViewportEvent::Picked(pick));
        }
        true
    }

    fn scroll(&mut self, event: &ScrollEvent, at: Vec2, cx: &mut Context<Self>) {
        let lines = f32::from(event.delta.pixel_delta(px(WHEEL_LINE)).y) / WHEEL_LINE;
        self.pointer = Some(at);
        let size = self.extent.map_or(Vec2::ONE, |extent| extent.logical);
        let anchor = self.anchor(at, size);
        self.move_camera(cx, |camera, _| camera.zoom(ZOOM_STEP.powf(lines), anchor));
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "f" => self.fit(cx),
            "1" => self.look(StandardView::Front, cx),
            "3" => self.look(StandardView::Right, cx),
            "7" => self.look(StandardView::Top, cx),
            "0" => self.look(StandardView::Isometric, cx),
            "5" => self.set_projection(
                match self.camera.projection {
                    Projection::Perspective => Projection::Orthographic,
                    Projection::Orthographic => Projection::Perspective,
                },
                cx,
            ),
            _ => return,
        }
        cx.stop_propagation();
    }
}

fn listen(view: &Entity<Viewport3d>, hitbox: &Hitbox, window: &mut Window) {
    let origin = hitbox.bounds.origin;
    let local = move |position: Point<Pixels>| {
        Vec2::new(
            (position.x - origin.x).into(),
            (position.y - origin.y).into(),
        )
    };
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            window.capture_pointer(area.id);
            target.update(cx, |this, cx| {
                this.mouse_down(event, local(event.position), window, cx)
            });
            cx.stop_propagation();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            let hovered = area.is_hovered(window);
            target.update(cx, |this, cx| {
                this.mouse_move(event, local(event.position), hovered, cx)
            });
        }
    });
    let target = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        let ended = phase == DispatchPhase::Bubble
            && target.update(cx, |this, cx| {
                this.mouse_up(event, local(event.position), cx)
            });
        if ended {
            window.release_pointer();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.should_handle_scroll(window) {
            target.update(cx, |this, cx| this.scroll(event, local(event.position), cx));
            cx.stop_propagation();
        }
    });
}

impl Render for Viewport3d {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = self
            .options
            .background
            .unwrap_or_else(|| rgb(palette().sunken));
        if background != self.background {
            self.background = background;
            self.invalidate(cx);
        }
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
        let shown = self.shown.as_ref();
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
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
                shown
                    .filter(|_| self.options.gizmo)
                    .map(|shown| overlay::gizmo(&shown.camera)),
            )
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
    }
}

/// A viewport with elements laid over it. Children are positioned by the
/// caller, relative to the viewport; one that takes clicks should
/// `occlude()` so the viewport does not act on them too.
pub struct ViewportPane {
    view: Entity<Viewport3d>,
    children: Vec<AnyElement>,
    anchored: Vec<(Vec3, AnyElement)>,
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
    pub fn anchor(mut self, world: Vec3, element: impl IntoElement) -> Self {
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
    use crate::scene::{Layer, PointCloud, PointStyle};
    use graphite_ui::gpui_kit::{Modifiers, ScrollDelta, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::f32::consts::FRAC_PI_2;
    use std::rc::Rc;

    type Events = Rc<RefCell<Vec<ViewportEvent>>>;

    /// A plate of points a unit apart around the origin.
    fn plate() -> Scene {
        let points =
            (-10..=10).flat_map(|x| (-10..=10).map(move |y| Vec3::new(x as f32, y as f32, 0.)));
        let cloud = PointCloud::new(points.collect::<Vec<_>>());
        Scene::new().with(Layer::points("plate", cloud, PointStyle::default()))
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<Viewport3d>, Events, &mut VisualTestContext) {
        cx.update(graphite_ui::init);
        let (view, cx) = cx.add_window_view(|_, cx| Viewport3d::new(plate(), cx));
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
                view.move_camera(cx, |camera, _| camera.orbit(Vec2::new(0.1, 0.05)))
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
                view.move_camera(cx, |camera, _| camera.orbit(Vec2::splat(0.1)));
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
    fn a_replaced_cloud_leaves_the_gpu(cx: &mut TestAppContext) {
        let (view, _, cx) = open(cx);
        let old = view.read_with(cx, |view, _| match &view.scene().layers()[0].content {
            crate::scene::Content::Points { cloud, .. } => Arc::downgrade(cloud.shared_positions()),
            crate::scene::Content::Lines { .. } => unreachable!("the plate is points"),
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
        let on_screen = |world: Vec3, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, _| view.screen_position(world).expect("in view"))
        };
        let none = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..none
        };
        let drag = |button, modifiers, cx: &mut VisualTestContext| {
            let (from, to) = (point(px(300.), px(300.)), point(px(350.), px(280.)));
            cx.simulate_mouse_down(from, button, modifiers);
            cx.simulate_mouse_move(to, button, modifiers);
            cx.simulate_mouse_up(to, button, modifiers);
            settle(cx);
        };

        let fitted = camera(cx);
        drag(MouseButton::Left, none, cx);
        let orbited = camera(cx);
        assert!((orbited.yaw - (fitted.yaw - 50. * ORBIT_SPEED)).abs() < 1e-5);
        assert!((orbited.pitch - (fitted.pitch - 20. * ORBIT_SPEED)).abs() < 1e-5);
        assert_eq!(orbited.target, fitted.target, "orbiting keeps the target");

        for (button, modifiers) in [
            (MouseButton::Right, none),
            (MouseButton::Middle, none),
            (MouseButton::Left, shift),
        ] {
            let before = camera(cx);
            let held = on_screen(before.target, cx);
            drag(button, modifiers, cx);
            let (after, moved) = (camera(cx), on_screen(before.target, cx));
            assert_eq!(
                (after.yaw, after.pitch),
                (before.yaw, before.pitch),
                "{button:?} pans"
            );
            let travel = Vec2::new((moved.x - held.x).into(), (moved.y - held.y).into());
            assert!(
                travel.distance(Vec2::new(50., -20.)) < 0.5,
                "{button:?} moved {travel}"
            );
        }

        cx.simulate_keystrokes("7 f");
        settle(cx);
        let top = camera(cx);
        assert_eq!(
            (top.pitch, top.target),
            (FRAC_PI_2, Vec3::ZERO),
            "7 looks down, F fits"
        );
        cx.simulate_keystrokes("5");
        assert_eq!(camera(cx).projection, Projection::Orthographic);
        cx.simulate_keystrokes("5 1");
        assert_eq!(
            (camera(cx).projection, camera(cx).pitch),
            (Projection::Perspective, 0.)
        );
        cx.simulate_keystrokes("7");
        settle(cx);

        let corner = Vec3::new(4., 3., 0.);
        let at = on_screen(corner, cx);
        events.borrow_mut().clear();
        cx.simulate_mouse_move(at, None, none);
        cx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..ScrollEvent::default()
        });
        settle(cx);
        assert!((camera(cx).distance - top.distance * ZOOM_STEP).abs() < 1e-3);
        let held = on_screen(corner, cx);
        let slip = Vec2::new((held.x - at.x).into(), (held.y - at.y).into()).length();
        assert!(slip < 1., "the point under the cursor moved {slip} px");

        cx.simulate_click(held, none);
        let pick = Pick {
            layer: 0,
            index: 14 * 21 + 13,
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
        assert_eq!(
            camera(cx).target,
            corner,
            "a double-click orbits around the point"
        );
    }
}
