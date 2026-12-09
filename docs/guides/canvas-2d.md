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
| Clicks, hover, context menus, selection, edits | `CanvasEvent`; `commands` and an `UndoStack` |
| Different mouse, wheel and keys | `CanvasView::set_preset` with one of `presets`, changed as you like |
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

Change a layer with `update_layer::<ItemLayer, _>(id, cx, |layer| ...)`.
`LayerProps` hold the name, visibility, opacity, `pickable`, `locked` and a
`LayerCache`: `Raster` (tiles; the default of `ItemLayer`) or `Native` (GPUI
every frame; the default of `ImmediateLayer` and `GridLayer`).

## Paint, strokes and text

A `Paint` is a theme `Token` (optionally `Faded`) or your colour, so content
follows the theme. Widths and text sizes are a `Length`: `Pixels`, constant
at any zoom, or `World` units. `Painter::push_pixels` draws markers, pins and
handles in pixels about a world point, the same size at any zoom. A
`TextStyle` has a size, paint, `Align`, `Baseline`, angle, `upright`,
`turns_with_view` and a priority. Level text is drawn by GPUI as a label,
culled by collision (higher priority wins) and capped at
`LodPolicy::max_labels`. Text at an angle is drawn into the tiles by the
`TextEngine`, thinned where pixel-sized text would crowd; below the
legibility size it becomes a bar, and under a pixel it is left out.

![The same canvas in a rotated view, labels kept level](../images/canvas-rotated-light.png)

## Input, tools and editing

Input goes to the `ToolStack` first, then to the preset's bindings and the
`PanZoom2d` controller. `SelectTool`, the default, selects by click, Ctrl and
Shift click and a box on empty space (solid rightwards selects what is
inside, dashed leftwards what it touches), drags items, handles and the box
of a multi-selection, and duplicates on Alt-drag. `presets::default` zooms
with the wheel and pans with the middle button or Space; `design`, `cad`,
`map` and `plot` follow the conventions of those tools, and every cell is one
binding or shortcut to change. Register `commands` for the shortcuts, menus
and toolbars; the canvas answers them and says which are enabled:

```rust
let canvas = cx.new(|cx| CanvasView::new(cx).with_preset(presets::cad()).with_history(history));
Commands::register(commands(canvas.read(cx).preset()), cx).detach();
cx.subscribe(&canvas, |this, _, event: &CanvasEvent, cx| match event {
    CanvasEvent::EditRequested(edit) => this.duplicate_or_delete(edit, cx),
    CanvasEvent::ContextMenu { pick, position } => this.menu(*pick, *position, cx),
    _ => {}
}).detach();
```

A gesture lifts its items out of the tiles and draws them natively until it
commits. Moves, handle drags, resizes and nudges are then applied to layers
that take transactions (`ItemLayer` does) and pushed to the `UndoStack`, one
step per gesture; `CanvasOptions::apply_edits(false)` only reports them.
Duplicates and deletes are always `EditRequested`. Items add `handles`,
`with_handle`, `constrain` and `snap_points`. Snapping, held off with Ctrl
and toggled with F9 by default, resolves the providers of `snapping_mut`
per axis. Escape (`view.cancel`) ends a drag, then a pushed tool, then the
selection. `Decorations` replaces the outlines and handles.

`fit`, `fit_items`, `fit_rect` and `zoom_to` ease the view, or jump under
reduced motion, as a map's glide stops; `set_view` jumps. For plots,
`View2d::aspect` zooms the y axis apart from x.

## Rendering and statistics

Tiles are 512 device pixels by default, keyed by scale, rotation and the
revision of the newest change that touched them. A pan reuses them; while
zooming or turning, stretched tiles or a whole-view preview show until the
view rests. Native layers' angled text and rotated clips become cached
sprites. Tiles load through `SourceCache` under a memory budget. `stats()` returns `CanvasStats` (labels, tiles drawn, stretched
and pending, plan, raster and paint times), `CanvasOptions::stats` shows them
over the canvas, and `ViewInfo::quality` reports anything reduced or pending.
