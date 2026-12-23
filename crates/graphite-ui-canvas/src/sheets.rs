//! Sheets drawn by the application: a [`SheetLayer`] places many sheets in
//! one canvas and asks a [`SheetSource`] for their pixels at the scale the
//! view rests at, showing a coarser image of each until they arrive.
use crate::bitmap::{CanvasImage, ImageSampling};
use crate::drawing::{Drawing, Painter};
use crate::geom::{WorldRect, linear_scale};
use crate::layer::{
    CanvasLayer, Dirty, DrawQuery, DrawSink, LayerCache, LayerLoad, LoadCx, Loading, Wake,
};
use crate::paint::ShapeStyle;
use glam::{DAffine2, DVec2};
use graphite_ui_view::{CacheKey, CachePolicy, Cancel, LoadStatus, SharedBudget, SourceCache};
use rstar::{AABB, RTree, RTreeObject};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

/// The most sheets one view draws and asks for.
const MAX_SHEETS: usize = 4096;
/// The most tiles of one sheet in one view; past it the overview is drawn.
const MAX_CELLS: u64 = 256;
/// The most requests wanted at once.
const MAX_WANTED: usize = 2048;
/// Sheets smaller than this many logical pixels are not asked for.
const MIN_PIXELS: f64 = 2.;

/// A sheet: its size in its own units, with (0, 0) its first pixel, and the
/// transform from those units to the world.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    pub size: DVec2,
    pub transform: DAffine2,
    key: Option<u64>,
}

impl Sheet {
    pub fn new(size: DVec2) -> Self {
        Self {
            size: size.max(DVec2::splat(1e-300)),
            transform: DAffine2::IDENTITY,
            key: None,
        }
    }
    /// Places its first corner at `corner`, unscaled and level.
    pub fn at(self, corner: DVec2) -> Self {
        self.transform(DAffine2::from_translation(corner))
    }
    /// Images are painted directly while the sheet is level and upright on
    /// screen, and through the rasteriser otherwise.
    pub fn transform(mut self, transform: DAffine2) -> Self {
        self.transform = transform;
        self
    }
    /// Names the sheet across [`SheetLayer::set_sheets`], so its pixels follow
    /// it to another index; unique within one list. A sheet without a key
    /// keeps the pixels of its index.
    pub fn key(mut self, key: u64) -> Self {
        self.key = Some(key);
        self
    }
    pub fn bounds(&self) -> WorldRect {
        WorldRect::new(DVec2::ZERO, self.size).transform(&self.transform)
    }
    /// One sheet under the other, `gap` apart, each centred on the widest.
    pub fn column(sizes: impl IntoIterator<Item = DVec2>, gap: f64) -> Vec<Self> {
        Self::grid(sizes, 1, gap)
    }
    /// Rows of `columns` sheets, `gap` apart: each sheet is centred in a
    /// column as wide as the widest and sits at the top of its row.
    pub fn grid(sizes: impl IntoIterator<Item = DVec2>, columns: usize, gap: f64) -> Vec<Self> {
        let sizes: Vec<DVec2> = sizes.into_iter().collect();
        let columns = columns.max(1);
        let width = sizes.iter().fold(0., |width: f64, size| width.max(size.x));
        let mut top = 0.;
        let mut sheets = Vec::with_capacity(sizes.len());
        for row in sizes.chunks(columns) {
            for (column, size) in row.iter().enumerate() {
                let left = column as f64 * (width + gap) + (width - size.x) / 2.;
                sheets.push(Self::new(*size).at(DVec2::new(left, top)));
            }
            top += row.iter().fold(0., |height: f64, size| height.max(size.y)) + gap;
        }
        sheets
    }
}

/// Pixels a [`SheetLayer`] asks its source for.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SheetRequest {
    /// The sheet's index in the layer.
    pub sheet: usize,
    /// What to draw, in the sheet's units; it may pass the sheet's far
    /// edges by less than a pixel.
    pub rect: WorldRect,
    /// The image to return, in device pixels.
    pub width: u32,
    pub height: u32,
    /// Device pixels per sheet unit: `width` is `rect`'s width times this.
    pub scale: f64,
    /// The whole sheet at a low resolution, shown until sharper tiles
    /// arrive and whenever the sheet is small on screen.
    pub overview: bool,
    /// Logical pixels from the pointer, or the middle of the view, when it
    /// was asked for: the nearest is wanted first.
    pub distance: f64,
    /// Outside the view, within the layer's prefetch margin: wanted only
    /// once everything in view is drawn.
    pub prefetch: bool,
    /// Counts the scales the view has rested at; a request of an older
    /// generation is for a scale no longer shown.
    pub generation: u64,
}

/// Draws sheets for a [`SheetLayer`] on threads of its own: a renderer the
/// application schedules itself.
pub trait SheetSource: Send + Sync + 'static {
    /// Called on the UI thread, so it only queues the request. Whoever
    /// draws it answers through `reply` from any thread.
    fn request(&self, request: SheetRequest, reply: SheetReply);
}

enum Arrived {
    Draft(CanvasImage),
    Done(Result<CanvasImage, String>),
}

/// Each arrival with the moves of its sheet when it was asked for.
type Inbox = Arc<Mutex<Vec<(Key, u32, Arrived)>>>;

/// The answer to one [`SheetRequest`]. Dropped unanswered, it reports a failure.
pub struct SheetReply {
    key: Key,
    moves: u32,
    cancel: Cancel,
    inbox: Inbox,
    wake: Wake,
    answered: bool,
}

