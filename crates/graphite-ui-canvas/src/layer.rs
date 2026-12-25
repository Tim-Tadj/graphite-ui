use crate::drawing::{Drawing, Painter};
use crate::geom::{WorldRect, linear_scale, rect_meets_polygon};
use crate::item::{Hit, Item, ItemId, PaintCx};
use crate::paint::{Blend, Length, ShapeStyle};
use crate::region::{Cover, SelectRegion};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{Hsla, SharedString};
use graphite_ui_view::{Containment, LodPolicy};
use rstar::{AABB, RTree, RTreeObject};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};

/// A layer's stable id within its canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LayerId(pub u32);

/// How a layer reaches the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerCache {
    /// Rasterised into cached tiles, shared with neighbouring raster layers.
    Raster,
    /// Painted every frame with GPUI primitives.
    Native,
}

/// A layer's settings, kept by the canvas.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LayerProps {
    pub name: SharedString,
    pub visible: bool,
    pub opacity: f32,
    /// Answers picks and box selection.
    pub pickable: bool,
    /// Shown and picked for hover, never selected.
    pub locked: bool,
    /// `None` takes the layer's own default.
    pub cache: Option<LayerCache>,
    pub tint: Option<Hsla>,
    pub blend: LayerBlend,
    /// In world units; the rest of the layer is not drawn.
    pub clip: Option<WorldRect>,
}

/// How a layer mixes with the background and the layers below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LayerBlend {
    #[default]
    Normal,
    Multiply,
    Difference,
}

impl From<LayerBlend> for Blend {
    fn from(blend: LayerBlend) -> Self {
        match blend {
            LayerBlend::Normal => Self::Normal,
            LayerBlend::Multiply => Self::Multiply,
            LayerBlend::Difference => Self::Difference,
        }
    }
}

impl LayerProps {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            visible: true,
            opacity: 1.,
            pickable: true,
            locked: false,
            cache: None,
            tint: None,
            blend: LayerBlend::Normal,
            clip: None,
        }
    }
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
    pub fn pickable(mut self, pickable: bool) -> Self {
        self.pickable = pickable;
        self
    }
    pub fn locked(mut self, locked: bool) -> Self {
        self.locked = locked;
        self
    }
    pub fn cache(mut self, cache: LayerCache) -> Self {
        self.cache = Some(cache);
        self
    }
    /// Turns black into `tint`, leaves white, and shades what lies between,
    /// images too: dark ink on white paper becomes `tint` on white paper.
    pub fn tint(mut self, tint: impl Into<Option<Hsla>>) -> Self {
        self.tint = tint.into();
        self
    }
    pub fn blend(mut self, blend: LayerBlend) -> Self {
        self.blend = blend;
        self
    }
    pub fn clip(mut self, clip: impl Into<Option<WorldRect>>) -> Self {
        self.clip = clip.into();
        self
    }
    pub(crate) fn shown(&self) -> bool {
        self.visible && self.opacity > 0.
    }
    /// The part of `region` the layer may draw in, if any.
    pub(crate) fn clipped(&self, region: WorldRect) -> Option<WorldRect> {
        let Some(clip) = self.clip else {
            return Some(region);
        };
        let clipped = clip.intersect(region);
        (!clipped.is_empty()).then_some(clipped)
    }
    /// Whether the layer needs tiles of its own.
    pub(crate) fn styled(&self) -> bool {
        self.tint.is_some() || self.blend != LayerBlend::Normal || self.clip.is_some()
    }
}

/// What a layer is asked to draw.
#[derive(Clone, Debug)]
pub struct DrawQuery<'a> {
    pub region: WorldRect,
    /// Logical pixels per world unit.
    pub pixels_per_unit: f64,
    pub lod: &'a LodPolicy,
    /// Only drawings that hold text sized in pixels are wanted, for labels.
    pub texts_only: bool,
    /// With `texts_only`, at most this many drawings, higher text priority first.
    pub max_texts: usize,
    /// Items left out, sorted: they are lifted out while a gesture edits them.
    pub hidden: &'a [ItemId],
    /// A part of a view the layer is asked for whole as well: a layer that
    /// loads shows what it has and does not take this for all that is wanted.
    pub part: bool,
}

impl DrawQuery<'_> {
    pub fn is_hidden(&self, item: ItemId) -> bool {
        self.hidden.binary_search(&item).is_ok()
    }
    /// The detail level at this zoom, by `LodPolicy::zoom_thresholds`.
    pub fn level(&self) -> usize {
        let thresholds = &self.lod.zoom_thresholds;
        thresholds
            .iter()
            .take_while(|t| self.pixels_per_unit >= **t)
            .count()
    }
}

/// Where a layer puts its drawings, in draw order, and counts what it left out.
#[derive(Default)]
pub struct DrawSink {
    pub(crate) drawings: Vec<Arc<Drawing>>,
    /// Items in range that were too small to draw.
    pub dropped: usize,
    /// Items drawn as a rectangle of their main paint, being small.
    pub simplified: usize,
    /// Items considered, drawn or not.
    pub considered: usize,
    /// Drawings with text left out by `DrawQuery::max_texts`, or drawn into
    /// tiles without their pixel-sized text where too many would crowd.
    pub over_limit: usize,
    /// Past this many drawings the caller drops the lot.
    pub(crate) most: Option<usize>,
}

impl DrawSink {
    pub fn push(&mut self, drawing: Arc<Drawing>) {
        self.drawings.push(drawing);
    }
    pub fn len(&self) -> usize {
        self.drawings.len()
    }
    pub fn is_empty(&self) -> bool {
        self.drawings.is_empty()
    }
    /// Whether the caller wants no more drawings: it drops what it got, so
    /// a layer may stop early.
    pub fn is_full(&self) -> bool {
        self.most.is_some_and(|most| self.drawings.len() > most)
    }
}

/// An item under the pointer, from one layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerHit {
    pub item: ItemId,
    pub hit: Hit,
    /// Larger is drawn later, so is on top.
    pub order: f64,
}

/// Which part of a layer changed since it was last asked.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Dirty {
    #[default]
    None,
    Region(WorldRect),
    All,
}

impl Dirty {
    pub fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::All, _) | (_, Self::All) => Self::All,
            (Self::None, x) | (x, Self::None) => x,
            (Self::Region(a), Self::Region(b)) => Self::Region(a.union(b)),
        }
    }
}

