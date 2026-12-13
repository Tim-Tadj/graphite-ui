//! One wgpu device per process, shared by every view on it: the queue, a pool
//! of staging buffers with pipelined readback, the failure that ends the
//! device, and typed slots where each kind of view keeps its own pipelines.
use crate::backend::{CpuReason, RenderBackend};
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::time::{Duration, Instant};

/// Staging buffers kept per size between frames.
const POOL: usize = 3;

/// Adapters that rasterise on the CPU whatever type they report.
const SOFTWARE_ADAPTERS: [&str; 5] = [
    "basic render driver",
    "warp",
    "llvmpipe",
    "lavapipe",
    "swiftshader",
];

static SHARED: Mutex<Weak<GpuContext>> = Mutex::new(Weak::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the application or environment asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GpuPreference {
    /// A hardware adapter, else the CPU.
    #[default]
    Auto,
    /// Any adapter, a software one included.
    Gpu,
    Cpu,
}

impl GpuPreference {
    /// `gpu` or `cpu`, in any case; `Err` holds anything else.
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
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

    /// From the environment variable `name`, warning about a value it
    /// does not know.
    pub fn from_env(name: &str) -> Self {
        let value = std::env::var(name).ok();
        Self::parse(value.as_deref()).unwrap_or_else(|other| {
            log::warn!("{name}={other} is not gpu or cpu; choosing automatically");
            Self::Auto
        })
    }

    /// Whether the adapter found, by name and type, may draw.
    pub fn screen(self, adapter: Option<(&str, wgpu::DeviceType)>) -> Result<(), CpuReason> {
        let (name, kind) = match (self, adapter) {
            (Self::Cpu, _) => return Err(CpuReason::Forced),
            (_, None) => return Err(CpuReason::NoAdapter),
            (_, Some(adapter)) => adapter,
        };
        let name = name.to_ascii_lowercase();
        let software = kind == wgpu::DeviceType::Cpu
            || SOFTWARE_ADAPTERS
                .iter()
                .any(|software| name.contains(software));
        match self {
            Self::Auto if software => Err(CpuReason::SoftwareAdapter),
            _ => Ok(()),
        }
    }
}

/// Why a device stopped.
#[derive(Debug)]
pub enum GpuFault {
    Error(wgpu::Error),
    Lost(wgpu::DeviceLostReason, String),
    Wait(wgpu::PollError),
    /// A mapping that failed.
    Unmapped,
}

impl GpuFault {
    /// Why the CPU takes over; `None` when the device was let go on purpose.
    pub fn reason(&self) -> Option<CpuReason> {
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
fn record(failure: &Mutex<Option<CpuReason>>, fault: GpuFault) -> Option<CpuReason> {
    let reason = fault.reason()?;
    let mut failure = lock(failure);
    if failure.is_none() {
        log::warn!("GPU stopped: {fault:?}");
        *failure = Some(reason);
    }
    *failure
}

/// A readback whose mapping was requested with its submission.
pub struct Mapping(mpsc::Receiver<Option<Duration>>);

/// The device every view in the process shares. Open it with
/// [`GpuContext::shared`], or make one with [`GpuContext::open`] and hand it
/// to the views that should use it.
pub struct GpuContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub limits: wgpu::Limits,
    pub downlevel: wgpu::DownlevelFlags,
    adapter: (String, wgpu::DeviceType),
    backend: RenderBackend,
    failure: Arc<Mutex<Option<CpuReason>>>,
    staging: Mutex<Vec<wgpu::Buffer>>,
    /// When the queue last finished a timed submission.
    idle: Arc<Mutex<Instant>>,
    slots: Mutex<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>,
}

impl GpuContext {
    /// The process's device, opened unless a working one is held.
    pub fn shared(preference: GpuPreference) -> Result<Arc<Self>, CpuReason> {
        let mut slot = lock(&SHARED);
        if let Some(gpu) = slot.upgrade().filter(|gpu| gpu.failure().is_none()) {
            preference.screen(Some((gpu.adapter.0.as_str(), gpu.adapter.1)))?;
            return Ok(gpu);
        }
        let gpu = Arc::new(Self::open(preference)?);
        *slot = Arc::downgrade(&gpu);
        Ok(gpu)
    }

    /// The shared device if one is open, without opening one.
    pub fn current() -> Option<Arc<Self>> {
        SHARED.try_lock().ok()?.upgrade()
    }

    /// A new device on the preferred adapter, with that adapter's limits.
    pub fn open(preference: GpuPreference) -> Result<Self, CpuReason> {
        if preference == GpuPreference::Cpu {
            return Err(CpuReason::Forced);
        }
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .ok();
        let info = adapter.as_ref().map(wgpu::Adapter::get_info);
        preference.screen(
            info.as_ref()
                .map(|info| (info.name.as_str(), info.device_type)),
        )?;
        let (Some(adapter), Some(info)) = (adapter, info) else {
            return Err(CpuReason::NoAdapter);
        };
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("graphite-ui"),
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
            record(&lost, GpuFault::Lost(reason, message));
        });
        let failed = failure.clone();
        device.on_uncaptured_error(Arc::new(move |error| {
            record(&failed, GpuFault::Error(error));
        }));
        Ok(Self {
            device,
            queue,
            limits,
            downlevel: adapter.get_downlevel_capabilities().flags,
            backend: RenderBackend::Gpu {
                adapter: info.name.clone(),
                api: format!("{:?}", info.backend),
            },
            adapter: (info.name, info.device_type),
            failure,
            staging: Mutex::default(),
            idle: Arc::new(Mutex::new(Instant::now())),
            slots: Mutex::default(),
        })
    }

    pub fn backend(&self) -> &RenderBackend {
        &self.backend
    }

    /// Why the device stopped, once it has.
    pub fn failure(&self) -> Option<CpuReason> {
        *lock(&self.failure)
    }

    /// Records a fault; the first one ends the device.
    pub fn fail(&self, fault: GpuFault) -> Option<CpuReason> {
        record(&self.failure, fault)
    }

    /// What one kind of view keeps on this device, such as its pipelines,
    /// made by `make` the first time it is asked for.
    pub fn slot<T: Any + Send + Sync>(&self, make: impl FnOnce(&Self) -> T) -> Arc<T> {
        let found = lock(&self.slots).get(&TypeId::of::<T>()).cloned();
        let slot = found.unwrap_or_else(|| {
            let made: Arc<dyn Any + Send + Sync> = Arc::new(make(self));
            lock(&self.slots)
                .entry(TypeId::of::<T>())
                .or_insert(made)
                .clone()
        });
        slot.downcast()
            .unwrap_or_else(|_| unreachable!("slots are keyed by type"))
    }

    /// A buffer to copy a frame into and map, from the pool when one of
    /// this size is free.
    pub fn staging(&self, size: u64) -> wgpu::Buffer {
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

    /// Returns an unmapped staging buffer to the pool.
    pub fn recycle_staging(&self, buffer: wgpu::Buffer) {
        let mut pool = lock(&self.staging);
        if pool.len() < POOL {
            pool.push(buffer);
        }
    }

    /// Requests the mapping of `buffer` right after a submission. Given the
    /// time it was `submitted`, it measures the time the queue spent on the
    /// work, from then or from the end of the previous timed work, whichever
    /// is later.
    pub fn request_map(&self, buffer: &wgpu::Buffer, submitted: Option<Instant>) -> Mapping {
        let (sent, mapped) = mpsc::channel();
        let clock = submitted.map(|submitted| (self.idle.clone(), submitted));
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
        Mapping(mapped)
    }

    /// Waits at most `limit` for a requested mapping and returns the time
    /// the queue spent on its work.
    pub fn await_map(
        &self,
        submission: wgpu::SubmissionIndex,
        mapping: &Mapping,
        limit: Duration,
    ) -> Result<Duration, GpuFault> {
        let wait = wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(limit),
        };
        self.device.poll(wait).map_err(GpuFault::Wait)?;
        match mapping.0.recv_timeout(limit) {
            Ok(Some(busy)) => Ok(busy),
            Ok(None) => Err(GpuFault::Unmapped),
            Err(_) => Err(GpuFault::Wait(wgpu::PollError::Timeout)),
        }
    }
}

