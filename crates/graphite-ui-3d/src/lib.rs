//! A 3D viewport for `graphite-ui`: scenes of point clouds and lines, drawn on
//! the CPU off the UI thread and shown as GPUI images.
mod camera;
mod overlay;
mod render;
mod scene;
mod software;
mod viewport;

pub use camera::{Camera, Projection, Projector, Ray, StandardView};
pub use overlay::axis_colors;
pub use render::{
    Cancel, EyeDome, Frame, FrameStats, Hit, Pacer, PickBuffer, RenderRequest, RenderSettings,
    Renderer, Span,
};
pub use scene::{
    Aabb, Content, Layer, Legend, LineSet, LineStyle, PointCloud, PointColor, PointStyle, Ramp,
    Rgb, ScalarField, Scene,
};
pub use software::SoftwareRenderer;
pub use viewport::{Pick, Viewport3d, ViewportEvent, ViewportOptions, ViewportPane, rgb};

pub use glam;
