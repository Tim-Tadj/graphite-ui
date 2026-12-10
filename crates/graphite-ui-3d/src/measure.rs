//! Measurements as plain `f64` data the application owns, their readouts,
//! and the tool that places them on snapped points.
use crate::cloud::PointCloud;
use crate::lines::{LineSet, LineStyle, Polyline};
use crate::nav::{Overlay, Space3d, ToolContext};
use crate::overlay::short;
use crate::scene::{ColorBy, Layer, PointStyle};
use crate::viewport::{ViewportEvent, rgb};
use glam::DVec3;
use graphite_ui::strings::Text;
use graphite_ui::theme::palette;
use graphite_ui_view::{Button, Flow, Tool, ToolEvent, ViewInput};

/// What a measurement reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum MeasureKind {
    /// Length between two points, with its axis deltas.
    Distance,
    /// The total length of a path, finished by a double click or Enter.
    Polyline,
    /// The area a closed loop encloses, finished by a double click or Enter.
    Area,
    /// The rise between two points along the up axis.
    Height,
    /// At the middle of three points, or between two edges of four.
    Angle,
}

impl MeasureKind {
    pub const ALL: [Self; 5] = [
        Self::Distance,
        Self::Polyline,
        Self::Area,
        Self::Height,
        Self::Angle,
    ];
    /// The points that complete it; `None` for a path finished by hand.
    pub fn points(self) -> Option<usize> {
        match self {
            Self::Distance | Self::Height => Some(2),
            Self::Angle => Some(3),
            Self::Polyline | Self::Area => None,
        }
    }
    fn least(self) -> usize {
        self.points()
            .unwrap_or(if self == Self::Area { 3 } else { 2 })
    }
    pub fn label(self) -> Text {
        match self {
            Self::Distance => Text::Viewport3dDistance,
            Self::Polyline => Text::Viewport3dPolyline,
            Self::Area => Text::Viewport3dArea,
            Self::Height => Text::Viewport3dHeight,
            Self::Angle => Text::Viewport3dAngle,
        }
    }
}

/// The area a loop encloses: on the plane fitted through it, and seen
/// along the up axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Areas {
    pub plane: f64,
    pub horizontal: f64,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Measurement {
    pub kind: MeasureKind,
    pub points: Vec<DVec3>,
}

impl Measurement {
    pub fn new(kind: MeasureKind, points: impl Into<Vec<DVec3>>) -> Self {
        Self {
            kind,
            points: points.into(),
        }
    }
    pub fn is_complete(&self) -> bool {
        let count = self.points.len();
        match self.kind.points() {
            Some(n) => count == n || (self.kind == MeasureKind::Angle && count == 4),
            None => count >= self.kind.least(),
        }
    }
    /// The length along every segment.
    pub fn length(&self) -> f64 {
        self.points.windows(2).map(|w| w[0].distance(w[1])).sum()
    }
    /// The last point less the first.
    pub fn delta(&self) -> DVec3 {
        match (self.points.first(), self.points.last()) {
            (Some(first), Some(last)) => *last - *first,
            _ => DVec3::ZERO,
        }
    }
    /// How far the last point is above the first along `up`.
    pub fn height(&self, up: DVec3) -> f64 {
        self.delta().dot(up.normalize_or(DVec3::Z))
    }
    /// The areas of the closed loop through the points, from Newell's
    /// normal: its length is twice the area on the best-fit plane.
    pub fn areas(&self, up: DVec3) -> Option<Areas> {
        if self.points.len() < 3 {
            return None;
        }
        let origin = self.points[0];
        let newell = (0..self.points.len()).fold(DVec3::ZERO, |sum, i| {
            let a = self.points[i] - origin;
            let b = self.points[(i + 1) % self.points.len()] - origin;
            sum + a.cross(b)
        });
        Some(Areas {
            plane: newell.length() / 2.,
            horizontal: newell.dot(up.normalize_or(DVec3::Z)).abs() / 2.,
        })
    }
    /// Radians at the middle of three points, or between the edges of two
    /// pairs of four.
    pub fn angle(&self) -> Option<f64> {
        let (a, b) = match self.points[..] {
            [p, vertex, q] => (p - vertex, q - vertex),
            [p, q, r, s] => (q - p, s - r),
            _ => return None,
        };
        (a.length() > 0. && b.length() > 0.).then(|| a.angle_between(b))
    }