impl SheetReply {
    /// Raised once the pixels are no longer wanted: the tile left the
    /// view, the scale changed or the sheet was invalidated.
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
    /// Shows `image` until [`Self::finish`]: a quick or partial drawing.
    pub fn draft(&self, image: CanvasImage) {
        self.send(Arrived::Draft(image));
    }
    pub fn finish(mut self, image: CanvasImage) {
        self.answered = true;
        self.send(Arrived::Done(Ok(image)));
    }
    /// Reports why it could not be drawn; the layer asks again on its back-off.
    pub fn fail(mut self, error: impl Into<String>) {
        self.answered = true;
        self.send(Arrived::Done(Err(error.into())));
    }
    fn send(&self, arrived: Arrived) {
        if self.is_cancelled() {
            return;
        }
        let mut inbox = self.inbox.lock().unwrap_or_else(PoisonError::into_inner);
        inbox.push((self.key, self.moves, arrived));
        drop(inbox);
        self.wake.wake();
    }
}

impl Drop for SheetReply {
    fn drop(&mut self) {
        if !self.answered {
            self.send(Arrived::Done(Err("the request was dropped".into())));
        }
    }
}

/// Whose pixels a tile holds: an unkeyed sheet's index, or a keyed sheet's
/// number, new each time its key enters the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Name {
    Index(u32),
    Keyed(u64),
}

/// A tile of a sheet's grid at one scale, or its overview when `scale` is 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    sheet: Name,
    revision: u32,
    /// The bits of the device pixels per sheet unit.
    scale: u64,
    column: u32,
    row: u32,
}

impl CacheKey for Key {}

/// A scale of the view: logical pixels per world unit and device pixels per logical one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Level {
    pixels_per_unit: f64,
    pixel: f64,
}

struct Node {
    sheet: u32,
    bounds: WorldRect,
}

impl RTreeObject for Node {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        envelope(self.bounds)
    }
}

fn envelope(rect: WorldRect) -> AABB<[f64; 2]> {
    AABB::from_corners(rect.min.to_array(), rect.max.to_array())
}

/// Columns and rows, first and last.
type Cells = (u32, u32, u32, u32);
/// A key to ask for and its sheet's index, ordered by whether it is in the
/// margin, whether it is a tile, then distance.
type Wanted = ((bool, bool), f64, (Key, usize));

/// Cuts requests in priority order to `most`, keeping up to half of it
/// for tiles so that a view of very many sheets, whose overviews all come
/// first, cannot starve another view's sharp tiles. The flag says a tile.
fn cap_wanted<K>(wanted: &mut Vec<((bool, bool), f64, K)>, most: usize) {
    let tiles = wanted.iter().filter(|w| w.0.1).count();
    let mut tiles_left = tiles
        .min(most / 2)
        .max(most.saturating_sub(wanted.len() - tiles));
    let mut others_left = most.saturating_sub(tiles_left);
    wanted.retain(|w| {
        let left = if w.0.1 {
            &mut tiles_left
        } else {
            &mut others_left
        };
        *left > 0 && {
            *left -= 1;
            true
        }
    });
}

fn count(cells: Cells) -> u64 {
    u64::from(cells.2 - cells.0 + 1) * u64::from(cells.3 - cells.1 + 1)
}

/// Many sheets in one canvas, drawn by the application. Each sheet shows a
/// low-resolution overview at once, then tiles at exactly the scale the
/// view rests at; while those are drawn, the tiles of the scale before and
/// the overview stand in. Only sheets in view cost anything.
pub struct SheetLayer {
    source: Arc<dyn SheetSource>,
    sheets: Vec<Sheet>,
    names: Vec<Name>,
    /// The index of each keyed sheet's name, and the last name given.
    keyed: HashMap<u64, usize>,
    named: u64,
    revisions: Vec<u32>,
    /// The revision each sheet last got pixels of before its own, and
    /// whether its own got any: several changes may pass before one is drawn.
    before: Vec<u32>,
    fresh: Vec<bool>,
    /// How often `set_sheets` moved each sheet to another index.
    moves: Vec<u32>,
    index: RTree<Node>,
    bounds: WorldRect,
    cache: SourceCache<Key, CanvasImage>,
    drafts: HashMap<Key, CanvasImage>,
    drawings: RefCell<HashMap<Key, Arc<Drawing>>>,
    tile_pixels: u32,
    overview_pixels: u32,
    settle: f64,
    prefetch: f64,
    paper: Option<ShapeStyle>,
    /// The scale tiles are asked for, and the one before it.
    rested: Option<Level>,
    previous: Option<Level>,
    /// Another scale the view shows, and since when.
    resting: Option<(Level, f64)>,
    generation: u64,
    /// The regions and scales drawn since the last loads.
    seen: RefCell<Vec<(WorldRect, f64)>>,
    inbox: Inbox,
    /// The pixels of arrived images the view takes in before the next loads.
    room: Option<u64>,
    dirty: Dirty,
    loading: Cell<(usize, usize)>,
    error: RefCell<Option<String>>,
    now: f64,
}

