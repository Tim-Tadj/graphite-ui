//! The GPU renderer. One device, queue and upload cache serve every viewport
//! in the process. Points are instanced discs snapped to the pixel grid, and
//! lines are projected and clipped on the GPU and drawn as stepped discs, into
//! colour, id-and-depth and depth targets; a full-screen pass applies eye-dome
//! lighting into BGRA. The BGRA, the count of points drawn and the ids around
//! the pointer go into one reused staging buffer whose mapping is requested
//! with the submission, so the next frame draws while this one comes back.
//! The rest of the id target stays on the GPU until a pick needs it.
use crate::backend::{CpuReason, Preference, RenderBackend, report, screen};
use crate::camera::Projector;
use crate::render::{
    Cancel, Frame, FrameStats, Hit, Pending, Picks, RenderRequest, Renderer, Span, elapsed_ms,
    nearest, spans,
};
use crate::scene::{Aabb, Content, Layer, PointCloud, PointColor, Rgb};
use crate::software::{Bgr, Dome, Paint, SUBSAMPLE_GROWTH, SoftwareRenderer, Splat, Values};
use glam::Vec2;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::time::{Duration, Instant};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const PICK: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const OUT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const EMPTY: u32 = u32::MAX;
/// The side, in logical pixels, of the square of ids a frame brings back
/// around the pointer; picks inside it need no copy of their own.
const TILE: f32 = 64.;
const PICK_BYTES: u32 = 8;
const VIEW_WORDS: usize = 48;
const DRAW_WORDS: usize = 8 + 256;
/// Spare pick textures and staging buffers kept for the next frames.
const POOL: usize = 3;
/// Targets grow in steps of this many pixels, so resizing reuses them.
const BUCKET: u32 = 64;
const COUNT_GROUP: u32 = 256;
const MAX_GROUPS: u32 = 65_535;
/// The staging bytes between the image and the tile that hold the count.
const COUNT_BYTES: u64 = 256;
/// Far longer than a frame takes: a driver that has not answered by then has
/// hung, and the viewport moves on rather than wait for it.
const FRAME_WAIT: Duration = Duration::from_secs(5);
/// What a pick on the UI thread may wait for ids outside the tile.
const PICK_WAIT: Duration = Duration::from_millis(100);
const PAINT_FLAT: u32 = 0;
const PAINT_EACH: u32 = 1;
const PAINT_HEIGHT: u32 = 2;
const PAINT_FIELD: u32 = 3;

/// The device every renderer in the process shares while any holds it.
static SHARED: Mutex<Weak<Gpu>> = Mutex::new(Weak::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn pack([red, green, blue]: Rgb) -> u32 {
    u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue)
}

fn pack_bgr([blue, green, red]: Bgr) -> u32 {
    pack([red, green, blue])
}

fn packed(colors: &[Rgb]) -> Cow<'static, [u8]> {
    Cow::Owned(
        colors
            .iter()
            .flat_map(|color| pack(*color).to_le_bytes())
            .collect(),
    )
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap_or_default())
}

/// Bytes per row of a copy, padded as buffer copies require.
fn padded_row(bytes: u32) -> u32 {
    bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// The square of `side` around `centre`, moved inside a `frame`.
fn region(centre: [i32; 2], side: i32, frame: [i32; 2]) -> ([i32; 2], [i32; 2]) {
    let size = frame.map(|length| side.min(length));
    let origin = [0, 1].map(|axis| (centre[axis] - side / 2).clamp(0, frame[axis] - size[axis]));
    (origin, size)
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

fn copy_ids(
    encoder: &mut wgpu::CommandEncoder,
    ids: &wgpu::Texture,
    (origin, size): ([i32; 2], [i32; 2]),
    buffer: &wgpu::Buffer,
    offset: u64,
    row: u32,
) {
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: ids,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: origin[0] as u32,
                y: origin[1] as u32,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        wgpu::Extent3d {
            width: size[0] as u32,
            height: size[1] as u32,
            depth_or_array_layers: 1,
        },
    );
}

/// What went wrong on the GPU.
#[derive(Debug)]
enum Fault {
    Error(wgpu::Error),
    Lost(wgpu::DeviceLostReason, String),
    Wait(wgpu::PollError),
    /// A mapping that failed.
    Unmapped,
}

impl Fault {
    /// Why the CPU takes over; `None` when the device was let go on purpose.
    fn reason(&self) -> Option<CpuReason> {
        Some(match self {
            Self::Error(wgpu::Error::OutOfMemory { .. }) => CpuReason::OutOfMemory,
            Self::Lost(wgpu::DeviceLostReason::Destroyed, _) => return None,
            Self::Lost(..) | Self::Wait(wgpu::PollError::Timeout) | Self::Unmapped => {
                CpuReason::DeviceLost
            }
            Self::Error(_) | Self::Wait(_) => CpuReason::DeviceFailed,
        })
    }
}

/// Records the first failure of a device and logs it.
fn record(failure: &Mutex<Option<CpuReason>>, fault: Fault) -> Option<CpuReason> {
    let reason = fault.reason()?;
    let mut failure = lock(failure);
    if failure.is_none() {
        match &fault {
            Fault::Error(error) => log::warn!("3D viewport GPU error: {error}"),
            Fault::Lost(_, message) => log::warn!("3D viewport GPU device lost: {message}"),
            Fault::Wait(error) => log::warn!("3D viewport GPU wait failed: {error}"),
            Fault::Unmapped => log::warn!("3D viewport GPU readback failed"),
        }
    }
    Some(*failure.get_or_insert(reason))
}

/// Asks for `buffer` to be mapped once the work before it is done. With a
/// clock, the report is how long the queue spent on this work rather than on
/// what was queued before it.
fn request_map(
    buffer: &wgpu::Buffer,
    clock: Option<(Arc<Mutex<Instant>>, Instant)>,
) -> mpsc::Receiver<Option<Duration>> {
    let (sent, mapped) = mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let busy = clock.map_or(Duration::ZERO, |(idle, submitted)| {
                let now = Instant::now();
                let mut idle = lock(&idle);
                let begun = (*idle).max(submitted);
                *idle = now;
                now.saturating_duration_since(begun)
            });
            sent.send(result.is_ok().then_some(busy)).ok();
        });
    mapped
}

