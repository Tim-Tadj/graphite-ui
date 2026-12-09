//! A 2D canvas for `graphite-ui`: ordered layers of application items, drawn
//! from cached raster tiles off the UI thread, with GPUI-native layers,
//! labels and an interactive layer on top. Navigation, tools, selection and
//! picking come from `graphite-ui-view`; every behaviour is replaceable.
mod drawing;
mod geom;
mod grid;
mod item;
mod layer;
mod native;
mod paint;
mod plan;
mod raster;
mod state;
mod text;
mod tiles;
mod tools;
mod view;

pub use drawing::{Drawing, Painter};
pub use geom::WorldRect;
pub use grid::{GridKind, GridLayer, GridStyle};
pub use item::{Ellipse, Hit, Item, ItemId, Label, PaintCx, Part, PathShape, Polyline, Rect};
pub use layer::{
    CanvasLayer, Change, Dirty, DrawQuery, DrawSink, ImmediateLayer, ItemLayer, LayerCache,
    LayerHit, LayerId, LayerProps, Placement,
};
pub use paint::{
    Align, Baseline, Cap, Join, Length, Paint, Path, ShapeStyle, Stroke, TextStyle, Token,
};
pub use plan::{CanvasStats, LayerEntry};
pub use raster::{RasterJob, RasterLayer, Rasterizer, TilePixels, VelloCpu};
pub use state::{CanvasEvent, CanvasState, ItemKey, Pick, Space2d, ViewConstraint, ViewLimits};
pub use text::{FontBytes, ShapedText, SystemText, TextEngine};
pub use tiles::TileKey;
pub use tools::SelectTool;
pub use view::{CanvasOptions, CanvasPane, CanvasView};

pub use glam;

#[cfg(test)]
mod timings;