    /// The reading in `unit`, such as `12.5 m`.
    pub fn readout(&self, up: DVec3, unit: &str) -> String {
        let with = |value: f64| match unit {
            "" => short(value),
            unit => format!("{} {unit}", short(value)),
        };
        match self.kind {
            MeasureKind::Distance => {
                let d = self.delta();
                format!(
                    "{} · Δ {}, {}, {}",
                    with(self.length()),
                    short(d.x),
                    short(d.y),
                    short(d.z)
                )
            }
            MeasureKind::Polyline => with(self.length()),
            MeasureKind::Height => with(self.height(up)),
            MeasureKind::Area => self.areas(up).map_or_else(String::new, |areas| {
                let squared = |value| match unit {
                    "" => short(value),
                    unit => format!("{} {unit}²", short(value)),
                };
                format!(
                    "{} · {} {}",
                    squared(areas.plane),
                    Text::Viewport3dPlan.get(),
                    squared(areas.horizontal)
                )
            }),
            MeasureKind::Angle => self
                .angle()
                .map_or_else(String::new, |angle| format!("{:.1}°", angle.to_degrees())),
        }
    }

    /// Its lines, corners and readout, to draw over the scene.
    pub fn overlay(&self, up: DVec3, unit: &str) -> Overlay {
        let mut overlay = Overlay::default();
        let Some(&first) = self.points.first() else {
            return overlay;
        };
        let ink = rgb(palette().accent);
        let up = up.normalize_or(DVec3::Z);
        let path = match (self.kind, &self.points[..]) {
            (MeasureKind::Height, [a, b]) => {
                let corner = *b - up * (*b - *a).dot(up);
                vec![Polyline::new([*a, corner, *b])]
            }
            (MeasureKind::Area, points) if points.len() > 2 => {
                vec![Polyline::new(points.to_vec()).closed()]
            }
            (MeasureKind::Angle, [p, q, r, s]) => {
                vec![Polyline::new([*p, *q]), Polyline::new([*r, *s])]
            }
            (_, points) => vec![Polyline::new(points.to_vec())],
        };
        let path = path.into_iter().filter(|line| line.points.len() > 1);
        let lines = LineSet::from_polylines(path);
        if !lines.segments().is_empty() {
            let layer = Layer::lines("measurement", lines, LineStyle::new(ink, 2.));
            overlay.layers.push(layer.reference().clipped(false));
        }
        let style = PointStyle {
            color: ColorBy::Uniform(ink),
            size: 7.,
        };
        let corners = PointCloud::from_world(&self.points);
        overlay.layers.push(
            Layer::points("corners", corners, style)
                .reference()
                .clipped(false),
        );
        if self.is_complete() || self.points.len() > 1 {
            let at = match self.kind {
                MeasureKind::Angle => self.points.get(1).copied().unwrap_or(first),
                MeasureKind::Area => self.points.iter().sum::<DVec3>() / self.points.len() as f64,
                _ => {
                    let n = self.points.len();
                    (self.points[n - 1] + self.points[n.saturating_sub(2)]) / 2.
                }
            };
            overlay.labels.push((at, self.readout(up, unit).into()));
        }
        overlay
    }
}

/// Places a [`Measurement`] by clicks on snapped points, rubber-banding
/// to the pointer, and reports it as `ViewportEvent::Measured`.
pub struct MeasureTool {
    kind: MeasureKind,
    up: DVec3,
    points: Vec<DVec3>,
    pressed: bool,
}

impl MeasureTool {
    pub fn new(kind: MeasureKind) -> Self {
        Self {
            kind,
            up: DVec3::Z,
            points: Vec::new(),
            pressed: false,
        }
    }
    /// The axis heights and plan areas are measured along; +Z by default.
    pub fn up(mut self, up: DVec3) -> Self {
        self.up = up;
        self
    }
    pub fn kind(&self) -> MeasureKind {
        self.kind
    }

    fn show(&self, hover: Option<DVec3>, cx: &mut ToolContext) {
        let mut points = self.points.clone();
        points.extend(hover.filter(|_| !points.is_empty() || self.pressed));
        let shown = (!points.is_empty()).then(|| Measurement::new(self.kind, points));
        cx.show_measurement(shown.as_ref(), self.up);
    }

