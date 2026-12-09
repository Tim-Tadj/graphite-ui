use crate::drawing::{Drawing, is_level, text_on_screen};
use crate::geom::WorldRect;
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
    pub fn cache(&self) -> LayerCache {
        self.props
            .cache
            .unwrap_or_else(|| self.layer.default_cache())
    }
}

/// What the last plan and paint did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct CanvasStats {
    /// Item drawings sent to the rasteriser for the tiles started since the
    /// last plan (an item across two tiles counts twice), and items left out
    /// as too small to draw.
    pub items_drawn: usize,
    pub items_dropped: usize,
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
    pub plan_ms: f64,
    /// The mean time of the tiles rasterised since the last plan.
    pub raster_ms: f64,
    pub paint_ms: f64,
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
    },
    Native {
        layer: usize,
        drawings: Vec<Arc<Drawing>>,
    },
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
}

pub(crate) struct Plan {
    pub grid: TileGrid,
    /// Device pixels from the tile grid to the screen: stretch and offset.
    pub stretch: f64,
    pub offset: DVec2,
    /// World to logical screen pixels, exactly as the tiles are placed.
    pub to_screen: DAffine2,
    pub bands: Vec<Band>,
    pub labels: Vec<PlacedLabel>,
    pub stats: CanvasStats,
    pub quality: Quality,
}

pub(crate) struct PlanInput<'a> {
    pub layers: &'a [LayerEntry],
    pub frame: Frame,
    /// The scale the tiles are drawn at; the frame's own once it rests.
    pub raster_scale: f64,
    pub tile_size: u32,
    pub revisions: &'a Revisions,
    pub lod: &'a LodPolicy,
    /// Below this view scale, labels are hidden.
    pub label_min_scale: f64,
    pub pointer: Option<DVec2>,
}

/// Plans a frame: tiles wanted per tile set, native drawings and labels. Pure.
pub(crate) fn plan(input: &PlanInput) -> Plan {
    let frame = &input.frame;
    let view = View2d {
        scale: input.raster_scale,
        ..frame.view
    };
    let grid = TileGrid::for_view(&view, input.tile_size, frame.pixel);
    let (stretch, offset) = grid.placement(&frame.view, frame.size);
    let to_screen = DAffine2::from_mat2_translation(
        grid.linear() * (stretch / frame.pixel),
        offset / frame.pixel,
    );
    let visible = frame.visible();
    let ppu = frame.view.scale;
    let mut stats = CanvasStats::default();
    let mut quality = Quality::default();
    let mut bands = Vec::new();
    let mut candidates = Vec::new();

    let wanted = wanted_tiles(&grid, stretch, offset, frame, input.pointer);
    let shown: Vec<usize> = (0..input.layers.len())
        .filter(|&i| input.layers[i].props.visible && input.layers[i].props.opacity > 0.)
        .collect();
    let mut i = 0;
    while i < shown.len() {
        let entry = &input.layers[shown[i]];
        if entry.cache() == LayerCache::Native {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region: visible,
                pixels_per_unit: ppu,
                lod: input.lod,
                texts_only: false,
            };
            entry.layer.draw(&query, &mut sink);
            bands.push(Band::Native {
                layer: shown[i],
                drawings: sink.drawings,
            });
            i += 1;
            continue;
        }
        let start = i;
        while i < shown.len() && input.layers[shown[i]].cache() == LayerCache::Raster {
            i += 1;
        }
        let layers: Vec<usize> = shown[start..i].to_vec();
        let set = input.layers[layers[0]].id.0;
        let keys = wanted
            .iter()
            .map(|at| TileKey::new(set, &grid, *at, input.revisions.of(&grid.tile_bounds(*at))))
            .collect();
        for &layer in &layers {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region: visible,
                pixels_per_unit: ppu,
                lod: input.lod,
                texts_only: true,
            };
            input.layers[layer].layer.draw(&query, &mut sink);
            for drawing in &sink.drawings {
                level_texts(
                    drawing,
                    &to_screen,
                    input.lod.legibility_pixels,
                    &mut candidates,
                );
            }
        }
        bands.push(Band::Tiles { set, layers, keys });
    }

    let labels = if frame.view.scale < input.label_min_scale {
        stats.labels_culled = candidates.len();
        Vec::new()
    } else {
        let (labels, culled) = place_labels(candidates, input.lod.max_labels, frame.size);
        stats.labels_culled = culled;
        labels
    };
    if stats.labels_culled > 0 {
        quality.push("labels", Degraded::Reduced, Cause::Budget);
    }
    stats.labels_drawn = labels.len();
    stats.bands = bands.len();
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
) -> Vec<IVec2> {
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
    tiles.into_iter().map(|(_, _, at)| at).collect()
}

/// Level, legible text of a drawing, as label candidates.
pub(crate) fn level_texts(
    drawing: &Drawing,
    to_screen: &DAffine2,
    legibility: f64,
    out: &mut Vec<LabelCandidate>,
) {
    for (text, at, style, transform) in drawing.texts() {
        let (angle, size) = text_on_screen(style, &transform, to_screen, 1.);
        if !is_level(angle) || size < legibility {
            continue;
        }
        out.push(LabelCandidate {
            text: text.clone(),
            anchor: to_screen.transform_point2(transform.transform_point2(at)),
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
    let height = 1.25 * c.size;
    let x = match c.align {
        Align::Start => c.anchor.x,
        Align::Center => c.anchor.x - width / 2.,
        Align::End => c.anchor.x - width,
    };
    let y = match c.baseline {
        Baseline::Top => c.anchor.y,
        Baseline::Middle => c.anchor.y - height / 2.,
        Baseline::Alphabetic => c.anchor.y - height * 0.78,
        Baseline::Bottom => c.anchor.y - height,
    };
    (DVec2::new(x, y), DVec2::new(width, height))
}

/// Keeps the labels on screen that collide with no label of higher
/// priority (then earlier), up to `max`; returns them and how many collided
/// or were over the cap.
pub(crate) fn place_labels(
    mut candidates: Vec<LabelCandidate>,
    max: usize,
    frame: DVec2,
) -> (Vec<PlacedLabel>, usize) {
    const CELL: f64 = 32.;
    candidates.sort_by_key(|c| std::cmp::Reverse(c.priority));
    let screen = WorldRect::new(DVec2::ZERO, frame);
    let mut grid: HashMap<(i32, i32), Vec<(DVec2, DVec2)>> = HashMap::new();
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
                    boxes.iter().any(|(o, s)| {
                        WorldRect::new(*o, *o + *s)
                            .intersect(rect)
                            .size()
                            .min_element()
                            > 0.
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
                grid.entry((x, y)).or_default().push((origin, size));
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
}
