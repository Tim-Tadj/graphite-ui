//! The GPU renderer, on the process's shared [`GpuContext`]. Points are
//! instanced discs snapped to the pixel grid, lines are projected and clipped
//! on the GPU and drawn as stepped discs, and meshes are triangles shaded as
//! the CPU shades them, into colour, id-and-depth and reversed depth targets;
//! a full-screen pass applies eye-dome lighting into BGRA. Every draw carries
//! its layer's eye-relative placement, so positions stay `f32` offsets. The
//! BGRA, the count of points drawn and the ids around the pointer go into one
//! staging buffer whose mapping is requested with the submission, so the next
//! frame draws while this one comes back. The rest of the id target stays on
//! the GPU until a pick needs it.
use crate::backend::{preference, report};
use crate::camera::Projector;
use crate::render::{
    Cancel, Frame, FrameStats, FrameView, Hit, Pending, Picks, RenderRequest, Renderer, Span,
    elapsed_ms, nearest, spans,
};
use crate::scene::{Content, Layer, Rgb, Shading};
use crate::software::{
    Bgr, Dome, Paint, SUBSAMPLE_GROWTH, SoftwareRenderer, Splat, Values, normal_axes,
};
use graphite_ui_view::{
    Cause, CpuReason, Degraded, GpuContext, GpuFault, GpuPreference, Quality, RenderBackend,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const PICK: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const OUT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
const EMPTY: u32 = u32::MAX;
/// The side of the pick tile copied back with each frame, in logical
/// pixels.
const TILE: f32 = 64.;
const PICK_BYTES: u32 = 8;
const VIEW_WORDS: usize = 48;
const DRAW_WORDS: usize = 36 + 256;
/// Storage buffers a mesh draw reads.
const STORAGE: u32 = 5;
/// Pick textures kept per size between frames.
const POOL: usize = 3;
/// Targets grow in steps of this many pixels.
const BUCKET: u32 = 64;
const COUNT_GROUP: u32 = 256;
const MAX_GROUPS: u32 = 65_535;
/// The counter sits on its own row of the staging buffer, past the frame.
const COUNT_BYTES: u64 = 256;
/// A frame that takes longer than this to come back means a lost device.
const FRAME_WAIT: Duration = Duration::from_secs(5);
/// How long a pick may wait for its tile before giving up.
const PICK_WAIT: Duration = Duration::from_millis(100);
const PAINT_FLAT: u32 = 0;
const PAINT_EACH: u32 = 1;
const PAINT_HEIGHT: u32 = 2;
const PAINT_FIELD: u32 = 3;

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

/// A slice on the GPU, keyed by the address of its data. The weak handle
/// keeps that address from being reused while the entry exists, and tells
/// when the application has let the data go.
struct Upload {
    alive: Box<dyn Fn() -> bool + Send>,
    buffers: Vec<wgpu::Buffer>,
}

type Uploads = HashMap<usize, Upload>;

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Points,
    Meshes,
    Lines,
}

/// One draw of part of a layer: its uniform words, the buffers it reads
/// and how many points, triangles or segments it has.
struct Draw {
    words: Vec<u32>,
    reads: [Option<wgpu::Buffer>; STORAGE as usize],
    count: u32,
    pass: Pass,
}

struct Pipelines {
    view_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    shade_layout: wgpu::BindGroupLayout,
    counter_layout: wgpu::BindGroupLayout,
    points: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    meshes: wgpu::RenderPipeline,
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
        let drawing = Stage::VERTEX_FRAGMENT | Stage::COMPUTE;
        let view_layout = layout(
            "view",
            &[entry(0, Stage::VERTEX_FRAGMENT | Stage::COMPUTE, uniform)],
        );
        let mut draw_entries = vec![entry(0, drawing, uniform)];
        draw_entries.extend(
            (1..=STORAGE).map(|binding| entry(binding, Stage::VERTEX | Stage::COMPUTE, storage)),
        );
        let draw_layout = layout("draw", &draw_entries);
        let shade_layout = layout(
            "shade",
            &[
                entry(
                    7,
                    Stage::FRAGMENT,
                    target(wgpu::TextureSampleType::Float { filterable: false }),
                ),
                entry(8, Stage::FRAGMENT, target(wgpu::TextureSampleType::Uint)),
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
            depth_compare: Some(wgpu::CompareFunction::Greater),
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
        let lines = pipeline("line", &draw_layout, &geometry, Some(depth.clone()));
        let meshes = pipeline("mesh", &draw_layout, &geometry, Some(depth));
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
            meshes,
            shade,
            count,
        }
    }
}