/// Work a layer wants run off the UI thread, such as loading a tile; the
/// layer reports its result through [`CanvasLayer::take_dirty`].
pub type LayerLoad = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct WakeState {
    asked: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

/// Asks the canvas for another frame from any thread: for a layer whose
/// work the application runs itself, once a result is ready.
#[derive(Clone, Default)]
pub struct Wake(Arc<WakeState>);

impl Wake {
    pub fn wake(&self) {
        if !self.0.asked.swap(true, AtomicOrdering::AcqRel) {
            let waker = self.0.waker.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(waker) = waker.as_ref() {
                waker.wake_by_ref();
            }
        }
    }
    /// Resolves once [`Self::wake`] was called since it last resolved.
    pub(crate) fn asked(&self) -> impl Future<Output = ()> + use<> {
        let state = self.0.clone();
        std::future::poll_fn(move |cx| {
            let mut waker = state.waker.lock().unwrap_or_else(PoisonError::into_inner);
            *waker = Some(cx.waker().clone());
            if state.asked.swap(false, AtomicOrdering::AcqRel) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
    }
}

impl PartialEq for Wake {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for Wake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Wake")
    }
}

/// What a layer is told when the view starts its loads.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct LoadCx {
    /// Seconds since the view was made.
    pub now: f64,
    /// The pointer in world coordinates, to load nearest it first.
    pub pointer: Option<DVec2>,
    /// Device pixels per logical pixel; 0 when unknown.
    pub pixel: f64,
    /// Draws the canvas again, from any thread.
    pub wake: Wake,
    /// The pixels of new images the next frame can hand to GPUI; `None`
    /// for no limit. A layer whose loads finish together keeps the rest
    /// for later frames and wakes the canvas for them.
    pub image_pixels: Option<u64>,
}

/// Content a layer's last draw lacked: still loading, or failed.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Loading {
    pub pending: usize,
    pub failed: usize,
    /// Why the last failure failed.
    pub error: Option<String>,
    /// When a failed load is next tried, in the seconds of [`LoadCx::now`];
    /// the view draws the layer again then.
    pub retry_at: Option<f64>,
}

/// A layer of a canvas: it draws, answers picks and box selection, and says
/// what changed. Implement it for content the built-in layers do not suit.
pub trait CanvasLayer: Any {
    fn bounds(&self) -> WorldRect;
    /// How it is drawn when its [`LayerProps`] do not say.
    fn default_cache(&self) -> LayerCache {
        LayerCache::Raster
    }
    /// Adds the drawings that may touch `query.region`, in draw order.
    fn draw(&self, query: &DrawQuery, out: &mut DrawSink);
    /// Items within `tolerance` world units of `at`.
    fn pick(&self, _at: DVec2, _tolerance: f64, _out: &mut Vec<LayerHit>) {}
    /// Items in or touching `rect`, by their bounds.
    fn region(&self, _rect: WorldRect, _containment: Containment, _out: &mut Vec<ItemId>) {}
    /// How `region` covers each item that what it draws, such as a wide
    /// stroke, may bring within `within`; by default by its bounds, from
    /// [`Self::region`] and [`Self::item_bounds`].
    fn cover_items(
        &self,
        region: &SelectRegion,
        within: WorldRect,
        out: &mut Vec<(ItemId, Cover)>,
    ) {
        let mut ids = Vec::new();
        self.region(within, Containment::Touching, &mut ids);
        let cx = region.placed(DAffine2::IDENTITY);
        out.extend(ids.into_iter().filter_map(|id| {
            let bounds = self.item_bounds(id)?;
            Some((id, cx.cover_rect(&bounds, true, 0.)))
        }));
    }
    /// [`Self::cover_items`] for the items that what they draw may bring
    /// within the closed polygon `near`, such as the triangle a new lasso
    /// vertex adds; by default every item within its bounds.
    fn cover_items_near(
        &self,
        region: &SelectRegion,
        near: &[DVec2],
        out: &mut Vec<(ItemId, Cover)>,
    ) {
        self.cover_items(region, WorldRect::from_points(near.iter().copied()), out);
    }
    /// An item's world bounds, for selection and hover outlines.
    fn item_bounds(&self, _item: ItemId) -> Option<WorldRect> {
        None
    }
    /// Whether an item is kept but hidden: selection leaves it and cannot take it.
    fn is_hidden(&self, _item: ItemId) -> bool {
        false
    }
    /// What changed since the last call; a layer that cannot say returns `All`.
    fn take_dirty(&mut self) -> Dirty {
        Dirty::None
    }
    /// An item and its placement, for handles, gestures and snapping.
    fn item(&self, _item: ItemId) -> Option<(Arc<dyn Item>, Placement)> {
        None
    }
    /// An item's drawing for `cx`, drawn natively while it is lifted out of its tiles.
    fn item_drawing(&self, _item: ItemId, _cx: &PaintCx) -> Option<Arc<Drawing>> {
        None
    }
    /// Applies a transaction and returns its inverse; `None` when the layer
    /// takes no edits, and then nothing changed.
    fn apply(&mut self, _ops: &[ItemOp]) -> Option<Vec<ItemOp>> {
        None
    }
    /// Loads to start for what the draws since the last call wanted; once
    /// one ends, the view asks [`Self::take_dirty`] again.
    fn loads(&mut self, _cx: &LoadCx) -> Vec<LayerLoad> {
        Vec::new()
    }
    /// What the last draw lacked, for statistics and quality.
    fn loading(&self) -> Loading {
        Loading::default()
    }
    /// Items added or replaced since [`Self::take_dirty`] was last called;
    /// the canvas draws a few of them over the tiles until the tiles hold
    /// them, so that a stroke just ended never leaves the screen.
    fn fresh_items(&self) -> Vec<ItemId> {
        Vec::new()
    }
    /// An id no item of the layer has, for an item the canvas adds, as a
    /// drawing tool does; `None` when the layer takes no new items.
    fn free_id(&self) -> Option<ItemId> {
        None
    }
    /// The item after (or before) `from` in draw order, or the first (or
    /// last) one; for keyboard traversal.
    fn next_item(&self, _from: Option<ItemId>, _forward: bool) -> Option<ItemId> {
        None
    }
}

/// One step of a transaction: the item to put under `id`, or `None` to remove it.
#[derive(Clone)]
pub struct ItemOp {
    pub id: ItemId,
    pub item: Option<(Arc<dyn Item>, Placement)>,
}

impl ItemOp {
    pub fn set(id: ItemId, item: Arc<dyn Item>, placement: Placement) -> Self {
        Self {
            id,
            item: Some((item, placement)),
        }
    }
    pub fn remove(id: ItemId) -> Self {
        Self { id, item: None }
    }
}

