//! Measurements on the canvas as plain `f64` data the application owns,
//! the scale and the unit format that turn them into readings, and the
//! tool that places them on snapped points.
use crate::draw::Placing;
use crate::drawing::Painter;
use crate::geom::{circle_through, signed_area};
use crate::paint::{Length, Paint, Path, ShapeStyle, Stroke, TextStyle, Token};
use crate::segments::{Loop, loop_pick};
use crate::state::{CanvasEvent, CanvasState, Space2d};
use crate::tools::snap_marks;
use crate::typed::{Constraint, EntryKey, Pill, page_angle};
use glam::DVec2;
use graphite_ui::IconNamed;
use graphite_ui::gpui_kit::SharedString;
use graphite_ui::strings::Text;
use graphite_ui_view::{Button, Flow, Tool, ToolEvent, ViewInput};
use std::sync::Arc;

/// What a measurement reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MeasureKind {
    /// Between two points.
    Length,
    /// Along a path, finished by a double click or Enter.
    Polyline,
    /// Inside a closed loop less its holes, finished by a double click or Enter.
    Area,
    /// Around a closed loop and its holes, finished the same way.
    Perimeter,
    /// At the middle of three points.
    Angle,
    /// Of the circle through three points.
    Radius,
    /// The number of points placed, finished by a double click or Enter.
    Count,
}

impl MeasureKind {
    pub const ALL: [Self; 7] = [
        Self::Length,
        Self::Polyline,
        Self::Area,
        Self::Perimeter,
        Self::Angle,
        Self::Radius,
        Self::Count,
    ];
    /// The points that complete it; `None` for one finished by hand.
    pub fn points(self) -> Option<usize> {
        match self {
            Self::Length => Some(2),
            Self::Angle | Self::Radius => Some(3),
            _ => None,
        }
    }
    fn least(self) -> usize {
        match self {
            Self::Area | Self::Perimeter => 3,
            Self::Count => 1,
            _ => self.points().unwrap_or(2),
        }
    }
    fn closed(self) -> bool {
        matches!(self, Self::Area | Self::Perimeter)
    }
    pub fn label(self) -> Text {
        match self {
            Self::Length => Text::CanvasLength,
            Self::Polyline => Text::CanvasPolylineLength,
            Self::Area => Text::CanvasArea,
            Self::Perimeter => Text::CanvasPerimeter,
            Self::Angle => Text::CanvasAngle,
            Self::Radius => Text::CanvasRadius,
            Self::Count => Text::CanvasCount,
        }
    }
}

/// The scale of a sheet: real units per canvas unit along each axis, as a
/// drawing at 1:100 or a scan stretched one way has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    pub per_unit: DVec2,
}

impl Default for Calibration {
    fn default() -> Self {
        Self::uniform(1.)
    }
}

impl Calibration {
    pub fn uniform(per_unit: f64) -> Self {
        Self::new(DVec2::splat(per_unit))
    }
    pub fn new(per_unit: DVec2) -> Self {
        Self { per_unit }
    }
    /// The uniform scale at which the canvas points `a` and `b` are
    /// `length` real units apart; `None` when they coincide.
    pub fn from_known(a: DVec2, b: DVec2, length: f64) -> Option<Self> {
        let apart = a.distance(b);
        (apart > 0.).then(|| Self::uniform(length / apart))
    }
    /// A canvas point in real units.
    pub fn apply(&self, point: DVec2) -> DVec2 {
        point * self.per_unit
    }
}

/// Writes readings: the application's units, such as feet and inches.
pub trait UnitFormat {
    fn length(&self, value: f64) -> String;
    fn area(&self, value: f64) -> String;
    fn angle(&self, radians: f64) -> String {
        format!("{:.1}°", radians.to_degrees())
    }
    fn count(&self, count: usize) -> String {
        count.to_string()
    }
}

/// Decimal readings with a unit after them, squared for areas.
#[derive(Clone, Debug, PartialEq)]
pub struct DecimalUnits {
    pub unit: SharedString,
    pub places: usize,
}

impl DecimalUnits {
    pub fn new(unit: impl Into<SharedString>, places: usize) -> Self {
        Self {
            unit: unit.into(),
            places,
        }
    }
    fn with(&self, value: f64, suffix: &str) -> String {
        let places = self.places;
        match &*self.unit {
            "" => format!("{value:.places$}"),
            unit => format!("{value:.places$} {unit}{suffix}"),
        }
    }
}

