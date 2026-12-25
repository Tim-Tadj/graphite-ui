//! Streamed content: a [`TileSource`] loads tiles of a pyramid off the UI
//! thread and a [`TileLayer`] draws those a view needs, from the nearest
//! loaded ancestor until they arrive.
use crate::bitmap::{CanvasImage, ImageSampling};
use crate::drawing::{Drawing, Painter, Symbol};
use crate::geom::WorldRect;
use crate::layer::{
    CanvasLayer, Dirty, DrawQuery, DrawSink, LayerCache, LayerLoad, LoadCx, Loading,
};
use glam::{DAffine2, DVec2};
use graphite_ui_view::{CacheKey, CachePolicy, Cancel, LoadStatus, SharedBudget, SourceCache};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

/// The most tiles one view asks for; more means the pyramid lacks a level.
const MAX_TILES: usize = 1024;

/// A tile of a pyramid: its level, coarsest 0, and its column and row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceTile {
    pub level: u32,
    pub column: i64,
    pub row: i64,
}

/// What a tile holds: raster imagery or vector content, drawn alike.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TileContent {
    /// Stretched over the tile's world rectangle.
    Image(CanvasImage, ImageSampling),
    /// In world coordinates; a wrapping source's copies are shifted.
    Drawing(Arc<Drawing>),
}

impl TileContent {
    fn bytes(&self) -> usize {
        match self {
            Self::Image(image, _) => image.bytes(),
            Self::Drawing(drawing) => drawing.ops.len() * 64,
        }
    }
}

/// A grid of tiles per level: the world corner of tile (0, 0), each level's
/// tile size in world units (levels need not halve), the pixels across a
/// tile's image, and an extent or a horizontal wrap.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TilePyramid {
    pub origin: DVec2,
    /// Coarsest first.
    pub tile_sizes: Vec<DVec2>,
    pub tile_pixels: u32,
    /// Where tiles exist; `None` is unbounded.
    pub extent: Option<WorldRect>,
    /// The world repeats along x with this period, as a world map does.
    pub wrap_x: Option<f64>,
}

impl TilePyramid {
    pub fn new(origin: DVec2, tile_pixels: u32) -> Self {
        Self {
            origin,
            tile_sizes: Vec::new(),
            tile_pixels: tile_pixels.max(1),
            extent: None,
            wrap_x: None,
        }
    }
    /// `levels` levels over `extent`: one tile at level 0, each level
    /// halving the tiles of the one above.
    pub fn halving(extent: WorldRect, levels: u32, tile_pixels: u32) -> Self {
        let mut pyramid = Self::new(extent.min, tile_pixels).extent(extent);
        for level in 0..levels {
            pyramid = pyramid.level(extent.size() / f64::from(1u32 << level.min(31)));
        }
        pyramid
    }
    /// Adds a finer level whose tiles are `tile_size` world units.
    pub fn level(mut self, tile_size: DVec2) -> Self {
        self.tile_sizes.push(tile_size.max(DVec2::splat(1e-300)));
        self
    }
    pub fn extent(mut self, extent: WorldRect) -> Self {
        self.extent = Some(extent);
        self
    }
    pub fn wrap_x(mut self, period: f64) -> Self {
        self.wrap_x = (period > 0.).then_some(period);
        self
    }

