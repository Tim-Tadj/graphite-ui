//! The seam between a viewport and whatever draws its frames: the request, the
//! frame that comes back, picking and the pacing of subsampled frames.
use crate::camera::{Camera, Projection, Projector};
use crate::scene::{Content, Layer, Rgb, Scene};
use glam::{DAffine3, Vec2};
use graphite_ui_view::{Capabilities, Quality, RenderBackend};
use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const EMPTY: u64 = u64::MAX;
const SIGN: u32 = 1 << 31;

/// Eye-dome lighting: pixels are darkened by how far they sit behind their
/// neighbours, which outlines depth steps without needing normals.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EyeDome {
    pub strength: f32,
    /// The neighbour distance in logical pixels.
    pub radius: f32,
}

impl Default for EyeDome {
    fn default() -> Self {
        Self {
            strength: 1.,
            radius: 1.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSettings {
    pub background: Rgb,
    pub eye_dome: Option<EyeDome>,
}

#[derive(Clone, Debug)]
pub struct RenderRequest {
    pub scene: Arc<Scene>,
    pub camera: Camera,
    /// The frame size in device pixels.
    pub width: u32,
    pub height: u32,
    /// Device pixels per logical pixel, for point sizes and line widths.
    pub scale: f32,
    /// Draw every `stride`-th point; one draws them all.
    pub stride: usize,
    pub settings: RenderSettings,
    /// The pointer in frame pixels: a GPU renderer copies the picks around
    /// it back with the frame, so hovering it costs no extra wait.
    pub pointer: Option<Vec2>,
}

/// Raised by the viewport when a newer request supersedes a render.
pub use graphite_ui_view::Cancel;

/// What a frame resolves once for every layer: the eye-relative projector,
/// with its near plane fitted to what is drawn, and the depth range an
/// orthographic depth buffer spans.
pub(crate) struct FrameView {
    pub(crate) projector: Projector,
    pub(crate) depth_low: f32,
    pub(crate) depth_span: f32,
    /// The middle of the visible depths, where an orthographic eye-dome
    /// matches the perspective one.
    pub(crate) focus: f32,
}

impl FrameView {
    pub(crate) fn new(request: &RenderRequest) -> Self {
        let camera = &request.camera;
        let bounds = request.scene.drawn_bounds();
        let depths = bounds.corners().map(|corner| camera.depth(corner));
        let (nearest, farthest) = depths.iter().fold((f64::MAX, f64::MIN), |(low, high), d| {
            (low.min(*d), high.max(*d))
        });
        let (nearest, farthest) = if bounds.is_empty() {
            (1., 1.)
        } else {
            (nearest, farthest)
        };
        let near = Camera::fitted_near(nearest, farthest);
        let size = Vec2::new(request.width as f32, request.height as f32);
        let projector = camera.projector(size, near);
        let low = if camera.projection == Projection::Perspective {
            nearest.max(near)
        } else {
            nearest
        };
        let span = (farthest - low).max(1e-6);
        Self {
            projector,
            depth_low: (low - span * 0.01) as f32,
            depth_span: (span * 1.02) as f32,
            focus: ((low + farthest) * 0.5).max(1e-6) as f32,
        }
    }

    /// The projector for a layer's own offsets.
    pub(crate) fn placed(&self, camera: &Camera, layer: &Layer) -> Projector {
        let placement = DAffine3::from_translation(-camera.eye) * layer.placement();
        self.projector.placed(placement)
    }
}

/// What a frame drew. Statistics only: a subsampled moving view is not a
/// loss of quality.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameStats {
    /// Points in visible layers, and how many of them landed in the frame.
    pub points: usize,
    pub drawn: usize,
    /// Triangles in visible layers.
    pub triangles: usize,
    pub stride: usize,
    /// The time spent on points, which grows with how many are examined.
    pub points_ms: f32,
    pub total_ms: f32,
    /// The part of the total spent copying pixels back from the GPU.
    pub readback_ms: f32,
}

/// What a frame shows at a pixel, read on demand around that pixel only.
pub trait Picks: Any + Send {
    /// The pickable element drawn closest to `x, y` within `radius` frame
    /// pixels; of several equally close, the nearest to the eye.
    fn pick(&self, x: i32, y: i32, radius: i32) -> Option<Hit>;
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Row-major BGRA with straight alpha, as GPUI's `RenderImage` wants.
    pub bgra: Vec<u8>,
    pub picks: Box<dyn Picks>,
    pub stats: FrameStats,
    /// What this frame left out or drew with less than full fidelity.
    pub quality: Quality,
}

/// A frame whose drawing has been submitted and whose pixels are still on
/// their way back, so the next frame can be submitted meanwhile.
pub struct Pending(Box<dyn FnOnce() -> Option<Frame> + Send>);

impl Pending {
    pub fn new(finish: impl FnOnce() -> Option<Frame> + Send + 'static) -> Self {
        Self(Box::new(finish))
    }
    pub fn ready(frame: Frame) -> Self {
        Self::new(move || Some(frame))
    }
    /// Blocks until the frame is back; `None` if it was lost on the way.
    pub fn wait(self) -> Option<Frame> {
        (self.0)()
    }
}

/// Draws frames off the UI thread. A GPU backend renders offscreen, reads
/// the colour target back into a [`Frame`] and keeps the pick target on the
/// GPU for [`Picks`] to read from.
pub trait Renderer: Send + 'static {
    /// `None` when `cancel` was raised before the frame was complete.
    fn render(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Frame>;

    /// Starts a frame and returns before its pixels are back. The viewport
    /// releases the renderer in between, so a backend that overrides this
    /// draws the next frame while the last one is still being read back.
    fn submit(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Pending> {
        self.render(request, cancel).map(Pending::ready)
    }

    /// Takes back the picks of a frame that is no longer shown.
    fn recycle(&mut self, _picks: Box<dyn Picks>) {}

    /// What draws the frames, for the caller to show or log.
    fn backend(&self) -> RenderBackend {
        RenderBackend::Custom
    }

    /// What it draws, by kind: `points`, `lines` and `meshes`; an undeclared
    /// kind is drawn in full.
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }
}

/// The capability name of a kind of content.
pub fn kind(content: &Content) -> &'static str {
    match content {
        Content::Points { .. } => "points",
        Content::Lines { .. } => "lines",
        Content::Mesh { .. } => "meshes",
    }
}

/// The ids one layer owns in a pick buffer: `base..base + len`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub layer: usize,
    pub base: u32,
    pub len: u32,
    pub pickable: bool,
}