impl std::fmt::Debug for ItemOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemOp")
            .field("id", &self.id)
            .field("placement", &self.item.as_ref().map(|(_, p)| p))
            .finish()
    }
}

/// Where an item sits: a transform from item to world, and a z that orders
/// it within its layer before insertion order does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub transform: DAffine2,
    pub z: f64,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            transform: DAffine2::IDENTITY,
            z: 0.,
        }
    }
}

impl Placement {
    pub fn at(offset: DVec2) -> Self {
        Self {
            transform: DAffine2::from_translation(offset),
            z: 0.,
        }
    }
    pub fn transform(transform: DAffine2) -> Self {
        Self { transform, z: 0. }
    }
    pub fn z(mut self, z: f64) -> Self {
        self.z = z;
        self
    }
}

/// What a transaction did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub added: Vec<ItemId>,
    pub removed: Vec<ItemId>,
    pub replaced: Vec<ItemId>,
    /// The world area whose drawing may differ.
    pub dirty: WorldRect,
}

/// Hashes an item id with one multiplication: ids are hashed for every
/// item of every draw, and need no defence against chosen keys.
#[derive(Clone, Copy, Default)]
pub(crate) struct IdHasher(u64);

impl Hasher for IdHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(self.0 ^ u64::from(*byte));
        }
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = value.wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(26);
    }
}

type Ids<V> = HashMap<ItemId, V, BuildHasherDefault<IdHasher>>;

/// An item's place in draw order, with its bounds.
#[derive(Clone, Copy)]
struct Ranked {
    z: f64,
    order: u64,
    id: ItemId,
    bounds: WorldRect,
}

impl Ranked {
    fn of(id: ItemId, entry: &Entry) -> Self {
        Self {
            z: entry.placement.z,
            order: entry.order,
            id,
            bounds: entry.bounds,
        }
    }
    fn before(&self, other: &Self) -> bool {
        self.z
            .total_cmp(&other.z)
            .then(self.order.cmp(&other.order))
            == Ordering::Less
    }
}

/// The most items of one change drawn over the tiles until the tiles hold them.
const MOST_FRESH: usize = 32;
/// The most edits between two wide draws that the kept draw order follows
/// one by one; each moves half of it, so a longer run drops it instead.
const MOST_FOLLOWED: usize = 32;

struct Entry {
    item: Arc<dyn Item>,
    placement: Placement,
    order: u64,
    bounds: WorldRect,
    drawing: RefCell<Option<(usize, Arc<Drawing>)>>,
    /// The drawing without its text, for tiles where its label is thinned out.
    bare: RefCell<Option<(usize, Arc<Drawing>)>>,
    /// A rectangle of its main paint, for when it is drawn small.
    proxy: RefCell<Option<(usize, Arc<Drawing>)>>,
    /// The drawing's text scale, once recorded.
    text_scale: Cell<Option<f64>>,
    /// The highest priority of its text, once recorded; `None` without text.
    priority: Cell<Option<i32>>,
    /// Left out of the canvas by [`ItemLayer::set_hidden`], but kept.
    hidden: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct Node {
    id: ItemId,
    min: [f64; 2],
    max: [f64; 2],
}

impl RTreeObject for Node {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners(self.min, self.max)
    }
}

fn node(id: ItemId, bounds: &WorldRect) -> Node {
    Node {
        id,
        min: bounds.min.to_array(),
        max: bounds.max.to_array(),
    }
}

fn cell_of(at: DVec2, cell: f64) -> [i64; 2] {
    [(at.x / cell).floor() as i64, (at.y / cell).floor() as i64]
}

