//! The shared core of `graphite-ui`'s views, free of any renderer: input
//! bindings and presets, navigation, tools, selection, picking, snapping,
//! jobs, a streaming cache, pacing and quality. Every behaviour is a default
//! an application can replace per view: logic is a trait, numbers are data,
//! discrete actions are commands.
mod backend;
mod cache;
mod controls;
mod frame;
#[cfg(feature = "wgpu")]
mod gpu;
mod input;
mod nav;
mod preset;
mod quality;
mod router;
mod select;
mod snap;
mod space;
mod ticks;
mod tool;
mod work;

pub use backend::{CpuReason, RenderBackend};
pub use cache::{
    CacheKey, CachePolicy, EntryStats, Eviction, LeastRecentlyDrawn, Load, LoadStatus, RetryPolicy,
    SharedBudget, SourceCache,
};
pub use controls::{QualityBadge, ScaleBar, StatsOverlay, ZoomControl};
pub use frame::{Clock, FrameHook, ViewInfo, run_hooks};
#[cfg(feature = "test-support")]
pub use gpu::vulkan_first;
#[cfg(feature = "wgpu")]
pub use gpu::{GpuContext, GpuFault, GpuPreference, Mapping};
pub use input::{
    ActionId, ActionParams, Binding, Button, Conflict, DefaultClassifier, DeviceClass,
    DeviceClassifier, InputBindings, Modifiers, MotionAxis, ScrollDelta, ScrollSample, TouchPhase,
    Trigger, TriggerKind,
};
pub use nav::{
    CameraController, Easing, Inertia, Interpolate, PanZoom2d, Transition, View2d, easing,
};
pub use preset::{InputPreset, NavOptions, Nudge, Pivot, actions, presets, view_commands};
pub use quality::{
    BudgetPolicy, Budgets, Capabilities, Cause, Degradation, Degraded, FixedBudget, LodPolicy,
    PacedBudget, Pacer, PacerOptions, PlanMode, Quality, RestDelay, SnapshotOptions, Support,
};
pub use router::{Action, InputOptions, InputRouter, Phase, ViewInput};
pub use select::{
    Containment, ModifierPolicy, NearestPick, PickCandidate, PickPolicy, SelectGesture, SelectOp,
    SelectionOps, SelectionPolicy,
};
pub use snap::{
    Axes, GridSnap, NearestSnap, Snap, SnapKind, SnapPoint, SnapProvider, SnapQuery, SnapResolver,
    Snapped, Snapping,
};
pub use space::{ViewQueries, ViewSpace};
pub use ticks::{NiceTicks, Ticks, nice_step, nice_steps, scale_bar};
pub use tool::{CancelStep, EditGesture, Flow, Tool, ToolEvent, ToolStack};
pub use work::{Cancel, Job, JobContext};

pub use glam;
#[cfg(feature = "wgpu")]
pub use wgpu;