/// What the viewport keeps on a shared device: pipelines, uploads and pools.
struct Kit {
    pipelines: Pipelines,
    empty: wgpu::Buffer,
    uploads: Mutex<Uploads>,
    picks: Mutex<Vec<wgpu::Texture>>,
    /// The bytes a storage binding may span.
    binding: usize,
    draw_stride: usize,
    max_side: u32,
}

impl Kit {
    /// The kit on `gpu`, or why the device cannot draw the viewport.
    fn on(gpu: &GpuContext) -> Result<Arc<Self>, CpuReason> {
        let made = gpu.slot(|gpu| Self::new(gpu).map(Arc::new));
        made.as_ref().clone()
    }

    fn new(gpu: &GpuContext) -> Result<Self, CpuReason> {
        let needed = wgpu::DownlevelFlags::VERTEX_STORAGE | wgpu::DownlevelFlags::COMPUTE_SHADERS;
        let limits = &gpu.limits;
        if !gpu.downlevel.contains(needed) || limits.max_storage_buffers_per_shader_stage < STORAGE
        {
            log::warn!("the GPU cannot read enough storage buffers or run compute shaders");
            return Err(CpuReason::DeviceFailed);
        }
        let device = &gpu.device;
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipelines = Pipelines::new(device);
        if let Some(error) = pollster::block_on(scope.pop()) {
            log::warn!("3D viewport GPU pipelines failed: {error}");
            return Err(CpuReason::DeviceFailed);
        }
        let empty = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("empty"),
            size: 16,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let align = limits.min_uniform_buffer_offset_alignment as usize;
        Ok(Self {
            pipelines,
            empty,
            uploads: Mutex::default(),
            picks: Mutex::default(),
            binding: limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size) as usize,
            draw_stride: (DRAW_WORDS * 4).next_multiple_of(align),
            max_side: limits.max_texture_dimension_2d,
        })
    }

    /// The target size for a frame: rounded up so that resizing by a few
    /// pixels keeps the textures it has.
    fn bucket(&self, (width, height): (u32, u32)) -> (u32, u32) {
        let grow = |side: u32| side.next_multiple_of(BUCKET).min(self.max_side).max(side);
        (grow(width), grow(height))
    }

    fn pick_texture(&self, gpu: &GpuContext, size: (u32, u32)) -> wgpu::Texture {
        let mut pool = lock(&self.picks);
        while let Some(texture) = pool.pop() {
            if (texture.width(), texture.height()) == size {
                return texture;
            }
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC;
        texture(&gpu.device, "picks", size, PICK, usage)
    }

    fn keep_picks(&self, texture: wgpu::Texture) {
        let mut pool = lock(&self.picks);
        if pool.len() < POOL {
            pool.push(texture);
        }
    }
}

