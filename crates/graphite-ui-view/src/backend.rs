//! Which backend draws a view, and why a view draws on the CPU.
use std::fmt;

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

/// Why a view draws on the CPU.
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
    /// Chosen by the application or the environment.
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
