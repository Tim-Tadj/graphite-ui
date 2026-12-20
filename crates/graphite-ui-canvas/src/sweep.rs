//! Box and lasso selection over the layers: what a region selects by the
//! shapes it covers, kept up to date move by move for a live preview.
use crate::drawing::{Drawing, Painter};
use crate::edit::DecorationCx;
use crate::geom::WorldRect;
use crate::item::ItemId;
use crate::layer::LayerId;
use crate::region::{Cover, SelectRegion};
use crate::state::{CanvasEvent, CanvasState, ItemKey};
use glam::DVec2;
use graphite_ui::Selection;
use graphite_ui_view::{Containment, SelectOp};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

/// Hashes item keys by multiplying: they are small integers, not attacker input.
#[derive(Default)]
pub(crate) struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u64(u64::from(*b)));
    }
    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0 ^ value)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .rotate_left(26);
    }
}

pub(crate) type Keys<V> = HashMap<ItemKey, V, BuildHasherDefault<KeyHasher>>;
pub(crate) type KeySet = HashSet<ItemKey, BuildHasherDefault<KeyHasher>>;

/// The application's say over selection: which items may be selected (not
/// locked, not on a locked or hidden layer, not filtered out) and which
/// go together as one unit, such as a group.
pub trait ItemFilter {
    /// Whether a click, box, lasso, traversal or select-all may take `key`.
    fn selectable(&self, _key: ItemKey) -> bool {
        true
    }
    /// Pushes the items selected together with `key`, itself included;
    /// nothing for an item on its own.
    fn unit(&self, _key: ItemKey, _out: &mut Vec<ItemKey>) {}
}

impl<F: Fn(ItemKey) -> bool> ItemFilter for F {
    fn selectable(&self, key: ItemKey) -> bool {
        self(key)
    }
}

/// A box or lasso drag under way: how its region covers each item it
/// touches, what a release would take, and the selection that would leave.
pub(crate) struct Sweep {
    /// Every selectable item the region touches; the rest are outside.
    covers: Keys<Cover>,
    hits: KeySet,
    containment: Containment,
    op: SelectOp,
    rows: BTreeSet<ItemKey>,
    /// Whether `rows` is shown as a preview.
    previewing: bool,
    /// `rows` as a selection, made when first asked for after a change.
    shown: OnceCell<Selection<ItemKey>>,
    /// The preview's outlines.
    tint: RefCell<Tint>,
}

/// The outlines of many items by cell of the canvas, with the items each
/// holds; a change records again only the cells whose items changed. A
/// large preview or selection is painted from it, its settled cells as images.
#[derive(Default)]
pub(crate) struct Tint {
    /// World units on a side of a cell.
    size: f64,
    cells: HashMap<[i64; 2], TintCell>,
    /// The cell each item was recorded in, so that one that moves leaves it.
    homes: Keys<[i64; 2]>,
    /// The items whose tint changed since the cells were brought up to
    /// date; `None` when every cell must be worked out again.
    pending: Option<Vec<ItemKey>>,
}

/// The items of one cell and their outlines; `fresh` when recorded at the
/// last change, and likely to change again soon.
struct TintCell {
    keys: Vec<ItemKey>,
    drawing: Arc<Drawing>,
    fresh: bool,
}

/// A large selection's outlines and the items they were recorded for.
#[derive(Default)]
pub(crate) struct SelectionTint {
    rows: BTreeSet<ItemKey>,
    tint: Tint,
    /// The first frame of a selection made other than by a release is
    /// outlined natively, as it costs no more; the cells follow.
    deferred: bool,
}

impl SelectionTint {
    /// Whether the outlines show an item of `layer`.
    pub(crate) fn outlines(&self, layer: LayerId) -> bool {
        let first = (layer, ItemId(0));
        self.rows
            .range(first..)
            .next()
            .is_some_and(|k| k.0 == layer)
    }
    /// Items of `layer` changed within `dirty`, and `bounds` tells where
    /// each now is: only the cells of outlined items there are recorded
    /// again. One that is gone records them all.
    pub(crate) fn changed(
        &mut self,
        layer: LayerId,
        dirty: WorldRect,
        bounds: impl Fn(ItemId) -> Option<WorldRect>,
    ) {
        let Some(pending) = &mut self.tint.pending else {
            return;
        };
        let keys = self
            .rows
            .range((layer, ItemId(0))..=(layer, ItemId(u64::MAX)));
        for key in keys {
            match bounds(key.1) {
                Some(at) if at.intersects(&dirty) => pending.push(*key),
                Some(_) => {}
                None => return *self = Self::default(),
            }
        }
    }
}

impl Tint {
    /// Brings the cells up to `shown`: those of the items whose tint
    /// changed, or all; each drawing with whether it was recorded at the last change.
    fn update(&mut self, cx: &CanvasState, shown: &BTreeSet<ItemKey>) -> Vec<(Arc<Drawing>, bool)> {
        // Cells keep their size within a zoom octave, so that a zoom
        // records them again only on crossing one, not each frame.
        let size = CELL * cx.units_per_pixel().log2().ceil().exp2();
        let cell_of = |key: ItemKey| {
            let at = (cx.item_bounds(key)?.center() / size).floor();
            Some([at.x as i64, at.y as i64])
        };
        let record = |keys: &[ItemKey]| {
            let decorations = DecorationCx {
                selected: cx.selection_frames(keys, shown, size / CELL),
                ..DecorationCx::default()
            };
            let mut painter = Painter::new();
            cx.decorations.paint(&decorations, &mut painter);
            Arc::new(painter.finish())
        };
        match self.pending.as_mut() {
            // An item gone from its layer leaves no trace of its cell: all again.
            Some(keys) if self.size == size && keys.iter().all(|k| cell_of(*k).is_some()) => {
                if !keys.is_empty() {
                    // Only the cells of items whose tint changed are recorded again.
                    self.cells.values_mut().for_each(|c| c.fresh = false);
                    let mut touched = HashSet::new();
                    // Each unit's anchor, found once for all its members.
                    let mut anchors: Keys<Option<ItemKey>> = Keys::default();
                    let linked = cx.linked();
                    for key in keys.drain(..) {
                        let Some(at) = cell_of(key) else {
                            continue;
                        };
                        if let Some(home) = self.homes.insert(key, at).filter(|home| *home != at)
                            && let Some(left) = self.cells.get_mut(&home)
                        {
                            left.keys.retain(|k| *k != key);
                            touched.insert(home);
                        }
                        let cell = self.cells.entry(at).or_insert_with(|| TintCell {
                            keys: Vec::new(),
                            drawing: Arc::default(),
                            fresh: true,
                        });
                        cell.keys.retain(|k| *k != key);
                        if shown.contains(&key) {
                            // In order, as a cell recorded from scratch holds them.
                            let at = cell.keys.partition_point(|k| *k < key);
                            cell.keys.insert(at, key);
                        } else {
                            self.homes.remove(&key);
                        }
                        touched.insert(at);
                        // The unit frame lives on its least shown member, so its cell records again too.
                        let anchor = match anchors.get(&key) {
                            Some(anchor) => *anchor,
                            None => {
                                let (members, shared) = cx.shared_unit(key, &linked);
                                let anchor = members
                                    .iter()
                                    .filter(|member| shown.contains(member))
                                    .min()
                                    .copied();
                                if shared {
                                    // Shown or not: a deselected member would ask again.
                                    anchors.extend(members.into_iter().map(|m| (m, anchor)));
                                }
                                anchor
                            }
                        };
                        if let Some(anchor) = anchor.filter(|anchor| *anchor != key)
                            && let Some(at) = cell_of(anchor)
                        {
                            touched.insert(at);
                        }
                    }
                    for at in touched {
                        let Some(cell) = self.cells.get_mut(&at) else {
                            continue;
                        };
                        if cell.keys.is_empty() {
                            self.cells.remove(&at);
                        } else {
                            (cell.drawing, cell.fresh) = (record(&cell.keys), true);
                        }
                    }
                }
            }
            _ => {
                let mut wanted: HashMap<[i64; 2], Vec<ItemKey>> = HashMap::new();
                self.homes.clear();
                for key in shown {
                    if let Some(at) = cell_of(*key) {
                        wanted.entry(at).or_default().push(*key);
                        self.homes.insert(*key, at);
                    }
                }
                self.size = size;
                self.cells = wanted
                    .into_iter()
                    .map(|(at, keys)| {
                        let drawing = record(&keys);
                        (
                            at,
                            TintCell {
                                keys,
                                drawing,
                                fresh: true,
                            },
                        )
                    })
                    .collect();
                self.pending = Some(Vec::new());
            }
        }
        self.cells
            .values()
            .map(|c| (c.drawing.clone(), c.fresh))
            .collect()
    }
    /// Marks every cell settled.
    fn settle(&mut self) {
        self.cells.values_mut().for_each(|c| c.fresh = false);
    }
}