    pub fn tile_rect(&self, tile: SourceTile) -> WorldRect {
        let size = self.tile_sizes[tile.level as usize];
        let min = self.origin + DVec2::new(tile.column as f64, tile.row as f64) * size;
        WorldRect::new(min, min + size)
    }
    /// The coarsest level with at least one image pixel per screen pixel
    /// at `pixels_per_unit`, else the finest.
    pub fn level_for(&self, pixels_per_unit: f64) -> u32 {
        let fine_enough =
            |size: &DVec2| size.x / f64::from(self.tile_pixels) * pixels_per_unit <= 1.;
        let last = self.tile_sizes.len().saturating_sub(1);
        self.tile_sizes.iter().position(fine_enough).unwrap_or(last) as u32
    }
    /// The tile at the level above that covers this one's centre.
    pub fn parent(&self, tile: SourceTile) -> Option<SourceTile> {
        let level = tile.level.checked_sub(1)?;
        let center = self.tile_rect(tile).center();
        let size = self.tile_sizes[level as usize];
        let cell = ((center - self.origin) / size).floor();
        Some(SourceTile {
            level,
            column: cell.x as i64,
            row: cell.y as i64,
        })
    }
    /// Columns per period at `level`, when wrapping.
    fn period(&self, level: u32) -> Option<i64> {
        let size = self.tile_sizes[level as usize];
        self.wrap_x
            .map(|period| ((period / size.x).round() as i64).max(1))
    }
    /// The tiles covering `region` at `pixels_per_unit`, nearest `around`
    /// first: each as the tile to load and the shift, a whole number of
    /// periods, it is drawn at.
    pub fn tiles(
        &self,
        region: WorldRect,
        pixels_per_unit: f64,
        around: DVec2,
    ) -> Vec<(SourceTile, f64)> {
        if self.tile_sizes.is_empty() || region.is_empty() {
            return Vec::new();
        }
        let level = self.level_for(pixels_per_unit);
        let size = self.tile_sizes[level as usize];
        let mut area = region;
        if let Some(extent) = self.extent {
            area.min.y = area.min.y.max(extent.min.y);
            area.max.y = area.max.y.min(extent.max.y);
            if self.wrap_x.is_none() {
                area.min.x = area.min.x.max(extent.min.x);
                area.max.x = area.max.x.min(extent.max.x);
            }
        }
        if area.is_empty() || area.size().min_element() < 0. {
            return Vec::new();
        }
        let first = ((area.min - self.origin) / size).floor();
        let last = ((area.max - self.origin) / size).ceil() - DVec2::ONE;
        let columns = (last.x - first.x + 1.).max(0.);
        let rows = (last.y - first.y + 1.).max(0.);
        if columns * rows > MAX_TILES as f64 * 4. {
            return Vec::new();
        }
        let mut tiles = Vec::new();
        for row in first.y as i64..=last.y as i64 {
            for column in first.x as i64..=last.x as i64 {
                let placed = SourceTile { level, column, row };
                let (column, shift) = match self.period(level) {
                    Some(n) => (column.rem_euclid(n), column.div_euclid(n) as f64),
                    None => (column, 0.),
                };
                let tile = SourceTile { level, column, row };
                let distance = self.tile_rect(placed).center().distance_squared(around);
                tiles.push((distance, tile, shift * self.wrap_x.unwrap_or(0.)));
            }
        }
        tiles.sort_by(|a, b| a.0.total_cmp(&b.0));
        tiles.truncate(MAX_TILES);
        tiles
            .into_iter()
            .map(|(_, tile, shift)| (tile, shift))
            .collect()
    }
}

/// A pyramid of tiles loaded on demand: map imagery, vector tiles, a huge
/// image. Loads run off the UI thread, several at once.
pub trait TileSource: Send + Sync + 'static {
    fn pyramid(&self) -> &TilePyramid;
    /// Loads one tile; it may stop early once `cancel` is raised, as the
    /// tile is no longer wanted.
    fn load(&self, tile: SourceTile, cancel: &Cancel) -> Result<TileContent, String>;
}

/// A tile with its chain of ancestors, so the cache keeps those that stand in.
#[derive(Clone, Debug)]
struct Key {
    tile: SourceTile,
    up: Option<Arc<Key>>,
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.tile == other.tile
    }
}
impl Eq for Key {}
impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tile.hash(state);
    }
}
impl CacheKey for Key {
    fn stand_in(&self) -> Option<Self> {
        self.up.as_deref().cloned()
    }
}

