use crate::drawing::Drawing;
use crate::geom::WorldRect;
use crate::item::{ItemId, Part};
use crate::layer::{LayerId, LayerProps};
use crate::plan::LayerEntry;
use glam::DVec2;
use graphite_ui::Selection;
use graphite_ui_view::{
    Containment, ModifierPolicy, NearestPick, PickCandidate, PickPolicy, SelectOp, SelectionOps,
    SelectionPolicy, View2d, ViewQueries, ViewSpace,
};
use std::borrow::Cow;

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
    ViewChanged(View2d),
    /// An action the bindings produced that the canvas does not handle, such
    /// as an application's own.
    Action(Cow<'static, str>),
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

/// What tools act on: the layers, the view, the selection and the overlay.
/// It is the context of [`Space2d`].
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
    /// Something tools changed needs a repaint.
    pub(crate) dirty: bool,
}

impl Default for CanvasState {
    fn default() -> Self {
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
            dirty: false,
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
    pub fn selection(&self) -> &Selection<ItemKey> {
        &self.selection
    }
    pub fn is_held(&self, key: &str) -> bool {
        self.held.iter().any(|k| k == key)
    }
    /// The item under a point of the canvas, by the pick policy.
    pub fn pick(&self, screen: DVec2) -> Option<Pick> {
        let world = self.to_world(screen);
        let tolerance = self.pick_policy.radius() / self.view.scale;
        let mut found = Vec::new();
        for (rank, entry) in self.layers.iter().enumerate() {
            if !entry.props.visible || !entry.props.pickable {
                continue;
            }
            let mut hits = Vec::new();
            entry.layer.pick(world, tolerance, &mut hits);
            hits.sort_by(|a, b| a.order.total_cmp(&b.order));
            for hit in hits {
                found.push((rank, hit, entry.id));
            }
        }
        let count = found.len();
        let candidates: Vec<_> = found
            .iter()
            .enumerate()
            .map(|(i, (_, hit, layer))| PickCandidate {
                pick: Pick {
                    layer: *layer,
                    item: hit.item,
                    part: hit.hit.part,
                    world,
                },
                distance: hit.hit.distance * self.view.scale,
                depth: (count - i) as f64,
            })
            .collect();
        self.pick_policy.choose(&candidates).map(|c| c.pick)
    }
    /// Selectable items in or touching a world rectangle.
    pub fn region(&self, rect: WorldRect, containment: Containment) -> Vec<ItemKey> {
        let mut keys = Vec::new();
        for entry in self.layers.iter().filter(|e| selectable(&e.props)) {
            let mut ids = Vec::new();
            entry.layer.region(rect, containment, &mut ids);
            keys.extend(ids.into_iter().map(|id| (entry.id, id)));
        }
        keys
    }
    /// Applies `op` to the selection; `true` and an event when it changed.
    pub fn select(&mut self, op: SelectOp, hits: &[ItemKey]) -> bool {
        let hits: Vec<_> = hits
            .iter()
            .filter(|(layer, _)| self.layer(*layer).is_some_and(|e| selectable(&e.props)))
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
    pub(crate) fn item_bounds(&self, key: ItemKey) -> Option<WorldRect> {
        self.layer(key.0)?.layer.item_bounds(key.1)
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