/// Logical pixels on a side of a preview cell.
const CELL: f64 = 64.;
/// Up to this many items a preview is painted natively each frame; beyond,
/// each cell is rasterised once per change, so frames only place images.
pub(crate) const MOST_NATIVE: usize = 256;

/// Whether `key` is selected after `op` with it hit or not.
fn row(op: SelectOp, selected: bool, hit: bool) -> bool {
    match op {
        SelectOp::Replace => hit,
        SelectOp::Add => selected || hit,
        SelectOp::Toggle => selected != hit,
        SelectOp::Remove => selected && !hit,
    }
}

/// Where a region may have changed: a world rectangle, or a closed polygon.
#[derive(Clone, Copy)]
enum Area<'a> {
    Rect(WorldRect),
    Near(&'a [DVec2]),
}

fn resolved(containment: Containment) -> Containment {
    match containment {
        Containment::Touching => Containment::Touching,
        _ => Containment::Inside,
    }
}

impl CanvasState {
    /// Whether selection may take an item: its layer is visible, pickable
    /// and unlocked, the item is not hidden, and the [`ItemFilter`] allows it.
    pub fn is_selectable(&self, key: ItemKey) -> bool {
        self.is_editable(key)
            && !self.layer(key.0).is_some_and(|e| e.layer.is_hidden(key.1))
            && self.item_filter.selectable(key)
    }
    /// The selectable items that go with `key`, itself first.
    pub fn unit(&self, key: ItemKey) -> Vec<ItemKey> {
        let mut out = vec![key];
        self.item_filter.unit(key, &mut out);
        if let Some(&(parent, ..)) = self.links.iter().find(|l| l.0 == key || l.1 == key) {
            out.push(parent);
            out.extend(self.links.iter().filter(|l| l.0 == parent).map(|l| l.1));
        }
        let mut seen = HashSet::new();
        out.retain(|k| seen.insert(*k) && self.is_selectable(*k));
        out
    }
    /// The items in a link, for [`Self::shared_unit`].
    pub(crate) fn linked(&self) -> KeySet {
        self.links.iter().flat_map(|l| [l.0, l.1]).collect()
    }
    /// The unit of `key`, and whether it is also the unit of each member, so one lookup
    /// serves them all: true of the filter's groups, not once a link joins in, as a chain
    /// of links gives its middle item a unit of its own.
    pub(crate) fn shared_unit(&self, key: ItemKey, linked: &KeySet) -> (Vec<ItemKey>, bool) {
        let unit = self.unit(key);
        let shared = unit.first() == Some(&key) && !unit.iter().any(|m| linked.contains(m));
        (unit, shared)
    }
    /// The selectable items a closed outline of world points selects by
    /// what they draw, stroke included, not by their bounds: `Touching`
    /// takes what it touches, otherwise only what lies wholly inside. A
    /// unit is taken whole when every member is inside, or, touching, any is.
    pub fn region_path(&self, points: &[DVec2], containment: Containment) -> Vec<ItemKey> {
        let region = SelectRegion::new(points.to_vec(), self.units_per_pixel());
        let mut found = Vec::new();
        self.collect(&region, Area::Rect(region.bounds()), &mut found);
        found.retain(|(_, cover)| *cover != Cover::Outside);
        let containment = resolved(containment);
        // Units need every member's cover; items on their own need only theirs.
        let mut covers: Option<Keys<Cover>> = None;
        let mut hits = Vec::new();
        let mut members = Vec::new();
        for &(key, cover) in &found {
            members.clear();
            self.item_filter.unit(key, &mut members);
            if members.iter().all(|m| *m == key) {
                if cover.selects(containment) {
                    hits.push(key);
                }
                continue;
            }
            let covers = covers.get_or_insert_with(|| found.iter().copied().collect());
            if self.unit_hit(key, covers, containment, &mut members) {
                hits.extend(members.iter().copied());
            }
        }
        hits.sort_unstable();
        hits.dedup();
        hits
    }
    /// Starts or moves a box or lasso drag. Only items that what they draw
    /// brings within `changed`, the world areas where `region` differs from
    /// the last call's, are tested again; the first call tests the whole region.
    /// With `preview` the selection a release would leave is kept as
    /// [`Self::preview`], announced by [`CanvasEvent::PreviewChanged`].
    pub fn sweep(
        &mut self,
        region: &SelectRegion,
        changed: &[WorldRect],
        containment: Containment,
        op: SelectOp,
        preview: bool,
    ) {
        self.sweep_near(region, changed, None, containment, op, preview);
    }
    /// [`Self::sweep`], where with `near` the region changed only within
    /// that closed polygon, such as the triangle a new lasso vertex adds.
    pub(crate) fn sweep_near(
        &mut self,
        region: &SelectRegion,
        changed: &[WorldRect],
        near: Option<&[DVec2]>,
        containment: Containment,
        op: SelectOp,
        preview: bool,
    ) {
        let containment = resolved(containment);
        let (mut sweep, changed, near) = match self.sweep.take() {
            Some(sweep) => (sweep, changed.to_vec(), near),
            None => {
                let rows = match op {
                    SelectOp::Replace => BTreeSet::new(),
                    _ => self.selection.rows().clone(),
                };
                let sweep = Sweep {
                    covers: Keys::default(),
                    hits: KeySet::default(),
                    containment,
                    op,
                    rows,
                    previewing: false,
                    shown: OnceCell::new(),
                    tint: RefCell::default(),
                };
                (sweep, vec![region.bounds()], None)
            }
        };
        let mut touched = Vec::new();
        match near {
            Some(near) => self.gather(region, Area::Near(near), &mut sweep.covers, &mut touched),
            None => {
                for area in changed {
                    let area = Area::Rect(area);
                    self.gather(region, area, &mut sweep.covers, &mut touched);
                }
            }
        }
        if sweep.containment != containment {
            // What the region crosses, and units partly inside, are selected
            // by one rule and not the other.
            touched.extend(sweep.covers.keys().copied());
            sweep.containment = containment;
        }
        let mut flipped = Vec::new();
        let mut members = Vec::new();
        for key in touched {
            let hit = self.unit_hit(key, &sweep.covers, containment, &mut members);
            for &member in &members {
                if hit == sweep.hits.contains(&member) {
                    continue;
                }
                if hit {
                    sweep.hits.insert(member);
                } else {
                    sweep.hits.remove(&member);
                }
                let changed = if row(sweep.op, self.selection.contains(member), hit) {
                    sweep.rows.insert(member)
                } else {
                    sweep.rows.remove(&member)
                };
                if changed {
                    flipped.push(member);
                }
            }
        }
        let announce = preview && (!flipped.is_empty() || !sweep.previewing);
        if announce {
            sweep.previewing = true;
            sweep.shown.take();
            if let Some(pending) = &mut sweep.tint.get_mut().pending {
                pending.append(&mut flipped);
            }
        }
        self.sweep = Some(sweep);
        if announce {
            self.emit(CanvasEvent::PreviewChanged);
        }
    }
    /// Ends a drag, returning the items its release takes, or `None`
    /// when none was under way.
    pub fn end_sweep(&mut self) -> Option<Vec<ItemKey>> {
        let sweep = self.sweep.take()?;
        if sweep.previewing {
            self.emit(CanvasEvent::PreviewChanged);
            // A release selects what the preview showed: its outlines, most
            // of them already images, show the selection at once.
            let mut tint = sweep.tint.into_inner();
            tint.settle();
            *self.selection_tint.get_mut() = SelectionTint {
                rows: sweep.rows,
                tint,
                deferred: true,
            };
        }
        let mut hits: Vec<ItemKey> = sweep.hits.into_iter().collect();
        hits.sort_unstable();
        Some(hits)
    }
    /// The selection a box or lasso drag would leave if released now, while
    /// one with a preview is under way; the canvas tints it instead of the
    /// selection, without handles.
    pub fn preview(&self) -> Option<&Selection<ItemKey>> {
        let sweep = self.sweep.as_ref().filter(|s| s.previewing)?;
        Some(sweep.shown.get_or_init(|| {
            let mut shown = Selection::default();
            shown.set(sweep.rows.clone());
            shown
        }))
    }
    /// What [`Self::preview`] holds, without making it a selection.
    pub(crate) fn preview_rows(&self) -> Option<&BTreeSet<ItemKey>> {
        let sweep = self.sweep.as_ref().filter(|s| s.previewing)?;
        Some(&sweep.rows)
    }
    /// The decorations of the preview, one drawing per cell of the canvas,
    /// recorded again only where its items changed; each with whether it
    /// was recorded at the last change.
    pub(crate) fn preview_drawings(&self) -> Option<Vec<(Arc<Drawing>, bool)>> {
        let sweep = self.sweep.as_ref()?;
        let shown = self.preview_rows()?;
        Some(sweep.tint.borrow_mut().update(self, shown))
    }
    /// The outlines of a selection of more than [`MOST_NATIVE`] items, as
    /// [`Self::preview_drawings`]; `None` for a smaller one or during a
    /// preview, which [`Self::decoration_cx`] outlines.
    pub(crate) fn selection_drawings(&self) -> Option<Vec<(Arc<Drawing>, bool)>> {
        let mut cache = self.selection_tint.borrow_mut();
        let previewing = self.sweep.as_ref().is_some_and(|s| s.previewing);
        if previewing || self.selection.len() <= MOST_NATIVE {
            *cache = SelectionTint::default();
            return None;
        }
        if !std::mem::replace(&mut cache.deferred, true) {
            return None;
        }
        // Items that paint their own state, or are lifted, have no outline.
        let edited = self.editing.as_ref().map(|e| e.lifted.key);
        let rows = self.selection.rows();
        let apart: Vec<ItemKey> = (self.stateful.iter().map(|(l, _)| l.key))
            .chain(self.lifted.iter().map(|l| l.key))
            .chain(edited)
            .filter(|k| rows.contains(k))
            .collect();
        let filtered;
        let shown = if apart.is_empty() {
            rows
        } else {
            filtered = rows
                .iter()
                .filter(|k| !apart.contains(k))
                .copied()
                .collect();
            &filtered
        };
        let SelectionTint {
            rows: was, tint, ..
        } = &mut *cache;
        if was != shown {
            if let Some(pending) = &mut tint.pending {
                pending.extend(was.symmetric_difference(shown).copied());
            }
            *was = shown.clone();
        } else if tint.pending.as_ref().is_some_and(Vec::is_empty) {
            tint.settle();
        }
        Some(tint.update(self, shown))
    }
    /// Whether the selection's outlines came from [`Self::selection_drawings`] this frame.
    pub(crate) fn tints_selection(&self) -> bool {
        self.selection_tint.borrow().tint.pending.is_some()
    }

