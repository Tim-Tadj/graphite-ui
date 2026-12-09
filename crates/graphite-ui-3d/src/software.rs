//! The CPU renderer. Threads race points and lines into the pick buffer, where
//! the nearest write wins; a second pass turns each pixel's id into a colour
//! and applies eye-dome lighting from the depths around it.
use crate::backend::{CpuReason, RenderBackend};
use crate::camera::Projector;
use crate::render::{
    Cancel, EyeDome, Frame, FrameStats, PickBuffer, Picks, RenderRequest, Renderer, Span, spans,
};
use crate::scene::{Content, LineSet, NO_COLOR, PointCloud, PointColor, Ramp, Rgb};
use glam::{Vec2, Vec3};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// Points examined per unit of work, and rows shaded per unit.
const CHUNK: usize = 1 << 14;
const BAND: usize = 16;
const MAX_SPLAT: i32 = 32;
/// Subsampled frames grow their splats by the root of the stride, up to this.
pub(crate) const SUBSAMPLE_GROWTH: f32 = 2.5;
pub(crate) const RAMP_STEPS: usize = 256;
const DOME_GAIN: f32 = 300.;
const DOME_NEIGHBOURS: [(f32, f32); 8] = [
    (1., 0.),
    (-1., 0.),
    (0., 1.),
    (0., -1.),
    (0.7, 0.7),
    (-0.7, 0.7),
    (0.7, -0.7),
    (-0.7, -0.7),
];

pub(crate) type Bgr = [u8; 3];

fn bgr([r, g, b]: Rgb) -> Bgr {
    [b, g, r]
}

type Task = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Shift {
    task: Option<Task>,
    round: u64,
    busy: usize,
    closed: bool,
}

#[derive(Default)]
struct Post {
    shift: Mutex<Shift>,
    called: Condvar,
    idle: Condvar,
}

impl Post {
    fn shift(&self) -> MutexGuard<'_, Shift> {
        self.shift.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn serve(&self) {
        let mut seen = 0;
        loop {
            let mut shift = self.shift();
            while shift.round == seen && !shift.closed {
                shift = self
                    .called
                    .wait(shift)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if shift.closed {
                break;
            }
            seen = shift.round;
            let task = shift.task.clone();
            drop(shift);
            if let Some(task) = task {
                task();
            }
            let mut shift = self.shift();
            shift.busy -= 1;
            if shift.busy == 0 {
                self.idle.notify_all();
            }
        }
    }
}

/// Threads that outlive a frame: starting them can cost more than drawing one.
struct Crew {
    post: Arc<Post>,
    workers: usize,
}

impl Crew {
    fn new(workers: usize) -> Self {
        let post = Arc::new(Post::default());
        for _ in 0..workers {
            let post = post.clone();
            std::thread::spawn(move || post.serve());
        }
        Self { post, workers }
    }

    /// Runs the task on every worker and on this thread, and returns once
    /// none of them holds it any more.
    fn run(&self, task: Task) {
        let mut shift = self.post.shift();
        shift.task = Some(task.clone());
        shift.round += 1;
        shift.busy = self.workers;
        drop(shift);
        self.post.called.notify_all();
        task();
        let mut shift = self.post.shift();
        while shift.busy > 0 {
            shift = self
                .post
                .idle
                .wait(shift)
                .unwrap_or_else(PoisonError::into_inner);
        }
        shift.task = None;
    }
}

impl Drop for Crew {
    fn drop(&mut self) {
        self.post.shift().closed = true;
        self.post.called.notify_all();
    }
}

/// The pixels a point or a step along a line covers: a disc as one column
/// span per row, relative to the pixel its centre falls in.
pub(crate) struct Splat {
    rows: Vec<(i32, i32, i32)>,
    /// Even diameters centre on a pixel corner rather than a pixel.
    nudge: f32,
    pub(crate) reach: f32,
}

impl Splat {
    pub(crate) fn new(diameter: f32) -> Self {
        let size = (diameter.round() as i32).clamp(1, MAX_SPLAT);
        let (half, lead) = (size as f32 * 0.5, size / 2);
        let rows = (0..size).map(|row| {
            let dy = row as f32 + 0.5 - half;
            let reach = (half * half - dy * dy).max(0.).sqrt();
            let first = (half - reach - 0.5).ceil() as i32;
            let last = (half + reach - 0.5).floor() as i32;
            (row - lead, first - lead, last + 1 - lead)
        });
        Self {
            rows: rows.collect(),
            nudge: if size % 2 == 0 { 0.5 } else { 0. },
            reach: size as f32,
        }
    }

