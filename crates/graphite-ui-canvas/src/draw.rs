//! Drawing shapes by clicks and drags: the kinds, the items they become
//! and the tool that rubber-bands them on snapped points.
use crate::drawing::Painter;
use crate::geom::{WorldRect, circle_through, signed_area};
use crate::ink::{InkSample, fit_ink};
use crate::item::{Ellipse, Item, PaintCx, PathShape, Polyline, Rect};
use crate::layer::LayerId;
use crate::paint::{Length, Path, ShapeStyle, Stroke, Token};
use crate::snapping::{EDGE, SPACING};
use crate::state::{CanvasState, ItemKey, Space2d};
use crate::tools::snap_marks;
use crate::typed::{
    Constraint, EntryKey, Parse, Pill, TypedShown, Typing, fix, hold, plain_number,
};
use glam::DVec2;
use graphite_ui::gpui_kit::SharedString;
use graphite_ui::strings::Text;
use graphite_ui_view::{Button, Flow, Modifiers, SnapKind, Snapped, Tool, ToolEvent, ViewInput};
use std::sync::Arc;
use std::time::Duration;

/// Pixels a press moves before its release places the second point.
const DRAG: f64 = 4.;
/// Pixels from a loop's first point within which a click closes it, and
/// the radius of the ring that shows it.
const CLOSE_REACH: f64 = 8.;
const RING: f64 = 6.;
/// The size of a cloud's arcs in pixels where it is drawn.
const CLOUD_ARC: f64 = 14.;
/// The most arcs along one side of a cloud, whatever size is asked for.
const CLOUD_ARCS: f64 = 1024.;

/// What a placed point snaps to, strongest group first: points of the
/// content, then its lines, then the grid and the boxes of items.
const SNAP_ORDER: [&[SnapKind]; 3] = [
    &[
        SnapKind::ENDPOINT,
        SnapKind::INTERSECTION,
        SnapKind::MIDPOINT,
        SnapKind::CENTER,
        SnapKind::QUADRANT,
        SnapKind::TANGENT,
        SnapKind::VERTEX,
    ],
    &[SnapKind::PERPENDICULAR, SnapKind::NEAREST],
    &[SnapKind::GRID, EDGE, SPACING],
];

/// A shape the draw tool makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DrawKind {
    Line,
    /// An open path, finished by a double click or Enter.
    Polyline,
    /// A closed path, finished by a double click or Enter.
    Polygon,
    /// Between two opposite corners.
    Rectangle,
    /// Inside the box of two opposite corners.
    Ellipse,
    /// A circular arc from the first point to the second through the third.
    Arc,
    /// A closed path of outward arcs, as marks a revision.
    Cloud,
    /// The pointer's path while the button is held, smoothed.
    Freehand,
}

impl DrawKind {
    pub const ALL: [Self; 8] = [
        Self::Line,
        Self::Polyline,
        Self::Polygon,
        Self::Rectangle,
        Self::Ellipse,
        Self::Arc,
        Self::Cloud,
        Self::Freehand,
    ];
    /// The points that complete it; `None` for a path finished by hand.
    pub fn points(self) -> Option<usize> {
        match self {
            Self::Line | Self::Rectangle | Self::Ellipse => Some(2),
            Self::Arc => Some(3),
            _ => None,
        }
    }
    fn least(self) -> usize {
        match self {
            Self::Polygon | Self::Cloud => 3,
            _ => self.points().unwrap_or(2),
        }
    }
    pub fn label(self) -> Text {
        match self {
            Self::Line => Text::CanvasLine,
            Self::Polyline => Text::CanvasPolyline,
            Self::Polygon => Text::CanvasPolygon,
            Self::Rectangle => Text::CanvasRectangle,
            Self::Ellipse => Text::CanvasEllipse,
            Self::Arc => Text::CanvasArc,
            Self::Cloud => Text::CanvasCloud,
            Self::Freehand => Text::CanvasFreehand,
        }
    }
    /// The item of this kind through `points`, in world coordinates; `None`
    /// with too few. `unit` is the world length of a pixel where it was
    /// drawn, which sizes a cloud's arcs and smooths a freehand path.
    pub fn item(self, points: &[DVec2], style: &ShapeStyle, unit: f64) -> Option<Arc<dyn Item>> {
        if points.len() < self.least() {
            return None;
        }
        let stroke = || {
            let hairline = || Stroke::new(Token::Text, Length::Pixels(1.5));
            style.stroke.clone().unwrap_or_else(hairline)
        };
        let open = |path: Path| PathShape::new(path, ShapeStyle::stroked(stroke()));
        Some(match self {
            Self::Line | Self::Polyline => Arc::new(Polyline::new(points.to_vec(), stroke())),
            Self::Polygon => Arc::new(Polyline::polygon(points.to_vec(), style.clone())),
            Self::Rectangle => {
                let rect = WorldRect::new(points[0], points[1]);
                Arc::new(Rect::new(rect, style.clone()))
            }
            Self::Ellipse => {
                let rect = WorldRect::new(points[0], points[1]);
                Arc::new(Ellipse::new(rect.center(), rect.size() / 2., style.clone()))
            }
            Self::Arc => Arc::new(open(arc_through(points[0], points[2], points[1]))),
            Self::Cloud => Arc::new(PathShape::new(
                cloud_path(points, CLOUD_ARC * unit),
                style.clone(),
            )),
            Self::Freehand => {
                let samples: Vec<_> = points.iter().map(|p| InkSample::new(*p, 0.)).collect();
                Arc::new(open(fit_ink(&samples, unit)))
            }
        })
    }
}