impl SheetLayer {
    pub fn new(source: impl SheetSource, sheets: Vec<Sheet>) -> Self {
        Self::from_arc(Arc::new(source), sheets)
    }
    pub fn from_arc(source: Arc<dyn SheetSource>, sheets: Vec<Sheet>) -> Self {
        // The source orders its own queue, so it is handed more at once.
        let mut policy = CachePolicy::default();
        policy.max_in_flight = 64;
        let mut layer = Self {
            source,
            sheets: Vec::new(),
            names: Vec::new(),
            keyed: HashMap::new(),
            named: 0,
            revisions: Vec::new(),
            before: Vec::new(),
            fresh: Vec::new(),
            moves: Vec::new(),
            index: RTree::new(),
            bounds: WorldRect::EMPTY,
            cache: SourceCache::new(policy),
            drafts: HashMap::new(),
            drawings: RefCell::new(HashMap::new()),
            tile_pixels: 512,
            overview_pixels: 192,
            settle: 0.12,
            prefetch: 0.,
            paper: None,
            rested: None,
            previous: None,
            resting: None,
            generation: 0,
            seen: RefCell::new(Vec::new()),
            inbox: Arc::default(),
            room: None,
            dirty: Dirty::None,
            loading: Cell::new((0, 0)),
            error: RefCell::new(None),
            now: 0.,
        };
        layer.set_sheets(sheets);
        layer
    }
    /// The side of a tile in device pixels, 512 unless set.
    pub fn tile_pixels(mut self, pixels: u32) -> Self {
        self.tile_pixels = pixels.clamp(16, 4096);
        self
    }
    /// The longer side of a sheet's overview in device pixels, 192 unless set.
    pub fn overview_pixels(mut self, pixels: u32) -> Self {
        self.overview_pixels = pixels.clamp(1, 4096);
        self
    }
    /// Seconds the scale must rest before tiles are asked for at it.
    pub fn settle(mut self, seconds: f64) -> Self {
        self.settle = seconds.max(0.);
        self
    }
    /// Logical pixels around the view whose sheets and tiles are asked for
    /// as well, after those in view, so the next scroll or page shows at
    /// once; none unless set.
    pub fn prefetch(mut self, pixels: f64) -> Self {
        self.prefetch = pixels.max(0.);
        self
    }
    /// Drawn under each sheet, so one shows before its pixels arrive.
    pub fn paper(mut self, style: ShapeStyle) -> Self {
        self.paper = Some(style);
        self
    }
    /// Tile memory, requests at once and retries.
    pub fn cache_policy(mut self, policy: CachePolicy) -> Self {
        self.cache.set_policy(policy);
        self
    }
    /// Counts tile memory against a budget shared with other layers and views.
    pub fn budget(mut self, budget: SharedBudget) -> Self {
        self.cache.share(budget);
        self
    }
    pub fn sheets(&self) -> &[Sheet] {
        &self.sheets
    }
    /// Replaces the sheets. A keyed sheet keeps the pixels of its key, at
    /// whatever index; an unkeyed one those of its index, so call
    /// [`Self::invalidate`] for an index that now shows something else.
    pub fn set_sheets(&mut self, sheets: Vec<Sheet>) {
        let mut kept: HashMap<u64, usize> = (self.sheets.iter().enumerate())
            .filter_map(|(index, sheet)| Some((sheet.key?, index)))
            .collect();
        let names = std::mem::take(&mut self.names);
        let revisions = std::mem::take(&mut self.revisions);
        let before = std::mem::take(&mut self.before);
        let fresh = std::mem::take(&mut self.fresh);
        let moves = std::mem::take(&mut self.moves);
        self.keyed.clear();
        for (index, sheet) in sheets.iter().enumerate() {
            let from = match sheet.key {
                Some(key) => kept.remove(&key),
                None => (names.get(index) == Some(&Name::Index(index as u32))).then_some(index),
            };
            let name = match (sheet.key, from) {
                (None, _) => Name::Index(index as u32),
                (Some(_), Some(from)) => names[from],
                (Some(_), None) => {
                    self.named += 1;
                    Name::Keyed(self.named)
                }
            };
            if let Name::Keyed(name) = name {
                self.keyed.insert(name, index);
            }
            self.names.push(name);
            self.revisions.push(from.map_or(0, |from| revisions[from]));
            self.before.push(from.map_or(0, |from| before[from]));
            self.fresh.push(from.is_some_and(|from| fresh[from]));
            let moved = |from: usize| moves[from].wrapping_add(u32::from(from != index));
            self.moves.push(from.map_or(0, moved));
        }
        let nodes = sheets.iter().enumerate().map(|(sheet, placed)| Node {
            sheet: sheet as u32,
            bounds: placed.bounds(),
        });
        self.index = RTree::bulk_load(nodes.collect());
        self.bounds = sheets
            .iter()
            .fold(WorldRect::EMPTY, |all, sheet| all.union(sheet.bounds()));
        self.sheets = sheets;
        self.drawings.get_mut().clear();
        self.dirty = Dirty::All;
    }
    /// Asks for a sheet's pixels again, as its content changed; what it
    /// showed stays until the new pixels arrive.
    pub fn invalidate(&mut self, sheet: usize) {
        if let Some(revision) = self.revisions.get_mut(sheet) {
            if std::mem::take(&mut self.fresh[sheet]) {
                self.before[sheet] = *revision;
            }
            *revision = revision.wrapping_add(1);
            self.dirty = self.dirty.merge(Dirty::Region(self.sheets[sheet].bounds()));
        }
    }
    pub fn invalidate_all(&mut self) {
        for sheet in 0..self.sheets.len() {
            self.invalidate(sheet);
        }
    }
    /// The topmost sheet at a world point, and the point in its units.
    pub fn sheet_at(&self, world: DVec2) -> Option<(usize, DVec2)> {
        self.index
            .locate_in_envelope_intersecting(&envelope(WorldRect::new(world, world)))
            .filter_map(|node| {
                let sheet = &self.sheets[node.sheet as usize];
                let local = sheet.transform.inverse().transform_point2(world);
                let inside = WorldRect::new(DVec2::ZERO, sheet.size).contains(local);
                inside.then_some((node.sheet as usize, local))
            })
            .max_by_key(|(sheet, _)| *sheet)
    }
    /// The bytes of pixels held.
    pub fn cache_bytes(&self) -> usize {
        self.cache.bytes()
    }

