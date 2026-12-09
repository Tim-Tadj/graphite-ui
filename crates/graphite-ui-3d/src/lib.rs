//! A 3D viewport for `graphite-ui`: scenes of point clouds and lines, drawn
//! with wgpu, or on the CPU when there is no usable GPU, off the UI thread and
//! shown as GPUI images.
mod backend;
mod camera;
mod gpu;
mod overlay;
mod render;
mod scene;
mod software;
mod viewport;

pub use backend::{CpuReason, RENDERER_VAR, RenderBackend};
pub use camera::{Camera, Projection, Projector, Ray, StandardView};
pub use gpu::WgpuRenderer;
pub use overlay::axis_colors;
pub use render::{
    Cancel, EyeDome, Frame, FrameStats, Hit, Pacer, Pending, PickBuffer, Picks, RenderRequest,
    RenderSettings, Renderer, Span,
};
pub use scene::{
    Aabb, Content, Layer, Legend, LineSet, LineStyle, PointCloud, PointColor, PointStyle, Ramp,
    Rgb, ScalarField, Scene,
};
pub use software::SoftwareRenderer;
pub use viewport::{Pick, Viewport3d, ViewportEvent, ViewportOptions, ViewportPane, rgb};

pub use glam;