/// The circular arc from `start` to `end` that passes through `through`; a
/// straight line when the three lie on one.
pub fn arc_through(start: DVec2, through: DVec2, end: DVec2) -> Path {
    use std::f64::consts::TAU;
    let Some((center, radius)) = circle_through(start, through, end) else {
        return Path::new().move_to(start).line_to(end);
    };
    let angle = |p: DVec2| (p - center).to_angle();
    let turn = |to: DVec2| (angle(to) - angle(start)).rem_euclid(TAU);
    let sweep = if turn(through) <= turn(end) {
        turn(end)
    } else {
        turn(end) - TAU
    };
    Path::new().arc(center, DVec2::splat(radius), angle(start), sweep)
}

/// A closed outline of arcs bulging out of the loop through `points`, each
/// about `arc` world units across.
pub fn cloud_path(points: &[DVec2], arc: f64) -> Path {
    let outward = if signed_area(points) >= 0. { -1. } else { 1. };
    let mut path = Path::new();
    for (i, from) in points.iter().enumerate() {
        let to = points[(i + 1) % points.len()];
        if i == 0 {
            path = path.move_to(*from);
        }
        let side = to - *from;
        let count = (side.length() / arc.max(f64::MIN_POSITIVE)).round();
        let count = count.clamp(1., CLOUD_ARCS);
        let chord = side / count;
        // Controls this far out give a bump as high as half the chord.
        let bulge = chord.perp() * outward * (2. / 3.);
        for step in 1..=count as usize {
            let (a, b) = (
                *from + chord * (step - 1) as f64,
                *from + chord * step as f64,
            );
            path = path.cubic_to(a + bulge, b + bulge, b);
        }
    }
    path.close()
}

/// A shape the draw tool finished, in world coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Drawn {
    pub kind: DrawKind,
    /// The points placed; for freehand, the pointer's path.
    pub points: Vec<DVec2>,
    /// The item the canvas added for it, when the tool has a layer.
    pub item: Option<ItemKey>,
    /// A freehand stroke joined to the item of the one before, `item`.
    pub joined: bool,
}

/// Points placed one by one on snapped positions, as the draw and measure
/// tools gather them, with the typed entry that can fix the next one.
pub(crate) struct Placing {
    pub points: Vec<DVec2>,
    pub hover: Option<DVec2>,
    /// Where the button went down, in canvas pixels.
    pub pressed: Option<DVec2>,
    pub snapped: Option<Snapped<DVec2>>,
    /// The angle Shift holds a direction to multiples of.
    pub angle_step: f64,
    /// Typing a number while a shape is in progress opens an entry.
    pub typed: bool,
    pub typing: Option<Typing>,
    pub parse: Parse,
    /// Shown after the typed length, as its unit.
    pub unit: SharedString,
    /// Real units to a canvas unit on each axis, for a typed length.
    pub per_unit: DVec2,
    /// The pointer and modifiers of the last placement, which a keystroke
    /// places again.
    pub pointer: Option<(DVec2, Modifiers)>,
    /// Ortho, polar tracking or a typed angle held the last placement.
    pub held: bool,
}

impl Default for Placing {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            hover: None,
            pressed: None,
            snapped: None,
            angle_step: std::f64::consts::FRAC_PI_4,
            typed: false,
            typing: None,
            parse: plain_number(),
            unit: SharedString::default(),
            per_unit: DVec2::ONE,
            pointer: None,
            held: false,
        }
    }
}

