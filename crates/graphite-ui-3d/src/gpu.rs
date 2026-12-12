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
use crate::render::{Cancel, Frame, Pending, Picks, RenderRequest, Renderer};
use crate::scene::Rgb;
use crate::section::MAX_PLANES;
use crate::software::{Bgr, SoftwareRenderer};
use graphite_ui_view::{CpuReason, GpuContext, GpuPreference, RenderBackend};
use std::borrow::Cow;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
mod draws;
mod frames;
mod picks;
mod pipelines;
#[cfg(test)]
mod tests;
mod uploads;
pub(crate) use self::draws::evict;
use self::draws::*;
use self::frames::*;
use self::picks::*;
use self::pipelines::*;
use self::uploads::*;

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
