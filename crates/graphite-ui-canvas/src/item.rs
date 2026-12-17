use crate::drawing::Painter;
use crate::geom::{WorldRect, polygon_contains, segment_distance};
use crate::paint::{Length, Path, ShapeStyle, Stroke, TextStyle};
use crate::plan::{line_height, line_origin};
use crate::region::{Cover, RegionCx};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::SharedString;
use graphite_ui_view::Modifiers;

/// The caller's id of an item, unique within its layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

/// An item-defined small id of a part: its body, port 3, segment 2, its label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Part(pub u32);

impl Part {
    pub const BODY: Self = Self(0);
}

/// A part under a point, and how far the point is from it in item units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub part: Part,
    pub distance: f64,
}

impl Hit {
    pub fn body(distance: f64) -> Self {
        Self {
            part: Part::BODY,
            distance,
        }
    }
}

/// Whether an item is selected or under the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ItemState {
    pub selected: bool,
    pub hovered: bool,
}

impl ItemState {
    pub fn new(selected: bool, hovered: bool) -> Self {
        Self { selected, hovered }
    }
    pub fn is_plain(&self) -> bool {
        !self.selected && !self.hovered
    }
}

/// What an item is painted for. A drawing is cached per item, level and
/// state, so it may not depend on anything else of the view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct PaintCx {
    /// The level of detail: 0 below the first of the `LodPolicy` zoom thresholds.
    pub lod: usize,
    /// Plain unless the item [`paints_state`](Item::paints_state).
    pub state: ItemState,
}

/// The pointer shown over a handle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HandleCursor {
    #[default]
    Move,
    /// Up and down, along a handle's vertical edge.
    ResizeRow,
    /// Left and right.
    ResizeColumn,
    /// Top left to bottom right.
    ResizeDown,
    /// Bottom left to top right.
    ResizeUp,
    Crosshair,
    /// A pointing hand, over something a click follows, such as a link.
    Hand,
    /// An open hand, over what a drag pans; `Move` is the closed one.
    Grab,
    /// An I-beam, over text that can be selected.
    Text,
}

/// What a handle looks like.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HandleKind {
    #[default]
    Square,
    /// A vertex of a line or shape.
    Round,
}

/// A point of an item a drag reshapes: a corner, a vertex, a control point.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Handle {
    pub part: Part,
    /// In item coordinates.
    pub at: DVec2,
    pub kind: HandleKind,
    pub cursor: HandleCursor,
    /// A point the handle turns about, for angle snapping: the previous vertex.
    pub anchor: Option<DVec2>,
}

impl Handle {
    pub fn new(part: Part, at: DVec2) -> Self {
        Self {
            part,
            at,
            kind: HandleKind::Square,
            cursor: HandleCursor::Move,
            anchor: None,
        }
    }
    pub fn kind(mut self, kind: HandleKind) -> Self {
        self.kind = kind;
        self
    }
    pub fn cursor(mut self, cursor: HandleCursor) -> Self {
        self.cursor = cursor;
        self
    }
    pub fn anchor(mut self, anchor: DVec2) -> Self {
        self.anchor = Some(anchor);
        self
    }
}

/// What a gesture proposes to an item, in item coordinates, with the
/// modifiers held while it does: Shift locking a move to an axis, Alt
/// resizing about the centre. `speed` is the drag's speed in world units
/// per second, `None` when unknown, so a slow drag can resolve finer
/// than a fast one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Proposal {
    /// Move the whole item by an offset.
    Move {
        by: DVec2,
        modifiers: Modifiers,
        speed: Option<f64>,
    },
    /// Drag a handle to a point.
    Handle {
        part: Part,
        to: DVec2,
        modifiers: Modifiers,
        speed: Option<f64>,
    },
}