/// Puts `data` on the GPU unless it is there, `items` per buffer of
/// `width` bytes each; `bytes` is only made for an upload.
fn upload<'a, T: Send + Sync + 'static>(
    gpu: &GpuContext,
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
    let scope = gpu.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let buffers: Vec<wgpu::Buffer> = parts()
        .map(|part| {
            gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene data"),
                size: part.len() as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        })
        .collect();
    if let Some(error) = pollster::block_on(scope.pop()) {
        return Err(gpu
            .fail(GpuFault::Error(error))
            .unwrap_or(CpuReason::OutOfMemory));
    }
    for (buffer, part) in buffers.iter().zip(parts()) {
        gpu.queue.write_buffer(buffer, 0, part);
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

fn floats<T: bytemuck::Pod>(data: &[T]) -> Cow<'_, [u8]> {
    Cow::Borrowed(bytemuck::cast_slice(data))
}

/// The uniform words of one draw: ids, paint, placement and lighting.
fn draw_words(
    [id_base, first, stride]: [u32; 3],
    size: f32,
    paint: &Paint,
    projector: &Projector,
    axes: [glam::Vec3; 3],
    shading: u32,
) -> Vec<u32> {
    let (kind, flat, ramp, low, scale, row, shift) = match paint {
        Paint::Flat(color) => (
            PAINT_FLAT,
            pack_bgr(*color),
            None,
            0.,
            0.,
            glam::Vec3::ZERO,
            0.,
        ),
        Paint::Each(_) => (PAINT_EACH, 0, None, 0., 0., glam::Vec3::ZERO, 0.),
        Paint::Ramp {
            values,
            table,
            low,
            scale,
        } => match values {
            Values::Height { row, shift, .. } => {
                (PAINT_HEIGHT, 0, Some(table), *low, *scale, *row, *shift)
            }
            Values::Field(_) => (
                PAINT_FIELD,
                0,
                Some(table),
                *low,
                *scale,
                glam::Vec3::ZERO,
                0.,
            ),
        },
    };
    let vector = |v: glam::Vec3, last: u32| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits(), last];
    let mut words = vec![
        id_base,
        first,
        stride,
        kind,
        size.to_bits(),
        flat,
        f32::to_bits(low),
        f32::to_bits(scale),
    ];
    let p = projector;
    words.extend(vector(p.right, p.shift.x.to_bits()));
    words.extend(vector(p.up, p.shift.y.to_bits()));
    words.extend(vector(p.forward, p.shift.z.to_bits()));
    words.extend(vector(axes[0], shading));
    words.extend(vector(axes[1], f32::to_bits(shift)));
    words.extend(vector(axes[2], 0));
    words.extend(vector(row, 0));
    words.resize(DRAW_WORDS, 0);
    for (word, color) in words[36..].iter_mut().zip(ramp.into_iter().flatten()) {
        *word = pack_bgr(*color);
    }
    words
}