impl Placing {
    /// The world point under `position`, held in this order, the first
    /// that applies winning: a typed entry, Shift (to a square box from
    /// the last point when `boxed`, else to a step of the angle), a snap,
    /// then ortho or polar tracking.
    pub fn place(
        &mut self,
        position: DVec2,
        modifiers: Modifiers,
        boxed: bool,
        cx: &CanvasState,
    ) -> DVec2 {
        self.pointer = Some((position, modifiers));
        let world = cx.to_world(position);
        // A point of the content holds both axes before anything weaker
        // moves one of them off it.
        let snapped = SNAP_ORDER
            .iter()
            .map(|kinds| cx.snap(vec![world], kinds.to_vec()))
            .find(|snapped| snapped.used.iter().any(Option::is_some));
        let at = world + snapped.as_ref().map_or(DVec2::ZERO, |s| s.offset);
        self.held = false;
        let Some(&from) = self.points.last() else {
            self.snapped = snapped;
            return at;
        };
        let at = if modifiers.shift {
            self.snapped = None;
            constrain(boxed, from, at, self.angle_step)
        } else if snapped.is_some() {
            self.snapped = snapped;
            at
        } else {
            self.snapped = None;
            let (at, held) = hold(from, at, cx.ortho_lock, &cx.polar_angles);
            self.held = held;
            at
        };
        let fixed = self
            .typing
            .as_ref()
            .and_then(|t| t.constraints(&self.parse));
        match fixed {
            Some(fixed) if !fixed.is_empty() => {
                self.snapped = None;
                self.held |= fixed.iter().any(|c| matches!(c, Constraint::Angle(_)));
                fix(from, at, &fixed, self.per_unit)
            }
            _ => at,
        }
    }
    /// Places again under the last pointer, as a keystroke in the entry or
    /// a change of lock moves the free end.
    pub fn replace(&mut self, boxed: bool, cx: &CanvasState) {
        let pointer = self.pointer.or_else(|| {
            let from = self.points.last()?;
            Some((cx.to_screen(*from), Modifiers::NONE))
        });
        if let Some((position, modifiers)) = pointer {
            self.hover = Some(self.place(position, modifiers, boxed, cx));
        }
    }
    /// Adds a point, closes the entry and anchors the next one's snapping on it.
    pub fn add(&mut self, at: DVec2, cx: &mut CanvasState) {
        if self.points.last() != Some(&at) {
            self.points.push(at);
        }
        self.typing = None;
        cx.prepare_snapping(Some(at));
    }
    /// Text typed with a shape in progress: opens the entry or adds to it.
    pub fn type_text(&mut self, text: &str) -> bool {
        if !self.typed || self.points.is_empty() {
            return false;
        }
        match &mut self.typing {
            Some(typing) => typing.text(text),
            None => match Typing::open(text) {
                Some(typing) => self.typing = Some(typing),
                None => return false,
            },
        }
        true
    }
    /// A named key for the open entry.
    pub fn entry_key(&mut self, key: &str) -> EntryKey {
        let Some(typing) = &mut self.typing else {
            return EntryKey::Pass;
        };
        let done = typing.key(key, &self.parse);
        if done == EntryKey::Closed {
            self.typing = None;
        }
        done
    }
    /// The open entry fixes the next point.
    pub fn fixing(&self) -> bool {
        let fixed = self
            .typing
            .as_ref()
            .and_then(|t| t.constraints(&self.parse));
        fixed.is_some_and(|fixed| !fixed.is_empty())
    }
    /// The entry as the pill shows it.
    pub fn shown_entry(&self) -> Option<TypedShown> {
        Some(self.typing.as_ref()?.shown(&self.unit))
    }
    /// The points with the pointer's after them.
    pub fn shown(&self) -> Vec<DVec2> {
        let mut points = self.points.clone();
        points.extend(self.hover.filter(|h| points.last() != Some(h)));
        points
    }
    /// Takes the points and forgets the gesture.
    pub fn take(&mut self, cx: &mut CanvasState) -> Vec<DVec2> {
        (self.hover, self.pressed, self.snapped) = (None, None, None);
        self.typing = None;
        cx.set_overlay(None);
        cx.set_pill(None);
        cx.prepare_snapping(None);
        std::mem::take(&mut self.points)
    }
    /// Whether a release at `position` ends a press dragged from the first point.
    pub fn dragged(&mut self, position: DVec2) -> Option<bool> {
        let from = self.pressed.take()?;
        Some(self.points.len() == 1 && from.distance(position) > DRAG)
    }
}

/// `at` held to a square box from `from` when `boxed`, else to a direction
/// from it at a multiple of `step` radians.
fn constrain(boxed: bool, from: DVec2, at: DVec2, step: f64) -> DVec2 {
    let reach = at - from;
    if boxed {
        let side = reach.abs().max_element();
        let towards = |v: f64| if v < 0. { -side } else { side };
        return from + DVec2::new(towards(reach.x), towards(reach.y));
    }
    if step <= 0. || reach == DVec2::ZERO {
        return at;
    }
    let along = DVec2::from_angle((reach.to_angle() / step).round() * step);
    from + along * reach.dot(along)
}

/// How a draw tool turns presses into points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Gesture {
    /// Press, drag and release make the whole shape; a click makes nothing.
    Drag,
    /// A click places a point, and a press dragged from the first point
    /// places the second too; a cloud dragged so is a rectangle of arcs.
    #[default]
    Points,
    /// A drag makes the shape between press and release; a click makes one
    /// `default_size` world units across from the point, or about it with Alt.
    ClickOrDrag { default_size: DVec2 },
}

/// Whether a finished freehand stroke joins the item of the one before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Join {
    Not,
    /// The first stroke of a tool that joins: later ones fold into its step.
    First,
    Into(ItemKey),
}

