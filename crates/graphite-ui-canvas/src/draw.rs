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
use glam::DVec2;
use graphite_ui::strings::Text;
use graphite_ui_view::{Button, Flow, Modifiers, SnapKind, Snapped, Tool, ToolEvent, ViewInput};
use std::sync::Arc;

/// Pixels a press moves before its release places the second point.
const DRAG: f64 = 4.;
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
}

/// Points placed one by one on snapped positions, as the draw and measure
/// tools gather them.
pub(crate) struct Placing {
    pub points: Vec<DVec2>,
    pub hover: Option<DVec2>,
    /// Where the button went down, in canvas pixels.
    pub pressed: Option<DVec2>,
    pub snapped: Option<Snapped<DVec2>>,
    /// The angle Shift holds a direction to multiples of.
    pub angle_step: f64,
}

impl Default for Placing {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            hover: None,
            pressed: None,
            snapped: None,
            angle_step: std::f64::consts::FRAC_PI_4,
        }
    }
}

impl Placing {
    /// The snapped world point under `position`; Shift holds it to a square
    /// box from the last point when `boxed`, else to a step of the angle.
    pub fn place(
        &mut self,
        position: DVec2,
        modifiers: Modifiers,
        boxed: bool,
        cx: &CanvasState,
    ) -> DVec2 {
        let world = cx.to_world(position);
        // A point of the content holds both axes before anything weaker
        // moves one of them off it.
        let snapped = SNAP_ORDER
            .iter()
            .map(|kinds| cx.snap(vec![world], kinds.to_vec()))
            .find(|snapped| snapped.used.iter().any(Option::is_some));
        let at = world + snapped.as_ref().map_or(DVec2::ZERO, |s| s.offset);
        self.snapped = snapped;
        match self.points.last() {
            Some(&from) if modifiers.shift => {
                self.snapped = None;
                constrain(boxed, from, at, self.angle_step)
            }
            _ => at,
        }
    }
    /// Adds a point and anchors the next one's snapping on it.
    pub fn add(&mut self, at: DVec2, cx: &mut CanvasState) {
        if self.points.last() != Some(&at) {
            self.points.push(at);
        }
        cx.prepare_snapping(Some(at));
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
        cx.set_overlay(None);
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

/// Draws one kind of shape with the left button: a click places a point,
/// a press dragged to its release places two, and paths end on a double
/// click or Enter; Backspace takes the last point back. Points snap, and
/// Shift holds a line to steps of an angle and a box to a square. The
/// shape is reported as `CanvasEvent::Drawn`, after the canvas added it to
/// the tool's layer as one history step.
pub struct DrawTool {
    kind: DrawKind,
    style: ShapeStyle,
    layer: Option<LayerId>,
    placing: Placing,
}

impl DrawTool {
    pub fn new(kind: DrawKind) -> Self {
        Self {
            kind,
            style: ShapeStyle::stroked(Stroke::new(Token::Accent, Length::Pixels(1.5))),
            layer: None,
            placing: Placing::default(),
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
    pub fn kind(&self) -> DrawKind {
        self.kind
    }
    fn boxed(&self) -> bool {
        matches!(self.kind, DrawKind::Rectangle | DrawKind::Ellipse)
    }
    fn show(&self, cx: &mut CanvasState) {
        let points = self.placing.shown();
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
        cx.set_overlay(Some(painter.finish()));
    }
    fn add(&mut self, at: DVec2, cx: &mut CanvasState) {
        self.placing.add(at, cx);
        if self.kind.points() == Some(self.placing.points.len()) {
            self.finish(cx);
        }
    }
    fn finish(&mut self, cx: &mut CanvasState) {
        let points = self.placing.take(cx);
        let unit = cx.units_per_pixel();
        let Some(item) = self.kind.item(&points, &self.style, unit) else {
            return;
        };
        let drawn = Drawn {
            kind: self.kind,
            points,
            item: None,
        };
        cx.request_draw(drawn, item, self.layer);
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
        let boxed = self.boxed();
        match &event.input {
            ViewInput::Move {
                position,
                modifiers,
            } => {
                let pressed = self.placing.pressed.is_some();
                if freehand {
                    if pressed {
                        self.placing.points.push(cx.to_world(*position));
                    }
                } else {
                    let at = self.placing.place(*position, *modifiers, boxed, cx);
                    self.placing.hover = Some(at);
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
                if freehand {
                    self.placing.points = vec![cx.to_world(*position)];
                } else if *clicks >= 2 && self.kind.points().is_none() {
                    self.finish(cx);
                } else {
                    let at = self.placing.place(*position, *modifiers, boxed, cx);
                    self.add(at, cx);
                }
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                position,
                modifiers,
            } => {
                let Some(dragged) = self.placing.dragged(*position) else {
                    return Flow::Pass;
                };
                if freehand {
                    self.finish(cx);
                } else if dragged {
                    let at = self.placing.place(*position, *modifiers, boxed, cx);
                    self.add(at, cx);
                }
                Flow::Consumed
            }
            ViewInput::KeyDown { key, .. } if !self.placing.points.is_empty() => match &**key {
                "enter" => {
                    self.finish(cx);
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
    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        !self.placing.take(cx).is_empty()
    }
    fn deactivate(&mut self, cx: &mut CanvasState) {
        self.cancel(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