impl Proposal {
    pub fn move_by(by: DVec2, modifiers: Modifiers, speed: Option<f64>) -> Self {
        Self::Move {
            by,
            modifiers,
            speed,
        }
    }
    pub fn handle(part: Part, to: DVec2, modifiers: Modifiers, speed: Option<f64>) -> Self {
        Self::Handle {
            part,
            to,
            modifiers,
            speed,
        }
    }
    pub fn modifiers(&self) -> Modifiers {
        match self {
            Self::Move { modifiers, .. } | Self::Handle { modifiers, .. } => *modifiers,
        }
    }
    pub fn speed(&self) -> Option<f64> {
        match self {
            Self::Move { speed, .. } | Self::Handle { speed, .. } => *speed,
        }
    }
}

/// Text of an item that the canvas edits in place: what it reads and how
/// it is painted, so that the editor sits exactly over it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct EditableText {
    pub part: Part,
    pub text: SharedString,
    /// The anchor `paint` passes to [`Painter::text`], in item coordinates.
    pub at: DVec2,
    pub style: TextStyle,
    /// Set for text in a box, which the editor covers: it then takes
    /// several lines, Enter starts a new one and Esc or Ctrl+Enter commits.
    pub(crate) wrap: Option<Wrap>,
}

/// Lines in a box: wrapped at `width` with `padding` round them, both in
/// item units, `line_height` text sizes apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Wrap {
    pub width: f64,
    pub line_height: f64,
    pub padding: f64,
}

impl EditableText {
    pub fn new(part: Part, text: impl Into<SharedString>, at: DVec2, style: TextStyle) -> Self {
        Self {
            part,
            text: text.into(),
            at,
            style,
            wrap: None,
        }
    }
    /// Lines wrapped at `width` item units, `line_height` text sizes
    /// apart, in a box `padding` wider on every side.
    pub fn wrap(mut self, width: f64, line_height: f64, padding: f64) -> Self {
        self.wrap = Some(Wrap {
            width,
            line_height,
            padding,
        });
        self
    }
}

/// Anything a canvas can show: it reports its bounds, records itself into a
/// [`Painter`] and answers whether a point hits it, all in item coordinates.
/// The rest are optional: handles, constraints and snap points.
pub trait Item: 'static {
    fn bounds(&self) -> WorldRect;
    fn paint(&self, painter: &mut Painter, cx: &PaintCx);
    /// What `at` hits within `tolerance`; by default anywhere in the bounds.
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        let distance = self.bounds().distance(at);
        (distance <= tolerance).then(|| Hit::body(distance))
    }
    /// Shown while it is the only item selected; a multi-selection shows one box.
    fn handles(&self) -> Vec<Handle> {
        Vec::new()
    }
    /// The item with handle `part` dragged to `to`; `None` when it cannot reshape.
    fn with_handle(
        &self,
        _part: Part,
        _to: DVec2,
        _modifiers: Modifiers,
        _speed: Option<f64>,
    ) -> Option<std::sync::Arc<dyn Item>> {
        None
    }
    /// Restricts a proposed move or handle drag: a minimum size, a fixed
    /// aspect, a port kept on its edge. By default anything goes.
    fn constrain(&self, proposal: Proposal) -> Proposal {
        proposal
    }
    /// Points other items snap to; by default the corners and centre of its bounds.
    fn snap_points(&self) -> Vec<DVec2> {
        let bounds = self.bounds();
        let mut points = bounds.corners().to_vec();
        points.push(bounds.center());
        points
    }
    /// The text a double click, Enter or F2 edits at `part`, painted with
    /// [`Painter::text`] at its anchor and style; by default none.
    fn editable_text(&self, _part: Part) -> Option<EditableText> {
        None
    }
    /// How a selection box or lasso covers what it draws, stroke included,
    /// in item units; by default its bounds as a filled rectangle.
    fn cover(&self, region: &RegionCx) -> Cover {
        region.cover_rect(&self.bounds(), true, 0.)
    }
    /// How far what `cover` counts reaches past the bounds, such as half a
    /// stroke: selection regions look that far for the item.
    fn overhang(&self) -> Length {
        Length::World(0.)
    }
    /// Whether `paint` draws selection or hover itself; the canvas then
    /// lifts the item out of its tiles while either holds, and does not
    /// outline it.
    fn paints_state(&self) -> bool {
        false
    }
    /// Whether a selection draws a frame round it; items shown by their own
    /// handles alone, such as line endpoints, turn it off.
    fn framed(&self) -> bool {
        true
    }
    /// This item after the parent it is [linked](crate::CanvasView::link)
    /// to changed, or it changed itself: a note routes its leader to the
    /// shape again. `to_item` maps the parent's coordinates into this
    /// item's. `None`, the default, when nothing changes.
    fn on_linked_change(
        &self,
        _parent: &dyn Item,
        _to_item: DAffine2,
    ) -> Option<std::sync::Arc<dyn Item>> {
        None
    }
    /// This item with `text` in `part`, shown while it is typed so that a
    /// box refits and its leader follows at every keystroke; the edit
    /// itself still ends in [`CanvasEvent::TextEdited`](crate::CanvasEvent::TextEdited).
    /// `None`, the default, shows the item as it was until then.
    fn retyped(&self, _part: Part, _text: &str) -> Option<std::sync::Arc<dyn Item>> {
        None
    }
}

