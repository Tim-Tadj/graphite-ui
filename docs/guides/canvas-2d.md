# 2D canvas

`graphite-ui-canvas` is a zoomable, rotatable 2D surface for diagrams,
schematics, plots, floor plans, node editors and maps. You bring layers of
items; the canvas draws, navigates, picks, selects, edits and labels them.
Content is rasterised into cached tiles off the UI thread, so 100 000 items
pan from cached images, while hover, selection, gestures and level labels
are drawn by GPUI every frame, in the chrome's own text. Catalogue: [2D canvas](../components/canvas-2d.md). Example:
[`examples/canvas.rs`](../../crates/graphite-ui-canvas/examples/canvas.rs).

![A canvas of nodes, links and labels over a grid](../images/canvas-light.png)

```mermaid
flowchart LR
    app[your items and layers] --> layers[ItemLayer, ImmediateLayer, GridLayer, CanvasLayer]
    layers --> plan[planner: tiles wanted, native layers, labels]
    plan -->|tiles off the UI thread| ras[Rasterizer: VelloGpu, else VelloCpu]
    ras --> paint[GPUI: tiles, native layers, labels, selection, tool overlay]
    input[GPUI input] --> tools[ToolStack: SelectTool] -->|passed| nav[bindings, PanZoom2d, ViewConstraint]
```

| Need | Use |
| --- | --- |
| A canvas that works with no setup | `CanvasView::new` with one `ItemLayer` |
| Retained shapes with ids, placements and z order | `ItemLayer` of `Item`s; `Rect`, `Ellipse`, `Polyline`, `PathShape`, `Label` |
| Your own kind of item | implement `Item`: `bounds`, `paint` into a `Painter`, `hit` |
| Live data redrawn every frame | `ImmediateLayer` |
| A grid of lines or dots at nice steps | `GridLayer` with a `GridStyle` |
| Content the built-in layers do not suit | implement `CanvasLayer` |
| Widgets pinned to world points | `CanvasPane::anchor` |
| Clicks, hover, context menus, selection, edits | `CanvasEvent`; `commands` and an `UndoStack` |
| Different mouse, wheel and keys | `CanvasView::set_preset` with one of `presets`, changed as you like |
| Zoom limits, an extent, locked or stepped rotation | `ViewLimits`, or implement `ViewConstraint` |
| Dashes, arrows, gradients, hatches, clips, symbols | [styling the 2D canvas](canvas-2d-styling.md) |
| Another rasteriser or text engine | implement `Rasterizer` or `TextEngine` |

## Items and layers

An `Item` reports its bounds in its own coordinates, records itself into a
`Painter` and answers hits. A `Placement` puts it in the world with any
`DAffine2` and a z value. Items are immutable behind `Arc`: to change one,
insert a new one under the same `ItemId`. `ItemLayer::from_items` bulk-loads
large scenes; `transaction` returns a `Change` with the dirty area, and only
the tiles it touches are redrawn. Until they are, an item just added or replaced is drawn
over the tiles and the place of one removed or moved is drawn from its layer, so an edit shows in its own frame.

```rust
let style = ShapeStyle::filled(Token::Accent).stroke(Stroke::hairline(Token::Text));
let mut nodes = ItemLayer::new();
nodes.insert(ItemId(1), Rect::new(WorldRect::new(DVec2::ZERO, DVec2::new(80., 40.)), style).radius(6.));
nodes.insert(ItemId(2), Label::new("Pump 1", DVec2::new(40., 20.),
    TextStyle::default().align(Align::Center)));
let canvas = cx.new(|cx| CanvasView::new(cx)
    .with_layer(LayerProps::new("Grid"), GridLayer::default())
    .with_layer(LayerProps::new("Nodes"), nodes));
```

Change a layer with `update_layer::<ItemLayer, _>(id, cx, |layer| ...)`.
`LayerProps` hold the name, visibility, opacity, `pickable`, `locked` and a
`LayerCache`: `Raster` (tiles; the default of `ItemLayer`) or `Native` (GPUI
every frame; the default of `ImmediateLayer` and `GridLayer`). To compare two
drawings as coloured overlays, give the upper layer a `tint` (dark ink takes
the colour, white paper stays), `LayerBlend::Multiply` or `Difference`, and a
`clip` in world units; such a layer always has tiles of its own.

## Paint, strokes and text

A `Paint` is a theme `Token` (optionally `Faded`) or your colour, so content
follows the theme. Widths and text sizes are a `Length`: `Pixels`, constant
at any zoom, or `World` units. `Painter::push_pixels` draws markers, pins and
handles in pixels about a world point, the same size at any zoom. A
`TextStyle` has a size, paint, `Align`, `Baseline`, angle, `upright`,
`turns_with_view` and a priority. Level text sized in pixels is drawn by GPUI
as a label, culled by collision (higher priority wins) and capped at
`LodPolicy::max_labels`. Text sized in world units, or at an angle, is drawn
into the tiles by the `TextEngine` and zooms with them; below the
legibility size it becomes a bar, and under a pixel it is left out.

![The same canvas in a rotated view, labels kept level](../images/canvas-rotated-light.png)

## Input, tools and editing

Selecting, dragging, handles, snapping, commands, undo and editing text in
place: [editing on the 2D canvas](canvas-2d-editing.md). Map tiles, images,
plots and ink: [streamed, plotted and live content](canvas-2d-content.md).
Pages drawn by your own renderer: [sheets](canvas-2d-sheets.md). Shapes drawn
by hand, measurements and snapping to content: [drawing](canvas-2d-drawing.md).
Rulers, minimap, zoom control, scale bar, statistics, snapshots and SVG:
[rulers, controls and export](canvas-2d-output.md).

`fit`, `fit_items`, `fit_rect` and `zoom_to` ease the view, or jump under
reduced motion, as a map's glide stops; `set_view` jumps. For plots,
`View2d::aspect` zooms the y axis apart from x.

## Rendering and statistics

Tiles are rasterised by `VelloGpu` on the device the 3D viewport shares,
and by `VelloCpu` where there is no compute-capable adapter or the device is
lost: a warning badge, `CanvasEvent::BackendChanged` and `quality()` say so.
`CanvasOptions::rasterizer` or `GRAPHITE_CANVAS_RASTERIZER=cpu` or `gpu`
forces one; `with_rasterizer` installs any. Tiles are 512 device pixels by default, keyed by scale, rotation and the
revision of the newest change that touched them. A pan reuses them; while
turning, a whole-view preview shows until the view rests. While zooming,
tiles stretch, and the last scale's stay up until the next one's are all drawn; new tiles and sheet pages reach the screen a few a frame, within a share of the display's frame time while the view moves and more once it rests; where the GPU and the UI thread keep up (`CanvasOptions::live_zoom` forces it on or off), the whole view is drawn again
each frame instead, leaving out the smallest items when a frame cannot fit them all
(reported as deferred in `quality()`). Native layers' angled text and rotated clips become cached
sprites. The [`items`](../../crates/graphite-ui-canvas/examples/items.rs) example times zooms, a pan and edits over ten thousand items. `CanvasEvent::Resized` reports each size the canvas is laid out at, the first included. Tiles load through `SourceCache` under a memory budget. `stats()` returns `CanvasStats` (labels, tiles drawn, stretched
and pending, plan, raster and paint times), `CanvasOptions::stats` shows them
over the canvas, and `ViewInfo::quality` reports anything reduced or pending.