impl Default for DecimalUnits {
    fn default() -> Self {
        Self::new("", 2)
    }
}

impl UnitFormat for DecimalUnits {
    fn length(&self, value: f64) -> String {
        self.with(value, "")
    }
    fn area(&self, value: f64) -> String {
        self.with(value, "²")
    }
}

/// A measurement in canvas coordinates; its readings take the scale.
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    pub kind: MeasureKind,
    pub points: Vec<DVec2>,
    /// Loops cut out of an area, and added to a perimeter.
    pub holes: Vec<Vec<DVec2>>,
}

fn along(points: &[DVec2], closed: bool, scale: &Calibration) -> f64 {
    let sides = points.len().saturating_sub(usize::from(!closed));
    (0..sides)
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            scale.apply(a).distance(scale.apply(b))
        })
        .sum()
}

impl Measurement {
    pub fn new(kind: MeasureKind, points: impl Into<Vec<DVec2>>) -> Self {
        Self {
            kind,
            points: points.into(),
            holes: Vec::new(),
        }
    }
    pub fn hole(mut self, points: impl Into<Vec<DVec2>>) -> Self {
        self.holes.push(points.into());
        self
    }
    pub fn is_complete(&self) -> bool {
        match self.kind.points() {
            Some(n) => self.points.len() == n,
            None => self.points.len() >= self.kind.least(),
        }
    }
    /// The length along the points, in real units.
    pub fn length(&self, scale: &Calibration) -> f64 {
        along(&self.points, false, scale)
    }
    /// The length around the closed loop and every hole.
    pub fn perimeter(&self, scale: &Calibration) -> f64 {
        let holes = self.holes.iter().map(|hole| along(hole, true, scale));
        along(&self.points, true, scale) + holes.sum::<f64>()
    }
    /// The area of the closed loop less its holes.
    pub fn area(&self, scale: &Calibration) -> f64 {
        let unit = (scale.per_unit.x * scale.per_unit.y).abs();
        let holes = self.holes.iter().map(|hole| signed_area(hole).abs());
        (signed_area(&self.points).abs() - holes.sum::<f64>()).max(0.) * unit
    }
    /// Radians at the middle of three points.
    pub fn angle(&self, scale: &Calibration) -> Option<f64> {
        let [p, vertex, q] = self.points[..] else {
            return None;
        };
        let (a, b) = (scale.apply(p - vertex), scale.apply(q - vertex));
        (a.length() > 0. && b.length() > 0.).then(|| a.angle_to(b).abs())
    }
    /// The radius of the circle through three points.
    pub fn radius(&self, scale: &Calibration) -> Option<f64> {
        let [a, b, c] = self.points[..] else {
            return None;
        };
        circle_through(scale.apply(a), scale.apply(b), scale.apply(c)).map(|circle| circle.1)
    }
    /// The reading as a number: a length, an area, radians or a count.
    pub fn value(&self, scale: &Calibration) -> Option<f64> {
        match self.kind {
            MeasureKind::Length | MeasureKind::Polyline => Some(self.length(scale)),
            MeasureKind::Area => Some(self.area(scale)),
            MeasureKind::Perimeter => Some(self.perimeter(scale)),
            MeasureKind::Angle => self.angle(scale),
            MeasureKind::Radius => self.radius(scale),
            MeasureKind::Count => Some(self.points.len() as f64),
        }
    }
    /// The reading as `format` writes it; empty while it has none.
    pub fn readout(&self, scale: &Calibration, format: &dyn UnitFormat) -> String {
        let Some(value) = self.value(scale) else {
            return String::new();
        };
        match self.kind {
            MeasureKind::Area => format.area(value),
            MeasureKind::Angle => format.angle(value),
            MeasureKind::Radius => format!("R {}", format.length(value)),
            MeasureKind::Count => format.count(self.points.len()),
            _ => format.length(value),
        }
    }
    /// Its lines, points and reading, as the tool shows them; for an
    /// overlay or an item of the application's own.
    pub fn paint(&self, painter: &mut Painter, scale: &Calibration, format: &dyn UnitFormat) {
        self.paint_parts(painter, scale, Some(format));
    }
    /// The point placed last: the end of its last loop.
    pub fn last_point(&self) -> Option<DVec2> {
        self.holes.last().unwrap_or(&self.points).last().copied()
    }
    /// Its lines and points, and the reading when `format` writes one.
    fn paint_parts(
        &self,
        painter: &mut Painter,
        scale: &Calibration,
        format: Option<&dyn UnitFormat>,
    ) {
        let Some(&first) = self.points.first() else {
            return;
        };
        let stroke = Stroke::new(Token::Accent, Length::Pixels(1.5));
        let n = self.points.len();
        let mut label = (self.points[n - 1] + self.points[n.saturating_sub(2)]) / 2.;
        match self.kind {
            MeasureKind::Area | MeasureKind::Perimeter if n > 2 => {
                let mut path = Path::new().fill_even_odd(true);
                for ring in std::iter::once(&self.points).chain(&self.holes) {
                    for (i, point) in ring.iter().enumerate() {
                        path = if i == 0 {
                            path.move_to(*point)
                        } else {
                            path.line_to(*point)
                        };
                    }
                    path = path.close();
                }
                let fill = Paint::Faded(Token::Accent, 0.12);
                painter.path(&path, &ShapeStyle::filled(fill).stroke(stroke.clone()));
                label = self.points.iter().sum::<DVec2>() / n as f64;
            }
            MeasureKind::Radius if n == 3 => {
                let [a, b, c] = [self.points[0], self.points[1], self.points[2]];
                if let Some((center, radius)) = circle_through(a, b, c) {
                    let ring = ShapeStyle::stroked(stroke.clone());
                    painter.ellipse(center, DVec2::splat(radius), &ring);
                    painter.line(center, a, &stroke);
                    label = (center + a) / 2.;
                }
            }
            MeasureKind::Count => label = self.points[n - 1],
            MeasureKind::Angle => {
                painter.polyline(&self.points, &stroke);
                label = self.points.get(1).copied().unwrap_or(first);
            }
            _ => painter.polyline(&self.points, &stroke),
        }
        let dot = ShapeStyle::filled(Token::Accent);
        for point in self.points.iter().chain(self.holes.iter().flatten()) {
            painter.push_pixels(*point);
            painter.ellipse(DVec2::ZERO, DVec2::splat(3.), &dot);
            painter.pop_transform();
        }
        let Some(format) = format else {
            return;
        };
        let reading = self.readout(scale, format);
        if !reading.is_empty() && (n > 1 || self.kind == MeasureKind::Count) {
            painter.push_pixels(label);
            let style = TextStyle::default()
                .size(Length::Pixels(12.))
                .paint(Token::Text);
            painter.text(reading, DVec2::new(8., -8.), &style);
            painter.pop_transform();
        }
    }
}

