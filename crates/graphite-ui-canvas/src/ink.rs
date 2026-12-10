//! Ink: strokes built sample by sample, the tool that records them, and
//! helpers that smooth them. GPUI reports no pen pressure, so widths come
//! from the application or follow speed.
use crate::drawing::Painter;
use crate::geom::{WorldRect, segment_distance};
use crate::item::{Hit, Item, PaintCx};
use crate::paint::{Paint, Path, ShapeStyle, Token};
use crate::state::{CanvasEvent, CanvasState, Space2d};
use glam::DVec2;
use graphite_ui_view::{Button, Flow, Tool, ToolEvent, ViewInput};
use std::sync::Arc;

/// A pointer sample: where in the world, when in seconds, and a width in
/// world units if the application has one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkSample {
    pub at: DVec2,
    pub time: f64,
    pub width: Option<f64>,
}

impl InkSample {
    pub fn new(at: DVec2, time: f64) -> Self {
        Self {
            at,
            time,
            width: None,
        }
    }
}

/// A stroke of ink: an [`Item`] built by appending samples, filled as an
/// outline of varying width. Appending redoes only the tail of the outline.
#[derive(Clone, Debug, PartialEq)]
pub struct InkStroke {
    samples: Vec<InkSample>,
    paint: Paint,
    width: f64,
    left: Vec<DVec2>,
    right: Vec<DVec2>,
    bounds: WorldRect,
}

impl InkStroke {
    /// Samples without a width of their own take `width` world units.
    pub fn new(paint: impl Into<Paint>, width: f64) -> Self {
        Self {
            samples: Vec::new(),
            paint: paint.into(),
            width,
            left: Vec::new(),
            right: Vec::new(),
            bounds: WorldRect::EMPTY,
        }
    }
    pub fn from_samples(paint: impl Into<Paint>, width: f64, samples: &[InkSample]) -> Self {
        let mut stroke = Self::new(paint, width);
        for sample in samples {
            stroke.push(*sample);
        }
        stroke
    }
    pub fn samples(&self) -> &[InkSample] {
        &self.samples
    }
    pub fn push(&mut self, sample: InkSample) {
        if self.samples.last().is_some_and(|last| last.at == sample.at) {
            return;
        }
        let half = sample.width.unwrap_or(self.width) / 2.;
        self.bounds = self
            .bounds
            .union(WorldRect::from_center(sample.at, DVec2::splat(half * 2.)));
        self.samples.push(sample);
        let n = self.samples.len();
        self.left.truncate(n.saturating_sub(2));
        self.right.truncate(n.saturating_sub(2));
        for i in n.saturating_sub(2)..n {
            let (left, right) = self.edge(i);
            self.left.push(left);
            self.right.push(right);
        }
    }
    /// The outline's two points at sample `i`, across its direction.
    fn edge(&self, i: usize) -> (DVec2, DVec2) {
        let s = &self.samples;
        let before = s[i.saturating_sub(1)].at;
        let after = s[(i + 1).min(s.len() - 1)].at;
        let along = (after - before).normalize_or(DVec2::X);
        let half = s[i].width.unwrap_or(self.width) / 2.;
        let across = along.perp() * half;
        (s[i].at + across, s[i].at - across)
    }
}

impl Item for InkStroke {
    fn bounds(&self) -> WorldRect {
        self.bounds
    }
    fn paint(&self, painter: &mut Painter, _: &PaintCx) {
        let style = ShapeStyle::filled(self.paint);
        let ends = [self.samples.first(), self.samples.last()];
        for sample in ends.into_iter().flatten() {
            let radius = sample.width.unwrap_or(self.width) / 2.;
            painter.ellipse(sample.at, DVec2::splat(radius), &style);
        }
        if self.samples.len() > 1 {
            let mut outline = self.left.clone();
            outline.extend(self.right.iter().rev());
            painter.polygon(&outline, &style);
        }
    }
    fn hit(&self, at: DVec2, tolerance: f64) -> Option<Hit> {
        let half = |s: &InkSample| s.width.unwrap_or(self.width) / 2.;
        let distance = match self.samples.as_slice() {
            [] => return None,
            [only] => (at.distance(only.at) - half(only)).max(0.),
            many => many
                .windows(2)
                .map(|w| (segment_distance(at, w[0].at, w[1].at) - half(&w[0])).max(0.))
                .fold(f64::INFINITY, f64::min),
        };
        (distance <= tolerance).then(|| Hit::body(distance))
    }
}

/// Records ink with the left button: every sample is reported as
/// [`CanvasEvent::InkSample`] with its time, the wet stroke is drawn as the
/// overlay, and release reports [`CanvasEvent::InkCommitted`]. The
/// application adds the stroke it wants; Escape drops it.
pub struct InkTool {
    paint: Paint,
    width: f64,
    wet: Option<InkStroke>,
}

impl Default for InkTool {
    fn default() -> Self {
        Self::new(Token::Text, 2.)
    }
}

impl InkTool {
    pub fn new(paint: impl Into<Paint>, width: f64) -> Self {
        Self {
            paint: paint.into(),
            width,
            wet: None,
        }
    }
    fn add(&mut self, sample: InkSample, cx: &mut CanvasState) {
        let Some(wet) = &mut self.wet else { return };
        wet.push(sample);
        let mut painter = Painter::new();
        wet.paint(&mut painter, &PaintCx::default());
        cx.set_overlay(Some(painter.finish()));
        cx.emit(CanvasEvent::InkSample(sample));
    }
}

