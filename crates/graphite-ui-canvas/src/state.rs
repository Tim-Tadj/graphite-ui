use crate::draw::{Drawn, Join};
use crate::drawing::{Drawing, Painter};
use crate::edit::{DecorationCx, Decorations, EditRequest, HandleSpot, Outlines, frame_rect};
use crate::geom::WorldRect;
use crate::grid::{GridLayer, GridStyle};
use crate::ink::{InkSample, InkSamples};
use crate::item::{
    EditableText, HandleCursor, Item, ItemId, ItemState, PaintCx, Part, box_handles,
};
use crate::layer::{CanvasLayer, LayerId, LayerProps, Placement};
use crate::measure::Measurement;
use crate::plan::LayerEntry;
use crate::segments::{Placed, SegmentHit, snap_placed};
use crate::sweep::{ItemFilter, KeySet, SelectionTint, Sweep};
use glam::{DAffine2, DVec2};
use graphite_ui::Selection;
use graphite_ui::gpui_kit::SharedString;
use graphite_ui_view::RenderBackend;
use graphite_ui_view::{
    Action, Binding, Containment, InputBindings, ModifierPolicy, Modifiers, NearestPick, Nudge,
    Phase, PickCandidate, PickPolicy, SelectOp, SelectionOps, SelectionPolicy, SnapKind, SnapQuery,
    Snapped, Snapping, TriggerKind, View2d, ViewInput, ViewQueries, ViewSpace, nice_step,
};
use std::borrow::Cow;
use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// A finished shape, its item, the layer to add it to and how it joins.
pub(crate) type DrawRequest = (Drawn, Arc<dyn Item>, Option<LayerId>, Join);

/// The canvas's [`ViewSpace`]: tools, controllers and pick policies written
/// for it work on any canvas.
pub struct Space2d;

impl ViewSpace for Space2d {
    type Pose = View2d;
    type Point = DVec2;
    type Pick = Pick;
    type Cx = CanvasState;
}

/// An item under a point: its layer, id and part, and the world point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pick {
    pub layer: LayerId,
    pub item: ItemId,
    pub part: Part,
    pub world: DVec2,
}

impl Pick {
    pub fn key(&self) -> ItemKey {
        (self.layer, self.item)
    }
}

/// An item across layers.
pub type ItemKey = (LayerId, ItemId);

