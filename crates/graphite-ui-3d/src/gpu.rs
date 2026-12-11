//! The GPU renderer, on the process's shared [`GpuContext`]. Points are
//! instanced discs snapped to the pixel grid, lines are projected and clipped
//! on the GPU and drawn as stepped discs, and meshes are triangles shaded as
//! the CPU shades them, into colour, id-and-depth and reversed depth targets;
//! a full-screen pass applies eye-dome lighting into BGRA. Every draw carries
//! its layer's eye-relative placement, so positions stay `f32` offsets. The
//! BGRA and the ids around the pointer go into one staging buffer whose
//! mapping is requested with the submission, so the next frame draws while
//! this one comes back; the CPU counts the points drawn meanwhile. The rest of the id target stays on
//! the GPU until a pick needs it.
use crate::backend::{preference, report};
use crate::camera::Projector;
use crate::glyph::{GlyphDraw, GlyphShape, local_eye, template_floats};
use crate::lines::CHUNK_SEGMENTS;
use crate::plan::{Coloring, DrawItem, DrawList, LineDraw};
use crate::render::{
    Cancel, Frame, FrameStats, FrameView, Hit, Pending, Picks, RenderRequest, Renderer, Span,
    elapsed_ms, item_cuts, march_share, nearest,
};
use crate::scene::{CHUNK_TRIANGLES, Rgb, Shading};
use crate::section::{LocalCuts, MAX_PLANES};
use crate::software::{Bgr, Dome, Paint, SoftwareRenderer, Splat, Values, normal_axes};
use crate::source::Geometry;
use crate::texture::{Levels, MAX_SLOTS, Texture, TextureDraw};
use crate::volume::{
    LevelView, March, Volume, VolumeData, VolumeDraw, VolumeMode, occupied, offsets_of,
};
use graphite_ui_view::{
    Cause, CpuReason, Degraded, GpuContext, GpuFault, GpuPreference, Quality, RenderBackend,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const PICK: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const OUT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
/// Surface textures: colour bytes and one-channel values, read unfiltered.
const TEXELS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Uint;
const VALUES: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// See-through layers' weighted colours and weights, and what shows
/// through them.
const ACCUM: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const REVEAL: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// The shader's `MODE` for each see-through pass: weighted colour, then
/// what shows through, then picks.
const GLASS_MODES: [f64; 3] = [1., 2., 0.];
const EMPTY: u32 = u32::MAX;
/// The side of the pick tile copied back with each frame, in logical
/// pixels.
const TILE: f32 = 64.;
const PICK_BYTES: u32 = 8;
const VIEW_WORDS: usize = 48;
/// Placement and paint, the ramp, the cuts, the line style, the eye and
/// the glyph style, then the volume's grid.
/// A draw's words; its ramp is read from its own buffer, see `ramp_of`.
const DRAW_WORDS: usize = 36 + 4 * MAX_PLANES + 8 + 8 + 8;
/// A march's words before its table: see `march_words`.
const MARCH_HEAD: usize = 36 + 4 * MAX_PLANES;
/// Storage buffers a mesh draw reads.
const STORAGE: u32 = 6;
/// The binding of a draw's ramp, besides its `STORAGE` reads.
const RAMP: u32 = 16;
/// The bindings of the grids the shading pass marches, at most one volume
/// each; the first is the one a slice reads its grid from.
const MARCH_GRIDS: [u32; 4] = [3, 13, 14, 15];
/// Frames a dynamic layer's slot outlives its last draw.
const SLOT_FRAMES: u64 = 120;
/// Pick textures kept per size between frames.
const POOL: usize = 3;
/// Targets grow in steps of this many pixels.
const BUCKET: u32 = 64;
/// A frame that takes longer than this to come back means a lost device.
const FRAME_WAIT: Duration = Duration::from_secs(5);
/// How long a pick may wait for its tile before giving up.
const PICK_WAIT: Duration = Duration::from_millis(100);
const PAINT_FLAT: u32 = 0;
const PAINT_EACH: u32 = 1;
const PAINT_HEIGHT: u32 = 2;
const PAINT_FIELD: u32 = 3;
const PAINT_MAGNITUDE: u32 = 4;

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
/// Data on the GPU, keyed by the address of its data. The weak handle
/// keeps that address from being reused while the entry exists, and tells
/// when the application has let the data go.
struct Upload {
    alive: Box<dyn Fn() -> bool + Send>,
    /// The data it holds now, which a dynamic layer's slot replaces.
    source: usize,
    buffers: Vec<wgpu::Buffer>,
    texture: Option<wgpu::Texture>,
    bytes: usize,
    /// The frame that last drew it.
    used: u64,
}

#[derive(Default)]
struct Uploads {
    entries: HashMap<usize, Upload>,
    frame: u64,
}

impl Uploads {
    /// Whether an upload is still wanted: its data is held, or it is a
    /// dynamic layer's slot drawn lately, whose data is replaced often.
    fn kept(&self, key: usize, upload: &Upload) -> bool {
        (upload.alive)() || (key & 1 == 1 && self.frame - upload.used < SLOT_FRAMES)
    }

    fn retain(&mut self) {
        let gone: Vec<usize> = (self.entries.iter())
            .filter(|(key, upload)| !self.kept(**key, upload))
            .map(|(key, _)| *key)
            .collect();
        gone.iter().for_each(|key| drop(self.entries.remove(key)));
    }

    fn bytes(&self) -> usize {
        self.entries.values().map(|upload| upload.bytes).sum()
    }

    /// Drops what the application has let go, then the least recently
    /// drawn until `limit` bytes are held; this frame's stay.
    fn trim(&mut self, limit: usize) {
        self.retain();
        let mut held = self.bytes();
        if held <= limit {
            return;
        }
        let mut order: Vec<(u64, usize)> = self
            .entries
            .iter()
            .map(|(key, upload)| (upload.used, *key))
            .collect();
        order.sort_unstable();
        for (used, key) in order {
            if held <= limit || used == self.frame {
                break;
            }
            held -= self.entries.remove(&key).map_or(0, |upload| upload.bytes);
        }
    }
}

/// Why an item is not drawn this frame.
enum Skip {
    /// Its upload would overspend the frame's budget.
    Wait,
    /// It is larger than a binding.
    TooLarge,
    Fail(CpuReason),
}

impl From<CpuReason> for Skip {
    fn from(reason: CpuReason) -> Self {
        Self::Fail(reason)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Points,
    Meshes,
    Glyphs,
    Slices,
    Lines,
    /// A ray-march, run by the shading pass.
    March,
}

/// One draw of part of a layer: its uniform words, the buffers it reads
/// and how many points, triangles or segments it has.
struct Draw {
    words: Vec<u32>,
    reads: [Option<wgpu::Buffer>; STORAGE as usize],
    count: u32,
    pass: Pass,
    /// The corners of one glyph's mesh, for a glyph draw.
    corners: u32,
    /// A march's words, for the shading pass.
    march: Vec<u32>,
    /// The colours of its ramp, if it is painted through one.
    ramp: Option<wgpu::Buffer>,
    /// A textured surface's slots.
    textures: Option<wgpu::BindGroup>,
    /// Its layer is see-through.
    glass: bool,
}

struct Pipelines {
    view_layout: wgpu::BindGroupLayout,
    draw_layout: wgpu::BindGroupLayout,
    shade_layout: wgpu::BindGroupLayout,
    downsample_layout: wgpu::BindGroupLayout,
    slots_layout: wgpu::BindGroupLayout,
    points: wgpu::RenderPipeline,
    lines: wgpu::RenderPipeline,
    meshes: wgpu::RenderPipeline,
    glyphs: wgpu::RenderPipeline,
    slices: wgpu::RenderPipeline,
    /// Points, lines, meshes, glyphs and slices of see-through layers, in
    /// each of `GLASS_MODES`.
    glass: [[wgpu::RenderPipeline; 3]; 5],
    shade: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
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
        // A draw's words sit at its own offset, so that its bind group
        // depends on its data alone and lasts from frame to frame.
        let words = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: true,
            min_binding_size: wgpu::BufferSize::new((DRAW_WORDS * 4) as u64),
        };
        let mut draw_entries = vec![entry(0, drawing, words)];
        draw_entries.extend((1..=STORAGE).map(|binding| entry(binding, drawing, storage)));
        draw_entries.push(entry(RAMP, drawing, storage));
        let draw_layout = layout("draw", &draw_entries);
        let mut shade_entries: Vec<_> = MARCH_GRIDS
            .iter()
            .map(|&binding| entry(binding, Stage::FRAGMENT, storage))
            .collect();
        shade_entries.extend([
            entry(
                7,
                Stage::FRAGMENT,
                target(wgpu::TextureSampleType::Float { filterable: false }),
            ),
            entry(8, Stage::FRAGMENT, target(wgpu::TextureSampleType::Uint)),
            entry(9, Stage::FRAGMENT, storage),
            entry(10, Stage::FRAGMENT, storage),
            entry(
                11,
                Stage::FRAGMENT,
                target(wgpu::TextureSampleType::Float { filterable: false }),
            ),
            entry(
                12,
                Stage::FRAGMENT,
                target(wgpu::TextureSampleType::Float { filterable: false }),
            ),
        ]);
        let shade_layout = layout("shade", &shade_entries);
        let downsample_layout = layout("downsample", &shade_entries[MARCH_GRIDS.len()..][..2]);
        let mut slot_entries = vec![entry(0, Stage::VERTEX_FRAGMENT, uniform)];
        for (first, sample_type) in [
            (1, wgpu::TextureSampleType::Uint),
            (
                1 + MAX_SLOTS as u32,
                wgpu::TextureSampleType::Float { filterable: false },
            ),
        ] {
            let slots = first..first + MAX_SLOTS as u32;
            slot_entries.extend(slots.map(|at| entry(at, Stage::FRAGMENT, target(sample_type))));
        }
        let slots_layout = layout("texture slots", &slot_entries);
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
                        groups: &[Option<&wgpu::BindGroupLayout>],
                        targets: &[Option<wgpu::ColorTargetState>],
                        depth: Option<wgpu::DepthStencilState>,
                        mode: f64| {
            let groups = [&[Some(&view_layout)], groups].concat();
            let layout = pipeline_layout(label, &groups);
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
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("MODE", mode)],
                        ..Default::default()
                    },
                }),
                primitive: Default::default(),
                depth_stencil: depth,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let draw = [Some(&draw_layout)];
        let textured = [Some(&draw_layout), None, Some(&slots_layout)];
        let kinds: [(&str, &[Option<&wgpu::BindGroupLayout>]); 5] = [
            ("point", &draw),
            ("line", &draw),
            ("mesh", &textured),
            ("glyph", &draw),
            ("slice", &draw),
        ];
        let [points, lines, meshes, glyphs, slices] = kinds
            .map(|(label, groups)| pipeline(label, groups, &geometry, Some(depth.clone()), 0.));
        // Weighted colours add up and what shows through multiplies, both
        // behind the opaque depth without writing it; picks then take the
        // nearest see-through fragment.
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let through = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::OneMinusSrc,
            operation: wgpu::BlendOperation::Add,
        };
        let blended = |format, part: wgpu::BlendComponent| wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState {
                color: part,
                alpha: part,
            }),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let masked = |format| wgpu::ColorTargetState {
            format,
            blend: None,
            write_mask: wgpu::ColorWrites::empty(),
        };
        let behind = wgpu::DepthStencilState {
            depth_write_enabled: Some(false),
            ..depth.clone()
        };
        let modes = [
            [Some(blended(ACCUM, add)), Some(masked(PICK))],
            [Some(blended(REVEAL, through)), Some(masked(PICK))],
            [Some(masked(COLOR)), Some(PICK.into())],
        ];
        let glass = kinds.map(|(label, groups)| {
            std::array::from_fn(|at| {
                let depth = if at < 2 {
                    behind.clone()
                } else {
                    depth.clone()
                };
                pipeline(label, groups, &modes[at], Some(depth), GLASS_MODES[at])
            })
        });
        let shade = pipeline(
            "shade",
            &[Some(&shade_layout)],
            &[Some(OUT.into())],
            None,
            0.,
        );
        let downsample = pipeline(
            "downsample",
            &[Some(&downsample_layout)],
            &[Some(OUT.into()), Some(PICK.into())],
            None,
            0.,
        );
        Self {
            view_layout,
            draw_layout,
            shade_layout,
            downsample_layout,
            slots_layout,
            points,
            lines,
            meshes,
            glyphs,
            slices,
            glass,
            shade,
            downsample,
        }
    }
}

