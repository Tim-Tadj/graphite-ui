use crate::drawing::Painter;
use crate::geom::{WorldRect, polygon_contains, segment_distance};
use crate::paint::{Path, ShapeStyle, Stroke, TextStyle};
use glam::DVec2;
use graphite_ui::gpui_kit::SharedString;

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

/// What an item is painted for. A drawing is cached per item and level, so
/// it may not depend on anything else of the view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct PaintCx {
    /// The level of detail: 0 below the first of the `LodPolicy` zoom thresholds.
    pub lod: usize,
}

/// Anything a canvas can show: it reports its bounds, records itself into a
/// [`Painter`] and answers whether a point hits it, all in item coordinates.
pub trait Item: 'static {
    fn bounds(&self) -> WorldRect;
    fn paint(&self, painter: &mut Painter, cx: &PaintCx);
    /// What `at` hits within `tolerance`; by default anywhere in the bounds.
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        let distance = self.bounds().distance(at);
        (distance <= tolerance).then(|| Hit::body(distance))
    }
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
        match (self.closed, self.style.stroke) {
            (true, _) => painter.polygon(&self.points, &self.style),
            (false, Some(stroke)) => painter.polyline(&self.points, &stroke),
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

impl Item for Label {
    fn bounds(&self) -> WorldRect {
        WorldRect::new(self.at, self.at)
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        painter.text(self.text.clone(), self.at, &self.style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::{Length, Token};

    #[test]
    fn shapes_answer_hits_by_fill_and_outline() {
        let fill = ShapeStyle::filled(Token::Accent);
        let line = ShapeStyle::stroked(Stroke::new(Token::Text, Length::World(1.)));
        let unit = WorldRect::new(DVec2::ZERO, DVec2::splat(10.));
        let items: Vec<(&str, Box<dyn Item>)> = vec![
            ("filled rect", Box::new(Rect::new(unit, fill))),
            ("outlined rect", Box::new(Rect::new(unit, line))),
            (
                "disc",
                Box::new(Ellipse::new(DVec2::splat(5.), DVec2::splat(5.), fill)),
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