/// The measurement being placed, as a readout callback sees it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Progress {
    /// The points so far with the free end after them.
    pub measurement: Measurement,
    /// The live segment, from the last point placed to the free end.
    pub segment: Option<(DVec2, DVec2)>,
    /// The live segment's length in real units.
    pub length: f64,
    /// Its direction in degrees counter-clockwise from +X on the page.
    pub angle: f64,
    /// Ortho, polar tracking or a typed angle holds the direction, so the
    /// readout shows the angle with the length (UI-ME-305).
    pub held: bool,
    /// What the open typed entry fixes; empty while none parses.
    pub fixed: Vec<Constraint>,
    pub scale: Calibration,
}

/// One line of the readout beside the pointer: a kind glyph and its text.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadoutLine {
    /// The glyph's icon path.
    pub glyph: Option<SharedString>,
    pub text: SharedString,
}

/// The readout beside the pointer, at most two lines in use: the live
/// segment, then the result so far. A typed entry takes the first line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readout {
    pub lines: Vec<ReadoutLine>,
}

impl Readout {
    pub fn new() -> Self {
        Self::default()
    }
    /// A line led by a kind glyph.
    pub fn line(mut self, glyph: impl IconNamed, text: impl Into<SharedString>) -> Self {
        self.lines.push(ReadoutLine {
            glyph: Some(glyph.path()),
            text: text.into(),
        });
        self
    }
    /// A line of text alone.
    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.lines.push(ReadoutLine {
            glyph: None,
            text: text.into(),
        });
        self
    }
}

type ReadoutFn = Arc<dyn Fn(&Progress) -> Readout>;

/// Places a [`Measurement`] by clicks on snapped points, rubber-banding to
/// the pointer with a live reading, and reports it as
/// `CanvasEvent::Measured`. Shift holds a side to steps of an angle and
/// Backspace takes the last point back. Closing a loop with Alt held keeps
/// the measurement open for a hole. With [`Self::typed_input`], a number
/// typed mid-shape fixes the next segment's length and angle.
pub struct MeasureTool {
    kind: MeasureKind,
    scale: Calibration,
    format: Arc<dyn UnitFormat>,
    readout: Option<ReadoutFn>,
    start: Option<DVec2>,
    /// Loops already closed: the outline, then holes.
    loops: Vec<Vec<DVec2>>,
    placing: Placing,
    picked: Option<Loop>,
}