    /// Returns whether the centre is inside the frame.
    #[inline(always)]
    fn stamp(&self, picks: &PickBuffer, x: f32, y: f32, key: u64) -> bool {
        let (width, height) = (picks.width() as i32, picks.height() as i32);
        let inside = |at: f32, size: i32, margin: f32| at >= -margin && at < size as f32 + margin;
        if !(inside(x, width, self.reach) && inside(y, height, self.reach)) {
            return false;
        }
        let (column, row) = (
            (x + self.nudge).floor() as i32,
            (y + self.nudge).floor() as i32,
        );
        for &(dy, first, last) in &self.rows {
            let row = row + dy;
            if row < 0 || row >= height {
                continue;
            }
            for column in (column + first).max(0)..(column + last).min(width) {
                picks.write(column as usize + row as usize * width as usize, key);
            }
        }
        inside(x, width, 0.) && inside(y, height, 0.)
    }
}

struct PointJob<'a> {
    positions: &'a [Vec3],
    base: u32,
    splat: Splat,
}

struct LineJob<'a> {
    lines: &'a LineSet,
    base: u32,
    splat: Splat,
}

pub(crate) enum Values<'a> {
    Height(&'a [Vec3]),
    Field(&'a [f32]),
}

pub(crate) enum Paint<'a> {
    Flat(Bgr),
    Each(&'a [Rgb]),
    Ramp {
        values: Values<'a>,
        table: Vec<Bgr>,
        low: f32,
        scale: f32,
    },
}

impl<'a> Paint<'a> {
    pub(crate) fn points(cloud: &'a PointCloud, color: &PointColor, height: [f32; 2]) -> Self {
        let mapped = |values, ramp: Ramp, [low, high]: [f32; 2]| {
            let step = |step| bgr(ramp.color(step as f32 / (RAMP_STEPS - 1) as f32));
            Self::Ramp {
                values,
                table: (0..RAMP_STEPS).map(step).collect(),
                low,
                scale: (RAMP_STEPS - 1) as f32 / (high - low).max(f32::MIN_POSITIVE),
            }
        };
        let missing = Self::Flat(bgr(NO_COLOR));
        match color {
            PointColor::Uniform(color) => Self::Flat(bgr(*color)),
            PointColor::Rgb => cloud.colors().map_or(missing, Self::Each),
            PointColor::Height { ramp, range } => mapped(
                Values::Height(cloud.positions()),
                *ramp,
                range.unwrap_or(height),
            ),
            PointColor::Scalar { field, ramp, range } => match cloud.scalar(field) {
                Some(field) => mapped(
                    Values::Field(&field.values),
                    *ramp,
                    range.unwrap_or(field.range),
                ),
                None => missing,
            },
        }
    }

    #[inline(always)]
    fn color(&self, index: usize) -> Bgr {
        match self {
            Self::Flat(color) => *color,
            Self::Each(colors) => bgr(colors[index]),
            Self::Ramp {
                values,
                table,
                low,
                scale,
            } => {
                let value = match values {
                    Values::Height(positions) => positions[index].z,
                    Values::Field(values) => values[index],
                };
                table[(((value - low) * scale) as usize).min(RAMP_STEPS - 1)]
            }
        }
    }
}

struct Shader<'a> {
    span: Span,
    paint: Paint<'a>,
}

