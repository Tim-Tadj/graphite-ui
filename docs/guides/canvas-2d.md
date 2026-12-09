# 2D canvas

`graphite-ui-canvas` is a zoomable, rotatable 2D surface for anything drawn
from shapes and text: diagrams, schematics, plots, floor plans, node editors,
annotated drawings, the base of a map. You bring the content as layers of
items; the canvas draws it, pans, zooms and rotates, picks, selects and
labels it. Content is rasterised into cached tiles off the UI thread, so a
scene of 100 000 items pans from cached images, while hover, selection, tool
previews and level labels are drawn by GPUI every frame, in the chrome's own
text. Catalogue: [2D canvas](../components/canvas-2d.md). Example:
[`examples/canvas.rs`](../../crates/graphite-ui-canvas/examples/canvas.rs).

![A canvas of nodes, links and labels over a grid](../images/canvas-light.png)

```mermaid
flowchart LR
    app[your items and layers] --> layers[ItemLayer, ImmediateLayer, GridLayer, CanvasLayer]
    layers --> plan[planner: tiles wanted, native layers, labels]
    plan -->|tiles off the UI thread| ras[Rasterizer: VelloCpu]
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
| Clicks, hover, context menus, selection | `CanvasEvent` |
| Different mouse and wheel behaviour | `CanvasView::set_preset` with a `graphite_ui_view` preset |
| Zoom limits, an extent, locked or stepped rotation | `ViewLimits`, or implement `ViewConstraint` |
| Another rasteriser or text engine | implement `Rasterizer` or `TextEngine` |

## Items and layers

An `Item` reports its bounds in its own coordinates, records itself into a
`Painter` and answers hits. A `Placement` puts it in the world with any
`DAffine2` and a z value. Items are immutable behind `Arc`: to change one,
insert a new one under the same `ItemId`. `ItemLayer::from_items` bulk-loads
large scenes; `transaction` returns a `Change` with the dirty area, and only
the tiles it touches are redrawn.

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

Change a layer later with `update_layer::<ItemLayer, _>(id, cx, |layer| ...)`.
`LayerProps` hold the name, visibility, opacity, `pickable`, `locked` and a
`LayerCache`: `Raster` (tiles; the default of `ItemLayer`) or `Native` (GPUI
every frame; the default of `ImmediateLayer` and `GridLayer`). Neighbouring
raster layers share one set of tiles.

## Paint, strokes and text

A `Paint` is a theme `Token` (optionally `Faded`) or your colour, so content
follows the theme. Widths and text sizes are a `Length`: `Pixels`, constant
at any zoom, or `World` units. `Painter::push_pixels` draws markers, pins and
handles in pixels about a world point, the same size at any zoom. A
`TextStyle` has a size, paint, `Align`, `Baseline`, angle, `upright`,
`turns_with_view` and a priority. Text keeps its angle to the screen as the
view turns, so level text stays level and is drawn by GPUI as a label,
culled by collision (higher priority wins) and capped at
`LodPolicy::max_labels`, above its own tile set. Text at an angle is drawn
into the tiles by the `TextEngine`; below the legibility size it becomes a
bar, and under a pixel it is left out.

![The same canvas in a rotated view, labels kept level](../images/canvas-rotated-light.png)

## Input, tools and selection

Input goes to the `ToolStack` first (`SelectTool` by default: click, Ctrl and
Shift click, drag a box on empty space), then to the preset's bindings and
the `PanZoom2d` controller. The default preset zooms with the wheel about the
pointer, pans with the middle button or Space and drag, and pans and pinches
on a touchpad; change any binding, or install a `design`, `map`, `plot` or `image` preset.
Register the view commands so their shortcuts work:

```rust
Commands::register(view_commands(canvas.read(cx).preset()), cx).detach();
cx.subscribe(&canvas, |this, _, event: &CanvasEvent, cx| match event {
    CanvasEvent::Clicked(pick) => this.open(pick.item, cx),
    CanvasEvent::ContextMenu { pick, position } => this.menu(*pick, *position, cx),
    _ => {}
}).detach();
```

`fit`, `fit_items`, `fit_rect` and `zoom_to` ease the view; `set_view` jumps.
For plots, `View2d::aspect` zooms the y axis apart from x (`zoom_axes_about`).
A pan binding with glide coasts after release, unless reduced motion is on.
`world_to_screen` and `screen_to_world` are exact inverses at any rotation.

## Rendering and statistics

Tiles are 512 device pixels by default, keyed by scale, rotation and the
revision of the newest change that touched them. A pan reuses them; while
zooming, tiles of the last scale are stretched, and while turning a preview
of the whole view is drawn, until the view rests. Native layers that hold
angled text or rotated clips are drawn as cached sprites by the rasteriser. Tiles
load through the view core's `SourceCache` under a memory budget, nearest the
pointer first. `stats()` returns `CanvasStats` (labels, tiles drawn, stretched
and pending, plan, raster and paint times), `CanvasOptions::stats` shows them
over the canvas, and `ViewInfo::quality` reports anything reduced or pending.