/// How an item goes with the one it is linked to, its parent; see
/// [`CanvasView::link`](crate::CanvasView::link).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Link {
    /// Selected, moved and deleted with its parent, and told through
    /// [`Item::on_linked_change`] when either changes; dragged on its own
    /// it moves alone. A note on a shape.
    Group,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum CanvasEvent {
    Hovered(Option<Pick>),
    Clicked(Pick),
    DoubleClicked(Pick),
    /// A context menu was asked for at a point of the canvas, over an item or not.
    ContextMenu {
        pick: Option<Pick>,
        position: DVec2,
    },
    SelectionChanged,
    /// What a box or lasso drag would select changed: `CanvasState::preview`.
    PreviewChanged,
    ViewChanged(View2d),
    /// The canvas was laid out at a new size in logical pixels, the first
    /// time included: from then on `viewport_size` and fits are real.
    Resized(DVec2),
    /// Enter, or a binding, asked to act on an item.
    Activated(Pick),
    /// The canvas applied an edit to its layers (and history).
    Edited(EditRequest),
    /// An edit for the application to make: duplicates, deletes, and every
    /// edit while `CanvasOptions::apply_edits` is off.
    EditRequested(EditRequest),
    /// The in-place editor committed a changed text; the application edits the item.
    TextEdited {
        item: ItemKey,
        part: Part,
        text: SharedString,
    },
    /// The in-place editor closed, committed or not, after any `TextEdited`;
    /// `empty` when the text it leaves is empty, such as a callout typed
    /// nothing into, which the application then removes.
    TextEditEnded {
        item: ItemKey,
        part: Part,
        empty: bool,
    },
    /// The draw tool finished a shape; `item` is set when the canvas added it.
    Drawn(Drawn),
    /// The armed tool finished what it makes; `item` is set when the canvas
    /// added one. A `ToolMode::Once` tool has returned to the default.
    ToolFinished {
        item: Option<ItemKey>,
    },
    /// A key went down and up again with no pointer button down, under 4
    /// pixels of pointer travel, no other key or modifier and no scroll
    /// between, within half a second: a tap, not a hold or a drag.
    KeyTapped {
        key: Cow<'static, str>,
        modifiers: Modifiers,
    },
    /// The measure tool finished a measurement; `last` is the point placed
    /// last, which `MeasureTool::start_from` starts the next one at.
    Measured {
        measurement: Measurement,
        last: DVec2,
    },
    /// The point tool picked a world point, snapped.
    PointPicked(DVec2),
    /// The ink tool received a pointer sample of the stroke being drawn.
    InkSample(InkSample),
    /// The ink tool's stroke ended; the application adds what it wants.
    InkCommitted(InkSamples),
    /// An action the bindings produced that the canvas does not handle, such
    /// as an application's own.
    Action(Cow<'static, str>),
    /// A press, move or release over the canvas with its world point,
    /// before any tool acts on it; `SheetLayer::sheet_at` maps the point
    /// into a sheet.
    Pointer {
        input: ViewInput,
        world: DVec2,
    },
    /// What rasterises the tiles changed: decided on the first tile, or
    /// moved to the CPU, with the reason.
    BackendChanged(RenderBackend),
}

/// Corrects a proposed view: zoom limits, an extent, locked or stepped rotation.
pub trait ViewConstraint {
    fn constrain(&self, proposed: View2d, size: DVec2) -> View2d;
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ViewLimits {
    pub min_scale: f64,
    pub max_scale: f64,
    /// The view centre is kept inside it.
    pub extent: Option<WorldRect>,
    pub lock_rotation: bool,
    /// Rotation snaps to multiples of this many radians.
    pub rotation_step: Option<f64>,
}

impl Default for ViewLimits {
    fn default() -> Self {
        Self {
            min_scale: 1e-9,
            max_scale: 1e9,
            extent: None,
            lock_rotation: false,
            rotation_step: None,
        }
    }
}

impl ViewLimits {
    pub fn scale(mut self, min: f64, max: f64) -> Self {
        (self.min_scale, self.max_scale) = (min, max);
        self
    }
    pub fn extent(mut self, extent: WorldRect) -> Self {
        self.extent = Some(extent);
        self
    }
    pub fn lock_rotation(mut self, lock: bool) -> Self {
        self.lock_rotation = lock;
        self
    }
    pub fn rotation_step(mut self, radians: f64) -> Self {
        self.rotation_step = Some(radians);
        self
    }
}

impl ViewConstraint for ViewLimits {
    fn constrain(&self, mut view: View2d, _: DVec2) -> View2d {
        view.scale = view.scale.clamp(self.min_scale, self.max_scale);
        if let Some(extent) = self.extent.filter(|e| !e.is_empty()) {
            view.center = view.center.clamp(extent.min, extent.max);
        }
        if self.lock_rotation {
            view.rotation = 0.;
        } else if let Some(step) = self.rotation_step.filter(|s| *s > 0.) {
            view.rotation = (view.rotation / step).round() * step;
        }
        view
    }
}

/// An item drawn natively above the tiles while a gesture edits it.
pub(crate) struct Lifted {
    pub key: ItemKey,
    pub drawing: Arc<Drawing>,
    /// World bounds where it was lifted from.
    pub bounds: WorldRect,
    pub transform: DAffine2,
}

/// The text an editor is open on; its item is drawn natively without it.
pub(crate) struct TextEditing {
    pub text: EditableText,
    pub placement: DAffine2,
    pub lifted: Lifted,
}

/// What tools act on: the layers, the view, the selection, the overlay,
/// snapping and the items a gesture lifts. It is the context of [`Space2d`].
pub struct CanvasState {
    pub(crate) layers: Vec<LayerEntry>,
    pub(crate) view: View2d,
    pub(crate) size: DVec2,
    pub(crate) selection: Selection<ItemKey>,
    pub(crate) overlay: Option<Drawing>,
    pub(crate) events: Vec<CanvasEvent>,
    /// Keys held down, from the input router.
    pub(crate) held: Vec<Cow<'static, str>>,
    pub pick_policy: Box<dyn PickPolicy<Space2d>>,
    pub selection_policy: Box<dyn SelectionPolicy>,
    pub containment: Containment,
    /// Which items selection may take and which go together.
    pub item_filter: Box<dyn ItemFilter>,
    pub(crate) sweep: Option<Sweep>,
    /// The outlines of a large selection, kept from frame to frame.
    pub(crate) selection_tint: RefCell<SelectionTint>,
    pub decorations: Box<dyn Decorations>,
    /// Something tools changed needs a repaint.
    pub(crate) dirty: bool,
    pub(crate) bindings: InputBindings,
    pub(crate) nudge: (Nudge, f64),
    /// Actions tools asked the view to run.
    pub(crate) actions: Vec<Action>,
    pub(crate) requests: Vec<EditRequest>,
    /// Shapes tools finished, each with its item, the layer to add it to
    /// and whether it joins the last one.
    pub(crate) drawn: Vec<DrawRequest>,
    /// The item the canvas added for the last shape drawn.
    pub(crate) last_drawn: Option<ItemKey>,
    /// The active tool finished, with the item it made.
    pub(crate) finished: Option<Option<ItemKey>>,
    /// The line work snapping looks in, a sheet each.
    pub(crate) segments: Vec<Placed>,
    pub(crate) fit_request: Option<WorldRect>,
    pub(crate) lifted: Vec<Lifted>,
    /// Selected or hovered items that paint their own state, drawn above the tiles.
    pub(crate) stateful: Vec<(Lifted, ItemState)>,
    /// Lifted items, sorted per layer, left out of tiles.
    pub(crate) hidden: HashMap<LayerId, Vec<ItemId>>,
    /// World areas whose tiles must be drawn again.
    pub(crate) stale: Vec<WorldRect>,
    /// Prepared on the first query after `prepare_snapping` marks it stale.
    pub(crate) snapping: RefCell<Snapping<Space2d>>,
    pub(crate) snap_stale: Cell<bool>,
    /// Counts changes to items, layers and what is hidden; keys `snap_cache`.
    pub(crate) snap_epoch: u64,
    pub(crate) snap_cache: RefCell<Option<crate::snapping::SnapCache>>,
    /// Snapping is on (`view.toggle_snap`).
    pub snap_enabled: bool,
    /// A key bound to `view.snap_off` is held.
    pub(crate) snap_held: bool,
    pub(crate) snap_anchor: Option<DVec2>,
    pub(crate) snap_choice: crate::snapping::SnapChoice,
    /// Pixels within which a snap holds.
    pub snap_radius: f64,
    /// Drawing and measure tools hold segments horizontal or vertical
    /// where no snap or typed angle holds them (F8).
    pub ortho_lock: bool,
    /// Polar tracking steps in degrees: a segment within three degrees of
    /// a multiple of one is held to it, where no snap holds it.
    pub polar_angles: Vec<f32>,
    /// The readout and typed entry beside the pointer.
    pub(crate) pill: Option<crate::typed::Pill>,
    pub(crate) hover: Option<Pick>,
    pub(crate) pointer: Option<DVec2>,
    pub(crate) cursor: Option<HandleCursor>,
    pub(crate) editing: Option<TextEditing>,
    /// Parent, child and how they go together, both in one layer.
    pub(crate) links: Vec<(ItemKey, ItemKey, Link)>,
}

impl Default for CanvasState {
    fn default() -> Self {
        let snapping = Snapping {
            providers: crate::snapping::default_providers(),
            ..Snapping::default()
        };
        Self {
            layers: Vec::new(),
            view: View2d::default(),
            size: DVec2::ONE,
            selection: Selection::default(),
            overlay: None,
            events: Vec::new(),
            held: Vec::new(),
            pick_policy: Box::new(NearestPick::default()),
            selection_policy: Box::new(ModifierPolicy::default()),
            containment: Containment::Directional,
            item_filter: Box::new(|_: ItemKey| true),
            sweep: None,
            decorations: Box::new(Outlines),
            dirty: false,
            bindings: InputBindings::default(),
            nudge: (Nudge::default(), 10.),
            actions: Vec::new(),
            requests: Vec::new(),
            drawn: Vec::new(),
            last_drawn: None,
            finished: None,
            segments: Vec::new(),
            fit_request: None,
            lifted: Vec::new(),
            stateful: Vec::new(),
            selection_tint: RefCell::default(),
            hidden: HashMap::new(),
            stale: Vec::new(),
            snapping: RefCell::new(snapping),
            snap_stale: Cell::new(true),
            snap_epoch: 0,
            snap_cache: RefCell::default(),
            snap_enabled: true,
            snap_held: false,
            snap_anchor: None,
            snap_choice: Default::default(),
            snap_radius: 8.,
            ortho_lock: false,
            polar_angles: Vec::new(),
            pill: None,
            hover: None,
            pointer: None,
            cursor: None,
            editing: None,
            links: Vec::new(),
        }
    }
}

impl CanvasState {
    pub fn view(&self) -> &View2d {
        &self.view
    }
    /// The canvas size in logical pixels.
    pub fn size(&self) -> DVec2 {
        self.size
    }
    pub fn to_world(&self, screen: DVec2) -> DVec2 {
        self.view.to_world(screen, self.size)
    }
    pub fn to_screen(&self, world: DVec2) -> DVec2 {
        self.view.to_screen(world, self.size)
    }
    pub fn layers(&self) -> &[LayerEntry] {
        &self.layers
    }
    pub fn layer(&self, id: LayerId) -> Option<&LayerEntry> {
        self.layers.iter().find(|l| l.id == id)
    }
    /// A layer as its own type, to change, as a frame hook does; the view
    /// redraws what its changes touch.
    pub fn layer_mut<T: CanvasLayer>(&mut self, id: LayerId) -> Option<&mut T> {
        let entry = self.layers.iter_mut().find(|l| l.id == id)?;
        self.snap_epoch += 1;
        (entry.layer.as_mut() as &mut dyn std::any::Any).downcast_mut()
    }
    /// With `layer` added under `id`: for driving tools without a view,
    /// as tests and benchmarks do.
    pub fn with_layer(mut self, id: LayerId, props: LayerProps, layer: impl CanvasLayer) -> Self {
        self.layers.push(LayerEntry {
            id,
            props,
            layer: Box::new(layer),
        });
        self.snap_epoch += 1;
        self
    }
    /// With the view and the size in logical pixels, as [`Self::with_layer`].
    pub fn with_view(mut self, view: View2d, size: DVec2) -> Self {
        (self.view, self.size) = (view, size);
        self
    }
    pub fn selection(&self) -> &Selection<ItemKey> {
        &self.selection
    }
    pub fn is_held(&self, key: &str) -> bool {
        self.held.iter().any(|k| k == key)
    }
    /// The item under a point of the canvas, by the pick policy.
    pub fn pick(&self, screen: DVec2) -> Option<Pick> {
        let candidates = self.candidates(screen);
        self.pick_policy.choose(&candidates).map(|c| c.pick)
    }
    /// Every item under a point of the canvas, topmost first: the order
    /// [`Self::pick_below`] steps through. Which of them may be selected
    /// is the caller's to say.
    pub fn picks(&self, screen: DVec2) -> Vec<Pick> {
        let mut candidates = self.candidates(screen);
        candidates.sort_by(|a, b| a.depth.total_cmp(&b.depth));
        candidates.into_iter().map(|c| c.pick).collect()
    }
    /// The hit under a point below `current` in [`Self::picks`] order,
    /// wrapping to the topmost: `current` itself when it is the only hit,
    /// the topmost when `current` is not under the point, and `None` when
    /// nothing is.
    pub fn pick_below(&self, screen: DVec2, current: Pick) -> Option<Pick> {
        let hits = self.picks(screen);
        let at = hits.iter().position(|p| p.key() == current.key());
        match at {
            Some(at) => Some(hits[(at + 1) % hits.len()]),
            None => hits.first().copied(),
        }
    }
    fn candidates(&self, screen: DVec2) -> Vec<PickCandidate<Pick>> {
        let world = self.to_world(screen);
        let tolerance = self.pick_policy.radius() / self.view.scale;
        let mut found = Vec::new();
        for entry in self.layers.iter() {
            if !entry.props.visible || !entry.props.pickable {
                continue;
            }
            let mut hits = Vec::new();
            entry.layer.pick(world, tolerance, &mut hits);
            hits.sort_by(|a, b| a.order.total_cmp(&b.order));
            for hit in hits {
                found.push((hit, entry.id));
            }
        }
        let count = found.len();
        found
            .iter()
            .enumerate()
            .map(|(i, (hit, layer))| PickCandidate {
                pick: Pick {
                    layer: *layer,
                    item: hit.item,
                    part: hit.hit.part,
                    world,
                },
                distance: hit.hit.distance * self.view.scale,
                depth: (count - i) as f64,
            })
            .collect()
    }
    /// Selectable items in or touching a world rectangle, by their bounds.
    pub fn region(&self, rect: WorldRect, containment: Containment) -> Vec<ItemKey> {
        let mut keys = Vec::new();
        for entry in self.layers.iter().filter(|e| selectable(&e.props)) {
            let mut ids = Vec::new();
            entry.layer.region(rect, containment, &mut ids);
            keys.extend(ids.into_iter().map(|id| (entry.id, id)));
        }
        keys.retain(|k| self.item_filter.selectable(*k));
        keys
    }
    /// Applies `op` to the selectable `hits`; `true` and an event when it changed.
    pub fn select(&mut self, op: SelectOp, hits: &[ItemKey]) -> bool {
        let hits: Vec<_> = hits
            .iter()
            .filter(|k| self.is_selectable(**k))
            .copied()
            .collect();
        let changed = self.selection.apply(op, &hits);
        if changed {
            self.emit(CanvasEvent::SelectionChanged);
        }
        changed
    }
    pub fn clear_selection(&mut self) -> bool {
        let changed = self.selection.clear_all();
        if changed {
            self.emit(CanvasEvent::SelectionChanged);
        }
        changed
    }
    /// What the active tool shows above every layer, drawn natively each frame.
    pub fn set_overlay(&mut self, overlay: Option<Drawing>) {
        self.overlay = overlay;
        self.dirty = true;
    }
    /// What the active tool shows beside the pointer: a readout, and the
    /// typed entry in place of its first line.
    pub(crate) fn set_pill(&mut self, pill: Option<crate::typed::Pill>) {
        if self.pill != pill {
            self.pill = pill;
            self.dirty = true;
        }
    }
    /// A typed entry is open beside the pointer.
    pub fn typing(&self) -> bool {
        self.pill.as_ref().is_some_and(|p| p.entry.is_some())
    }
    pub fn emit(&mut self, event: CanvasEvent) {
        self.events.push(event);
        self.dirty = true;
    }
    /// The union of every visible layer's bounds.
    pub fn bounds(&self) -> WorldRect {
        self.layers
            .iter()
            .filter(|e| e.props.visible)
            .map(|e| e.layer.bounds())
            .fold(WorldRect::EMPTY, WorldRect::union)
    }
    pub fn item_bounds(&self, key: ItemKey) -> Option<WorldRect> {
        self.layer(key.0)?.layer.item_bounds(key.1)
    }
    /// An item and its placement, when its layer gives them.
    pub fn item(&self, key: ItemKey) -> Option<(Arc<dyn Item>, Placement)> {
        self.layer(key.0)?.layer.item(key.1)
    }
    /// Whether an item can be edited: its layer is visible, pickable and unlocked.
    pub fn is_editable(&self, key: ItemKey) -> bool {
        self.layer(key.0).is_some_and(|e| selectable(&e.props))
    }
    /// The pointer's last position over the canvas, in pixels.
    pub fn pointer(&self) -> Option<DVec2> {
        self.pointer
    }
    pub fn hover(&self) -> Option<Pick> {
        self.hover
    }
    /// The world area the canvas shows.
    pub fn visible(&self) -> WorldRect {
        let s = self.size;
        let corners = [DVec2::ZERO, DVec2::new(s.x, 0.), s, DVec2::new(0., s.y)];
        WorldRect::from_points(corners.map(|c| self.to_world(c)))
    }
    pub fn units_per_pixel(&self) -> f64 {
        1. / self.view.scale.max(f64::MIN_POSITIVE)
    }

    /// The binding a drag with `button` and `modifiers` would start, by the
    /// preset's bindings and the keys held.
    pub fn binding(&self, kind: TriggerKind, modifiers: Modifiers) -> Option<&Binding> {
        self.bindings.find(&kind, modifiers, &self.held)
    }
    /// Asks the view to run an action after the tool returns, as a binding would.
    pub fn run_action(
        &mut self,
        id: impl Into<Cow<'static, str>>,
        phase: Phase,
        position: DVec2,
        delta: DVec2,
        amount: f64,
    ) {
        self.actions
            .push(Action::new(id, phase, position).delta(delta).amount(amount));
        self.dirty = true;
    }
    /// Asks the view to ease to show a world rectangle whole.
    pub fn request_fit(&mut self, rect: WorldRect) {
        self.fit_request = Some(rect);
        self.dirty = true;
    }
    /// Hands an edit to the view, which applies it or reports it.
    pub fn request_edit(&mut self, request: EditRequest) {
        self.requests.push(request);
        self.dirty = true;
    }
    /// Hands a finished shape to the view, which adds `item` to `layer` as
    /// one history step when it applies edits, and reports the shape.
    pub fn request_draw(&mut self, drawn: Drawn, item: Arc<dyn Item>, layer: Option<LayerId>) {
        self.drawn.push((drawn, item, layer, Join::Not));
        self.dirty = true;
    }
    pub(crate) fn request_join(
        &mut self,
        drawn: Drawn,
        item: Arc<dyn Item>,
        layer: Option<LayerId>,
        join: Join,
    ) {
        self.drawn.push((drawn, item, layer, join));
        self.dirty = true;
    }
    /// The active tool finished what it makes, `item` if the canvas added
    /// one: the view reports `CanvasEvent::ToolFinished` and, for a tool
    /// armed with `ToolMode::Once`, returns to the default tool. A drawn
    /// shape finishes the tool on its own.
    pub fn finish_tool(&mut self, item: Option<ItemKey>) {
        self.finished = Some(item);
        self.dirty = true;
    }
    /// The best snap to the indexed line work within the snap radius of a
    /// world point, whether snapping is on or not; `from` is where a
    /// perpendicular would start.
    pub fn snap_to_segments(&self, world: DVec2, from: Option<DVec2>) -> Option<SegmentHit> {
        let radius = self.snap_radius * self.units_per_pixel();
        snap_placed(&self.segments, world, radius, from, &|_| true)
    }
    pub fn set_cursor(&mut self, cursor: Option<HandleCursor>) {
        if self.cursor != cursor {
            self.cursor = cursor;
            self.dirty = true;
        }
    }

    /// Lifts items out of their tiles into the native overlay, where they
    /// follow `set_lift_transform`; their tiles are drawn again without them.
    pub fn lift(&mut self, keys: &[ItemKey]) {
        self.drop_lift();
        for &key in keys {
            let Some(entry) = self.layer(key.0) else {
                continue;
            };
            let cx = PaintCx {
                lod: 0,
                state: self.state_of(key),
            };
            let (Some(drawing), Some(bounds)) = (
                entry.layer.item_drawing(key.1, &cx),
                entry.layer.item_bounds(key.1),
            ) else {
                continue;
            };
            self.lifted.push(Lifted {
                key,
                drawing,
                bounds,
                transform: DAffine2::IDENTITY,
            });
        }
        self.sync_hidden();
    }
    /// The world transform the lifted items are drawn with.
    pub fn set_lift_transform(&mut self, transform: DAffine2) {
        for lifted in &mut self.lifted {
            lifted.transform = transform;
        }
        self.dirty = true;
    }
    /// Draws a lifted item as `item` placed by `placement` instead, as a
    /// handle drag previews its result.
    pub fn set_lifted_item(&mut self, key: ItemKey, item: &dyn Item, placement: Placement) {
        let Some(lifted) = self.lifted.iter_mut().find(|l| l.key == key) else {
            return;
        };
        let mut painter = Painter::new();
        painter.push_transform(placement.transform);
        item.paint(&mut painter, &PaintCx::default());
        lifted.drawing = Arc::new(painter.finish());
        lifted.transform = DAffine2::IDENTITY;
        self.dirty = true;
    }
    pub fn lifted(&self) -> Vec<ItemKey> {
        self.lifted.iter().map(|l| l.key).collect()
    }
    /// Returns lifted items to their tiles.
    pub fn drop_lift(&mut self) {
        if self.lifted.is_empty() {
            return;
        }
        self.lifted.clear();
        self.sync_hidden();
    }
    /// Lifts the selected and hovered items that paint their own state,
    /// drawn in that state; others return to their tiles.
    /// Lifts `key` out of its tiles for the text editor, drawn natively
    /// without the text edited; `false` when it has no such text.
    pub(crate) fn open_editor(&mut self, key: ItemKey, part: Part) -> bool {
        let Some(((item, placement), entry)) = self.item(key).zip(self.layer(key.0)) else {
            return false;
        };
        let Some(text) = item.editable_text(part) else {
            return false;
        };
        let cx = PaintCx {
            lod: 0,
            state: self.state_of(key),
        };
        let (Some(drawing), Some(bounds)) = (
            entry.layer.item_drawing(key.1, &cx),
            entry.layer.item_bounds(key.1),
        ) else {
            return false;
        };
        let lifted = Lifted {
            key,
            drawing: Arc::new(without_text(&drawing, &text, &text.text)),
            bounds,
            transform: DAffine2::IDENTITY,
        };
        self.editing = Some(TextEditing {
            text,
            placement: placement.transform,
            lifted,
        });
        self.sync_hidden();
        true
    }
    /// Shows the edited item as [`Item::retyped`] with `typed`: a box
    /// refits and the editor moves with its text; `false` when the item
    /// does not refit.
    pub(crate) fn retype_editor(&mut self, typed: &str) -> bool {
        let Some(editing) = &self.editing else {
            return false;
        };
        let (key, part) = (editing.lifted.key, editing.text.part);
        let Some((item, placement)) = self.item(key) else {
            return false;
        };
        let Some(retyped) = item.retyped(part, typed) else {
            return false;
        };
        let Some(mut text) = retyped.editable_text(part) else {
            return false;
        };
        let cx = PaintCx {
            lod: 0,
            state: self.state_of(key),
        };
        let mut painter = Painter::new();
        painter.push_transform(placement.transform);
        retyped.paint(&mut painter, &cx);
        let drawing = without_text(&painter.finish(), &text, typed);
        let Some(editing) = &mut self.editing else {
            return false;
        };
        // A commit reports the text against the one the editor opened with.
        text.text = editing.text.text.clone();
        editing.text = text;
        editing.lifted.drawing = Arc::new(drawing);
        true
    }
    /// The parent `child` is linked to, and how.
    pub fn link_of(&self, child: ItemKey) -> Option<(ItemKey, Link)> {
        let &(parent, _, link) = self.links.iter().find(|l| l.1 == child)?;
        Some((parent, link))
    }
    /// Returns the edited item to its tiles.
    pub(crate) fn close_editor(&mut self) -> Option<TextEditing> {
        let editing = self.editing.take()?;
        self.sync_hidden();
        Some(editing)
    }
    pub(crate) fn sync_stateful(&mut self) {
        let mut keys: Vec<ItemKey> = self.selection.rows().iter().copied().collect();
        keys.extend(self.hover.map(|h| h.key()));
        keys.retain(|k| self.item(*k).is_some_and(|(item, _)| item.paints_state()));
        keys.sort_unstable();
        keys.dedup();
        let wanted: Vec<(ItemKey, ItemState)> =
            keys.iter().map(|k| (*k, self.state_of(*k))).collect();
        let current: Vec<(ItemKey, ItemState)> =
            self.stateful.iter().map(|(l, s)| (l.key, *s)).collect();
        if wanted == current {
            return;
        }
        self.stateful = wanted
            .into_iter()
            .filter_map(|(key, state)| {
                let entry = self.layer(key.0)?;
                let cx = PaintCx { lod: 0, state };
                let lifted = Lifted {
                    key,
                    drawing: entry.layer.item_drawing(key.1, &cx)?,
                    bounds: entry.layer.item_bounds(key.1)?,
                    transform: DAffine2::IDENTITY,
                };
                Some((lifted, state))
            })
            .collect();
        self.sync_hidden();
    }
    fn sync_hidden(&mut self) {
        let mut hidden: HashMap<LayerId, Vec<ItemId>> = HashMap::new();
        for lifted in self
            .lifted
            .iter()
            .chain(self.stateful.iter().map(|(l, _)| l))
            .chain(self.editing.iter().map(|e| &e.lifted))
        {
            hidden.entry(lifted.key.0).or_default().push(lifted.key.1);
        }
        hidden.values_mut().for_each(|ids| {
            ids.sort_unstable();
            ids.dedup();
        });
        let changed = self
            .hidden
            .iter()
            .chain(&hidden)
            .flat_map(|(layer, ids)| ids.iter().map(move |id| (*layer, *id)))
            .filter(|key| {
                self.contains_hidden(&hidden, *key) != self.contains_hidden(&self.hidden, *key)
            })
            .filter_map(|key| self.item_bounds(key))
            .fold(WorldRect::EMPTY, WorldRect::union);
        if !changed.is_empty() {
            self.stale.push(changed);
            self.snap_epoch += 1;
        }
        self.hidden = hidden;
        self.dirty = true;
    }
    fn contains_hidden(&self, map: &HashMap<LayerId, Vec<ItemId>>, key: ItemKey) -> bool {
        map.get(&key.0)
            .is_some_and(|ids| ids.binary_search(&key.1).is_ok())
    }
    pub(crate) fn state_of(&self, key: ItemKey) -> ItemState {
        ItemState::new(
            self.selection.contains(key),
            self.hover.is_some_and(|h| h.key() == key),
        )
    }

    /// Handles of the selection: the one item's own, else a box around it.
    pub fn handles(&self) -> Vec<HandleSpot> {
        let rows = self.selection.rows();
        let editable: Vec<ItemKey> = rows
            .iter()
            .copied()
            .filter(|k| self.is_editable(*k))
            .collect();
        if editable.len() != rows.len() || editable.is_empty() {
            return Vec::new();
        }
        if let [key] = editable[..]
            && let Some((item, placement)) = self.item(key)
        {
            let own = item.handles();
            if !own.is_empty() {
                return own
                    .into_iter()
                    .map(|mut handle| {
                        handle.at = placement.transform.transform_point2(handle.at);
                        handle.anchor = handle
                            .anchor
                            .map(|a| placement.transform.transform_point2(a));
                        HandleSpot {
                            item: Some(key),
                            handle,
                        }
                    })
                    .collect();
            }
        }
        match self.selection_box() {
            Some(rect) if rect.size().min_element() > 0. => box_handles(&rect)
                .into_iter()
                .map(|handle| HandleSpot { item: None, handle })
                .collect(),
            _ => Vec::new(),
        }
    }
    /// The box shown around a selection of several items, or of one without handles.
    pub fn selection_box(&self) -> Option<WorldRect> {
        let rows = self.selection.rows();
        if let [key] = rows.iter().copied().collect::<Vec<_>>()[..]
            && self
                .item(key)
                .is_some_and(|(item, _)| !item.handles().is_empty())
        {
            return None;
        }
        let rect = rows
            .iter()
            .filter_map(|key| self.item_bounds(*key))
            .fold(WorldRect::EMPTY, WorldRect::union);
        (!rect.is_empty()).then_some(rect)
    }
    /// The handle under a point of the canvas; handles hit before items.
    pub fn handle_at(&self, screen: DVec2) -> Option<HandleSpot> {
        let reach = self.decorations.handle_size() / 2. + 2.;
        self.handles()
            .into_iter()
            .map(|spot| (self.to_screen(spot.handle.at).distance(screen), spot))
            .filter(|(d, _)| *d <= reach * std::f64::consts::SQRT_2)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, spot)| spot)
    }
    /// One frame per unit, on its least shown member, so cells split across a unit frame it once.
    pub(crate) fn selection_frames(
        &self,
        keys: &[ItemKey],
        shown: &BTreeSet<ItemKey>,
        upp: f64,
    ) -> Vec<(ItemKey, WorldRect)> {
        // Asked once a member, a unit of thousands costs millions of lookups a frame.
        let linked = self.linked();
        let mut met = KeySet::default();
        let mut frames = Vec::new();
        for &key in keys {
            if met.contains(&key) {
                continue;
            }
            let (unit, shared) = self.shared_unit(key, &linked);
            let members: Vec<ItemKey> = unit
                .into_iter()
                .filter(|member| shown.contains(member))
                .collect();
            if members.len() > 1 {
                let anchor = *members.iter().min().unwrap();
                if shared {
                    // A later member has `key` in its unit, so it frames nothing.
                    met.extend(members.iter().filter(|m| **m > key));
                }
                if key == anchor {
                    let bounds = members
                        .iter()
                        .filter_map(|member| self.item_bounds(*member))
                        .fold(WorldRect::EMPTY, WorldRect::union);
                    if !bounds.is_empty() {
                        frames.push((anchor, frame_rect(bounds, upp)));
                    }
                }
                continue;
            }
            if self.item(key).is_some_and(|(item, _)| !item.framed()) {
                continue;
            }
            if let Some(bounds) = self.item_bounds(key) {
                frames.push((key, frame_rect(bounds, upp)));
            }
        }
        frames
    }

    pub(crate) fn decoration_cx(&self) -> DecorationCx {
        if self.preview_rows().is_some() {
            // The preview is drawn instead, from `preview_drawing`.
            return DecorationCx::default();
        }
        let edited = self.editing.as_ref().map(|e| e.lifted.key);
        let plain = |key: &ItemKey| {
            !self.item(*key).is_some_and(|(item, _)| item.paints_state())
                && !self.lifted.iter().any(|l| l.key == *key)
                && edited != Some(*key)
        };
        let idle = self.lifted.is_empty() && edited.is_none();
        // A large selection is outlined from `selection_drawings` instead.
        let outlined = !self.tints_selection();
        let upp = self.units_per_pixel();
        let shown: Vec<ItemKey> = self
            .selection
            .rows()
            .iter()
            .copied()
            .filter(|k| outlined && plain(k))
            .collect();
        let shown_set: BTreeSet<ItemKey> = shown.iter().copied().collect();
        DecorationCx {
            selected: self.selection_frames(&shown, &shown_set, upp),
            hovered: self
                .hover
                .map(|h| h.key())
                .filter(|k| !self.selection.contains(*k) && plain(k))
                .and_then(|k| Some((k, self.item_bounds(k)?))),
            selection_box: self
                .selection_box()
                .filter(|_| idle && self.selection.len() > 1)
                .map(|rect| frame_rect(rect, upp)),
            handles: if idle { self.handles() } else { Vec::new() },
        }
    }

    /// Whether snapping applies now: on, and not suspended by a held key.
    pub fn snapping_active(&self) -> bool {
        self.snap_enabled && !self.snap_held
    }
    /// Lets the snap providers gather targets for a gesture, with an anchor
    /// for angle snapping; call after lifting what moves. They gather on the
    /// next snap query, from targets kept until the items or the view change.
    pub fn prepare_snapping(&mut self, anchor: Option<DVec2>) {
        self.snap_anchor = anchor;
        self.snap_stale.set(true);
    }
    /// The providers, prepared if `prepare_snapping` was called since they last were.
    pub(crate) fn snapping(&self) -> Ref<'_, Snapping<Space2d>> {
        if self.snap_stale.replace(false) {
            self.snapping.borrow_mut().prepare(self);
        }
        self.snapping.borrow()
    }
    pub fn snap_anchor(&self) -> Option<DVec2> {
        self.snap_anchor
    }
    /// Snaps world points that move together; nothing moves while snapping is off.
    pub fn snap(&self, points: Vec<DVec2>, kinds: Vec<SnapKind>) -> Snapped<DVec2> {
        if !self.snapping_active() || points.is_empty() {
            return Snapped {
                offset: DVec2::ZERO,
                used: vec![None; 2],
            };
        }
        let kinds = self.enabled_kinds(kinds, &points);
        if let [point] = &points[..]
            && let Some(pinned) = self.pinned_snap(*point, &kinds)
        {
            return Snapped {
                offset: pinned.position - *point,
                used: vec![Some(pinned.clone()), Some(pinned)],
            };
        }
        let query = SnapQuery {
            points,
            radius: self.snap_radius,
            units_per_pixel: self.units_per_pixel(),
            kinds,
        };
        let all_off = query.kinds.is_empty() && self.snap_choice.any_disabled();
        if all_off {
            return Snapped {
                offset: DVec2::ZERO,
                used: vec![None; 2],
            };
        }
        self.snapping().snap(&query)
    }
    /// Editable items near the view and not lifted, with world bounds, nearest the centre first.
    pub fn snap_targets(&self, max: usize) -> Vec<(ItemKey, WorldRect)> {
        if max <= crate::snapping::MAX_TARGETS {
            let targets = self.snap_cache().targets;
            return targets[..max.min(targets.len())].to_vec();
        }
        self.nearest_targets(max)
    }
    pub(crate) fn nearest_targets(&self, max: usize) -> Vec<(ItemKey, WorldRect)> {
        let visible = self.visible();
        let mut found = Vec::new();
        for entry in self.layers.iter().filter(|e| e.props.visible) {
            let mut ids = Vec::new();
            entry.layer.region(visible, Containment::Touching, &mut ids);
            for id in ids {
                let key = (entry.id, id);
                if self.contains_hidden(&self.hidden, key) {
                    continue;
                }
                if let Some(bounds) = entry.layer.item_bounds(id) {
                    found.push((key, bounds));
                }
            }
        }
        let centre = self.view.center;
        let nearer = |a: &(ItemKey, WorldRect), b: &(ItemKey, WorldRect)| {
            (a.1.distance(centre).total_cmp(&b.1.distance(centre))).then(a.0.cmp(&b.0))
        };
        if found.len() > max && max > 0 {
            found.select_nth_unstable_by(max - 1, nearer);
        }
        found.truncate(max);
        found.sort_unstable_by(nearer);
        found
    }
    /// The step of the first visible `GridLayer`, in world units at this zoom.
    pub fn grid_step(&self) -> Option<f64> {
        let style: &GridStyle = self
            .layers
            .iter()
            .filter(|e| e.props.visible)
            .find_map(|e| {
                (e.layer.as_ref() as &dyn std::any::Any)
                    .downcast_ref::<GridLayer>()
                    .map(|g| &g.style)
            })?;
        Some(nice_step(
            style.spacing / self.view.scale.max(f64::MIN_POSITIVE),
        ))
    }
    /// A world offset for one nudge towards screen direction `dir`.
    pub fn nudge_offset(&self, dir: DVec2, far: bool) -> DVec2 {
        let (nudge, times) = self.nudge;
        let grid = match nudge {
            Nudge::Grid => self.grid_step(),
            Nudge::GridWhenSnapping if self.snapping_active() => self.grid_step(),
            _ => None,
        };
        let step = grid.unwrap_or_else(|| self.units_per_pixel());
        let flip = if self.view.y_up { -1. } else { 1. };
        DVec2::new(dir.x, dir.y * flip) * step * if far { times } else { 1. }
    }
}