    /// The sheets touching `region`; past [`MAX_SHEETS`], those nearest its centre.
    fn visible(&self, region: WorldRect) -> Vec<usize> {
        let mut found: Vec<usize> = self
            .index
            .locate_in_envelope_intersecting(&envelope(region))
            .map(|node| node.sheet as usize)
            .collect();
        if found.len() > MAX_SHEETS {
            let center = region.center();
            let distance = |sheet: &usize| self.sheets[*sheet].bounds().distance(center);
            found.select_nth_unstable_by(MAX_SHEETS, |a, b| distance(a).total_cmp(&distance(b)));
            found.truncate(MAX_SHEETS);
        }
        found
    }
    /// The index a name is at now.
    fn index(&self, name: Name) -> Option<usize> {
        match name {
            Name::Index(index) => {
                let index = index as usize;
                (self.names.get(index) == Some(&name)).then_some(index)
            }
            Name::Keyed(name) => self.keyed.get(&name).copied(),
        }
    }
    fn key(&self, sheet: usize, scale: f64, column: u32, row: u32) -> Key {
        Key {
            sheet: self.names[sheet],
            revision: self.revisions[sheet],
            scale: scale.to_bits(),
            column,
            row,
        }
    }
    fn overview(&self, sheet: usize) -> Key {
        self.key(sheet, 0., 0, 0)
    }
    fn overview_scale(&self, sheet: &Sheet) -> f64 {
        f64::from(self.overview_pixels) / sheet.size.max_element()
    }
    /// A sheet's device pixels per unit at `level`, when finer than its overview.
    fn scale(&self, sheet: &Sheet, level: Level) -> Option<f64> {
        let scale = level.pixels_per_unit * level.pixel * linear_scale(&sheet.transform);
        (scale > self.overview_scale(sheet)).then_some(scale)
    }
    /// What a key of `sheet` covers in its units, and its image's size.
    fn extent(&self, sheet: usize, key: &Key) -> (WorldRect, u32, u32) {
        let sheet = &self.sheets[sheet];
        let (scale, min, side) = if key.scale == 0 {
            (self.overview_scale(sheet), DVec2::ZERO, f64::INFINITY)
        } else {
            let side = f64::from(self.tile_pixels);
            let at = DVec2::new(key.column.into(), key.row.into());
            (f64::from_bits(key.scale), at * side, side)
        };
        let whole = (sheet.size * scale).ceil().max(DVec2::ONE);
        let max = (min + side).min(whole);
        let pixels = (max - min).max(DVec2::ONE);
        let rect = WorldRect::new(min / scale, max / scale);
        (rect, pixels.x as u32, pixels.y as u32)
    }
    /// The tiles of a sheet's grid at `scale` that touch `local`, a
    /// rectangle in its units.
    fn cells(&self, sheet: &Sheet, scale: f64, local: WorldRect) -> Option<Cells> {
        let local = local.intersect(WorldRect::new(DVec2::ZERO, sheet.size));
        if local.is_empty() {
            return None;
        }
        let side = f64::from(self.tile_pixels) / scale;
        let whole = ((sheet.size * scale).ceil() / f64::from(self.tile_pixels)).ceil() - 1.;
        // A rectangle that ends on a tile's edge does not touch the next tile.
        let first = (local.min / side + 1e-9).floor().clamp(DVec2::ZERO, whole);
        let last = ((local.max / side - 1e-9).ceil() - 1.).clamp(first, whole.max(first));
        Some((first.x as u32, first.y as u32, last.x as u32, last.y as u32))
    }
    fn local(sheet: &Sheet, region: WorldRect) -> WorldRect {
        region.transform(&sheet.transform.inverse())
    }
    /// The pixels to show for `key`: its own, a draft of them, or those of
    /// the content before; and whether they are final.
    fn image(&self, sheet: usize, key: &Key) -> Option<(&CanvasImage, bool)> {
        let before = Key {
            revision: self.before[sheet],
            ..*key
        };
        let own = self.cache.get(key).map(|image| (image, true));
        own.or_else(|| self.drafts.get(key).map(|image| (image, false)))
            .or_else(|| self.cache.get(&before).map(|image| (image, false)))
    }
    fn tile(&self, sheet: usize, key: &Key) -> Option<Arc<Drawing>> {
        if let Some(found) = self.drawings.borrow().get(key) {
            return Some(found.clone());
        }
        let (image, last) = self.image(sheet, key)?;
        let mut painter = Painter::new();
        painter.push_transform(self.sheets[sheet].transform);
        painter.image(self.extent(sheet, key).0, image, 1., ImageSampling::Linear);
        painter.pop_transform();
        let drawing = Arc::new(painter.finish());
        if last {
            self.drawings.borrow_mut().insert(*key, drawing.clone());
        }
        Some(drawing)
    }
    /// What shows where `key` is still missing: the overview and the tiles
    /// of the scale before, clipped to its place.
    fn stand_in(&self, index: usize, key: &Key) -> Option<Arc<Drawing>> {
        let sheet = &self.sheets[index];
        let place = self.extent(index, key).0;
        let mut painter = Painter::new();
        painter.push_transform(sheet.transform);
        painter.push_clip(place);
        let mut shown = Vec::new();
        shown.push(self.overview(index));
        let before = self.previous.and_then(|level| self.scale(sheet, level));
        if let Some(scale) = before.filter(|scale| scale.to_bits() != key.scale)
            && let Some(cells) = self.cells(sheet, scale, place)
            && count(cells) <= 64
        {
            for row in cells.1..=cells.3 {
                for column in cells.0..=cells.2 {
                    shown.push(self.key(index, scale, column, row));
                }
            }
        }
        let mut any = false;
        for key in &shown {
            if let Some((image, _)) = self.image(index, key) {
                painter.image(self.extent(index, key).0, image, 1., ImageSampling::Linear);
                any = true;
            }
        }
        painter.pop_clip();
        painter.pop_transform();
        any.then(|| Arc::new(painter.finish()))
    }
    /// Counts a key that is not loaded as pending or failed.
    fn missing(&self, key: &Key, counts: &mut (usize, usize)) {
        match self.cache.status(key) {
            Some(LoadStatus::Loaded) => {}
            Some(LoadStatus::Failed(error)) => {
                counts.1 += 1;
                *self.error.borrow_mut() = Some(error);
            }
            _ => counts.0 += 1,
        }
    }
    /// Follows the scale the view shows: tiles are asked for at a scale
    /// once it has rested, so a zoom asks for none on its way.
    fn follow(&mut self, shown: Level, cx: &LoadCx) {
        if self.rested == Some(shown) {
            if self.resting.take().is_some() {
                self.dirty = Dirty::All;
                cx.wake.wake();
            }
            return;
        }
        let since = match self.resting {
            Some((level, since)) if level == shown => since,
            _ => cx.now,
        };
        if self.rested.is_none() || cx.now - since >= self.settle - 1e-3 {
            self.previous = self.rested.replace(shown);
            self.resting = None;
            self.generation += 1;
        } else if self.resting == Some((shown, since)) {
            return;
        } else {
            self.resting = Some((shown, since));
        }
        self.dirty = Dirty::All;
        cx.wake.wake();
    }
    fn ask(
        &self,
        (key, sheet): (Key, usize),
        (prefetch, distance): (bool, f64),
        cancel: Cancel,
        wake: &Wake,
    ) {
        let (rect, width, height) = self.extent(sheet, &key);
        let request = SheetRequest {
            sheet,
            rect,
            width,
            height,
            scale: f64::from(width) / rect.size().x,
            overview: key.scale == 0,
            distance,
            prefetch,
            generation: self.generation,
        };
        let reply = SheetReply {
            key,
            moves: self.moves[sheet],
            cancel,
            inbox: self.inbox.clone(),
            wake: wake.clone(),
            answered: false,
        };
        self.source.request(request, reply);
    }
}