/// A slice on the GPU, keyed by the address of its data. The weak handle
/// keeps that address from being reused while the entry exists, and tells
/// when the application has let the data go.
struct Upload {
    alive: Box<dyn Fn() -> bool + Send>,
    buffers: Vec<wgpu::Buffer>,
}

type Uploads = HashMap<usize, Upload>;

/// One instanced draw of part of a layer: its uniform words and the buffers
/// it reads.
struct Draw {
    words: Vec<u32>,
    reads: [Option<wgpu::Buffer>; 3],
    count: u32,
    lines: bool,
}

fn part(buffers: &Option<Vec<wgpu::Buffer>>, chunk: usize) -> Option<wgpu::Buffer> {
    buffers.as_ref()?.get(chunk).cloned()
}

fn field_values<'a>(cloud: &'a PointCloud, color: &PointColor) -> Option<&'a Arc<[f32]>> {
    match color {
        PointColor::Scalar { field, .. } => cloud.scalar(field).map(|field| &field.values),
        _ => None,
    }
}

struct Pipelines {
    view_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    shade_layout: wgpu::BindGroupLayout,
    counter_layout: wgpu::BindGroupLayout,
    points: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    shade: wgpu::RenderPipeline,
    count: wgpu::ComputePipeline,
}

impl Pipelines {
    fn new(device: &wgpu::Device) -> Self {
        use wgpu::ShaderStages as Stage;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("viewport"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu.wgsl").into()),
        });
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let buffer = |ty| wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let uniform = buffer(wgpu::BufferBindingType::Uniform);
        let storage = buffer(wgpu::BufferBindingType::Storage { read_only: true });
        let target = |sample_type| wgpu::BindingType::Texture {
            sample_type,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let drawing = Stage::VERTEX | Stage::COMPUTE;
        let view_layout = layout(
            "view",
            &[entry(0, Stage::VERTEX_FRAGMENT | Stage::COMPUTE, uniform)],
        );
        let draw_layout = layout(
            "draw",
            &[
                entry(0, drawing, uniform),
                entry(1, drawing, storage),
                entry(2, drawing, storage),
                entry(3, drawing, storage),
            ],
        );
        let shade_layout = layout(
            "shade",
            &[
                entry(
                    5,
                    Stage::FRAGMENT,
                    target(wgpu::TextureSampleType::Float { filterable: false }),
                ),
                entry(6, Stage::FRAGMENT, target(wgpu::TextureSampleType::Uint)),
            ],
        );
        let counter_layout = layout(
            "counter",
            &[entry(
                0,
                Stage::COMPUTE,
                buffer(wgpu::BufferBindingType::Storage { read_only: false }),
            )],
        );
        let geometry = [Some(COLOR.into()), Some(PICK.into())];
        let depth = wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let pipeline_layout = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let pipeline = |label,
                        group: &wgpu::BindGroupLayout,
                        targets: &[Option<wgpu::ColorTargetState>],
                        depth: Option<wgpu::DepthStencilState>| {
            let layout = pipeline_layout(label, &[Some(&view_layout), Some(group)]);
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(&format!("{label}_vertex")),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(&format!("{label}_fragment")),
                    targets,
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: depth,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let points = pipeline("point", &draw_layout, &geometry, Some(depth.clone()));
        let lines = pipeline("line", &draw_layout, &geometry, Some(depth));
        let shade = pipeline("shade", &shade_layout, &[Some(OUT.into())], None);
        let count_layout = pipeline_layout(
            "count",
            &[
                Some(&view_layout),
                Some(&draw_layout),
                Some(&counter_layout),
            ],
        );
        let count = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("count"),
            layout: Some(&count_layout),
            module: &module,
            entry_point: Some("count_points"),
            compilation_options: Default::default(),
            cache: None,
        });
        Self {
            view_layout,
            draw_layout,
            shade_layout,
            counter_layout,
            points,
            lines,
            shade,
            count,
        }
    }
}

/// The device and what every renderer on it shares: pipelines, uploads,
/// pools, and the failure that ends it.
struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: (String, wgpu::DeviceType),
    backend: RenderBackend,
    failure: Arc<Mutex<Option<CpuReason>>>,
    pipelines: Pipelines,
    empty: wgpu::Buffer,
    uploads: Mutex<Uploads>,
    picks: Mutex<Vec<wgpu::Texture>>,
    staging: Mutex<Vec<wgpu::Buffer>>,
    /// When the queue last finished a frame.
    idle: Arc<Mutex<Instant>>,
    /// Points per storage buffer, within the binding limit.
    chunk: usize,
    draw_stride: usize,
    max_side: u32,
}

impl Gpu {
    /// The process's device, opened unless a working one is held.
    fn shared(preference: Preference) -> Result<Arc<Self>, CpuReason> {
        let mut slot = lock(&SHARED);
        if let Some(gpu) = slot.upgrade().filter(|gpu| gpu.failure().is_none()) {
            screen(preference, Some((gpu.adapter.0.as_str(), gpu.adapter.1)))?;
            return Ok(gpu);
        }
        let gpu = Arc::new(Self::open(preference)?);
        *slot = Arc::downgrade(&gpu);
        Ok(gpu)
    }