fn selectable(props: &LayerProps) -> bool {
    props.visible && props.pickable && !props.locked
}

impl ViewQueries<Space2d> for CanvasState {
    fn size(&self) -> DVec2 {
        self.size
    }
    fn point_at(&self, screen: DVec2) -> Option<DVec2> {
        Some(self.to_world(screen))
    }
    fn bounds(&self) -> Option<[DVec2; 2]> {
        let bounds = CanvasState::bounds(self);
        (!bounds.is_empty()).then_some([bounds.min, bounds.max])
    }
    fn selection_center(&self) -> Option<DVec2> {
        let bounds = self
            .selection
            .rows()
            .iter()
            .filter_map(|key| self.item_bounds(*key))
            .fold(WorldRect::EMPTY, WorldRect::union);
        (!bounds.is_empty()).then(|| bounds.center())
    }
}

/// `drawing` without the text an editor covers: `typed` on its line, or
/// every line of text in a box.
fn without_text(drawing: &Drawing, edit: &EditableText, typed: &str) -> Drawing {
    match edit.wrap {
        Some(_) => drawing.without_lines(edit.at),
        None => drawing.without_run(typed, edit.at),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::Rect;
    use crate::layer::ItemLayer;
    use crate::paint::{ShapeStyle, Token};
    use std::sync::Arc;

    #[test]
    fn picks_are_topmost_first_and_pick_below_steps_down_wrapping() {
        let filled = |min: f64, side: f64| {
            Arc::new(Rect::new(
                WorldRect::new(DVec2::splat(min), DVec2::splat(min + side)),
                ShapeStyle::filled(Token::Accent),
            )) as Arc<dyn Item>
        };
        let below = ItemLayer::from_items([
            (ItemId(1), filled(0., 100.), Placement::default()),
            (ItemId(2), filled(20., 60.), Placement::default()),
        ]);
        let above = ItemLayer::from_items([(ItemId(1), filled(40., 20.), Placement::default())]);
        let view = View2d {
            center: DVec2::splat(100.),
            ..View2d::default()
        };
        let cx = CanvasState::default()
            .with_layer(LayerId(0), LayerProps::new("below"), below)
            .with_layer(LayerId(1), LayerProps::new("above"), above)
            .with_view(view, DVec2::splat(200.));
        let key = |layer: u32, item: u64| (LayerId(layer), ItemId(item));
        let over = DVec2::splat(50.);
        let hits: Vec<ItemKey> = cx.picks(over).iter().map(|p| p.key()).collect();
        assert_eq!(
            hits,
            vec![key(1, 1), key(0, 2), key(0, 1)],
            "topmost first, across layers"
        );
        assert_eq!(cx.pick(over).map(|p| p.key()), Some(key(1, 1)));
        // (point, current hit, hit below it)
        for (name, at, current, expected) in [
            ("next down", over, cx.picks(over)[0], Some(key(0, 2))),
            ("down again", over, cx.picks(over)[1], Some(key(0, 1))),
            ("wraps to the top", over, cx.picks(over)[2], Some(key(1, 1))),
            (
                "a lone hit wraps to itself",
                DVec2::splat(10.),
                cx.picks(DVec2::splat(10.))[0],
                Some(key(0, 1)),
            ),
            (
                "nothing under the point",
                DVec2::splat(150.),
                cx.picks(over)[0],
                None,
            ),
            (
                "current not under the point takes the top",
                over,
                Pick {
                    layer: LayerId(0),
                    item: ItemId(99),
                    part: Part::BODY,
                    world: over,
                },
                Some(key(1, 1)),
            ),
        ] {
            assert_eq!(
                cx.pick_below(at, current).map(|p| p.key()),
                expected,
                "{name}"
            );
        }
        let mut other_part = cx.picks(over)[1];
        other_part.part = Part(7);
        assert_eq!(
            cx.pick_below(over, other_part).map(|p| p.key()),
            Some(key(0, 1)),
            "matching is by item, not by part"
        );
        assert!(cx.picks(DVec2::splat(150.)).is_empty());
    }

    #[test]
    fn decoration_cx_grows_selected_and_box_one_pixel_at_zoom() {
        use crate::drawing::{Op, Shape};
        use crate::paint::Length;

        let filled = |min: DVec2, max: DVec2| {
            Arc::new(Rect::new(
                WorldRect::new(min, max),
                ShapeStyle::filled(Token::Accent),
            )) as Arc<dyn Item>
        };
        let layer = ItemLayer::from_items([
            (
                ItemId(1),
                filled(DVec2::new(0., 0.), DVec2::new(100., 60.)),
                Placement::default(),
            ),
            (
                ItemId(2),
                filled(DVec2::new(20., 10.), DVec2::new(80., 90.)),
                Placement::default(),
            ),
        ]);
        let view = View2d {
            scale: 0.25,
            ..View2d::default()
        };
        let mut state = CanvasState::default()
            .with_layer(LayerId(0), LayerProps::new("below"), layer)
            .with_view(view, DVec2::splat(200.));
        let keys = [(LayerId(0), ItemId(1)), (LayerId(0), ItemId(2))];
        assert!(state.select(SelectOp::Replace, &keys));
        let decorations = state.decoration_cx();
        let grown = [
            WorldRect::new(DVec2::new(-4., -4.), DVec2::new(104., 64.)),
            WorldRect::new(DVec2::new(16., 6.), DVec2::new(84., 94.)),
        ];
        let box_grown = WorldRect::new(DVec2::new(-4., -4.), DVec2::new(104., 94.));
        assert_eq!(
            decorations
                .selected
                .iter()
                .map(|(_, rect)| *rect)
                .collect::<Vec<_>>(),
            grown,
            "selected rects handed to Outlines"
        );
        assert_eq!(decorations.selection_box, Some(box_grown));
        let mut painter = Painter::new();
        state.decorations.paint(&decorations, &mut painter);
        let painted: Vec<WorldRect> = painter
            .finish()
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Shape {
                    shape: Shape::Rect { rect, .. },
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
        for rect in grown.iter().chain([&box_grown]) {
            assert!(painted.contains(rect), "Outlines paints {rect:?}");
        }
    }

    struct Frameless(Rect);

    impl Item for Frameless {
        fn bounds(&self) -> WorldRect {
            self.0.bounds()
        }
        fn paint(&self, painter: &mut Painter, cx: &PaintCx) {
            self.0.paint(painter, cx)
        }
        fn framed(&self) -> bool {
            false
        }
    }

    struct Pair(ItemKey, ItemKey);

    impl ItemFilter for Pair {
        fn unit(&self, key: ItemKey, out: &mut Vec<ItemKey>) {
            if key == self.0 || key == self.1 {
                out.extend([self.0, self.1]);
            }
        }
    }

    #[test]
    fn decoration_cx_frames_a_unit_once_and_skips_a_frameless_item() {
        let rect = |min: DVec2, max: DVec2, frameless: bool| {
            let item = Rect::new(WorldRect::new(min, max), ShapeStyle::filled(Token::Accent));
            if frameless {
                Arc::new(Frameless(item)) as Arc<dyn Item>
            } else {
                Arc::new(item) as Arc<dyn Item>
            }
        };
        let layer = ItemLayer::from_items([
            (
                ItemId(1),
                rect(DVec2::new(0., 0.), DVec2::new(100., 60.), false),
                Placement::default(),
            ),
            (
                ItemId(2),
                rect(DVec2::new(20., 10.), DVec2::new(80., 90.), false),
                Placement::default(),
            ),
            (
                ItemId(3),
                rect(DVec2::new(150., 150.), DVec2::new(170., 170.), true),
                Placement::default(),
            ),
            (
                ItemId(4),
                rect(DVec2::new(200., 0.), DVec2::new(260., 40.), false),
                Placement::default(),
            ),
        ]);
        let view = View2d {
            scale: 0.25,
            ..View2d::default()
        };
        let mut state = CanvasState::default()
            .with_layer(LayerId(0), LayerProps::new("below"), layer)
            .with_view(view, DVec2::splat(200.));
        state.item_filter = Box::new(Pair((LayerId(0), ItemId(1)), (LayerId(0), ItemId(2))));
        let keys: Vec<ItemKey> = (1..=4).map(|id| (LayerId(0), ItemId(id))).collect();
        assert!(state.select(SelectOp::Replace, &keys));
        assert_eq!(
            state.decoration_cx().selected,
            vec![
                (
                    (LayerId(0), ItemId(1)),
                    WorldRect::new(DVec2::new(-4., -4.), DVec2::new(104., 94.))
                ),
                (
                    (LayerId(0), ItemId(4)),
                    WorldRect::new(DVec2::new(196., -4.), DVec2::new(264., 44.))
                ),
            ],
            "one frame round the unit, none round the frameless item, the solo item's own"
        );
    }
}