/// The first part of a shape's vertex handles; below it, its own parts.
pub const VERTEX_PART: u32 = 0x1_0000;

/// Corners then edges of a rectangle, as handle parts 1 to 8, with the
/// point each drags and the opposite point it keeps.
/// Half the width of `stroke`: how far it reaches past the outline it follows.
fn half_stroke(stroke: Option<&Stroke>) -> Length {
    match stroke.map(|s| s.width) {
        Some(Length::World(width)) => Length::World(width / 2.),
        Some(Length::Pixels(width)) => Length::Pixels(width / 2.),
        None => Length::World(0.),
    }
}

fn rect_handles(rect: &WorldRect) -> [(Part, DVec2, HandleCursor); 8] {
    let (a, b, c) = (rect.min, rect.max, rect.center());
    use HandleCursor::*;
    [
        (Part(1), a, ResizeDown),
        (Part(2), DVec2::new(b.x, a.y), ResizeUp),
        (Part(3), b, ResizeDown),
        (Part(4), DVec2::new(a.x, b.y), ResizeUp),
        (Part(5), DVec2::new(c.x, a.y), ResizeRow),
        (Part(6), DVec2::new(b.x, c.y), ResizeColumn),
        (Part(7), DVec2::new(c.x, b.y), ResizeRow),
        (Part(8), DVec2::new(a.x, c.y), ResizeColumn),
    ]
}

/// The handles of a rectangle's bounding box.
pub(crate) fn box_handles(rect: &WorldRect) -> Vec<Handle> {
    rect_handles(rect)
        .into_iter()
        .map(|(part, at, cursor)| Handle::new(part, at).cursor(cursor))
        .collect()
}

/// `rect` with box handle `part` dragged to `to`; Alt mirrors the moved
/// sides about the centre instead of keeping the opposite side.
pub(crate) fn drag_box(
    rect: &WorldRect,
    part: Part,
    to: DVec2,
    modifiers: Modifiers,
) -> Option<WorldRect> {
    let (mut min, mut max) = (rect.min, rect.max);
    match part.0 {
        1 => min = to,
        2 => (max.x, min.y) = (to.x, to.y),
        3 => max = to,
        4 => (min.x, max.y) = (to.x, to.y),
        5 => min.y = to.y,
        6 => max.x = to.x,
        7 => max.y = to.y,
        8 => min.x = to.x,
        _ => return None,
    }
    if modifiers.alt {
        let opposite = rect.center() * 2. - to;
        match part.0 {
            1 => max = opposite,
            2 => (min.x, max.y) = (opposite.x, opposite.y),
            3 => min = opposite,
            4 => (max.x, min.y) = (opposite.x, opposite.y),
            5 => max.y = opposite.y,
            6 => min.x = opposite.x,
            7 => min.y = opposite.y,
            8 => max.x = opposite.x,
            _ => {}
        }
    }
    Some(WorldRect::new(min, max))
}