/// `open` with Vulkan as wgpu's only backend on Windows, then with every
/// backend if `opened` says that failed: DX12 compiles shaders with FXC for
/// tens of seconds (#83), Vulkan in one. For tests that open the GPU; an
/// explicit `WGPU_BACKEND` is kept.
///
/// # Safety
///
/// It sets the environment: no other thread may read or write it meanwhile.
#[cfg(feature = "test-support")]
pub unsafe fn vulkan_first<T>(open: impl Fn() -> T, opened: impl Fn(&T) -> bool) -> T {
    if !cfg!(windows) || std::env::var_os("WGPU_BACKEND").is_some() {
        return open();
    }
    // SAFETY: the caller keeps other threads off the environment.
    unsafe { std::env::set_var("WGPU_BACKEND", "vulkan") };
    let on_vulkan = open();
    // SAFETY: as above.
    unsafe { std::env::remove_var("WGPU_BACKEND") };
    if opened(&on_vulkan) {
        on_vulkan
    } else {
        open()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::DeviceType::{Cpu, DiscreteGpu, IntegratedGpu, Other};

    #[test]
    fn the_preference_and_the_adapter_decide_the_backend() {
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
            let preference = GpuPreference::parse(env).unwrap_or_default();
            assert_eq!(preference.screen(adapter), expected, "{env:?} {adapter:?}");
        }
    }

    #[test]
    fn faults_report_why_the_gpu_stopped() {
        let source = || -> wgpu::ErrorSource { Box::new(std::io::Error::other("test")) };
        let validation = wgpu::Error::Validation {
            source: source(),
            description: "bad".into(),
        };
        let internal = wgpu::Error::Internal {
            source: source(),
            description: String::new(),
        };
        use wgpu::DeviceLostReason::{Destroyed, Unknown};
        for (fault, expected) in [
            (
                GpuFault::Error(wgpu::Error::OutOfMemory { source: source() }),
                Some(CpuReason::OutOfMemory),
            ),
            (GpuFault::Error(validation), Some(CpuReason::DeviceFailed)),
            (GpuFault::Error(internal), Some(CpuReason::DeviceFailed)),
            (
                GpuFault::Lost(Unknown, String::new()),
                Some(CpuReason::DeviceLost),
            ),
            (GpuFault::Lost(Destroyed, String::new()), None),
            (
                GpuFault::Wait(wgpu::PollError::Timeout),
                Some(CpuReason::DeviceLost),
            ),
            (
                GpuFault::Wait(wgpu::PollError::WrongSubmissionIndex(2, 1)),
                Some(CpuReason::DeviceFailed),
            ),
            (GpuFault::Unmapped, Some(CpuReason::DeviceLost)),
        ] {
            assert_eq!(fault.reason(), expected, "{fault:?}");
        }
    }
}
