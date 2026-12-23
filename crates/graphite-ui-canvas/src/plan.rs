use crate::drawing::{Drawing, is_level};
use crate::geom::WorldRect;
use crate::item::ItemId;
use crate::layer::{CanvasLayer, DrawQuery, DrawSink, LayerCache, LayerId, LayerProps};
use crate::paint::{Align, Baseline, Paint};
use crate::tiles::{Revisions, TileGrid, TileKey};
use glam::{DAffine2, DVec2, IVec2};
use graphite_ui::gpui_kit::SharedString;
use graphite_ui_view::{Cause, Degraded, LodPolicy, Quality, View2d};
use std::collections::HashMap;
use std::sync::Arc;

/// A layer and its settings, as the canvas keeps them.
pub struct LayerEntry {
    pub id: LayerId,
    pub props: LayerProps,
    pub(crate) layer: Box<dyn CanvasLayer>,
}

impl LayerEntry {
    pub fn layer(&self) -> &dyn CanvasLayer {
        self.layer.as_ref()
    }
    /// A layer with a tint, a blend mode or a clip is always rasterised.
    pub fn cache(&self) -> LayerCache {
        if self.props.styled() {
            return LayerCache::Raster;
        }
        self.props
            .cache
            .unwrap_or_else(|| self.layer.default_cache())
    }
    /// Whether tiles draw a layer that asks for its content as it paints.
    pub(crate) fn in_parts(&self) -> bool {
        self.layer.default_cache() == LayerCache::Native
    }
}

/// The shown layers in paint order, neighbours that share tiles together.
pub(crate) fn groups(layers: &[LayerEntry]) -> Vec<Vec<usize>> {
    let shares = |i: &usize| {
        let entry = &layers[*i];
        entry.cache() == LayerCache::Raster && !entry.props.styled()
    };
    let shown: Vec<usize> = (0..layers.len())
        .filter(|&i| layers[i].props.shown())
        .collect();
    shown
        .chunk_by(|a, b| shares(a) && shares(b))
        .map(<[usize]>::to_vec)
        .collect()
}

/// What the last plan and paint did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct CanvasStats {
    /// Item drawings in the tiles and previews on screen (an item across
    /// two tiles counts twice), and items they left out as too small.
    pub items_drawn: usize,
    pub items_dropped: usize,
    /// Items drawn as a rectangle of their main paint, under `LodPolicy::proxy_pixels`.
    pub items_simplified: usize,
    /// Pixel-sized text left out of the tiles on screen, where it would crowd.
    pub tile_labels_thinned: usize,
    /// Items just added or changed, drawn over the tiles until the tiles hold them.
    pub items_bridged: usize,
    /// Areas a removal or a move left stale in the tiles, drawn from the
    /// layers until the tiles are redrawn.
    pub areas_patched: usize,
    pub labels_drawn: usize,
    /// Left out by collision or the label cap.
    pub labels_culled: usize,
    pub tiles_wanted: usize,
    pub tiles_drawn: usize,
    /// Drawn from another scale while the view zooms.
    pub tiles_stretched: usize,
    /// Wanted but not yet rasterised, or shown stale meanwhile.
    pub tiles_pending: usize,
    /// Tiles uploaded to GPUI since the canvas was made.
    pub tiles_uploaded: usize,
    /// Groups painted in order: tile sets and native layers.
    pub bands: usize,
    /// Tile sets shown from a whole-view preview while the view turns.
    pub previews: usize,
    /// Native drawings GPUI cannot draw, rasterised to sprites this frame.
    pub sprites: usize,
    /// Tiles of tile sources still loading, drawn from an ancestor meanwhile.
    pub source_pending: usize,
    /// Tiles of tile sources that failed to load.
    pub source_failed: usize,
    pub plan_ms: f64,
    /// The mean time of the tiles rasterised since the last plan.
    pub raster_ms: f64,
    pub paint_ms: f64,
    /// The canvas's whole share of the last frame on the UI thread: its
    /// render, plan, gathering what to rasterise, and paint.
    pub frame_ms: f64,
    pub cache_bytes: usize,
}

/// The view a plan is made for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pub view: View2d,
    /// Logical pixels.
    pub size: DVec2,
    /// Device pixels per logical pixel.
    pub pixel: f64,
}

impl Frame {
    pub fn visible(&self) -> WorldRect {
        let corners = [
            DVec2::ZERO,
            DVec2::new(self.size.x, 0.),
            self.size,
            DVec2::new(0., self.size.y),
        ];
        WorldRect::from_points(corners.map(|c| self.view.to_world(c, self.size)))
    }
}