/// `log2` of a positive float from its bits, within 0.01.
#[inline(always)]
fn fast_log2(value: f32) -> f32 {
    let bits = value.to_bits();
    let exponent = (bits >> 23) as f32 - 127.;
    let mantissa = (bits & 0x7f_ffff) as f32 * (1. / 8_388_608.);
    exponent + mantissa + 0.346_607 * mantissa * (1. - mantissa)
}

pub(crate) struct Dome {
    pub(crate) offsets: [(i32, i32); 8],
    pub(crate) gain: f32,
    /// Ids below this are points. Lines get the ids above, and neither take
    /// shade nor cast it.
    lit_below: u32,
    /// An orthographic view compares depths directly, at this scale.
    pub(crate) linear: Option<f32>,
}

impl Dome {
    pub(crate) fn new(
        settings: EyeDome,
        scale: f32,
        projector: &Projector,
        lit_below: u32,
    ) -> Self {
        let radius = (settings.radius * scale).max(1.);
        Self {
            offsets: DOME_NEIGHBOURS
                .map(|(x, y)| ((x * radius).round() as i32, (y * radius).round() as i32)),
            gain: settings.strength * DOME_GAIN / DOME_NEIGHBOURS.len() as f32,
            lit_below,
            linear: (!projector.is_perspective()).then(|| projector.ortho_depth_scale()),
        }
    }

    #[inline(always)]
    fn term(&self, depth: f32) -> f32 {
        match self.linear {
            Some(scale) => depth * scale,
            None => fast_log2(depth),
        }
    }

    /// How much of its colour the pixel keeps.
    #[inline(always)]
    fn light(&self, picks: &PickBuffer, x: i32, y: i32, depth: f32) -> f32 {
        let (width, height) = (picks.width() as i32, picks.height() as i32);
        let own = self.term(depth);
        let mut behind = 0.;
        for (dx, dy) in self.offsets {
            let (x, y) = (x + dx, y + dy);
            if x < 0 || y < 0 || x >= width || y >= height {
                continue;
            }
            match picks.cell((x + y * width) as usize) {
                Some((depth, id)) if id < self.lit_below => {
                    behind += (own - self.term(depth)).max(0.);
                }
                _ => {}
            }
        }
        (-behind * self.gain).exp()
    }
}

/// A frame's layers, resolved for drawing. Every thread resolves its own.
struct Pass<'a> {
    projector: Projector,
    points: Vec<PointJob<'a>>,
    lines: Vec<LineJob<'a>>,
    shaders: Vec<Shader<'a>>,
    stride: usize,
    /// The chunks of points to take: a job and where in it to start.
    work: Vec<(usize, usize)>,
    background: Bgr,
    dome: Option<Dome>,
}

impl<'a> Pass<'a> {
    fn new(request: &'a RenderRequest) -> Self {
        let size = Vec2::new(request.width as f32, request.height as f32);
        let projector = request.camera.projector(size);
        let scene = &*request.scene;
        let stride = request.stride.max(1);
        let growth = (stride as f32).sqrt().min(SUBSAMPLE_GROWTH);
        let height_range = scene.bounds();
        let height_range = [height_range.min.z, height_range.max.z];

        let (mut points, mut lines, mut shaders) = (Vec::new(), Vec::new(), Vec::new());
        let (layers, lit_below) = spans(scene);
        for (span, shown) in layers {
            let paint = match &shown.content {
                Content::Points { cloud, style } => {
                    points.push(PointJob {
                        positions: cloud.positions(),
                        base: span.base,
                        splat: Splat::new(style.size * request.scale * growth),
                    });
                    Paint::points(cloud, &style.color, height_range)
                }
                Content::Lines { lines: set, style } => {
                    lines.push(LineJob {
                        lines: set,
                        base: span.base,
                        splat: Splat::new(style.width * request.scale),
                    });
                    set.colors()
                        .map_or(Paint::Flat(bgr(style.color)), Paint::Each)
                }
            };
            shaders.push(Shader { span, paint });
        }
        let jobs = points.iter().enumerate();
        let work = jobs.flat_map(|(job, points)| {
            let starts = (0..points.positions.len()).step_by(CHUNK * stride);
            starts.map(move |start| (job, start))
        });
        Self {
            work: work.collect(),
            projector,
            points,
            lines,
            shaders,
            stride,
            background: bgr(request.settings.background),
            dome: request
                .settings
                .eye_dome
                .map(|settings| Dome::new(settings, request.scale, &projector, lit_below)),
        }
    }
}