/// Spreads ids evenly so that thinning keeps a scattered sample (splitmix64).
fn spread(id: u64) -> u64 {
    let mut z = id.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Takes `rank` out of a draw order it is in.
fn unrank(ranked: &mut Vec<Ranked>, rank: &Ranked) {
    let at = ranked.partition_point(|r| r.before(rank));
    if ranked.get(at).is_some_and(|r| r.id == rank.id) {
        ranked.remove(at);
    }
}

fn envelope(rect: &WorldRect) -> AABB<[f64; 2]> {
    AABB::from_corners(rect.min.to_array(), rect.max.to_array())
}

/// The retained layer: [`Item`]s with ids and placements in a spatial index,
/// each recorded once and cached until it is replaced.
#[derive(Default)]
pub struct ItemLayer {
    entries: Ids<Entry>,
    tree: RTree<Node>,
    /// The largest id ever inserted.
    top_id: u64,
    next_order: u64,
    change: Change,
    /// Entries not yet recorded, whose text is unknown.
    unrecorded: Cell<usize>,
    /// The largest text scale recorded; it never shrinks, so stays safe.
    text_scale: Cell<f64>,
    /// Items with text sized in pixels, highest priority first, built when labels are
    /// wanted over a large area; cleared by any change.
    by_priority: RefCell<Option<Vec<(ItemId, WorldRect)>>>,
    /// Every item in draw order, built when a draw covers much of the layer
    /// and kept in step by each edit, so that a zoom never sorts the view.
    ranked: RefCell<Option<Vec<Ranked>>>,
    /// Edits since `ranked` was last drawn from.
    edits: Cell<usize>,
    /// The largest overhang of any item ever added, in world units and in
    /// pixels: how far past their bounds selection regions look.
    overhang: (f64, f64),
}

impl ItemLayer {
    /// How `region` covers each item that what it draws may bring within
    /// `within`, and with `near`, within that polygon too.
    fn cover_within(
        &self,
        region: &SelectRegion,
        within: WorldRect,
        near: Option<&[DVec2]>,
        out: &mut Vec<(ItemId, Cover)>,
    ) {
        // A pixel more, for rounding.
        let (world, pixels) = self.overhang;
        let reach = world + (pixels + 1.) * region.units_per_pixel();
        let within = within.inflate(reach);
        let mut cover = |id: ItemId, entry: &Entry| {
            if near.is_some_and(|near| !rect_meets_polygon(&entry.bounds.inflate(reach), near)) {
                return;
            }
            out.push((
                id,
                entry.item.cover(&region.placed(entry.placement.transform)),
            ));
        };
        // Over much of the layer one pass beats the index.
        let area = |r: WorldRect| r.size().x * r.size().y;
        if area(within.intersect(self.bounds())) > area(self.bounds()) / 4. {
            for (id, entry) in &self.entries {
                if !entry.hidden && entry.bounds.intersects(&within) {
                    cover(*id, entry);
                }
            }
            return;
        }
        for node in self
            .tree
            .locate_in_envelope_intersecting(&envelope(&within))
        {
            if let Some(entry) = self.shown(&node.id) {
                cover(node.id, entry);
            }
        }
    }
    pub fn new() -> Self {
        Self::default()
    }
    /// A layer of many items at once, much faster than inserting them in turn.
    pub fn from_items(items: impl IntoIterator<Item = (ItemId, Arc<dyn Item>, Placement)>) -> Self {
        let mut layer = Self::new();
        let mut nodes = Vec::new();
        for (id, item, placement) in items {
            layer.top_id = layer.top_id.max(id.0);
            let entry = layer.entry(item, placement);
            nodes.push(node(id, &entry.bounds));
            layer.entries.insert(id, entry);
        }
        layer.tree = RTree::bulk_load(nodes);
        layer
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    pub fn get(&self, id: ItemId) -> Option<&Arc<dyn Item>> {
        self.entries.get(&id).map(|e| &e.item)
    }
    pub fn placement(&self, id: ItemId) -> Option<Placement> {
        self.entries.get(&id).map(|e| e.placement)
    }
    /// Adds an item, or replaces the one with the same id.
    pub fn insert(&mut self, id: ItemId, item: impl Item) {
        self.insert_placed(id, Arc::new(item), Placement::default());
    }
    /// Adds an item, or replaces the one with the same id; a replaced item
    /// stays hidden if it was.
    pub fn insert_placed(&mut self, id: ItemId, item: Arc<dyn Item>, placement: Placement) {
        self.by_priority.take();
        self.top_id = self.top_id.max(id.0);
        let mut entry = self.entry(item, placement);
        entry.hidden = self.is_hidden(id);
        let bounds = entry.bounds;
        self.change.dirty = self.change.dirty.union(bounds);
        let rank = Ranked::of(id, &entry);
        let old = self.entries.insert(id, entry);
        if let Some(ranked) = self.followed() {
            if let Some(old) = &old {
                unrank(ranked, &Ranked::of(id, old));
            }
            let at = ranked.partition_point(|r| r.before(&rank));
            ranked.insert(at, rank);
        }
        match old {
            Some(old) => {
                self.forget(&old);
                // A restyle keeps the bounds, and the index needs no change.
                if old.bounds != bounds {
                    self.tree.remove(&node(id, &old.bounds));
                    self.tree.insert(node(id, &bounds));
                }
                self.change.dirty = self.change.dirty.union(old.bounds);
                self.change.replaced.push(id);
            }
            None => {
                self.tree.insert(node(id, &bounds));
                self.change.added.push(id);
            }
        }
    }
    pub fn remove(&mut self, id: ItemId) -> Option<Arc<dyn Item>> {
        let old = self.entries.remove(&id)?;
        self.by_priority.take();
        if let Some(ranked) = self.followed() {
            unrank(ranked, &Ranked::of(id, &old));
        }
        self.forget(&old);
        self.tree.remove(&node(id, &old.bounds));
        self.change.dirty = self.change.dirty.union(old.bounds);
        self.change.removed.push(id);
        Some(old.item)
    }
    /// Runs `edit` and reports what it changed.
    pub fn transaction(&mut self, edit: impl FnOnce(&mut Self)) -> Change {
        let before = std::mem::take(&mut self.change);
        edit(self);
        let change = std::mem::replace(&mut self.change, before);
        self.change.added.extend(&change.added);
        self.change.removed.extend(&change.removed);
        self.change.replaced.extend(&change.replaced);
        self.change.dirty = self.change.dirty.union(change.dirty);
        change
    }
    pub fn ids(&self) -> impl Iterator<Item = ItemId> + '_ {
        self.entries.keys().copied()
    }
    /// Hides or shows items in place: a hidden item keeps its place in the
    /// index, its recorded drawing and its draw order, and is left out of
    /// drawing, picking, selection and [`CanvasLayer::item_bounds`] until it
    /// is shown again. Only the tiles under the items that changed are
    /// redrawn. Returns how many changed.
    pub fn set_hidden(&mut self, ids: impl IntoIterator<Item = ItemId>, hidden: bool) -> usize {
        let mut changed = 0;
        for id in ids {
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            if std::mem::replace(&mut entry.hidden, hidden) != hidden {
                self.change.dirty = self.change.dirty.union(entry.bounds);
                changed += 1;
            }
        }
        changed
    }
    pub fn is_hidden(&self, id: ItemId) -> bool {
        self.entries.get(&id).is_some_and(|e| e.hidden)
    }
    /// The item, unless it is hidden.
    fn shown(&self, id: &ItemId) -> Option<&Entry> {
        self.entries.get(id).filter(|e| !e.hidden)
    }

    /// The kept draw order for one more edit to follow, unless a bulk
    /// edit is under way: then it is dropped and the next wide draw sorts once.
    fn followed(&mut self) -> Option<&mut Vec<Ranked>> {
        *self.edits.get_mut() += 1;
        if self.edits.get() > MOST_FOLLOWED {
            self.ranked.get_mut().take();
        }
        self.ranked.get_mut().as_mut()
    }

    fn draw_order(a: &Entry, b: &Entry) -> Ordering {
        a.placement
            .z
            .total_cmp(&b.placement.z)
            .then(a.order.cmp(&b.order))
    }

    fn forget(&self, entry: &Entry) {
        if entry.text_scale.get().is_none() {
            self.unrecorded.set(self.unrecorded.get() - 1);
        }
    }

    fn entry(&mut self, item: Arc<dyn Item>, placement: Placement) -> Entry {
        self.next_order += 1;
        let (world, pixels) = &mut self.overhang;
        match item.overhang() {
            Length::World(w) => *world = world.max(w * linear_scale(&placement.transform)),
            Length::Pixels(p) => *pixels = pixels.max(p),
        }
        self.unrecorded.set(self.unrecorded.get() + 1);
        Entry {
            text_scale: Cell::new(None),
            priority: Cell::new(None),
            bounds: item.bounds().transform(&placement.transform),
            item,
            placement,
            order: self.next_order,
            drawing: RefCell::new(None),
            bare: RefCell::new(None),
            proxy: RefCell::new(None),
            hidden: false,
        }
    }

    fn drawing(&self, entry: &Entry, level: usize) -> Arc<Drawing> {
        if let Some((cached, drawing)) = &*entry.drawing.borrow()
            && *cached == level
        {
            return drawing.clone();
        }
        let mut painter = Painter::new();
        painter.push_transform(entry.placement.transform);
        entry.item.paint(
            &mut painter,
            &PaintCx {
                lod: level,
                ..PaintCx::default()
            },
        );
        let drawing = Arc::new(painter.finish());
        *entry.drawing.borrow_mut() = Some((level, drawing.clone()));
        entry
            .priority
            .set(drawing.texts().map(|(_, _, style, _)| style.priority).max());
        if entry
            .text_scale
            .replace(Some(drawing.text_scale()))
            .is_none()
        {
            self.unrecorded.set(self.unrecorded.get() - 1);
        }
        self.text_scale
            .set(self.text_scale.get().max(drawing.text_scale()));
        drawing
    }

    fn bare(&self, entry: &Entry, level: usize) -> Arc<Drawing> {
        if let Some((cached, drawing)) = &*entry.bare.borrow()
            && *cached == level
        {
            return drawing.clone();
        }
        let drawing = Arc::new(self.drawing(entry, level).without_text());
        *entry.bare.borrow_mut() = Some((level, drawing.clone()));
        drawing
    }

    fn proxy(&self, entry: &Entry, level: usize) -> Arc<Drawing> {
        if let Some((cached, drawing)) = &*entry.proxy.borrow()
            && *cached == level
        {
            return drawing.clone();
        }
        let paint = self.drawing(entry, level).main_paint();
        let mut painter = Painter::new();
        if let Some(paint) = paint {
            painter.rect(entry.bounds, &ShapeStyle::filled(paint));
        }
        let drawing = Arc::new(painter.finish());
        *entry.proxy.borrow_mut() = Some((level, drawing.clone()));
        drawing
    }

    /// The item that keeps its pixel-sized text in tiles, per cell of a
    /// world grid sized so that `LodPolicy::max_labels` fill a full-HD view:
    /// the highest priority, ties spread by a hash of the id. Cells are whole
    /// in every query, so neighbouring tiles agree.
    fn text_winners(&self, query: &DrawQuery, level: usize) -> (f64, HashMap<[i64; 2], ItemId>) {
        const REFERENCE_PIXELS: f64 = 1920. * 1080.;
        let cell_pixels = (REFERENCE_PIXELS / query.lod.max_labels.max(1) as f64).sqrt();
        let cell = cell_pixels / query.pixels_per_unit.max(1e-300);
        let snap = |v: DVec2, f: fn(f64) -> f64| DVec2::new(f(v.x / cell), f(v.y / cell)) * cell;
        let whole = WorldRect::new(
            snap(query.region.min, f64::floor),
            snap(query.region.max, f64::ceil),
        );
        let mut best: HashMap<[i64; 2], (i32, u64, ItemId)> = HashMap::new();
        for (id, entry) in self.sorted(&whole, false) {
            if query.is_hidden(id) || !self.drawing(entry, level).text_scale().is_infinite() {
                continue;
            }
            let key = cell_of(entry.bounds.center(), cell);
            let rank = (entry.priority.get().unwrap_or(0), !spread(id.0), id);
            best.entry(key)
                .and_modify(|b| *b = (*b).max(rank))
                .or_insert(rank);
        }
        (
            cell,
            best.into_iter().map(|(k, (_, _, id))| (k, id)).collect(),
        )
    }

    /// Items with text in `region`, highest priority first, at most `max`;
    /// returns them and how many more there were.
    fn by_priority(&self, region: &WorldRect, level: usize, max: usize) -> (Vec<ItemId>, usize) {
        let mut index = self.by_priority.borrow_mut();
        let index = index.get_or_insert_with(|| {
            let mut ranked: Vec<(i32, u64, ItemId, WorldRect)> = self
                .entries
                .iter()
                .filter_map(|(id, entry)| {
                    if entry.priority.get().is_none() && entry.text_scale.get().is_none() {
                        self.drawing(entry, level);
                    }
                    let priority = entry.priority.get()?;
                    let labelled = entry.text_scale.get().is_some_and(f64::is_infinite);
                    labelled.then_some((priority, entry.order, *id, entry.bounds))
                })
                .collect();
            ranked.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            ranked.into_iter().map(|(_, _, id, b)| (id, b)).collect()
        });
        let mut found = Vec::new();
        let mut over = 0;
        for (id, bounds) in index.iter() {
            if bounds.intersects(region) && !self.is_hidden(*id) {
                if found.len() < max {
                    found.push(*id);
                } else {
                    over += 1;
                }
            }
        }
        (found, over)
    }

    /// The items touching `region` in draw order, from the kept order:
    /// one pass and no sort, for a region that holds much of the layer.
    fn ordered<'a>(&'a self, region: &WorldRect) -> Vec<(ItemId, &'a Entry)> {
        self.edits.set(0);
        let mut ranked = self.ranked.borrow_mut();
        let ranked = ranked.get_or_insert_with(|| {
            let mut all: Vec<Ranked> = self
                .entries
                .iter()
                .map(|(id, entry)| Ranked::of(*id, entry))
                .collect();
            all.sort_unstable_by(|a, b| a.z.total_cmp(&b.z).then(a.order.cmp(&b.order)));
            all
        });
        ranked
            .iter()
            .filter(|r| r.bounds.intersects(region))
            .filter_map(|r| Some((r.id, self.shown(&r.id)?)))
            .collect()
    }

    fn sorted<'a>(&'a self, region: &WorldRect, sort: bool) -> Vec<(ItemId, &'a Entry)> {
        let mut found: Vec<_> = self
            .tree
            .locate_in_envelope_intersecting(&envelope(region))
            .filter_map(|n| Some((n.id, self.shown(&n.id)?)))
            .collect();
        if !sort {
            return found;
        }
        found.sort_unstable_by(|(_, a), (_, b)| Self::draw_order(a, b));
        found
    }
}

