//! A 2D canvas for `graphite-ui`: ordered layers of application items, drawn
//! from cached raster tiles off the UI thread, with GPUI-native layers,
//! labels and an interactive layer on top. Navigation, tools, selection and
//! picking come from `graphite-ui-view`; every behaviour is replaceable.
mod bitmap;
mod commands;
mod draw;
mod drawing;
mod edit;
mod export;
mod geom;
#[cfg(feature = "raster-gpu")]
mod gpu;
mod grid;
mod ink;
mod item;
mod labels;
mod layer;
pub mod leader;
mod measure;
mod minimap;
mod native;
mod paint;
mod plan;
mod raster;
mod region;
mod render;
mod ruler;
mod scale;
mod segments;
mod series;
mod sheets;
mod snapping;
mod source;
mod state;
mod style;
mod svg;
mod sweep;
mod text;
mod text_edit;
mod tiles;
mod tools;
mod typed;
mod view;

pub use bitmap::{CanvasImage, ImageSampling};
pub use commands::{commands, ids, presets};
pub use draw::{DrawKind, DrawTool, Drawn, Gesture, arc_through, cloud_path};
pub use drawing::{Drawing, Painter, Symbol};
pub use edit::{DecorationCx, Decorations, EditKind, EditRequest, HandleSpot, Outlines};
pub use export::{SvgOptions, export_svg};
pub use geom::{WorldRect, label_point};
#[cfg(feature = "raster-gpu")]
pub use gpu::{RASTERIZER_VAR, VelloGpu};
pub use grid::{GridKind, GridLayer, GridStyle};
pub use ink::{InkSample, InkSamples, InkStroke, InkTool, fit_ink, widths_by_speed};
pub use item::{
    EditableText, Ellipse, Handle, HandleCursor, HandleKind, Hit, Item, ItemId, ItemState, Label,
    PaintCx, Part, PathShape, Polyline, Proposal, Rect, VERTEX_PART,
};
pub use labels::{LabelPlacement, LabelRequest, LabelTarget, place_labels};
pub use layer::{
    CanvasLayer, Change, Dirty, DrawQuery, DrawSink, ImmediateLayer, ItemLayer, ItemOp, LayerBlend,
    LayerCache, LayerHit, LayerId, LayerLoad, LayerProps, LoadCx, Loading, Placement, Wake,
};
pub use measure::{
    Calibration, DecimalUnits, MeasureKind, MeasureTool, Measurement, Progress, Readout,
    ReadoutLine, UnitFormat,
};
pub use minimap::Minimap;
pub use paint::{
    Align, Baseline, Blend, Cap, Dash, Fill, HALO_MIN_PIXELS, Halo, Join, Length, Marker, Paint,
    Path, Shadow, ShapeStyle, Stops, Stroke, TextStyle, Token,
};
pub use plan::{CanvasStats, LayerEntry};
pub use raster::{RasterJob, RasterLayer, Rasterizer, TilePixels, VelloCpu};
pub use region::{Cover, RegionCx, SelectRegion};
pub use ruler::{CanvasRuler, RulerAxis, RulerEvent};
pub use scale::{LinearScale, LogScale, Scale, Scales, Tick, TimeScale};
pub use segments::{EllipseArc, Loop, SEGMENT_KINDS, SegmentHit, SegmentIndex, SegmentSnap};
pub use series::SampledLine;
pub use sheets::{Sheet, SheetLayer, SheetReply, SheetRequest, SheetSource};
pub use snapping::{
    ANGLE, AngleSnap, EDGE, EdgeSnap, GridSnap2d, PointSnap, SPACING, SnapCandidate, SnapSource,
    SpacingSnap, default_providers,
};
pub use source::{SourceTile, TileContent, TileLayer, TilePyramid, TileSource};
pub use state::{
    CanvasEvent, CanvasState, ItemKey, Link, Pick, Space2d, ViewConstraint, ViewLimits,
};
pub use svg::CanvasSvg;
pub use sweep::ItemFilter;
pub use text::{AutoFit, FontBytes, GlyphRun, ShapedText, SystemText, TextEngine, TextItem};
pub use tiles::TileKey;
pub use tools::{PanTool, PointTool, SelectTool, ToolCursor, ToolMode, ZoomTool};
pub use typed::{Constraint, Parse};
pub use view::{Anchor, CanvasOptions, CanvasPane, CanvasView, InlineEntry, PointerWatch};

pub use glam;

#[cfg(test)]
mod timings;