fn elapsed_ms(since: Instant) -> f32 {
    since.elapsed().as_secs_f32() * 1e3
}

/// What the threads of one frame share.
struct Job {
    request: RenderRequest,
    cancel: Cancel,
    picks: PickBuffer,
    bgra: Mutex<Vec<u8>>,
    /// The next chunk of points and the next band of rows to take.
    chunk: AtomicUsize,
    band: AtomicUsize,
    splatted: Barrier,
    outlined: Barrier,
    drawn: AtomicUsize,
    splatting: Instant,
    points_ms: OnceLock<f32>,
}

impl Job {
    /// One thread's share: all splat, one of them draws the lines while the
    /// rest wait, then all shade.
    fn work(&self) {
        let pass = Pass::new(&self.request);
        self.drawn.fetch_add(self.splat(&pass), Ordering::Relaxed);
        if self.splatted.wait().is_leader() {
            self.points_ms.get_or_init(|| elapsed_ms(self.splatting));
            for job in &pass.lines {
                draw_lines(job, &pass.projector, &self.picks);
            }
        }
        self.outlined.wait();
        if !self.cancel.is_cancelled() {
            self.shade(&pass);
        }
    }

    /// Takes chunks of points until none are left, and returns how many
    /// landed in the frame.
    fn splat(&self, pass: &Pass) -> usize {
        let mut drawn = 0;
        while !self.cancel.is_cancelled() {
            let next = self.chunk.fetch_add(1, Ordering::Relaxed);
            let Some(&(job, start)) = pass.work.get(next) else {
                break;
            };
            let job = &pass.points[job];
            let end = (start + CHUNK * pass.stride).min(job.positions.len());
            for index in (start..end).step_by(pass.stride) {
                if let Some(pixel) = pass.projector.project(job.positions[index]) {
                    let key = PickBuffer::key(pixel.z, job.base + index as u32);
                    drawn += usize::from(job.splat.stamp(&self.picks, pixel.x, pixel.y, key));
                }
            }
        }
        drawn
    }

    /// Takes bands of rows until none are left, and colours their pixels.
    fn shade(&self, pass: &Pass) {
        let (picks, shaders) = (&self.picks, &pass.shaders);
        let (width, cells) = (picks.width(), picks.width() * picks.height());
        let mut rows = vec![0; width * BAND * 4];
        let mut current = 0;
        loop {
            let first = self.band.fetch_add(1, Ordering::Relaxed) * BAND * width;
            let band = first..(first + BAND * width).min(cells);
            if band.is_empty() {
                break;
            }
            let rows = &mut rows[..band.len() * 4];
            for (cell, pixel) in band.zip(rows.chunks_exact_mut(4)) {
                let color = picks.cell(cell).map_or(pass.background, |(depth, id)| {
                    if id.wrapping_sub(shaders[current].span.base) >= shaders[current].span.len {
                        current = shaders
                            .iter()
                            .position(|shader| id.wrapping_sub(shader.span.base) < shader.span.len)
                            .unwrap_or(current);
                    }
                    let shader = &shaders[current];
                    let color = shader.paint.color((id - shader.span.base) as usize);
                    match &pass.dome {
                        Some(dome) if id < dome.lit_below => {
                            let (x, y) = ((cell % width) as i32, (cell / width) as i32);
                            let light = dome.light(picks, x, y, depth);
                            color.map(|channel| (f32::from(channel) * light + 0.5) as u8)
                        }
                        _ => color,
                    }
                });
                pixel.copy_from_slice(&[color[0], color[1], color[2], u8::MAX]);
            }
            let mut bgra = self.bgra.lock().unwrap_or_else(PoisonError::into_inner);
            bgra[first * 4..][..rows.len()].copy_from_slice(rows);
        }
    }
}