impl Tool<Space2d> for InkTool {
    fn id(&self) -> &str {
        "canvas.ink"
    }
    fn event(&mut self, event: &ToolEvent<DVec2>, cx: &mut CanvasState) -> Flow {
        let Some(world) = event.world else {
            return Flow::Pass;
        };
        let sample = InkSample::new(world, event.time);
        match &event.input {
            ViewInput::Down {
                button: Button::Left,
                ..
            } => {
                self.wet = Some(InkStroke::new(self.paint, self.width));
                self.add(sample, cx);
                Flow::Consumed
            }
            ViewInput::Move { .. } if self.wet.is_some() => {
                self.add(sample, cx);
                Flow::Consumed
            }
            ViewInput::Up {
                button: Button::Left,
                ..
            } if self.wet.is_some() => {
                self.add(sample, cx);
                let samples = self.wet.take().map(|w| w.samples).unwrap_or_default();
                cx.set_overlay(None);
                cx.emit(CanvasEvent::InkCommitted(samples.into()));
                Flow::Consumed
            }
            _ => Flow::Pass,
        }
    }
    fn cancel(&mut self, cx: &mut CanvasState) -> bool {
        cx.set_overlay(None);
        self.wet.take().is_some()
    }
    fn deactivate(&mut self, cx: &mut CanvasState) {
        self.cancel(cx);
    }
}

/// A smooth path through ink samples: samples within `tolerance` world
/// units of the line through their neighbours are dropped, and cubic
/// curves pass through the rest.
pub fn fit_ink(samples: &[InkSample], tolerance: f64) -> Path {
    let points: Vec<DVec2> = samples.iter().map(|s| s.at).collect();
    let mut keep = vec![false; points.len()];
    simplify(
        &points,
        0,
        points.len().saturating_sub(1),
        tolerance,
        &mut keep,
    );
    let kept: Vec<DVec2> = points
        .iter()
        .zip(&keep)
        .filter_map(|(p, k)| k.then_some(*p))
        .collect();
    let Some(&first) = kept.first() else {
        return Path::new();
    };
    let mut path = Path::new().move_to(first);
    for i in 1..kept.len() {
        let (p0, p1, p2) = (kept[i.saturating_sub(2)], kept[i - 1], kept[i]);
        let p3 = kept[(i + 1).min(kept.len() - 1)];
        path = path.cubic_to(p1 + (p2 - p0) / 6., p2 - (p3 - p1) / 6., p2);
    }
    path
}

/// Ramer–Douglas–Peucker: marks the points to keep between `a` and `b`.
fn simplify(points: &[DVec2], a: usize, b: usize, tolerance: f64, keep: &mut [bool]) {
    if points.is_empty() {
        return;
    }
    keep[a] = true;
    keep[b] = true;
    let far = (a + 1..b)
        .map(|i| (i, segment_distance(points[i], points[a], points[b])))
        .max_by(|x, y| x.1.total_cmp(&y.1));
    if let Some((i, distance)) = far
        && distance > tolerance
    {
        simplify(points, a, i, tolerance, keep);
        simplify(points, i, b, tolerance, keep);
    }
}

/// Widths that follow speed, as pressure would: `slow` at rest, thinning
/// to `fast` at `speed` world units per second and above.
pub fn widths_by_speed(samples: &mut [InkSample], slow: f64, fast: f64, speed: f64) {
    let mut previous: Option<InkSample> = None;
    for sample in samples.iter_mut() {
        let moved = previous.map_or(0., |p| {
            let dt = (sample.time - p.time).max(1e-3);
            sample.at.distance(p.at) / dt
        });
        let t = (moved / speed.max(1e-9)).min(1.);
        sample.width = Some(slow + (fast - slow) * t);
        previous = Some(*sample);
    }
}

/// Shared samples a committed stroke reports.
pub type InkSamples = Arc<[InkSample]>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_grow_at_the_tail_and_smooth_to_few_curves() {
        let samples: Vec<InkSample> = (0..50)
            .map(|i| {
                let x = f64::from(i);
                InkSample::new(DVec2::new(x, (x * 0.2).sin() * 10.), x * 0.01)
            })
            .collect();
        let mut grown = InkStroke::new(Token::Text, 2.);
        for s in &samples {
            grown.push(*s);
        }
        let whole = InkStroke::from_samples(Token::Text, 2., &samples);
        assert_eq!(grown, whole);
        // (point, tolerance, hit)
        for (at, tolerance, hit) in [
            (DVec2::new(0., 0.), 0., true),
            (DVec2::new(10., 30.), 1., false),
            (DVec2::new(25., (5f64).sin() * 10. + 1.5), 1., true),
        ] {
            assert_eq!(whole.hit(at, tolerance).is_some(), hit, "{at}");
        }
        let path = fit_ink(&samples, 0.5);
        let curves = path.segs.len() - 1;
        assert!((2..20).contains(&curves), "{curves} curves for 50 samples");
        let mut timed = samples.clone();
        widths_by_speed(&mut timed, 4., 1., 200.);
        assert_eq!(timed[0].width, Some(4.));
        assert!(
            timed[1..]
                .iter()
                .all(|s| s.width.is_some_and(|w| (1. ..4.).contains(&w)))
        );
    }
}
