use std::borrow::Cow;
use std::collections::BTreeMap;

/// What was degraded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Degraded {
    Reduced,
    Deferred,
    Pending,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Cause {
    CpuBackend,
    GpuLimit,
    Budget,
    Source,
    Capability,
    Other(Cow<'static, str>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Degradation {
    pub layer: Cow<'static, str>,
    pub what: Degraded,
    pub cause: Cause,
}

/// How a view's last plan fell short of the full picture; empty when it did not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Quality(pub Vec<Degradation>);

impl Quality {
    pub fn push(&mut self, layer: impl Into<Cow<'static, str>>, what: Degraded, cause: Cause) {
        self.0.push(Degradation {
            layer: layer.into(),
            what,
            cause,
        });
    }
    pub fn is_full(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanMode {
    /// Moving: draw within the frame budget.
    Interactive,
    /// At rest: draw everything.
    Rested,
}

/// When a view counts as rested.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct RestDelay {
    pub seconds: f64,
}

impl Default for RestDelay {
    fn default() -> Self {
        Self { seconds: 0.25 }
    }
}

impl RestDelay {
    pub fn mode(&self, since_input: f64) -> PlanMode {
        if since_input >= self.seconds {
            PlanMode::Rested
        } else {
            PlanMode::Interactive
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct PacerOptions {
    pub initial_units_per_ms: f64,
    pub initial_overhead_ms: f64,
    /// How much a faster frame moves the estimate; believed sooner.
    pub faster: f64,
    /// How much a slower frame moves it; it may only have been interrupted.
    pub slower: f64,
    /// The share of a budget left for units however large the overhead.
    pub floor: f64,
}

impl Default for PacerOptions {
    fn default() -> Self {
        Self {
            initial_units_per_ms: 100_000.,
            initial_overhead_ms: 6.,
            faster: 0.5,
            slower: 0.1,
            floor: 0.25,
        }
    }
}

/// Learns cost units (points, tiles, glyphs) per millisecond and a frame's
/// fixed overhead from the frames before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pacer {
    units_per_ms: f64,
    overhead_ms: f64,
    pub options: PacerOptions,
}

impl Default for Pacer {
    fn default() -> Self {
        Self::new(PacerOptions::default())
    }
}

impl Pacer {
    pub fn new(options: PacerOptions) -> Self {
        Self {
            units_per_ms: options.initial_units_per_ms,
            overhead_ms: options.initial_overhead_ms,
            options,
        }
    }
    pub fn units_per_ms(&self) -> f64 {
        self.units_per_ms
    }
    pub fn overhead_ms(&self) -> f64 {
        self.overhead_ms
    }
    /// Units that fit in `budget_ms`.
    pub fn affordable(&self, budget_ms: f64) -> f64 {
        let spare = (budget_ms - self.overhead_ms).max(budget_ms * self.options.floor);
        spare * self.units_per_ms
    }
    /// A frame that did `units` in `units_ms` and took `total_ms` in all.
    pub fn record(&mut self, units: f64, units_ms: f64, total_ms: f64) {
        if units <= 0. || units_ms <= 0. {
            return;
        }
        let o = self.options;
        let blend = |old: f64, new: f64, faster: bool| {
            old + (new - old) * if faster { o.faster } else { o.slower }
        };
        let (rate, overhead) = (units / units_ms, total_ms - units_ms);
        self.units_per_ms = blend(self.units_per_ms, rate, rate > self.units_per_ms);
        self.overhead_ms = blend(self.overhead_ms, overhead, overhead < self.overhead_ms);
    }
}

/// What one frame may spend.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Budgets {
    pub draw_units: f64,
    pub upload_bytes: usize,
    pub loads: usize,
}

pub trait BudgetPolicy {
    fn budgets(&self, pacer: &Pacer, mode: PlanMode, target_ms: f64) -> Budgets;
}

/// Interactive frames draw what the pacer affords in the target time;
/// rested frames draw everything.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct PacedBudget {
    pub upload_bytes: usize,
    pub loads_interactive: usize,
    pub loads_rested: usize,
}

impl Default for PacedBudget {
    fn default() -> Self {
        Self {
            upload_bytes: 64 << 20,
            loads_interactive: 2,
            loads_rested: 8,
        }
    }
}

impl BudgetPolicy for PacedBudget {
    fn budgets(&self, pacer: &Pacer, mode: PlanMode, target_ms: f64) -> Budgets {
        match mode {
            PlanMode::Interactive => Budgets {
                draw_units: pacer.affordable(target_ms),
                upload_bytes: self.upload_bytes,
                loads: self.loads_interactive,
            },
            PlanMode::Rested => Budgets {
                draw_units: f64::INFINITY,
                upload_bytes: usize::MAX,
                loads: self.loads_rested,
            },
        }
    }
}

/// The same budgets every frame, set by the application.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixedBudget(pub Budgets);

impl BudgetPolicy for FixedBudget {
    fn budgets(&self, _: &Pacer, _: PlanMode, _: f64) -> Budgets {
        self.0
    }
}

/// Every threshold a level-of-detail planner reads, so planners hold none.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct LodPolicy {
    /// Pixels of geometric error allowed before refining.
    pub pixel_error: f64,
    /// Items smaller than this many pixels are dropped.
    pub drop_pixels: f64,
    /// Items per square pixel before thinning.
    pub density: f64,
    /// Text smaller than this many pixels is not drawn.
    pub legibility_pixels: f64,
    pub max_labels: usize,
    /// Scales at which detail levels change, ascending.
    pub zoom_thresholds: Vec<f64>,
    /// Sizes a symbol or point may take, ascending.
    pub size_steps: Vec<f64>,
    /// Dashes shorter than this many pixels draw solid, faded by their share of on.
    pub min_dash_pixels: f64,
    /// Items smaller than this many pixels draw as a rectangle of their main
    /// paint; zero turns it off.
    pub proxy_pixels: f64,
}

impl Default for LodPolicy {
    fn default() -> Self {
        Self {
            pixel_error: 1.,
            drop_pixels: 0.5,
            density: 1.,
            legibility_pixels: 7.,
            max_labels: 500,
            zoom_thresholds: Vec::new(),
            size_steps: Vec::new(),
            min_dash_pixels: 1.,
            proxy_pixels: 3.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Support {
    Full,
    Reduced,
    Unsupported,
}

/// What a renderer or rasteriser can do, by feature name; undeclared is `Full`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Capabilities(pub BTreeMap<Cow<'static, str>, Support>);

impl Capabilities {
    pub fn with(mut self, feature: impl Into<Cow<'static, str>>, support: Support) -> Self {
        self.0.insert(feature.into(), support);
        self
    }
    pub fn support(&self, feature: &str) -> Support {
        self.0.get(feature).copied().unwrap_or(Support::Full)
    }
}

/// An image of a view: size, scale, background, region and overlays.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct SnapshotOptions {
    /// Pixels; `None` for the view's size.
    pub size: Option<(u32, u32)>,
    pub scale: f64,
    pub transparent: bool,
    /// Left, top, width and height in view pixels; `None` for all of it.
    pub region: Option<[f64; 4]>,
    /// Ids of the overlays to include; `None` for those shown.
    pub overlays: Option<Vec<String>>,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            size: None,
            scale: 1.,
            transparent: false,
            region: None,
            overlays: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pacer_affords_what_fits_and_doubts_slow_frames() {
        let pacer = |rate, overhead| {
            let mut p = Pacer::default();
            (p.units_per_ms, p.overhead_ms) = (rate, overhead);
            p
        };
        for (pacer, budget, expected) in [
            (pacer(1000., 5.), 25., 20_000.),
            (pacer(1000., 30.), 20., 5_000.),
            (pacer(10., 0.), 10., 100.),
        ] {
            assert_eq!(pacer.affordable(budget), expected);
        }
        let mut p = Pacer::default();
        for _ in 0..40 {
            p.record(1_000_000., 2., 5.);
        }
        assert!(
            (p.units_per_ms() - 500_000.).abs() < 1_000. && (p.overhead_ms() - 3.).abs() < 0.01
        );
        p.record(1_000_000., 20., 25.);
        assert!(p.units_per_ms() > 400_000., "one slow frame changes little");
    }

    #[test]
    fn budgets_follow_the_mode() {
        let pacer = Pacer::default();
        let rest = RestDelay::default();
        for (since, draw) in [(0.1, pacer.affordable(16.)), (1., f64::INFINITY)] {
            let budgets = PacedBudget::default().budgets(&pacer, rest.mode(since), 16.);
            assert_eq!(budgets.draw_units, draw, "{since}");
        }
        let fixed = Budgets {
            draw_units: 5.,
            upload_bytes: 1,
            loads: 1,
        };
        assert_eq!(
            FixedBudget(fixed).budgets(&pacer, PlanMode::Rested, 16.),
            fixed
        );
        let caps = Capabilities::default().with("eye_dome", Support::Reduced);
        assert_eq!(
            (caps.support("eye_dome"), caps.support("lines")),
            (Support::Reduced, Support::Full)
        );
        let mut quality = Quality::default();
        assert!(quality.is_full());
        quality.push("Scan", Degraded::Reduced, Cause::Budget);
        assert!(!quality.is_full());
    }
}