fn shape_hit(
    outline: &[(Vec<DVec2>, bool)],
    filled: bool,
    at: DVec2,
    tolerance: f64,
) -> Option<Hit> {
    let mut nearest = f64::INFINITY;
    for (points, closed) in outline {
        if filled && *closed && polygon_contains(points, at) {
            return Some(Hit::body(0.));
        }
        let edges = points.windows(2).map(|w| (w[0], w[1]));
        let closing = closed.then(|| (*points.last().unwrap_or(&at), points[0]));
        for (a, b) in edges.chain(closing) {
            nearest = nearest.min(segment_distance(at, a, b));
        }
    }
    (nearest <= tolerance).then(|| Hit::body(nearest))
}

/// A rectangle, optionally rounded.
#[derive(Clone, Debug, PartialEq)]
pub struct Rect {
    pub rect: WorldRect,
    pub radius: f64,
    pub style: ShapeStyle,
}

impl Rect {
    pub fn new(rect: WorldRect, style: ShapeStyle) -> Self {
        Self {
            rect,
            radius: 0.,
            style,
        }
    }
    pub fn radius(mut self, radius: f64) -> Self {
        self.radius = radius;
        self
    }
}

impl Item for Rect {
    fn bounds(&self) -> WorldRect {
        self.rect
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        painter.rounded_rect(self.rect, self.radius, &self.style);
    }
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        if self.style.fill.is_some() || self.style.stroke.is_none() {
            let distance = self.rect.distance(at);
            return (distance <= tolerance).then(|| Hit::body(distance));
        }
        let edge = self.rect.distance(at).max(-inner_distance(&self.rect, at));
        (edge.abs() <= tolerance).then(|| Hit::body(edge.abs()))
    }
    fn overhang(&self) -> Length {
        half_stroke(self.style.stroke.as_ref())
    }
    fn cover(&self, region: &RegionCx) -> Cover {
        let filled = self.style.fill.is_some() || self.style.stroke.is_none();
        let half = region.half_width(self.style.stroke.as_ref());
        region.cover_rect(&self.rect, filled, half)
    }
    fn handles(&self) -> Vec<Handle> {
        box_handles(&self.rect)
    }
    fn with_handle(
        &self,
        part: Part,
        to: DVec2,
        modifiers: Modifiers,
        _speed: Option<f64>,
    ) -> Option<std::sync::Arc<dyn Item>> {
        let rect = drag_box(&self.rect, part, to, modifiers)?;
        Some(std::sync::Arc::new(Self {
            rect,
            ..self.clone()
        }))
    }
}