/// Draws one kind of shape with the left button, by its [`Gesture`]: by
/// default a click places a point, a press dragged to its release places
/// two, and paths end on a double click, a right click, Enter or a click
/// on a loop's first point (a ring shows there in reach); Backspace takes
/// the last point back. Points snap, Shift holds a line to steps of an
/// angle and a box to a square, and Alt draws a box from its centre; a
/// freehand click is a dot. The shape is reported as `CanvasEvent::Drawn`, after the canvas added it to
/// the tool's layer as one history step.
pub struct DrawTool {
    kind: DrawKind,
    style: ShapeStyle,
    layer: Option<LayerId>,
    placing: Placing,
    gesture: Gesture,
    reposition: Option<String>,
    join: Option<Duration>,
    /// The pointer's last position, in pixels, and modifiers.
    last: Option<(DVec2, Modifiers)>,
    /// Seconds on the view's clock at the event being handled.
    now: f64,
    /// Alt holds the first point as the box's centre.
    centred: bool,
    /// The pointer is in reach of a loop's first point.
    closing: bool,
    /// The world point the shape was last moved to while the reposition key is held.
    moving: Option<DVec2>,
    /// A right press finished the shape, so its release is the tool's too.
    right: bool,
    /// Freehand strokes of the item being joined, and when the last ended.
    strokes: Vec<Vec<DVec2>>,
    ended: f64,
    joining: Option<ItemKey>,
}