/// The draws of a frame, and what it had to leave out.
fn draws(
    gpu: &GpuContext,
    kit: &Kit,
    layers: &[(Span, &Layer)],
    request: &RenderRequest,
    view: &FrameView,
) -> Result<(Vec<Draw>, Quality), CpuReason> {
    let stride = request.stride.max(1);
    let growth = (stride as f32).sqrt().min(SUBSAMPLE_GROWTH);
    let (camera, height) = (&request.camera, request.scene.height_range());
    let basis = camera.basis();
    let mut uploads = lock(&kit.uploads);
    uploads.retain(|_, upload| (upload.alive)());
    let (mut draws, mut quality) = (Vec::new(), Quality::default());
    let points = kit.binding / 12;
    for (span, layer) in layers {
        let projector = view.placed(camera, layer);
        let placement = layer.placement();
        let paint = Paint::of(&layer.content, placement, height);
        let flat_axes = [glam::Vec3::ZERO; 3];
        let kind = match &paint {
            Paint::Each(_) => PAINT_EACH,
            Paint::Ramp {
                values: Values::Field(_),
                ..
            } => PAINT_FIELD,
            _ => PAINT_FLAT,
        };
        match &layer.content {
            Content::Points { cloud, style } => {
                let positions = cloud.shared_positions();
                let places = upload(gpu, &mut uploads, positions, 12, points, || {
                    floats(positions)
                })?;
                let colors = match cloud.shared_colors().filter(|_| kind == PAINT_EACH) {
                    Some(colors) => Some(upload(gpu, &mut uploads, colors, 4, points, || {
                        packed(colors)
                    })?),
                    None => None,
                };
                let field = match &paint {
                    Paint::Ramp {
                        values: Values::Field(values),
                        ..
                    } => {
                        let shared = cloud
                            .attributes()
                            .iter()
                            .find(|a| std::ptr::eq(a.values.as_ptr(), values.as_ptr()));
                        match shared {
                            Some(attribute) => Some(upload(
                                gpu,
                                &mut uploads,
                                &attribute.values,
                                4,
                                points,
                                || floats(&attribute.values),
                            )?),
                            None => None,
                        }
                    }
                    _ => None,
                };
                let splat = Splat::new(style.size * request.scale * growth).reach;
                for (chunk, start) in (0..positions.len()).step_by(points).enumerate() {
                    let end = (start + points).min(positions.len());
                    let first = start.div_ceil(stride) * stride;
                    if first >= end {
                        continue;
                    }
                    let part = |buffers: &Option<Vec<wgpu::Buffer>>| {
                        buffers.as_ref().and_then(|b| b.get(chunk).cloned())
                    };
                    draws.push(Draw {
                        words: draw_words(
                            [
                                span.base + start as u32,
                                (first - start) as u32,
                                stride as u32,
                            ],
                            splat,
                            &paint,
                            &projector,
                            flat_axes,
                            0,
                        ),
                        reads: [
                            places.get(chunk).cloned(),
                            part(&colors),
                            part(&field),
                            None,
                            None,
                        ],
                        count: ((end - 1 - first) / stride + 1) as u32,
                        pass: Pass::Points,
                    });
                }
            }
            Content::Lines { lines, style } => {
                let segments = lines.shared_segments();
                let items = (points / 2).max(1);
                let places = upload(gpu, &mut uploads, segments, 24, items, || floats(segments))?;
                let colors = match lines.shared_colors() {
                    Some(colors) => Some(upload(gpu, &mut uploads, colors, 4, items, || {
                        packed(colors)
                    })?),
                    None => None,
                };
                let reach = Splat::new(style.width * request.scale).reach;
                for (chunk, start) in (0..segments.len()).step_by(items).enumerate() {
                    let mut words = draw_words(
                        [span.base + start as u32, 0, 1],
                        reach,
                        &paint,
                        &projector,
                        flat_axes,
                        0,
                    );
                    if colors.is_none() {
                        words[3] = PAINT_FLAT;
                        words[5] = pack(style.color);
                    }
                    draws.push(Draw {
                        words,
                        reads: [
                            places.get(chunk).cloned(),
                            colors.as_ref().and_then(|c| c.get(chunk).cloned()),
                            None,
                            None,
                            None,
                        ],
                        count: ((start + items).min(segments.len()) - start) as u32,
                        pass: Pass::Lines,
                    });
                }
            }
            Content::Mesh { mesh, style } => {
                let vertices = mesh.shared_positions();
                if vertices.len() * 12 > kit.binding {
                    quality.push(
                        layer.name.to_string(),
                        Degraded::Unsupported,
                        Cause::GpuLimit,
                    );
                    continue;
                }
                let whole = vertices.len().max(1);
                let places = upload(gpu, &mut uploads, vertices, 12, whole, || floats(vertices))?;
                let normals = mesh.shared_normals();
                let normals = upload(gpu, &mut uploads, normals, 12, whole, || floats(normals))?;
                let colors = match mesh.shared_colors().filter(|_| kind == PAINT_EACH) {
                    Some(colors) => Some(upload(gpu, &mut uploads, colors, 4, whole, || {
                        packed(colors)
                    })?),
                    None => None,
                };
                let field = match &style.color {
                    crate::scene::ColorBy::Attribute { name, .. } if kind == PAINT_FIELD => {
                        match mesh.attribute(name) {
                            Some(attribute) => Some(upload(
                                gpu,
                                &mut uploads,
                                &attribute.values,
                                4,
                                whole,
                                || floats(&attribute.values),
                            )?),
                            None => None,
                        }
                    }
                    _ => None,
                };
                let triangles = mesh.shared_triangles();
                let per_part = (kit.binding / 12).max(1);
                let indices = upload(gpu, &mut uploads, triangles, 12, per_part, || {
                    floats(triangles)
                })?;
                let shading = match style.shading {
                    Shading::Flat => 0,
                    Shading::Smooth => 1,
                    Shading::Unlit => 2,
                };
                let axes = normal_axes(placement, basis);
                let first = |buffers: &Option<Vec<wgpu::Buffer>>| {
                    buffers.as_ref().and_then(|b| b.first().cloned())
                };
                for (chunk, start) in (0..triangles.len()).step_by(per_part).enumerate() {
                    draws.push(Draw {
                        words: draw_words(
                            [span.base + start as u32, 0, 1],
                            0.,
                            &paint,
                            &projector,
                            axes,
                            shading,
                        ),
                        reads: [
                            places.first().cloned(),
                            first(&colors),
                            first(&field),
                            indices.get(chunk).cloned(),
                            normals.first().cloned(),
                        ],
                        count: ((start + per_part).min(triangles.len()) - start) as u32,
                        pass: Pass::Meshes,
                    });
                }
            }
        }
    }
    Ok((draws, quality))
}