/// Minus the distance from a point inside a rectangle to its nearest edge.
fn inner_distance(rect: &WorldRect, at: DVec2) -> f64 {
    if !rect.contains(at) {
        return 0.;
    }
    -(at - rect.min).min(rect.max - at).min_element()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ellipse {
    pub center: DVec2,
    pub radii: DVec2,
    pub style: ShapeStyle,
}

impl Ellipse {
    pub fn new(center: DVec2, radii: DVec2, style: ShapeStyle) -> Self {
        Self {
            center,
            radii,
            style,
        }
    }
}

impl Item for Ellipse {
    fn bounds(&self) -> WorldRect {
        WorldRect::from_center(self.center, self.radii * 2.)
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        painter.ellipse(self.center, self.radii, &self.style);
    }
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        let d = (at - self.center) / self.radii.max(DVec2::splat(1e-12));
        let radial = d.length();
        // Distance along the ray, close enough for picking.
        let edge = (radial - 1.).abs() * self.radii.min_element();
        if self.style.fill.is_some() && radial <= 1. {
            return Some(Hit::body(0.));
        }
        (edge <= tolerance).then(|| Hit::body(edge))
    }
    fn overhang(&self) -> Length {
        half_stroke(self.style.stroke.as_ref())
    }
    fn cover(&self, region: &RegionCx) -> Cover {
        let ring: [DVec2; 32] = std::array::from_fn(|i| {
            let turn = i as f64 / 32. * std::f64::consts::TAU;
            self.center + DVec2::from_angle(turn) * self.radii
        });
        let half = region.half_width(self.style.stroke.as_ref());
        region.cover(&[(&ring, true)], self.style.fill.is_some(), half)
    }
    fn handles(&self) -> Vec<Handle> {
        box_handles(&self.bounds())
    }
    fn with_handle(
        &self,
        part: Part,
        to: DVec2,
        modifiers: Modifiers,
        _speed: Option<f64>,
    ) -> Option<std::sync::Arc<dyn Item>> {
        let rect = drag_box(&self.bounds(), part, to, modifiers)?;
        Some(std::sync::Arc::new(Self {
            center: rect.center(),
            radii: rect.size() / 2.,
            ..self.clone()
        }))
    }
}

/// Connected straight segments, open or closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Polyline {
    pub points: Vec<DVec2>,
    pub closed: bool,
    pub style: ShapeStyle,
}

impl Polyline {
    pub fn new(points: Vec<DVec2>, stroke: Stroke) -> Self {
        Self {
            points,
            closed: false,
            style: ShapeStyle::stroked(stroke),
        }
    }
    pub fn polygon(points: Vec<DVec2>, style: ShapeStyle) -> Self {
        Self {
            points,
            closed: true,
            style,
        }
    }
}

impl Item for Polyline {
    fn bounds(&self) -> WorldRect {
        WorldRect::from_points(self.points.iter().copied())
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        match (self.closed, &self.style.stroke) {
            (true, _) => painter.polygon(&self.points, &self.style),
            (false, Some(stroke)) => painter.polyline(&self.points, stroke),
            (false, None) => {}
        }
    }
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        let outline = [(self.points.clone(), self.closed)];
        let hit = shape_hit(&outline, self.style.fill.is_some(), at, tolerance)?;
        let segment = self
            .points
            .windows(2)
            .position(|w| segment_distance(at, w[0], w[1]) <= hit.distance + 1e-12);
        Some(Hit {
            part: Part(segment.map_or(0, |i| i as u32 + 1)),
            ..hit
        })
    }
    fn handles(&self) -> Vec<Handle> {
        let count = self.points.len();
        self.points
            .iter()
            .enumerate()
            .map(|(i, at)| {
                let handle = Handle::new(Part(VERTEX_PART + i as u32), *at)
                    .kind(HandleKind::Round)
                    .cursor(HandleCursor::Crosshair);
                let previous = match i {
                    0 if self.closed && count > 2 => Some(count - 1),
                    0 => (count > 1).then_some(1),
                    _ => Some(i - 1),
                };
                match previous {
                    Some(p) => handle.anchor(self.points[p]),
                    None => handle,
                }
            })
            .collect()
    }
    fn with_handle(
        &self,
        part: Part,
        to: DVec2,
        _modifiers: Modifiers,
        _speed: Option<f64>,
    ) -> Option<std::sync::Arc<dyn Item>> {
        let index = part.0.checked_sub(VERTEX_PART)? as usize;
        let mut points = self.points.clone();
        *points.get_mut(index)? = to;
        Some(std::sync::Arc::new(Self {
            points,
            ..self.clone()
        }))
    }
    fn snap_points(&self) -> Vec<DVec2> {
        self.points.clone()
    }
    fn overhang(&self) -> Length {
        half_stroke(self.style.stroke.as_ref())
    }
    fn cover(&self, region: &RegionCx) -> Cover {
        let filled = self.closed && self.style.fill.is_some();
        let half = region.half_width(self.style.stroke.as_ref());
        region.cover(&[(&self.points, self.closed)], filled, half)
    }
}

