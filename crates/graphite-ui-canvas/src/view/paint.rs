use super::*;
use crate::drawing::{Drawing, Painter};
use crate::geom::WorldRect;
use crate::native::{self, Batch, Painting};
use crate::paint::{Length, Paint, ShapeStyle, Stroke, Token};
use crate::plan::{Band, Frame, Plan, PlanInput, RasterPose, plan};
use crate::ruler::RulerAxis;
use crate::state::ItemKey;
use crate::sweep::MOST_NATIVE;

/// Milliseconds a frame spends at most on rasterising preview cells.
const PREVIEW_RASTER_MS: f64 = 1.;
use crate::text_edit::{AREA_INSET, box_editor, editor_box};
/// Pixels a text box's editor wraps past the box's width: the fonts on
/// screen measure a little apart from those that fit the box.
const BOX_SLACK: f64 = 2.;
use crate::tiles::{TileGrid, TileKey};
use glam::{DAffine2, DMat2, DVec2, IVec2};

/// The tool cursor's dot: pixels right and down of the pointer, and its radius.
const CURSOR_DOT: (f64, f64) = (14., 4.);
use graphite_ui::gpui_kit::component::input::{
    Enter, Escape, Input, InputEvent, InputState, Textarea, TextareaState,
};
use graphite_ui::gpui_kit::component::{Sizable, Size};
use graphite_ui::gpui_kit::{
    AnyElement, App, AppContext, Bounds, BoxShadow, ContentMask, Context, Corners, Focusable,
    InteractiveElement, IntoElement, ParentElement, Pixels, RenderImage, SharedString, Styled,
    TextRun, Window, div, fill as gpui_fill, point, px,
};
use graphite_ui::strings::Text;
use graphite_ui_view::View2d;
use std::sync::Arc;
use std::time::Instant;

/// Commits the editor when it really loses focus, not when it regains it,
/// so that neither typed nor composing text is lost; repaints as it changes.
fn watch_editor<E: EventEmitter<InputEvent> + Focusable + 'static>(
    input: &Entity<E>,
    window: &mut Window,
    cx: &mut Context<CanvasView>,
) -> Subscription {
    cx.subscribe_in(input, window, |this, input, event, window, cx| {
        if matches!(event, InputEvent::Blur) && !input.focus_handle(cx).is_focused(window) {
            this.commit_text_edit(cx);
        } else if matches!(event, InputEvent::Change) {
            this.retype_editor(cx);
            cx.notify();
        }
    })
}

