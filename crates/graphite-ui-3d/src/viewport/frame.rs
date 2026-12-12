use super::*;
use crate::camera::Camera;
use crate::grid::{self};
use crate::plan::{NodeKey, PlanView};
use crate::render::{Cancel, CpuAntialias, Frame, RenderRequest, RenderSettings, elapsed_ms};
use crate::scene::{Content, Layer, LayerId, Mesh, Scene};
use crate::solid::{self, Cap, CapFrom, Loops};
use crate::source::Geometry;
use crate::volume::{iso_of, isosurface};
use glam::{DVec2, DVec3, Vec2};
use graphite_ui::gpui_kit::{AppContext, Bounds, Context, Corners, Pixels, RenderImage, Window};
use graphite_ui::theme::palette;
use graphite_ui_view::{
    Action, Cause, Degraded, Job, Phase, PlanMode, RenderBackend, Snap, SnapKind, SnapQuery,
    ViewQueries, run_hooks,
};
use image::RgbaImage;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

impl Viewport3d {
    /// Fills the context tools and hooks see.
    pub(super) fn prepare_tool_cx(&mut self) {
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
    pub(super) fn finish_tool_cx(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn tell_sources(&mut self) -> bool {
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
    pub(super) fn run_frame_hooks(&mut self, cx: &mut Context<Self>) -> bool {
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

    pub(super) fn snap_near(&mut self, at: DVec2, kinds: &[SnapKind]) -> Option<Snap<DVec3>> {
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

    pub(super) fn size(&self) -> DVec2 {
        self.extent
            .map_or(DVec2::ONE, |extent| extent.logical.as_dvec2())
    }

    pub(super) fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    /// Runs `action` through the controller; a view command eases to its
    /// view unless motion is reduced, and the next one starts from there.
    pub(super) fn navigate(&mut self, action: &Action, cx: &mut Context<Self>) {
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
    pub(super) fn animate(&mut self, now: f64, reduced: bool, cx: &mut Context<Self>) -> bool {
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
    pub(super) fn drawn_scene(&mut self, camera: &Camera, size: DVec2) -> Arc<Scene> {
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
    pub(super) fn loaded_solids(&self, layer: LayerId) -> Vec<Arc<Mesh>> {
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

    pub(super) fn wanted_caps(&self) -> Vec<solid::CapSource> {
        solid::wanted(&self.scene, &|layer| self.loaded_solids(layer))
    }

    /// Picks the caps the scene's sections cut in its solids from those
    /// built, and builds the rest off the UI thread; meanwhile an older cap
    /// of the same solid and section stands in, and the solid is reported
    /// pending. A source's loaded solids are sliced first, and its exact
    /// loops replace that cap when they arrive.
    pub(super) fn refresh_caps(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn move_camera(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Camera, DVec2),
    ) {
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
    pub(super) fn view_changed(&mut self) {
        self.prepare_tool_cx();
        self.tools.view_changed(&mut self.tool_cx);
        self.tool_cx.scene = Arc::default();
        if let Some(overlay) = self.tool_cx.take_overlay() {
            self.overlay = overlay;
        }
    }

    pub(super) fn invalidate(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn resume(&mut self, cx: &mut Context<Self>) {
        if self.job.is_none() && self.reading < IN_FLIGHT && self.revision != self.requested {
            self.start(false, cx);
        }
    }

    pub(super) fn resize(&mut self, logical: Vec2, scale: f32, cx: &mut Context<Self>) {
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
    pub(super) fn prepare_grids(&mut self, cx: &mut Context<Self>) {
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

    pub(super) fn start(&mut self, full: bool, cx: &mut Context<Self>) {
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
    pub(super) fn list(&mut self, keys: &[NodeKey], cx: &mut Context<Self>) {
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
    pub(super) fn load(&mut self, wanted: &[NodeKey], cx: &mut Context<Self>) {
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
    pub(super) fn submitted(
        &mut self,
        backend: RenderBackend,
        submitted: bool,
        cx: &mut Context<Self>,
    ) {
        self.job = None;
        self.reading += usize::from(submitted);
        if self.backend.as_ref() != Some(&backend) {
            self.backend = Some(backend.clone());
            cx.emit(ViewportEvent::BackendChanged(backend));
            cx.notify();
        }
        self.resume(cx);
    }

    pub(super) fn finished(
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
    pub(super) fn rest_samples(&self) -> u32 {
        let antialias = self.options.antialias;
        let cpu = self.backend.as_ref().is_some_and(RenderBackend::is_cpu);
        if cpu && antialias.cpu == CpuAntialias::Never {
            1
        } else {
            antialias.samples.side()
        }
    }

    pub(super) fn present(
        &mut self,
        frame: Frame,
        planned: Planned,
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

    pub(super) fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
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
}