/// The part of `0..=1` along a segment that lies inside the frame, grown by
/// `margin`.
fn clip_to_frame(from: Vec2, to: Vec2, size: Vec2, margin: f32) -> Option<(f32, f32)> {
    let (mut enter, mut leave) = (0_f32, 1_f32);
    let delta = to - from;
    for axis in 0..2 {
        let (low, high) = (-margin - from[axis], size[axis] + margin - from[axis]);
        if delta[axis] == 0. {
            if low > 0. || high < 0. {
                return None;
            }
            continue;
        }
        let (a, b) = (low / delta[axis], high / delta[axis]);
        enter = enter.max(a.min(b));
        leave = leave.min(a.max(b));
    }
    (enter <= leave).then_some((enter, leave))
}

/// A segment as drawn: projected, pulled in front of the near plane and
/// clipped to the frame grown by `margin`, with depths that interpolate
/// linearly along the screen.
pub(crate) struct ScreenSegment {
    pub(crate) from: Vec2,
    pub(crate) to: Vec2,
    pub(crate) depths: [f32; 2],
}

impl ScreenSegment {
    pub(crate) fn new(
        [a, b]: [Vec3; 2],
        projector: &Projector,
        size: Vec2,
        margin: f32,
    ) -> Option<Self> {
        let near = projector.near() * 1.001;
        let (depth_a, depth_b) = (projector.depth(a), projector.depth(b));
        if depth_a < near && depth_b < near {
            return None;
        }
        let pull = |from: Vec3, to: Vec3, depth: f32, other: f32| {
            if depth < near {
                from + (to - from) * ((near - depth) / (other - depth))
            } else {
                from
            }
        };
        let from = projector.project(pull(a, b, depth_a, depth_b))?;
        let to = projector.project(pull(b, a, depth_b, depth_a))?;
        let (start, end) = (Vec2::new(from.x, from.y), Vec2::new(to.x, to.y));
        let (enter, leave) = clip_to_frame(start, end, size, margin)?;
        let (near_end, far_end) = (Self::warp(projector, from.z), Self::warp(projector, to.z));
        let depth = |along: f32| near_end + (far_end - near_end) * along;
        Some(Self {
            from: start + (end - start) * enter,
            to: start + (end - start) * leave,
            depths: [depth(enter), depth(leave)],
        })
    }

    /// Depth is linear along the screen in an orthographic view; its
    /// reciprocal is in perspective. The warp is its own inverse.
    pub(crate) fn warp(projector: &Projector, depth: f32) -> f32 {
        if projector.is_perspective() {
            depth.recip()
        } else {
            depth
        }
    }
}

fn draw_lines(job: &LineJob, projector: &Projector, picks: &PickBuffer) {
    let size = Vec2::new(picks.width() as f32, picks.height() as f32);
    for (index, segment) in job.lines.segments().iter().enumerate() {
        let Some(line) = ScreenSegment::new(*segment, projector, size, job.splat.reach) else {
            continue;
        };
        let steps = (line.to - line.from).abs().max_element().ceil().max(1.);
        let id = job.base + index as u32;
        let [near, far] = line.depths;
        for step in 0..=steps as usize {
            let along = step as f32 / steps;
            let at = line.from + (line.to - line.from) * along;
            let depth = ScreenSegment::warp(projector, near + (far - near) * along);
            job.splat
                .stamp(picks, at.x, at.y, PickBuffer::key(depth, id));
        }
    }
}

/// Renders with every core unless told otherwise, and keeps its threads and
/// its pick buffer between frames.
pub struct SoftwareRenderer {
    crew: Crew,
    spare: PickBuffer,
}

impl Default for SoftwareRenderer {
    fn default() -> Self {
        Self::with_threads(std::thread::available_parallelism().map_or(1, usize::from))
    }
}