impl MeasureTool {
    pub fn new(kind: MeasureKind) -> Self {
        Self {
            kind,
            scale: Calibration::default(),
            format: Arc::new(DecimalUnits::default()),
            readout: None,
            start: None,
            loops: Vec::new(),
            placing: Placing::default(),
            picked: None,
        }
    }
    /// The scale of the sheet measured on; a typed length is in its units.
    pub fn scale(mut self, scale: Calibration) -> Self {
        self.scale = scale;
        self.placing.per_unit = scale.per_unit;
        self
    }
    /// How the live reading is written.
    pub fn format(mut self, format: Arc<dyn UnitFormat>) -> Self {
        self.format = format;
        self
    }
    /// Shows `readout` beside the pointer in place of the reading drawn
    /// on the line, called on each pointer move and keystroke.
    pub fn readout(mut self, readout: impl Fn(&Progress) -> Readout + 'static) -> Self {
        self.readout = Some(Arc::new(readout));
        self
    }
    /// A digit, sign, decimal separator or `<` typed mid-shape opens an
    /// entry beside the pointer: `5`, `5<45` or `<45`; Tab moves between
    /// length and angle, Enter places the point, Esc closes the entry.
    pub fn typed_input(mut self, on: bool) -> Self {
        self.placing.typed = on;
        self
    }
    /// Reads the typed length, with any unit typed after it, in the
    /// scale's real units; plain numbers by default.
    pub fn typed_parse(mut self, parse: impl Fn(&str) -> Option<f64> + 'static) -> Self {
        self.placing.parse = Arc::new(parse);
        self
    }
    /// The unit shown faintly after the typed length.
    pub fn typed_unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.placing.unit = unit.into();
        self
    }
    /// Starts with `point` placed, as the next measurement of a run starts
    /// where the last one ended (UI-ME-307).
    pub fn start_from(mut self, point: DVec2) -> Self {
        self.start = Some(point);
        self
    }
    /// The angle Shift holds sides to multiples of; 45 degrees by default.
    pub fn angle_step(mut self, radians: f64) -> Self {
        self.placing.angle_step = radians;
        self
    }
    pub fn kind(&self) -> MeasureKind {
        self.kind
    }
    /// The measurement with `current` as the loop being placed.
    fn measurement(&self, current: Vec<DVec2>) -> Measurement {
        let mut loops = self.loops.clone();
        if !current.is_empty() {
            loops.push(current);
        }
        let mut loops = loops.into_iter();
        Measurement {
            kind: self.kind,
            points: loops.next().unwrap_or_default(),
            holes: loops.collect(),
        }
    }
    /// The measurement so far as the readout sees it.
    fn progress(&self, measurement: Measurement) -> Progress {
        let segment = self.placing.points.last().copied().zip(self.placing.hover);
        let reach = segment.map_or(DVec2::ZERO, |(a, b)| b - a);
        let typing = self.placing.typing.as_ref();
        let fixed = typing
            .and_then(|t| t.constraints(&self.placing.parse))
            .unwrap_or_default();
        // A typed angle stands even while the segment has no length.
        let angle = fixed.iter().find_map(|c| match c {
            Constraint::Angle(degrees) => Some(*degrees),
            Constraint::Length(_) => None,
        });
        Progress {
            measurement,
            segment,
            length: self.scale.apply(reach).length(),
            angle: angle.unwrap_or_else(|| page_angle(reach)),
            held: self.placing.held,
            fixed,
            scale: self.scale,
        }
    }
    /// The loop of drawing lines at `at`, while an Area has nothing placed.
    fn pick(&mut self, at: DVec2, cx: &CanvasState) {
        self.picked = (self.kind == MeasureKind::Area
            && self.placing.points.is_empty()
            && self.loops.is_empty())
        .then(|| loop_pick(&cx.segments, at, cx.snap_radius * cx.units_per_pixel()))
        .flatten();
    }
    fn take_picked(&mut self, found: Loop, cx: &mut CanvasState) {
        self.picked = None;
        let measurement = Measurement::new(self.kind, found.points);
        if measurement.is_complete()
            && let Some(last) = measurement.last_point()
        {
            cx.emit(CanvasEvent::Measured { measurement, last });
            cx.finish_tool(None);
        }
    }
    fn show(&self, cx: &mut CanvasState) {
        let mut painter = Painter::new();
        let measurement = self.measurement(self.placing.shown());
        let format = self.readout.is_none().then_some(&*self.format);
        measurement.paint_parts(&mut painter, &self.scale, format);
        if self.placing.points.is_empty()
            && self.loops.is_empty()
            && let Some(found) = &self.picked
        {
            let stroke = Stroke::new(Token::Accent, Length::Pixels(2.));
            let mut path = Path::new().fill_even_odd(true);
            for (i, point) in found.points.iter().enumerate() {
                path = if i == 0 {
                    path.move_to(*point)
                } else {
                    path.line_to(*point)
                };
            }
            path = path.close();
            painter.path(
                &path,
                &ShapeStyle::filled(Paint::Faded(Token::Accent, 0.12)).stroke(stroke),
            );
        }
        if let Some(snapped) = &self.placing.snapped {
            snap_marks(snapped, &mut painter);
        }
        cx.set_overlay(Some(painter.finish()));
        let entry = self.placing.shown_entry();
        let lines = match &self.readout {
            Some(readout) => readout(&self.progress(measurement)).lines,
            None => Vec::new(),
        };
        let pill = self
            .placing
            .hover
            .filter(|_| entry.is_some() || !lines.is_empty());
        cx.set_pill(pill.map(|at| Pill {
            at,
            from: self.placing.points.last().copied(),
            lines,
            entry,
        }));
    }
    /// Places the free end again under the pointer and shows it.
    fn replace(&mut self, cx: &mut CanvasState) {
        self.placing.replace(false, cx);
        self.show(cx);
    }
    /// Places `at` as the next point, finishing a measurement it completes.
    fn add(&mut self, at: DVec2, cx: &mut CanvasState) {
        self.picked = None;
        self.placing.add(at, cx);
        if self.kind.points() == Some(self.placing.points.len()) {
            self.finish(false, cx);
        } else {
            self.show(cx);
        }
    }
    /// Ends the loop being placed, and the measurement unless `more`.
    fn finish(&mut self, more: bool, cx: &mut CanvasState) {
        let current = self.placing.take(cx);
        if self.kind.closed() && more && current.len() >= self.kind.least() {
            self.loops.push(current);
            self.show(cx);
            return;
        }
        let whole = current.len() >= self.kind.least() || !self.kind.closed();
        let measurement = self.measurement(if whole { current } else { Vec::new() });
        self.loops.clear();
        if measurement.is_complete()
            && let Some(last) = measurement.last_point()
        {
            cx.emit(CanvasEvent::Measured { measurement, last });
            cx.finish_tool(None);
        }
    }
}