/// What the viewport keeps on a shared device: pipelines, uploads and pools.
struct Kit {
    pipelines: Pipelines,
    empty: wgpu::Buffer,
    /// Views bound to unused texture slots, of each kind.
    blank: (wgpu::TextureView, wgpu::TextureView),
    /// The slots of a surface without textures.
    no_textures: wgpu::BindGroup,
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
        if !gpu.downlevel.contains(needed)
            || limits.max_storage_buffers_per_shader_stage < STORAGE + 1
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
        let blank = [TEXELS, VALUES].map(|format| {
            let usage = wgpu::TextureUsages::TEXTURE_BINDING;
            texture(device, "blank", (1, 1), format, usage).create_view(&Default::default())
        });
        let none = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("no texture slots"),
            size: (SLOTS_WORDS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM,
            mapped_at_creation: false,
        });
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: none.as_entire_binding(),
        }];
        entries.extend((0..2 * MAX_SLOTS).map(|at| wgpu::BindGroupEntry {
            binding: 1 + at as u32,
            resource: wgpu::BindingResource::TextureView(&blank[at / MAX_SLOTS]),
        }));
        let no_textures = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("no texture slots"),
            layout: &pipelines.slots_layout,
            entries: &entries,
        });
        let [texels, values] = blank;
        Ok(Self {
            pipelines,
            empty,
            blank: (texels, values),
            no_textures,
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
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
        texture(&gpu.device, "picks", size, PICK, usage)
    }

    fn keep_picks(&self, texture: wgpu::Texture) {
        let mut pool = lock(&self.picks);
        if pool.len() < POOL {
            pool.push(texture);
        }
    }
}
/// One frame's access to the upload cache, with its upload budget.
struct Uploader<'a> {
    gpu: &'a GpuContext,
    cache: MutexGuard<'a, Uploads>,
    budget: usize,
    spent: usize,
    ms: f32,
    /// A dynamic item's layer and chunk, and how many uploads it has
    /// asked for, which key the slots its data is rewritten into.
    slot: Option<(u64, usize, usize)>,
}

impl<'a> Uploader<'a> {
    fn new(gpu: &'a GpuContext, kit: &'a Kit, budget: usize) -> Self {
        let mut cache = lock(&kit.uploads);
        cache.frame += 1;
        cache.retain();
        Self {
            gpu,
            cache,
            budget,
            spent: 0,
            ms: 0.,
            slot: None,
        }
    }

    /// Keys the uploads of `item` that follow by its slot when it is
    /// dynamic.
    fn begin(&mut self, item: &DrawItem) {
        self.slot = item.dynamic.then_some((item.id.0, item.chunk, 0));
    }

    /// Puts `data` on the GPU unless it is there, `items` per buffer of
    /// `width` bytes each; `bytes` is only made for an upload. The first
    /// upload of a frame always goes, so every item arrives in time.
    fn get<'d, T: Send + Sync + 'static>(
        &mut self,
        data: &Arc<[T]>,
        width: usize,
        items: usize,
        bytes: impl FnOnce() -> Cow<'d, [u8]>,
    ) -> Result<Vec<wgpu::Buffer>, Skip> {
        let source = Arc::as_ptr(data).cast::<u8>() as usize;
        // Slot keys are odd, as data behind an `Arc` is aligned.
        let key = match &mut self.slot {
            Some((layer, chunk, calls)) => {
                *calls += 1;
                let mut hasher = std::hash::DefaultHasher::new();
                std::hash::Hash::hash(&(*layer, *chunk, *calls), &mut hasher);
                std::hash::Hasher::finish(&hasher) as usize | 1
            }
            None => source,
        };
        let frame = self.cache.frame;
        let size = data.len() * width;
        let parts = size.div_ceil((items.max(1) * width).max(1));
        let cached = self.cache.entries.get_mut(&key);
        if let Some(upload) = cached {
            if upload.source == source && (upload.alive)() {
                upload.used = frame;
                return Ok(upload.buffers.clone());
            }
            // A dynamic layer's new data of the same size is written over
            // its old buffers, so replacing it allocates nothing.
            if key != source && upload.bytes == size && upload.buffers.len() == parts {
                if self.spent > 0 && self.spent.saturating_add(size) > self.budget {
                    return Err(Skip::Wait);
                }
                let started = Instant::now();
                let bytes = bytes();
                for (buffer, part) in upload
                    .buffers
                    .iter()
                    .zip(bytes.chunks(items.max(1) * width))
                {
                    self.gpu.queue.write_buffer(buffer, 0, part);
                }
                let owner = Arc::downgrade(data);
                upload.alive = Box::new(move || owner.strong_count() > 0);
                (upload.source, upload.used) = (source, frame);
                self.spent += size;
                self.ms += elapsed_ms(started);
                return Ok(upload.buffers.clone());
            }
        }
        if self.spent > 0 && self.spent.saturating_add(size) > self.budget {
            return Err(Skip::Wait);
        }
        let started = Instant::now();
        let (gpu, bytes) = (self.gpu, bytes());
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
            let reason = gpu.fail(GpuFault::Error(error));
            return Err(Skip::Fail(reason.unwrap_or(CpuReason::OutOfMemory)));
        }
        for (buffer, part) in buffers.iter().zip(parts()) {
            gpu.queue.write_buffer(buffer, 0, part);
        }
        let owner = Arc::downgrade(data);
        self.cache.entries.insert(
            key,
            Upload {
                alive: Box::new(move || owner.strong_count() > 0),
                source,
                buffers: buffers.clone(),
                texture: None,
                bytes: size,
                used: frame,
            },
        );
        self.spent += size;
        self.ms += elapsed_ms(started);
        Ok(buffers)
    }

    /// Puts a texture and its smaller levels on the GPU unless they are
    /// there, as bytes for colour and floats for one channel, read texel
    /// by texel so that filtering matches the CPU's.
    fn texture(&mut self, kit: &Kit, texture: &Arc<Texture>) -> Result<wgpu::Texture, Skip> {
        let key = Arc::as_ptr(texture).cast::<u8>() as usize;
        let frame = self.cache.frame;
        let cached = self.cache.entries.get_mut(&key);
        if let Some(upload) = cached.filter(|upload| (upload.alive)()) {
            upload.used = frame;
            return upload.texture.clone().ok_or(Skip::TooLarge);
        }
        if texture.width().max(texture.height()) > kit.max_side {
            return Err(Skip::TooLarge);
        }
        let size = texture.bytes();
        if self.spent > 0 && self.spent.saturating_add(size) > self.budget {
            return Err(Skip::Wait);
        }
        let started = Instant::now();
        let pyramid = texture.pyramid();
        let format = match pyramid.levels {
            Levels::Rgba(_) => TEXELS,
            Levels::Float(_) => VALUES,
        };
        let gpu = self.gpu;
        let made = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("surface texture"),
            size: wgpu::Extent3d {
                width: texture.width(),
                height: texture.height(),
                depth_or_array_layers: 1,
            },
            mip_level_count: pyramid.sizes.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, &[width, height]) in pyramid.sizes.iter().enumerate() {
            let bytes: &[u8] = match &pyramid.levels {
                Levels::Rgba(levels) => bytemuck::cast_slice(&levels[level]),
                Levels::Float(levels) => bytemuck::cast_slice(&levels[level]),
            };
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &made,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let owner = Arc::downgrade(texture);
        self.cache.entries.insert(
            key,
            Upload {
                alive: Box::new(move || owner.strong_count() > 0),
                source: key,
                buffers: Vec::new(),
                texture: Some(made.clone()),
                bytes: size,
                used: frame,
            },
        );
        self.spent += size;
        self.ms += elapsed_ms(started);
        Ok(made)
    }

    /// Trims the cache to `limit` bytes and returns the time spent
    /// uploading and the bytes held.
    fn finish(mut self, limit: usize) -> (f32, usize) {
        self.cache.trim(limit);
        (self.ms, self.cache.bytes())
    }
}

fn floats<T: bytemuck::Pod>(data: &[T]) -> Cow<'_, [u8]> {
    Cow::Borrowed(bytemuck::cast_slice(data))
}

/// Words of one texture slot: its UV rows, then flags, size and opacity,
/// then the ramp's low end and scale, then its table.
const SLOT_WORDS: usize = 12 + 4 + 4 + 256;
const SLOTS_WORDS: usize = 4 + SLOT_WORDS * MAX_SLOTS;

/// The bind group of a surface's textures, or none when it has none.
fn slot_group(
    up: &mut Uploader,
    kit: &Kit,
    slots: &[TextureDraw],
) -> Result<Option<wgpu::BindGroup>, Skip> {
    if slots.is_empty() {
        return Ok(None);
    }
    let mut words = vec![0_u32; SLOTS_WORDS];
    words[0] = slots.len() as u32;
    let mut views = Vec::new();
    for (slot, at) in slots.iter().zip((4..).step_by(SLOT_WORDS)) {
        let made = up.texture(kit, &slot.texture)?;
        let pyramid = slot.texture.pyramid();
        let float = matches!(pyramid.levels, Levels::Float(_));
        let rows = slot.u.iter().chain(&slot.v).map(|c| c.to_bits());
        words.splice(at..at + 12, rows);
        let [width, height] = pyramid.sizes[0];
        words[at + 12..at + 16].copy_from_slice(&[
            u32::from(slot.wrap) | u32::from(float) << 1 | (pyramid.sizes.len() as u32) << 2,
            width,
            height,
            slot.opacity.to_bits(),
        ]);
        words[at + 16] = slot.low.to_bits();
        words[at + 17] = slot.scale.to_bits();
        let ramp = slot.table.iter().map(|&rgb| pack(rgb));
        let table = &mut words[at + 20..at + SLOT_WORDS];
        table
            .iter_mut()
            .zip(ramp)
            .for_each(|(word, color)| *word = color);
        views.push((made.create_view(&Default::default()), float));
    }
    let device = &up.gpu.device;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("texture slots"),
        size: (SLOTS_WORDS * 4) as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    up.gpu
        .queue
        .write_buffer(&buffer, 0, bytemuck::cast_slice(&words));
    let kit_views = &kit.blank;
    let view = |at: usize, float: bool| match views.get(at) {
        Some((view, is_float)) if *is_float == float => view,
        _ if float => &kit_views.1,
        _ => &kit_views.0,
    };
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: buffer.as_entire_binding(),
    }];
    for at in 0..MAX_SLOTS {
        for float in [false, true] {
            entries.push(wgpu::BindGroupEntry {
                binding: 1 + at as u32 + if float { MAX_SLOTS as u32 } else { 0 },
                resource: wgpu::BindingResource::TextureView(view(at, float)),
            });
        }
    }
    Ok(Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("texture slots"),
        layout: &kit.pipelines.slots_layout,
        entries: &entries,
    })))
}

/// What a draw is cut and styled with, beyond its paint.
struct Extras<'a> {
    cuts: &'a LocalCuts,
    line: &'a LineDraw,
    eye: glam::Vec4,
    glyph: &'a GlyphDraw,
    /// The grid's points a side and spacing, and how its values are
    /// stored, as `grid_point` unpacks them.
    grid: ([usize; 3], glam::Vec3, Stored),
}