/// The layers a frame draws, points first, then meshes, then lines, each
/// with the ids it owns, and the first id that is not a point: only points
/// take and cast eye-dome shade.
pub(crate) fn spans(scene: &Scene) -> (Vec<(Span, &Layer)>, u32) {
    let mut layers: Vec<_> = scene.layers().iter().enumerate().collect();
    layers.sort_by_key(|(_, layer)| match layer.content {
        Content::Points { .. } => 0,
        Content::Mesh { .. } => 1,
        _ => 2,
    });
    let (mut base, mut lit_below, mut spans) = (0_u32, 0_u32, Vec::new());
    for (index, layer) in layers {
        let Some(end) = u32::try_from(layer.len())
            .ok()
            .and_then(|len| base.checked_add(len))
            .filter(|end| layer.visible && *end > base)
        else {
            continue;
        };
        let span = Span {
            layer: index,
            base,
            len: end - base,
            pickable: layer.pickable,
        };
        base = end;
        if matches!(layer.content, Content::Points { .. }) {
            lit_below = end;
        }
        spans.push((span, layer));
    }
    (spans, lit_below)
}

/// What a pixel shows: an element of a layer and its depth from the eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub layer: usize,
    pub index: usize,
    pub depth: f32,
}

/// The nearest element per pixel. A cell packs the depth, as bits that order
/// like the number, above the id, so the nearer of two writes is the smaller
/// integer and threads can race.
#[derive(Debug, Default)]
pub struct PickBuffer {
    width: usize,
    height: usize,
    cells: Vec<AtomicU64>,
    spans: Vec<Span>,
}