impl DrawTool {
    pub fn new(kind: DrawKind) -> Self {
        Self {
            kind,
            style: ShapeStyle::stroked(Stroke::new(Token::Accent, Length::Pixels(1.5))),
            layer: None,
            placing: Placing::default(),
            gesture: Gesture::default(),
            reposition: None,
            join: None,
            last: None,
            now: 0.,
            centred: false,
            closing: false,
            moving: None,
            right: false,
            strokes: Vec::new(),
            ended: f64::NEG_INFINITY,
            joining: None,
        }
    }
    /// How the shape is drawn, in the preview and as an item.
    pub fn style(mut self, style: ShapeStyle) -> Self {
        self.style = style;
        self
    }
    /// The layer the canvas adds each finished shape to. Without one, or
    /// with `CanvasOptions::apply_edits` off, the shape is only reported.
    pub fn layer(mut self, layer: LayerId) -> Self {
        self.layer = Some(layer);
        self
    }
    /// The angle Shift holds lines to multiples of; 45 degrees by default.
    pub fn angle_step(mut self, radians: f64) -> Self {
        self.placing.angle_step = radians;
        self
    }
    /// A digit, sign, decimal separator or `<` typed mid-shape opens an
    /// entry beside the pointer that fixes the next segment's length in
    /// canvas units and angle in degrees (`5`, `5<45`, `<45`); Tab moves
    /// between them, Enter places the point, Esc closes the entry.
    pub fn typed_input(mut self, on: bool) -> Self {
        self.placing.typed = on && self.kind != DrawKind::Freehand;
        self
    }
    /// Reads the typed length, with any unit typed after it, in canvas
    /// units; plain numbers by default.
    pub fn typed_parse(mut self, parse: impl Fn(&str) -> Option<f64> + 'static) -> Self {
        self.placing.parse = Arc::new(parse);
        self
    }
    /// The unit shown faintly after the typed length.
    pub fn typed_unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.placing.unit = unit.into();
        self
    }
    pub fn gesture(mut self, gesture: Gesture) -> Self {
        self.gesture = gesture;
        self
    }
    /// While this key is held during a drag, the shape moves with the
    /// pointer instead of growing; released, the drag resumes.
    pub fn reposition_key(mut self, key: impl Into<String>) -> Self {
        self.reposition = Some(key.into());
        self
    }
    /// Freehand strokes begun within `within` of the last one's end join
    /// its item, as one history step with it.
    pub fn join_within(mut self, within: Duration) -> Self {
        self.join = Some(within);
        self
    }
    pub fn kind(&self) -> DrawKind {
        self.kind
    }
    fn is_box(&self) -> bool {
        matches!(self.kind, DrawKind::Rectangle | DrawKind::Ellipse)
    }
    /// A box between `a` and `b`, or about `a` while centred.
    fn span(&self, a: DVec2, b: DVec2) -> (DVec2, DVec2) {
        if self.centred {
            (a * 2. - b, b)
        } else {
            (a, b)
        }
    }
    /// The button is down and has moved far enough to be a drag.
    fn dragging(&self) -> bool {
        let pressed = self.placing.pressed.zip(self.last);
        pressed.is_some_and(|(from, (at, _))| from.distance(at) > DRAG)
    }
    /// The points of the shape: a box about its centre with Alt, and a
    /// cloud `dragged` from its first point as a rectangle.
    fn shape(&self, points: Vec<DVec2>, dragged: bool) -> Vec<DVec2> {
        match points[..] {
            [a, b] if self.is_box() => {
                let (a, b) = self.span(a, b);
                vec![a, b]
            }
            [a, b] if dragged && self.kind == DrawKind::Cloud => {
                let (a, b) = self.span(a, b);
                vec![a, DVec2::new(b.x, a.y), b, DVec2::new(a.x, b.y)]
            }
            _ => points,
        }
    }
    /// Whether a click at `position` closes the loop on its first point.
    fn closes(&self, position: DVec2, cx: &CanvasState) -> bool {
        let points = &self.placing.points;
        matches!(self.kind, DrawKind::Polygon | DrawKind::Cloud)
            && points.len() >= self.kind.least()
            && cx.to_screen(points[0]).distance(position) <= CLOSE_REACH
    }
    /// Places the free end under `position`, `dragged` from the first point.
    fn hover(&mut self, position: DVec2, modifiers: Modifiers, dragged: bool, cx: &CanvasState) {
        let cloud = self.kind == DrawKind::Cloud && dragged;
        self.centred = modifiers.alt && (self.is_box() || cloud);
        self.closing = self.closes(position, cx) && !self.placing.fixing();
        let at = if self.closing {
            self.placing.snapped = None;
            self.placing.points[0]
        } else {
            self.placing
                .place(position, modifiers, self.is_box() || cloud, cx)
        };
        self.placing.hover = Some(at);
    }
    /// Moves what is placed by `world` units and the press by `screen` pixels.
    fn shift(&mut self, world: DVec2, screen: DVec2) {
        for p in self
            .placing
            .points
            .iter_mut()
            .chain(&mut self.placing.hover)
        {
            *p += world;
        }
        if let Some(pressed) = &mut self.placing.pressed {
            *pressed += screen;
        }
    }
    fn show(&self, cx: &mut CanvasState) {
        let dragged = self.dragging() && self.placing.points.len() == 1;
        let points = self.shape(self.placing.shown(), dragged);
        let unit = cx.units_per_pixel();
        let mut painter = Painter::new();
        let whole = self.kind.item(&points, &self.style, unit);
        // Too few points for the shape yet: the path so far.
        let item = whole.or_else(|| DrawKind::Polyline.item(&points, &self.style, unit));
        if let Some(item) = item {
            item.paint(&mut painter, &PaintCx::default());
        }
        if let Some(snapped) = &self.placing.snapped {
            snap_marks(snapped, &mut painter);
        }
        if self.closing {
            painter.push_pixels(self.placing.points[0]);
            let ring = ShapeStyle::stroked(Stroke::new(Token::Accent, Length::Pixels(1.5)));
            painter.ellipse(DVec2::ZERO, DVec2::splat(RING), &ring);
            painter.pop_transform();
        }
        cx.set_overlay(Some(painter.finish()));
        // Markup tools show no readout, only an entry being typed (UI-MK-112).
        let entry = self.placing.shown_entry();
        let pill = self.placing.hover.filter(|_| entry.is_some());
        cx.set_pill(pill.map(|at| Pill {
            at,
            from: self.placing.points.last().copied(),
            lines: Vec::new(),
            entry,
        }));
    }
    /// Places the free end again under the pointer and shows it.
    fn replace(&mut self, cx: &mut CanvasState) {
        match self.last {
            Some((position, modifiers)) => {
                let dragged = self.dragging() && self.placing.points.len() == 1;
                self.hover(position, modifiers, dragged, cx);
            }
            None => self.placing.replace(self.is_box(), cx),
        }
        self.show(cx);
    }
    fn add(&mut self, at: DVec2, dragged: bool, cx: &mut CanvasState) {
        self.placing.add(at, cx);
        if self.kind.points() == Some(self.placing.points.len()) {
            self.finish(dragged, cx);
        }
    }
    /// Ends the gesture with the points placed, `dragged` from the first.
    fn finish(&mut self, dragged: bool, cx: &mut CanvasState) {
        let points = self.placing.take(cx);
        let points = self.shape(points, dragged);
        (self.closing, self.moving, self.centred) = (false, None, false);
        let unit = cx.units_per_pixel();
        if self.kind != DrawKind::Freehand {
            let Some(item) = self.kind.item(&points, &self.style, unit) else {
                return;
            };
            let drawn = Drawn {
                kind: self.kind,
                points,
                item: None,
                joined: false,
            };
            cx.request_draw(drawn, item, self.layer);
            return;
        }
        let Some(&first) = points.first() else {
            return;
        };
        // A click is a dot.
        let click = points.iter().all(|p| p.distance(first) <= DRAG * unit);
        let points = if click { vec![first] } else { points };
        if self.joining.is_none() {
            self.strokes.clear();
        }
        self.strokes.push(points.clone());
        self.ended = self.now;
        let mut path = Path::new();
        for stroke in &self.strokes {
            let part = match stroke[..] {
                [at] => Path::new()
                    .move_to(at + DVec2::X * unit)
                    .arc(at, DVec2::splat(unit), 0., std::f64::consts::TAU)
                    .close(),
                _ => {
                    let samples: Vec<_> = stroke.iter().map(|p| InkSample::new(*p, 0.)).collect();
                    fit_ink(&samples, unit)
                }
            };
            path.segs.extend(part.segs);
        }
        let stroke = self.style.stroke.clone();
        let stroke = stroke.unwrap_or_else(|| Stroke::new(Token::Text, Length::Pixels(1.5)));
        let item = Arc::new(PathShape::new(path, ShapeStyle::stroked(stroke)));
        let join = match self.joining.take() {
            Some(key) => Join::Into(key),
            None if self.join.is_some() => Join::First,
            None => Join::Not,
        };
        let drawn = Drawn {
            kind: self.kind,
            points,
            item: None,
            joined: matches!(join, Join::Into(_)),
        };
        cx.request_join(drawn, item, self.layer, join);
    }
    /// Starts a freehand stroke, joining the last one's item when it ended
    /// within the join time and is still there.
    fn begin_stroke(&mut self, cx: &CanvasState) {
        let within = self.join.map_or(-1., |d| d.as_secs_f64());
        let recent = !self.strokes.is_empty() && self.now - self.ended <= within;
        self.joining = cx
            .last_drawn
            .filter(|key| recent && cx.item(*key).is_some());
    }
}