/// The uniform words of one draw: ids, paint, placement, lighting, cuts and
/// line style.
#[allow(clippy::too_many_arguments)]
fn draw_words(
    [id_base, first, stride]: [u32; 3],
    size: f32,
    paint: &Paint,
    projector: &Projector,
    axes: [glam::Vec3; 3],
    shading: u32,
    opacity: f32,
    extras: &Extras,
) -> Vec<u32> {
    let (kind, flat, low, scale, row, shift) = match paint {
        Paint::Flat(color) => (PAINT_FLAT, pack_bgr(*color), 0., 0., glam::Vec3::ZERO, 0.),
        Paint::Each(_) => (PAINT_EACH, 0, 0., 0., glam::Vec3::ZERO, 0.),
        Paint::Ramp {
            values, low, scale, ..
        } => match values {
            Values::Height { row, shift, .. } => (PAINT_HEIGHT, 0, *low, *scale, *row, *shift),
            Values::Field(_) | Values::Magnitude(_) => {
                (paint_kind(paint), 0, *low, *scale, glam::Vec3::ZERO, 0.)
            }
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
    words.extend(vector(axes[2], opacity.to_bits()));
    words.extend(vector(row, 0));
    let (cuts, line) = (extras.cuts, extras.line);
    words.extend(
        cuts.planes
            .iter()
            .flat_map(|plane| plane.to_array().map(f32::to_bits)),
    );
    let flags = u32::from(line.world_width)
        | u32::from(line.world_dashes) << 1
        | u32::from(line.arrows[0]) << 2
        | u32::from(line.arrows[1]) << 3
        | u32::from(line.dashes.iter().any(|length| *length > 0.)) << 4;
    words.extend([
        cuts.count as u32,
        cuts.outside,
        flags,
        line.arrow_length.to_bits(),
    ]);
    words.extend(line.dashes.map(f32::to_bits));
    words.extend(extras.eye.to_array().map(f32::to_bits));
    let glyph = extras.glyph;
    let shape = match glyph.shape {
        GlyphShape::Arrow => 0,
        GlyphShape::Cone => 1,
        GlyphShape::LineArrow => 2,
        GlyphShape::Sphere => 3,
    };
    let flags = u32::from(glyph.world) | shape << 1;
    words.extend([glyph.scale, glyph.min, glyph.max].map(f32::to_bits));
    words.push(flags);
    let (dims, spacing, stored) = extras.grid;
    words.extend(dims.map(|n| n as u32));
    words.push(stored.format);
    words.extend(vector(spacing, stored.no_data.to_bits()));
    debug_assert_eq!(words.len(), DRAW_WORDS);
    words
}

fn paint_kind(paint: &Paint) -> u32 {
    match paint {
        Paint::Each(_) => PAINT_EACH,
        Paint::Ramp {
            values: Values::Field(_),
            ..
        } => PAINT_FIELD,
        Paint::Ramp {
            values: Values::Magnitude(_),
            ..
        } => PAINT_MAGNITUDE,
        _ => PAINT_FLAT,
    }
}

/// The draws of a frame, and how many items wait for their upload.
fn draws(
    uploader: &mut Uploader,
    kit: &Kit,
    list: &DrawList,
    view: &FrameView,
    quality: &mut Quality,
) -> Result<(Vec<Draw>, usize), CpuReason> {
    let (mut draws, mut waiting, mut marches) = (Vec::new(), 0, 0);
    for (item, span) in list.items.iter().zip(&list.spans) {
        if let Geometry::Volume(volume) = &item.geometry
            && gpu_level(volume, &item.style.volume, kit) != item.style.volume.level
        {
            quality.push(item.name.to_string(), Degraded::Reduced, Cause::GpuLimit);
        }
        uploader.begin(item);
        let drawn = item_draws(uploader, kit, list, item, span.base, view);
        let ramp = drawn.and_then(|more| Ok((more, ramp_of(uploader, item)?)));
        match ramp {
            Ok((more, ramp)) => {
                for draw in more {
                    if draw.pass == Pass::March && marches == MARCH_GRIDS.len() {
                        quality.push(item.name.to_string(), Degraded::Reduced, Cause::GpuLimit);
                        continue;
                    }
                    marches += usize::from(draw.pass == Pass::March);
                    draws.push(Draw {
                        glass: item.pass == crate::plan::Pass::Transparent,
                        ramp: ramp.clone(),
                        ..draw
                    });
                }
            }
            Err(Skip::Wait) => waiting += 1,
            Err(Skip::TooLarge) => {
                quality.push(
                    item.name.to_string(),
                    Degraded::Unsupported,
                    Cause::GpuLimit,
                );
            }
            Err(Skip::Fail(reason)) => return Err(reason),
        }
    }
    Ok((draws, waiting))
}

/// How a volume level's values sit in their buffer: the `format` word
/// `grid_point` unpacks them by, and the no-data value it flags.
#[derive(Clone, Copy, Debug, Default)]
struct Stored {
    format: u32,
    no_data: f32,
}

impl Stored {
    fn of(volume: &Volume, at: usize) -> Self {
        let first = volume.levels()[at].values.is_none();
        let format = match volume.data() {
            VolumeData::U8(_) if first => 1,
            VolumeData::U16(_) if first => 2,
            _ => 0,
        };
        match volume.no_data().filter(|_| first) {
            Some(no_data) => Self {
                format: format | 4,
                no_data,
            },
            None => Self {
                format,
                no_data: 0.,
            },
        }
    }
}

/// Level `at` of a volume on the GPU: the first in its own type, four `u8`
/// or two `u16` to a word, coarser ones as `f32`.
fn grid_values(
    up: &mut Uploader,
    volume: &Volume,
    at: usize,
) -> Result<Option<wgpu::Buffer>, Skip> {
    fn words(bytes: &[u8]) -> Cow<'_, [u8]> {
        if bytes.len().is_multiple_of(4) {
            return Cow::Borrowed(bytes);
        }
        let mut padded = bytes.to_vec();
        padded.resize(bytes.len().next_multiple_of(4), 0);
        Cow::Owned(padded)
    }
    let buffers = match (&volume.levels()[at].values, volume.data()) {
        (Some(values), _) => up.get(values, 4, values.len(), || floats(values))?,
        (None, VolumeData::F32(values)) => up.get(values, 4, values.len(), || floats(values))?,
        (None, VolumeData::U16(values)) => {
            let whole = values.len().next_multiple_of(2);
            up.get(values, 2, whole, || words(bytemuck::cast_slice(values)))?
        }
        (None, VolumeData::U8(values)) => {
            let whole = values.len().next_multiple_of(4);
            up.get(values, 1, whole, || words(values))?
        }
    };
    Ok(buffers.into_iter().next())
}

/// The buffer of an item's ramp, packed as `channels` reads it: one for
/// all items sharing a table, as the planner shares them.
fn ramp_of(up: &mut Uploader, item: &DrawItem) -> Result<Option<wgpu::Buffer>, Skip> {
    let table = match &item.style.color {
        Coloring::Height { table, .. }
        | Coloring::Attribute { table, .. }
        | Coloring::Magnitude { table, .. } => table,
        _ => return Ok(None),
    };
    let buffers = up.get(table, 4, table.len(), || packed(table))?;
    Ok(buffers.into_iter().next())
}

/// The level of a volume a draw reads: the one planned, or the finest
/// coarser one that fits a binding.
fn gpu_level(volume: &Volume, draw: &VolumeDraw, kit: &Kit) -> usize {
    let fits = volume.level_within(kit.binding);
    draw.level.max(fits)
}

/// The words the shading pass marches a volume with: counts, the grid and
/// its bricks, the step, the camera-to-offsets transform, the cuts, then
/// the colour and opacity of each ramp step and the bricks to visit.
fn march_words(
    march: &March,
    item: &DrawItem,
    projector: &Projector,
    cuts: &LocalCuts,
    stored: Stored,
) -> Vec<u32> {
    let (inverse, shift) = offsets_of(projector);
    let level = &march.level;
    let extent = level.spacing * glam::Vec3::from(level.dims.map(|n| (n - 1) as f32));
    let bits = |v: glam::Vec3, last: u32| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits(), last];
    let mut words = vec![
        1,
        item.style.volume.factor.max(1),
        march.table.len() as u32,
        cuts.count as u32,
    ];
    words.extend(level.dims.map(|n| n as u32));
    words.push(stored.format);
    words.extend(march.bricks.map(|n| n as u32));
    words.push(cuts.outside);
    words.extend(bits(level.spacing, march.step.to_bits()));
    words.extend(bits(extent, march.unit.to_bits()));
    words.extend(bits(inverse.x_axis, march.low.to_bits()));
    words.extend(bits(inverse.y_axis, march.scale.to_bits()));
    words.extend(bits(inverse.z_axis, stored.no_data.to_bits()));
    words.extend(bits(shift, 0));
    words.extend(
        cuts.planes
            .iter()
            .flat_map(|plane| plane.to_array().map(f32::to_bits)),
    );
    debug_assert_eq!(words.len(), MARCH_HEAD);
    words.extend(march.table.iter().flatten().map(|v| v.to_bits()));
    words.extend(march.occupied);
    words
}