/// Drops uploads whose data the application has let go. It skips a busy
/// cache, as each frame evicts before it uploads.
pub(crate) fn evict() {
    let Some(kit) = GpuContext::current().and_then(|gpu| Kit::on(&gpu).ok()) else {
        return;
    };
    if let Ok(mut uploads) = kit.uploads.try_lock() {
        uploads.retain(|_, upload| (upload.alive)());
    }
}

/// The view uniform: the projection, the depth range, eye-dome settings
/// and the background.
fn view_words(request: &RenderRequest, view: &FrameView, lit_below: u32) -> Vec<u32> {
    let projector = &view.projector;
    let dome = request
        .settings
        .eye_dome
        .map(|settings| Dome::new(settings, request.scale, view, lit_below));
    let [red, green, blue] = request
        .settings
        .background
        .map(|channel| f32::from(channel) / 255.);
    let mut words = vec![
        projector.center.x.to_bits(),
        projector.center.y.to_bits(),
        projector.size.x.to_bits(),
        projector.size.y.to_bits(),
        projector.scale.to_bits(),
        projector.near.max(f32::MIN).to_bits(),
        view.depth_low.to_bits(),
        view.depth_span.to_bits(),
        u32::from(projector.is_perspective()),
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
    words.extend(offsets.iter().flat_map(|&(x, y)| [x as u32, y as u32]));
    words.resize(VIEW_WORDS, 0);
    words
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
    gpu: Arc<GpuContext>,
    kit: Arc<Kit>,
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
        let mapped = gpu.request_map(&buffer, None);
        match gpu.await_map(submission, &mapped, PICK_WAIT) {
            Ok(_) => {}
            // A busy GPU costs this pick only; the next frame brings a tile.
            Err(GpuFault::Wait(wgpu::PollError::Timeout)) => return None,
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
            self.kit.keep_picks(texture);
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
    gpu: Arc<GpuContext>,
    kit: Arc<Kit>,
    view: wgpu::Buffer,
    view_group: wgpu::BindGroup,
    draws: Option<wgpu::Buffer>,
    counter: wgpu::Buffer,
    counter_group: wgpu::BindGroup,
    targets: Option<Targets>,
}

impl Frames {
    fn new(gpu: Arc<GpuContext>) -> Result<Self, CpuReason> {
        let kit = Kit::on(&gpu)?;
        let device = &gpu.device;
        let view = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("view"),
            size: (VIEW_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let view_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &kit.pipelines.view_layout,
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
            layout: &kit.pipelines.counter_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: counter.as_entire_binding(),
            }],
        });
        Ok(Self {
            gpu,
            kit,
            view,
            view_group,
            draws: None,
            counter,
            counter_group,
            targets: None,
        })
    }

    fn encode(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Pending> {
        let (gpu, kit) = (self.gpu.clone(), self.kit.clone());
        if gpu.failure().is_some() || cancel.is_cancelled() {
            return None;
        }
        let started = Instant::now();
        let size = (request.width, request.height);
        let view = FrameView::new(request);
        let scene = &*request.scene;
        let stride = request.stride.max(1);
        let (layers, lit_below) = spans(scene);
        let (draws, quality) = draws(&gpu, &kit, &layers, request, &view).ok()?;
        let words = view_words(request, &view, lit_below);
        let (device, pipes) = (&gpu.device, &kit.pipelines);
        gpu.queue
            .write_buffer(&self.view, 0, bytemuck::cast_slice(&words));
        let stride_words = kit.draw_stride / 4;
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
        let groups: Vec<(wgpu::BindGroup, u32, Pass)> = draws
            .iter()
            .enumerate()
            .map(|(index, draw)| {
                let read = |at: usize| {
                    draw.reads[at]
                        .as_ref()
                        .unwrap_or(&kit.empty)
                        .as_entire_binding()
                };
                let uniform = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buffer,
                    offset: (index * kit.draw_stride) as u64,
                    size: wgpu::BufferSize::new((DRAW_WORDS * 4) as u64),
                });
                let entries = std::iter::once(uniform)
                    .chain((0..STORAGE as usize).map(read))
                    .zip(0..)
                    .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
                    .collect::<Vec<_>>();
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("draw"),
                    layout: &pipes.draw_layout,
                    entries: &entries,
                });
                (group, draw.count, draw.pass)
            })
            .collect();
        if cancel.is_cancelled() {
            return None;
        }

        let bucket = kit.bucket(size);
        let frame = [size.0 as i32, size.1 as i32];
        let pick_texture = kit.pick_texture(&gpu, bucket);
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
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&targets.color),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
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
            for (group, count, _) in groups.iter().filter(|(.., kind)| *kind == Pass::Points) {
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
                        load: wgpu::LoadOp::Clear(0.),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_viewport(0., 0., width, height, 0., 1.);
            pass.set_bind_group(0, &self.view_group, &[]);
            for (pipeline, kind, corners) in [
                (&pipes.points, Pass::Points, 6),
                (&pipes.meshes, Pass::Meshes, 3),
                (&pipes.lines, Pass::Lines, 6),
            ] {
                pass.set_pipeline(pipeline);
                for (group, count, _) in groups.iter().filter(|(.., of)| *of == kind) {
                    pass.set_bind_group(1, group, &[]);
                    if kind == Pass::Meshes {
                        pass.draw(0..count * corners, 0..1);
                    } else {
                        pass.draw(0..corners, 0..*count);
                    }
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
        let mapped = gpu.request_map(&staging, Some(submitted));

        let encoded = submitted.duration_since(started);
        let (cancel, points) = (cancel.clone(), scene.point_count());
        let triangles = scene.triangle_count();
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
                gpu.fail(GpuFault::Unmapped);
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
            gpu.recycle_staging(staging);
            let picks = GpuPicks {
                gpu,
                kit,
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
                    triangles,
                    stride,
                    points_ms,
                    total_ms: points_ms + readback_ms,
                    readback_ms,
                },
                quality,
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
    preference: GpuPreference,
    mode: Mode,
    reopened: bool,
}

impl WgpuRenderer {
    /// A renderer on the shared device of the preferred hardware adapter,
    /// or why there is none.
    pub fn new() -> Result<Self, CpuReason> {
        Self::open(GpuPreference::Auto)
    }

    /// A renderer on a device the application opened.
    pub fn with_context(gpu: Arc<GpuContext>) -> Result<Self, CpuReason> {
        Ok(Self {
            preference: GpuPreference::Gpu,
            mode: Mode::Gpu(Box::new(Frames::new(gpu)?)),
            reopened: true,
        })
    }

    fn open(preference: GpuPreference) -> Result<Self, CpuReason> {
        let frames = Frames::new(GpuContext::shared(preference)?)?;
        Ok(Self {
            preference,
            mode: Mode::Gpu(Box::new(frames)),
            reopened: false,
        })
    }

    /// The GPU the environment allows, or the CPU and why.
    pub(crate) fn auto() -> Self {
        let preference = preference();
        let opened = match preference {
            GpuPreference::Cpu => Err(CpuReason::Forced),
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

    pub(crate) fn cpu(preference: GpuPreference, reason: CpuReason) -> Self {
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
            if let Ok(renderer) = Self::open(self.preference) {
                self.mode = renderer.mode;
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
            Mode::Gpu(frames) => frames.gpu.backend().clone(),
            Mode::Cpu(reason, _) => RenderBackend::Cpu(*reason),
        }
    }
}

/// Whether the shared upload cache holds data at `key`.
#[cfg(test)]
pub(crate) fn cached(key: usize) -> bool {
    GpuContext::current()
        .and_then(|gpu| Kit::on(&gpu).ok())
        .is_some_and(|kit| lock(&kit.uploads).contains_key(&key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, Projection, StandardView, turntable};
    use crate::render::{EyeDome, RenderSettings};
    use crate::scene::{
        Aabb, ColorBy, LineSet, LineStyle, Mesh, MeshStyle, PointCloud, PointStyle, Ramp, Scene,
    };
    use glam::{DVec2, DVec3, Vec2};

    const SIZE: u32 = 200;
    /// A channel further off than this counts the pixel as different.
    const CHANNEL: u8 = 8;
    /// The share of pixels that may differ: edges where the GPU's arithmetic
    /// rounds a projected coordinate the other way.
    const PIXELS: f32 = 0.005;

    /// Terrain points with a raised terrace, for eye-dome shade, beside a
    /// lit height-grid surface and a flat-shaded slab, over a grid, with
    /// coloured axes and a box that runs behind the eye, all far from the
    /// world origin.
    fn scene(far: DVec3) -> Scene {
        let terrain: Vec<DVec3> = (0..120)
            .flat_map(|x| (0..120).map(move |y| (x as f64 * 0.05 - 6., y as f64 * 0.1 - 6.)))
            .map(|(x, y)| {
                let z = (x * 0.8).sin() * (y * 0.6).cos() + f64::from(u8::from(x > -3.5));
                far + DVec3::new(x, y, z)
            })
            .collect();
        let heights: Vec<f32> = (0..40 * 40)
            .map(|at| {
                let (x, y) = ((at % 40) as f32 * 0.15, (at / 40) as f32 * 0.3);
                (x * 1.3).sin() * (y * 0.7).cos() * 0.8
            })
            .collect();
        let surface = Mesh::grid(
            far + DVec3::new(0.2, -6., -0.5),
            DVec2::new(0.15, 0.3),
            [40, 40],
            &heights,
        );
        let slab = Mesh::from_world(
            &[(-6., -6.), (6., -6.), (6., -5.), (-6., -5.)]
                .map(|(x, y)| far + DVec3::new(x, y, 2.)),
            vec![[0, 1, 2], [0, 2, 3]],
        );
        let height = ColorBy::Height {
            ramp: Ramp::Viridis,
            range: None,
        };
        let ink = LineStyle {
            color: [40, 40, 40],
            width: 1.,
        };
        let axes = LineSet::axes(
            far + DVec3::new(-6., -6., 2.5),
            5.,
            [[200, 40, 40], [40, 160, 40], [40, 40, 200]],
        );
        let reaching = LineSet::bounding_box(Aabb {
            min: far + DVec3::new(-3., -3., -1.),
            max: far + DVec3::new(3., 3., 60.),
        });
        Scene::new()
            .with(Layer::points(
                "terrain",
                PointCloud::from_world(&terrain),
                PointStyle {
                    color: height.clone(),
                    size: 3.,
                },
            ))
            .with(Layer::mesh(
                "surface",
                surface,
                MeshStyle::new(height, Shading::Smooth),
            ))
            .with(Layer::mesh(
                "slab",
                slab,
                MeshStyle::new(ColorBy::Uniform([180, 120, 60]), Shading::Flat),
            ))
            .with(
                Layer::lines(
                    "grid",
                    LineSet::grid(far + DVec3::new(0., 0., -1.5), 7., 1.),
                    ink,
                )
                .reference(),
            )
            .with(Layer::lines("axes", axes, LineStyle { width: 2., ..ink }))
            .with(
                Layer::lines(
                    "box",
                    reaching,
                    LineStyle {
                        color: [90, 30, 120],
                        width: 3.,
                    },
                )
                .reference(),
            )
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn the_gpu_draws_what_the_cpu_draws() {
        let mut gpu = match WgpuRenderer::new() {
            Ok(gpu) => gpu,
            Err(reason) => return println!("GPU skipped: {}", reason.describe()),
        };
        let mut cpu = SoftwareRenderer::with_threads(2);
        let (centre, size) = (SIZE as f32 / 2., DVec2::splat(f64::from(SIZE)));
        let views = [StandardView::Isometric.angles(), (0.6, 0.5)];
        for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
            let scene = Arc::new(scene(far));
            let bounds = scene.bounds();
            for projection in [Projection::Perspective, Projection::Orthographic] {
                for (heading, elevation) in views {
                    let mut camera = Camera {
                        projection,
                        ..Camera::default()
                    };
                    camera.set_axes(turntable(heading, elevation));
                    camera.fit(bounds.center(), bounds.radius() * 0.6, size);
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
                    let case = format!("{projection:?} {heading} far {far}");
                    let reference = cpu.render(&request, &Cancel::default()).expect("cpu frame");
                    let drawn = gpu.render(&request, &Cancel::default()).expect("gpu frame");
                    let pixels = reference.bgra.chunks(4).zip(drawn.bgra.chunks(4));
                    let differ = |(a, b): (&[u8], &[u8])| {
                        a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > CHANNEL)
                    };
                    let share =
                        pixels.filter(|pair| differ(*pair)).count() as f32 / (SIZE * SIZE) as f32;
                    assert!(
                        share < PIXELS,
                        "{case}: {:.2}% of pixels differ",
                        share * 100.
                    );
                    assert_eq!(drawn.stats.drawn, reference.stats.drawn, "{case}");
                    // The centre is in the tile that came with the frame;
                    // the axis and the surface are read on demand.
                    let probes = [DVec3::new(-3.5, -6., 2.5), DVec3::new(3., -3., 0.)]
                        .into_iter()
                        .filter_map(|offset| camera.project(far + offset, size))
                        .map(|at| Vec2::new(at.x as f32, at.y as f32))
                        .filter(|at| {
                            at.cmpge(Vec2::ZERO).all() && at.cmplt(Vec2::splat(SIZE as f32)).all()
                        });
                    for at in std::iter::once(Vec2::splat(centre)).chain(probes) {
                        let (x, y) = (at.x as i32, at.y as i32);
                        let hits = [&reference, &drawn].map(|frame| frame.picks.pick(x, y, 2));
                        let [Some(expected), Some(hit)] = hits else {
                            panic!("{case} at {at}: {hits:?}");
                        };
                        assert_eq!(
                            (hit.layer, hit.index),
                            (expected.layer, expected.index),
                            "{case} at {at}"
                        );
                        let off = (hit.depth - expected.depth).abs() / expected.depth.max(1.);
                        assert!(off < 1e-3, "{case} at {at}: {hits:?}");
                    }
                }
            }
        }
    }
}
