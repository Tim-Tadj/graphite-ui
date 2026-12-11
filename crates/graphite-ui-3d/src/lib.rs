//! A 3D viewport for `graphite-ui`: scenes of point clouds, lines and
//! surfaces placed at `f64` origins, planned into draw lists and drawn with
//! wgpu, or on the CPU when there is no usable GPU, off the UI thread and
//! shown as GPUI images. Input goes through the shared view core's tools and
//! bindings to an [`Orbit`] controller.
mod backend;
mod bookmark;
mod camera;
mod cloud;
mod cube;
mod gizmo;
mod glyph;
mod gpu;
mod grid;
mod layers;
mod lines;
mod measure;
mod nav;
mod overlay;
mod plan;
mod render;
mod scene;
mod section;
mod selection;
mod snapping;
mod snapshot;
mod software;
mod solid;
mod source;
mod terrain;
mod texture;
mod viewport;
mod volume;
mod walk;

pub use backend::RENDERER_VAR;
pub use bookmark::Bookmark;
pub use camera::{Camera, Projection, Projector, Ray, StandardView, turntable};
pub use cloud::{CHUNK_POINTS, PointChunk, PointCloud};
pub use gizmo::SectionTool;
pub use glyph::{GlyphDraw, GlyphSet, GlyphShape, GlyphStyle};
pub use gpu::WgpuRenderer;
pub use graphite_ui_view::{CpuReason, GpuPreference, RenderBackend};
pub use grid::Grid;
pub use layers::{LayerKey, LayerPanel, LayerPanelEvent};
pub use lines::{Arrows, CHUNK_SEGMENTS, Dashes, LineSet, LineStyle, LineUnit, Polyline};
pub use measure::{Areas, MeasureKind, MeasureTool, Measurement};
pub use nav::{Orbit, Overlay, Space3d, ToolContext, actions3d, presets3d};
pub use overlay::axis_colors;
pub use plan::{
    Coloring, CostModel, DrawItem, DrawList, DrawStyle, KindStats, LineDraw, NodeKey, NodeLookup,
    Pass, PlanStats, PlanView, Planner, RAY_MARCH, kind,
};
pub use render::{
    Antialias, Cancel, CpuAntialias, EyeDome, Frame, FrameStats, Highlight, Hit, Lighting, Pending,
    PickBuffer, Picks, RenderRequest, RenderSettings, Renderer, Span, Supersample,
};
pub use scene::{
    Aabb, Attribute, CHUNK_TRIANGLES, ColorBy, Content, Edges, FEATURE_ANGLE, Instance, Layer,
    LayerId, Legend, Mesh, MeshStyle, PointStyle, RAMP_STEPS, Ramp, Rgb, Scene, Shading,
    SourceStyle,
};
pub use section::{Cuts, Keep, MAX_PLANES, Section};
pub use selection::{
    Occlusion, Ranges, Region, SelectGranularity, SelectTool, SelectionSet, select_region,
};
pub use snapping::{ElementSnap, PrioritySnap, snap_kinds};
pub use snapshot::{Snapshot, SnapshotContent};
pub use software::SoftwareRenderer;
pub use solid::{CapStyle, Hatch, Solid, SolidError, SolidStyle};
pub use source::{Geometry, GeometrySource, MemorySource, NodeId, Refine, SourceNode};
pub use terrain::{HeightGrid, HeightStyle, TILE};
pub use texture::{Drape, MAX_SLOTS, Texture, TextureData, TextureDraw, TextureSlot};
pub use viewport::{
    Element, MotionInput, Pick, Viewport3d, ViewportEvent, ViewportOptions, ViewportPane, rgb,
};
pub use volume::{
    BRICK, Slice, TransferFunction, Volume, VolumeData, VolumeDraw, VolumeMode, VolumeStyle,
};
pub use walk::{FirstPerson, Map};

pub use glam;