impl PickBuffer {
    /// Empties the buffer for a frame of this size whose ids are `spans`.
    pub fn reset(&mut self, width: usize, height: usize, spans: impl IntoIterator<Item = Span>) {
        (self.width, self.height) = (width, height);
        self.cells.truncate(width * height);
        for cell in &mut self.cells {
            *cell.get_mut() = EMPTY;
        }
        self.cells
            .resize_with(width * height, || AtomicU64::new(EMPTY));
        self.spans.clear();
        self.spans.extend(spans);
    }
    pub fn width(&self) -> usize {
        self.width
    }
    pub fn height(&self) -> usize {
        self.height
    }
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }
    #[inline(always)]
    pub fn key(depth: f32, id: u32) -> u64 {
        let bits = depth.to_bits();
        let ordered = bits ^ (((bits as i32) >> 31) as u32 | SIGN);
        u64::from(ordered) << 32 | u64::from(id)
    }
    /// Keeps `key` at cell `x + y * width` if it is nearer than what is there.
    #[inline(always)]
    pub fn write(&self, cell: usize, key: u64) {
        let cell = &self.cells[cell];
        if key < cell.load(Ordering::Relaxed) {
            cell.fetch_min(key, Ordering::Relaxed);
        }
    }
    /// The depth and id at a cell, or `None` when nothing was drawn there.
    #[inline(always)]
    pub fn cell(&self, cell: usize) -> Option<(f32, u32)> {
        let key = self.cells[cell].load(Ordering::Relaxed);
        let ordered = (key >> 32) as u32;
        let bits = ordered ^ (((!ordered as i32) >> 31) as u32 | SIGN);
        (key != EMPTY).then_some((f32::from_bits(bits), key as u32))
    }
}

impl Picks for PickBuffer {
    fn pick(&self, x: i32, y: i32, radius: i32) -> Option<Hit> {
        let size = [self.width as i32, self.height as i32];
        nearest(x, y, radius, size, &self.spans, |column, row| {
            self.cell(column as usize + row as usize * self.width)
        })
    }
}

/// The pick rule shared by every backend, over cells of a `size` frame that
/// `cell` reads as depth and id.
pub(crate) fn nearest(
    x: i32,
    y: i32,
    radius: i32,
    [width, height]: [i32; 2],
    spans: &[Span],
    cell: impl Fn(i32, i32) -> Option<(f32, u32)>,
) -> Option<Hit> {
    let columns = (x - radius).max(0)..(x + radius + 1).min(width);
    let rows = (y - radius).max(0)..(y + radius + 1).min(height);
    rows.flat_map(|row| columns.clone().map(move |column| (column, row)))
        .filter_map(|(column, row)| {
            let away = (column - x).pow(2) + (row - y).pow(2);
            let (depth, id) = cell(column, row)?;
            let span = spans
                .iter()
                .find(|span| id.wrapping_sub(span.base) < span.len)
                .filter(|span| span.pickable)?;
            let hit = Hit {
                layer: span.layer,
                index: (id - span.base) as usize,
                depth,
            };
            (away <= radius * radius).then_some((away, hit))
        })
        .min_by(|(a, near), (b, far)| a.cmp(b).then(near.depth.total_cmp(&far.depth)))
        .map(|(_, hit)| hit)
}

/// Chooses how much of a cloud an interactive frame may draw, from the
/// throughput of the frames before it, with points as the cost unit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pacer(graphite_ui_view::Pacer);

impl Pacer {
    /// A subsample keeps at least this many points, so a view stays legible
    /// and the fixed cost of a frame is not mistaken for a slow one.
    const MIN_POINTS: usize = 250_000;

    /// The stride that fits `points` into `budget_ms`.
    pub fn stride(&self, points: usize, budget_ms: f32) -> usize {
        let affordable = self.0.affordable(budget_ms.into()) as usize;
        points.div_ceil(affordable.max(Self::MIN_POINTS)).max(1)
    }
    pub fn record(&mut self, stats: &FrameStats) {
        let examined = stats.points.div_ceil(stats.stride.max(1));
        self.0.record(
            examined as f64,
            stats.points_ms.into(),
            stats.total_ms.into(),
        );
    }
}