/// The draws of one item, in parts that fit a binding.
fn item_draws(
    up: &mut Uploader,
    kit: &Kit,
    list: &DrawList,
    item: &DrawItem,
    base: u32,
    view: &FrameView,
) -> Result<Vec<Draw>, Skip> {
    let basis = list.view.camera.basis();
    let projector = view.placed(item);
    let paint = Paint::of(item, view.eye_z);
    let kind = paint_kind(&paint);
    let cuts = item_cuts(list, item);
    let extras = Extras {
        cuts: &cuts,
        line: &item.style.line,
        eye: local_eye(item.eye_relative, basis[2], projector.perspective),
        glyph: &item.style.glyph,
        grid: match &item.geometry {
            Geometry::Volume(volume) => {
                let at = gpu_level(volume, &item.style.volume, kit);
                let (level, _) = LevelView::at(volume, at);
                (level.dims, level.spacing, Stored::of(volume, at))
            }
            _ => ([0; 3], glam::Vec3::ZERO, Stored::default()),
        },
    };
    let placed = |ids: [u32; 3], size: f32, axes: [glam::Vec3; 3], shading: u32| {
        let opacity = item.style.opacity;
        draw_words(
            ids, size, &paint, &projector, axes, shading, opacity, &extras,
        )
    };
    let words = |start: usize, size: f32, axes: [glam::Vec3; 3], shading: u32| {
        placed([base + start as u32, 0, 1], size, axes, shading)
    };
    let flat = [glam::Vec3::ZERO; 3];
    let first = |buffers: &Option<Vec<wgpu::Buffer>>, part: usize| {
        buffers.as_ref().and_then(|b| b.get(part).cloned())
    };
    let field_index = match &item.style.color {
        Coloring::Attribute { index, .. } if kind == PAINT_FIELD => Some(*index),
        _ => None,
    };
    Ok(match &item.geometry {
        Geometry::Points(cloud) => {
            let chunk = &cloud.chunks()[item.chunk];
            let whole = chunk.len().max(1);
            let positions = chunk.shared_positions();
            let places = up.get(positions, 12, whole, || floats(positions))?;
            let colors = chunk.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, whole, || packed(c)))
                .transpose()?;
            let field = field_index.and_then(|index| chunk.shared_values(index));
            let field = field
                .map(|v| up.get(v, 4, whole, || floats(v)))
                .transpose()?;
            vec![Draw {
                words: words(0, Splat::new(item.style.size).reach, flat, 0),
                reads: [
                    places.first().cloned(),
                    first(&colors, 0),
                    first(&field, 0),
                    None,
                    None,
                    None,
                ],
                count: item.count as u32,
                pass: Pass::Points,
                textures: None,
                glass: false,
                corners: 0,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Lines(lines) => {
            // Parts hold whole chunks, so a chunk is one draw.
            let segments = lines.shared_segments();
            let items = (kit.binding / 24 / CHUNK_SEGMENTS).max(1) * CHUNK_SEGMENTS;
            let places = up.get(segments, 24, items, || floats(segments))?;
            let marks = lines.shared_marks();
            let marks = up.get(marks, 8, items, || floats(marks))?;
            let colors = lines.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, items, || packed(c)))
                .transpose()?;
            let start = item.chunk * CHUNK_SEGMENTS;
            let (part, first_index) = (start / items, (start % items) as u32);
            let size = if item.style.line.world_width {
                item.style.size
            } else {
                Splat::new(item.style.size).reach
            };
            vec![Draw {
                words: placed([base, first_index, 1], size, flat, 0),
                reads: [
                    places.get(part).cloned(),
                    first(&colors, part),
                    None,
                    marks.get(part).cloned(),
                    None,
                    None,
                ],
                count: item.count as u32,
                pass: Pass::Lines,
                textures: None,
                glass: false,
                corners: 0,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Mesh(_) | Geometry::Solid(_) => {
            let mesh = item.geometry.surface().expect("a surface");
            let vertices = mesh.shared_positions();
            if vertices.len() * 12 > kit.binding {
                return Err(Skip::TooLarge);
            }
            let whole = vertices.len().max(1);
            let places = up.get(vertices, 12, whole, || floats(vertices))?;
            let normals = mesh.shared_normals();
            let normals = up.get(normals, 12, whole, || floats(normals))?;
            let colors = mesh.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, whole, || packed(c)))
                .transpose()?;
            let field = field_index.and_then(|index| mesh.attributes().get(index));
            let field = field
                .map(|a| up.get(&a.values, 4, whole, || floats(&a.values)))
                .transpose()?;
            let textures = slot_group(up, kit, &item.style.textures)?;
            let uvs = mesh.shared_uvs().filter(|_| textures.is_some());
            let uvs = uvs
                .map(|uv| up.get(uv, 8, whole, || floats(uv)))
                .transpose()?;
            let triangles = mesh.shared_triangles();
            // Parts hold whole chunks, so a chunk is one draw.
            let per_part = (kit.binding / 12 / CHUNK_TRIANGLES).max(1) * CHUNK_TRIANGLES;
            let indices = up.get(triangles, 12, per_part, || floats(triangles))?;
            let shading = match item.style.shading {
                Shading::Flat => 0,
                Shading::Smooth => 1,
                Shading::Unlit => 2,
            };
            let axes = normal_axes(item.eye_relative, basis);
            let start = item.chunk * CHUNK_TRIANGLES;
            let (part, first_index) = (start / per_part, (start % per_part) as u32);
            vec![Draw {
                words: placed([base, first_index, 1], 0., axes, shading),
                reads: [
                    places.first().cloned(),
                    first(&colors, 0),
                    first(&field, 0),
                    indices.get(part).cloned(),
                    normals.first().cloned(),
                    uvs.and_then(|uvs| uvs.first().cloned()),
                ],
                count: item.count as u32,
                pass: Pass::Meshes,
                textures,
                glass: false,
                corners: 0,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Glyphs(set) => {
            let chunk = &set.points().chunks()[item.chunk];
            let whole = chunk.len().max(1);
            let positions = chunk.shared_positions();
            let places = up.get(positions, 12, whole, || floats(positions))?;
            let Some(vectors) = chunk.shared_vectors() else {
                return Ok(Vec::new());
            };
            let vectors = up.get(vectors, 12, whole, || floats(vectors))?;
            let colors = chunk.shared_colors().filter(|_| kind == PAINT_EACH);
            let colors = colors
                .map(|c| up.get(c, 4, whole, || packed(c)))
                .transpose()?;
            let field = field_index.and_then(|index| chunk.shared_values(index));
            let field = field
                .map(|v| up.get(v, 4, whole, || floats(v)))
                .transpose()?;
            let shape = template_floats(item.style.glyph.shape);
            let corners = up.get(shape, 32, shape.len(), || floats(shape))?;
            let shading = match item.style.shading {
                Shading::Flat => 0,
                Shading::Smooth => 1,
                Shading::Unlit => 2,
            };
            let axes = normal_axes(item.eye_relative, basis);
            vec![Draw {
                words: words(0, item.style.glyph.size, axes, shading),
                reads: [
                    places.first().cloned(),
                    first(&colors, 0),
                    first(&field, 0),
                    vectors.first().cloned(),
                    corners.first().cloned(),
                    None,
                ],
                count: item.count as u32,
                pass: Pass::Glyphs,
                textures: None,
                glass: false,
                corners: shape.len() as u32,
                march: Vec::new(),
                ramp: None,
            }]
        }
        Geometry::Volume(volume) => {
            let draw = &item.style.volume;
            let at = gpu_level(volume, draw, kit);
            let values = grid_values(up, volume, at)?;
            match draw.mode {
                VolumeMode::Slice => {
                    let polygon = &draw.polygon;
                    let places = up.get(polygon, 12, polygon.len().max(1), || floats(polygon))?;
                    vec![Draw {
                        words: words(0, 0., flat, 2),
                        reads: [places.first().cloned(), None, values, None, None, None],
                        count: polygon.len() as u32,
                        pass: Pass::Slices,
                        textures: None,
                        glass: false,
                        corners: 0,
                        march: Vec::new(),
                        ramp: None,
                    }]
                }
                VolumeMode::March => {
                    let Coloring::Attribute { table, range, .. } = &item.style.color else {
                        return Ok(Vec::new());
                    };
                    let mut draw = draw.clone();
                    if at != draw.level {
                        let (_, level) = LevelView::at(volume, at);
                        let scale =
                            (table.len() - 1) as f64 / (range[1] - range[0]).max(f64::MIN_POSITIVE);
                        draw.occupied = occupied(level, &draw.alpha, range[0], scale);
                        draw.level = at;
                    }
                    let march = March::new(volume, &draw, table, *range);
                    vec![Draw {
                        words: words(0, 0., flat, 2),
                        reads: [None, None, values, None, None, None],
                        count: 0,
                        pass: Pass::March,
                        textures: None,
                        glass: false,
                        corners: 0,
                        march: march_words(&march, item, &projector, &cuts, extras.grid.2),
                        ramp: None,
                    }]
                }
            }
        }
    })
}

/// Drops uploads whose data the application has let go. It skips a busy
/// cache, as each frame evicts before it uploads.
pub(crate) fn evict() {
    let Some(kit) = GpuContext::current().and_then(|gpu| Kit::on(&gpu).ok()) else {
        return;
    };
    if let Ok(mut uploads) = kit.uploads.try_lock() {
        uploads.trim(usize::MAX);
    }
}
/// The view uniform: the projection, the depth range, eye-dome settings
/// and the background.
fn view_words(request: &RenderRequest, view: &FrameView, lit_below: u32, factor: u32) -> Vec<u32> {
    let projector = &view.projector;
    let highlight = request.settings.highlight;
    let dome = request
        .settings
        .eye_dome
        .map(|settings| Dome::new(settings, request.list.view.scale, view, lit_below));
    let [red, green, blue] = request
        .settings
        .background
        .map(|channel| f32::from(channel) / 255.);
    let alpha = if request.settings.transparent { 0. } else { 1. };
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
        highlight.reach(request.list.view.scale) as u32,
        request.list.selected.len() as u32,
        red.to_bits(),
        green.to_bits(),
        blue.to_bits(),
        f32::to_bits(alpha),
    ];
    let offsets = dome.as_ref().map_or([(0, 0); 8], |dome| dome.offsets);
    words.extend(offsets.iter().flat_map(|&(x, y)| [x as u32, y as u32]));
    for color in [highlight.tint, highlight.outline] {
        words.extend(color.map(|channel| (f32::from(channel) / 255.).to_bits()));
        words.push(1_f32.to_bits());
    }
    let lighting = request.settings.lighting;
    words.extend([
        factor,
        lighting.ambient.to_bits(),
        lighting.headlight.to_bits(),
    ]);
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
        self.read_area(region(
            [x, y],
            self.tile_side.max(2 * radius + 1),
            self.size,
        ))
    }
    /// Copies back the ids of `area`, origin and size, alone.
    fn read_area(&self, area: ([i32; 2], [i32; 2])) -> Option<Tile> {
        let (texture, gpu) = (self.texture.as_ref()?, &self.gpu);
        if gpu.failure().is_some() || area.1[0] <= 0 || area.1[1] <= 0 {
            return None;
        }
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
    fn ids(&self, [x, y]: [i32; 2], [width, height]: [i32; 2]) -> Option<Vec<u32>> {
        let [columns, rows] = self.size;
        let low = [x.clamp(0, columns), y.clamp(0, rows)];
        let high = [(x + width).clamp(0, columns), (y + height).clamp(0, rows)];
        let size = [high[0] - low[0], high[1] - low[1]];
        let tile = if size[0] > 0 && size[1] > 0 {
            Some(self.read_area((low, size))?)
        } else {
            None
        };
        let cell = |column: i32, row: i32| {
            let inside = (low[0]..high[0]).contains(&column) && (low[1]..high[1]).contains(&row);
            let found = inside.then(|| tile.as_ref()?.cell(column, row)).flatten();
            found.map_or(EMPTY, |(_, id)| id)
        };
        Some(
            (y..y + height)
                .flat_map(|row| (x..x + width).map(move |column| cell(column, row)))
                .collect(),
        )
    }
}

impl Drop for GpuPicks {
    fn drop(&mut self) {
        if let Some(texture) = self.texture.take() {
            self.kit.keep_picks(texture);
        }
    }
}

/// A frame's targets: all but `out` hold its samples, `fine` a side.
struct Targets {
    sizes: [(u32, u32); 2],
    color: wgpu::TextureView,
    picks: wgpu::TextureView,
    accum: wgpu::TextureView,
    reveal: wgpu::TextureView,
    depth: wgpu::TextureView,
    shaded: wgpu::TextureView,
    out: wgpu::Texture,
    out_view: wgpu::TextureView,
}

fn targets<'a>(
    device: &wgpu::Device,
    slot: &'a mut Option<Targets>,
    [size, fine]: [(u32, u32); 2],
) -> &'a Targets {
    if slot
        .as_ref()
        .is_none_or(|targets| targets.sizes != [size, fine])
    {
        let attach = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let sampled = attach | wgpu::TextureUsages::TEXTURE_BINDING;
        let color = texture(device, "colour", fine, COLOR, sampled);
        let picks = texture(device, "pick samples", fine, PICK, sampled);
        let accum = texture(device, "see-through colour", fine, ACCUM, sampled);
        let reveal = texture(device, "see-through reveal", fine, REVEAL, sampled);
        let depth = texture(device, "depth", fine, DEPTH, attach);
        let shaded = texture(device, "shaded", fine, OUT, sampled);
        let out = texture(
            device,
            "frame",
            size,
            OUT,
            attach | wgpu::TextureUsages::COPY_SRC,
        );
        *slot = Some(Targets {
            sizes: [size, fine],
            color: view(&color),
            picks: view(&picks),
            accum: view(&accum),
            reveal: view(&reveal),
            depth: view(&depth),
            shaded: view(&shaded),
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
    selected: Option<wgpu::Buffer>,
    march: Option<wgpu::Buffer>,
    targets: Option<Targets>,
    /// Draw bind groups by what they read, made with the `draws` buffer
    /// as it was, with the frame each was last used in.
    groups: HashMap<Reads, (wgpu::BindGroup, u64)>,
    frame: u64,
}

/// Points that land in the frame, counted as the CPU renderer counts them
/// as it splats them; on every core while the GPU draws.
fn landed(list: &DrawList, view: &FrameView, size: (u32, u32)) -> usize {
    let jobs: Vec<_> = list
        .items
        .iter()
        .filter_map(|item| match &item.geometry {
            Geometry::Points(cloud) => Some((
                &cloud.chunks()[item.chunk].positions()[..item.count],
                view.placed(item),
                item_cuts(list, item),
            )),
            _ => None,
        })
        .collect();
    let (width, height) = (size.0 as f32, size.1 as f32);
    let count = |(positions, projector, cuts): &(&[glam::Vec3], Projector, LocalCuts)| {
        positions
            .iter()
            .filter(|at| cuts.keeps(**at))
            .filter_map(|at| projector.project(*at))
            .filter(|p| p.x >= 0. && p.x < width && p.y >= 0. && p.y < height)
            .count()
    };
    let next = AtomicUsize::new(0);
    let worker = || {
        let mut drawn = 0;
        while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
            drawn += count(job);
        }
        drawn
    };
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    if jobs.len() < 2 || workers < 2 {
        return worker();
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = (1..workers.min(jobs.len()))
            .map(|_| scope.spawn(worker))
            .collect();
        worker()
            + handles
                .into_iter()
                .map(|h| h.join().unwrap_or(0))
                .sum::<usize>()
    })
}

/// What a draw's bind group binds besides its words: its reads and ramp.
type Reads = (
    [Option<wgpu::Buffer>; STORAGE as usize],
    Option<wgpu::Buffer>,
);

/// Frames a draw bind group outlives its last use; it keeps what it reads
/// alive, so not for long.
const GROUP_FRAMES: u64 = 8;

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
        Ok(Self {
            gpu,
            kit,
            view,
            view_group,
            draws: None,
            selected: None,
            march: None,
            targets: None,
            groups: HashMap::new(),
            frame: 0,
        })
    }

    fn encode(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Pending> {
        let (gpu, kit) = (self.gpu.clone(), self.kit.clone());
        if gpu.failure().is_some() || cancel.is_cancelled() {
            return None;
        }
        let started = Instant::now();
        let size = (request.width, request.height);
        let fits = |factor: &u32| size.0.max(size.1) * factor <= kit.max_side;
        let samples = request.settings.antialias.samples.side();
        let factor = (1..=samples).rev().find(fits).unwrap_or(1);
        let fine_request = request.supersampled(factor);
        let fine = (fine_request.width, fine_request.height);
        let view = FrameView::new(&fine_request);
        let list = &*fine_request.list;
        let mut quality = list.quality.clone();
        let mut uploader = Uploader::new(&gpu, &kit, request.settings.upload_bytes);
        let drawing = draws(&mut uploader, &kit, list, &view, &mut quality);
        let (upload_ms, cache_bytes) = uploader.finish(request.settings.memory_bytes);
        let (draws, waiting) = drawing.ok()?;
        let words = view_words(&fine_request, &view, list.lit_below, factor);
        let (device, pipes) = (&gpu.device, &kit.pipelines);
        gpu.queue
            .write_buffer(&self.view, 0, bytemuck::cast_slice(&words));
        let stride_words = kit.draw_stride / 4;
        let mut uniforms = vec![0_u32; draws.len() * stride_words];
        for (draw, slot) in draws.iter().zip(uniforms.chunks_mut(stride_words)) {
            slot[..DRAW_WORDS].copy_from_slice(&draw.words);
        }
        let held = self.draws.clone();
        let uniform_buffer = reserve(
            device,
            &mut self.draws,
            uniforms.len() * 4,
            wgpu::BufferUsages::UNIFORM,
        );
        if held.as_ref() != Some(&uniform_buffer) {
            self.groups.clear();
        }
        self.frame += 1;
        let frame_number = self.frame;
        gpu.queue
            .write_buffer(&uniform_buffer, 0, bytemuck::cast_slice(&uniforms));
        let slot_groups: Vec<&wgpu::BindGroup> = draws
            .iter()
            .map(|draw| draw.textures.as_ref().unwrap_or(&kit.no_textures))
            .collect();
        let uniform = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &uniform_buffer,
            offset: 0,
            size: wgpu::BufferSize::new((DRAW_WORDS * 4) as u64),
        });
        let groups: Vec<(wgpu::BindGroup, u32, u32, Pass, u32)> = draws
            .iter()
            .enumerate()
            .map(|(index, draw)| {
                let reads = (draw.reads.clone(), draw.ramp.clone());
                let (group, used) = self.groups.entry(reads).or_insert_with(|| {
                    let read = |at: usize| {
                        draw.reads[at]
                            .as_ref()
                            .unwrap_or(&kit.empty)
                            .as_entire_binding()
                    };
                    let ramp = draw.ramp.as_ref().unwrap_or(&kit.empty);
                    let entries = std::iter::once(uniform.clone())
                        .chain((0..STORAGE as usize).map(read))
                        .zip(0..)
                        .chain([(ramp.as_entire_binding(), RAMP)])
                        .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
                        .collect::<Vec<_>>();
                    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("draw"),
                        layout: &pipes.draw_layout,
                        entries: &entries,
                    });
                    (group, 0)
                });
                *used = frame_number;
                let offset = (index * kit.draw_stride) as u32;
                (group.clone(), offset, draw.count, draw.pass, draw.corners)
            })
            .collect();
        (self.groups).retain(|_, (_, used)| *used + GROUP_FRAMES > frame_number);
        if cancel.is_cancelled() {
            return None;
        }

        let bucket = kit.bucket(size);
        let frame = [size.0 as i32, size.1 as i32];
        let pick_texture = kit.pick_texture(&gpu, bucket);
        let pick_view = pick_texture.create_view(&Default::default());
        let row = padded_row(bucket.0 * 4);
        let tile_side = ((TILE * request.list.view.scale).ceil() as i32).max(1);
        let tile_row = padded_row(tile_side as u32 * PICK_BYTES);
        let tile_at = u64::from(row) * u64::from(bucket.1);
        let staging = gpu.staging(tile_at + u64::from(tile_row) * tile_side as u64);
        let tile = request.pointer.map(|at| {
            let centre = [at.x.floor() as i32, at.y.floor() as i32];
            region(centre, tile_side, frame)
        });
        let selected = if list.selected.is_empty() {
            kit.empty.clone()
        } else {
            let bytes: &[u8] = bytemuck::cast_slice(&list.selected);
            let buffer = reserve(
                device,
                &mut self.selected,
                bytes.len(),
                wgpu::BufferUsages::STORAGE,
            );
            gpu.queue.write_buffer(&buffer, 0, bytes);
            buffer
        };
        let marched: Vec<&Draw> = draws.iter().filter(|d| d.pass == Pass::March).collect();
        let mut march_words = vec![marched.len() as u32];
        march_words.resize(1 + MARCH_GRIDS.len(), 0);
        for (at, draw) in marched.iter().enumerate() {
            march_words[1 + at] = march_words.len() as u32;
            march_words.extend(&draw.march);
        }
        let march = reserve(
            device,
            &mut self.march,
            march_words.len() * 4,
            wgpu::BufferUsages::STORAGE,
        );
        gpu.queue
            .write_buffer(&march, 0, bytemuck::cast_slice(&march_words));
        let grids: Vec<wgpu::Buffer> = (0..MARCH_GRIDS.len())
            .map(|at| {
                let read = marched.get(at).and_then(|draw| draw.reads[2].clone());
                read.unwrap_or_else(|| kit.empty.clone())
            })
            .collect();
        let targets = targets(device, &mut self.targets, [bucket, kit.bucket(fine)]);
        let mut shade_entries: Vec<_> = (MARCH_GRIDS.iter().zip(&grids))
            .map(|(&binding, grid)| wgpu::BindGroupEntry {
                binding,
                resource: grid.as_entire_binding(),
            })
            .collect();
        shade_entries.extend([
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&targets.color),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&targets.picks),
            },
            wgpu::BindGroupEntry {
                binding: 9,
                resource: selected.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 10,
                resource: march.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 11,
                resource: wgpu::BindingResource::TextureView(&targets.accum),
            },
            wgpu::BindGroupEntry {
                binding: 12,
                resource: wgpu::BindingResource::TextureView(&targets.reveal),
            },
        ]);
        let shade_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shade"),
            layout: &pipes.shade_layout,
            entries: &shade_entries,
        });
        let downsample_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("downsample"),
            layout: &pipes.downsample_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&targets.shaded),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&targets.picks),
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
        let (width, height) = (fine.0 as f32, fine.1 as f32);
        let mut encoder = device.create_command_encoder(&Default::default());
        let glassy = draws.iter().any(|draw| draw.glass);
        // Draws each kind of the opaque or see-through draws with its pipeline.
        let record =
            |pass: &mut wgpu::RenderPass, pipelines: [&wgpu::RenderPipeline; 5], glass: bool| {
                pass.set_viewport(0., 0., width, height, 0., 1.);
                pass.set_bind_group(0, &self.view_group, &[]);
                for (pipeline, kind, corners) in [
                    (pipelines[0], Pass::Points, 6),
                    (pipelines[2], Pass::Meshes, 3),
                    (pipelines[3], Pass::Glyphs, 0),
                    (pipelines[4], Pass::Slices, 1),
                    (pipelines[1], Pass::Lines, 6),
                ] {
                    let chosen = groups.iter().zip(&slot_groups).zip(&draws);
                    let mut chosen = chosen
                        .filter(|(((.., of, _), _), draw)| *of == kind && draw.glass == glass)
                        .peekable();
                    if chosen.peek().is_none() {
                        continue;
                    }
                    pass.set_pipeline(pipeline);
                    for (((group, offset, count, _, shape), slots), _) in chosen {
                        pass.set_bind_group(1, group, &[*offset]);
                        if kind == Pass::Meshes {
                            pass.set_bind_group(3, *slots, &[]);
                        }
                        match kind {
                            Pass::Meshes => pass.draw(0..count * corners, 0..1),
                            Pass::Glyphs => pass.draw(0..*shape, 0..*count),
                            Pass::Slices => pass.draw(0..*count, 0..1),
                            _ => pass.draw(0..corners, 0..*count),
                        }
                    }
                }
            };
        let keep = |view, load| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })
        };
        let depth_ops = |load| {
            Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.depth,
                depth_ops: Some(wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            })
        };
        let opaque = [
            &pipes.points,
            &pipes.lines,
            &pipes.meshes,
            &pipes.glyphs,
            &pipes.slices,
        ];
        let glass = |mode: usize| pipes.glass.each_ref().map(|modes| &modes[mode]);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("geometry"),
                color_attachments: &[
                    attach(&targets.color, wgpu::Color::TRANSPARENT),
                    attach(&targets.picks, nothing),
                ],
                depth_stencil_attachment: depth_ops(wgpu::LoadOp::Clear(0.)),
                ..Default::default()
            });
            record(&mut pass, opaque, false);
        }
        // The weighted colours are always cleared, as the shading reads them.
        for (mode, target, clear) in [
            (0, &targets.accum, wgpu::Color::TRANSPARENT),
            (1, &targets.reveal, wgpu::Color::WHITE),
        ] {
            if mode > 0 && !glassy {
                break;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("see-through"),
                color_attachments: &[
                    keep(target, wgpu::LoadOp::Clear(clear)),
                    keep(&targets.picks, wgpu::LoadOp::Load),
                ],
                depth_stencil_attachment: depth_ops(wgpu::LoadOp::Load),
                ..Default::default()
            });
            if glassy {
                record(&mut pass, glass(mode), true);
            }
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shade"),
                color_attachments: &[attach(&targets.shaded, wgpu::Color::BLACK)],
                ..Default::default()
            });
            pass.set_viewport(0., 0., width, height, 0., 1.);
            pass.set_pipeline(&pipes.shade);
            pass.set_bind_group(0, &self.view_group, &[]);
            pass.set_bind_group(1, &shade_group, &[]);
            pass.draw(0..3, 0..1);
        }
        if glassy {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("see-through picks"),
                color_attachments: &[
                    keep(&targets.color, wgpu::LoadOp::Load),
                    keep(&targets.picks, wgpu::LoadOp::Load),
                ],
                depth_stencil_attachment: depth_ops(wgpu::LoadOp::Load),
                ..Default::default()
            });
            record(&mut pass, glass(2), true);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("downsample"),
                color_attachments: &[
                    attach(&targets.out_view, wgpu::Color::BLACK),
                    attach(&pick_view, nothing),
                ],
                ..Default::default()
            });
            pass.set_viewport(0., 0., size.0 as f32, size.1 as f32, 0., 1.);
            pass.set_pipeline(&pipes.downsample);
            pass.set_bind_group(0, &self.view_group, &[]);
            pass.set_bind_group(1, &downsample_group, &[]);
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
        let drawn = landed(list, &view, fine);

        let encoded = submitted.duration_since(started);
        let (cancel, plan, spans) = (cancel.clone(), list.stats, list.spans.clone());
        let march_share = march_share(&request.list);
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
            let draw_ms = (encoded + busy).as_secs_f32() * 1e3;
            let readback_ms = elapsed_ms(reading);
            Some(Frame {
                width: size.0,
                height: size.1,
                bgra,
                picks: Box::new(picks),
                stats: FrameStats {
                    plan,
                    drawn,
                    draw_ms,
                    upload_ms,
                    readback_ms,
                    total_ms: draw_ms + readback_ms,
                    cache_bytes,
                    waiting,
                    march_share,
                    samples: factor,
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

    /// The GPU `asked` and the environment allow, or the CPU and why.
    pub(crate) fn auto(asked: GpuPreference) -> Self {
        let preference = preference(asked);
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

    fn capabilities(&self) -> graphite_ui_view::Capabilities {
        match &self.mode {
            Mode::Gpu(_) => graphite_ui_view::Capabilities::default(),
            Mode::Cpu(_, software) => software.capabilities(),
        }
    }
}

/// Whether the shared upload cache holds data at `key`.
#[cfg(test)]
pub(crate) fn cached(key: usize) -> bool {
    GpuContext::current()
        .and_then(|gpu| Kit::on(&gpu).ok())
        .is_some_and(|kit| lock(&kit.uploads).entries.contains_key(&key))
}

/// The buffers of dynamic layers' slots in the shared upload cache.
#[cfg(test)]
fn slot_buffers() -> Vec<wgpu::Buffer> {
    let Some(kit) = GpuContext::current().and_then(|gpu| Kit::on(&gpu).ok()) else {
        return Vec::new();
    };
    let uploads = lock(&kit.uploads);
    let slots = uploads.entries.iter().filter(|(key, _)| *key & 1 == 1);
    slots
        .flat_map(|(_, upload)| upload.buffers.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, Projection, StandardView, turntable};
    use crate::cloud::PointCloud;
    use crate::glyph::GlyphSet;
    use crate::lines::{Dashes, LineSet, LineStyle, LineUnit, Polyline};
    use crate::render::{EyeDome, RenderSettings};
    use crate::scene::{Aabb, ColorBy, Layer, LayerId, Mesh, MeshStyle, PointStyle, Ramp, Scene};
    use crate::section::{Keep, Section};
    use crate::selection::SelectionSet;
    use crate::solid::{Cap, CapStyle, Hatch, Solid, SolidStyle};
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
        // Over one chunk, so its draws split and its picks map back.
        let sheet: Vec<DVec3> = (0..300 * 240)
            .map(|at| {
                (
                    f64::from(at % 300) / 60. - 6.,
                    f64::from(at / 300) / 60. + 2.,
                )
            })
            .map(|(x, y)| far + DVec3::new(x, y, (x * 2.).sin() * 0.3 - 0.8))
            .collect();
        let slab = Mesh::from_world(
            &[(-6., -6.), (6., -6.), (6., -5.), (-6., -5.)]
                .map(|(x, y)| far + DVec3::new(x, y, 2.)),
            vec![[0, 1, 2], [0, 2, 3]],
        );
        // Crosses the slab above it, so two see-through layers blend.
        let veil = Mesh::from_world(
            &[(-4., -7.), (-3., -7.), (-3., 3.), (-4., 3.)]
                .map(|(x, y)| far + DVec3::new(x, y, 2.5)),
            vec![[0, 1, 2], [0, 2, 3]],
        );
        let height = ColorBy::Height {
            ramp: Ramp::Viridis,
            range: None,
        };
        let ink = LineStyle::new([40, 40, 40], 1.);
        let axes = LineSet::axes(
            far + DVec3::new(-6., -6., 2.5),
            5.,
            [[200, 40, 40], [40, 160, 40], [40, 40, 200]],
        );
        let reaching = LineSet::bounding_box(Aabb {
            min: far + DVec3::new(-3., -3., -1.),
            max: far + DVec3::new(3., 3., 60.),
        });
        // CAD line work: a dashed spline with an arrow, an arc in world
        // widths and dashes with arrows at both ends, and a ring of two
        // chunks.
        let dashed = LineSet::from_polylines([Polyline::spline(
            &[(-5., 5.), (-2., 3.), (1., 5.5), (5., 3.)].map(|(x, y)| far + DVec3::new(x, y, 2.2)),
            0.01,
        )
        .id(41)]);
        let dashed_style = LineStyle::new([200, 90, 30], 3.)
            .dashes(Dashes::new(&[8., 4., 2., 4.], LineUnit::Pixels))
            .arrows(false, true);
        let world = LineSet::from_polylines([Polyline::arc(
            far + DVec3::new(0., 0., 1.8),
            far + DVec3::new(4., 0., 1.8),
            DVec3::Z,
            2.4,
            0.01,
        )]);
        let mut world_style = LineStyle::new([30, 140, 90], 0.12)
            .unit(LineUnit::World)
            .dashes(Dashes::new(&[0.7, 0.3], LineUnit::World))
            .arrows(true, true);
        world_style.arrows.length = 0.6;
        let ring = Polyline::new(
            (0..CHUNK_SEGMENTS + 500)
                .map(|at| {
                    let turn = at as f64 / (CHUNK_SEGMENTS + 500) as f64 * std::f64::consts::TAU;
                    far + DVec3::new(turn.cos() * 5.5, turn.sin() * 5.5, 3.)
                })
                .collect::<Vec<_>>(),
        )
        .closed();
        let dense = LineSet::from_polylines([ring.id(9)]);
        let mut scene = Scene::new()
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
            .with(Layer::points(
                "sheet",
                PointCloud::from_world(&sheet),
                PointStyle {
                    color: ColorBy::Height {
                        ramp: Ramp::custom([(0., [20, 60, 160]), (1., [240, 200, 40])]),
                        range: None,
                    },
                    size: 2.,
                },
            ))
            .with(
                Layer::mesh(
                    "slab",
                    slab,
                    MeshStyle::new(ColorBy::Uniform([180, 120, 60]), Shading::Flat),
                )
                .opacity(0.6),
            )
            .with(
                Layer::mesh(
                    "veil",
                    veil,
                    MeshStyle::new(ColorBy::Uniform([40, 110, 200]), Shading::Flat),
                )
                .opacity(0.4),
            )
            .with(
                Layer::lines(
                    "grid",
                    LineSet::grid(far + DVec3::new(0., 0., -1.5), 7., 1.),
                    ink,
                )
                .reference(),
            )
            .with(Layer::lines("axes", axes, LineStyle { width: 2., ..ink }))
            .with(Layer::lines("box", reaching, LineStyle::new([90, 30, 120], 3.)).reference())
            .with(Layer::lines("dashed", dashed, dashed_style))
            .with(Layer::lines("world", world, world_style))
            .with(Layer::lines(
                "dense",
                dense,
                LineStyle::new([20, 120, 160], 2.),
            ));
        // A plane through the surface and a box keeping its outside, which
        // opens a hole in the terrain.
        scene.set_sections([
            Section::plane(far + DVec3::new(4.5, 0., 0.), -DVec3::X),
            Section::Box {
                center: far + DVec3::new(-4.5, -4.5, 0.),
                half: DVec3::new(1., 1., 5.),
                rotation: glam::DQuat::from_rotation_z(0.4),
                keep: Keep::Outside,
            },
        ]);
        // A hollow block cut by both sections, its caps holed and hatched.
        let shell = crate::solid::tests::shell(far + DVec3::new(1.5, -5.5, -1.), 4.);
        let style = SolidStyle::new(
            MeshStyle::new(ColorBy::Uniform([150, 150, 160]), Shading::Flat),
            CapStyle::new([200, 70, 60]).hatch(Hatch {
                color: [90, 20, 20],
                spacing: 0.3,
                angle: 0.7,
                width: 1.,
            }),
        );
        scene.push(Layer::solid(
            "shell",
            Solid::new(shell).expect("closed"),
            style,
        ));
        for cap in crate::solid::wanted(&scene, &|_| Vec::new()) {
            for layer in Cap::build(cap).layers {
                scene.push(layer);
            }
        }
        // Selected sheet points, surface triangles, a dashed stretch and the
        // whole axes, tinted and outlined.
        let mut selection = SelectionSet::new();
        selection.insert(LayerId(3), 20_000..40_000);
        selection.insert(LayerId(2), 0..600);
        selection.insert(LayerId(8), 0..40);
        selection.insert_layer(LayerId(6));
        scene.set_selection(selection);
        scene
    }

    /// Draws `scene` on both renderers and checks that the frames, the ids
    /// in a region and the picks at `probes` agree.
    fn agree(
        gpu: &mut WgpuRenderer,
        cpu: &mut SoftwareRenderer,
        list: Arc<DrawList>,
        probes: &[Vec2],
        case: &str,
    ) {
        let centre = SIZE as f32 / 2.;
        let settings = RenderSettings::new([240, 242, 245], Some(EyeDome::default()));
        let request = RenderRequest {
            pointer: Some(Vec2::splat(centre)),
            ..RenderRequest::new(list, settings)
        };
        let reference = cpu.render(&request, &Cancel::default()).expect("cpu frame");
        let drawn = gpu.render(&request, &Cancel::default()).expect("gpu frame");
        on_gpu(gpu, case);
        let pixels = reference.bgra.chunks(4).zip(drawn.bgra.chunks(4));
        let differ =
            |(a, b): (&[u8], &[u8])| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > CHANNEL);
        let share = pixels.filter(|pair| differ(*pair)).count() as f32 / (SIZE * SIZE) as f32;
        assert!(
            share < PIXELS,
            "{case}: {:.2}% of pixels differ",
            share * 100.
        );
        assert_eq!(drawn.stats.drawn, reference.stats.drawn, "{case}");
        let ids = [&reference, &drawn].map(|f| f.picks.ids([50, 60], [40, 30]));
        let same = ids[0].iter().flatten().zip(ids[1].iter().flatten());
        let differ = same.filter(|(a, b)| a != b).count();
        assert!(differ < 12, "{case}: {differ} region ids differ");
        let inside =
            |at: &&Vec2| at.cmpge(Vec2::ZERO).all() && at.cmplt(Vec2::splat(SIZE as f32)).all();
        for at in probes.iter().filter(inside) {
            let (x, y) = (at.x as i32, at.y as i32);
            let hits = [&reference, &drawn].map(|frame| frame.picks.pick(x, y, 2));
            let [Some(expected), Some(hit)] = hits else {
                panic!("{case} at {at}: {hits:?}");
            };
            assert_eq!(
                (hit.item, hit.index),
                (expected.item, expected.index),
                "{case} at {at}"
            );
            let off = (hit.depth - expected.depth).abs() / expected.depth.max(1.);
            assert!(off < 1e-3, "{case} at {at}: {hits:?}");
        }
    }

    /// Both projections, from two sides, fitted to `scene`.
    fn cameras(scene: &Scene) -> Vec<(String, Camera)> {
        let size = DVec2::splat(f64::from(SIZE));
        let bounds = scene.bounds();
        let views = [StandardView::Isometric.angles(), (0.6, 0.5)];
        [Projection::Perspective, Projection::Orthographic]
            .into_iter()
            .flat_map(|projection| views.map(move |view| (projection, view)))
            .map(|(projection, (heading, elevation))| {
                let mut camera = Camera {
                    projection,
                    ..Camera::default()
                };
                camera.set_axes(turntable(heading, elevation));
                camera.fit(bounds.center(), bounds.radius() * 0.6, size);
                (format!("{projection:?} {heading}"), camera)
            })
            .collect()
    }

    fn renderers() -> Option<(WgpuRenderer, SoftwareRenderer)> {
        match WgpuRenderer::new() {
            Ok(gpu) => {
                on_gpu(&gpu, "opened");
                Some((gpu, SoftwareRenderer::with_threads(2)))
            }
            // A GPU that is there but cannot build the viewport is a failure,
            // not a reason to skip.
            Err(reason @ (CpuReason::DeviceFailed | CpuReason::OutOfMemory)) => {
                panic!("{}", reason.describe())
            }
            Err(reason) => {
                let required = std::env::var_os("GRAPHITE_REQUIRE_GPU").is_some_and(|v| v == "1");
                assert!(!required, "GRAPHITE_REQUIRE_GPU=1: {}", reason.describe());
                println!("GPU skipped: {}", reason.describe());
                None
            }
        }
    }

    /// A device lost mid-test hands frames to the CPU, which would then be
    /// compared with itself.
    fn on_gpu(gpu: &WgpuRenderer, case: &str) {
        let backend = gpu.backend();
        assert!(
            matches!(backend, RenderBackend::Gpu { .. }),
            "{case}: drawn by {backend:?}, not the GPU"
        );
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn the_gpu_draws_what_the_cpu_draws() {
        let Some((mut gpu, mut cpu)) = renderers() else {
            return;
        };
        let size = DVec2::splat(f64::from(SIZE));
        for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
            let scene = Arc::new(scene(far));
            for (view, camera) in cameras(&scene) {
                let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                // The axis, the surface and the sheet are read on demand.
                let on_sheet = DVec3::new(-3.5, 4., (-7_f64).sin() * 0.3 - 0.8);
                let probes: Vec<Vec2> = [
                    DVec3::new(-3.5, -6., 2.5),
                    DVec3::new(-3.5, -5.5, 2.),
                    DVec3::new(3., -3., 0.),
                    on_sheet,
                ]
                .into_iter()
                .filter_map(|offset| camera.project(far + offset, size))
                .map(|at| Vec2::new(at.x as f32, at.y as f32))
                .chain([Vec2::splat(SIZE as f32 / 2.)])
                .collect();
                agree(
                    &mut gpu,
                    &mut cpu,
                    list,
                    &probes,
                    &format!("{view} far {far}"),
                );
            }
        }
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn both_renderers_antialias_and_light_as_asked() {
        use crate::render::{Antialias, CpuAntialias, Lighting, Supersample};
        let Some((mut gpu, mut cpu)) = renderers() else {
            return;
        };
        let corners = [[-1., -1.], [1., -0.6], [-0.3, 1.]].map(|[x, y]| glam::Vec3::new(x, y, 0.));
        let mesh = Mesh::new(corners.to_vec(), vec![[0, 1, 2]]);
        let style = MeshStyle::new(ColorBy::Uniform([200; 3]), Shading::Flat);
        let scene = Scene::new().with(Layer::mesh("triangle", mesh, style));
        let mut camera = Camera::default();
        camera.set_axes(turntable(0., std::f64::consts::FRAC_PI_2));
        camera.fit(DVec3::ZERO, 1.5, DVec2::splat(f64::from(SIZE)));
        let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
        // Facing the eye, the triangle keeps half its ambient and all its
        // headlight: 200 * 0.6.
        let lighting = Lighting {
            ambient: 0.2,
            headlight: 0.5,
        };
        for samples in [
            Supersample::Off,
            Supersample::X2,
            Supersample::X3,
            Supersample::X4,
        ] {
            let settings = RenderSettings {
                antialias: Antialias {
                    samples,
                    cpu: CpuAntialias::Always,
                },
                lighting,
                ..RenderSettings::new([255; 3], None)
            };
            let request = RenderRequest::new(list.clone(), settings);
            let frames = [&mut gpu as &mut dyn Renderer, &mut cpu].map(|renderer| {
                let frame = renderer.render(&request, &Cancel::default());
                (renderer.backend(), frame.expect("a frame"))
            });
            for (backend, frame) in &frames {
                let shades: std::collections::HashSet<u8> =
                    frame.bgra.chunks(4).map(|pixel| pixel[0]).collect();
                let case = format!("{backend:?}, {samples:?}");
                assert!(shades.contains(&120), "{case}: {shades:?}");
                assert_eq!(shades.len() > 2, samples != Supersample::Off, "{case}");
                assert_eq!(frame.stats.samples, samples.side(), "{case}");
            }
            let [(_, drawn), (_, reference)] = &frames;
            let pixels = reference.bgra.chunks(4).zip(drawn.bgra.chunks(4));
            let differ =
                pixels.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > CHANNEL));
            let share = differ.count() as f32 / (SIZE * SIZE) as f32;
            assert!(
                share < PIXELS,
                "{samples:?}: {:.2}% of pixels differ",
                share * 100.
            );
        }
        on_gpu(&gpu, "antialiased");
    }

    /// A swirl of glyphs on a tilted lattice, with a value for a ramp.
    fn swirl(far: DVec3) -> GlyphSet {
        let (mut at, mut vectors, mut values) = (Vec::new(), Vec::new(), Vec::new());
        for x in -6..=6 {
            for y in -6..=6 {
                let (fx, fy) = (f64::from(x), f64::from(y));
                at.push(far + DVec3::new(fx, fy, fx * 0.2 + fy * 0.1));
                let turn = glam::Vec3::new(-fy as f32, fx as f32, 0.6) * 0.15;
                vectors.push(turn);
                values.push((x * y) as f32);
            }
        }
        GlyphSet::from_world(&at, vectors).with_scalar("value", values)
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn glyphs_draw_alike_on_both_renderers() {
        use crate::glyph::{GlyphShape, GlyphStyle};
        let Some((mut gpu, mut cpu)) = renderers() else {
            return;
        };
        let size = DVec2::splat(f64::from(SIZE));
        let field = ColorBy::Attribute {
            name: "value".into(),
            ramp: Ramp::Turbo,
            range: None,
        };
        let magnitude = ColorBy::Magnitude {
            ramp: Ramp::Viridis,
            range: None,
        };
        let height = ColorBy::Height {
            ramp: Ramp::Terrain,
            range: None,
        };
        // Shape, colour, size and unit, spacing: thinned when non-zero.
        let rows = [
            (
                GlyphShape::Arrow,
                magnitude.clone(),
                (12., LineUnit::Pixels),
                0.,
            ),
            (
                GlyphShape::Arrow,
                field.clone(),
                (0.35, LineUnit::World),
                30.,
            ),
            (GlyphShape::Cone, height.clone(), (0.4, LineUnit::World), 0.),
            (
                GlyphShape::Cone,
                magnitude.clone(),
                (14., LineUnit::Pixels),
                30.,
            ),
            (
                GlyphShape::LineArrow,
                ColorBy::Uniform([30, 60, 200]),
                (10., LineUnit::Pixels),
                0.,
            ),
            (GlyphShape::LineArrow, field, (0.3, LineUnit::World), 30.),
            (GlyphShape::Sphere, magnitude, (0.5, LineUnit::World), 0.),
            (GlyphShape::Sphere, height, (12., LineUnit::Pixels), 30.),
        ];
        for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
            let glyphs = swirl(far);
            for (shape, color, (width, unit), spacing) in rows.clone() {
                let length = if unit == LineUnit::World { 1. } else { 20. };
                let style = GlyphStyle::new(shape, color)
                    .size(width, unit)
                    .length(length * 1.2, 0., length)
                    .spacing(spacing);
                let mut scene = Scene::new().with(Layer::glyphs("swirl", glyphs.clone(), style));
                scene.set_sections([Section::plane(far + DVec3::new(4.5, 0., 0.), -DVec3::X)]);
                for (view, camera) in cameras(&scene) {
                    let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                    let planned = list.stats.glyphs.planned;
                    let case = format!("{shape:?} {unit:?} {spacing} {view} far {far}");
                    assert_eq!(planned < glyphs.len(), spacing > 0., "{case}: {planned}");
                    let probes: Vec<Vec2> = [DVec3::new(-2., 1., -0.3), DVec3::new(1., -3., -0.1)]
                        .into_iter()
                        .filter_map(|offset| camera.project(far + offset, size))
                        .map(|at| Vec2::new(at.x as f32, at.y as f32))
                        .collect();
                    let probes = if spacing > 0. { Vec::new() } else { probes };
                    agree(&mut gpu, &mut cpu, list, &probes, &case);
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn surfaces_draw_alike_on_both_renderers() {
        use crate::scene::{CHUNK_TRIANGLES, Edges, Instance, Shading};
        use glam::DAffine3;
        let Some((mut gpu, mut cpu)) = renderers() else {
            return;
        };
        let size = DVec2::splat(f64::from(SIZE));
        let side = 200;
        let heights: Vec<f32> = (0..side * side)
            .map(|at| ((at % side) as f32 * 0.11).sin() * ((at / side) as f32 * 0.07).cos())
            .collect();
        let height = ColorBy::Height {
            ramp: Ramp::Terrain,
            range: None,
        };
        let gray = ColorBy::Uniform([170, 170, 180]);
        // Shading, edges, instances and whether the block is split at its
        // creases.
        let rows = [
            (Shading::Flat, Edges::None, 0, false),
            (Shading::Smooth, Edges::Feature, 0, true),
            (Shading::Smooth, Edges::Boundary, 3, false),
            (Shading::Unlit, Edges::All, 0, false),
            (Shading::Flat, Edges::Feature, 3, true),
        ];
        for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
            let terrain = Mesh::grid(far, DVec2::splat(0.05), [side, side], &heights);
            assert!(terrain.len() > CHUNK_TRIANGLES && terrain.chunk_count() == 2);
            for (shading, edges, copies, creased) in rows {
                let block = crate::scene::tests::block().with_origin(far + DVec3::new(4., 4., 1.));
                let block = if creased {
                    block.with_crease(0.5)
                } else {
                    block
                };
                let style = MeshStyle::new(gray.clone(), shading).edges(edges, [30, 30, 90], 1.5);
                let mut solid = Layer::mesh("block", block, style);
                if copies > 0 {
                    // Turned about the block's own axis, and spread along X.
                    let centre = far + DVec3::new(4.5, 4.5, 1.5);
                    let copy = |at: usize| {
                        let shift = DVec3::new(at as f64 * 1.6 - 2., 0., 0.);
                        let place = DAffine3::from_translation(centre + shift)
                            * DAffine3::from_rotation_z(at as f64 * 0.4)
                            * DAffine3::from_translation(-centre);
                        Instance::new(place, at as u64)
                    };
                    solid = solid.instances((0..copies).map(copy).collect::<Vec<_>>());
                }
                // A wireframe of the terrain would be all lines at this size.
                let ground = if edges == Edges::All {
                    Edges::Boundary
                } else {
                    edges
                };
                let mesh = MeshStyle::new(height.clone(), shading).edges(ground, [20, 20, 20], 1.);
                let scene = Scene::new()
                    .with(Layer::mesh("terrain", terrain.clone(), mesh))
                    .with(solid);
                for (view, camera) in cameras(&scene) {
                    let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                    let case = format!("{shading:?} {edges:?} {copies} {creased} {view} far {far}");
                    let on_ground = f64::from(heights[60 + 120 * side]);
                    let probes: Vec<Vec2> =
                        [DVec3::new(3., 6., on_ground), DVec3::new(4.1, 4.5, 2.)]
                            .into_iter()
                            .filter_map(|offset| camera.project(far + offset, size))
                            .map(|at| Vec2::new(at.x as f32, at.y as f32))
                            .collect();
                    agree(&mut gpu, &mut cpu, list, &probes, &case);
                }
            }
        }
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn dynamic_layers_rewrite_their_buffers_in_place() {
        let Some((mut gpu, _)) = renderers() else {
            return;
        };
        let settings = RenderSettings::new([255; 3], None);
        let mut kept = Vec::new();
        // Points a side each frame, and whether the slots' buffers are the
        // last frame's.
        for (frame, (points, same)) in [(70, false), (70, true), (70, true), (80, false)]
            .into_iter()
            .enumerate()
        {
            let cloud = crate::plan::tests::lattice(points, DVec3::splat(frame as f64));
            let layer = Layer::points("live", cloud, PointStyle::default()).dynamic(true);
            let scene = Scene::new().with(layer);
            let camera = cameras(&scene).remove(0).1;
            let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
            let request = RenderRequest::new(list, settings);
            gpu.render(&request, &Cancel::default()).expect("gpu frame");
            on_gpu(&gpu, &format!("frame {frame}"));
            let buffers = slot_buffers();
            assert!(!buffers.is_empty(), "frame {frame}");
            assert_eq!(buffers == kept, same, "frame {frame}");
            kept = buffers;
        }
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn textures_terrain_and_levels_draw_alike_on_both_renderers() {
        use crate::scene::Shading;
        use crate::terrain::{HeightGrid, HeightStyle};
        use crate::texture::{Drape, Texture, TextureSlot};
        let Some((mut gpu, mut cpu)) = renderers() else {
            return;
        };
        let side = 300;
        let heights: Vec<f32> = (0..side * side)
            .map(|at| ((at % side) as f32 * 0.05).sin() * ((at / side) as f32 * 0.04).cos() * 2.)
            .collect();
        let checker: Vec<[u8; 4]> = (0..64 * 64)
            .map(|i| match (i % 64 / 8 + i / 64 / 8) % 2 {
                0 => [230, 80, 40, 255],
                _ => [40, 90, 200, 160],
            })
            .collect();
        let tiles = TextureSlot::new(Texture::rgba(64, 64, checker))
            .place(glam::Vec2::splat(3.), glam::Vec2::ZERO);
        let field: Vec<f32> = (0..32 * 32).map(|i| ((i % 32) * (i / 32)) as f32).collect();
        let values = TextureSlot::new(Texture::float(32, 32, field))
            .ramp(Ramp::Viridis, None)
            .opacity(0.7);
        let height = ColorBy::Height {
            ramp: Ramp::Terrain,
            range: None,
        };
        // Colour, a drape of values over the terrain, exaggeration, and a
        // block drawn at its coarser level.
        let rows = [
            (ColorBy::Texture([tiles.clone()].into()), false, 1., false),
            (height.clone(), true, 2., true),
            (
                ColorBy::Texture([tiles, values.clone()].into()),
                true,
                1.,
                true,
            ),
        ];
        for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
            let grid = HeightGrid::new(far, DVec2::splat(0.05), [side, side], heights.clone());
            grid.prepare();
            for (color, draped, lift, coarse) in rows.clone() {
                let style = HeightStyle::new(color.clone()).exaggeration(lift);
                let block = crate::scene::tests::block().with_origin(far + DVec3::new(6., 6., 3.));
                let block = if coarse {
                    let fine = Mesh::grid(far, DVec2::splat(1.), [3, 3], &[0.; 9]);
                    block.clone().with_lods([(fine, 1e-6)])
                } else {
                    block
                };
                let mut scene = Scene::new()
                    .with(Layer::height_grid("terrain", grid.clone(), style))
                    .with(Layer::mesh(
                        "block",
                        block,
                        MeshStyle::new(color, Shading::Flat),
                    ));
                if draped {
                    let ids = [LayerId(0), LayerId(1)];
                    let span = DVec2::splat(15.);
                    scene.set_drapes([Drape::over(
                        values.clone(),
                        far.truncate(),
                        far.truncate() + span,
                        ids,
                    )]);
                }
                let mut coarsest = 0;
                for (view, camera) in cameras(&scene) {
                    let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                    let levels = list.items.iter().filter_map(|i| i.node).map(|n| n.0 >> 32);
                    coarsest = coarsest.max(levels.max().unwrap_or(0));
                    let block = list.items.iter().filter(|item| item.layer == 1);
                    assert!(
                        block.clone().all(|item| (item.lod > 0) == coarse),
                        "the block's level"
                    );
                    let case = format!("{draped} {lift} {coarse} {view} far {far}");
                    // Exaggerated about world zero, not the grid's origin.
                    let ground = (far.z + f64::from(heights[150 + 150 * side])) * lift;
                    let size = DVec2::splat(f64::from(SIZE));
                    let probes: Vec<Vec2> = camera
                        .project(DVec3::new(far.x + 7.5, far.y + 7.5, ground), size)
                        .map(|at| Vec2::new(at.x as f32, at.y as f32))
                        .into_iter()
                        .collect();
                    agree(&mut gpu, &mut cpu, list, &probes, &case);
                }
                assert!(coarsest > 0, "terrain tiles coarsen");
            }
        }
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn streamed_nodes_draw_alike_on_both_renderers() {
        use crate::plan::{NodeKey, NodeLookup, Planner};
        use crate::source::{GeometrySource, MemorySource, NodeId, Refine, SourceNode};
        use graphite_ui_view::{Budgets, Capabilities, PlanMode};
        /// Every node of `source` loaded and listed, as a cache would hold them.
        struct Loaded(MemorySource, Vec<(NodeId, Vec<SourceNode>)>);
        impl NodeLookup for Loaded {
            fn node(&self, key: &NodeKey) -> Option<crate::source::Geometry> {
                self.0.geometry(key.node)
            }
            fn children(&self, key: &NodeKey) -> Option<Arc<[SourceNode]>> {
                let (_, children) = self.1.iter().find(|(id, _)| *id == key.node)?;
                Some(children.as_slice().into())
            }
        }
        let Some((mut gpu, mut cpu)) = renderers() else {
            return;
        };
        for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
            let base = scene(far);
            let geometry = |name: &str| {
                let at = base.find(name).expect(name);
                base.layers()[at].geometry().expect("in memory")
            };
            // A surface at the root, refined by adding points and lines.
            let mut source = MemorySource::new(geometry("surface"));
            let mut root = source.root();
            (root.error, root.refine) = (1e3, Refine::Add);
            source.set_root(root);
            let children: Vec<SourceNode> = ["terrain", "axes"]
                .map(|at| source.add(NodeId(0), 0., Refine::Add, geometry(at)))
                .map(|id| SourceNode { id, ..root })
                .to_vec();
            let scene = Scene::new().with(Layer::source(
                "tree",
                Arc::new(source.clone()),
                Default::default(),
            ));
            let tree = Loaded(source, vec![(NodeId(0), children)]);
            for (view, camera) in cameras(&scene) {
                let budgets = Budgets {
                    draw_units: f64::INFINITY,
                    upload_bytes: usize::MAX,
                    loads: 8,
                };
                let plan = crate::plan::PlanView::new(camera, SIZE, SIZE, 1.);
                let caps = Capabilities::default();
                let list =
                    Planner::default().plan(&scene, plan, &budgets, &caps, PlanMode::Rested, &tree);
                let nodes: std::collections::BTreeSet<_> =
                    list.items.iter().filter_map(|i| i.node).collect();
                assert_eq!(nodes.len(), 3, "{view}: every node is drawn");
                let centre = [Vec2::splat(SIZE as f32 / 2.)];
                agree(
                    &mut gpu,
                    &mut cpu,
                    Arc::new(list),
                    &centre,
                    &format!("{view} far {far}"),
                );
            }
        }
    }

    /// A ball of distances in a 40-point cube with a no-data notch for each
    /// of `types`, beside a slab that ends the march.
    fn volume_scene(far: DVec3, style: crate::volume::VolumeStyle, types: &[&str]) -> Scene {
        use crate::volume::{Volume, VolumeData};
        let n = 40;
        let values: Vec<Option<f32>> = (0..n * n * n)
            .map(|i| {
                let p = glam::Vec3::new((i % n) as f32, (i / n % n) as f32, (i / n / n) as f32);
                (p.x <= 30. || p.y <= 30.).then(|| p.distance(glam::Vec3::splat(19.5)))
            })
            .collect();
        let slab = Mesh::grid(
            far + DVec3::new(2., -2., 6.),
            DVec2::splat(0.5),
            [12, 12],
            &[0.; 144],
        );
        let mut scene = Scene::new().with(Layer::mesh("slab", slab, MeshStyle::default()));
        // Each in its own type, with its own no-data value, each further one
        // overlapping the one before on screen.
        for (at, kind) in types.iter().enumerate() {
            let (data, no_data) = match *kind {
                "u8" => (
                    VolumeData::U8(
                        values
                            .iter()
                            .map(|v| v.map_or(255, |v| (v * 7.) as u8))
                            .collect(),
                    ),
                    255.,
                ),
                "u16" => (
                    VolumeData::U16(
                        values
                            .iter()
                            .map(|v| v.map_or(9, |v| (v * 1e3) as u16 + 10))
                            .collect(),
                    ),
                    9.,
                ),
                _ => (
                    VolumeData::F32(values.iter().map(|v| v.unwrap_or(-1.)).collect()),
                    -1.,
                ),
            };
            let shift = DVec3::new(3., 2., -4.) * at as f64;
            let volume = Volume::new([n; 3], glam::Vec3::splat(0.25), data)
                .with_origin(far + shift)
                .with_no_data(no_data);
            scene = scene.with(Layer::volume(kind, volume, style.clone()));
        }
        scene
    }

    #[test]
    #[ignore = "needs a hardware GPU adapter; run with --ignored"]
    fn volumes_draw_alike_on_both_renderers() {
        use crate::volume::{Slice, TransferFunction, VolumeStyle};
        let Some((mut gpu, mut cpu)) = renderers() else {
            return;
        };
        let size = DVec2::splat(f64::from(SIZE));
        let marched = TransferFunction::new(Ramp::Turbo, [(0., 0.9), (0.3, 0.4), (0.45, 0.)]);
        for far in [DVec3::ZERO, DVec3::new(500_000., 6_400_000., 100.)] {
            let slices = vec![
                Slice::axis(2, far.z + 4.),
                Slice::new(far + DVec3::splat(5.), DVec3::new(1., 1., 0.3)),
            ];
            let rows = [
                (
                    "slices",
                    VolumeStyle::Slices {
                        slices,
                        ramp: Ramp::Viridis,
                        range: None,
                    },
                ),
                ("march", VolumeStyle::RayMarch(marched.clone())),
            ];
            // A fifth march is past the shading pass's bindings.
            let style = VolumeStyle::RayMarch(marched.clone());
            let five = volume_scene(far, style, &["u8"; 5]);
            let list = crate::plan::rested(&five, cameras(&five)[0].1, (SIZE, SIZE));
            let settings = RenderSettings::new([240, 242, 245], None);
            let frame = gpu.render(&RenderRequest::new(list, settings), &Cancel::default());
            let quality = frame.expect("gpu frame").quality;
            on_gpu(&gpu, "five marches");
            let reduced = (quality.0.iter())
                .filter(|d| d.what == Degraded::Reduced && d.cause == Cause::GpuLimit);
            assert_eq!(reduced.count(), 1, "far {far}");
            // Several volumes are marched together; their slices would meet.
            let types: [&[&str]; 4] = [&["f32"], &["u8"], &["u16"], &["u16", "f32", "u8"]];
            let cases = rows.iter().flat_map(|row| types.map(|t| (row, t)));
            for ((name, style), types) in
                cases.filter(|((name, _), t)| *name == "march" || t.len() == 1)
            {
                let scene = volume_scene(far, style.clone(), types);
                for (view, camera) in cameras(&scene) {
                    let list = crate::plan::rested(&scene, camera, (SIZE, SIZE));
                    let probe = camera.project(far + DVec3::new(5., 3., 4.), size);
                    let probes: Vec<Vec2> = probe
                        .filter(|_| *name == "slices")
                        .map(|at| Vec2::new(at.x as f32, at.y as f32))
                        .into_iter()
                        .collect();
                    agree(
                        &mut gpu,
                        &mut cpu,
                        list,
                        &probes,
                        &format!("{name} {types:?} {view} far {far}"),
                    );
                }
            }
        }
    }
}