    fn open(preference: Preference) -> Result<Self, CpuReason> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .ok();
        let info = adapter.as_ref().map(wgpu::Adapter::get_info);
        screen(
            preference,
            info.as_ref()
                .map(|info| (info.name.as_str(), info.device_type)),
        )?;
        let (Some(adapter), Some(info)) = (adapter, info) else {
            return Err(CpuReason::NoAdapter);
        };
        let needed = wgpu::DownlevelFlags::VERTEX_STORAGE | wgpu::DownlevelFlags::COMPUTE_SHADERS;
        if !adapter.get_downlevel_capabilities().flags.contains(needed) {
            log::warn!(
                "{} cannot read storage buffers in vertex shaders or run compute shaders",
                info.name
            );
            return Err(CpuReason::DeviceFailed);
        }
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("graphite-ui-3d"),
            required_limits: limits.clone(),
            ..Default::default()
        }))
        .map_err(|error| {
            log::warn!("{}: {error}", info.name);
            CpuReason::DeviceFailed
        })?;
        let failure = Arc::new(Mutex::new(None));
        let lost = failure.clone();
        device.set_device_lost_callback(move |reason, message| {
            record(&lost, Fault::Lost(reason, message));
        });
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipelines = Pipelines::new(&device);
        if let Some(error) = pollster::block_on(scope.pop()) {
            log::warn!("3D viewport GPU pipelines failed: {error}");
            return Err(CpuReason::DeviceFailed);
        }
        let failed = failure.clone();
        device.on_uncaptured_error(Arc::new(move |error| {
            record(&failed, Fault::Error(error));
        }));
        let empty = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("empty"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let binding_limit = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let align = limits.min_uniform_buffer_offset_alignment as usize;
        Ok(Self {
            device,
            queue,
            backend: RenderBackend::Gpu {
                adapter: info.name.clone(),
                api: format!("{:?}", info.backend),
            },
            adapter: (info.name, info.device_type),
            failure,
            pipelines,
            empty,
            uploads: Mutex::default(),
            picks: Mutex::default(),
            staging: Mutex::default(),
            idle: Arc::new(Mutex::new(Instant::now())),
            chunk: (binding_limit / 12) as usize,
            draw_stride: (DRAW_WORDS * 4).next_multiple_of(align),
            max_side: limits.max_texture_dimension_2d,
        })
    }

    fn failure(&self) -> Option<CpuReason> {
        *lock(&self.failure)
    }

    fn fail(&self, fault: Fault) -> Option<CpuReason> {
        record(&self.failure, fault)
    }

    /// The target size for a frame: rounded up so that resizing by a few
    /// pixels keeps the textures it has.
    fn bucket(&self, (width, height): (u32, u32)) -> (u32, u32) {
        let grow = |side: u32| side.next_multiple_of(BUCKET).min(self.max_side).max(side);
        (grow(width), grow(height))
    }

    fn pick_texture(&self, size: (u32, u32)) -> wgpu::Texture {
        let mut pool = lock(&self.picks);
        while let Some(texture) = pool.pop() {
            if (texture.width(), texture.height()) == size {
                return texture;
            }
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC;
        texture(&self.device, "picks", size, PICK, usage)
    }

    fn staging(&self, size: u64) -> wgpu::Buffer {
        let mut pool = lock(&self.staging);
        while let Some(buffer) = pool.pop() {
            if buffer.size() == size {
                return buffer;
            }
        }
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn keep<T>(pool: &Mutex<Vec<T>>, item: T) {
        let mut pool = lock(pool);
        if pool.len() < POOL {
            pool.push(item);
        }
    }

    /// Waits at most `limit` for a requested mapping and returns the time
    /// the queue spent on its work.
    fn await_map(
        &self,
        submission: wgpu::SubmissionIndex,
        mapped: &mpsc::Receiver<Option<Duration>>,
        limit: Duration,
    ) -> Result<Duration, Fault> {
        let wait = wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(limit),
        };
        self.device.poll(wait).map_err(Fault::Wait)?;
        match mapped.recv_timeout(limit) {
            Ok(Some(busy)) => Ok(busy),
            Ok(None) => Err(Fault::Unmapped),
            Err(_) => Err(Fault::Wait(wgpu::PollError::Timeout)),
        }
    }

    /// Puts `data` on the GPU unless it is there; `bytes` is only made for
    /// an upload, `items` per buffer.
    fn upload<'a, T: Send + Sync + 'static>(
        &self,
        uploads: &mut Uploads,
        data: &Arc<[T]>,
        width: usize,
        items: usize,
        bytes: impl FnOnce() -> Cow<'a, [u8]>,
    ) -> Result<Vec<wgpu::Buffer>, CpuReason> {
        let key = Arc::as_ptr(data).cast::<u8>() as usize;
        if let Some(upload) = uploads.get(&key).filter(|upload| (upload.alive)()) {
            return Ok(upload.buffers.clone());
        }
        let bytes = bytes();
        let parts = || bytes.chunks(items.max(1) * width);
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let buffers: Vec<wgpu::Buffer> = parts()
            .map(|part| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("scene data"),
                    size: part.len() as u64,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        if let Some(error) = pollster::block_on(scope.pop()) {
            return Err(self
                .fail(Fault::Error(error))
                .unwrap_or(CpuReason::OutOfMemory));
        }
        for (buffer, part) in buffers.iter().zip(parts()) {
            self.queue.write_buffer(buffer, 0, part);
        }
        let owner = Arc::downgrade(data);
        uploads.insert(
            key,
            Upload {
                alive: Box::new(move || owner.strong_count() > 0),
                buffers: buffers.clone(),
            },
        );
        Ok(buffers)
    }

    fn draws(
        &self,
        layers: &[(Span, &Layer)],
        request: &RenderRequest,
    ) -> Result<Vec<Draw>, CpuReason> {
        let stride = request.stride.max(1);
        let growth = (stride as f32).sqrt().min(SUBSAMPLE_GROWTH);
        let bounds = request.scene.bounds();
        let mut uploads = lock(&self.uploads);
        uploads.retain(|_, upload| (upload.alive)());
        let mut draws = Vec::new();
        for (span, layer) in layers {
            match &layer.content {
                Content::Points { cloud, style } => {
                    let positions = cloud.shared_positions();
                    let places = self.upload(&mut uploads, positions, 12, self.chunk, || {
                        Cow::Borrowed(bytemuck::cast_slice(&positions[..]))
                    })?;
                    let paint = Paint::points(cloud, &style.color, [bounds.min.z, bounds.max.z]);
                    let (kind, flat, ramp, low, scale) = match &paint {
                        Paint::Flat(color) => (PAINT_FLAT, pack_bgr(*color), None, 0., 0.),
                        Paint::Each(_) => (PAINT_EACH, 0, None, 0., 0.),
                        Paint::Ramp {
                            values,
                            table,
                            low,
                            scale,
                        } => {
                            let kind = match values {
                                Values::Height(_) => PAINT_HEIGHT,
                                Values::Field(_) => PAINT_FIELD,
                            };
                            (kind, 0, Some(table), *low, *scale)
                        }
                    };
                    let colors =
                        match cloud.shared_colors().filter(|_| kind == PAINT_EACH) {
                            Some(colors) => {
                                Some(self.upload(&mut uploads, colors, 4, self.chunk, || {
                                    packed(colors)
                                })?)
                            }
                            None => None,
                        };
                    let field =
                        match field_values(cloud, &style.color).filter(|_| kind == PAINT_FIELD) {
                            Some(values) => {
                                Some(self.upload(&mut uploads, values, 4, self.chunk, || {
                                    Cow::Borrowed(bytemuck::cast_slice(&values[..]))
                                })?)
                            }
                            None => None,
                        };
                    let splat = Splat::new(style.size * request.scale * growth).reach;
                    for (chunk, start) in (0..positions.len()).step_by(self.chunk).enumerate() {
                        let end = (start + self.chunk).min(positions.len());
                        let first = start.div_ceil(stride) * stride;
                        if first >= end {
                            continue;
                        }
                        let mut words = vec![
                            span.base + start as u32,
                            (first - start) as u32,
                            stride as u32,
                            kind,
                            splat.to_bits(),
                            flat,
                            low.to_bits(),
                            scale.to_bits(),
                        ];
                        words.resize(DRAW_WORDS, 0);
                        for (word, color) in words[8..].iter_mut().zip(ramp.into_iter().flatten()) {
                            *word = pack_bgr(*color);
                        }
                        draws.push(Draw {
                            words,
                            reads: [
                                places.get(chunk).cloned(),
                                part(&colors, chunk),
                                part(&field, chunk),
                            ],
                            count: ((end - 1 - first) / stride + 1) as u32,
                            lines: false,
                        });
                    }
                }
                Content::Lines { lines, style } => {
                    let segments = lines.shared_segments();
                    let items = (self.chunk / 2).max(1);
                    let places = self.upload(&mut uploads, segments, 24, items, || {
                        Cow::Borrowed(bytemuck::cast_slice(&segments[..]))
                    })?;
                    let colors = match lines.shared_colors() {
                        Some(colors) => {
                            Some(self.upload(&mut uploads, colors, 4, items, || packed(colors))?)
                        }
                        None => None,
                    };
                    let kind = if colors.is_some() {
                        PAINT_EACH
                    } else {
                        PAINT_FLAT
                    };
                    let reach = Splat::new(style.width * request.scale).reach;
                    for (chunk, start) in (0..segments.len()).step_by(items).enumerate() {
                        let mut words = vec![
                            span.base + start as u32,
                            0,
                            1,
                            kind,
                            reach.to_bits(),
                            pack(style.color),
                            0,
                            0,
                        ];
                        words.resize(DRAW_WORDS, 0);
                        draws.push(Draw {
                            words,
                            reads: [places.get(chunk).cloned(), part(&colors, chunk), None],
                            count: ((start + items).min(segments.len()) - start) as u32,
                            lines: true,
                        });
                    }
                }
            }
        }
        Ok(draws)
    }
}

/// Drops uploads whose data the application has let go. It skips a busy
/// cache, as each frame evicts before it uploads.
pub(crate) fn evict() {
    let Some(gpu) = SHARED.try_lock().ok().and_then(|slot| slot.upgrade()) else {
        return;
    };
    if let Ok(mut uploads) = gpu.uploads.try_lock() {
        uploads.retain(|_, upload| (upload.alive)());
    }
}

/// The view uniform: the projector, the depth range, eye-dome settings and
/// the background.
fn view_words(
    request: &RenderRequest,
    projector: &Projector,
    bounds: Aabb,
    lit_below: u32,
) -> Vec<u32> {
    let frame = projector.size();
    // The depth buffer only orders; real depths go to the id target.
    let depths = bounds.corners().map(|corner| projector.depth(corner));
    let (low, high) = depths
        .iter()
        .fold((f32::MAX, f32::MIN), |(low, high), depth| {
            (low.min(*depth), high.max(*depth))
        });
    let (low, span) = if low.is_finite() && high.is_finite() {
        let low = low.max(projector.near());
        let span = (high - low).max(1e-6);
        (low - span * 0.01, span * 1.02)
    } else {
        (0., 1.)
    };
    let dome = request
        .settings
        .eye_dome
        .map(|settings| Dome::new(settings, request.scale, projector, lit_below));
    let [red, green, blue] = request
        .settings
        .background
        .map(|channel| f32::from(channel) / 255.);
    let mut view = vec![
        projector.eye.x.to_bits(),
        projector.eye.y.to_bits(),
        projector.eye.z.to_bits(),
        u32::from(projector.is_perspective()),
        projector.right.x.to_bits(),
        projector.right.y.to_bits(),
        projector.right.z.to_bits(),
        projector.scale.to_bits(),
        projector.up.x.to_bits(),
        projector.up.y.to_bits(),
        projector.up.z.to_bits(),
        projector.near().max(f32::MIN).to_bits(),
        projector.forward.x.to_bits(),
        projector.forward.y.to_bits(),
        projector.forward.z.to_bits(),
        low.to_bits(),
        projector.center.x.to_bits(),
        projector.center.y.to_bits(),
        frame.x.to_bits(),
        frame.y.to_bits(),
        span.to_bits(),
        lit_below,
        u32::from(dome.is_some()),
        dome.as_ref().map_or(0., |dome| dome.gain).to_bits(),
        dome.as_ref()
            .and_then(|dome| dome.linear)
            .unwrap_or(0.)
            .to_bits(),
        u32::from(dome.as_ref().is_some_and(|dome| dome.linear.is_some())),
        0,
        0,
        red.to_bits(),
        green.to_bits(),
        blue.to_bits(),
        1_f32.to_bits(),
    ];
    let offsets = dome.as_ref().map_or([(0, 0); 8], |dome| dome.offsets);
    view.extend(offsets.iter().flat_map(|&(x, y)| [x as u32, y as u32]));
    view
}

struct Tile {
    origin: [i32; 2],
    size: [i32; 2],
    cells: Vec<[u32; 2]>,
}

impl Tile {
    fn read(bytes: &[u8], (origin, size): ([i32; 2], [i32; 2]), row: u32) -> Self {
        let cells = (0..size[1] as usize)
            .flat_map(|line| {
                (0..size[0] as usize)
                    .map(move |column| line * row as usize + column * PICK_BYTES as usize)
            })
            .map(|at| [word(bytes, at), word(bytes, at + 4)])
            .collect();
        Self {
            origin,
            size,
            cells,
        }
    }
    fn covers(&self, [left, top, right, bottom]: [i32; 4]) -> bool {
        let [x, y] = self.origin;
        left >= x && top >= y && right < x + self.size[0] && bottom < y + self.size[1]
    }
    fn cell(&self, column: i32, row: i32) -> Option<(f32, u32)> {
        let at = (column - self.origin[0]) + (row - self.origin[1]) * self.size[0];
        let [id, depth] = self.cells[at as usize];
        (id != EMPTY).then_some((f32::from_bits(depth), id))
    }
}

/// A frame's id target, with the tile around the pointer that came back
/// with the frame; the rest is copied back only when a pick needs it.
struct GpuPicks {
    gpu: Arc<Gpu>,
    texture: Option<wgpu::Texture>,
    size: [i32; 2],
    tile_side: i32,
    spans: Vec<Span>,
    tile: Mutex<Option<Tile>>,
}

impl GpuPicks {
    fn read(&self, x: i32, y: i32, radius: i32) -> Option<Tile> {
        let (texture, gpu) = (self.texture.as_ref()?, &self.gpu);
        if gpu.failure().is_some() {
            return None;
        }
        let area = region([x, y], self.tile_side.max(2 * radius + 1), self.size);
        let row = padded_row(area.1[0] as u32 * PICK_BYTES);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pick tile"),
            size: u64::from(row) * area.1[1] as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        copy_ids(&mut encoder, texture, area, &buffer, 0, row);
        let submission = gpu.queue.submit([encoder.finish()]);
        let mapped = request_map(&buffer, None);
        match gpu.await_map(submission, &mapped, PICK_WAIT) {
            Ok(_) => {}
            // A busy GPU costs this pick only; the next frame brings a tile.
            Err(Fault::Wait(wgpu::PollError::Timeout)) => return None,
            Err(fault) => {
                gpu.fail(fault);
                return None;
            }
        }
        let bytes = buffer.slice(..).get_mapped_range().ok()?;
        Some(Tile::read(&bytes, area, row))
    }
}

impl Picks for GpuPicks {
    fn pick(&self, x: i32, y: i32, radius: i32) -> Option<Hit> {
        let [width, height] = self.size;
        let wanted = [
            (x - radius).max(0),
            (y - radius).max(0),
            (x + radius).min(width - 1),
            (y + radius).min(height - 1),
        ];
        if wanted[0] > wanted[2] || wanted[1] > wanted[3] {
            return None;
        }
        let mut tile = lock(&self.tile);
        if !tile.as_ref().is_some_and(|tile| tile.covers(wanted)) {
            *tile = self.read(x, y, radius);
        }
        let tile = tile.as_ref()?;
        nearest(x, y, radius, self.size, &self.spans, |column, row| {
            tile.cell(column, row)
        })
    }
}

impl Drop for GpuPicks {
    fn drop(&mut self) {
        if let Some(texture) = self.texture.take() {
            Gpu::keep(&self.gpu.picks, texture);
        }
    }
}

struct Targets {
    size: (u32, u32),
    color: wgpu::TextureView,
    depth: wgpu::TextureView,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
}

fn targets<'a>(
    device: &wgpu::Device,
    slot: &'a mut Option<Targets>,
    size: (u32, u32),
) -> &'a Targets {
    if slot.as_ref().is_none_or(|targets| targets.size != size) {
        let attach = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let color = texture(
            device,
            "colour",
            size,
            COLOR,
            attach | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let depth = texture(device, "depth", size, DEPTH, attach);
        let out = texture(
            device,
            "frame",
            size,
            OUT,
            attach | wgpu::TextureUsages::COPY_SRC,
        );
        *slot = Some(Targets {
            size,
            color: view(&color),
            depth: view(&depth),
            out_view: view(&out),
            out,
        });
    }
    slot.as_ref().unwrap_or_else(|| unreachable!("made above"))
}

