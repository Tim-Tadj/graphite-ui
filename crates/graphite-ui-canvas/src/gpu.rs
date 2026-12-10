//! `VelloGpu`: vello on the process's shared wgpu device, read back through
//! its staging pool. It opens the device on its first tile, off the UI
//! thread, and draws through `VelloCpu` whenever the GPU cannot.
use crate::bitmap::CanvasImage;
use crate::raster::{RasterJob, Rasterizer, TilePixels, VelloCpu};
use crate::render::{Brush, Color, Fonts, Target, Translate};
use crate::text::{SystemText, TextEngine};
use graphite_ui_view::{
    Cancel, Capabilities, CpuReason, GpuContext, GpuFault, GpuPreference, RenderBackend, Support,
};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use vello::kurbo::{self, Affine, BezPath, Rect};
use vello::peniko::{BlendMode, Fill, FontData, ImageBrush, ImageQuality, ImageSampler};
use vello::{AaConfig, AaSupport, Glyph, RenderParams, Renderer, RendererOptions, Scene};

/// Set to `gpu` or `cpu` to force the canvas's rasteriser; `gpu` also
/// accepts a software adapter.
pub const RASTERIZER_VAR: &str = "GRAPHITE_CANVAS_RASTERIZER";

/// How long a tile may wait for the GPU before the device counts as lost.
const READBACK_LIMIT: Duration = Duration::from_secs(5);

enum State {
    Undecided,
    /// One tile opens the device; the others draw on the CPU meanwhile.
    Opening,
    Ready(Arc<GpuContext>, Box<Renderer>, Option<Surface>),
    Cpu(CpuReason),
}

/// The storage texture tiles are drawn into, kept while tiles keep its size.
struct Surface {
    size: (u32, u32),
    texture: vello::wgpu::Texture,
    view: vello::wgpu::TextureView,
}

/// vello on the GPU through compute shaders, at parity with [`VelloCpu`]
/// (the golden table renders through both). Without a compute-capable
/// adapter, or after device loss, it draws through `VelloCpu` and says why
/// through [`Rasterizer::backend`].
pub struct VelloGpu {
    preference: GpuPreference,
    text: Arc<dyn TextEngine>,
    fonts: Fonts,
    cpu: VelloCpu,
    state: Mutex<State>,
    /// Scenes keep their buffers between frames: growing them anew each
    /// frame costs more than encoding a large view.
    scenes: Mutex<Vec<Scene>>,
}

impl Default for VelloGpu {
    fn default() -> Self {
        Self::new(
            GpuPreference::from_env(RASTERIZER_VAR),
            Arc::new(SystemText::new()),
        )
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl VelloGpu {
    pub fn new(preference: GpuPreference, text: Arc<dyn TextEngine>) -> Self {
        Self {
            preference,
            fonts: Fonts::default(),
            cpu: VelloCpu::new(text.clone()),
            text,
            state: Mutex::new(State::Undecided),
            scenes: Mutex::default(),
        }
    }

    /// Opens the device and compiles vello's shaders now rather than on
    /// the first tile.
    pub fn open(&self) -> RenderBackend {
        drop(self.ready());
        self.backend()
    }

    fn ready(&self) -> MutexGuard<'_, State> {
        let mut state = lock(&self.state);
        if let State::Ready(gpu, ..) = &*state
            && let Some(reason) = gpu.failure()
        {
            *state = fallen(reason);
        }
        if !matches!(*state, State::Undecided) {
            return state;
        }
        *state = State::Opening;
        drop(state);
        let opened = open(self.preference);
        let mut state = lock(&self.state);
        *state = match opened {
            Ok((gpu, renderer)) => State::Ready(gpu, Box::new(renderer), None),
            Err(reason) => fallen(reason),
        };
        state
    }
}

fn fallen(reason: CpuReason) -> State {
    let level = if reason == CpuReason::Forced {
        log::Level::Info
    } else {
        log::Level::Warn
    };
    log::log!(level, "canvas rasterises on the CPU: {}", reason.describe());
    State::Cpu(reason)
}

fn open(preference: GpuPreference) -> Result<(Arc<GpuContext>, Renderer), CpuReason> {
    let gpu = GpuContext::shared(preference)?;
    if !gpu
        .downlevel
        .contains(vello::wgpu::DownlevelFlags::COMPUTE_SHADERS)
    {
        return Err(CpuReason::DeviceFailed);
    }
    let options = RendererOptions {
        antialiasing_support: AaSupport::area_only(),
        num_init_threads: NonZeroUsize::new(1),
        ..RendererOptions::default()
    };
    let renderer = Renderer::new(&gpu.device, options).map_err(|error| {
        log::warn!("vello: {error}");
        CpuReason::DeviceFailed
    })?;
    Ok((gpu, renderer))
}

impl Rasterizer for VelloGpu {
    fn name(&self) -> &str {
        "vello_gpu"
    }
    fn capabilities(&self) -> Capabilities {
        self.cpu.capabilities().with("compute", Support::Full)
    }
    fn backend(&self) -> RenderBackend {
        match &*lock(&self.state) {
            State::Undecided | State::Opening => RenderBackend::Undecided,
            State::Ready(gpu, ..) => gpu.backend().clone(),
            State::Cpu(reason) => RenderBackend::Cpu(*reason),
        }
    }