fn key(pyramid: &TilePyramid, tile: SourceTile) -> Key {
    Key {
        tile,
        up: pyramid.parent(tile).map(|up| Arc::new(key(pyramid, up))),
    }
}

type Inbox = Arc<Mutex<Vec<(SourceTile, Result<TileContent, String>)>>>;

/// Draws the tiles of a [`TileSource`] a view needs. Missing tiles show their
/// nearest loaded ancestor and count as pending; failed ones are reported
/// with their error. Images are painted natively while the view is level
/// and through the rasteriser under rotation.
pub struct TileLayer {
    source: Arc<dyn TileSource>,
    cache: SourceCache<Key, TileContent>,
    /// Asked for by the draws since the last loads, nearest first.
    wanted: RefCell<Option<Vec<Key>>>,
    /// Kept so that a tile's drawing, and any sprite of it, lives on.
    drawings: RefCell<HashMap<(SourceTile, SourceTile, u64), Arc<Drawing>>>,
    inbox: Inbox,
    dirty: Dirty,
    loading: Cell<(usize, usize)>,
    error: RefCell<Option<String>>,
    /// The time of the last loads, for retries.
    now: f64,
}

impl TileLayer {
    pub fn new(source: impl TileSource) -> Self {
        Self::from_arc(Arc::new(source))
    }
    pub fn from_arc(source: Arc<dyn TileSource>) -> Self {
        Self {
            source,
            cache: SourceCache::new(CachePolicy::default()),
            wanted: RefCell::new(None),
            drawings: RefCell::new(HashMap::new()),
            inbox: Arc::default(),
            dirty: Dirty::None,
            loading: Cell::new((0, 0)),
            error: RefCell::new(None),
            now: 0.,
        }
    }
    /// Tile memory, loads at once and retries.
    pub fn cache_policy(mut self, policy: CachePolicy) -> Self {
        self.cache.set_policy(policy);
        self
    }
    /// Counts tile memory against a budget shared with other layers and views.
    pub fn budget(mut self, budget: SharedBudget) -> Self {
        self.cache.share(budget);
        self
    }
    pub fn source(&self) -> &Arc<dyn TileSource> {
        &self.source
    }

    fn drawing(&self, place: SourceTile, from: SourceTile, shift: f64) -> Option<Arc<Drawing>> {
        let index = (place, from, shift.to_bits());
        if let Some(found) = self.drawings.borrow().get(&index) {
            return Some(found.clone());
        }
        let content = self.cache.get(&key(self.source.pyramid(), from))?;
        let pyramid = self.source.pyramid();
        let shifted =
            |rect: WorldRect| rect.transform(&DAffine2::from_translation(DVec2::new(shift, 0.)));
        let mut painter = Painter::new();
        let stand_in = place != from;
        if stand_in {
            painter.push_clip(shifted(pyramid.tile_rect(place)));
        }
        match content {
            TileContent::Image(image, sampling) => {
                painter.image(shifted(pyramid.tile_rect(from)), image, 1., *sampling)
            }
            TileContent::Drawing(drawing) => painter.symbol(
                &Symbol(drawing.clone()),
                DAffine2::from_translation(DVec2::new(shift, 0.)),
                None,
            ),
        }
        if stand_in {
            painter.pop_clip();
        }
        let drawing = Arc::new(painter.finish());
        self.drawings.borrow_mut().insert(index, drawing.clone());
        Some(drawing)
    }
}