    fn finish(&mut self, cx: &mut ToolContext) {
        let measurement = Measurement::new(self.kind, std::mem::take(&mut self.points));
        if measurement.is_complete() {
            cx.events.push(ViewportEvent::Measured(measurement));
        }
        cx.show_measurement(None, self.up);
    }
}

impl Tool<Space3d> for MeasureTool {
    fn id(&self) -> &str {
        "measure"
    }

    fn event(&mut self, event: &ToolEvent<DVec3>, cx: &mut ToolContext) -> Flow {
        let at = cx.snap.as_ref().map(|snap| snap.position).or(event.world);
        match &event.input {
            ViewInput::Move { .. } => {
                self.show(at, cx);
                if self.pressed {
                    Flow::Consumed
                } else {
                    Flow::Pass
                }
            }
            ViewInput::Down {
                button: Button::Left,
                clicks,
                ..
            } => {
                self.pressed = true;
                if *clicks >= 2 && self.kind.points().is_none() {
                    self.finish(cx);
                    return Flow::Consumed;
                }
                let Some(at) = at else {
                    return Flow::Consumed;
                };
                self.points.push(at);
                if self.kind.points() == Some(self.points.len()) {
                    self.finish(cx);
                } else {
                    self.show(None, cx);
                }
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                ..
            } => {
                self.pressed = false;
                Flow::Consumed
            }
            ViewInput::KeyDown { key, .. } if key == "enter" && !self.points.is_empty() => {
                self.finish(cx);
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }

    fn cancel(&mut self, cx: &mut ToolContext) -> bool {
        self.pressed = false;
        let had = !self.points.is_empty();
        self.points.clear();
        cx.show_measurement(None, self.up);
        had
    }

    fn deactivate(&mut self, cx: &mut ToolContext) {
        self.cancel(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    #[test]
    fn measurements_are_exact_in_f64_at_any_origin() {
        let up = DVec3::Z;
        for origin in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 120.)] {
            let at = |x: f64, y: f64, z: f64| origin + DVec3::new(x, y, z);
            let m = |kind, points: Vec<DVec3>| Measurement::new(kind, points);
            let distance = m(MeasureKind::Distance, vec![at(0., 0., 0.), at(3., 4., 12.)]);
            assert_eq!(distance.length(), 13.);
            assert_eq!(distance.delta(), DVec3::new(3., 4., 12.));
            assert_eq!(distance.height(up), 12.);
            let path = vec![at(0., 0., 0.), at(3., 4., 0.), at(3., 4., 5.)];
            assert_eq!(m(MeasureKind::Polyline, path).length(), 10.);
            // A 4 by 3 rectangle tilted up so that its plan is 4 by 3 cos 60°.
            let (c, s) = (0.5, 3f64.sqrt() / 2.);
            let tilted = vec![
                at(0., 0., 0.),
                at(4., 0., 0.),
                at(4., 3. * c, 3. * s),
                at(0., 3. * c, 3. * s),
            ];
            let areas = m(MeasureKind::Area, tilted).areas(up).unwrap();
            assert!((areas.plane - 12.).abs() < 1e-9, "{origin}");
            assert!((areas.horizontal - 6.).abs() < 1e-9, "{origin}");
            for (points, expected) in [
                (
                    vec![at(1., 0., 0.), at(0., 0., 0.), at(0., 0., 2.)],
                    FRAC_PI_2,
                ),
                (
                    vec![
                        at(0., 0., 0.),
                        at(1., 0., 0.),
                        at(5., 5., 5.),
                        at(5., 6., 6.),
                    ],
                    FRAC_PI_2,
                ),
                (
                    vec![at(1., 1., 0.), at(0., 0., 0.), at(2., 0., 0.)],
                    FRAC_PI_2 / 2.,
                ),
            ] {
                let angle = m(MeasureKind::Angle, points).angle().unwrap();
                assert!((angle - expected).abs() < 1e-12, "{origin}");
            }
        }
        for (kind, count, complete) in [
            (MeasureKind::Distance, 1, false),
            (MeasureKind::Distance, 2, true),
            (MeasureKind::Area, 2, false),
            (MeasureKind::Area, 3, true),
            (MeasureKind::Angle, 4, true),
            (MeasureKind::Polyline, 2, true),
        ] {
            let points = vec![DVec3::ZERO; count];
            assert_eq!(Measurement::new(kind, points).is_complete(), complete);
        }
    }
}