impl Tool<Space2d> for MeasureTool {
    fn id(&self) -> &str {
        "canvas.measure"
    }
    fn activate(&mut self, cx: &mut CanvasState) {
        cx.prepare_snapping(None);
        if let Some(start) = self.start.take() {
            self.placing.add(start, cx);
        }
    }
    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        match &event.input {
            ViewInput::Move {
                position,
                modifiers,
            } => {
                let at = self.placing.place(*position, *modifiers, false, cx);
                self.placing.hover = Some(at);
                self.pick(cx.to_world(*position), cx);
                self.show(cx);
                if self.placing.pressed.is_some() {
                    Flow::Consumed
                } else {
                    Flow::Pass
                }
            }
            ViewInput::Down {
                button: Button::Left,
                position,
                modifiers,
                clicks,
            } => {
                self.placing.pressed = Some(*position);
                if *clicks == 1 {
                    self.pick(cx.to_world(*position), cx);
                    if let Some(found) = self.picked.take() {
                        self.take_picked(found, cx);
                        return Flow::Consumed;
                    }
                }
                if *clicks >= 2 && self.kind.points().is_none() {
                    self.finish(modifiers.alt, cx);
                    return Flow::Consumed;
                }
                let at = self.placing.place(*position, *modifiers, false, cx);
                self.add(at, cx);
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
                if dragged && self.kind == MeasureKind::Length {
                    let at = self.placing.place(*position, *modifiers, false, cx);
                    self.placing.add(at, cx);
                    self.finish(false, cx);
                }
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
                        self.placing.replace(false, cx);
                        let at = self.placing.hover.unwrap_or_default();
                        self.add(at, cx);
                    }
                }
                Flow::Consumed
            }
            ViewInput::KeyDown { key, modifiers } if !self.placing.points.is_empty() => {
                match &**key {
                    "enter" => self.finish(modifiers.alt, cx),
                    "backspace" => {
                        self.placing.points.pop();
                        cx.prepare_snapping(self.placing.points.last().copied());
                        self.show(cx);
                    }
                    _ => return Flow::Pass,
                }
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }
    /// Closes an open typed entry first, keeping the shape; then drops it.
    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        if self.placing.typing.take().is_some() {
            self.replace(cx);
            return true;
        }
        let had = !self.placing.take(cx).is_empty() || !self.loops.is_empty();
        self.loops.clear();
        self.picked = None;
        had
    }
    fn deactivate(&mut self, cx: &mut CanvasState) {
        self.placing.take(cx);
        self.loops.clear();
        self.picked = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feet and inches, as an application would write them.
    struct FeetInches;

    impl UnitFormat for FeetInches {
        fn length(&self, value: f64) -> String {
            let inches = (value * 12.).round() as i64;
            format!("{}'-{}\"", inches / 12, inches % 12)
        }
        fn area(&self, value: f64) -> String {
            format!("{value:.0} sq ft")
        }
    }

    #[test]
    fn readings_follow_the_scale_and_the_format() {
        let p = DVec2::new;
        let m = |kind, points: &[DVec2]| Measurement::new(kind, points);
        let square = [p(0., 0.), p(40., 0.), p(40., 40.), p(0., 40.)];
        let hole = [p(10., 10.), p(20., 10.), p(20., 20.), p(10., 20.)];
        let one = Calibration::default();
        let half = Calibration::uniform(0.5);
        let wide = Calibration::new(p(2., 1.));
        let metres = DecimalUnits::new("m", 1);
        let feet = FeetInches;
        // (measurement, scale, format, value, reading)
        let rows: Vec<(Measurement, Calibration, &dyn UnitFormat, f64, &str)> = vec![
            (
                m(MeasureKind::Length, &[p(0., 0.), p(3., 4.)]),
                one,
                &metres,
                5.,
                "5.0 m",
            ),
            (
                m(MeasureKind::Length, &[p(0., 0.), p(3., 4.)]),
                wide,
                &metres,
                52f64.sqrt(),
                "7.2 m",
            ),
            (
                m(MeasureKind::Length, &[p(0., 0.), p(3., 4.)]),
                half,
                &feet,
                2.5,
                "2'-6\"",
            ),
            (
                m(MeasureKind::Polyline, &square),
                one,
                &metres,
                120.,
                "120.0 m",
            ),
            (
                m(MeasureKind::Area, &square),
                half,
                &metres,
                400.,
                "400.0 m²",
            ),
            (
                m(MeasureKind::Area, &square).hole(hole),
                wide,
                &feet,
                3000.,
                "3000 sq ft",
            ),
            (
                m(MeasureKind::Perimeter, &square).hole(hole),
                one,
                &metres,
                200.,
                "200.0 m",
            ),
            (
                m(MeasureKind::Angle, &[p(5., 0.), p(0., 0.), p(0., 7.)]),
                one,
                &metres,
                std::f64::consts::FRAC_PI_2,
                "90.0°",
            ),
            (
                m(MeasureKind::Angle, &[p(5., 0.), p(0., 0.), p(5., 10.)]),
                wide,
                &metres,
                std::f64::consts::FRAC_PI_4,
                "45.0°",
            ),
            (
                m(MeasureKind::Radius, &[p(10., 0.), p(0., 10.), p(-10., 0.)]),
                half,
                &metres,
                5.,
                "R 5.0 m",
            ),
            (m(MeasureKind::Count, &square[..3]), wide, &metres, 3., "3"),
        ];
        for (measurement, scale, format, value, reading) in rows {
            let kind = measurement.kind;
            assert!(measurement.is_complete(), "{kind:?}");
            let got = measurement.value(&scale).unwrap_or(f64::NAN);
            assert!((got - value).abs() < 1e-9, "{kind:?}: {got}");
            assert_eq!(measurement.readout(&scale, format), reading, "{kind:?}");
        }
        let line = m(MeasureKind::Radius, &[p(0., 0.), p(1., 1.), p(2., 2.)]);
        assert_eq!(line.readout(&one, &metres), "");
        let known = Calibration::from_known(p(0., 0.), p(0., 50.), 5.);
        assert_eq!(known, Some(Calibration::uniform(0.1)));
    }
}