pub(crate) fn elapsed_ms(since: Instant) -> f32 {
    since.elapsed().as_secs_f32() * 1e3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stride_fits_the_cloud_into_the_budget() {
        let pacer = |points_per_ms, overhead_ms| {
            let mut options = graphite_ui_view::PacerOptions::default();
            options.initial_units_per_ms = points_per_ms;
            options.initial_overhead_ms = overhead_ms;
            Pacer(graphite_ui_view::Pacer::new(options))
        };
        for (pacer, points, budget_ms, expected) in [
            (pacer(100_000., 5.), 1_000_000, 25., 1),
            (pacer(100_000., 5.), 2_000_001, 25., 2),
            (pacer(100_000., 5.), 10_000_000, 25., 5),
            (pacer(100_000., 5.), 10_000_000, 15., 10),
            (pacer(100_000., 30.), 10_000_000, 20., 20),
            (pacer(100., 5.), 10_000_000, 25., 40),
            (pacer(100_000., 5.), 0, 25., 1),
        ] {
            let stride = pacer.stride(points, budget_ms);
            assert_eq!(stride, expected, "{points} in {budget_ms} ms");
        }
    }

    #[test]
    fn the_pacer_follows_throughput_and_doubts_slow_frames() {
        let frame = |points_ms, total_ms| FrameStats {
            points: 10_000_000,
            drawn: 900_000,
            stride: 10,
            points_ms,
            total_ms,
            ..FrameStats::default()
        };
        let mut pacer = Pacer::default();
        for _ in 0..40 {
            pacer.record(&frame(2., 5.));
        }
        assert!((pacer.0.units_per_ms() - 500_000.).abs() < 1_000.);
        assert!((pacer.0.overhead_ms() - 3.).abs() < 0.01);
        assert_eq!(pacer.stride(10_000_000, 30.), 1);

        pacer.record(&frame(4., 10.));
        assert_eq!(
            pacer.stride(10_000_000, 30.),
            1,
            "one stalled frame changes little"
        );
        for _ in 0..60 {
            pacer.record(&frame(40., 100.));
        }
        assert_eq!(
            pacer.stride(10_000_000, 30.),
            40,
            "a lasting slowdown is followed"
        );
    }

    #[test]
    fn the_nearer_write_wins_and_picking_finds_the_closest_pixel() {
        let mut picks = PickBuffer::default();
        let span = |layer, base, len, pickable| Span {
            layer,
            base,
            len,
            pickable,
        };
        let spans = [
            span(4, 0, 10, true),
            span(7, 10, 5, true),
            span(9, 15, 1, false),
        ];
        picks.reset(8, 6, spans);
        let cell = |x: usize, y: usize| x + y * 8;
        for (x, y, depth, id) in [
            (2, 2, 9., 3),
            (2, 2, 4., 12),
            (2, 2, 6., 1),
            (5, 2, -1., 2),
            (5, 2, -0.5, 3),
            (2, 4, 2., 14),
            (7, 5, 1., 15),
        ] {
            picks.write(cell(x, y), PickBuffer::key(depth, id));
        }
        let hit = |layer, index, depth| {
            Some(Hit {
                layer,
                index,
                depth,
            })
        };
        for (x, y, radius, expected) in [
            (2, 2, 0, hit(7, 2, 4.)),
            (3, 2, 0, None),
            (3, 2, 1, hit(7, 2, 4.)),
            (4, 2, 1, hit(4, 2, -1.)),
            (2, 3, 1, hit(7, 4, 2.)),
            (7, 5, 1, None),
            (0, 0, 2, None),
        ] {
            assert_eq!(
                picks.pick(x, y, radius),
                expected,
                "at {x},{y} within {radius}"
            );
        }
        picks.reset(2, 2, spans);
        assert!((0..4).all(|cell| picks.cell(cell).is_none()));
    }
}