/// Any [`Path`] with a style.
#[derive(Clone, Debug, PartialEq)]
pub struct PathShape {
    pub path: Path,
    pub style: ShapeStyle,
}

impl PathShape {
    pub fn new(path: Path, style: ShapeStyle) -> Self {
        Self { path, style }
    }
}

impl Item for PathShape {
    fn bounds(&self) -> WorldRect {
        self.path.bounds()
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        painter.path(&self.path, &self.style);
    }
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        let outline = self.path.flatten(tolerance.max(1e-9) / 4.);
        shape_hit(&outline, self.style.fill.is_some(), at, tolerance)
    }
    fn overhang(&self) -> Length {
        half_stroke(self.style.stroke.as_ref())
    }
    fn cover(&self, region: &RegionCx) -> Cover {
        let outline = self.path.flatten((region.pixel() / 4.).max(1e-9));
        let contours: Vec<(&[DVec2], bool)> = outline
            .iter()
            .map(|(p, closed)| (&p[..], *closed))
            .collect();
        let half = region.half_width(self.style.stroke.as_ref());
        region.cover(&contours, self.style.fill.is_some(), half)
    }
}

/// One line of text at a point.
#[derive(Clone, Debug, PartialEq)]
pub struct Label {
    pub text: SharedString,
    pub at: DVec2,
    pub style: TextStyle,
}

impl Label {
    pub fn new(text: impl Into<SharedString>, at: DVec2, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            at,
            style,
        }
    }
}

impl Label {
    /// The corners of its line before shaping, turned by its angle, when
    /// its size is in world units; it is a point while sized in pixels.
    fn outline(&self) -> Option<(DAffine2, WorldRect)> {
        let Length::World(size) = self.style.size else {
            return None;
        };
        let width = 0.56 * size * self.text.chars().count() as f64;
        let style = &self.style;
        let origin = line_origin(DVec2::ZERO, style.align, style.baseline, size, width);
        let line = WorldRect::new(origin, origin + DVec2::new(width, line_height(size)));
        let angle = if style.upright { 0. } else { style.angle };
        Some((DAffine2::from_angle_translation(angle, self.at), line))
    }
}