impl CanvasLayer for TileLayer {
    fn bounds(&self) -> WorldRect {
        self.source.pyramid().extent.unwrap_or(WorldRect::EMPTY)
    }
    fn default_cache(&self) -> LayerCache {
        LayerCache::Native
    }
    fn draw(&self, query: &DrawQuery, out: &mut DrawSink) {
        let pyramid = self.source.pyramid();
        let tiles = pyramid.tiles(query.region, query.pixels_per_unit, query.region.center());
        let (mut pending, mut failed) = (0, 0);
        let mut wanted = Vec::with_capacity(tiles.len());
        for &(tile, shift) in &tiles {
            let wanted_key = key(pyramid, tile);
            let shown = match self.cache.status(&wanted_key) {
                Some(LoadStatus::Loaded) => Some(tile),
                status => {
                    if let Some(LoadStatus::Failed(error)) = status {
                        failed += 1;
                        *self.error.borrow_mut() = Some(error);
                    } else {
                        pending += 1;
                    }
                    self.cache.get_or_stand_in(&wanted_key).map(|(k, _)| k.tile)
                }
            };
            wanted.push(wanted_key);
            if let Some(drawing) = shown.and_then(|from| self.drawing(tile, from, shift)) {
                out.push(drawing);
            }
        }
        if query.part {
            return;
        }
        self.loading.set((pending, failed));
        self.wanted
            .borrow_mut()
            .get_or_insert_with(Vec::new)
            .extend(wanted);
    }
    fn take_dirty(&mut self) -> Dirty {
        let arrived =
            std::mem::take(&mut *self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
        let pyramid = self.source.pyramid().clone();
        for (tile, result) in arrived {
            let result = result.map(|content| {
                let bytes = content.bytes();
                (content, bytes)
            });
            self.cache.finish(&key(&pyramid, tile), result, self.now);
            self.dirty = self.dirty.merge(Dirty::Region(pyramid.tile_rect(tile)));
        }
        let cache = &self.cache;
        self.drawings
            .get_mut()
            .retain(|(_, from, _), _| cache.get(&key(&pyramid, *from)).is_some());
        std::mem::take(&mut self.dirty)
    }
    fn loads(&mut self, cx: &LoadCx) -> Vec<LayerLoad> {
        self.now = cx.now;
        let Some(mut wanted) = self.wanted.get_mut().take() else {
            return Vec::new();
        };
        if let Some(pointer) = cx.pointer {
            let pyramid = self.source.pyramid();
            let distance = |k: &Key| pyramid.tile_rect(k.tile).center().distance_squared(pointer);
            wanted.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        }
        let mut seen = std::collections::HashSet::new();
        wanted.retain(|k| seen.insert(k.tile));
        self.drawings
            .get_mut()
            .retain(|(place, ..), _| seen.contains(place));
        let loads = self.cache.plan(&wanted, cx.now);
        loads
            .into_iter()
            .map(|load| {
                let (source, inbox) = (self.source.clone(), self.inbox.clone());
                let work: LayerLoad = Box::new(move || {
                    let result = source.load(load.key.tile, &load.cancel);
                    if !load.cancel.is_cancelled() {
                        inbox
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push((load.key.tile, result));
                    }
                });
                work
            })
            .collect()
    }
    fn loading(&self) -> Loading {
        let (pending, failed) = self.loading.get();
        Loading {
            pending,
            failed,
            error: if failed > 0 {
                self.error.borrow().clone()
            } else {
                None
            },
            retry_at: if failed > 0 {
                self.cache.next_retry()
            } else {
                None
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_ui_view::{LodPolicy, View2d};

    fn region(center: DVec2, scale: f64, degrees: f64) -> WorldRect {
        let view = View2d {
            center,
            scale,
            rotation: degrees.to_radians(),
            ..View2d::default()
        };
        let size = DVec2::new(400., 300.);
        let corners = [DVec2::ZERO, DVec2::X * size.x, size, DVec2::Y * size.y];
        WorldRect::from_points(corners.map(|c| view.to_world(c, size)))
    }

    #[test]
    fn views_want_the_tiles_they_cover_nearest_first() {
        let extent = WorldRect::new(DVec2::ZERO, DVec2::splat(1024.));
        let bounded = TilePyramid::halving(extent, 3, 256);
        let wrapping = TilePyramid::halving(extent, 3, 256).wrap_x(1024.);
        let t = |level, column, row, shift| (SourceTile { level, column, row }, shift);
        // (pyramid, centre, pixels per unit, rotation, tiles nearest the centre first)
        let cases = [
            (&bounded, DVec2::splat(512.), 0.25, 0., vec![t(0, 0, 0, 0.)]),
            (
                &bounded,
                DVec2::splat(128.),
                1.,
                0.,
                vec![
                    t(2, 0, 0, 0.),
                    t(2, 1, 0, 0.),
                    t(2, 0, 1, 0.),
                    t(2, 1, 1, 0.),
                ],
            ),
            (
                &bounded,
                DVec2::splat(300.),
                1.,
                0.,
                vec![
                    t(2, 1, 1, 0.),
                    t(2, 1, 0, 0.),
                    t(2, 0, 1, 0.),
                    t(2, 0, 0, 0.),
                ],
            ),
            (&bounded, DVec2::splat(-900.), 1., 0., vec![]),
            (
                &wrapping,
                DVec2::new(0., 512.),
                0.25,
                0.,
                vec![t(0, 0, 0, -1024.), t(0, 0, 0, 0.)],
            ),
        ];
        for (pyramid, center, ppu, degrees, expected) in cases {
            let tiles = pyramid.tiles(region(center, ppu, degrees), ppu, center);
            assert_eq!(tiles, expected, "{center} {ppu} {degrees}");
        }
        // A turned view covers more of the world, so wants more tiles.
        for (degrees, count) in [(0., 4), (45., 9), (90., 4)] {
            let center = DVec2::splat(300.);
            let tiles = bounded.tiles(region(center, 1., degrees), 1., center);
            assert_eq!(tiles.len(), count, "{degrees}");
        }
        let thirds = TilePyramid::new(DVec2::ZERO, 100)
            .level(DVec2::splat(300.))
            .level(DVec2::splat(100.));
        let child = SourceTile {
            level: 1,
            column: 4,
            row: 2,
        };
        assert_eq!(
            thirds.parent(child),
            Some(SourceTile {
                level: 0,
                column: 1,
                row: 0
            })
        );
    }

    struct Pixels(TilePyramid);
    impl TileSource for Pixels {
        fn pyramid(&self) -> &TilePyramid {
            &self.0
        }
        fn load(&self, tile: SourceTile, _: &Cancel) -> Result<TileContent, String> {
            if (tile.level, tile.column, tile.row) == (1, 1, 1) {
                return Err("gone".into());
            }
            let image = CanvasImage::from_rgba(1, 1, vec![255; 4]).expect("one pixel");
            Ok(TileContent::Image(image, ImageSampling::Nearest))
        }
    }

    #[test]
    fn missing_tiles_show_an_ancestor_and_failures_are_reported() {
        let extent = WorldRect::new(DVec2::ZERO, DVec2::splat(1024.));
        let mut layer = TileLayer::new(Pixels(TilePyramid::halving(extent, 2, 256)));
        let lod = LodPolicy::default();
        let draw = |layer: &mut TileLayer, ppu: f64| {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region: extent,
                pixels_per_unit: ppu,
                lod: &lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
                part: false,
            };
            layer.draw(&query, &mut sink);
            let loading = layer.loading();
            let works = layer.loads(&LoadCx::default());
            let started = !works.is_empty();
            for work in works {
                work();
            }
            assert_eq!(layer.take_dirty() != Dirty::None, started);
            (
                sink.len(),
                loading.pending,
                loading.failed,
                loading.error,
                loading.retry_at,
            )
        };
        // (pixels per unit, then drawn, pending, failed, error, retry)
        for (ppu, expected) in [
            (0.25, (0, 1, 0, None, None)),
            (0.25, (1, 0, 0, None, None)),
            (0.5, (4, 4, 0, None, None)),
            (0.5, (4, 0, 1, Some("gone".to_string()), Some(0.5))),
        ] {
            assert_eq!(draw(&mut layer, ppu), expected, "{ppu}");
        }
    }
}