impl CanvasLayer for ItemLayer {
    fn bounds(&self) -> WorldRect {
        let envelope = self.tree.root().envelope();
        if self.tree.size() == 0 {
            return WorldRect::EMPTY;
        }
        WorldRect::new(envelope.lower().into(), envelope.upper().into())
    }
    fn draw(&self, query: &DrawQuery, out: &mut DrawSink) {
        let level = query.level();
        let drop = query.lod.drop_pixels / query.pixels_per_unit;
        let proxy = query.lod.proxy_pixels / query.pixels_per_unit;
        // Only text sized in pixels becomes a label: the rest is in the tiles.
        let pixel_text = self.unrecorded.get() > 0 || self.text_scale.get().is_infinite();
        if query.texts_only && !pixel_text {
            return;
        }
        // Over a large share of the layer, labels come from the priority
        // index so the planner never visits every item at an overview.
        let area = |r: WorldRect| r.size().x * r.size().y;
        let wide = query.texts_only
            && query.max_texts < self.entries.len()
            && area(query.region.intersect(self.bounds())) > area(self.bounds()) / 4.;
        let found = if wide {
            let (ids, over) = self.by_priority(&query.region, level, query.max_texts);
            out.over_limit += over;
            ids.into_iter()
                .filter_map(|id| Some((id, self.entries.get(&id)?)))
                .collect()
        } else if !query.texts_only
            && area(query.region.intersect(self.bounds())) > area(self.bounds()) / 4.
        {
            self.ordered(&query.region)
        } else {
            self.sorted(&query.region, !query.texts_only)
        };
        // Only text sized in pixels is thinned; a layer with none skips the pass.
        let winners = (!query.texts_only && pixel_text).then(|| self.text_winners(query, level));
        for (id, entry) in found {
            if out.is_full() {
                break;
            }
            if query.is_hidden(id)
                || query.texts_only && entry.text_scale.get().is_some_and(f64::is_finite)
            {
                continue;
            }
            out.considered += 1;
            let size = entry.bounds.size();
            let drawing = if size.max_element() < drop {
                let drawing = self.drawing(entry, level);
                // Text keeps a point item visible; geometry this small is dropped.
                if !drawing.has_text() {
                    out.dropped += 1;
                    continue;
                }
                drawing
            } else {
                self.drawing(entry, level)
            };
            if !query.texts_only && size.max_element() < proxy && !drawing.has_text() {
                out.simplified += 1;
                out.push(self.proxy(entry, level));
                continue;
            }
            let thinned = winners.as_ref().is_some_and(|(cell, winners)| {
                drawing.text_scale().is_infinite()
                    && winners.get(&cell_of(entry.bounds.center(), *cell)) != Some(&id)
            });
            if thinned {
                out.over_limit += 1;
                out.push(self.bare(entry, level));
            } else if !query.texts_only || drawing.has_text() {
                out.push(drawing);
            }
        }
    }
    fn pick(&self, at: DVec2, tolerance: f64, out: &mut Vec<LayerHit>) {
        let probe = WorldRect::new(at, at).inflate(tolerance);
        for node in self.tree.locate_in_envelope_intersecting(&envelope(&probe)) {
            let Some(entry) = self.shown(&node.id) else {
                continue;
            };
            let to_item = entry.placement.transform.inverse();
            let local_tolerance = tolerance * linear_scale(&to_item);
            if let Some(hit) = entry
                .item
                .hit(to_item.transform_point2(at), local_tolerance)
            {
                out.push(LayerHit {
                    item: node.id,
                    hit: Hit {
                        distance: hit.distance / linear_scale(&to_item).max(1e-300),
                        ..hit
                    },
                    order: entry.placement.z * 1e12 + entry.order as f64,
                });
            }
        }
    }
    fn region(&self, rect: WorldRect, containment: Containment, out: &mut Vec<ItemId>) {
        for node in self.tree.locate_in_envelope_intersecting(&envelope(&rect)) {
            let Some(entry) = self.shown(&node.id) else {
                continue;
            };
            let inside = rect.contains_rect(&entry.bounds);
            if inside || containment == Containment::Touching {
                out.push(node.id);
            }
        }
    }
    fn cover_items(
        &self,
        region: &SelectRegion,
        within: WorldRect,
        out: &mut Vec<(ItemId, Cover)>,
    ) {
        self.cover_within(region, within, None, out);
    }
    fn cover_items_near(
        &self,
        region: &SelectRegion,
        near: &[DVec2],
        out: &mut Vec<(ItemId, Cover)>,
    ) {
        let within = WorldRect::from_points(near.iter().copied());
        self.cover_within(region, within, Some(near), out);
    }
    fn item_bounds(&self, item: ItemId) -> Option<WorldRect> {
        self.shown(&item).map(|e| e.bounds)
    }
    fn is_hidden(&self, item: ItemId) -> bool {
        ItemLayer::is_hidden(self, item)
    }
    fn take_dirty(&mut self) -> Dirty {
        let change = std::mem::take(&mut self.change);
        if change.dirty.is_empty() {
            Dirty::None
        } else {
            Dirty::Region(change.dirty)
        }
    }
    fn fresh_items(&self) -> Vec<ItemId> {
        let fresh = self.change.added.iter().chain(&self.change.replaced);
        let mut fresh: Vec<ItemId> = fresh
            .filter(|id| self.shown(id).is_some())
            .copied()
            .collect();
        fresh.sort_unstable();
        fresh.dedup();
        if fresh.len() > MOST_FRESH {
            fresh.clear();
        }
        fresh
    }
    fn item(&self, item: ItemId) -> Option<(Arc<dyn Item>, Placement)> {
        self.entries
            .get(&item)
            .map(|e| (e.item.clone(), e.placement))
    }
    fn item_drawing(&self, item: ItemId, cx: &PaintCx) -> Option<Arc<Drawing>> {
        let entry = self.shown(&item)?;
        if cx.state.is_plain() || !entry.item.paints_state() {
            return Some(self.drawing(entry, cx.lod));
        }
        let mut painter = Painter::new();
        painter.push_transform(entry.placement.transform);
        entry.item.paint(&mut painter, cx);
        Some(Arc::new(painter.finish()))
    }
    fn apply(&mut self, ops: &[ItemOp]) -> Option<Vec<ItemOp>> {
        let mut inverse = Vec::with_capacity(ops.len());
        for op in ops {
            inverse.push(ItemOp {
                id: op.id,
                item: self.item(op.id),
            });
            match &op.item {
                Some((item, placement)) => self.insert_placed(op.id, item.clone(), *placement),
                None => _ = self.remove(op.id),
            }
        }
        inverse.reverse();
        Some(inverse)
    }
    fn free_id(&self) -> Option<ItemId> {
        self.top_id.checked_add(1).map(ItemId)
    }
    fn next_item(&self, from: Option<ItemId>, forward: bool) -> Option<ItemId> {
        let current = from.and_then(|id| self.entries.get(&id));
        let wanted = if forward {
            Ordering::Greater
        } else {
            Ordering::Less
        };
        let candidates = self
            .entries
            .iter()
            .filter(|(_, e)| !e.hidden && current.is_none_or(|c| Self::draw_order(e, c) == wanted));
        if forward {
            candidates.min_by(|a, b| Self::draw_order(a.1, b.1))
        } else {
            candidates.max_by(|a, b| Self::draw_order(a.1, b.1))
        }
        .map(|(id, _)| *id)
    }
}