impl CanvasLayer for SheetLayer {
    fn bounds(&self) -> WorldRect {
        self.bounds
    }
    fn default_cache(&self) -> LayerCache {
        LayerCache::Native
    }
    fn draw(&self, query: &DrawQuery, out: &mut DrawSink) {
        if query.texts_only {
            return;
        }
        let first = self.seen.borrow().is_empty();
        let mut counts = if first { (0, 0) } else { self.loading.get() };
        if !query.part {
            self.seen
                .borrow_mut()
                .push((query.region, query.pixels_per_unit));
        }
        let rested = self.rested;
        let exact = rested.is_some_and(|level| level.pixels_per_unit == query.pixels_per_unit);
        let mut papers = Painter::new();
        let mut drawings = Vec::new();
        for index in self.visible(query.region) {
            let sheet = &self.sheets[index];
            let across = sheet.size.max_element() * linear_scale(&sheet.transform);
            if across * query.pixels_per_unit < MIN_PIXELS {
                continue;
            }
            if let Some(paper) = &self.paper {
                papers.push_transform(sheet.transform);
                papers.rect(WorldRect::new(DVec2::ZERO, sheet.size), paper);
                papers.pop_transform();
            }
            let overview = self.overview(index);
            self.missing(&overview, &mut counts);
            let tiles = rested
                .and_then(|level| self.scale(sheet, level))
                .and_then(|scale| {
                    let cells = self.cells(sheet, scale, Self::local(sheet, query.region))?;
                    (count(cells) <= MAX_CELLS).then_some((scale, cells))
                });
            let Some((scale, cells)) = tiles else {
                drawings.extend(self.tile(index, &overview));
                continue;
            };
            for row in cells.1..=cells.3 {
                for column in cells.0..=cells.2 {
                    let key = self.key(index, scale, column, row);
                    if exact {
                        self.missing(&key, &mut counts);
                    }
                    let shown = match self.image(index, &key) {
                        Some(_) => self.tile(index, &key),
                        None => self.stand_in(index, &key),
                    };
                    drawings.extend(shown);
                }
            }
        }
        let papers = papers.finish();
        if !papers.is_empty() {
            out.push(Arc::new(papers));
        }
        for drawing in drawings {
            out.push(drawing);
        }
        if !query.part {
            self.loading.set(counts);
        }
    }
    fn take_dirty(&mut self) -> Dirty {
        let inbox = self.inbox.clone();
        let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
        // As many images as there is room for, and always one; those no
        // longer wanted cost nothing.
        let (mut taken, mut end) = (0, 0);
        for (key, _, arrived) in inbox.iter() {
            let pixels = match arrived {
                Arrived::Draft(image) | Arrived::Done(Ok(image))
                    if self.cache.status(key) == Some(LoadStatus::Pending) =>
                {
                    u64::from(image.width()) * u64::from(image.height())
                }
                _ => 0,
            };
            if taken > 0 && self.room.is_some_and(|room| taken + pixels > room) {
                break;
            }
            (taken, end) = (taken + pixels, end + 1);
        }
        self.room = self.room.map(|room| room.saturating_sub(taken));
        let arrived: Vec<(Key, u32, Arrived)> = inbox.drain(..end).collect();
        drop(inbox);
        for (key, moves, arrived) in arrived {
            let Some(index) = self.index(key.sheet) else {
                continue;
            };
            if self.cache.status(&key) != Some(LoadStatus::Pending) {
                continue;
            }
            let sheet = &self.sheets[index];
            // The source drew whatever was at the asked index, which a moved sheet left.
            if moves != self.moves[index] {
                self.cache.invalidate(&key);
                self.dirty = self.dirty.merge(Dirty::Region(sheet.bounds()));
                continue;
            }
            match arrived {
                Arrived::Draft(image) => _ = self.drafts.insert(key, image),
                Arrived::Done(result) => {
                    self.drafts.remove(&key);
                    let current = self.revisions[index] == key.revision;
                    self.fresh[index] |= current && result.is_ok();
                    let result = result.map(|image| {
                        let bytes = image.bytes();
                        (image, bytes)
                    });
                    self.cache.finish(&key, result, self.now);
                }
            }
            self.dirty = self.dirty.merge(Dirty::Region(sheet.bounds()));
        }
        std::mem::take(&mut self.dirty)
    }
    fn loads(&mut self, cx: &LoadCx) -> Vec<LayerLoad> {
        self.now = cx.now;
        self.room = cx.image_pixels;
        if !self
            .inbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
        {
            cx.wake.wake();
        }
        let seen = std::mem::take(self.seen.get_mut());
        let Some(finest) = seen.iter().map(|(_, scale)| *scale).reduce(f64::max) else {
            return Vec::new();
        };
        let shown = Level {
            pixels_per_unit: finest,
            pixel: if cx.pixel > 0. { cx.pixel } else { 1. },
        };
        self.follow(shown, cx);
        let rested = self.rested.unwrap_or(shown);
        // What is in view before the margin around it; of each, overviews
        // first, as they stand in for the rest; then the nearest.
        let mut wanted: Vec<Wanted> = Vec::new();
        for &(region, pixels_per_unit) in &seen {
            let focus = cx.pointer.filter(|at| region.contains(*at));
            let focus = focus.unwrap_or(region.center());
            let around = region.inflate(self.prefetch / pixels_per_unit);
            for index in self.visible(around) {
                let sheet = &self.sheets[index];
                let across = sheet.size.max_element() * linear_scale(&sheet.transform);
                if across * pixels_per_unit < MIN_PIXELS {
                    continue;
                }
                let distance = sheet.bounds().distance(focus) * pixels_per_unit;
                let ahead = !sheet.bounds().intersects(&region);
                wanted.push(((ahead, false), distance, (self.overview(index), index)));
                let cells = (pixels_per_unit == rested.pixels_per_unit)
                    .then(|| self.scale(sheet, rested))
                    .flatten()
                    .and_then(|scale| {
                        let cells = self.cells(sheet, scale, Self::local(sheet, around))?;
                        (count(cells) <= MAX_CELLS).then_some((scale, cells))
                    });
                let Some((scale, cells)) = cells else {
                    continue;
                };
                let shown = self.cells(sheet, scale, Self::local(sheet, region));
                for row in cells.1..=cells.3 {
                    for column in cells.0..=cells.2 {
                        let key = self.key(index, scale, column, row);
                        let center = self.extent(index, &key).0.center();
                        let center = sheet.transform.transform_point2(center);
                        let ahead = !shown.is_some_and(|(left, top, right, bottom)| {
                            (left..=right).contains(&column) && (top..=bottom).contains(&row)
                        });
                        let distance = center.distance(focus) * pixels_per_unit;
                        wanted.push(((ahead, true), distance, (key, index)));
                    }
                }
            }
        }
        wanted.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut unique = HashSet::new();
        wanted.retain(|(_, _, (key, _))| unique.insert(*key));
        cap_wanted(&mut wanted, MAX_WANTED);
        let keys: Vec<Key> = wanted.iter().map(|(_, _, (key, _))| *key).collect();
        let distances: HashMap<Key, (usize, (bool, f64))> = wanted
            .iter()
            .map(|w| (w.2.0, (w.2.1, (w.0.0, w.1))))
            .collect();
        for load in self.cache.plan(&keys, cx.now) {
            let (sheet, order) = distances[&load.key];
            self.ask((load.key, sheet), order, load.cancel, &cx.wake);
        }
        let cache = &self.cache;
        self.drafts
            .retain(|key, _| cache.status(key) == Some(LoadStatus::Pending));
        self.drawings
            .get_mut()
            .retain(|key, _| cache.get(key).is_some());
        Vec::new()
    }
    fn loading(&self) -> Loading {
        let (pending, failed) = self.loading.get();
        let retry = if failed > 0 {
            self.cache.next_retry()
        } else {
            None
        };
        let rest = self.resting.map(|(_, since)| since + self.settle);
        Loading {
            pending: pending + usize::from(self.resting.is_some()),
            failed,
            error: self.error.borrow().clone().filter(|_| failed > 0),
            retry_at: retry.into_iter().chain(rest).reduce(f64::min),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_ui_view::LodPolicy;

    /// Records what is asked and answers when told.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<(SheetRequest, SheetReply)>>);
    impl SheetSource for Arc<Recorder> {
        fn request(&self, request: SheetRequest, reply: SheetReply) {
            self.0.lock().unwrap().push((request, reply));
        }
    }

    fn image(request: &SheetRequest) -> CanvasImage {
        let bytes = vec![255; (request.width * request.height * 4) as usize];
        CanvasImage::from_opaque(request.width, request.height, bytes).expect("a tile")
    }

    /// One frame of a 600 by 400 view of `region` at `scale`: draws, loads
    /// at `now`, and returns the drawings and what is pending.
    fn frame(layer: &mut SheetLayer, region: WorldRect, scale: f64, now: f64) -> (usize, usize) {
        let cx = LoadCx {
            now,
            pixel: 1.,
            ..LoadCx::default()
        };
        frame_in(layer, region, scale, &cx)
    }
    fn frame_in(
        layer: &mut SheetLayer,
        region: WorldRect,
        scale: f64,
        cx: &LoadCx,
    ) -> (usize, usize) {
        let drawn = draw(layer, region, scale).len();
        let pending = layer.loading().pending;
        assert!(layer.loads(cx).is_empty(), "the source runs the work");
        (drawn, pending)
    }
    fn draw(layer: &mut SheetLayer, region: WorldRect, scale: f64) -> DrawSink {
        layer.take_dirty();
        let lod = LodPolicy::default();
        let mut sink = DrawSink::default();
        let query = DrawQuery {
            region,
            pixels_per_unit: scale,
            lod: &lod,
            texts_only: false,
            max_texts: usize::MAX,
            hidden: &[],
            part: false,
        };
        layer.draw(&query, &mut sink);
        sink
    }

    /// A replaced list asks only for new keys and for moved sheets whose
    /// pixels were still on their way, as the source drew those by index;
    /// each sheet then paints its own pixels in its new place.
    #[test]
    fn keyed_sheets_keep_their_pixels_where_they_move() {
        let before: &[u64] = &[1, 2, 3];
        // (the lists set in turn, answered after the first by drawing what is
        // at each asked index then, the keys asked for after the last)
        for (lists, late, asked) in [
            (&[&[9, 1, 2, 3][..]][..], false, &[9][..]),
            (&[&[1, 3]], false, &[]),
            (&[&[3, 1, 2]], false, &[]),
            (&[&[1, 9, 2, 3]], true, &[2, 3, 9]),
            (&[&[2, 1, 3], &[1, 2, 3]], true, &[1, 2]),
            (&[&[1, 3], &[1, 2, 3]], true, &[2, 3]),
        ] {
            let after = lists[lists.len() - 1];
            let keyed = |keys: &[u64]| -> Vec<Sheet> {
                let sheets = Sheet::grid(keys.iter().map(|_| DVec2::splat(100.)), 4, 10.);
                sheets
                    .into_iter()
                    .zip(keys)
                    .map(|(s, key)| s.key(*key))
                    .collect()
            };
            let source = Arc::new(Recorder::default());
            let mut layer = SheetLayer::new(source.clone(), keyed(before));
            let view = WorldRect::new(DVec2::ZERO, DVec2::new(600., 400.));
            let mut painted = HashMap::new();
            let mut answer = |keys: &[u64]| -> Vec<u64> {
                let mut asked: Vec<u64> = (source.0.lock().unwrap().drain(..))
                    .map(|(request, reply)| {
                        let pixels = image(&request);
                        let drawn = keys.get(request.sheet).copied().unwrap_or(0);
                        painted.insert(pixels.id(), drawn);
                        reply.finish(pixels);
                        drawn
                    })
                    .collect();
                asked.sort();
                asked
            };
            frame(&mut layer, view, 1., 0.);
            if !late {
                answer(before);
                frame(&mut layer, view, 1., 0.1);
            }
            for (turn, list) in lists.iter().enumerate() {
                layer.set_sheets(keyed(list));
                if late && turn == 0 {
                    answer(list);
                }
            }
            frame(&mut layer, view, 1., 0.2);
            assert_eq!(answer(after), asked, "{lists:?}");
            let mut shown = HashMap::new();
            for drawing in &draw(&mut layer, view, 1.).drawings {
                for op in &drawing.ops {
                    if let crate::drawing::Op::Image { image, .. } = op {
                        shown.insert(painted[&image.id()], drawing.bounds());
                    }
                }
            }
            let places = keyed(after)
                .iter()
                .map(|s| (s.key.unwrap(), s.bounds()))
                .collect();
            assert_eq!(shown, places, "{lists:?}");
        }
    }

    /// Images that arrive together reach the view a frame's pixels at a
    /// time and at least one a frame; a frame that leaves some wakes the canvas.
    #[test]
    fn arrivals_are_taken_a_frame_s_pixels_at_a_time() {
        // The overview is 144 by 192 pixels, the tiles 512 by 512 and 88 by 512.
        // (pixels a frame takes, what is pending after each frame)
        for (room, pending) in [
            (None, vec![0]),
            (Some(300_000), vec![1, 0]),
            (Some(1), vec![2, 1, 0]),
        ] {
            let source = Arc::new(Recorder::default());
            let sheets = Sheet::column([DVec2::new(600., 800.)], 20.);
            let mut layer = SheetLayer::new(source.clone(), sheets);
            let view = WorldRect::new(DVec2::ZERO, DVec2::new(600., 400.));
            let wake = Wake::default();
            let cx = LoadCx {
                pixel: 1.,
                wake: wake.clone(),
                image_pixels: room,
                ..LoadCx::default()
            };
            let mut asked = Box::pin(wake.asked());
            let mut woken = || {
                let mut task = std::task::Context::from_waker(std::task::Waker::noop());
                asked.as_mut().poll(&mut task).is_ready()
            };
            frame_in(&mut layer, view, 1., &cx);
            for (request, reply) in source.0.lock().unwrap().drain(..) {
                reply.finish(image(&request));
            }
            assert!(woken(), "{room:?}: answers wake the canvas");
            let mut seen = Vec::new();
            loop {
                let left = frame_in(&mut layer, view, 1., &cx).1;
                assert_eq!(woken(), left > 0, "{room:?}: woken for what is left");
                seen.push(left);
                if left == 0 || seen.len() > 5 {
                    break;
                }
            }
            assert_eq!(seen, pending, "{room:?}");
        }
    }

    #[test]
    fn layouts_place_sheets_in_columns_and_rows() {
        let sizes = [(100., 50.), (60., 80.), (100., 20.)].map(|(x, y)| DVec2::new(x, y));
        // (columns, the first corner of each sheet)
        for (columns, corners) in [
            (1, [(0., 0.), (20., 60.), (0., 150.)]),
            (2, [(0., 0.), (130., 0.), (0., 90.)]),
        ] {
            let sheets = Sheet::grid(sizes, columns, 10.);
            let placed: Vec<DVec2> = sheets.iter().map(|sheet| sheet.bounds().min).collect();
            assert_eq!(placed, corners.map(|(x, y)| DVec2::new(x, y)), "{columns}");
        }
        assert_eq!(Sheet::column(sizes, 10.), Sheet::grid(sizes, 1, 10.));
    }

    #[test]
    fn caps_keep_the_nearest_sheets_and_room_for_tiles() {
        // (overviews, tiles, cap, overviews kept, tiles kept)
        for (overviews, tiles, most, kept, sharp) in [
            (3, 2, 8, 3, 2),
            (100, 6, 8, 4, 4),
            (100, 2, 8, 6, 2),
            (2, 100, 8, 2, 6),
            (100, 0, 8, 8, 0),
        ] {
            let mut wanted: Vec<((bool, bool), f64, usize)> = (0..overviews)
                .map(|i| ((false, false), i as f64, i))
                .chain((0..tiles).map(|i| ((false, true), i as f64, 1000 + i)))
                .collect();
            cap_wanted(&mut wanted, most);
            let tiles_kept: Vec<usize> = wanted.iter().filter(|w| w.0.1).map(|w| w.2).collect();
            let name = format!("{overviews} overviews and {tiles} tiles");
            assert_eq!(wanted.len() - tiles_kept.len(), kept, "{name}");
            assert_eq!(
                tiles_kept,
                (1000..1000 + sharp).collect::<Vec<_>>(),
                "{name}"
            );
        }
        let sheets = Sheet::grid((0..MAX_SHEETS + 500).map(|_| DVec2::splat(10.)), 100, 2.);
        let layer = SheetLayer::new(Arc::new(Recorder::default()), sheets);
        let seen = layer.visible(layer.bounds());
        let center = layer.bounds().center();
        let far = |sheet: usize| layer.sheets[sheet].bounds().distance(center);
        let furthest_kept = seen.iter().map(|s| far(*s)).fold(0., f64::max);
        let left_out = (0..layer.sheets.len()).filter(|s| !seen.contains(s));
        assert_eq!(seen.len(), MAX_SHEETS);
        assert!(left_out.map(far).all(|d| d >= furthest_kept));
    }

    #[test]
    fn tiles_come_at_the_rested_scale_over_stand_ins() {
        let source = Arc::new(Recorder::default());
        let sheets = Sheet::column((0..1000).map(|_| DVec2::new(600., 800.)), 20.);
        let mut layer = SheetLayer::new(source.clone(), sheets).settle(0.1);
        let asked = |overview: bool| {
            let asked = source.0.lock().unwrap();
            let live = asked.iter().filter(|(_, reply)| !reply.is_cancelled());
            live.filter(|(request, _)| request.overview == overview)
                .count()
        };
        let answer = |draft: bool| {
            let mut asked = source.0.lock().unwrap();
            if draft {
                for (request, reply) in asked.iter() {
                    reply.draft(image(request));
                }
                return;
            }
            for (request, reply) in asked.drain(..) {
                reply.finish(image(&request));
            }
        };
        let view = |top: f64, scale: f64| {
            let size = DVec2::new(600., 400.) / scale;
            WorldRect::new(DVec2::new(0., top), DVec2::new(0., top) + size)
        };
        // Of a thousand sheets only the one in view is asked for: its
        // overview and the two 512 pixel columns of its top half.
        assert_eq!(frame(&mut layer, view(0., 1.), 1., 0.), (0, 1));
        assert_eq!((asked(true), asked(false)), (1, 2));
        answer(true);
        assert_eq!(frame(&mut layer, view(0., 1.), 1., 0.1), (2, 3), "drafts");
        answer(false);
        assert_eq!(frame(&mut layer, view(0., 1.), 1., 0.2), (2, 0), "tiles");

        // A zoom asks for nothing until its scale has rested; then the
        // tiles of the scale before stand in.
        let zoomed = WorldRect::new(DVec2::ZERO, DVec2::new(300., 200.));
        assert_eq!(frame(&mut layer, zoomed, 2., 1.), (1, 0));
        assert_eq!(frame(&mut layer, zoomed, 2., 1.05), (1, 1), "resting");
        assert_eq!(asked(false), 0);
        assert_eq!(layer.loading().retry_at, Some(1.1));
        assert_eq!(frame(&mut layer, zoomed, 2., 1.1), (1, 1));
        assert_eq!(asked(false), 2, "600 by 400 pixels at 512 a tile");
        assert_eq!(frame(&mut layer, zoomed, 2., 1.2), (2, 2), "stand-ins");
        let generation = source.0.lock().unwrap()[0].0.generation;
        assert_eq!(generation, 2);

        // Leaving cancels what was asked for; new content is asked for
        // while the old shows, however often it changed before any arrived.
        frame(&mut layer, view(8200., 2.), 2., 1.3);
        assert_eq!(asked(false), 2, "the two of the sheet now in view");
        source.0.lock().unwrap().clear();
        frame(&mut layer, view(0., 1.), 1., 2.);
        frame(&mut layer, view(0., 1.), 1., 2.2);
        source.0.lock().unwrap().clear();
        layer.invalidate(0);
        layer.invalidate(0);
        assert_eq!(frame(&mut layer, view(0., 1.), 1., 2.3), (2, 3));
        assert_eq!((asked(true), asked(false)), (1, 2));
        assert_eq!(
            layer.sheet_at(DVec2::new(30., 850.)),
            Some((1, DVec2::new(30., 30.)))
        );

        // A margin also asks for what lies just outside the view, last:
        // the lower half of the sheet and the sheet after it.
        let sheets = Sheet::column((0..3).map(|_| DVec2::new(600., 800.)), 20.);
        let mut ahead = SheetLayer::new(source.clone(), sheets).prefetch(450.);
        source.0.lock().unwrap().clear();
        frame(&mut ahead, view(0., 1.), 1., 0.);
        let asked = source.0.lock().unwrap();
        let order: Vec<(bool, bool)> = asked
            .iter()
            .map(|(request, _)| (request.prefetch, request.overview))
            .collect();
        let expected = [(false, true), (false, false), (true, true), (true, false)];
        let counts = expected.map(|kind| order.iter().filter(|k| **k == kind).count());
        assert_eq!(counts, [1, 2, 1, 4], "{order:?}");
        assert!(
            order.is_sorted_by_key(|(prefetch, _)| *prefetch),
            "{order:?}"
        );
    }
}