    /// Tests the selectable items that may meet `area` against `region`,
    /// recording changes in `covers` and the keys changed in `touched`.
    fn gather(
        &self,
        region: &SelectRegion,
        area: Area,
        covers: &mut Keys<Cover>,
        touched: &mut Vec<ItemKey>,
    ) {
        let mut found = Vec::new();
        self.collect(region, area, &mut found);
        for (key, cover) in found {
            let old = covers.get(&key).copied().unwrap_or(Cover::Outside);
            if old == cover {
                continue;
            }
            if cover == Cover::Outside {
                covers.remove(&key);
            } else {
                covers.insert(key, cover);
            }
            touched.push(key);
        }
    }
    /// How `region` covers each selectable item that what it draws may
    /// bring within `area`.
    fn collect(&self, region: &SelectRegion, area: Area, out: &mut Vec<(ItemKey, Cover)>) {
        let mut found = Vec::new();
        for entry in &self.layers {
            if !(entry.props.visible && entry.props.pickable && !entry.props.locked) {
                continue;
            }
            found.clear();
            match area {
                Area::Rect(rect) => entry.layer.cover_items(region, rect, &mut found),
                Area::Near(near) => entry.layer.cover_items_near(region, near, &mut found),
            }
            let keyed = found.iter().map(|(id, cover)| ((entry.id, *id), *cover));
            out.extend(keyed.filter(|(key, _)| self.item_filter.selectable(*key)));
        }
    }
    /// Whether the unit of `key`, left in `members`, is selected by `containment`.
    fn unit_hit(
        &self,
        key: ItemKey,
        covers: &Keys<Cover>,
        containment: Containment,
        members: &mut Vec<ItemKey>,
    ) -> bool {
        members.clear();
        members.push(key);
        self.item_filter.unit(key, members);
        if members.len() > 1 {
            members.sort_unstable();
            members.dedup();
            members.retain(|k| self.is_selectable(*k));
        }
        let cover = |k: &ItemKey| covers.get(k).copied().unwrap_or(Cover::Outside);
        match containment {
            Containment::Touching => members.iter().any(|k| cover(k) != Cover::Outside),
            _ => !members.is_empty() && members.iter().all(|k| cover(k) == Cover::Inside),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::EditKind;
    use crate::item::{Item, ItemId, PaintCx, Part, Polyline, Proposal, Rect};
    use crate::layer::{ItemLayer, LayerId, LayerProps, Placement};
    use crate::paint::{Length, ShapeStyle, Stroke, Token};
    use crate::tools::{PanTool, SelectTool};
    use glam::DAffine2;
    use graphite_ui_view::{Button, Modifiers, Tool, ToolEvent, View2d, ViewInput};
    use std::f64::consts::TAU;

    const LAYER: LayerId = LayerId(0);

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> WorldRect {
        WorldRect::new(DVec2::new(x0, y0), DVec2::new(x1, y1))
    }
    fn filled(r: WorldRect) -> Arc<dyn Item> {
        Arc::new(Rect::new(r, ShapeStyle::filled(Token::Accent)))
    }
    fn stroked(r: WorldRect, width: f64) -> Arc<dyn Item> {
        let stroke = Stroke::new(Token::Text, Length::World(width));
        Arc::new(Rect::new(r, ShapeStyle::stroked(stroke)))
    }
    fn line(points: &[(f64, f64)]) -> Arc<dyn Item> {
        let points = points.iter().map(|(x, y)| DVec2::new(*x, *y)).collect();
        Arc::new(Polyline::new(points, Stroke::hairline(Token::Text)))
    }
    fn state(items: Vec<(u64, Arc<dyn Item>, Placement)>) -> CanvasState {
        let layer = ItemLayer::from_items(items.into_iter().map(|(id, i, p)| (ItemId(id), i, p)));
        // One world unit a pixel, the world origin at the top left.
        let view = View2d {
            center: DVec2::splat(100.),
            ..View2d::default()
        };
        CanvasState::default()
            .with_layer(LAYER, LayerProps::new("items"), layer)
            .with_view(view, DVec2::splat(200.))
    }
    fn ids(keys: &[ItemKey]) -> Vec<u64> {
        keys.iter().map(|k| k.1.0).collect()
    }
    fn points(list: &[(f64, f64)]) -> Vec<DVec2> {
        list.iter().map(|(x, y)| DVec2::new(*x, *y)).collect()
    }

    #[test]
    fn ui_sh_109_110_112_regions_select_by_drawn_geometry() {
        let at = Placement::default;
        // A bar turned 45 degrees off the box's corner: its bounds overlap the box, it does not.
        let turned = Placement::transform(DAffine2::from_angle_translation(
            -std::f64::consts::FRAC_PI_4,
            DVec2::splat(53.),
        ));
        let items = vec![
            (1, filled(rect(8., 8., 16., 16.)), at()),
            (2, filled(rect(45., 10., 60., 20.)), at()),
            (3, filled(rect(70., 10., 80., 20.)), at()),
            (4, filled(rect(-10., -1., 10., 1.)), turned),
            (5, stroked(rect(-20., -20., 70., 70.), 1.), at()),
            (6, line(&[(5., 30.), (25., 30.)]), at()),
            (7, stroked(rect(51., 20., 58., 28.), 4.), at()),
            (8, stroked(rect(2., 40., 10., 48.), 6.), at()),
            // In the U's notch, and across it.
            (9, filled(rect(22., 30., 28., 40.)), at()),
            (10, line(&[(10., 35.), (40., 35.)]), at()),
            // In the bowtie's left lobe, and in the gap above its waist.
            (11, filled(rect(3., 20., 6., 30.)), at()),
            (12, filled(rect(22., 2., 28., 6.)), at()),
            // A stroke 80 wide, reaching 40 left of its outline into every region.
            (13, stroked(rect(80., 5., 90., 15.), 80.), at()),
            // Outside, its left edge on the square's right edge.
            (14, filled(rect(50., 20., 60., 30.)), at()),
        ];
        let cx = state(items);
        let square = points(&[(0., 0.), (50., 0.), (50., 50.), (0., 50.)]);
        let u = points(&[
            (0., 0.),
            (50., 0.),
            (50., 50.),
            (30., 50.),
            (30., 15.),
            (20., 15.),
            (20., 50.),
            (0., 50.),
        ]);
        let bowtie = points(&[(0., 0.), (50., 50.), (50., 0.), (0., 50.)]);
        let flat = points(&[(0., 30.), (50., 30.), (50., 30.), (0., 30.)]);
        // (region, containment, selected): inside, straddling, outside,
        // turned, an unfilled interior, zero area, stroke width included, on the edge.
        let cases: [(&str, &[DVec2], Containment, Vec<u64>); 8] = [
            (
                "window",
                &square,
                Containment::Inside,
                vec![1, 6, 9, 10, 11, 12],
            ),
            (
                "crossing",
                &square,
                Containment::Touching,
                vec![1, 2, 6, 7, 8, 9, 10, 11, 12, 13, 14],
            ),
            ("concave window", &u, Containment::Inside, vec![1, 11, 12]),
            (
                "concave crossing",
                &u,
                Containment::Touching,
                vec![1, 2, 6, 7, 8, 10, 11, 12, 13, 14],
            ),
            ("bowtie window", &bowtie, Containment::Inside, vec![11]),
            (
                "bowtie crossing",
                &bowtie,
                Containment::Touching,
                vec![1, 2, 6, 7, 8, 10, 11, 13, 14],
            ),
            ("zero-area window", &flat, Containment::Inside, vec![]),
            (
                "zero-area crossing",
                &flat,
                Containment::Touching,
                vec![6, 9, 11, 13, 14],
            ),
        ];
        for (name, region, containment, expected) in cases {
            assert_eq!(
                ids(&cx.region_path(region, containment)),
                expected,
                "{name}"
            );
        }
    }

    #[derive(Clone)]
    struct Groups(Vec<Vec<ItemKey>>, ItemKey);

    impl ItemFilter for Groups {
        fn selectable(&self, key: ItemKey) -> bool {
            key != self.1
        }
        fn unit(&self, key: ItemKey, out: &mut Vec<ItemKey>) {
            if let Some(group) = self.0.iter().find(|g| g.contains(&key)) {
                out.extend(group);
            }
        }
    }

    #[test]
    fn ui_sh_114_115_groups_are_units_and_unselectable_items_are_skipped() {
        let at = Placement::default;
        let mut cx = state(vec![
            (1, filled(rect(10., 10., 20., 20.)), at()),
            (2, filled(rect(45., 10., 60., 20.)), at()),
            (3, filled(rect(10., 30., 20., 40.)), at()),
            (4, filled(rect(30., 30., 40., 40.)), at()),
        ]);
        let key = |id| (LAYER, ItemId(id));
        cx.item_filter = Box::new(Groups(vec![vec![key(1), key(2)]], key(4)));
        let square = points(&[(0., 0.), (50., 0.), (50., 50.), (0., 50.)]);
        for (containment, expected) in [
            (Containment::Inside, vec![3]),
            (Containment::Touching, vec![1, 2, 3]),
        ] {
            assert_eq!(ids(&cx.region_path(&square, containment)), expected);
        }
        assert_eq!(
            cx.unit(key(2)),
            vec![key(2), key(1)],
            "a click takes the group"
        );
        assert!(
            !cx.select(SelectOp::Replace, &[key(4)]),
            "a locked item is never taken"
        );
    }

    fn input(tool: &mut dyn Tool<crate::state::Space2d>, cx: &mut CanvasState, input: ViewInput) {
        let event = ToolEvent {
            world: input.position().map(|p| cx.to_world(p)),
            input,
            time: 0.,
        };
        tool.event(&event, cx);
    }

    struct Constrained {
        rect: Rect,
        seen: Arc<std::sync::Mutex<(Modifiers, Option<f64>)>>,
        reshaped: Arc<std::sync::Mutex<Option<WorldRect>>>,
        reject: Option<DVec2>,
    }

    impl Item for Constrained {
        fn bounds(&self) -> WorldRect {
            self.rect.bounds()
        }
        fn paint(&self, painter: &mut crate::drawing::Painter, cx: &crate::item::PaintCx) {
            self.rect.paint(painter, cx)
        }
        fn hit(&self, at: DVec2, tolerance: f64) -> Option<crate::item::Hit> {
            self.rect.hit(at, tolerance)
        }
        fn handles(&self) -> Vec<crate::item::Handle> {
            self.rect.handles()
        }
        fn with_handle(
            &self,
            part: Part,
            to: DVec2,
            modifiers: Modifiers,
            speed: Option<f64>,
        ) -> Option<Arc<dyn Item>> {
            let made: Option<Arc<dyn Item>> = if self.reject == Some(to) {
                None
            } else if part != Part(3) {
                self.rect.with_handle(part, to, modifiers, speed)
            } else if modifiers.alt {
                let centre = self.rect.rect.center();
                let rect = WorldRect::new(centre * 2. - to, to);
                Some(Arc::new(Rect::new(rect, self.rect.style.clone())))
            } else {
                self.rect.with_handle(part, to, modifiers, speed)
            };
            *self.reshaped.lock().unwrap() = made.as_ref().map(|item| item.bounds());
            made
        }
        fn constrain(&self, proposal: Proposal) -> Proposal {
            *self.seen.lock().unwrap() = (proposal.modifiers(), proposal.speed());
            match proposal {
                Proposal::Move {
                    by,
                    modifiers,
                    speed,
                } if modifiers.shift => {
                    let locked = if by.x.abs() >= by.y.abs() {
                        DVec2::new(by.x, 0.)
                    } else {
                        DVec2::new(0., by.y)
                    };
                    Proposal::move_by(locked, modifiers, speed)
                }
                Proposal::Handle {
                    part,
                    to,
                    modifiers,
                    speed,
                } if modifiers.shift && !modifiers.alt => {
                    let (min, size) = (self.rect.rect.min, self.rect.rect.size());
                    let ratio = ((to.x - min.x) / size.x).max((to.y - min.y) / size.y);
                    Proposal::handle(part, min + size * ratio, modifiers, speed)
                }
                other => other,
            }
        }
    }

    #[test]
    fn modifiers_held_during_a_drag_reach_constrain() {
        let setup = |reject: Option<DVec2>| {
            let seen = Arc::new(std::sync::Mutex::new((Modifiers::NONE, None)));
            let reshaped = Arc::new(std::sync::Mutex::new(None));
            let item: Arc<dyn Item> = Arc::new(Constrained {
                rect: Rect::new(rect(10., 10., 20., 30.), ShapeStyle::filled(Token::Accent)),
                seen: seen.clone(),
                reshaped: reshaped.clone(),
                reject,
            });
            let mut cx = state(vec![(1, item, Placement::default())]);
            cx.snap_enabled = false;
            (cx, seen, reshaped)
        };
        let press = |tool: &mut SelectTool, cx: &mut CanvasState, at: DVec2, modifiers| {
            input(
                tool,
                cx,
                ViewInput::Down {
                    button: Button::Left,
                    position: at,
                    modifiers,
                    clicks: 1,
                },
            );
        };
        let drag = |tool: &mut SelectTool, cx: &mut CanvasState, to: DVec2, modifiers| {
            input(
                tool,
                cx,
                ViewInput::Move {
                    position: to,
                    modifiers,
                },
            );
            input(
                tool,
                cx,
                ViewInput::Up {
                    button: Button::Left,
                    position: to,
                    modifiers,
                },
            );
        };
        // (name, start on the body or its corner, drag to, modifiers held,
        // edit asked for, bounds the preview reshaped to)
        for (name, start, to, modifiers, expected, bounds) in [
            (
                "shift locks a body move to its dominant axis",
                DVec2::new(15., 15.),
                DVec2::new(23., 18.),
                Modifiers::SHIFT,
                EditKind::Move(DVec2::new(8., 0.)),
                None,
            ),
            (
                "shift keeps a corner drag's aspect",
                DVec2::new(20., 30.),
                DVec2::new(30., 30.),
                Modifiers::SHIFT,
                EditKind::Handle {
                    part: Part(3),
                    to: DVec2::new(30., 50.),
                    modifiers: Modifiers::SHIFT,
                    speed: None,
                },
                Some(rect(10., 10., 30., 50.)),
            ),
            (
                "a corner drag keeps its anchor without alt",
                DVec2::new(20., 30.),
                DVec2::new(25., 35.),
                Modifiers::NONE,
                EditKind::Handle {
                    part: Part(3),
                    to: DVec2::new(25., 35.),
                    modifiers: Modifiers::NONE,
                    speed: None,
                },
                Some(rect(10., 10., 25., 35.)),
            ),
            (
                "alt reaches a corner drag about its centre",
                DVec2::new(20., 30.),
                DVec2::new(25., 35.),
                Modifiers::ALT,
                EditKind::Handle {
                    part: Part(3),
                    to: DVec2::new(25., 35.),
                    modifiers: Modifiers::ALT,
                    speed: None,
                },
                Some(rect(5., 5., 25., 35.)),
            ),
        ] {
            let (mut cx, seen, reshaped) = setup(None);
            let mut tool = SelectTool::new();
            if start.y > 20. {
                press(&mut tool, &mut cx, DVec2::new(15., 15.), Modifiers::NONE);
                drag(&mut tool, &mut cx, DVec2::new(15., 15.), Modifiers::NONE);
            }
            press(&mut tool, &mut cx, start, Modifiers::NONE);
            drag(&mut tool, &mut cx, to, modifiers);
            let (seen_modifiers, seen_speed) = *seen.lock().unwrap();
            assert_eq!(seen_modifiers, modifiers, "{name}: constrain saw them");
            assert!(seen_speed.is_some(), "{name}: constrain saw a speed");
            assert_eq!(*reshaped.lock().unwrap(), bounds, "{name}: preview");
            assert_eq!(cx.requests.len(), 1, "{name}");
            let actual = match cx.requests[0].kind.clone() {
                EditKind::Handle {
                    part,
                    to,
                    modifiers,
                    speed,
                } => {
                    assert_eq!(
                        speed, seen_speed,
                        "{name}: release reuses the preview speed"
                    );
                    EditKind::Handle {
                        part,
                        to,
                        modifiers,
                        speed: None,
                    }
                }
                other => other,
            };
            assert_eq!(actual, expected, "{name}");
        }
        let (mut cx, seen, _reshaped) = setup(Some(DVec2::new(30., 35.)));
        let mut tool = SelectTool::new();
        press(&mut tool, &mut cx, DVec2::new(15., 15.), Modifiers::NONE);
        drag(&mut tool, &mut cx, DVec2::new(15., 15.), Modifiers::NONE);
        press(&mut tool, &mut cx, DVec2::new(20., 30.), Modifiers::NONE);
        let move_to = |tool: &mut SelectTool, cx: &mut CanvasState, to: DVec2| {
            input(
                tool,
                cx,
                ViewInput::Move {
                    position: to,
                    modifiers: Modifiers::NONE,
                },
            );
        };
        move_to(&mut tool, &mut cx, DVec2::new(25., 35.));
        let preview_speed = seen.lock().unwrap().1;
        std::thread::sleep(std::time::Duration::from_millis(10));
        move_to(&mut tool, &mut cx, DVec2::new(30., 35.));
        let rejected_speed = seen.lock().unwrap().1;
        assert!(preview_speed.is_some(), "the preview saw a speed");
        assert_ne!(
            preview_speed, rejected_speed,
            "the rejected move ran at another speed"
        );
        input(
            &mut tool,
            &mut cx,
            ViewInput::Up {
                button: Button::Left,
                position: DVec2::new(30., 35.),
                modifiers: Modifiers::NONE,
            },
        );
        assert_eq!(cx.requests.len(), 1);
        assert_eq!(
            cx.requests[0].kind,
            EditKind::Handle {
                part: Part(3),
                to: DVec2::new(25., 35.),
                modifiers: Modifiers::NONE,
                speed: preview_speed,
            },
            "a rejected move keeps the last preview speed"
        );
    }

    #[test]
    fn ui_sh_111_113_117_122_the_live_preview_is_what_a_release_selects() {
        // A grid of filled squares and short lines, some straddling every drag.
        let mut items = Vec::new();
        for i in 0..100u64 {
            let at = DVec2::new((i % 10) as f64 * 18. + 6., (i / 10) as f64 * 18. + 6.);
            let item = if i % 3 == 0 {
                line(&[(at.x, at.y), (at.x + 9., at.y + 7.)])
            } else {
                filled(WorldRect::new(at, at + DVec2::splat(8.)))
            };
            items.push((i, item, Placement::default()));
        }
        let ctrl = Modifiers::SECONDARY;
        let alt = Modifiers::ALT;
        let path = points(&[
            (60., 50.),
            (130., 90.),
            (150., 150.),
            (90., 160.),
            (30., 120.),
            (20., 40.),
            (110., 30.),
        ]);
        // Neighbours in a row go together, so units straddle every drag.
        let pairs = Groups(
            (0..100u64)
                .step_by(2)
                .map(|i| vec![(LAYER, ItemId(i)), (LAYER, ItemId(i + 1))])
                .collect(),
            (LAYER, ItemId(1000)),
        );
        // A star, concave at every inner point; a figure eight, crossing
        // itself; a frame along item edges; a ring of short steps.
        let star: Vec<DVec2> = (1..=20)
            .map(|i| {
                let r = if i % 2 == 0 { 85. } else { 35. };
                DVec2::splat(91.5) + DVec2::from_angle(i as f64 * TAU / 20.) * r
            })
            .collect();
        let eight = points(&[(160., 30.), (160., 160.), (30., 30.), (20., 165.)]);
        let edges = points(&[
            (24., 24.),
            (158., 24.),
            (158., 158.),
            (24., 158.),
            (24., 32.),
        ]);
        let ring: Vec<DVec2> = (1..=60)
            .map(|i| DVec2::splat(95.) + DVec2::from_angle(i as f64 * TAU / 60.) * 88.)
            .collect();
        // (modifiers, lasso, cancelled, grouped, turned view, panned mid-drag, path)
        let cases = [
            (
                Modifiers::NONE,
                false,
                false,
                false,
                false,
                false,
                &path[..],
            ),
            (
                Modifiers::SHIFT,
                false,
                false,
                false,
                false,
                false,
                &path[..],
            ),
            (ctrl, false, false, false, false, false, &path[..]),
            (alt, true, false, false, false, false, &path[..]),
            (alt.and(ctrl), true, false, false, false, false, &path[..]),
            (Modifiers::NONE, false, true, false, false, false, &path[..]),
            (Modifiers::NONE, false, false, true, false, false, &path[..]),
            (alt, true, false, true, false, false, &path[..]),
            (Modifiers::NONE, false, false, false, true, false, &path[..]),
            (alt, true, false, false, true, false, &path[..]),
            (Modifiers::NONE, false, false, false, false, true, &path[..]),
            (alt, true, false, false, false, true, &path[..]),
            (alt, true, false, false, false, false, &star[..]),
            (alt.and(ctrl), true, false, false, false, false, &eight[..]),
            (alt, true, false, false, false, false, &edges[..]),
            (
                Modifiers::NONE,
                false,
                false,
                false,
                false,
                false,
                &edges[..],
            ),
            (alt, true, false, true, false, false, &ring[..]),
            (alt, true, false, false, true, false, &ring[..]),
        ];
        for (modifiers, lasso, cancelled, grouped, turned, panned, path) in cases {
            let mut cx = state(items.clone());
            if grouped {
                cx.item_filter = Box::new(Groups(pairs.0.clone(), pairs.1));
            }
            if turned {
                cx.view.rotation = 0.4;
            }
            cx.pick_policy = Box::new(graphite_ui_view::NearestPick { radius: 1. });
            let before: Vec<ItemKey> = (40..60).map(|i| (LAYER, ItemId(i))).collect();
            cx.select(SelectOp::Replace, &before);
            let mut tool = SelectTool::new().lasso(alt).preview(true);
            let start = DVec2::new(91.5, 91.5);
            input(
                &mut tool,
                &mut cx,
                ViewInput::Down {
                    button: Button::Left,
                    position: start,
                    modifiers,
                    clicks: 1,
                },
            );
            // The outline stays put in the world when the view moves.
            let mut outline = vec![cx.to_world(start)];
            let name = format!(
                "{modifiers:?} lasso {lasso} grouped {grouped} turned {turned} panned {panned} path {}",
                path.len()
            );
            for &position in path {
                if panned {
                    cx.view.center += DVec2::new(3., -2.);
                }
                input(
                    &mut tool,
                    &mut cx,
                    ViewInput::Move {
                        position,
                        modifiers,
                    },
                );
                outline.push(cx.to_world(position));
                let pressed = cx.to_screen(outline[0]);
                let world = if lasso {
                    outline.clone()
                } else {
                    [
                        pressed,
                        DVec2::new(position.x, pressed.y),
                        position,
                        DVec2::new(pressed.x, position.y),
                    ]
                    .map(|p| cx.to_world(p))
                    .to_vec()
                };
                let containment = if position.x < pressed.x {
                    Containment::Touching
                } else {
                    Containment::Inside
                };
                let hits = cx.region_path(&world, containment);
                let op = cx.selection_policy.op(
                    if lasso {
                        Modifiers::new(modifiers.ctrl, false, modifiers.shift, modifiers.platform)
                    } else {
                        modifiers
                    },
                    &graphite_ui_view::SelectGesture::Click,
                );
                let mut expected = cx.selection().clone();
                graphite_ui_view::SelectionOps::apply(&mut expected, op, &hits);
                let shown = cx.preview().expect("a preview while dragging");
                assert_eq!(shown.rows(), expected.rows(), "{name} at {position}");
            }
            let shown = cx.preview().unwrap().rows().clone();
            let events = std::mem::take(&mut cx.events);
            assert!(events.contains(&CanvasEvent::PreviewChanged), "{name}");
            let last = *path.last().unwrap();
            if cancelled {
                tool.cancel(&mut cx);
                let rows: Vec<ItemKey> = cx.selection().rows().iter().copied().collect();
                assert_eq!(rows, before, "Esc leaves the selection");
            } else {
                input(
                    &mut tool,
                    &mut cx,
                    ViewInput::Up {
                        button: Button::Left,
                        position: last,
                        modifiers,
                    },
                );
                assert_eq!(cx.selection().rows(), &shown, "{name}: the release");
            }
            assert!(cx.preview().is_none(), "{name}: no preview after");
        }
    }

    /// A setup no other test has: a selection past [`MOST_NATIVE`].
    #[test]
    fn ui_sh_002_a_large_selection_is_outlined_by_cell_and_a_release_keeps_the_preview_cells() {
        let squares = (0..400u64).map(|i| {
            let at = DVec2::new((i % 20) as f64, (i / 20) as f64) * 10. + 1.;
            (
                i,
                filled(WorldRect::new(at, at + DVec2::splat(8.))),
                Placement::default(),
            )
        });
        let all: Vec<ItemKey> = (0..400).map(|i| (LAYER, ItemId(i))).collect();
        // (items outlined each frame, items outlined by cell, cells fresh)
        let outlined = |cx: &CanvasState| {
            let cells = cx.selection_drawings().unwrap_or_default();
            let by_cell = cells.iter().map(|(d, _)| d.ops.len()).sum::<usize>();
            let fresh = cells.iter().filter(|(_, fresh)| *fresh).count();
            (cx.decoration_cx().selected.len(), by_cell, fresh)
        };
        // (how many selected, then outlined on each of the first three frames)
        let small = (100, 0, 0);
        for (count, frames) in [
            (100, [small, small, small]),
            (400, [(400, 0, 0), (0, 400, 16), (0, 400, 0)]),
        ] {
            let mut cx = state(squares.clone().collect());
            cx.select(SelectOp::Replace, &all[..count]);
            for (frame, expected) in frames.into_iter().enumerate() {
                assert_eq!(outlined(&cx), expected, "{count} selected, frame {frame}");
            }
        }
        // An outlined item that moves records again only the cells it left
        // and entered, and they match cells recorded from scratch.
        let mut cx = state(squares.clone().collect());
        cx.select(SelectOp::Replace, &all);
        for _ in 0..3 {
            outlined(&cx);
        }
        let moved = WorldRect::new(DVec2::new(60., 1.), DVec2::new(68., 9.));
        let layer = cx.layers[0].layer.as_mut() as &mut dyn std::any::Any;
        let items = layer.downcast_mut::<ItemLayer>().expect("an item layer");
        items.insert_placed(ItemId(0), filled(moved), Placement::default());
        let dirty = crate::layer::CanvasLayer::take_dirty(items);
        let crate::layer::Dirty::Region(dirty) = dirty else {
            panic!("a region changed")
        };
        let bounds = |id| cx.layers[0].layer.item_bounds(id);
        cx.selection_tint.borrow_mut().changed(LAYER, dirty, bounds);
        assert_eq!(outlined(&cx), (0, 400, 2), "the cells left and entered");
        let kept = cx.selection_drawings().expect("cells");
        *cx.selection_tint.get_mut() = SelectionTint {
            deferred: true,
            ..SelectionTint::default()
        };
        let fresh = cx.selection_drawings().expect("cells");
        assert!(
            kept.len() == fresh.len()
                && kept.iter().all(|(k, _)| fresh.iter().any(|(f, _)| f == k)),
            "as recorded from scratch"
        );
        // A layer removed under the outlines takes its items' outlines along.
        let other = LayerId(1);
        let more = ItemLayer::from_items(squares.clone().map(|(id, i, p)| (ItemId(id), i, p)));
        let mut cx =
            state(squares.clone().collect()).with_layer(other, LayerProps::new("more"), more);
        let both: Vec<ItemKey> = all[..300].iter().map(|k| (other, k.1)).collect();
        cx.select(SelectOp::Replace, &[&all[..300], &both[..]].concat());
        for expected in [(600, 0, 0), (0, 600, 12)] {
            assert_eq!(outlined(&cx), expected, "two layers selected");
        }
        cx.layers.retain(|l| l.id != other);
        cx.selection.retain(|(layer, _)| *layer != other);
        assert_eq!(outlined(&cx), (0, 300, 12), "a layer removed");
        let mut cx = state(squares.collect());
        cx.pick_policy = Box::new(graphite_ui_view::NearestPick { radius: 0.1 });
        let mut tool = SelectTool::new().preview(true);
        let down = ViewInput::Down {
            button: Button::Left,
            position: DVec2::splat(0.5),
            modifiers: Modifiers::NONE,
            clicks: 1,
        };
        input(&mut tool, &mut cx, down);
        for position in [DVec2::splat(120.), DVec2::splat(199.5)] {
            let moved = ViewInput::Move {
                position,
                modifiers: Modifiers::NONE,
            };
            input(&mut tool, &mut cx, moved);
        }
        let previewed = cx.preview_drawings().expect("a preview");
        let up = ViewInput::Up {
            button: Button::Left,
            position: DVec2::splat(199.5),
            modifiers: Modifiers::NONE,
        };
        input(&mut tool, &mut cx, up);
        assert_eq!(cx.selection().len(), 400);
        let kept = cx.selection_drawings().expect("cells");
        let same = |(a, _): &(Arc<Drawing>, bool), (b, _): &(Arc<Drawing>, bool)| Arc::ptr_eq(a, b);
        assert!(
            kept.len() == previewed.len()
                && kept.iter().all(|k| previewed.iter().any(|p| same(k, p))),
            "the release keeps the preview's cells"
        );
        assert!(
            kept.iter().all(|(_, fresh)| !fresh),
            "settled, so drawn as images"
        );
    }

    struct Frameless(Rect);

    impl Item for Frameless {
        fn bounds(&self) -> WorldRect {
            self.0.bounds()
        }
        fn paint(&self, painter: &mut crate::drawing::Painter, cx: &PaintCx) {
            self.0.paint(painter, cx)
        }
        fn framed(&self) -> bool {
            false
        }
    }

    #[test]
    fn ui_sh_122_the_live_preview_frames_once_round_a_unit_and_skips_frameless_items() {
        let frameless = |r: WorldRect| {
            Arc::new(Frameless(Rect::new(r, ShapeStyle::filled(Token::Accent)))) as Arc<dyn Item>
        };
        let mut cx = state(vec![
            (1, filled(rect(10., 10., 30., 30.)), Placement::default()),
            (2, frameless(rect(40., 10., 60., 30.)), Placement::default()),
            (3, filled(rect(70., 10., 90., 30.)), Placement::default()),
            (4, filled(rect(80., 40., 100., 60.)), Placement::default()),
        ]);
        let key = |id| (LAYER, ItemId(id));
        cx.item_filter = Box::new(Groups(vec![vec![key(3), key(4)]], key(1000)));
        let mut tool = SelectTool::new().preview(true);
        for event in [
            ViewInput::Down {
                button: Button::Left,
                position: DVec2::splat(0.5),
                modifiers: Modifiers::NONE,
                clicks: 1,
            },
            ViewInput::Move {
                position: DVec2::splat(199.5),
                modifiers: Modifiers::NONE,
            },
        ] {
            input(&mut tool, &mut cx, event);
        }
        let mut frames = Vec::new();
        for (drawing, _) in cx.preview_drawings().expect("a preview") {
            for op in &drawing.ops {
                if let crate::drawing::Op::Shape {
                    shape: crate::drawing::Shape::Rect { rect, .. },
                    style,
                    ..
                } = op
                    && style
                        .stroke
                        .as_ref()
                        .is_some_and(|s| s.width == Length::Pixels(1.))
                {
                    frames.push(*rect);
                }
            }
        }
        frames.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
        assert_eq!(
            frames,
            vec![rect(9., 9., 31., 31.), rect(69., 9., 101., 61.)],
            "the solo frame and one round the unit, at 1 px, without handles"
        );
    }

    #[test]
    fn unit_frames_follow_member_edits_regrouping_and_selection() {
        let mut cx = state(vec![
            (1, filled(rect(10., 10., 30., 30.)), Placement::default()),
            (2, filled(rect(100., 10., 120., 30.)), Placement::default()),
            (3, filled(rect(160., 10., 180., 30.)), Placement::default()),
        ]);
        let key = |id| (LAYER, ItemId(id));
        let frames = |drawings: &[(Arc<Drawing>, bool)]| {
            let mut frames: Vec<WorldRect> = drawings
                .iter()
                .flat_map(|(drawing, _)| &drawing.ops)
                .filter_map(|op| match op {
                    crate::drawing::Op::Shape {
                        shape: crate::drawing::Shape::Rect { rect, .. },
                        style,
                        ..
                    } if style
                        .stroke
                        .as_ref()
                        .is_some_and(|s| s.width == Length::Pixels(1.)) =>
                    {
                        Some(*rect)
                    }
                    _ => None,
                })
                .collect();
            frames.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
            frames
        };
        let mut tint = Tint::default();
        // (step, groups, links as (parent, child), shown, whether 2 grows, items changed, frames)
        type Step = (
            &'static str,
            &'static [&'static [u64]],
            &'static [(u64, u64)],
            &'static [u64],
            bool,
            &'static [u64],
            Vec<WorldRect>,
        );
        let steps: [Step; 7] = [
            (
                "one frame round the unit",
                &[&[1, 2]],
                &[],
                &[1, 2],
                false,
                &[],
                vec![rect(9., 9., 121., 31.)],
            ),
            (
                "a lone non-anchor change reframes the anchor cell, with no stale union or solo frame",
                &[&[1, 2]],
                &[],
                &[1, 2],
                true,
                &[2],
                vec![rect(9., 9., 151., 31.)],
            ),
            (
                "ungrouped, each framed alone",
                &[],
                &[],
                &[1, 2],
                false,
                &[1, 2],
                vec![rect(9., 9., 31., 31.), rect(99., 9., 151., 31.)],
            ),
            (
                "regrouped with 3 selected too",
                &[&[1, 2, 3]],
                &[],
                &[1, 2, 3],
                false,
                &[1, 2, 3],
                vec![rect(9., 9., 181., 31.)],
            ),
            (
                "1 deselected, the rest framed from 2",
                &[&[1, 2, 3]],
                &[],
                &[2, 3],
                false,
                &[1],
                vec![rect(99., 9., 181., 31.)],
            ),
            (
                "the unit deselected",
                &[&[1, 2, 3]],
                &[],
                &[],
                false,
                &[2, 3],
                vec![],
            ),
            (
                "chained links: 1 framed with 2, and 2 with 3",
                &[],
                &[(2, 3), (1, 2)],
                &[1, 2, 3],
                false,
                &[1, 2, 3],
                vec![rect(9., 9., 151., 31.), rect(99., 9., 181., 31.)],
            ),
        ];
        for (step, groups, links, shown, grows, changed, expected) in steps {
            let groups = groups
                .iter()
                .map(|g| g.iter().map(|id| key(*id)).collect())
                .collect();
            cx.item_filter = Box::new(Groups(groups, key(1000)));
            cx.links = links
                .iter()
                .map(|(parent, child)| (key(*parent), key(*child), crate::state::Link::Group))
                .collect();
            if grows {
                let layer = cx.layers[0].layer.as_mut() as &mut dyn std::any::Any;
                let items = layer.downcast_mut::<ItemLayer>().expect("an item layer");
                items.insert_placed(
                    ItemId(2),
                    filled(rect(100., 10., 150., 30.)),
                    Placement::default(),
                );
            }
            if let Some(pending) = tint.pending.as_mut() {
                pending.extend(changed.iter().map(|id| key(*id)));
            }
            let shown: BTreeSet<ItemKey> = shown.iter().map(|id| key(*id)).collect();
            assert_eq!(frames(&tint.update(&cx, &shown)), expected, "{step}");
            let keys: Vec<ItemKey> = shown.iter().copied().collect();
            let mut native: Vec<WorldRect> = (cx.selection_frames(&keys, &shown, 1.).into_iter())
                .map(|(_, frame)| frame)
                .collect();
            native.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
            assert_eq!(native, expected, "{step}, drawn natively");
        }
    }

    #[test]
    fn ui_sh_112_118_a_scribbled_lasso_drops_its_fill_not_its_frames() {
        // (name, points: a loop round the grid, or a scribble back and forth)
        let ring: Vec<DVec2> = (0..600)
            .map(|i| DVec2::splat(100.) + DVec2::from_angle(i as f64 * 0.0105) * 80.)
            .collect();
        let scribble: Vec<DVec2> = (0..600)
            .map(|i| DVec2::new(20. + (i as f64 * 37.3) % 160., 20. + (i % 2) as f64 * 160.))
            .collect();
        for (name, path, filled) in [("ring", ring, true), ("scribble", scribble, false)] {
            let mut cx = state(vec![]);
            let mut tool = SelectTool::new().lasso(Modifiers::ALT).preview(true);
            let down = ViewInput::Down {
                button: Button::Left,
                position: path[0],
                modifiers: Modifiers::ALT,
                clicks: 1,
            };
            input(&mut tool, &mut cx, down);
            for &position in &path[1..] {
                let moved = ViewInput::Move {
                    position,
                    modifiers: Modifiers::ALT,
                };
                input(&mut tool, &mut cx, moved);
            }
            let overlay = cx.overlay.as_ref().expect("a lasso outline");
            let fills = overlay.ops.iter().any(
                |op| matches!(op, crate::drawing::Op::Shape { style, .. } if style.fill.is_some()),
            );
            assert_eq!(fills, filled, "{name}");
        }
    }

    #[test]
    fn ui_sh_106_a_pan_click_reports_the_item_and_selects_nothing() {
        let mut cx = state(vec![(
            1,
            filled(rect(10., 10., 20., 20.)),
            Placement::default(),
        )]);
        let none = Modifiers::NONE;
        // (click through, release point, clicked)
        for (through, to, clicked) in [
            (true, (16., 15.), true),
            (true, (40., 40.), false),
            (false, (15., 15.), false),
        ] {
            let mut tool = PanTool::new().click_through(through);
            cx.events.clear();
            let from = DVec2::splat(15.);
            let down = ViewInput::Down {
                button: Button::Left,
                position: from,
                modifiers: none,
                clicks: 1,
            };
            input(&mut tool, &mut cx, down);
            let to = DVec2::new(to.0, to.1);
            input(
                &mut tool,
                &mut cx,
                ViewInput::Move {
                    position: to,
                    modifiers: none,
                },
            );
            let up = ViewInput::Up {
                button: Button::Left,
                position: to,
                modifiers: none,
            };
            input(&mut tool, &mut cx, up);
            let got = cx
                .events
                .iter()
                .any(|e| matches!(e, CanvasEvent::Clicked(_)));
            assert_eq!(got, clicked, "through {through} to {to}");
            assert!(cx.selection().is_empty());
        }
    }
}