pub(crate) enum Band {
    Tiles {
        set: u32,
        layers: Vec<usize>,
        /// Visible tiles nearest the pointer first, then the margin ring.
        keys: Vec<TileKey>,
        /// How many of `keys` are visible.
        visible: usize,
    },
    Native {
        layer: usize,
        drawings: Vec<Arc<Drawing>>,
    },
}

/// The scale, rotation and aspect tiles are drawn at: the view's own once
/// it rests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RasterPose {
    pub scale: f64,
    pub rotation: f64,
    pub aspect: f64,
}

impl RasterPose {
    pub fn of(view: &View2d) -> Self {
        Self {
            scale: view.scale,
            rotation: view.rotation,
            aspect: view.aspect,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LabelCandidate {
    pub text: SharedString,
    /// Logical pixels.
    pub anchor: DVec2,
    pub size: f64,
    pub align: Align,
    pub baseline: Baseline,
    pub priority: i32,
    pub paint: Paint,
    pub family: Option<SharedString>,
    /// The band it is painted above.
    pub band: usize,
    /// The drawing it comes from: lines of one drawing never cull each other.
    pub owner: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlacedLabel {
    pub text: SharedString,
    /// The top left of the estimated line box, in logical pixels of the canvas.
    pub origin: DVec2,
    pub anchor: DVec2,
    pub align: Align,
    pub size: f64,
    pub line_height: f64,
    pub paint: Paint,
    pub family: Option<SharedString>,
    pub band: usize,
}

impl PlacedLabel {
    /// Where its line starts once shaped `width` wide.
    pub(crate) fn start(&self, width: f64) -> DVec2 {
        let x = line_origin(self.anchor, self.align, Baseline::Top, self.size, width).x;
        DVec2::new(x, self.origin.y)
    }
}

pub(crate) struct Plan {
    pub grid: TileGrid,
    /// Device pixels from the tile grid to the screen: stretch and offset.
    pub stretch: f64,
    pub offset: DVec2,
    /// World to logical screen pixels, exactly as the tiles are placed.
    pub to_screen: DAffine2,
    /// The view's rotation on screen.
    pub turn: f64,
    /// The view turns, its aspect changes or it zooms live: tile sets are
    /// shown from a raster of the whole view until it rests.
    pub preview: bool,
    pub bands: Vec<Band>,
    pub labels: Vec<PlacedLabel>,
    pub stats: CanvasStats,
    pub quality: Quality,
}

pub(crate) struct PlanInput<'a> {
    pub layers: &'a [LayerEntry],
    pub frame: Frame,
    /// The pose tiles are drawn at; the frame's own once it rests.
    pub raster: RasterPose,
    pub tile_size: u32,
    pub revisions: &'a Revisions,
    pub lod: &'a LodPolicy,
    /// Below this view scale, labels are hidden; at infinity none are gathered.
    pub label_min_scale: f64,
    pub pointer: Option<DVec2>,
    /// A change of scale is shown from whole-view rasters drawn each frame,
    /// as a rasteriser that keeps up allows, rather than from stretched tiles.
    pub live: bool,
    /// Items lifted out of their layers, sorted per layer.
    pub hidden: &'a HashMap<LayerId, Vec<ItemId>>,
}

impl PlanInput<'_> {
    fn hidden(&self, layer: LayerId) -> &[ItemId] {
        self.hidden.get(&layer).map_or(&[], Vec::as_slice)
    }
}

/// The view tiles are drawn at, and whether it is a preview of the view: the
/// tiles' pose at rest, the view itself while a turn or a live zoom previews.
pub(crate) fn raster_view(view: View2d, raster: RasterPose, live: bool) -> (View2d, bool, bool) {
    let turned = raster.rotation != view.rotation || raster.aspect != view.aspect;
    let preview = turned || (live && raster.scale != view.scale);
    let view = if preview {
        view
    } else {
        View2d {
            scale: raster.scale,
            ..view
        }
    };
    (view, preview, turned)
}

/// Plans a frame: tiles wanted per tile set, native drawings and labels. Pure.
pub(crate) fn plan(input: &PlanInput) -> Plan {
    let frame = &input.frame;
    let (view, preview, turned) = raster_view(frame.view, input.raster, input.live);
    let grid = TileGrid::for_view(&view, input.tile_size, frame.pixel);
    let (stretch, offset) = grid.placement(&frame.view, frame.size);
    let to_screen = grid.screen_transform(stretch, offset);
    let visible = frame.visible();
    let ppu = frame.view.scale;
    let mut stats = CanvasStats::default();
    let mut quality = Quality::default();
    let mut bands = Vec::new();
    let (mut candidates, mut owners) = (Vec::new(), 0);

    let turn = frame.view.screen_turn();
    let (wanted, visible_tiles) = if preview {
        (Vec::new(), 0)
    } else {
        wanted_tiles(&grid, stretch, offset, frame, input.pointer)
    };
    let whole = |layer: usize| {
        let mut sink = DrawSink::default();
        let Some(region) = input.layers[layer].props.clipped(visible) else {
            return sink.drawings;
        };
        let query = DrawQuery {
            region,
            pixels_per_unit: ppu,
            lod: input.lod,
            texts_only: false,
            max_texts: usize::MAX,
            hidden: input.hidden(input.layers[layer].id),
            part: false,
        };
        input.layers[layer].layer.draw(&query, &mut sink);
        sink.drawings
    };
    for layers in groups(input.layers) {
        let entry = &input.layers[layers[0]];
        if entry.cache() == LayerCache::Native {
            bands.push(Band::Native {
                layer: layers[0],
                drawings: whole(layers[0]),
            });
            continue;
        }
        for &layer in layers.iter().filter(|l| input.layers[**l].in_parts()) {
            whole(layer);
        }
        let set = entry.id.0;
        let keys = wanted
            .iter()
            .map(|at| {
                let revision = input.revisions.of(set, &grid.tile_bounds(*at));
                TileKey::new(set, &grid, *at, revision)
            })
            .collect();
        // A styled layer's text is in its tiles, to be styled with the rest.
        let labelled = input.label_min_scale < f64::INFINITY && !entry.props.styled();
        for &layer in layers.iter().filter(|_| labelled) {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region: visible,
                pixels_per_unit: ppu,
                lod: input.lod,
                texts_only: true,
                max_texts: input.lod.max_labels.saturating_mul(4),
                hidden: input.hidden(input.layers[layer].id),
                part: false,
            };
            input.layers[layer].layer.draw(&query, &mut sink);
            stats.labels_culled += sink.over_limit;
            for drawing in &sink.drawings {
                owners += 1;
                level_texts(
                    drawing,
                    &to_screen,
                    turn,
                    input.lod.legibility_pixels,
                    (bands.len(), owners, true),
                    &mut candidates,
                );
            }
        }
        bands.push(Band::Tiles {
            set,
            layers,
            keys,
            visible: visible_tiles,
        });
    }

    let labels = if frame.view.scale < input.label_min_scale {
        stats.labels_culled += candidates.len();
        Vec::new()
    } else {
        let (labels, culled) = place_labels(candidates, input.lod.max_labels, frame.size);
        stats.labels_culled += culled;
        labels
    };
    if stats.labels_culled > 0 {
        quality.push("labels", Degraded::Reduced, Cause::Budget);
    }
    stats.labels_drawn = labels.len();
    stats.bands = bands.len();
    if turned {
        quality.push("tiles", Degraded::Reduced, Cause::Other("preview".into()));
    }
    stats.tiles_wanted = bands
        .iter()
        .map(|b| match b {
            Band::Tiles { keys, .. } => keys.len(),
            Band::Native { .. } => 0,
        })
        .sum();
    Plan {
        grid,
        stretch,
        offset,
        to_screen,
        turn,
        preview,
        bands,
        labels,
        stats,
        quality,
    }
}

/// The visible tiles, nearest `pointer` (else the centre) first, then a ring
/// of one tile around them.
fn wanted_tiles(
    grid: &TileGrid,
    stretch: f64,
    offset: DVec2,
    frame: &Frame,
    pointer: Option<DVec2>,
) -> (Vec<IVec2>, usize) {
    let device = WorldRect::new(
        -offset / stretch,
        (frame.size * frame.pixel - offset) / stretch,
    );
    let (low, high) = grid.cover(device);
    let side = f64::from(grid.size);
    let focus = (pointer.unwrap_or(frame.size / 2.) * frame.pixel - offset) / stretch;
    let mut tiles: Vec<(bool, f64, IVec2)> = Vec::new();
    for y in low.y - 1..=high.y + 1 {
        for x in low.x - 1..=high.x + 1 {
            let at = IVec2::new(x, y);
            let margin = x < low.x || x > high.x || y < low.y || y > high.y;
            let center = (at.as_dvec2() + 0.5) * side;
            tiles.push((margin, center.distance_squared(focus), at));
        }
    }
    tiles.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let visible = tiles.iter().filter(|tile| !tile.0).count();
    (tiles.into_iter().map(|(_, _, at)| at).collect(), visible)
}

/// Level, legible text of a drawing, as label candidates; with
/// `pixels_only`, only text sized in pixels, as tiles hold the rest.
pub(crate) fn level_texts(
    drawing: &Drawing,
    to_screen: &DAffine2,
    turn: f64,
    legibility: f64,
    (band, owner, pixels_only): (usize, usize, bool),
    out: &mut Vec<LabelCandidate>,
) {
    for (text, at, style, index) in drawing.texts() {
        if pixels_only && !drawing.text_in_pixels(style, index) {
            continue;
        }
        let full = drawing.to_output(index, to_screen, 1.);
        let (angle, size) = drawing.text_on_screen(style, index, &full, turn, 1.);
        if !is_level(angle) || size < legibility || style.halo.is_some() {
            continue;
        }
        out.push(LabelCandidate {
            band,
            owner,
            text: text.clone(),
            anchor: full.transform_point2(at),
            size,
            align: style.align,
            baseline: style.baseline,
            priority: style.priority,
            paint: style.paint,
            family: style.family.clone(),
        });
    }
}

/// The line box of a label from its anchor, before shaping: an estimate
/// that collision culling is safe with.
fn label_box(c: &LabelCandidate) -> (DVec2, DVec2) {
    let width = 0.56 * c.size * c.text.chars().count() as f64;
    let origin = line_origin(c.anchor, c.align, c.baseline, c.size, width);
    (origin, DVec2::new(width, line_height(c.size)))
}

pub(crate) fn line_height(size: f64) -> f64 {
    1.25 * size
}

/// The top left of a line `width` wide, placed from `anchor` by its
/// alignment and baseline: labels and the text editor share it.
pub(crate) fn line_origin(
    anchor: DVec2,
    align: Align,
    baseline: Baseline,
    size: f64,
    width: f64,
) -> DVec2 {
    let height = line_height(size);
    let x = match align {
        Align::Start => anchor.x,
        Align::Center => anchor.x - width / 2.,
        Align::End => anchor.x - width,
    };
    let y = match baseline {
        Baseline::Top => anchor.y,
        Baseline::Middle => anchor.y - height / 2.,
        Baseline::Alphabetic => anchor.y - height * 0.78,
        Baseline::Bottom => anchor.y - height,
    };
    DVec2::new(x, y)
}

/// Keeps the labels on screen that collide with no label of another
/// drawing of higher priority (then earlier), up to `max`; returns them and
/// how many collided or were over the cap.
pub(crate) fn place_labels(
    mut candidates: Vec<LabelCandidate>,
    max: usize,
    frame: DVec2,
) -> (Vec<PlacedLabel>, usize) {
    const CELL: f64 = 32.;
    candidates.sort_by_key(|c| std::cmp::Reverse(c.priority));
    let screen = WorldRect::new(DVec2::ZERO, frame);
    let mut grid: HashMap<(i32, i32), Vec<(WorldRect, usize)>> = HashMap::new();
    let mut placed = Vec::new();
    let mut culled = 0;
    for c in candidates {
        let (origin, size) = label_box(&c);
        let rect = WorldRect::new(origin, origin + size);
        if !rect.intersects(&screen) {
            continue;
        }
        if placed.len() >= max {
            culled += 1;
            continue;
        }
        let cells = |f: fn(f64) -> f64| {
            (
                (f(rect.min.x / CELL), f(rect.min.y / CELL)),
                (f(rect.max.x / CELL), f(rect.max.y / CELL)),
            )
        };
        let ((x0, y0), (x1, y1)) = cells(f64::floor);
        let (x0, y0, x1, y1) = (x0 as i32, y0 as i32, x1 as i32, y1 as i32);
        let overlaps = (y0..=y1).any(|y| {
            (x0..=x1).any(|x| {
                grid.get(&(x, y)).is_some_and(|boxes| {
                    boxes.iter().any(|(other, owner)| {
                        *owner != c.owner && other.intersect(rect).size().min_element() > 0.
                    })
                })
            })
        });
        if overlaps {
            culled += 1;
            continue;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                grid.entry((x, y)).or_default().push((rect, c.owner));
            }
        }
        placed.push(PlacedLabel {
            text: c.text,
            origin,
            anchor: c.anchor,
            align: c.align,
            size: c.size,
            line_height: size.y,
            paint: c.paint,
            family: c.family,
            band: c.band,
        });
    }
    (placed, culled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::Token;

    fn label(text: &str, x: f64, y: f64, priority: i32) -> LabelCandidate {
        LabelCandidate {
            text: text.to_owned().into(),
            anchor: DVec2::new(x, y),
            size: 10.,
            align: Align::Start,
            baseline: Baseline::Top,
            priority,
            paint: Paint::Token(Token::Text),
            family: None,
            band: 0,
            // Labels of one first letter come from one drawing.
            owner: usize::from(text.as_bytes()[0]),
        }
    }

    #[test]
    fn labels_cull_by_collision_priority_and_cap() {
        let frame = DVec2::new(200., 100.);
        // (candidates, cap, kept, culled)
        for (name, candidates, max, kept, culled) in [
            (
                "apart",
                vec![label("aa", 0., 0., 0), label("bb", 100., 50., 0)],
                10,
                vec!["aa", "bb"],
                0,
            ),
            (
                "overlap keeps the first",
                vec![label("aa", 0., 0., 0), label("bb", 5., 2., 0)],
                10,
                vec!["aa"],
                1,
            ),
            (
                "priority wins",
                vec![label("aa", 0., 0., 0), label("bb", 5., 2., 1)],
                10,
                vec!["bb"],
                1,
            ),
            (
                "touching edges",
                vec![label("aa", 0., 0., 0), label("bb", 0., 12.5, 0)],
                10,
                vec!["aa", "bb"],
                0,
            ),
            (
                "lines of one drawing 1.2 em apart are all kept",
                vec![label("l1", 0., 0., 0), label("l2", 0., 12., 0)],
                10,
                vec!["l1", "l2"],
                0,
            ),
            (
                "off screen is not culled",
                vec![label("aa", 500., 0., 0)],
                10,
                vec![],
                0,
            ),
            (
                "cap",
                vec![
                    label("aa", 0., 0., 0),
                    label("bb", 100., 50., 0),
                    label("cc", 0., 60., 0),
                ],
                2,
                vec!["aa", "bb"],
                1,
            ),
        ] {
            let (placed, count) = place_labels(candidates, max, frame);
            let texts: Vec<&str> = placed.iter().map(|p| p.text.as_ref()).collect();
            assert_eq!((texts, count), (kept, culled), "{name}");
        }
    }

    #[test]
    fn a_zoom_is_previewed_only_when_live_or_turned() {
        use crate::item::{ItemId, Rect};
        use crate::layer::{ItemLayer, LayerProps};
        use crate::paint::ShapeStyle;
        let mut layer = ItemLayer::new();
        let rect = WorldRect::new(DVec2::ZERO, DVec2::splat(40.));
        layer.insert(
            ItemId(1),
            Rect::new(rect, ShapeStyle::filled(Token::Accent)),
        );
        let layers = [LayerEntry {
            id: LayerId(0),
            props: LayerProps::new("items"),
            layer: Box::new(layer),
        }];
        let view = View2d::default();
        let (revisions, lod, hidden) = (Revisions::default(), LodPolicy::default(), HashMap::new());
        // (raster scale, raster rotation, live, then whether tile sets are previewed)
        for (scale, rotation, live, preview) in [
            (1., 0., true, false),
            (1.5, 0., false, false),
            (1.5, 0., true, true),
            (1., 0.3, false, true),
        ] {
            let made = plan(&PlanInput {
                layers: &layers,
                frame: Frame {
                    view,
                    size: DVec2::new(200., 100.),
                    pixel: 1.,
                },
                raster: RasterPose {
                    scale,
                    rotation,
                    aspect: 1.,
                },
                tile_size: 256,
                revisions: &revisions,
                lod: &lod,
                label_min_scale: 0.,
                pointer: None,
                live,
                hidden: &hidden,
            });
            assert_eq!(made.preview, preview, "{scale} {rotation} {live}");
            assert_eq!(made.stats.tiles_wanted == 0, preview);
            let reduced = made.quality.0.iter().any(|d| d.layer == "tiles");
            assert_eq!(
                reduced,
                rotation != 0.,
                "only a turn draws at reduced quality"
            );
        }
    }
}