type Paint = dyn Fn(&mut Painter, &DrawQuery);

/// Calls a closure with a [`Painter`] every frame, for live data,
/// simulations and sprites; never cached.
pub struct ImmediateLayer {
    paint: Box<Paint>,
    bounds: WorldRect,
}

impl ImmediateLayer {
    pub fn new(paint: impl Fn(&mut Painter, &DrawQuery) + 'static) -> Self {
        Self {
            paint: Box::new(paint),
            bounds: WorldRect::EMPTY,
        }
    }
    /// What fitting the view to everything includes for this layer.
    pub fn bounds(mut self, bounds: WorldRect) -> Self {
        self.bounds = bounds;
        self
    }
}

impl CanvasLayer for ImmediateLayer {
    fn bounds(&self) -> WorldRect {
        self.bounds
    }
    fn default_cache(&self) -> LayerCache {
        LayerCache::Native
    }
    fn draw(&self, query: &DrawQuery, out: &mut DrawSink) {
        let mut painter = Painter::new();
        (self.paint)(&mut painter, query);
        let drawing = painter.finish();
        if !drawing.is_empty() {
            out.push(Arc::new(drawing));
        }
    }
    fn take_dirty(&mut self) -> Dirty {
        Dirty::All
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::Rect;
    use crate::paint::{ShapeStyle, Token};

    fn square(at: f64) -> Arc<dyn Item> {
        let rect = WorldRect::new(DVec2::splat(at), DVec2::splat(at + 10.));
        Arc::new(Rect::new(rect, ShapeStyle::filled(Token::Accent)))
    }

    #[test]
    fn replacements_keep_the_index_exactly_in_step_with_the_items() {
        let restyled = |at: f64| -> Arc<dyn Item> {
            let rect = WorldRect::new(DVec2::splat(at), DVec2::splat(at + 10.));
            Arc::new(Rect::new(rect, ShapeStyle::filled(Token::Danger)))
        };
        let mut layer = ItemLayer::from_items([(ItemId(1), square(0.), Placement::default())]);
        // (item, placement) put under id 1 in turn
        let steps: [(Arc<dyn Item>, Placement); 6] = [
            (restyled(0.), Placement::default()),
            (square(1e-12), Placement::default()),
            (square(0.), Placement::at(DVec2::new(f64::EPSILON, 0.))),
            (square(0.), Placement::at(DVec2::new(50., 0.))),
            (square(0.), Placement::at(DVec2::new(50., 0.)).z(2.)),
            (square(0.), Placement::default()),
        ];
        for (i, (item, placement)) in steps.into_iter().enumerate() {
            layer.insert_placed(ItemId(1), item, placement);
            let indexed: Vec<_> = layer.tree.iter().map(|n| (n.id, n.min, n.max)).collect();
            let bounds = layer.item_bounds(ItemId(1)).unwrap();
            let expected = vec![(ItemId(1), bounds.min.to_array(), bounds.max.to_array())];
            assert_eq!(indexed, expected, "step {i}");
        }
    }

    #[test]
    fn picks_take_the_topmost_and_transactions_report_the_dirty_area() {
        let mut layer = ItemLayer::from_items([
            (ItemId(1), square(0.), Placement::default()),
            (ItemId(2), square(5.), Placement::default()),
            (
                ItemId(3),
                square(0.),
                Placement::at(DVec2::new(100., 0.)).z(-1.),
            ),
        ]);
        assert_eq!(layer.free_id(), Some(ItemId(4)));
        let full = ItemLayer::from_items([(ItemId(u64::MAX), square(0.), Placement::default())]);
        assert_eq!(full.free_id(), None, "no id is left above the last");
        for (at, expected) in [
            (DVec2::splat(2.), vec![1]),
            (DVec2::splat(7.), vec![2, 1]),
            (DVec2::new(102., 2.), vec![3]),
            (DVec2::splat(50.), vec![]),
        ] {
            let mut hits = Vec::new();
            layer.pick(at, 0., &mut hits);
            hits.sort_by(|a, b| b.order.total_cmp(&a.order));
            let ids: Vec<u64> = hits.iter().map(|h| h.item.0).collect();
            assert_eq!(ids, expected, "{at}");
        }
        let change = layer.transaction(|layer| {
            layer.insert_placed(ItemId(2), square(20.), Placement::default());
            layer.remove(ItemId(1));
        });
        assert_eq!(
            (change.replaced, change.removed),
            (vec![ItemId(2)], vec![ItemId(1)])
        );
        assert_eq!(change.dirty, WorldRect::new(DVec2::ZERO, DVec2::splat(30.)));
        assert_eq!(layer.take_dirty(), Dirty::Region(change.dirty));
        assert_eq!(layer.take_dirty(), Dirty::None);
        let mut inside = Vec::new();
        let big = WorldRect::new(DVec2::splat(-1.), DVec2::splat(31.));
        layer.region(big, Containment::Inside, &mut inside);
        assert_eq!(inside, vec![ItemId(2)]);
        // A replacement in the same bounds, as a restyle is, is found once.
        layer.insert_placed(ItemId(2), square(20.), Placement::default());
        let mut again = Vec::new();
        layer.region(big, Containment::Inside, &mut again);
        assert_eq!(again, vec![ItemId(2)]);
    }

    #[test]
    fn hidden_items_keep_their_place_and_leave_every_query() {
        let mut layer = ItemLayer::from_items((1..=3).map(|i| {
            let at = Placement::at(DVec2::new(i as f64 * 20., 0.));
            (ItemId(i), square(0.), at)
        }));
        let all = WorldRect::new(DVec2::splat(-100.), DVec2::splat(100.));
        let lod = LodPolicy::default();
        let seen = |layer: &ItemLayer| {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region: all,
                pixels_per_unit: 1.,
                lod: &lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
                part: false,
            };
            layer.draw(&query, &mut sink);
            let (mut picked, mut inside) = (Vec::new(), Vec::new());
            layer.pick(DVec2::new(45., 5.), 0., &mut picked);
            layer.region(all, Containment::Inside, &mut inside);
            inside.sort();
            let next = layer.next_item(Some(ItemId(1)), true);
            let bounds = layer.item_bounds(ItemId(2)).is_some();
            (sink.len(), picked.len(), inside, next, bounds)
        };
        let before = seen(&layer);
        assert_eq!(layer.set_hidden([ItemId(2), ItemId(9)], true), 1);
        assert_eq!(layer.set_hidden([ItemId(2)], true), 0, "already hidden");
        let square_two = WorldRect::new(DVec2::new(40., 0.), DVec2::new(50., 10.));
        assert_eq!(layer.take_dirty(), Dirty::Region(square_two));
        let hidden = (2, 0, vec![ItemId(1), ItemId(3)], Some(ItemId(3)), false);
        assert_eq!(seen(&layer), hidden);
        // A replacement stays hidden, and showing it brings it back in its place.
        layer.insert_placed(ItemId(2), square(40.), Placement::default());
        assert!(layer.is_hidden(ItemId(2)) && layer.fresh_items().is_empty());
        assert_eq!(seen(&layer), hidden);
        layer.insert_placed(ItemId(2), square(0.), Placement::at(DVec2::new(40., 0.)));
        assert_eq!(layer.set_hidden([ItemId(2)], false), 1);
        let (drawn, picked, inside, _, bounds) = seen(&layer);
        assert_eq!(
            (drawn, picked, inside, bounds),
            (before.0, before.1, before.2, before.4)
        );
    }