/// A buffer of at least `bytes`, kept between frames.
fn reserve(
    device: &wgpu::Device,
    slot: &mut Option<wgpu::Buffer>,
    bytes: usize,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    let bytes = (bytes.max(16) as u64).next_power_of_two();
    if slot.as_ref().is_none_or(|buffer| buffer.size() < bytes) {
        *slot = Some(device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("frame data"),
            size: bytes,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        }));
    }
    slot.clone()
        .unwrap_or_else(|| unreachable!("reserved above"))
}

/// One renderer's frames on the shared device.
struct Frames {
    gpu: Arc<Gpu>,
    view: wgpu::Buffer,
    view_group: wgpu::BindGroup,
    draws: Option<wgpu::Buffer>,
    counter: wgpu::Buffer,
    counter_group: wgpu::BindGroup,
    targets: Option<Targets>,
}

impl Frames {
    fn new(gpu: Arc<Gpu>) -> Self {
        let device = &gpu.device;
        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view"),
            size: (VIEW_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &gpu.pipelines.view_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: view.as_entire_binding(),
            }],
        });
        let counter = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("points drawn"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let counter_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("points drawn"),
            layout: &gpu.pipelines.counter_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: counter.as_entire_binding(),
            }],
        });
        Self {
            gpu,
            view,
            view_group,
            draws: None,
            counter,
            counter_group,
            targets: None,
        }
    }

    fn encode(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Pending> {
        let gpu = self.gpu.clone();
        if gpu.failure().is_some() || cancel.is_cancelled() {
            return None;
        }
        let started = Instant::now();
        let size = (request.width, request.height);
        let projector = request
            .camera
            .projector(Vec2::new(size.0 as f32, size.1 as f32));
        let scene = &*request.scene;
        let stride = request.stride.max(1);
        let (layers, lit_below) = spans(scene);
        let draws = gpu.draws(&layers, request).ok()?;
        let view = view_words(request, &projector, scene.bounds(), lit_below);
        let (device, pipes) = (&gpu.device, &gpu.pipelines);
        gpu.queue
            .write_buffer(&self.view, 0, bytemuck::cast_slice(&view));
        let stride_words = gpu.draw_stride / 4;
        let mut uniforms = vec![0_u32; draws.len() * stride_words];
        for (draw, slot) in draws.iter().zip(uniforms.chunks_mut(stride_words)) {
            slot[..DRAW_WORDS].copy_from_slice(&draw.words);
        }
        let uniform_buffer = reserve(
            device,
            &mut self.draws,
            uniforms.len() * 4,
            wgpu::BufferUsages::UNIFORM,
        );
        gpu.queue
            .write_buffer(&uniform_buffer, 0, bytemuck::cast_slice(&uniforms));
        let groups: Vec<(wgpu::BindGroup, u32, bool)> = draws
            .iter()
            .enumerate()
            .map(|(index, draw)| {
                let read = |at: usize| {
                    draw.reads[at]
                        .as_ref()
                        .unwrap_or(&gpu.empty)
                        .as_entire_binding()
                };
                let uniform = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buffer,
                    offset: (index * gpu.draw_stride) as u64,
                    size: wgpu::BufferSize::new((DRAW_WORDS * 4) as u64),
                });
                let entries = [uniform, read(0), read(1), read(2)]
                    .into_iter()
                    .zip(0..)
                    .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
                    .collect::<Vec<_>>();
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("draw"),
                    layout: &pipes.draw_layout,
                    entries: &entries,
                });
                (group, draw.count, draw.lines)
            })
            .collect();
        if cancel.is_cancelled() {
            return None;
        }

        let bucket = gpu.bucket(size);
        let frame = [size.0 as i32, size.1 as i32];
        let pick_texture = gpu.pick_texture(bucket);
        let pick_view = pick_texture.create_view(&Default::default());
        let row = padded_row(bucket.0 * 4);
        let count_at = u64::from(row) * u64::from(bucket.1);
        let tile_side = ((TILE * request.scale).ceil() as i32).max(1);
        let tile_row = padded_row(tile_side as u32 * PICK_BYTES);
        let tile_at = count_at + COUNT_BYTES;
        let staging = gpu.staging(tile_at + u64::from(tile_row) * tile_side as u64);
        let tile = request.pointer.map(|at| {
            let centre = [at.x.floor() as i32, at.y.floor() as i32];
            region(centre, tile_side, frame)
        });
        let targets = targets(device, &mut self.targets, bucket);
        let shade_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shade"),
            layout: &pipes.shade_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&targets.color),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&pick_view),
                },
            ],
        });
        let attach = |view, clear| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })
        };
        let nothing = wgpu::Color {
            r: f64::from(EMPTY),
            ..wgpu::Color::TRANSPARENT
        };
        let (width, height) = (size.0 as f32, size.1 as f32);
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.clear_buffer(&self.counter, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipes.count);
            pass.set_bind_group(0, &self.view_group, &[]);
            pass.set_bind_group(2, &self.counter_group, &[]);
            for (group, count, _) in groups.iter().filter(|(_, _, lines)| !lines) {
                let needed = count.div_ceil(COUNT_GROUP);
                let across = needed.min(MAX_GROUPS);
                pass.set_bind_group(1, group, &[]);
                pass.dispatch_workgroups(across, needed.div_ceil(across), 1);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("geometry"),
                color_attachments: &[
                    attach(&targets.color, wgpu::Color::TRANSPARENT),
                    attach(&pick_view, nothing),
                ],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_viewport(0., 0., width, height, 0., 1.);
            pass.set_bind_group(0, &self.view_group, &[]);
            for (pipeline, of_lines) in [(&pipes.points, false), (&pipes.lines, true)] {
                pass.set_pipeline(pipeline);
                for (group, count, _) in groups.iter().filter(|(.., lines)| *lines == of_lines) {
                    pass.set_bind_group(1, group, &[]);
                    pass.draw(0..6, 0..*count);
                }
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shade"),
                color_attachments: &[attach(&targets.out_view, wgpu::Color::BLACK)],
                ..Default::default()
            });
            pass.set_viewport(0., 0., width, height, 0., 1.);
            pass.set_pipeline(&pipes.shade);
            pass.set_bind_group(0, &self.view_group, &[]);
            pass.set_bind_group(1, &shade_group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            targets.out.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
        encoder.copy_buffer_to_buffer(&self.counter, 0, &staging, count_at, 4_u64);
        if let Some(area) = tile {
            copy_ids(
                &mut encoder,
                &pick_texture,
                area,
                &staging,
                tile_at,
                tile_row,
            );
        }
        let submitted = Instant::now();
        let submission = gpu.queue.submit([encoder.finish()]);
        let mapped = request_map(&staging, Some((gpu.idle.clone(), submitted)));

        let encoded = submitted.duration_since(started);
        let (cancel, points) = (cancel.clone(), scene.point_count());
        let spans = layers.iter().map(|(span, _)| *span).collect();
        Some(Pending::new(move || {
            let busy = match gpu.await_map(submission, &mapped, FRAME_WAIT) {
                Ok(busy) => busy,
                Err(fault) => {
                    gpu.fail(fault);
                    return None;
                }
            };
            let reading = Instant::now();
            let Ok(bytes) = staging.slice(..).get_mapped_range() else {
                gpu.fail(Fault::Unmapped);
                return None;
            };
            let width = size.0 as usize * 4;
            let mut bgra = Vec::with_capacity(width * size.1 as usize);
            for line in bytes.chunks(row as usize).take(size.1 as usize) {
                bgra.extend_from_slice(&line[..width]);
            }
            let drawn = word(&bytes, count_at as usize) as usize;
            let tile = tile.map(|area| Tile::read(&bytes[tile_at as usize..], area, tile_row));
            drop(bytes);
            staging.unmap();
            Gpu::keep(&gpu.staging, staging);
            let picks = GpuPicks {
                gpu,
                texture: Some(pick_texture),
                size: frame,
                tile_side,
                spans,
                tile: Mutex::new(tile),
            };
            if cancel.is_cancelled() {
                return None;
            }
            let points_ms = (encoded + busy).as_secs_f32() * 1e3;
            let readback_ms = elapsed_ms(reading);
            Some(Frame {
                width: size.0,
                height: size.1,
                bgra,
                picks: Box::new(picks),
                stats: FrameStats {
                    points,
                    drawn,
                    stride,
                    points_ms,
                    total_ms: points_ms + readback_ms,
                    readback_ms,
                },
            })
        }))
    }
}