impl SoftwareRenderer {
    pub fn with_threads(threads: usize) -> Self {
        Self {
            crew: Crew::new(threads.saturating_sub(1)),
            spare: PickBuffer::default(),
        }
    }
}

impl Renderer for SoftwareRenderer {
    fn render(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Frame> {
        let started = Instant::now();
        let (width, height) = (request.width as usize, request.height as usize);
        let mut picks = std::mem::take(&mut self.spare);
        let spans = Pass::new(request).shaders.into_iter();
        picks.reset(width, height, spans.map(|shader| shader.span));
        let threads = self.crew.workers + 1;
        let job = Arc::new(Job {
            request: request.clone(),
            cancel: cancel.clone(),
            picks,
            bgra: Mutex::new(vec![0; width * height * 4]),
            chunk: AtomicUsize::new(0),
            band: AtomicUsize::new(0),
            splatted: Barrier::new(threads),
            outlined: Barrier::new(threads),
            drawn: AtomicUsize::new(0),
            splatting: Instant::now(),
            points_ms: OnceLock::new(),
        });
        let work = job.clone();
        self.crew.run(Arc::new(move || work.work()));
        let job = Arc::into_inner(job)?;
        if cancel.is_cancelled() {
            self.spare = job.picks;
            return None;
        }
        Some(Frame {
            width: request.width,
            height: request.height,
            bgra: job
                .bgra
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner),
            picks: Box::new(job.picks),
            stats: FrameStats {
                points: request.scene.point_count(),
                drawn: job.drawn.into_inner(),
                stride: request.stride.max(1),
                points_ms: job.points_ms.into_inner().unwrap_or_default(),
                total_ms: elapsed_ms(started),
                readback_ms: 0.,
            },
        })
    }

    fn recycle(&mut self, picks: Box<dyn Picks>) {
        if let Ok(picks) = (picks as Box<dyn std::any::Any>).downcast::<PickBuffer>() {
            self.spare = *picks;
        }
    }

    fn backend(&self) -> RenderBackend {
        RenderBackend::Cpu(CpuReason::Forced)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, Projection, StandardView};
    use crate::render::RenderSettings;
    use crate::scene::{Layer, LineStyle, PointStyle, Scene};
    use std::sync::Arc;

    const BACKGROUND: Rgb = [10, 20, 30];
    const SIZE: usize = 64;

    fn top_down(projection: Projection) -> Camera {
        let mut camera = Camera {
            target: Vec3::ZERO,
            distance: 10.,
            projection,
            ..Camera::default()
        };
        camera.look(StandardView::Top);
        camera
    }

    fn render(scene: Scene, camera: Camera, eye_dome: Option<EyeDome>, stride: usize) -> Frame {
        let request = RenderRequest {
            scene: Arc::new(scene),
            camera,
            width: SIZE as u32,
            height: SIZE as u32,
            scale: 1.,
            stride,
            settings: RenderSettings {
                background: BACKGROUND,
                eye_dome,
            },
            pointer: None,
        };
        SoftwareRenderer::with_threads(3)
            .render(&request, &Cancel::default())
            .expect("not cancelled")
    }

    fn pixel(frame: &Frame, x: usize, y: usize) -> [u8; 4] {
        let at = (x + y * SIZE) * 4;
        frame.bgra[at..at + 4].try_into().unwrap()
    }

    fn uniform(name: &str, points: Vec<Vec3>, color: Rgb, size: f32) -> Layer {
        let color = PointColor::Uniform(color);
        Layer::points(name, PointCloud::new(points), PointStyle { color, size })
    }

    #[test]
    fn splats_are_centred_discs() {
        for (diameter, expected) in [
            (0.2, vec![(0, 0, 1)]),
            (2., vec![(-1, -1, 1), (0, -1, 1)]),
            (3., vec![(-1, -1, 2), (0, -1, 2), (1, -1, 2)]),
            (4., vec![(-2, -1, 1), (-1, -2, 2), (0, -2, 2), (1, -1, 1)]),
        ] {
            assert_eq!(Splat::new(diameter).rows, expected, "diameter {diameter}");
        }
    }

