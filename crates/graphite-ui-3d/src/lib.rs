//! A 3D viewport for `graphite-ui`: scenes of point clouds, lines and
//! surfaces placed at `f64` origins, drawn with wgpu, or on the CPU when there
//! is no usable GPU, off the UI thread and shown as GPUI images. Input goes
//! through the shared view core's tools and bindings to an [`Orbit`]
//! controller.
mod backend;
mod camera;
mod gpu;
mod nav;
mod overlay;
mod render;
mod scene;
mod software;
mod viewport;

pub use backend::RENDERER_VAR;
pub use camera::{Camera, Projection, Projector, Ray, StandardView, turntable};
pub use gpu::WgpuRenderer;
pub use graphite_ui_view::{CpuReason, RenderBackend};
pub use nav::{Orbit, Space3d, ToolContext, actions3d, presets3d};
pub use overlay::axis_colors;
pub use render::{
    Cancel, EyeDome, Frame, FrameStats, Hit, Pacer, Pending, PickBuffer, Picks, RenderRequest,
    RenderSettings, Renderer, Span, kind,
};
pub use scene::{
    Aabb, Attribute, ColorBy, Content, Layer, LayerId, Legend, LineSet, LineStyle, Mesh, MeshStyle,
    PointCloud, PointStyle, Ramp, Rgb, Scene, Shading,
};
pub use software::SoftwareRenderer;
pub use viewport::{Element, Pick, Viewport3d, ViewportEvent, ViewportOptions, ViewportPane, rgb};

pub use glam;