enum Mode {
    Gpu(Box<Frames>),
    Cpu(CpuReason, SoftwareRenderer),
}

/// Renders with wgpu on whichever backend it picks: DX12, Vulkan, Metal or
/// GL. When the device fails it opens a new one once, then draws on the CPU
/// and reports why.
pub struct WgpuRenderer {
    preference: Preference,
    mode: Mode,
    reopened: bool,
}

impl WgpuRenderer {
    /// A renderer on the preferred hardware adapter, or why there is none.
    pub fn new() -> Result<Self, CpuReason> {
        Self::open(Preference::Auto)
    }

    fn open(preference: Preference) -> Result<Self, CpuReason> {
        Gpu::shared(preference).map(|gpu| Self {
            preference,
            mode: Mode::Gpu(Box::new(Frames::new(gpu))),
            reopened: false,
        })
    }

    /// The GPU the environment allows, or the CPU and why.
    pub(crate) fn auto() -> Self {
        let preference = Preference::from_env();
        let opened = match preference {
            Preference::Cpu => Err(CpuReason::Forced),
            preference => Self::open(preference),
        };
        match opened {
            Ok(renderer) => {
                log::info!("3D viewport renders on the {}", renderer.backend());
                renderer
            }
            Err(reason) => {
                report(reason);
                Self::cpu(preference, reason)
            }
        }
    }