impl Tool<Space2d> for DrawTool {
    fn id(&self) -> &str {
        "canvas.draw"
    }
    fn activate(&mut self, cx: &mut CanvasState) {
        cx.prepare_snapping(None);
    }
    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        let freehand = self.kind == DrawKind::Freehand;
        self.now = event.time;
        match &event.input {
            ViewInput::Move {
                position,
                modifiers,
            } => {
                let pressed = self.placing.pressed.is_some();
                let before = self.last.replace((*position, *modifiers));
                if let Some(from) = self.moving {
                    let to = cx.to_world(*position);
                    let screen = before.map_or(DVec2::ZERO, |(p, _)| *position - p);
                    self.shift(to - from, screen);
                    self.moving = Some(to);
                } else if freehand {
                    if pressed {
                        self.placing.points.push(cx.to_world(*position));
                    }
                } else {
                    let dragged = self.dragging() && self.placing.points.len() == 1;
                    self.hover(*position, *modifiers, dragged, cx);
                }
                self.show(cx);
                if pressed { Flow::Consumed } else { Flow::Pass }
            }
            ViewInput::Down {
                button: Button::Left,
                position,
                modifiers,
                clicks,
            } => {
                self.placing.pressed = Some(*position);
                self.last = Some((*position, *modifiers));
                if freehand {
                    self.begin_stroke(cx);
                    self.placing.points = vec![cx.to_world(*position)];
                } else if *clicks >= 2 && self.kind.points().is_none() || self.closes(*position, cx)
                {
                    self.finish(false, cx);
                } else {
                    self.hover(*position, *modifiers, false, cx);
                    let at = self.placing.hover.unwrap_or_else(|| cx.to_world(*position));
                    if self.gesture == Gesture::Points {
                        self.add(at, false, cx);
                    } else {
                        self.placing.add(at, cx);
                    }
                }
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                position,
                modifiers,
            } => {
                self.moving = None;
                let Some(dragged) = self.placing.dragged(*position) else {
                    return Flow::Pass;
                };
                self.last = Some((*position, *modifiers));
                if freehand {
                    self.finish(false, cx);
                    return Flow::Consumed;
                }
                let one = self.placing.points.len() == 1;
                match (self.gesture, dragged) {
                    (Gesture::Drag, false) => _ = self.placing.take(cx),
                    (Gesture::ClickOrDrag { default_size }, false) if one => {
                        self.centred = modifiers.alt;
                        let at = self.placing.points[0];
                        let size = if self.centred {
                            default_size / 2.
                        } else {
                            default_size
                        };
                        self.placing.points.push(at + size);
                        self.finish(true, cx);
                    }
                    (_, false) => {}
                    (gesture, true) => {
                        self.hover(*position, *modifiers, true, cx);
                        let at = self.placing.hover.take().unwrap_or_default();
                        if gesture == Gesture::Points && self.kind != DrawKind::Cloud {
                            self.add(at, true, cx);
                        } else {
                            self.placing.points.push(at);
                            self.finish(true, cx);
                        }
                    }
                }
                Flow::Consumed
            }
            ViewInput::Down {
                button: Button::Right,
                ..
            } if !freehand && self.kind.points().is_none() && !self.placing.points.is_empty() => {
                self.finish(false, cx);
                self.right = true;
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Right,
                ..
            } if std::mem::take(&mut self.right) => Flow::Consumed,
            ViewInput::KeyDown { key, .. }
                if self.reposition.as_deref() == Some(&**key)
                    && self.placing.pressed.is_some()
                    && !self.placing.points.is_empty() =>
            {
                if self.moving.is_none() {
                    self.moving = self.last.map(|(at, _)| cx.to_world(at));
                }
                Flow::Consumed
            }
            ViewInput::KeyUp { key }
                if self.moving.is_some() && self.reposition.as_deref() == Some(&**key) =>
            {
                self.moving = None;
                Flow::Consumed
            }
            ViewInput::Text(text) if self.placing.type_text(text) => {
                self.replace(cx);
                Flow::Consumed
            }
            ViewInput::KeyDown { key, .. } if self.placing.typing.is_some() => {
                match self.placing.entry_key(key) {
                    EntryKey::Pass => return Flow::Pass,
                    EntryKey::Edited | EntryKey::Closed => self.replace(cx),
                    EntryKey::Commit => {
                        self.replace(cx);
                        let at = self.placing.hover.unwrap_or_default();
                        self.add(at, false, cx);
                        if !self.placing.points.is_empty() {
                            self.show(cx);
                        }
                    }
                }
                Flow::Consumed
            }
            ViewInput::KeyDown { key, .. } if !self.placing.points.is_empty() => match &**key {
                "enter" => {
                    self.finish(false, cx);
                    Flow::Consumed
                }
                "backspace" => {
                    self.placing.points.pop();
                    cx.prepare_snapping(self.placing.points.last().copied());
                    self.show(cx);
                    Flow::Consumed
                }
                _ => Flow::Pass,
            },
            _ => Flow::Pass,
        }
    }
    fn view_changed(&mut self, cx: &mut CanvasState) {
        // The shape's free end stays under the pointer as the view moves.
        if self.kind != DrawKind::Freehand
            && self.moving.is_none()
            && self.placing.hover.is_some()
            && let (Some(position), Some((_, modifiers))) = (cx.pointer(), self.last)
        {
            self.last = Some((position, modifiers));
            let dragged = self.dragging() && self.placing.points.len() == 1;
            self.hover(position, modifiers, dragged, cx);
            self.show(cx);
        }
    }
    /// Closes an open typed entry first, keeping the shape; then drops it.
    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        if self.placing.typing.take().is_some() {
            self.replace(cx);
            return true;
        }
        (self.closing, self.moving, self.right) = (false, None, false);
        !self.placing.take(cx).is_empty()
    }
    fn deactivate(&mut self, cx: &mut CanvasState) {
        self.placing.typing = None;
        self.cancel(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_ui_view::View2d;
    use std::f64::consts::FRAC_PI_4;

    #[test]
    fn kinds_become_items_and_shift_holds_them() {
        let style = ShapeStyle::stroked(Stroke::hairline(Token::Text));
        let p = DVec2::new;
        let square = [p(0., 0.), p(40., 0.), p(40., 40.), p(0., 40.)];
        // (kind, points, bounds of the item; `None` when too few points)
        type Row<'a> = (DrawKind, &'a [DVec2], Option<[f64; 4]>);
        let rows: [Row; 10] = [
            (DrawKind::Line, &square[..2], Some([0., 0., 40., 0.])),
            (DrawKind::Line, &square[..1], None),
            (DrawKind::Polyline, &square[..3], Some([0., 0., 40., 40.])),
            (DrawKind::Polygon, &square[..2], None),
            (DrawKind::Polygon, &square, Some([0., 0., 40., 40.])),
            (
                DrawKind::Rectangle,
                &[p(30., 20.), p(10., 5.)],
                Some([10., 5., 30., 20.]),
            ),
            (
                DrawKind::Ellipse,
                &[p(0., 0.), p(40., 20.)],
                Some([0., 0., 40., 20.]),
            ),
            // A half circle of radius 20 below the chord.
            (
                DrawKind::Arc,
                &[p(0., 0.), p(40., 0.), p(20., 20.)],
                Some([0., 0., 40., 20.]),
            ),
            (DrawKind::Cloud, &square, Some([-9., -9., 49., 49.])),
            (DrawKind::Freehand, &square[..3], Some([0., 0., 40., 40.])),
        ];
        for (kind, points, expected) in rows {
            let bounds = kind.item(points, &style, 1.).map(|item| item.bounds());
            let Some([x0, y0, x1, y1]) = expected else {
                assert!(bounds.is_none(), "{kind:?}");
                continue;
            };
            let bounds = bounds.unwrap_or_else(|| panic!("{kind:?} has an item"));
            // Curves bound their control points, so they may reach further.
            let curved = [DrawKind::Arc, DrawKind::Cloud, DrawKind::Freehand];
            let slack = if curved.contains(&kind) { 8. } else { 1e-9 };
            let (min, max) = (p(x0, y0), p(x1, y1));
            assert!(
                (bounds.min - min).abs().max_element() <= slack
                    && (bounds.max - max).abs().max_element() <= slack,
                "{kind:?}: {bounds:?}"
            );
        }
        // Arcs of no size at all still end.
        assert!(cloud_path(&square, 0.).segs.len() <= 4 * CLOUD_ARCS as usize + 2);
        // (a box, pointer from the origin, where Shift holds it)
        for (boxed, at, held) in [
            (false, p(10., 1.), p(10., 0.)),
            (false, p(9., 10.), p(9.5, 9.5)),
            (false, p(-1., -7.), p(0., -7.)),
            (true, p(10., -4.), p(10., -10.)),
            (true, p(-3., 8.), p(-8., 8.)),
        ] {
            let got = constrain(boxed, DVec2::ZERO, at, FRAC_PI_4);
            assert!(got.distance(held) < 1e-9, "{at}: {got}");
        }
        // An arc bulges to the side its third point lies on.
        for (through, below) in [
            (p(20., 20.), true),
            (p(20., -20.), false),
            (p(20., 5.), true),
        ] {
            let bounds = arc_through(p(0., 0.), through, p(40., 0.)).bounds();
            assert_eq!(
                (bounds.max.y > 1., bounds.min.y < -1.),
                (below, !below),
                "{through}"
            );
        }
    }

    #[test]
    fn ui_mk_101_102_104_106_108_308_gestures_make_their_shapes() {
        use graphite_ui_view::Modifiers as M;
        let p = DVec2::new;
        let (a, b) = (p(10., 10.), p(50., 30.));
        let (none, alt) = (M::NONE, M::ALT);
        // A step: press (d), move (m), release (u), right press (r) and
        // the reposition key down (k) or up (K), at a world point.
        type Step = (char, DVec2, M);
        let click = |at: DVec2| [('d', at, none), ('u', at, none)];
        let drag = |from: DVec2, to: DVec2, m: M| [('d', from, m), ('m', to, m), ('u', to, m)];
        let size = Gesture::ClickOrDrag {
            default_size: p(30., 20.),
        };
        let triangle = [p(0., 0.), p(60., 0.), p(30., 40.)];
        let clicks: Vec<Step> = triangle.iter().flat_map(|t| click(*t)).collect();
        // (spec, kind, gesture, steps, points of the shape made)
        type Row = (
            &'static str,
            DrawKind,
            Gesture,
            Vec<Step>,
            Option<Vec<DVec2>>,
        );
        let rows: Vec<Row> = vec![
            (
                "101 click, move, click",
                DrawKind::Rectangle,
                Gesture::Points,
                [click(a).as_slice(), &[('m', b, none)], &click(b)].concat(),
                Some(vec![a, b]),
            ),
            (
                "101 press, drag, release",
                DrawKind::Rectangle,
                Gesture::Points,
                drag(a, b, none).to_vec(),
                Some(vec![a, b]),
            ),
            (
                "104 Alt from the centre",
                DrawKind::Rectangle,
                Gesture::Points,
                drag(a, b, alt).to_vec(),
                Some(vec![a * 2. - b, b]),
            ),
            (
                "102 a click is the default size",
                DrawKind::Ellipse,
                size,
                click(a).to_vec(),
                Some(vec![a, a + p(30., 20.)]),
            ),
            (
                "102 and 104 about the click with Alt",
                DrawKind::Ellipse,
                size,
                vec![('d', a, alt), ('u', a, alt)],
                Some(vec![a - p(15., 10.), a + p(15., 10.)]),
            ),
            (
                "a drag tool's click makes nothing",
                DrawKind::Line,
                Gesture::Drag,
                click(a).to_vec(),
                None,
            ),
            (
                "a drag tool's drag",
                DrawKind::Line,
                Gesture::Drag,
                drag(a, b, none).to_vec(),
                Some(vec![a, b]),
            ),
            (
                "106 right click finishes",
                DrawKind::Polygon,
                Gesture::Points,
                [clicks.as_slice(), &[('r', triangle[2], none)]].concat(),
                Some(triangle.to_vec()),
            ),
            (
                "106 a click on the first point closes",
                DrawKind::Polygon,
                Gesture::Points,
                [
                    clicks.as_slice(),
                    &[('m', p(3., 2.), none)],
                    &click(p(3., 2.)),
                ]
                .concat(),
                Some(triangle.to_vec()),
            ),
            (
                "308 a dragged cloud is a rectangle",
                DrawKind::Cloud,
                Gesture::Points,
                drag(a, b, none).to_vec(),
                Some(vec![a, p(b.x, a.y), b, p(a.x, b.y)]),
            ),
            (
                "305 a freehand click is a dot",
                DrawKind::Freehand,
                Gesture::Points,
                drag(a, a + p(1., 1.), none).to_vec(),
                Some(vec![a]),
            ),
            (
                "108 the held key moves the shape being dragged",
                DrawKind::Rectangle,
                Gesture::Points,
                vec![
                    ('d', a, none),
                    ('m', a + p(10., 0.), none),
                    ('k', a, none),
                    ('m', a + p(30., 20.), none),
                    ('K', a, none),
                    ('u', b, none),
                ],
                Some(vec![a + p(20., 20.), b]),
            ),
        ];
        for (spec, kind, gesture, steps, made) in rows {
            let mut cx = CanvasState::default().with_view(View2d::default(), p(400., 400.));
            cx.snap_enabled = false;
            let mut tool = DrawTool::new(kind).gesture(gesture).reposition_key("space");
            let mut ring = false;
            for (step, at, modifiers) in steps {
                let position = cx.to_screen(at);
                let input = match step {
                    'd' => ViewInput::Down {
                        button: Button::Left,
                        position,
                        modifiers,
                        clicks: 1,
                    },
                    'm' => ViewInput::Move {
                        position,
                        modifiers,
                    },
                    'u' => ViewInput::Up {
                        button: Button::Left,
                        position,
                        modifiers,
                    },
                    'r' => ViewInput::Down {
                        button: Button::Right,
                        position,
                        modifiers,
                        clicks: 1,
                    },
                    'k' => ViewInput::KeyDown {
                        key: "space".into(),
                        modifiers,
                    },
                    _ => ViewInput::KeyUp {
                        key: "space".into(),
                    },
                };
                let world = input.position().map(|p| cx.to_world(p));
                tool.event(
                    &ToolEvent {
                        input,
                        world,
                        time: 0.,
                    },
                    &mut cx,
                );
                ring |= tool.closing;
            }
            let got = cx.drawn.first().map(|d| d.0.points.clone());
            let near = |x: &[DVec2], y: &[DVec2]| {
                x.len() == y.len() && x.iter().zip(y).all(|(x, y)| x.distance(*y) < 1e-6)
            };
            match (&got, &made) {
                (Some(got), Some(made)) => assert!(near(got, made), "{spec}: {got:?}"),
                _ => assert_eq!(got, made, "{spec}"),
            }
            assert_eq!(ring, spec.contains("closes"), "{spec}: the closing ring");
        }
    }
}
