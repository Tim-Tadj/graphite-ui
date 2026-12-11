//! The seam between a viewport and whatever draws its frames: the request,
//! which carries a planned [`DrawList`], the frame that comes back, and
//! picking.
use crate::camera::{Projection, Projector};
use crate::plan::{DrawItem, DrawList, Pass, PlanStats};
use crate::scene::Rgb;
use crate::section::LocalCuts;
use glam::Vec2;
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

/// How selected elements look: their pixels mixed half and half with
/// `tint`, and a band of `outline` around them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Highlight {
    pub tint: Rgb,
    pub outline: Rgb,
    /// The outline's width in logical pixels.
    pub width: f32,
}

impl Default for Highlight {
    fn default() -> Self {
        Self {
            tint: [0x3b, 0x82, 0xf6],
            outline: [0x3b, 0x82, 0xf6],
            width: 1.5,
        }
    }
}

impl Highlight {
    /// The outline's reach in frame pixels.
    pub(crate) fn reach(&self, scale: f32) -> i32 {
        ((self.width * scale).round() as i32).max(1)
    }
    /// A selected pixel's channel: exact in `f32`, so both renderers agree.
    #[inline(always)]
    pub(crate) fn mix(channel: u8, tint: u8) -> u8 {
        (u16::from(channel) + u16::from(tint)).div_ceil(2) as u8
    }
}

/// Whether bit `id` is set in a selection bitset.
#[inline(always)]
pub(crate) fn chosen(selected: &[u32], id: u32) -> bool {
    selected
        .get(id as usize >> 5)
        .is_some_and(|word| word >> (id & 31) & 1 == 1)
}

/// Samples a side of each pixel when antialiasing: its colour is their mean.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Supersample {
    Off,
    #[default]
    X2,
    X3,
    X4,
}

impl Supersample {
    pub fn side(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::X2 => 2,
            Self::X3 => 3,
            Self::X4 => 4,
        }
    }
}

/// Which frames the CPU renderer antialiases; the GPU antialiases all.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CpuAntialias {
    Never,
    /// Frames of a view at rest, so moving frames stay interactive.
    #[default]
    AtRest,
    Always,
}

/// Edge smoothing by supersampling. Picks come from one sample per pixel,
/// so picking stays exact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Antialias {
    pub samples: Supersample,
    pub cpu: CpuAntialias,
}

impl Antialias {
    pub const OFF: Self = Self {
        samples: Supersample::Off,
        cpu: CpuAntialias::Never,
    };
}

/// Surface shading: what a face keeps of its colour is `ambient`, more on
/// faces turned up, plus `headlight` by how squarely it faces the eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lighting {
    pub ambient: f32,
    pub headlight: f32,
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            ambient: 0.3,
            headlight: 0.7,
        }
    }
}

