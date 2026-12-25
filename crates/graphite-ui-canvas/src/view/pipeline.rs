use super::*;
use crate::commands::ids;
use crate::drawing::{Drawing, Painter};
use crate::edit::EditKind;
use crate::geom::WorldRect;
use crate::layer::{DrawQuery, DrawSink, LayerBlend, LayerCache, LoadCx};
use crate::native::{Batch, Painting};
use crate::paint::ShapeStyle;
use crate::plan::{Band, Frame, PlanInput, RasterPose, plan, raster_view};
use crate::raster::{RasterJob, RasterLayer, TilePixels};
use crate::state::{CanvasEvent, Pick};
use crate::tiles::{TileGrid, TileKey};
use crate::tools::box_overlay;
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{AppContext, Bounds, Context, Pixels, point, px, size};
use graphite_ui::strings::Text;
use graphite_ui::theme::{self};
use graphite_ui_view::{
    Action, Button, Cancel, Flow, Load, LoadStatus, Phase, RenderBackend, SelectGesture, SelectOp,
    SourceCache, ToolEvent, TriggerKind, View2d, ViewInput, actions,
};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

impl CanvasView {
    pub(super) fn now(&self) -> f64 {
        #[cfg(test)]
        if let Some(frozen) = self.frozen {
            return frozen;
        }
        self.started.elapsed().as_secs_f64()
    }
    /// Whether zooms are drawn live: the GPU rasterises tiles and the
    /// pacer affords enough of the view's items each frame.
    pub(super) fn live(&self) -> bool {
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
    pub(super) fn schedule_retry(&mut self, at: Option<f64>, cx: &mut Context<Self>) {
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
    pub(super) fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.revisions.all();
        self.replan(cx);
    }
    pub(super) fn replan(&mut self, cx: &mut Context<Self>) {
        self.state.snap_epoch += 1;
        self.plan = None;
        cx.notify();
    }
    pub(super) fn reset_tiles(&mut self) {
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
        self.retire_sprites();
        self.plan = None;
    }
    /// Drops every sprite: they were rasterised in an old palette or pixel density.
    pub(super) fn retire_sprites(&mut self) {
        self.retired
            .extend(self.sprites.drain().map(|(_, sprite)| sprite.image));
        self.retired
            .extend(self.lift_sprite.take().map(|s| s.image));
    }
    /// Turns what layers changed into tile revisions.
    pub(super) fn collect_changes(&mut self) {
        let mut deselected = false;
        let mut changed = Vec::new();
        let blended = (self.state.layers.iter())
            .rposition(|e| e.props.shown() && e.props.blend != LayerBlend::Normal);
        let mut seen = self.state.visible();
        if let Some(overview) = &self.overview {
            let frame = Frame {
                view: overview.view,
                size: overview.size,
                pixel: self.pixel,
            };
            seen = seen.union(frame.visible());
        }
        let mut last_drawn = std::mem::take(&mut self.drawn);
        for (index, entry) in self.state.layers.iter_mut().enumerate() {
            let fresh = entry.layer.fresh_items();
            let dirty = entry.layer.take_dirty();
            let raster = entry.cache() == LayerCache::Raster;
            // Bridges and patches are painted plain, so a styled layer waits for its tiles.
            let plain = raster && entry.props.shown() && !entry.props.styled();
            let tiled =
                entry.props.shown() && (raster || blended.is_some_and(|blended| index < blended));
            // A layer that says `All` again at once cannot say what changed: its
            // drawings tell, or its tiles would be drawn again after every frame.
            let mut all = dirty == crate::layer::Dirty::All && tiled;
            if all && entry.in_parts() && entry.layer.take_dirty() == crate::layer::Dirty::All {
                let mut sink = DrawSink::default();
                if let Some(region) = entry.props.clipped(seen) {
                    let query = DrawQuery {
                        region,
                        pixels_per_unit: self.state.view.scale,
                        lod: &self.options.lod,
                        texts_only: false,
                        max_texts: usize::MAX,
                        hidden: self.state.hidden.get(&entry.id).map_or(&[], Vec::as_slice),
                        part: true,
                    };
                    entry.layer.draw(&query, &mut sink);
                }
                all = last_drawn.remove(&entry.id).as_ref() != Some(&sink.drawings);
                self.drawn.insert(entry.id, sink.drawings);
            }
            let cx = crate::item::PaintCx::default();
            let mut bridged = WorldRect::EMPTY;
            for id in fresh.into_iter().filter(|_| plain) {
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
                // An item hidden in place leaves the selection, so commands pass it by.
                let hidden: Vec<ItemKey> = (self.state.selection.rows())
                    .range((layer, crate::item::ItemId(0))..=(layer, crate::item::ItemId(u64::MAX)))
                    .filter(|key| items.is_hidden(key.1))
                    .copied()
                    .collect();
                if !hidden.is_empty() {
                    self.state.selection.remove(&hidden);
                    deselected = true;
                }
                // Outlined items may have moved under a large selection's outlines.
                let tint = self.state.selection_tint.get_mut();
                match dirty {
                    _ if !tint.outlines(layer) => {}
                    crate::layer::Dirty::Region(rect) => {
                        tint.changed(layer, rect, |id| items.item_bounds(id))
                    }
                    _ => *tint = Default::default(),
                }
                self.bridges
                    .retain(|b| b.key.0 != layer || items.item_bounds(b.key.1).is_some());
            }
            match dirty {
                crate::layer::Dirty::None => {}
                crate::layer::Dirty::Region(rect) if tiled => {
                    self.revisions.region(rect);
                    // Beyond what was added lies what was removed or moved away.
                    if plain && rect != bridged {
                        self.patches.push(Patch {
                            layer: Some(entry.id),
                            area: rect,
                            revision: self.revisions.latest(),
                        });
                    }
                }
                crate::layer::Dirty::Region(_) => {}
                crate::layer::Dirty::All if all => self.revisions.all(),
                crate::layer::Dirty::All => {}
            }
            if dirty != crate::layer::Dirty::None {
                self.plan = None;
                changed.push(index);
            }
        }
        for index in changed {
            self.state.snap_layer_changed(index);
        }
        if deselected {
            self.state.emit(CanvasEvent::SelectionChanged);
        }
    }

    pub(super) fn apply_view(&mut self, view: View2d, cx: &mut Context<Self>) {
        let view = self.constraint.constrain(view, self.state.size);
        let before = self.state.view;
        if view == before {
            return;
        }
        self.state.view = view;
        self.follow_raster(cx);
        self.plan = None;
        self.state.emit(CanvasEvent::ViewChanged(view));
        self.tools.view_changed(&mut self.state);
        self.flush(cx);
    }

    /// Keeps the tiles' pose within reach of the view: a zoom stretches tiles
    /// up to a limit, a turn shows previews; at rest tiles take the exact pose.
    pub(super) fn follow_raster(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        for action in std::mem::take(&mut self.state.actions) {
            self.run_action(action, cx);
        }
        if let Some(rect) = self.state.fit_request.take() {
            self.fit_rect(rect, cx);
        }
        for (mut drawn, item, layer, join) in std::mem::take(&mut self.state.drawn) {
            if let Some(layer) = layer.filter(|_| self.options.apply_edits) {
                let label = Text::CanvasDraw.fill(&[("shape", &drawn.kind.label().get())]);
                drawn.item = self.add_drawn(layer, item, label, join, cx);
            }
            self.state.last_drawn = drawn.item;
            let item = drawn.item;
            self.state.emit(CanvasEvent::Drawn(drawn));
            self.finish_tool(item);
        }
        if let Some(item) = self.state.finished.take() {
            self.finish_tool(item);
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

    pub(super) fn navigate(&mut self, action: &Action, cx: &mut Context<Self>) {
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
    /// `ViewInput::Text` goes to an open prompt, then the tools, as typed text does.
    pub fn input(&mut self, input: ViewInput, cx: &mut Context<Self>) {
        match &input {
            ViewInput::Text(text) => _ = self.type_text(text, cx),
            _ => self.handle(input, cx),
        }
    }

    pub(super) fn handle(&mut self, input: ViewInput, cx: &mut Context<Self>) {
        self.transition = None;
        if matches!(input, ViewInput::Down { .. } | ViewInput::Scroll(_)) {
            self.glide = None;
            self.inertia.stop();
        }
        if let Some(at) = input.position()
            && self.pointer.replace(at) != Some(at)
            && (Rc::strong_count(&self.pointer_watch) > 1 || self.armed.cursor.is_some())
        {
            cx.notify();
        }
        self.state.pointer = self.pointer;
        if input.position().is_some()
            && !std::mem::replace(&mut self.hovered, true)
            && self.armed.cursor.is_some()
        {
            cx.notify();
        }
        if matches!(input, ViewInput::Down { .. }) {
            // A press on the canvas leaves the text editor, as a loss of focus
            // does, and cancels a prompt.
            self.commit_text_edit(cx);
            self.cancel_prompt(cx);
        }
        match input {
            ViewInput::Down { .. } => self.pressed += 1,
            ViewInput::Up { .. } => self.pressed = self.pressed.saturating_sub(1),
            _ => {}
        }
        self.follow_taps(&input);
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
        let view = self.state.view;
        let navigation = self.navigation_drag(&input);
        let passed = match navigation {
            Some(_) => true,
            None => match self.tools.dispatch(&event, &mut self.state) {
                Flow::Pass => true,
                Flow::Finished => {
                    self.armed = lifecycle::Armed::default();
                    false
                }
                Flow::Consumed => false,
            },
        };
        if matches!(input, ViewInput::Down { .. }) {
            self.prepare_lift_sprite();
        }
        // Held keys reach the bindings even when a tool took them, so that
        // holding a key suspends snapping during a drag.
        if passed || keyed {
            let actions = self.router.handle(
                &input,
                &self.preset.bindings,
                self.classifier.as_ref(),
                &self.preset.input,
            );
            // A pan whose key came up keeps its press, but does nothing more.
            let inert = navigation == Some(false);
            for action in actions.into_iter().filter(|_| !inert) {
                if passed || action.id == actions::SNAP_OFF {
                    self.run_action(action, cx);
                }
            }
        }
        if navigation.is_some()
            && matches!(input, ViewInput::Move { .. })
            && self.state.view == view
        {
            // The pointer moved but the view did not, as at the view's limits.
            self.tools.view_changed(&mut self.state);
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

    /// Whether `input` belongs to a middle or held-key drag that navigates:
    /// such drags go to the bindings before any tool, so that they pan over
    /// every tool and leave its gesture as it was. `Some(false)` once the
    /// held key came up: the pan has ended and the rest of the press is
    /// inert, as a left drag in Select never pans (UI-SH-102).
    fn navigation_drag(&mut self, input: &ViewInput) -> Option<bool> {
        let live = |nav: &Navigation| Some(!nav.ended);
        match input {
            // A second press of the navigating button means its release was lost.
            ViewInput::Down { button, .. }
                if self
                    .navigating
                    .as_ref()
                    .is_some_and(|n| n.button == *button) =>
            {
                self.navigating = None;
                self.navigation_drag(input)
            }
            ViewInput::Down {
                button, modifiers, ..
            } if self.navigating.is_none() => {
                let binding = self.state.binding(TriggerKind::Drag(*button), *modifiers)?;
                let navigates = binding.action == actions::PAN
                    || self.controller.actions().contains(&&*binding.action);
                let key = binding.trigger.held.clone();
                if !navigates || (*button != Button::Middle && key.is_none()) {
                    return None;
                }
                self.navigating = Some(Navigation {
                    button: *button,
                    key,
                    ended: false,
                });
                Some(true)
            }
            ViewInput::Move { .. } => self.navigating.as_ref().and_then(live),
            ViewInput::KeyUp { key } => {
                let nav = self.navigating.as_mut()?;
                if nav.ended || nav.key.as_ref() != Some(key) {
                    return None;
                }
                nav.ended = true;
                self.gesture_view = None;
                None
            }
            ViewInput::Up { button, .. } => {
                let nav = self.navigating.take_if(|n| n.button == *button)?;
                live(&nav)
            }
            _ => None,
        }
    }

    /// Does what a binding or a tool asked.
    pub(super) fn run_action(&mut self, action: Action, cx: &mut Context<Self>) {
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
                let pick = self.state.pick(action.position);
                match pick.filter(|p| self.state.is_selectable(p.key())) {
                    Some(pick) => {
                        let unit = self.state.unit(pick.key());
                        self.state.select(op, &unit);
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
    pub(super) fn box_drag(&mut self, action: &Action) {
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
                let corners = [from, DVec2::new(to.x, from.y), to, DVec2::new(from.x, to.y)]
                    .map(|c| self.state.to_world(c));
                if action.id == actions::ZOOM_RECT {
                    self.state.request_fit(WorldRect::from_points(corners));
                } else {
                    let gesture = SelectGesture::Box { from, to };
                    let containment = self.state.containment.resolve(&gesture);
                    let hits = self.state.region_path(&corners, containment);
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

    pub(super) fn prepaint(&mut self, bounds: Bounds<Pixels>, pixel: f32, cx: &mut Context<Self>) {
        let began = Instant::now();
        self.prepare(bounds, pixel, cx);
        self.frame_work += began.elapsed().as_secs_f64() * 1e3;
    }

    pub(super) fn prepare(&mut self, bounds: Bounds<Pixels>, pixel: f32, cx: &mut Context<Self>) {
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
            if pixel != self.pixel {
                self.retire_sprites();
            }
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
            // A layer that was not drawn holds the count of when it last was.
            let visible = self.state.visible();
            let shown = |e: &&LayerEntry| e.props.shown() && e.props.clipped(visible).is_some();
            for entry in self.state.layers.iter().filter(shown) {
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
    pub(super) fn admit(&mut self, paced: f64) {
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

    pub(super) fn start_tile(&mut self, load: Load<TileKey>, cx: &mut Context<Self>) {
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
        let (raster_layers, counts) = self.raster_layers(&layers, region, grid.scale, None);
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
            native_text: !self.styled(&layers),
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

    /// Whether the layers of a tile set are one drawn with a style of its own.
    pub(super) fn styled(&self, layers: &[usize]) -> bool {
        layers
            .iter()
            .any(|&index| self.state.layers[index].props.styled())
    }

    /// The drawings of a tile set's layers over `region`, as the rasteriser
    /// takes them, a blended one over what it blends with; with `most`, the
    /// layers may stop once they pass that many.
    pub(super) fn raster_layers(
        &self,
        layers: &[usize],
        region: WorldRect,
        ppu: f64,
        most: Option<usize>,
    ) -> (Vec<RasterLayer>, Counts) {
        let (mut own, mut counts) = self.gather(layers, region, ppu, most);
        let [layer] = own.as_mut_slice() else {
            return (own, counts);
        };
        if layer.blend == LayerBlend::Normal {
            return (own, counts);
        }
        layer.alone = true;
        let below: Vec<usize> = (0..layers[0])
            .filter(|&index| self.state.layers[index].props.shown())
            .collect();
        let mut painter = Painter::new();
        painter.rect(region, &ShapeStyle::filled(self.options.background));
        let mut all = vec![RasterLayer::new(vec![Arc::new(painter.finish())])];
        counts.drawn += 1;
        let (below, more) = self.gather(&below, region, ppu, most);
        counts += more;
        all.extend(below);
        all.append(&mut own);
        (all, counts)
    }

    fn gather(
        &self,
        layers: &[usize],
        region: WorldRect,
        ppu: f64,
        most: Option<usize>,
    ) -> (Vec<RasterLayer>, Counts) {
        let (mut raster_layers, mut counts) = (Vec::new(), Counts::default());
        for &index in layers {
            let entry = &self.state.layers[index];
            let Some(region) = entry.props.clipped(region) else {
                continue;
            };
            let mut sink = DrawSink {
                most: most.map(|most| most.saturating_sub(counts.drawn)),
                ..DrawSink::default()
            };
            let query = DrawQuery {
                region,
                pixels_per_unit: ppu,
                lod: &self.options.lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: self.state.hidden.get(&entry.id).map_or(&[], Vec::as_slice),
                part: entry.in_parts(),
            };
            entry.layer.draw(&query, &mut sink);
            counts += Counts {
                drawn: sink.len(),
                dropped: sink.dropped,
                simplified: sink.simplified,
                thinned: sink.over_limit,
            };
            if !sink.is_empty() {
                raster_layers.push(RasterLayer::styled(&entry.props, sink.drawings));
            }
        }
        (raster_layers, counts)
    }

    pub(super) fn job(
        &self,
        width: u32,
        height: u32,
        to_pixels: DAffine2,
        pixel: f64,
    ) -> RasterJob {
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
    pub(super) fn start_previews(&mut self, cx: &mut Context<Self>) {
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
            (job.layers, counts) = self.raster_layers(&layers, visible, view.scale, None);
            job.native_text = !self.styled(&layers);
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

    /// Rasterises a native drawing GPUI cannot draw and adds it to `batch`; the
    /// sprite is kept while the drawing and its placement stay the same.
    /// Without `raster` only a kept sprite is added; `false` when none was.
    pub(super) fn paint_sprite(
        &mut self,
        drawing: &Arc<Drawing>,
        painting: &Painting,
        bounds: Bounds<Pixels>,
        raster: bool,
        batch: &mut Batch,
    ) -> bool {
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
            return true;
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
            if !raster {
                return false;
            }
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
                ..RasterLayer::new(vec![drawing.clone()])
            }];
            let Some(image) = self
                .rasterizer
                .rasterize(&job, &Cancel::default())
                .and_then(image_of)
            else {
                return false;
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
            return false;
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
        batch.image(place, sprite.image.clone(), None);
        true
    }

    pub(super) fn lift_kept(&self, drawings: &[Arc<Drawing>], painting: &Painting) -> bool {
        let mut linear = [0; 6];
        for (slot, value) in linear.iter_mut().zip(painting.to_screen.to_cols_array()) {
            *slot = value.to_bits();
        }
        self.lift_sprite.as_ref().is_some_and(|s| {
            s.linear == linear
                && s.opacity == painting.opacity.to_bits()
                && s.pixel == self.pixel.to_bits()
                && s.drawings.len() == drawings.len()
                && s.drawings
                    .iter()
                    .zip(drawings)
                    .all(|(kept, d)| Arc::as_ptr(kept) == Arc::as_ptr(d))
        })
    }

    /// Rasterises lifted items at a press, as the lift itself prepares them,
    /// so the drag's frames only blit the image.
    pub(super) fn prepare_lift_sprite(&mut self) {
        if self.state.lifted.is_empty() {
            return;
        }
        let drawings: Vec<Arc<Drawing>> = self
            .state
            .lifted
            .iter()
            .map(|l| l.drawing.clone())
            .collect();
        let (to_screen, turn) = match &self.plan {
            Some(plan) => (plan.to_screen, plan.turn),
            None => {
                let (view, ..) = raster_view(self.state.view, self.raster, self.live());
                let grid = TileGrid::for_view(&view, self.options.tile_size, self.pixel);
                let (stretch, offset) = grid.placement(&self.state.view, self.state.size);
                (
                    grid.screen_transform(stretch, offset),
                    self.state.view.screen_turn(),
                )
            }
        };
        let palette = self.palette;
        let painting = Painting {
            to_screen,
            turn,
            origin: point(px(0.), px(0.)),
            palette: &palette,
            opacity: 1.,
            min_dash: self.options.lod.min_dash_pixels,
            recolor: None,
        };
        self.ensure_lift_sprite(&drawings, &painting);
    }

    /// Rasterises every lifted drawing together and adds the one image to
    /// `batch`, shifted by the drag; kept while the drawings and their
    /// placement stay the same. `false` when it cannot be kept, so the
    /// caller paints the drawings natively instead.
    pub(super) fn paint_lifted(
        &mut self,
        drawings: &[Arc<Drawing>],
        painting: &Painting,
        bounds: Bounds<Pixels>,
        shift: DVec2,
        batch: &mut Batch,
    ) -> bool {
        if !self.ensure_lift_sprite(drawings, painting) {
            return false;
        }
        let Some(sprite) = self.lift_sprite.as_mut() else {
            return false;
        };
        sprite.used = true;
        let (at, extent) = (sprite.rect.min, sprite.rect.size());
        let place = Bounds::new(
            point(
                bounds.origin.x + px((at.x + shift.x) as f32),
                bounds.origin.y + px((at.y + shift.y) as f32),
            ),
            size(px(extent.x as f32), px(extent.y as f32)),
        );
        batch.image(place, sprite.image.clone(), None);
        true
    }

    /// Keeps a sprite of `drawings` together at `painting`'s placement;
    /// `false` when it cannot be kept (see [`Self::paint_lifted`]).
    fn ensure_lift_sprite(&mut self, drawings: &[Arc<Drawing>], painting: &Painting) -> bool {
        let to_screen = painting.to_screen;
        let mut margin: f64 = 16.;
        let mut rect = WorldRect::EMPTY;
        for drawing in drawings {
            for (text, _, style, index) in drawing.texts() {
                let full = drawing.to_output(index, &to_screen, 1.);
                let (_, size) = drawing.text_on_screen(style, index, &full, painting.turn, 1.);
                margin = margin.max(size * (text.chars().count() as f64 * 0.7 + 1.));
            }
            rect = rect.union(drawing.bounds().transform(&to_screen));
        }
        let rect = rect.inflate(margin);
        let frame = WorldRect::new(DVec2::ZERO, self.state.size);
        if rect.is_empty() {
            return false;
        }
        if rect.size().x > frame.size().x * 2. || rect.size().y > frame.size().y * 2. {
            return false;
        }
        let mut linear = [0; 6];
        for (slot, value) in linear.iter_mut().zip(to_screen.to_cols_array()) {
            *slot = value.to_bits();
        }
        let kept = self.lift_kept(drawings, painting);
        if !kept {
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
                ..RasterLayer::new(drawings.to_vec())
            }];
            let Some(image) = self
                .rasterizer
                .rasterize(&job, &Cancel::default())
                .and_then(image_of)
            else {
                self.lift_sprite = None;
                return false;
            };
            self.stats.sprites += 1;
            let old = self.lift_sprite.replace(LiftSprite {
                drawings: drawings.to_vec(),
                linear,
                opacity: painting.opacity.to_bits(),
                pixel: self.pixel.to_bits(),
                rect: WorldRect::new(low / p, (low + size) / p),
                image,
                used: false,
            });
            self.retired.extend(old.map(|s| s.image));
        }
        true
    }

    pub(super) fn finish_tile(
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
}
