//! Which renderer draws a viewport: the GPU when a hardware adapter is
//! there, otherwise the CPU, and never the CPU without saying why.
use crate::gpu::WgpuRenderer;
use crate::render::{Cancel, Frame, Pending, Picks, RenderRequest, Renderer};
use std::fmt;

/// Set to `gpu` or `cpu` to force a backend; `gpu` also accepts a software
/// adapter.
pub const RENDERER_VAR: &str = "GRAPHITE_3D_RENDERER";

/// Adapters that rasterise on the CPU whatever type they report.
const SOFTWARE_ADAPTERS: [&str; 5] = [
    "basic render driver",
    "warp",
    "llvmpipe",
    "lavapipe",
    "swiftshader",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderBackend {
    /// `api` is the wgpu backend: DX12, Vulkan, Metal or GL.
    Gpu {
        adapter: String,
        api: String,
    },
    Cpu(CpuReason),
    /// A renderer the application supplied.
    Custom,
    /// The default renderer before its first frame, which is when it opens
    /// the GPU or falls back to the CPU.
    Undecided,
}

impl RenderBackend {
    pub fn is_cpu(&self) -> bool {
        matches!(self, Self::Cpu(_))
    }
}

impl fmt::Display for RenderBackend {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Gpu { adapter, api } => write!(f, "GPU: {adapter} ({api})"),
            Self::Cpu(reason) => write!(f, "CPU: {}", reason.describe()),
            Self::Custom => f.write_str("custom renderer"),
            Self::Undecided => f.write_str("renderer not chosen yet"),
        }
    }
}

/// Why a viewport draws on the CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CpuReason {
    NoAdapter,
    /// The only adapter is itself a CPU rasteriser, such as WARP or llvmpipe.
    SoftwareAdapter,
    DeviceFailed,
    /// The device was lost or stopped answering, and could not be opened
    /// again.
    DeviceLost,
    OutOfMemory,
    /// Chosen by the application or by `GRAPHITE_3D_RENDERER=cpu`.
    Forced,
}

impl CpuReason {
    pub fn describe(self) -> &'static str {
        match self {
            Self::NoAdapter => "no graphics adapter was found",
            Self::SoftwareAdapter => "the only graphics adapter is a software one",
            Self::DeviceFailed => "the graphics device could not be set up",
            Self::DeviceLost => "the graphics device was lost",
            Self::OutOfMemory => "the graphics device ran out of memory",
            Self::Forced => "CPU rendering was requested",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Preference {
    Auto,
    Gpu,
    Cpu,
}

impl Preference {
    fn parse(value: Option<&str>) -> Result<Self, String> {
        match value
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref()
        {
            None | Some("") => Ok(Self::Auto),
            Some("gpu") => Ok(Self::Gpu),
            Some("cpu") => Ok(Self::Cpu),
            Some(other) => Err(other.to_string()),
        }
    }

    pub(crate) fn from_env() -> Self {
        let value = std::env::var(RENDERER_VAR).ok();
        Self::parse(value.as_deref()).unwrap_or_else(|other| {
            log::warn!("{RENDERER_VAR}={other} is not gpu or cpu; choosing automatically");
            Self::Auto
        })
    }
}

/// Whether the adapter found, by name and type, may draw.
pub(crate) fn screen(
    preference: Preference,
    adapter: Option<(&str, wgpu::DeviceType)>,
) -> Result<(), CpuReason> {
    let (name, kind) = match (preference, adapter) {
        (Preference::Cpu, _) => return Err(CpuReason::Forced),
        (_, None) => return Err(CpuReason::NoAdapter),
        (_, Some(adapter)) => adapter,
    };
    let name = name.to_ascii_lowercase();
    let software = kind == wgpu::DeviceType::Cpu
        || SOFTWARE_ADAPTERS
            .iter()
            .any(|software| name.contains(software));
    match preference {
        Preference::Auto if software => Err(CpuReason::SoftwareAdapter),
        _ => Ok(()),
    }
}

/// Logs a move to the CPU: a choice is news, anything else is a warning.
pub(crate) fn report(reason: CpuReason) {
    let level = if reason == CpuReason::Forced {
        log::Level::Info
    } else {
        log::Level::Warn
    };
    log::log!(
        level,
        "3D viewport renders on the CPU: {}",
        reason.describe()
    );
}

/// The default renderer: it opens the GPU on its first frame, off the UI
/// thread; the [`WgpuRenderer`] then moves itself to the CPU if it must.
#[derive(Default)]
pub(crate) struct AutoRenderer(Option<WgpuRenderer>);

impl AutoRenderer {
    fn active(&mut self) -> &mut WgpuRenderer {
        self.0.get_or_insert_with(WgpuRenderer::auto)
    }
}

impl Renderer for AutoRenderer {
    fn render(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Frame> {
        self.active().render(request, cancel)
    }

    fn submit(&mut self, request: &RenderRequest, cancel: &Cancel) -> Option<Pending> {
        self.active().submit(request, cancel)
    }

    fn recycle(&mut self, picks: Box<dyn Picks>) {
        self.active().recycle(picks);
    }

    fn backend(&self) -> RenderBackend {
        self.0
            .as_ref()
            .map_or(RenderBackend::Undecided, WgpuRenderer::backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other};

    #[test]
    fn the_default_renderer_reports_what_it_has_chosen() {
        let cpu = |reason| AutoRenderer(Some(WgpuRenderer::cpu(Preference::Auto, reason)));
        for (renderer, expected) in [
            (AutoRenderer::default(), RenderBackend::Undecided),
            (
                cpu(CpuReason::NoAdapter),
                RenderBackend::Cpu(CpuReason::NoAdapter),
            ),
            (
                cpu(CpuReason::Forced),
                RenderBackend::Cpu(CpuReason::Forced),
            ),
        ] {
            assert_eq!(renderer.backend(), expected);
        }
    }

    #[test]
    fn the_environment_and_the_adapter_decide_the_backend() {
        use CpuReason::{Forced, NoAdapter, SoftwareAdapter};
        for (env, adapter, expected) in [
            (None, Some(("NVIDIA GeForce RTX 4070", DiscreteGpu)), Ok(())),
            (
                Some(""),
                Some(("Intel(R) UHD Graphics", IntegratedGpu)),
                Ok(()),
            ),
            (None, None, Err(NoAdapter)),
            (Some("gpu"), None, Err(NoAdapter)),
            (
                None,
                Some(("Microsoft Basic Render Driver", Cpu)),
                Err(SoftwareAdapter),
            ),
            (
                None,
                Some(("llvmpipe (LLVM 17.0.6, 256 bits)", Other)),
                Err(SoftwareAdapter),
            ),
            (None, Some(("lavapipe", Other)), Err(SoftwareAdapter)),
            (Some(" GPU "), Some(("llvmpipe", Cpu)), Ok(())),
            (
                Some("cpu"),
                Some(("NVIDIA GeForce RTX 4070", DiscreteGpu)),
                Err(Forced),
            ),
            (Some("vulkan"), Some(("WARP", Other)), Err(SoftwareAdapter)),
        ] {
            let preference = Preference::parse(env).unwrap_or(Preference::Auto);
            assert_eq!(screen(preference, adapter), expected, "{env:?} {adapter:?}");
        }
    }
}