impl Lighting {
    /// How much of its colour a surface keeps, from its normal `seen` in
    /// camera space, x right, y up and z away from the eye.
    #[inline(always)]
    pub(crate) fn of(&self, seen: glam::Vec3) -> f32 {
        let seen = seen.normalize_or(glam::Vec3::NEG_Z);
        let seen = if seen.z > 0. { -seen } else { seen };
        self.ambient * (0.5 + 0.5 * seen.y) + self.headlight * -seen.z
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderSettings {
    pub background: Rgb,
    /// Leaves pixels where nothing is drawn clear, for an image to lay
    /// over something else.
    pub transparent: bool,
    pub eye_dome: Option<EyeDome>,
    /// Bytes a frame may upload; chunks beyond wait for a later frame.
    pub upload_bytes: usize,
    /// Bytes the upload cache keeps; the least recently drawn go first.
    pub memory_bytes: usize,
    /// How the list's selected ids are drawn.
    pub highlight: Highlight,
    pub antialias: Antialias,
    pub lighting: Lighting,
}

impl RenderSettings {
    pub fn new(background: Rgb, eye_dome: Option<EyeDome>) -> Self {
        Self {
            background,
            transparent: false,
            eye_dome,
            upload_bytes: usize::MAX,
            memory_bytes: usize::MAX,
            highlight: Highlight::default(),
            antialias: Antialias::default(),
            lighting: Lighting::default(),
        }
    }

    /// Samples a side of each pixel the CPU renderer draws of `list`.
    pub(crate) fn cpu_samples(&self, list: &DrawList) -> u32 {
        let smooth = match self.antialias.cpu {
            CpuAntialias::Never => false,
            CpuAntialias::AtRest => list.stats.rested,
            CpuAntialias::Always => true,
        };
        if smooth {
            self.antialias.samples.side()
        } else {
            1
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderRequest {
    pub list: Arc<DrawList>,
    /// The part of the planned frame to draw, in its device pixels: the
    /// whole of it, or one tile of a large snapshot.
    pub offset: [u32; 2],
    pub width: u32,
    pub height: u32,
    pub settings: RenderSettings,
    /// The pointer in frame pixels: a GPU renderer copies the picks around
    /// it back with the frame, so hovering it costs no extra wait.
    pub pointer: Option<Vec2>,
}

impl RenderRequest {
    /// The whole planned frame.
    pub fn new(list: Arc<DrawList>, settings: RenderSettings) -> Self {
        Self {
            offset: [0, 0],
            width: list.view.width,
            height: list.view.height,
            list,
            settings,
            pointer: None,
        }
    }

    /// The same frame drawn `factor` times as many pixels a side, with
    /// every length in pixels scaled to match.
    pub(crate) fn supersampled(&self, factor: u32) -> Self {
        if factor == 1 {
            return self.clone();
        }
        let k = factor as f32;
        let mut list = (*self.list).clone();
        let view = &mut list.view;
        (view.width, view.height, view.scale) =
            (view.width * factor, view.height * factor, view.scale * k);
        for style in list.items.iter_mut().map(|item| &mut item.style) {
            let pixels = |world: bool| if world { 1. } else { k };
            style.size *= pixels(style.line.world_width || style.glyph.world);
            let dashes = pixels(style.line.world_dashes);
            style.line.dashes = style.line.dashes.map(|length| length * dashes);
            let glyph = &mut style.glyph;
            let unit = pixels(glyph.world);
            (glyph.size, glyph.scale, glyph.min, glyph.max) = (
                glyph.size * unit,
                glyph.scale * unit,
                glyph.min * unit,
                glyph.max * unit,
            );
            glyph.spacing *= k;
            style.volume.factor = style.volume.factor.max(1) * factor;
        }
        Self {
            list: Arc::new(list),
            offset: self.offset.map(|at| at * factor),
            width: self.width * factor,
            height: self.height * factor,
            pointer: self.pointer.map(|at| at * k),
            ..self.clone()
        }
    }
}

/// Raised by the viewport when a newer request supersedes a render.
pub use graphite_ui_view::Cancel;

/// What a frame resolves once for every item: the eye-relative projector
/// for the requested part of the plan, and the depth range an orthographic
/// depth buffer spans.
pub(crate) struct FrameView {
    pub(crate) projector: Projector,
    pub(crate) depth_low: f32,
    pub(crate) depth_span: f32,
    /// The middle of the visible depths, where an orthographic eye-dome
    /// matches the perspective one.
    pub(crate) focus: f32,
    /// The eye's world height, which height colouring adds back.
    pub(crate) eye_z: f64,
}

impl FrameView {
    pub(crate) fn new(request: &RenderRequest) -> Self {
        let view = &request.list.view;
        let [nearest, farthest] = view.depth;
        let planned = Vec2::new(view.width as f32, view.height as f32);
        let mut projector = view.camera.projector(planned, view.near);
        projector.center -= Vec2::new(request.offset[0] as f32, request.offset[1] as f32);
        projector.size = Vec2::new(request.width as f32, request.height as f32);
        let low = if view.camera.projection == Projection::Perspective {
            nearest.max(view.near)
        } else {
            nearest
        };
        let span = (farthest - low).max(1e-6);
        Self {
            projector,
            depth_low: (low - span * 0.01) as f32,
            depth_span: (span * 1.02) as f32,
            focus: ((low + farthest) * 0.5).max(1e-6) as f32,
            eye_z: view.camera.eye.z,
        }
    }

    /// The projector for an item's own offsets.
    pub(crate) fn placed(&self, item: &DrawItem) -> Projector {
        self.projector.placed(item.eye_relative)
    }
}

/// The list's cuts in an item's own offsets; none for an item they keep
/// whole.
pub(crate) fn item_cuts(list: &DrawList, item: &DrawItem) -> LocalCuts {
    if item.clipped {
        list.cuts.local(item.eye_relative)
    } else {
        LocalCuts::default()
    }
}

/// Lines are drawn this share nearer the eye, so that edges on a surface
/// do not fight it.
pub(crate) const LINE_BIAS: f32 = 2e-3;

/// Whether `distance` along a line falls on a dash of `lengths`, on and off
/// in turn; all zero is solid.
#[inline(always)]
pub(crate) fn dash_on(lengths: [f32; 4], distance: f32) -> bool {
    let total: f32 = lengths.iter().sum();
    if total <= 0. {
        return true;
    }
    let mut at = distance - (distance / total).floor() * total;
    for (index, length) in lengths.iter().enumerate() {
        if at < *length {
            return index % 2 == 0;
        }
        at -= length;
    }
    true
}

/// A see-through fragment's weight in the blend, both renderers alike:
/// McGuire and Bavoil's, its opacity times a falloff with depth normalised
/// over the frame, so nearer fragments count for more in any order.
#[inline(always)]
pub(crate) fn blend_weight(alpha: f32, depth: f32, [low, span]: [f32; 2]) -> f32 {
    let d = ((depth - low) / span).clamp(0., 1.);
    alpha * (0.03 / (1e-5 + d * d * d * d)).clamp(1e-2, 3e3)
}

/// Fragments of see-through layers, every one kept, in shards so that
/// threads seldom wait on each other.
#[derive(Debug, Default)]
pub(crate) struct Fragments {
    shards: Vec<std::sync::Mutex<Vec<(u32, u64)>>>,
}

impl Fragments {
    const SHARDS: usize = 64;

    fn push(&self, cell: usize, key: u64) {
        let shard = &self.shards[cell / 64 % Self::SHARDS];
        let mut shard = shard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shard.push((cell as u32, key));
    }

    /// All fragments by cell, emptying the shards.
    pub(crate) fn sorted(&self) -> Vec<(u32, u64)> {
        let mut all = Vec::new();
        for shard in &self.shards {
            let mut shard = shard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            all.append(&mut shard);
        }
        all.sort_unstable();
        all
    }
}

/// What a frame drew and what it cost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameStats {
    /// The plan: elements and chunks per kind, cost and what was deferred.
    pub plan: PlanStats,
    /// Points that landed in the frame.
    pub drawn: usize,
    /// Drawing, which grows with the cost planned.
    pub draw_ms: f32,
    pub upload_ms: f32,
    /// Copying pixels back from the GPU.
    pub readback_ms: f32,
    pub total_ms: f32,
    /// What the upload cache holds.
    pub cache_bytes: usize,
    /// Chunks left out because the frame's upload budget was spent; they
    /// arrive in the frames after.
    pub waiting: usize,
    /// Rays marched per pixel a ray-marched volume covers: one, a quarter
    /// when each ray spans two pixels a side, zero with no march.
    pub march_share: f32,
    /// Samples a side of each pixel: one when not antialiased.
    pub samples: u32,
}

/// [`FrameStats::march_share`] of a list.
pub(crate) fn march_share(list: &DrawList) -> f32 {
    let marched = list.items.iter().find(|item| item.pass == Pass::Volumes);
    marched.map_or(0., |item| {
        (item.style.volume.factor.max(1) as f32).powi(2).recip()
    })
}

/// What a frame shows at a pixel, read on demand around that pixel only.
pub trait Picks: Any + Send {
    /// The pickable element drawn closest to `x, y` within `radius` frame
    /// pixels; of several equally close, the nearest to the eye.
    fn pick(&self, x: i32, y: i32, radius: i32) -> Option<Hit>;
    /// The ids drawn in the frame pixels from `origin` over `size`, row by
    /// row, `u32::MAX` where nothing is; `None` when they cannot be read.
    fn ids(&self, _origin: [i32; 2], _size: [i32; 2]) -> Option<Vec<u32>> {
        None
    }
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

/// Draws planned frames off the UI thread. A GPU backend renders
/// offscreen, reads the colour target back into a [`Frame`] and keeps the
/// pick target on the GPU for [`Picks`] to read from.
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

/// The ids one draw item owns in a pick buffer: `base..base + len`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    /// The item's index in its draw list.
    pub item: usize,
    pub base: u32,
    pub len: u32,
    pub pickable: bool,
}

/// What a pixel shows: an element of a draw item, by its place in the
/// item's chunk, and its depth from the eye.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub item: usize,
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
    /// Every write as well as the nearest, for see-through layers.
    log: Option<Fragments>,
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
        if let Some(log) = &self.log {
            log.sorted();
        }
    }
    /// A buffer that also keeps every write, for see-through layers.
    pub(crate) fn logging() -> Self {
        let shards = (0..Fragments::SHARDS).map(|_| Default::default()).collect();
        Self {
            log: Some(Fragments { shards }),
            ..Self::default()
        }
    }
    pub(crate) fn log(&self) -> Option<&Fragments> {
        self.log.as_ref()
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
        if let Some(log) = &self.log {
            log.push(cell, key);
        }
        let cell = &self.cells[cell];
        if key < cell.load(Ordering::Relaxed) {
            cell.fetch_min(key, Ordering::Relaxed);
        }
    }
    /// The depth and id at a cell, or `None` when nothing was drawn there.
    #[inline(always)]
    pub fn cell(&self, cell: usize) -> Option<(f32, u32)> {
        let key = self.cells[cell].load(Ordering::Relaxed);
        (key != EMPTY).then(|| Self::unkey(key))
    }
    /// The sample `factor / 2` along and down each `factor`-a-side block of
    /// `fine`, as every renderer picks it.
    pub(crate) fn downsample(&mut self, fine: &PickBuffer, factor: usize) {
        let (width, height) = (fine.width / factor, fine.height / factor);
        self.reset(width, height, fine.spans.iter().copied());
        let middle = factor / 2;
        for (at, cell) in self.cells.iter_mut().enumerate() {
            let (x, y) = (at % width * factor + middle, at / width * factor + middle);
            *cell.get_mut() = fine.raw(x + y * fine.width);
        }
    }
    /// The raw key at a cell, `u64::MAX` when nothing was drawn there.
    #[inline(always)]
    pub(crate) fn raw(&self, cell: usize) -> u64 {
        self.cells[cell].load(Ordering::Relaxed)
    }
    /// The depth and id a key packs.
    #[inline(always)]
    pub(crate) fn unkey(key: u64) -> (f32, u32) {
        let ordered = (key >> 32) as u32;
        let bits = ordered ^ (((!ordered as i32) >> 31) as u32 | SIGN);
        (f32::from_bits(bits), key as u32)
    }
}

impl Picks for PickBuffer {
    fn pick(&self, x: i32, y: i32, radius: i32) -> Option<Hit> {
        let size = [self.width as i32, self.height as i32];
        nearest(x, y, radius, size, &self.spans, |column, row| {
            self.cell(column as usize + row as usize * self.width)
        })
    }
    fn ids(&self, [x, y]: [i32; 2], [width, height]: [i32; 2]) -> Option<Vec<u32>> {
        let (columns, rows) = (self.width as i32, self.height as i32);
        let cell = |column: i32, row: i32| {
            let inside = (0..columns).contains(&column) && (0..rows).contains(&row);
            inside
                .then(|| self.cell((column + row * columns) as usize))
                .flatten()
                .map_or(u32::MAX, |(_, id)| id)
        };
        Some(
            (y..y + height)
                .flat_map(|row| (x..x + width).map(move |column| cell(column, row)))
                .collect(),
        )
    }
}

/// The span an id falls in; spans are in order of their bases.
pub(crate) fn span_of(spans: &[Span], id: u32) -> Option<&Span> {
    let after = spans.partition_point(|span| span.base <= id);
    spans[..after]
        .last()
        .filter(|span| id.wrapping_sub(span.base) < span.len)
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
            let span = span_of(spans, id).filter(|span| span.pickable)?;
            let hit = Hit {
                item: span.item,
                index: (id - span.base) as usize,
                depth,
            };
            (away <= radius * radius).then_some((away, hit))
        })
        .min_by(|(a, near), (b, far)| a.cmp(b).then(near.depth.total_cmp(&far.depth)))
        .map(|(_, hit)| hit)
}

pub(crate) fn elapsed_ms(since: Instant) -> f32 {
    since.elapsed().as_secs_f32() * 1e3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearer_write_wins_and_picking_finds_the_closest_pixel() {
        let mut picks = PickBuffer::default();
        let span = |item, base, len, pickable| Span {
            item,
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
        let hit = |item, index, depth| Some(Hit { item, index, depth });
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