    #[test]
    fn the_kept_draw_order_follows_edits() {
        let place = |i: u64| Placement::at(DVec2::splat(i as f64 * 7.)).z((i % 3) as f64);
        let mut layer = ItemLayer::from_items((1..=40).map(|i| (ItemId(i), square(0.), place(i))));
        let all = WorldRect::new(DVec2::splat(-1e6), DVec2::splat(1e6));
        let ids = |found: Vec<(ItemId, &Entry)>| found.iter().map(|f| f.0).collect::<Vec<_>>();
        type Edit = (&'static str, fn(&mut ItemLayer));
        let edits: [Edit; 4] = [
            ("as loaded", |_| {}),
            ("one moved under", |l| {
                l.insert_placed(ItemId(9), square(3.), Placement::default().z(-1.))
            }),
            ("one removed", |l| _ = l.remove(ItemId(20))),
            ("one added", |l| {
                l.insert_placed(ItemId(99), square(500.), Placement::default())
            }),
        ];
        for (name, edit) in edits {
            edit(&mut layer);
            assert_eq!(
                ids(layer.ordered(&all)),
                ids(layer.sorted(&all, true)),
                "{name}"
            );
        }
        let part = WorldRect::new(DVec2::splat(50.), DVec2::splat(120.));
        assert_eq!(ids(layer.ordered(&part)), ids(layer.sorted(&part, true)));
        assert_eq!(layer.fresh_items(), vec![ItemId(9), ItemId(99)]);
        // A bulk edit drops the kept order; the next wide draw sorts once.
        for i in 100..=140 {
            layer.insert_placed(ItemId(i), square(i as f64), Placement::default().z(1.));
            layer.remove(ItemId(i - 99));
        }
        assert!(layer.ranked.get_mut().is_none());
        // A pick reads the items, so it is right with no kept order and
        // between the edits that follow one.
        let top = |layer: &ItemLayer| {
            let mut hits = Vec::new();
            layer.pick(DVec2::splat(145.), 0., &mut hits);
            hits.iter()
                .max_by(|a, b| a.order.total_cmp(&b.order))
                .map(|h| h.item.0)
        };
        assert_eq!(top(&layer), Some(140));
        assert_eq!(ids(layer.ordered(&all)), ids(layer.sorted(&all, true)));
        layer.insert_placed(ItemId(7), square(140.), Placement::default().z(1.));
        assert_eq!(top(&layer), Some(7), "replaced, so drawn last");
        layer.remove(ItemId(7));
        assert_eq!(top(&layer), Some(140));
        assert!(layer.ranked.get_mut().is_some(), "followed again");
        assert_eq!(ids(layer.ordered(&all)), ids(layer.sorted(&all, true)));
    }

    #[test]
    fn small_items_draw_as_a_rectangle_then_drop() {
        let layer = ItemLayer::from_items([(ItemId(1), square(0.), Placement::default())]);
        let lod = LodPolicy::default();
        // (pixels per unit, drawn, simplified, dropped): 10 px, 2 px, 0.2 px
        for (ppu, drawn, simplified, dropped) in [(1., 1, 0, 0), (0.2, 1, 1, 0), (0.02, 0, 0, 1)] {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region: WorldRect::new(DVec2::splat(-50.), DVec2::splat(50.)),
                pixels_per_unit: ppu,
                lod: &lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
                part: false,
            };
            layer.draw(&query, &mut sink);
            let got = (sink.len(), sink.simplified, sink.dropped);
            assert_eq!(got, (drawn, simplified, dropped), "{ppu}");
        }
    }

