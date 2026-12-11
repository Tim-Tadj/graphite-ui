//! Which renderer draws a viewport: the GPU when a hardware adapter is
//! there, otherwise the CPU, and never the CPU without saying why.
use crate::gpu::WgpuRenderer;
use crate::render::{Cancel, Frame, Pending, Picks, RenderRequest, Renderer};
use graphite_ui_view::{CpuReason, GpuPreference, RenderBackend};

/// Set to `gpu` or `cpu` to force a backend; `gpu` also accepts a software
/// adapter.
pub const RENDERER_VAR: &str = "GRAPHITE_3D_RENDERER";

/// What `asked` comes to: `Auto` defers to [`RENDERER_VAR`].
pub(crate) fn preference(asked: GpuPreference) -> GpuPreference {
    match asked {
        GpuPreference::Auto => GpuPreference::from_env(RENDERER_VAR),
        forced => forced,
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
pub(crate) struct AutoRenderer(GpuPreference, Option<WgpuRenderer>);

impl AutoRenderer {
    pub(crate) fn new(preference: GpuPreference) -> Self {
        Self(preference, None)
    }

    fn active(&mut self) -> &mut WgpuRenderer {
        let preference = self.0;
        self.1.get_or_insert_with(|| WgpuRenderer::auto(preference))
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
        self.1
            .as_ref()
            .map_or(RenderBackend::Undecided, WgpuRenderer::backend)
    }

    fn capabilities(&self) -> graphite_ui_view::Capabilities {
        self.1
            .as_ref()
            .map(WgpuRenderer::capabilities)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_renderer_reports_what_it_has_chosen() {
        let cpu = |reason| {
            let renderer = WgpuRenderer::cpu(GpuPreference::Auto, reason);
            AutoRenderer(GpuPreference::Auto, Some(renderer))
        };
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
}