impl Item for Label {
    fn bounds(&self) -> WorldRect {
        match self.outline() {
            Some((to_item, line)) => {
                WorldRect::from_points(line.corners().map(|c| to_item.transform_point2(c)))
            }
            None => WorldRect::new(self.at, self.at),
        }
    }
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        let distance = match self.outline() {
            Some((to_item, line)) => line.distance(to_item.inverse().transform_point2(at)),
            None => self.at.distance(at),
        };
        (distance <= tolerance).then(|| Hit::body(distance))
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        painter.text(self.text.clone(), self.at, &self.style);
    }
    fn cover(&self, region: &RegionCx) -> Cover {
        match self.outline() {
            Some((to_item, line)) => {
                let corners = line.corners().map(|c| to_item.transform_point2(c));
                region.cover(&[(&corners, true)], true, 0.)
            }
            None => region.cover(&[(&[self.at], false)], false, 0.),
        }
    }
    fn snap_points(&self) -> Vec<DVec2> {
        vec![self.at]
    }
    fn editable_text(&self, part: Part) -> Option<EditableText> {
        Some(EditableText::new(
            part,
            self.text.clone(),
            self.at,
            self.style.clone(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::{Length, Token};

    #[test]
    fn proposals_carry_the_gestures_modifiers() {
        let shift_alt = Modifiers::SHIFT.and(Modifiers::ALT);
        for (proposal, expected) in [
            (
                Proposal::move_by(DVec2::new(8., 3.), Modifiers::SHIFT, Some(12.)),
                Modifiers::SHIFT,
            ),
            (
                Proposal::move_by(DVec2::ZERO, Modifiers::NONE, None),
                Modifiers::NONE,
            ),
            (
                Proposal::handle(Part(3), DVec2::new(20., 20.), Modifiers::ALT, Some(3.)),
                Modifiers::ALT,
            ),
            (
                Proposal::handle(Part(3), DVec2::ZERO, shift_alt, None),
                shift_alt,
            ),
        ] {
            assert_eq!(proposal.modifiers(), expected, "{proposal:?}");
        }
        assert_eq!(
            Proposal::handle(Part(3), DVec2::ZERO, Modifiers::NONE, Some(3.)).speed(),
            Some(3.)
        );
        assert_eq!(
            Proposal::move_by(DVec2::ZERO, Modifiers::NONE, None).speed(),
            None
        );
        let placement =
            DAffine2::from_scale_angle_translation(DVec2::splat(2.), 0., DVec2::new(10., 10.));
        let item = Rect::new(
            WorldRect::new(DVec2::ZERO, DVec2::splat(10.)),
            ShapeStyle::filled(Token::Accent),
        );
        let world = crate::edit::constrain_world(
            &item,
            &placement,
            Proposal::move_by(DVec2::new(4., 6.), Modifiers::ALT, Some(7.)),
        );
        assert_eq!(
            world,
            Proposal::move_by(DVec2::new(4., 6.), Modifiers::ALT, Some(7.)),
            "a placed proposal keeps its modifiers and speed"
        );
        let world = crate::edit::constrain_world(
            &item,
            &placement,
            Proposal::handle(Part(3), DVec2::new(20., 20.), Modifiers::NONE, Some(7.)),
        );
        assert_eq!(world.speed(), Some(7.), "a placed handle keeps its speed");
    }

    #[test]
    fn handles_reshape_the_built_in_shapes() {
        let style = ShapeStyle::filled(Token::Accent);
        let unit = WorldRect::new(DVec2::ZERO, DVec2::splat(10.));
        let line = Polyline::new(
            vec![DVec2::ZERO, DVec2::new(10., 0.), DVec2::splat(10.)],
            Stroke::hairline(Token::Text),
        );
        let disc = Ellipse::new(DVec2::splat(5.), DVec2::splat(5.), style.clone());
        let to = DVec2::new(20., -4.);
        // (item, handles, part dragged, bounds after)
        let cases: [(&str, &dyn Item, usize, Part, WorldRect); 4] = [
            (
                "rect corner",
                &Rect::new(unit, style.clone()),
                8,
                Part(2),
                WorldRect::new(DVec2::new(0., -4.), DVec2::new(20., 10.)),
            ),
            (
                "rect edge",
                &Rect::new(unit, style.clone()),
                8,
                Part(6),
                WorldRect::new(DVec2::ZERO, DVec2::new(20., 10.)),
            ),
            (
                "ellipse",
                &disc,
                8,
                Part(3),
                WorldRect::new(DVec2::ZERO, to),
            ),
            (
                "polyline vertex",
                &line,
                3,
                Part(VERTEX_PART + 1),
                WorldRect::new(DVec2::new(0., -4.), DVec2::new(20., 10.)),
            ),
        ];
        for (name, item, count, part, bounds) in cases {
            let handles = item.handles();
            assert_eq!(handles.len(), count, "{name}");
            let moved = item
                .with_handle(part, to, Modifiers::NONE, None)
                .expect(name);
            assert_eq!(moved.bounds(), bounds, "{name}");
        }
        assert_eq!(
            line.handles()[2].anchor,
            Some(DVec2::new(10., 0.)),
            "the previous vertex"
        );
        assert!(
            line.with_handle(Part(1), to, Modifiers::NONE, None)
                .is_none(),
            "a segment is no handle"
        );
        let centred = Rect::new(unit, style.clone())
            .with_handle(Part(3), DVec2::new(15., 15.), Modifiers::ALT, None)
            .expect("alt corner");
        assert_eq!(
            centred.bounds(),
            WorldRect::new(DVec2::new(-5., -5.), DVec2::new(15., 15.)),
            "alt mirrors about the centre"
        );
    }

    #[test]
    fn shapes_answer_hits_by_fill_and_outline() {
        let fill = ShapeStyle::filled(Token::Accent);
        let line = ShapeStyle::stroked(Stroke::new(Token::Text, Length::World(1.)));
        let unit = WorldRect::new(DVec2::ZERO, DVec2::splat(10.));
        let items: Vec<(&str, Box<dyn Item>)> = vec![
            ("filled rect", Box::new(Rect::new(unit, fill.clone()))),
            ("outlined rect", Box::new(Rect::new(unit, line.clone()))),
            (
                "disc",
                Box::new(Ellipse::new(
                    DVec2::splat(5.),
                    DVec2::splat(5.),
                    fill.clone(),
                )),
            ),
            (
                "ring",
                Box::new(Ellipse::new(DVec2::splat(5.), DVec2::splat(5.), line)),
            ),
            (
                "polyline",
                Box::new(Polyline::new(
                    vec![DVec2::ZERO, DVec2::new(10., 0.), DVec2::splat(10.)],
                    Stroke::hairline(Token::Text),
                )),
            ),
            (
                "path",
                Box::new(PathShape::new(
                    Path::new()
                        .move_to(DVec2::ZERO)
                        .line_to(DVec2::new(10., 0.))
                        .line_to(DVec2::splat(10.))
                        .close(),
                    fill,
                )),
            ),
            (
                "label",
                Box::new(Label::new(
                    "Valve",
                    DVec2::ZERO,
                    TextStyle::default().size(Length::World(10.)),
                )),
            ),
            (
                "turned label",
                Box::new(Label::new(
                    "Valve",
                    DVec2::ZERO,
                    TextStyle::default()
                        .size(Length::World(10.))
                        .angle(std::f64::consts::FRAC_PI_2),
                )),
            ),
            (
                "pixel label",
                Box::new(Label::new("Valve", DVec2::ZERO, TextStyle::default())),
            ),
        ];
        let centre = DVec2::splat(5.);
        let near_edge = DVec2::new(10.5, 5.);
        let far = DVec2::splat(30.);
        // (item, point, tolerance, expected part)
        for (name, at, tolerance, expected) in [
            ("filled rect", centre, 0., Some(Part::BODY)),
            ("filled rect", near_edge, 1., Some(Part::BODY)),
            ("filled rect", far, 1., None),
            ("outlined rect", centre, 1., None),
            ("outlined rect", near_edge, 1., Some(Part::BODY)),
            ("disc", centre, 0., Some(Part::BODY)),
            ("disc", DVec2::new(9., 9.), 0.5, None),
            ("ring", centre, 1., None),
            ("ring", near_edge, 1., Some(Part::BODY)),
            ("polyline", DVec2::new(5., 0.2), 0.5, Some(Part(1))),
            ("polyline", DVec2::new(9.8, 6.), 0.5, Some(Part(2))),
            ("polyline", centre, 0.5, None),
            ("path", DVec2::new(8., 2.), 0., Some(Part::BODY)),
            ("path", DVec2::new(2., 8.), 0.5, None),
            ("label", DVec2::new(20., 3.), 0., Some(Part::BODY)),
            ("label", DVec2::new(40., 0.), 1., None),
            ("turned label", DVec2::new(-3., 20.), 0., Some(Part::BODY)),
            ("turned label", DVec2::new(20., 3.), 1., None),
            ("pixel label", DVec2::new(0.5, 0.), 1., Some(Part::BODY)),
            ("pixel label", DVec2::new(20., 3.), 1., None),
        ] {
            let item = &items.iter().find(|(n, _)| *n == name).unwrap().1;
            assert_eq!(
                item.hit(at, tolerance).map(|h| h.part),
                expected,
                "{name} at {at}"
            );
        }
    }
}