    #[test]
    fn pixel_text_thins_out_alike_in_neighbouring_tiles() {
        use crate::paint::{Length, TextStyle};
        // A dense 100 by 100 field of 12 px labels, seen from far out.
        let layer = ItemLayer::from_items((0..10_000u64).map(|i| {
            let at = DVec2::new((i % 100) as f64 * 10., (i / 100) as f64 * 10.);
            let style = TextStyle::default().size(Length::Pixels(12.)).angle(0.5);
            let item: Arc<dyn Item> = Arc::new(crate::item::Label::new("N", DVec2::ZERO, style));
            (ItemId(i), item, Placement::at(at))
        }));
        let lod = LodPolicy::default();
        let texts = |region: WorldRect, ppu: f64| {
            let mut sink = DrawSink::default();
            let query = DrawQuery {
                region,
                pixels_per_unit: ppu,
                lod: &lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
                part: false,
            };
            layer.draw(&query, &mut sink);
            let kept = sink.drawings.iter().filter(|d| d.has_text()).count();
            (kept, sink.over_limit)
        };
        let (left, right) = (
            WorldRect::new(DVec2::ZERO, DVec2::new(500., 1000.)),
            WorldRect::new(DVec2::new(500., 0.), DVec2::new(1000., 1000.)),
        );
        let whole = WorldRect::new(DVec2::ZERO, DVec2::splat(1000.));
        // (pixels per unit, most labels kept over the whole field)
        for (ppu, most) in [(0.1, lod.max_labels / 10), (10., 10_000)] {
            let (kept, thinned) = texts(whole, ppu);
            assert!(
                kept <= most && kept + thinned == 10_000,
                "{ppu}: {kept} kept"
            );
            let (a, _) = texts(left, ppu);
            let (b, _) = texts(right, ppu);
            let (shared, _) = texts(
                WorldRect::new(DVec2::new(500., 0.), DVec2::new(500., 1000.)),
                ppu,
            );
            assert_eq!(a + b - shared, kept, "{ppu}: the tiles agree");
        }
    }
}