    #[test]
    fn the_nearer_point_wins_in_bgra_and_in_the_pick_buffer() {
        let (red, green) = ([200, 40, 30], [20, 180, 60]);
        for projection in [Projection::Perspective, Projection::Orthographic] {
            for flipped in [false, true] {
                let (low, high) = (Vec3::new(0., 0., -1.), Vec3::new(0., 0., 2.));
                let mut layers = [
                    uniform("low", vec![Vec3::new(3., 3., 0.), low], red, 1.),
                    uniform("high", vec![high], green, 1.),
                ];
                if flipped {
                    layers.reverse();
                }
                let high_layer = usize::from(!flipped);
                let scene = layers.into_iter().fold(Scene::new(), Scene::with);
                let frame = render(scene, top_down(projection), None, 1);
                let centre = SIZE / 2;
                assert_eq!(
                    pixel(&frame, centre, centre),
                    [60, 180, 20, 255],
                    "{projection:?}"
                );
                assert_eq!(pixel(&frame, 1, 1), [30, 20, 10, 255], "background");
                let hit = frame.picks.pick(centre as i32, centre as i32, 0).unwrap();
                assert_eq!((hit.layer, hit.index), (high_layer, 0));
                assert!((hit.depth - 8.).abs() < 1e-4, "depth {}", hit.depth);
                assert_eq!(frame.stats.points, 3);
                assert_eq!(frame.stats.drawn, 3);
            }
        }
    }

    #[test]
    fn colour_modes_map_points_through_rgb_ramps_and_ranges() {
        let positions = vec![Vec3::new(-2., 0., 0.), Vec3::new(2., 0., 4.)];
        let cloud = PointCloud::new(positions)
            .with_colors(vec![[1, 2, 3], [4, 5, 6]])
            .with_scalar("Intensity", vec![0., 10.]);
        let ramp = Ramp::Viridis;
        let field: Arc<str> = "Intensity".into();
        let reversed = |rgb: Rgb| [rgb[2], rgb[1], rgb[0], 255];
        for (color, left, right) in [
            (PointColor::Rgb, [1, 2, 3], [4, 5, 6]),
            (
                PointColor::Height { ramp, range: None },
                ramp.color(0.),
                ramp.color(1.),
            ),
            (
                PointColor::Height {
                    ramp,
                    range: Some([-4., 4.]),
                },
                ramp.color(0.5),
                ramp.color(1.),
            ),
            (
                PointColor::Scalar {
                    field: field.clone(),
                    ramp,
                    range: None,
                },
                ramp.color(0.),
                ramp.color(1.),
            ),
            (
                PointColor::Scalar {
                    field,
                    ramp,
                    range: Some([5., 20.]),
                },
                ramp.color(0.),
                ramp.color(1. / 3.),
            ),
        ] {
            let style = PointStyle {
                color: color.clone(),
                size: 1.,
            };
            let scene = Scene::new().with(Layer::points("cloud", cloud.clone(), style));
            let frame = render(scene, top_down(Projection::Orthographic), None, 1);
            let lit: Vec<[u8; 4]> = (0..SIZE * SIZE)
                .map(|at| pixel(&frame, at / SIZE, at % SIZE))
                .filter(|pixel| *pixel != reversed(BACKGROUND))
                .collect();
            let close = |a: [u8; 4], b: Rgb| {
                let b = reversed(b);
                (0..4).all(|channel| a[channel].abs_diff(b[channel]) <= 2)
            };
            assert_eq!(lit.len(), 2, "{color:?}");
            assert!(
                close(lit[0], left) && close(lit[1], right),
                "{color:?}: {lit:?}"
            );
        }
    }