impl CanvasView {
    pub(super) fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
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
                        let canvas = Some(bounds);
                        self.paint_native(drawings, &painting, canvas, canvas, window, cx);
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
            let steady =
                std::mem::replace(&mut self.last_to_screen, plan.to_screen) == plan.to_screen;
            let large = (self.state.preview_rows()).is_some_and(|p| p.len() > MOST_NATIVE);
            if let Some(cells) = self.state.preview_drawings() {
                self.paint_tint(&cells, large, steady, &painting(1.), bounds, window, cx);
            } else if let Some(cells) = self.state.selection_drawings() {
                self.paint_tint(&cells, true, steady, &painting(1.), bounds, window, cx);
            }
            for (id, image) in self.paint_interactive(&painting(1.), bounds, window, cx) {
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
        if self.lift_sprite.as_ref().is_some_and(|s| !s.used) {
            self.retired
                .extend(self.lift_sprite.take().map(|s| s.image));
        }
        if let Some(sprite) = &mut self.lift_sprite {
            sprite.used = false;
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
    pub(super) fn plan_overview(&mut self) {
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
                        self.paint_native(drawings, &painting, None, None, window, cx);
                    }
                }
            }
            let corners = self.view_corners();
            let mut painter = Painter::new();
            let outline = ShapeStyle::filled(Paint::Faded(Token::Accent, 0.12))
                .stroke(Stroke::new(Token::Accent, Length::Pixels(1.5)));
            painter.polygon(&corners, &outline);
            let mut batch = Batch::new();
            native::paint_drawing(&painter.finish(), &painting(1.), &mut batch);
            batch.finish(None, window, cx);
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
    pub(super) fn paint_tiles(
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

    /// Paints the cells of a preview or a large selection: a `large` one as
    /// images of its settled cells, rasterised a few a frame while the view
    /// is `steady`, and the rest natively.
    #[allow(clippy::too_many_arguments)]
    fn paint_tint(
        &mut self,
        cells: &[(Arc<Drawing>, bool)],
        large: bool,
        steady: bool,
        painting: &Painting,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let began = Instant::now();
        let mut batch = Batch::new();
        for (drawing, fresh) in cells {
            let raster = steady && began.elapsed().as_secs_f64() * 1e3 < PREVIEW_RASTER_MS;
            if large && !fresh && self.paint_sprite(drawing, painting, bounds, raster, &mut batch) {
                continue;
            }
            self.batch_drawing(drawing, painting, None, &mut batch);
        }
        self.finish_batch(batch, None, began, window, cx);
    }

    /// Paints drawings in order; with `sprites`, the canvas's bounds, those
    /// that need one are drawn through a sprite, and otherwise left out;
    /// with `layer`, in GPUI layers over it.
    pub(super) fn paint_native(
        &mut self,
        drawings: &[Arc<Drawing>],
        painting: &Painting,
        sprites: Option<Bounds<Pixels>>,
        layer: Option<Bounds<Pixels>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let began = Instant::now();
        let mut batch = Batch::new();
        for drawing in drawings {
            self.batch_drawing(drawing, painting, sprites, &mut batch);
        }
        self.finish_batch(batch, layer, began, window, cx);
    }

    fn batch_drawing(
        &mut self,
        drawing: &Arc<Drawing>,
        painting: &Painting,
        sprites: Option<Bounds<Pixels>>,
        batch: &mut Batch,
    ) {
        match sprites.filter(|_| native::needs_sprite(drawing, painting)) {
            Some(bounds) => _ = self.paint_sprite(drawing, painting, bounds, true, batch),
            None if native::needs_sprite(drawing, painting) => {}
            None => native::paint_drawing(drawing, painting, batch),
        }
    }

    /// Paints a batch begun at `began`, keeping its images for GPUI's atlas.
    fn finish_batch(
        &mut self,
        mut batch: Batch,
        layer: Option<Bounds<Pixels>>,
        began: Instant,
        window: &mut Window,
        cx: &mut App,
    ) {
        // New images time GPUI's uploads too, the rest of the drawing with them.
        let mut fresh = 0.;
        for (id, image) in std::mem::take(&mut batch.images) {
            let size = image.size(0);
            if self.images.insert(id, (image, true)).is_none() {
                fresh += f64::from(size.width.0) * f64::from(size.height.0);
            }
        }
        batch.finish(layer, window, cx);
        if fresh > 0. {
            self.upload_ms.1 += began.elapsed().as_secs_f64() * 1e3;
            self.upload_ms.2 += fresh / f64::from(self.options.tile_size).powi(2);
        }
    }

    /// Draws again, from the layers, the patches of tile band `index` that
    /// lie on a tile of `stale`: the background, the bands below, then the
    /// band's own items, all within the patch.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_patches<'a>(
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
        if self.styled(layers) {
            return;
        }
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
            let most = Some(MOST_PATCHED);
            let (drawn, _) = self.raster_layers(layers, area, plan.grid.scale, most);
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
                            self.paint_native(drawings, &painting, Some(bounds), None, window, cx);
                        }
                    }
                }
                for layer in &drawn {
                    let painting = painting(layer.opacity);
                    self.paint_native(&layer.drawings, &painting, Some(bounds), None, window, cx);
                }
            });
        }
    }

    /// Lifted items, the selection overlay and handles, then the active tool's overlay.
    pub(super) fn paint_interactive(
        &mut self,
        painting: &Painting,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<(u64, Arc<RenderImage>)> {
        let mut batch = Batch::new();
        for bridge in &self.bridges {
            let lifted = self.state.hidden.get(&bridge.key.0);
            if lifted.is_none_or(|ids| ids.binary_search(&bridge.key.1).is_err()) {
                native::paint_drawing(&bridge.drawing, painting, &mut batch);
            }
        }
        let edited: Option<(Arc<Drawing>, DAffine2)> = self
            .state
            .editing
            .as_ref()
            .map(|e| (e.lifted.drawing.clone(), e.lifted.transform));
        let mut gesture: Vec<ItemKey> = self.state.lifted();
        gesture.extend(self.state.editing.as_ref().map(|e| e.lifted.key));
        let stateful: Vec<(Arc<Drawing>, DAffine2)> = self
            .state
            .stateful
            .iter()
            .map(|(l, _)| l)
            .filter(|l| !gesture.contains(&l.key))
            .map(|l| (l.drawing.clone(), l.transform))
            .collect();
        let lifted: Vec<(Arc<Drawing>, DAffine2)> = self
            .state
            .lifted
            .iter()
            .map(|l| (l.drawing.clone(), l.transform))
            .collect();
        let native_one = |batch: &mut Batch, drawing: &Arc<Drawing>, transform: DAffine2| {
            let moved = Painting {
                to_screen: painting.to_screen * transform,
                ..*painting
            };
            native::paint_drawing(drawing, &moved, batch);
        };
        for (drawing, transform) in &stateful {
            native_one(&mut batch, drawing, *transform);
        }
        let shared = lifted
            .first()
            .map(|(_, t)| *t)
            .filter(|t| t.matrix2 == DMat2::IDENTITY && lifted.iter().all(|(_, u)| *u == *t));
        let blitted = shared.is_some_and(|t| {
            let drawings: Vec<Arc<Drawing>> = lifted.iter().map(|(d, _)| d.clone()).collect();
            // Avoids rasterising replaced handle-drag drawings every frame.
            if t.translation == DVec2::ZERO && !self.lift_kept(&drawings, painting) {
                return false;
            }
            let shift = painting.to_screen.matrix2.mul_vec2(t.translation);
            self.paint_lifted(&drawings, painting, bounds, shift, &mut batch)
        });
        if !blitted {
            for (drawing, transform) in &lifted {
                native_one(&mut batch, drawing, *transform);
            }
        }
        if let Some((drawing, transform)) = &edited {
            native_one(&mut batch, drawing, *transform);
        }
        let mut painter = Painter::new();
        self.state
            .decorations
            .paint(&self.state.decoration_cx(), &mut painter);
        native::paint_drawing(&painter.finish(), painting, &mut batch);
        if let Some(overlay) = &self.state.overlay {
            native::paint_drawing(overlay, painting, &mut batch);
        }
        if let Some((axis, at)) = self.guide {
            let seen = self.state.visible();
            let [a, b] = match axis {
                RulerAxis::X => [DVec2::new(seen.min.x, at.y), DVec2::new(seen.max.x, at.y)],
                RulerAxis::Y => [DVec2::new(at.x, seen.min.y), DVec2::new(at.x, seen.max.y)],
            };
            let mut painter = Painter::new();
            painter.line(a, b, &Stroke::new(Token::Accent, Length::Pixels(1.)));
            native::paint_drawing(&painter.finish(), painting, &mut batch);
        }
        if let (Some(cursor), Some(at), true) = (&self.armed.cursor, self.pointer, self.hovered) {
            let world = self.state.to_world(at);
            if let Some(ghost) = &cursor.ghost {
                let moved = Painting {
                    to_screen: painting.to_screen * DAffine2::from_translation(world),
                    ..*painting
                };
                native::paint_drawing(ghost, &moved, &mut batch);
            }
            if let Some(dot) = cursor.dot {
                // Below and right of the pointer's hot spot, ringed to show on any colour.
                let mut painter = Painter::new();
                painter.push_pixels(world);
                let ring = Stroke::new(Token::Background, Length::Pixels(1.5));
                let style = ShapeStyle::filled(dot).stroke(ring);
                painter.ellipse(
                    DVec2::splat(CURSOR_DOT.0),
                    DVec2::splat(CURSOR_DOT.1),
                    &style,
                );
                painter.pop_transform();
                native::paint_drawing(&painter.finish(), painting, &mut batch);
            }
        }
        let images = std::mem::take(&mut batch.images);
        batch.finish(None, window, cx);
        images
    }

    /// The text editor over the label it edits, at the label's size on
    /// screen; it follows the view and grows with what is typed. Text in
    /// a box is edited on several lines at the box's width.
    pub(super) fn editor_element(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editing_key = self.text_editing().map(|(key, _)| key);
        if editing_key.is_some_and(|key| self.state.item(key).is_none()) {
            self.cancel_text_edit(cx);
        }
        if std::mem::take(&mut self.refocus)
            && let Some((editor, _)) = &self.editor
            && editor.focus_handle(cx).is_focused(window)
        {
            window.focus(&self.focus, cx);
        }
        let editing = self.state.editing.as_ref()?;
        let (text, placement) = (editing.text.clone(), editing.placement);
        let fits = matches!(
            (&self.editor, text.wrap),
            (Some((Editor::Line(_), _)), None) | (Some((Editor::Lines(_), _)), Some(_))
        );
        if !fits {
            let editor = match text.wrap {
                None => Editor::Line(cx.new(|cx| InputState::new(window, cx))),
                Some(_) => {
                    Editor::Lines(cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 10_000)))
                }
            };
            let events = match &editor {
                Editor::Line(input) => watch_editor(input, window, cx),
                Editor::Lines(area) => watch_editor(area, window, cx),
            };
            self.editor = Some((editor, events));
        }
        let editor = self.editor.as_ref()?.0.clone();
        if std::mem::take(&mut self.editor_fresh) {
            let value = text.text.clone();
            match &editor {
                Editor::Line(input) => input.update(cx, |state, cx| {
                    state.set_value(value, window, cx);
                    state.focus(window, cx);
                    state.select_all(window, cx);
                }),
                Editor::Lines(area) => area.update(cx, |state, cx| {
                    state.set_value(value, window, cx);
                    state.focus(window, cx);
                    state.select_all(window, cx);
                }),
            }
        }
        let value = editor.value(cx);
        let to_screen = self.plan.as_ref().map_or_else(
            || view_transform(&self.state.view, self.state.size),
            |p| p.to_screen,
        );
        let turn = self.state.view.screen_turn();
        let size = editor_box(&text, &placement, &to_screen, turn, 0.).size;
        let font = native::font(text.style.family.as_ref(), window);
        let color = text.style.paint.resolve(&self.palette);
        let ring = vec![BoxShadow {
            color: self.palette.accent,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        }];
        let (commit, cancel) = (cx.entity(), cx.entity());
        let shell = div()
            .absolute()
            .bg(self.palette.surface)
            .shadow(ring)
            .occlude();
        let shell = match (&editor, text.wrap) {
            (Editor::Lines(area), Some(_)) => {
                let fit = box_editor(&text, &placement, &to_screen, turn, BOX_SLACK)?;
                let field = Textarea::new(area)
                    .appearance(false)
                    .with_size(Size::XSmall)
                    .w(px(fit.area_width as f32))
                    .p(px(0.))
                    .font_family(font.family)
                    .text_size(px(fit.size as f32))
                    .line_height(px(fit.line_height as f32))
                    .text_color(color);
                let ending = commit.clone();
                shell
                    .left(px(fit.origin.x as f32))
                    .top(px(fit.origin.y as f32))
                    .w(px(fit.width as f32))
                    .py(px(fit.padding as f32))
                    .pl(px(fit.padding as f32))
                    // Enter is a new line; Ctrl+Enter and Esc commit.
                    .capture_action(move |enter: &Enter, _, cx| {
                        if enter.secondary {
                            ending.update(cx, |this, cx| this.commit_text_edit(cx));
                            cx.stop_propagation();
                        }
                    })
                    .on_action(move |_: &Escape, _, cx| {
                        commit.update(cx, |this, cx| this.commit_text_edit(cx));
                    })
                    .child(
                        div()
                            .relative()
                            .left(px(-AREA_INSET as f32))
                            .w(px(fit.area_width as f32))
                            .child(field),
                    )
            }
            _ => {
                let Editor::Line(input) = &editor else {
                    return None;
                };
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
                let field = Styled::h(
                    Input::new(input).appearance(false),
                    px(line.line_height as f32),
                )
                .w_full()
                .p(px(0.))
                .font_family(font.family)
                .text_size(px(line.size as f32))
                .line_height(px(line.line_height as f32))
                .text_color(color);
                shell
                    .left(px(line.origin.x as f32))
                    .top(px(line.origin.y as f32))
                    .w(px((width + line.size) as f32))
                    .h(px(line.line_height as f32))
                    .on_action(move |_: &Enter, _, cx| {
                        commit.update(cx, |this, cx| this.commit_text_edit(cx));
                    })
                    .on_action(move |_: &Escape, _, cx| {
                        cancel.update(cx, |this, cx| this.cancel_text_edit(cx));
                    })
                    .child(field)
            }
        };
        Some(shell.into_any_element())
    }

    pub(super) fn stats_line(&self) -> SharedString {
        let s = &self.stats;
        Text::CanvasStats.fill(&[
            ("items", &s.items_drawn),
            ("tiles", &format!("{}/{}", s.tiles_drawn, s.tiles_wanted)),
            ("labels", &s.labels_drawn),
            ("ms", &format!("{:.1}", s.plan_ms + s.paint_ms)),
        ])
    }
}