    pub(crate) fn cpu(preference: Preference, reason: CpuReason) -> Self {
        Self {
            preference,
            mode: Mode::Cpu(reason, SoftwareRenderer::default()),
            reopened: true,
        }
    }

    /// Moves off a failed device: to a new one once, then to the CPU.
    fn recover(&mut self) {
        let Mode::Gpu(frames) = &self.mode else {
            return;
        };
        let Some(reason) = frames.gpu.failure() else {
            return;
        };
        if !std::mem::replace(&mut self.reopened, true) {
            log::warn!(
                "3D viewport GPU failed ({}); opening it again",
                reason.describe()
            );
            if let Ok(gpu) = Gpu::shared(self.preference) {
                self.mode = Mode::Gpu(Box::new(Frames::new(gpu)));
                return;
            }
        }
        report(reason);
        self.mode = Mode::Cpu(reason, SoftwareRenderer::default());
    }
}

impl Renderer for WgpuRenderer {
    fn render(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Frame> {
        self.submit(request, cancel)?.wait()
    }

    fn submit(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Pending> {
        // A device that fails while a frame is encoded hands the frame on:
        // to a new device, and then to the CPU.
        for _ in 0..3 {
            self.recover();
            match &mut self.mode {
                Mode::Cpu(_, cpu) => return cpu.submit(request, cancel),
                Mode::Gpu(frames) => {
                    if let Some(pending) = frames.encode(request, cancel) {
                        return Some(pending);
                    }
                    if cancel.is_cancelled() || frames.gpu.failure().is_none() {
                        return None;
                    }
                }
            }
        }
        None
    }

    fn recycle(&mut self, picks: Box<dyn Picks>) {
        if let Mode::Cpu(_, cpu) = &mut self.mode {
            cpu.recycle(picks);
        }
    }

    fn backend(&self) -> RenderBackend {
        match &self.mode {
            Mode::Gpu(frames) => frames.gpu.backend.clone(),
            Mode::Cpu(reason, _) => RenderBackend::Cpu(*reason),
        }
    }
}

/// Whether the shared upload cache holds data at `key`.
#[cfg(test)]
pub(crate) fn cached(key: usize) -> bool {
    lock(&SHARED)
        .upgrade()
        .is_some_and(|gpu| lock(&gpu.uploads).contains_key(&key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, Projection};
    use crate::render::{EyeDome, RenderSettings};
    use crate::scene::{Layer, LineSet, LineStyle, PointColor, PointStyle, Ramp, Scene};
    use glam::Vec3;

    const SIZE: u32 = 200;
    /// A channel further off than this counts the pixel as different.
    const CHANNEL: u8 = 8;
    /// The share of pixels that may differ: edges where the GPU's arithmetic
    /// rounds a projected coordinate the other way.
    const PIXELS: f32 = 0.005;

    /// Terrain with a raised terrace, for eye-dome shade, over a grid, with
    /// coloured axes and a box that runs behind the eye.
    fn scene() -> Scene {
        let terrain: Vec<Vec3> = (0..150)
            .flat_map(|x| (0..150).map(move |y| (x as f32 * 0.08 - 6., y as f32 * 0.08 - 6.)))
            .map(|(x, y)| Vec3::new(x, y, (x * 0.8).sin() * (y * 0.6).cos() + f32::from(x > 1.)))
            .collect();
        let color = PointColor::Height {
            ramp: Ramp::Viridis,
            range: None,
        };
        let grid = LineSet::grid(Vec3::new(0., 0., -1.5), 7., 1.);
        let ink = LineStyle {
            color: [40, 40, 40],
            width: 1.,
        };
        let axes = LineSet::axes(
            Vec3::new(-6., -6., 2.5),
            5.,
            [[200, 40, 40], [40, 160, 40], [40, 40, 200]],
        );
        let reaching = LineSet::bounding_box(Aabb {
            min: Vec3::new(-3., -3., -1.),
            max: Vec3::new(3., 3., 60.),
        });
        let thick = LineStyle {
            color: [90, 30, 120],
            width: 3.,
        };
        Scene::new()
            .with(Layer::points(
                "terrain",
                PointCloud::new(terrain),
                PointStyle { color, size: 3. },
            ))
            .with(Layer::lines("grid", grid, ink).reference())
            .with(Layer::lines("axes", axes, LineStyle { width: 2., ..ink }))
            .with(Layer::lines("box", reaching, thick).reference())
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn the_gpu_draws_what_the_cpu_draws() {
        let mut gpu = match WgpuRenderer::new() {
            Ok(gpu) => gpu,
            Err(reason) => return println!("GPU skipped: {}", reason.describe()),
        };
        let scene = Arc::new(scene());
        let mut cpu = SoftwareRenderer::with_threads(2);
        let centre = SIZE as f32 / 2.;
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let mut camera = Camera {
                projection,
                ..Camera::default()
            };
            camera.fit(scene.bounds(), Vec2::splat(SIZE as f32));
            let request = RenderRequest {
                scene: scene.clone(),
                camera,
                width: SIZE,
                height: SIZE,
                scale: 1.,
                stride: 1,
                settings: RenderSettings {
                    background: [240, 242, 245],
                    eye_dome: Some(EyeDome::default()),
                },
                pointer: Some(Vec2::splat(centre)),
            };
            let reference = cpu.render(&request, &Cancel::default()).expect("cpu frame");
            let drawn = gpu.render(&request, &Cancel::default()).expect("gpu frame");
            let pixels = reference.bgra.chunks(4).zip(drawn.bgra.chunks(4));
            let differ =
                |(a, b): (&[u8], &[u8])| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > CHANNEL);
            let share = pixels.filter(|pair| differ(*pair)).count() as f32 / (SIZE * SIZE) as f32;
            assert!(
                share < PIXELS,
                "{projection:?}: {:.2}% of pixels differ",
                share * 100.
            );
            assert_eq!(drawn.stats.drawn, reference.stats.drawn, "{projection:?}");
            // The centre is in the tile that came with the frame; the
            // middle of the X axis is read on demand.
            let axis = camera
                .project(Vec3::new(-3.5, -6., 2.5), Vec2::splat(SIZE as f32))
                .expect("the axis is in view");
            for at in [Vec2::splat(centre), axis] {
                let (x, y) = (at.x as i32, at.y as i32);
                let hits = [&reference, &drawn].map(|frame| frame.picks.pick(x, y, 2));
                let [Some(expected), Some(hit)] = hits else {
                    panic!("{projection:?} at {at}: {hits:?}");
                };
                assert_eq!(
                    (hit.layer, hit.index),
                    (expected.layer, expected.index),
                    "{projection:?} at {at}"
                );
                assert!(
                    (hit.depth - expected.depth).abs() < 0.05,
                    "{projection:?} at {at}: {hits:?}"
                );
            }
        }
    }

    #[test]
    fn faults_report_why_the_gpu_stopped() {
        let source = || -> wgpu::ErrorSource { Box::new(std::io::Error::other("test")) };
        let error = |description: &str| wgpu::Error::Validation {
            source: source(),
            description: description.into(),
        };
        let internal = wgpu::Error::Internal {
            source: source(),
            description: String::new(),
        };
        use wgpu::DeviceLostReason::{Destroyed, Unknown};
        for (fault, expected) in [
            (
                Fault::Error(wgpu::Error::OutOfMemory { source: source() }),
                Some(CpuReason::OutOfMemory),
            ),
            (Fault::Error(error("bad")), Some(CpuReason::DeviceFailed)),
            (Fault::Error(internal), Some(CpuReason::DeviceFailed)),
            (
                Fault::Lost(Unknown, String::new()),
                Some(CpuReason::DeviceLost),
            ),
            (Fault::Lost(Destroyed, String::new()), None),
            (
                Fault::Wait(wgpu::PollError::Timeout),
                Some(CpuReason::DeviceLost),
            ),
            (
                Fault::Wait(wgpu::PollError::WrongSubmissionIndex(2, 1)),
                Some(CpuReason::DeviceFailed),
            ),
            (Fault::Unmapped, Some(CpuReason::DeviceLost)),
        ] {
            assert_eq!(fault.reason(), expected, "{fault:?}");
        }
    }
}