    #[test]
    fn strides_subsample_lines_draw_and_cancelled_renders_stop() {
        let row = |z: f32| (0..40).map(move |x| Vec3::new(x as f32 * 0.1 - 2., 0., z));
        let scene = || {
            let line = LineSet::new(vec![[Vec3::new(-3., -2., 0.), Vec3::new(3., -2., 0.)]]);
            let style = LineStyle {
                color: [9, 9, 9],
                width: 1.,
            };
            Scene::new()
                .with(uniform("row", row(0.).collect(), [255, 255, 255], 1.))
                .with(Layer::lines("line", line, style).reference())
        };
        let camera = top_down(Projection::Orthographic);
        let full = render(scene(), camera, None, 1);
        let sparse = render(scene(), camera, None, 4);
        assert_eq!((full.stats.drawn, sparse.stats.drawn), (40, 10));
        assert_eq!(sparse.stats.stride, 4);

        let line_row = (0..SIZE)
            .find(|y| pixel(&full, SIZE / 2, *y) == [9, 9, 9, 255])
            .expect("the line is drawn");
        assert!(
            line_row > SIZE / 2,
            "y is down: the line at -Y is below centre"
        );
        let drawn = (0..SIZE).filter(|x| pixel(&full, *x, line_row) == [9, 9, 9, 255]);
        assert!(drawn.count() > SIZE / 2);
        assert_eq!(full.picks.pick(SIZE as i32 / 2, line_row as i32, 0), None);

        let request = RenderRequest {
            scene: Arc::new(scene()),
            camera,
            width: 8,
            height: 8,
            scale: 1.,
            stride: 1,
            settings: RenderSettings {
                background: BACKGROUND,
                eye_dome: None,
            },
            pointer: None,
        };
        let cancel = Cancel::default();
        cancel.cancel();
        assert!(
            SoftwareRenderer::default()
                .render(&request, &cancel)
                .is_none()
        );
    }

    #[test]
    fn eye_dome_lighting_darkens_points_behind_their_neighbours_but_not_beside_lines() {
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let plate = |z: f32, from: i32, to: i32| {
                (from..to)
                    .flat_map(move |x| (-20..20).map(move |y| (x, y)))
                    .map(move |(x, y)| Vec3::new(x as f32 * 0.1, y as f32 * 0.1, z))
            };
            let points: Vec<Vec3> = plate(0., -20, 0).chain(plate(1., 0, 20)).collect();
            let (white, ink) = ([255, 255, 255], [9, 9, 9]);
            let scene = || {
                let wire = [Vec3::new(-1.6, -3., 0.2), Vec3::new(-1.6, 3., 0.2)];
                let style = LineStyle {
                    color: ink,
                    width: 1.,
                };
                Scene::new()
                    .with(Layer::lines("wire", LineSet::new(vec![wire]), style))
                    .with(uniform("step", points.clone(), white, 3.))
            };
            let camera = top_down(projection);
            let flat = render(scene(), camera, None, 1);
            let lit = render(scene(), camera, Some(EyeDome::default()), 1);
            let centre = SIZE / 2;
            let brightness = |frame: &Frame, x: usize| pixel(frame, x, centre)[0];
            let step = (centre - 3..centre)
                .find(|x| brightness(&lit, *x) < 200)
                .unwrap_or_else(|| panic!("{projection:?}: no shade below the step"));
            assert_eq!(brightness(&flat, step), 255);
            assert_eq!(
                brightness(&lit, centre + 6),
                255,
                "the raised plate stays lit"
            );
            assert_eq!(brightness(&lit, centre - 6), 255, "flat ground stays lit");
            let wire = (0..centre)
                .find(|x| brightness(&lit, *x) == ink[0])
                .unwrap_or_else(|| panic!("{projection:?}: the wire keeps its colour"));
            let beside = [brightness(&lit, wire - 1), brightness(&lit, wire + 1)];
            assert_eq!(beside, [255, 255], "{projection:?}: a line casts no shade");
        }
    }

    #[test]
    fn fast_log2_tracks_log2() {
        for value in [1e-3_f32, 0.5, 1., 1.5, 3., 1000., 123_456.] {
            assert!((fast_log2(value) - value.log2()).abs() < 0.01, "{value}");
        }
    }
}