    fn rasterize(&self, job: &RasterJob, cancel: &Cancel) -> Option<TilePixels> {
        if !matches!(*self.ready(), State::Ready(..)) {
            return self.cpu.rasterize(job, cancel);
        }
        // Encoding runs on the calling thread, outside the lock, so tiles
        // encode in parallel and only take turns on the queue.
        let translate = Translate {
            job,
            text: &*self.text,
            fonts: &self.fonts,
        };
        let size = Rect::new(0., 0., f64::from(job.width), f64::from(job.height));
        let mut target = SceneTarget::new(size, &self.scenes);
        if !translate.layers(&mut target, || cancel.is_cancelled()) {
            return None;
        }
        let mut state = self.ready();
        let State::Ready(gpu, renderer, surface) = &mut *state else {
            drop(state);
            return self.cpu.rasterize(job, cancel);
        };
        let gpu = gpu.clone();
        // Only the render and the copy take turns; the readback waits
        // outside the lock, so the next tile renders while this one maps.
        let read = submit(&gpu, renderer, surface, &target.scene, job);
        drop(state);
        match read.and_then(|read| read.collect(&gpu)) {
            Ok(pixels) => Some(pixels),
            Err(fault) => {
                let reason = gpu.fail(fault).unwrap_or(CpuReason::DeviceFailed);
                let mut state = lock(&self.state);
                if matches!(*state, State::Ready(..)) {
                    *state = fallen(reason);
                }
                drop(state);
                self.cpu.rasterize(job, cancel)
            }
        }
    }
}

/// A tile copied to a staging buffer whose mapping was requested.
struct Readback {
    staging: vello::wgpu::Buffer,
    submission: vello::wgpu::SubmissionIndex,
    mapping: graphite_ui_view::Mapping,
    row: u32,
    width: u32,
    height: u32,
}

/// Renders `scene` to a storage texture and queues its copy for readback.
fn submit(
    gpu: &GpuContext,
    renderer: &mut Renderer,
    surface: &mut Option<Surface>,
    scene: &Scene,
    job: &RasterJob,
) -> Result<Readback, GpuFault> {
    let (width, height) = (job.width, job.height);
    let surface = match surface {
        Some(kept) if kept.size == (width, height) => kept,
        _ => surface.insert(make_surface(gpu, width, height)),
    };
    let params = RenderParams {
        base_color: vello::peniko::Color::TRANSPARENT,
        width,
        height,
        antialiasing_method: AaConfig::Area,
    };
    renderer
        .render_to_texture(&gpu.device, &gpu.queue, scene, &surface.view, &params)
        .map_err(|error| {
            log::warn!("vello: {error}");
            GpuFault::Unmapped
        })?;
    let row = (width * 4).next_multiple_of(vello::wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = gpu.staging(u64::from(row) * u64::from(height));
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        surface.texture.as_image_copy(),
        vello::wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout: vello::wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        vello::wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    // The queue orders the next tile's render into the same texture after
    // this copy.
    let submission = gpu.queue.submit([encoder.finish()]);
    let mapping = gpu.request_map(&staging, None);
    Ok(Readback {
        staging,
        submission,
        mapping,
        row,
        width,
        height,
    })
}

impl Readback {
    /// Waits for the copy and returns its pixels as BGRA.
    fn collect(self, gpu: &GpuContext) -> Result<TilePixels, GpuFault> {
        let Self {
            staging,
            submission,
            mapping,
            row,
            width,
            height,
        } = self;
        gpu.await_map(submission, &mapping, READBACK_LIMIT)?;
        let mut bgra = Vec::with_capacity((width * height * 4) as usize);
        {
            let mapped = staging
                .slice(..)
                .get_mapped_range()
                .map_err(|_| GpuFault::Unmapped)?;
            for line in mapped.chunks_exact(row as usize) {
                bgra.extend_from_slice(&line[..(width * 4) as usize]);
            }
        }
        staging.unmap();
        gpu.recycle_staging(staging);
        // vello stores straight alpha; GPUI images take it as BGRA. Clear
        // pixels keep no colour, as with `VelloCpu`.
        for pixel in bgra.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            if pixel[3] == 0 {
                pixel[..3].fill(0);
            }
        }
        Ok(TilePixels {
            width,
            height,
            bgra,
        })
    }
}

fn make_surface(gpu: &GpuContext, width: u32, height: u32) -> Surface {
    let texture = gpu.device.create_texture(&vello::wgpu::TextureDescriptor {
        label: Some("canvas tile"),
        size: vello::wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: vello::wgpu::TextureDimension::D2,
        format: vello::wgpu::TextureFormat::Rgba8Unorm,
        usage: vello::wgpu::TextureUsages::STORAGE_BINDING | vello::wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    Surface {
        size: (width, height),
        texture,
        view,
    }
}

struct SceneTarget<'a> {
    scene: Scene,
    size: Rect,
    pool: &'a Mutex<Vec<Scene>>,
}

impl<'a> SceneTarget<'a> {
    fn new(size: Rect, pool: &'a Mutex<Vec<Scene>>) -> Self {
        Self {
            scene: lock(pool).pop().unwrap_or_default(),
            size,
            pool,
        }
    }
}

impl Drop for SceneTarget<'_> {
    fn drop(&mut self) {
        let mut scene = std::mem::take(&mut self.scene);
        scene.reset();
        lock(self.pool).push(scene);
    }
}

impl Target for SceneTarget<'_> {
    fn split(&self) -> Option<Self> {
        Some(Self::new(self.size, self.pool))
    }
    fn merge(&mut self, part: Self) {
        self.scene.append(&part.scene, None);
    }
    fn image(&mut self, image: &CanvasImage, place: Affine, opacity: f32, nearest: bool) {
        let quality = if nearest {
            ImageQuality::Low
        } else {
            ImageQuality::Medium
        };
        let brush = ImageBrush {
            image: image.data(),
            sampler: ImageSampler::new()
                .with_quality(quality)
                .with_alpha(opacity),
        };
        self.scene.draw_image(&brush, place);
    }
    fn fill(&mut self, path: &BezPath, brush: &Brush, even_odd: bool) {
        let rule = if even_odd {
            Fill::EvenOdd
        } else {
            Fill::NonZero
        };
        match brush {
            Brush::Solid(color) => {
                self.scene.fill(rule, Affine::IDENTITY, *color, None, path);
            }
            Brush::Gradient(gradient, place) => {
                self.scene
                    .fill(rule, Affine::IDENTITY, gradient, Some(*place), path);
            }
        }
    }
    fn stroke(&mut self, path: &BezPath, style: &kurbo::Stroke, color: Color) {
        self.scene
            .stroke(style, Affine::IDENTITY, color, None, path);
    }
    fn shadow(&mut self, place: Affine, rect: Rect, radius: f64, std_dev: f64, color: Color) {
        self.scene
            .draw_blurred_rounded_rect(place, rect, color, radius, std_dev);
    }
    fn push(&mut self, clip: Option<&BezPath>, blend: BlendMode, opacity: f32) {
        match clip {
            Some(clip) => {
                self.scene
                    .push_layer(Fill::NonZero, blend, opacity, Affine::IDENTITY, clip)
            }
            None => {
                self.scene
                    .push_layer(Fill::NonZero, blend, opacity, Affine::IDENTITY, &self.size)
            }
        }
    }
    fn pop(&mut self) {
        self.scene.pop_layer();
    }
    fn glyphs(
        &mut self,
        font: &FontData,
        size: f32,
        place: Affine,
        color: Color,
        run: &[(u32, f32, f32)],
    ) {
        self.scene
            .draw_glyphs(font)
            .transform(place)
            .font_size(size)
            .hint(false)
            .brush(color)
            .draw(
                Fill::NonZero,
                run.iter().map(|&(id, x, y)| Glyph { id, x, y }),
            );
    }
}
