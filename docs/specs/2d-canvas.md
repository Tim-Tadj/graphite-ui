# Spec: 2D canvas, interaction and components

Decision and rejected alternatives: [ADR 0002](../adr/0002-2d-canvas.md). Shared types are specified once in [view-core](view-core.md) and cited here by id (`I4`, `S5`).
Crate: `graphite-ui-canvas`. Each phase ships alone; efforts are rough. Performance figures are targets to confirm in `tests/timings.rs`.

## Rules for every phase

- G1. The library is building blocks: no graph model, routing, layout algorithm, map projection, chart type or file format enters it.
- G2. No lock-in (R2 to R4): layers, items, tools, controllers, bindings, pick, snap, LOD and budget policies, rasteriser, text engine and components are replaceable defaults.
- G3. Zero-config (R5): `CanvasView::new` with one `ItemLayer` pans, zooms, selects and draws with no other call.
- G4. Every built-in layer, shape, tool, provider, controller and component uses only the public traits an application can implement.
- G5. No GPUI scene type, vello or kurbo type, or spatial-index type appears in the public API.
- G6. Callers own data: the canvas reports gestures and edits as events and changes a scene only through tools the application installed.
- G7. Every world coordinate in the public API is `f64`; `f32` appears only in screen space.
- G8. Nothing is dropped, simplified, deferred, stale or still loading without an entry in `CanvasStats` or `Quality` (Q1).
- G9. Colours, fonts and sizes default to `theme` tokens; a style may name a token or carry an application colour.
- G10. Public enums and option structs that will grow are `#[non_exhaustive]` and built through `Default` or builders.
- G11. Planning, rasterising, hit-testing, snapping, bindings and history are testable without a window.
- G12. Anything both viewports need lives in `graphite-ui-view`; neither viewport crate depends on the other.

## Phase 1: canvas core, raster tiles, text and rotation (6 to 7 weeks)

Ships: a pannable, zoomable, rotatable canvas of application-defined layers and items, drawn from cached raster tiles, with labels at any angle, hover and click, a grid and statistics.
Risks: rasteriser speed at 100 000 items is unmeasured; tile upload cost and memory; a text engine beside GPUI's; seams between tiles.

- P1.1. An example draws N rectangles, stroked segments and labels through `VelloCpu` tiles and through the native painter, and prints raster, upload and frame times.
- P1.2. The results set the default tile size, budgets and `LodPolicy`; if a 1920 by 1080 view of 100 000 items takes over 100 ms to rasterise, phase 6 moves ahead of phase 2.

Layers and items
- P1.3. A canvas shows an ordered list of layers; each has a stable `LayerId`, name, visibility, opacity, `pickable`, `locked` and a `LayerCache`.
- P1.4. `CanvasLayer` is a trait: world bounds, `plan` (emit drawings for a view and budget, state wanted nodes), `pick` and `region`.
- P1.5. `ItemLayer` is the retained layer: items with a caller-chosen `ItemId`, a z value and a `DAffine2` placement, in a spatial index.
- P1.6. `ImmediateLayer` calls a closure with a `Painter` every frame, for live data, simulations and sprites; it is never cached.
- P1.7. `Item` is a trait: world bounds, `paint` into a `Painter`, and `hit` at a point with a tolerance, returning an optional `Part`.
- P1.8. A `Part` is an item-defined small id (body, port 3, segment 2, label), carried by picks, handles and snaps.
- P1.9. Items are immutable behind `Arc`; a change replaces the item under the same id, inside a transaction.
- P1.10. A transaction yields a `Change`: ids added, removed and replaced, and the dirty world rectangle.
- P1.11. `paint` receives a `PaintCx`: the view, pixels per world unit at the item, an LOD level and the item's state.
- P1.12. An item's recorded `Drawing` is cached per item, LOD level and state; unchanged items keep theirs through any `Change`.

Painter and text
- P1.13. `Painter` draws rectangles, rounded rectangles, ellipses, lines, polylines, polygons and paths of lines, quadratics, cubics and arcs.
- P1.14. A `Stroke` has a width in pixels or world units, a paint, a join and a cap; a `Fill` is a paint; a paint is a token or a colour.
- P1.15. `Painter` exposes push and pop of any `DAffine2`, a rectangular clip, and sizes and offsets in pixels anchored at a world point.
- P1.16. `Painter::text` draws a string with a `TextStyle`: font, size in pixels or world units, paint, alignment, anchor, angle, wrap width, clip with ellipsis.
- P1.17. `Painter` records a `Drawing`: immutable, resolution-independent, and the one input of rasterisers, the native painter, snapshots and SVG export.
- P1.18. A replaceable `TextEngine` trait shapes and measures text the rasteriser draws (P1.57); the default finds theme fonts, fonts the application registers, then system fonts.
- P1.19. Built-in shapes (`Rect`, `Ellipse`, `Polyline`, `PathShape`, `Label`) are `Item`s with builders and a style struct each.
- P1.20. Text under the legibility threshold (default 4 pixels) is drawn as a bar of its extent and under 1 pixel dropped; both are `LodPolicy` fields (Q6).

View
- P1.21. `View2d` is two axes, each a visible `f64` range through a `Scale`; `Linear` ships now, and the trait is public.
- P1.22. `Aspect::Locked` keeps one pixel size for both axes (drawings, maps); `Aspect::Free` lets axes zoom apart (plots, timelines).
- P1.23. Each axis points either way, so y-down and y-up worlds need no flipped data.
- P1.24. `View2d` has a rotation about the view centre, applied in screen space after the scales; a `TextStyle` may keep its text upright.
- P1.25. `ViewConstraint` is a trait that corrects a proposed view: extent and zoom limits, a locked axis, whole zoom levels, locked or stepped rotation.
- P1.26. Mapping subtracts the view origin in `f64` before scaling; coordinates of 1e9 keep sub-pixel accuracy at any zoom.
- P1.27. `world_to_screen` and `screen_to_world` are public and exact inverses at any rotation; sizes are logical pixels at any DPI.
- P1.28. Navigation is a `CameraController<View2d>` (N1 to N3), `PanZoom` by default; `fit`, `fit_items`, `zoom_to` and `set_view` use a `Transition` (N4).

Planner and tiles
- P1.29. `plan(layers, view, size, budget, mode)` is pure and returns a `DrawList` (tiles wanted, native draws), `CanvasStats` and `Quality`.
- P1.30. Items outside the view are culled through the index; items projecting under the `LodPolicy` drop size (default half a pixel) are dropped and counted.
- P1.31. Draw order is layer, then z, then insertion, and is exact within rastered content.
- P1.32. `LayerCache::Raster` draws a layer from tiles and is the default of `ItemLayer`; `Native` repaints it with GPUI primitives and is the default of `ImmediateLayer`.
- P1.33. Consecutive raster layers share one set of tiles; a native layer between them starts another.
- P1.34. A tile is a square of whole device pixels (default 512) in screen-aligned space, keyed by tile set, scale, rotation, column, row and revision.
- P1.35. A `Rasterizer` trait draws a region of drawings into an RGBA tile off the UI thread and declares `Capabilities` (Q7); `CanvasView::with_rasterizer` installs any.
- P1.36. `VelloCpu` is the default rasteriser until `VelloGpu` passes parity (P6.5): vello_cpu on every core, with no GPU and the same pixels on every machine.
- P1.37. Tiles load through `SourceCache` (W3 to W6): visible ones nearest the pointer first, then a margin ring; unwanted ones are cancelled.
- P1.38. Evicted tiles are dropped from GPUI's atlas; tile memory, margin, tile size and uploads per frame are options, and uploads are counted.
- P1.39. Pan reuses tiles; the pan offset is snapped to device pixels, so no tile is resampled and no seam shows.
- P1.40. While scale changes, tiles of the nearest cached scale are stretched and counted; at rest (Q3) tiles are rasterised at the exact scale.
- P1.41. While rotation changes, one viewport image is rasterised per frame at a resolution that fits the budget; tiles return at rest.
- P1.42. A `Change` invalidates only the tiles its dirty rectangle touches; a stale tile is shown until replaced and reported `Pending`.
- P1.43. The native painter draws axis-aligned rectangles and lines as device-snapped quads, and other geometry as paths merged per band and paint.
- P1.44. Native geometry is flattened once in world space, cached, stroked in screen space and tessellated with 32-bit indices; each band is one GPUI paint layer.
- P1.45. What GPUI cannot draw natively (rotated text, images under rotation, anything `Unsupported`) is rasterised to a cached sprite, never dropped.
- P1.46. `CanvasStats` reports items total, culled, dropped and drawn; tiles drawn, stretched, pending and uploaded; bands; plan, raster and paint time; cache bytes.
- P1.47. A frame with no layer, view or state change repaints nothing of ours.

Picking, events, grid
- P1.48. `CanvasView::pick(point)` asks layers from the top down, resolves through the `PickPolicy` (S4) and returns `Pick`: layer, item, part, world position.
- P1.49. `CanvasEvent` reports hover, click, double click and context-menu requests with their `Pick`, and view changes.
- P1.50. `CanvasPane` anchors GPUI children to world positions or item parts through `Anchored` (C4).
- P1.51. The grid is an ordinary layer with a `GridStyle`: lines or dots at `nice_steps` (C3) kept 8 to 80 pixels apart by default, major lines distinct.
- P1.52. A table of golden drawings, with rotated text and rotated views among them, renders through `VelloCpu` and matches stored images within a tolerance.
- P1.53. Targets: planning 100 000 items under 2 ms; a pick under 0.1 ms; 60 fps panning over cached tiles at any item count.
- P1.54. Targets: a 1920 by 1080 view of 100 000 items rasterised in under 100 ms; replacing 10 000 items shows within 100 ms.
- P1.55. The gallery has a canvas page; the catalogue and `llms.txt` name the crates.

Labels
- P1.56. Upright text in an unrotated view is drawn by GPUI, live in the interactive layer or composited over the tiles of its layer; tiles hold none of it, so it is hinted and identical to the chrome and the editor.
- P1.57. Only rotated text, or text in a rotated view, goes through `TextEngine` into tiles or sprites; snapshots and SVG use it throughout.
- P1.58. A frame draws at most `LodPolicy::max_labels` GPUI labels (default 1000, an estimate that P1.1 measures and may change), counted in `CanvasStats`.
- P1.59. Labels are hidden below a zoom threshold (a `LodPolicy` field; under the legibility size they are P1.20's bar or dropped) and the rest are culled by screen-grid collision, higher priority first.
- P1.60. A 1920 by 1080 view of 100 000 labelled items draws at most `max_labels` labels and plans in under 2 ms; a table checks the culled set per view and rotation.

## Phase 2: interaction and input (3 to 4 weeks)

Ships: input presets, selection, rubber band, move, handles, snapping with guides, commands, undo.
Risks: what a tool previews against what the application commits; lifting items out of tiles without a flash; device classification.

Input
- P2.1. `Default`, `Design`, `Cad`, `Map` and `Plot` are `InputPreset` values (I4); the table below is their content and `Default` is installed unconfigured.
- P2.2. The bare wheel zooms about the pointer in `Default`; that, like every cell of the table, is one binding an application changes (I3, I5).
- P2.3. Scroll events are classed as wheel or touch surface by the `DeviceClassifier` (I6, I7).
- P2.4. Wheel zoom is 1.2 times per notch, a binding parameter; touch zoom is continuous; a view constraint may snap either.
- P2.5. Scroll inertia is the platform's; drag panning glides only where a binding says so (N5).
- P2.6. `view.rotate` turns the view by drag, and commands rotate by a step and reset; only `Map` binds the drag by default.
- P2.7. `view.cancel` (T4) cancels the gesture in progress, else closes a text editor, else returns to the default tool, else clears the selection.

Tools and selection
- P2.8. Tools implement `Tool<Space2d>` (T1 to T3) and receive input in world and screen coordinates before navigation.
- P2.9. A tool paints its overlay through `Painter` above all layers, drawn natively every frame.
- P2.10. Tools ship for select, pan, zoom rectangle and point capture; which is the default tool is a setting.
- P2.11. A `SelectionSet` holds item ids and optionally parts, per layer (S3); the view holds it, the application may set it, the `SelectionPolicy` (S1) drives it.
- P2.12. Region selection asks each layer's `region` with a `Containment` (S2); locked and non-pickable layers never answer.
- P2.13. `Directional` shows a solid band dragged rightwards and a dashed one leftwards.
- P2.14. Selected and hovered states reach `paint`; a default outline in theme tokens, a replaceable overlay, covers items that ignore them.

Handles, gestures, snapping
- P2.15. `Item::handles` returns handles: a `Part`, a world position, a kind and a cursor; they are a fixed pixel size and hit first.
- P2.16. A multi-selection shows one bounding box with resize handles, itself a replaceable overlay.
- P2.17. Move, handle drag, nudge and duplicate are `EditGesture`s (T5).
- P2.18. At the start of a gesture its items are lifted into the native overlay and their tiles re-rasterised without them; layers change only on commit.
- P2.19. Until those tiles arrive the lifted items are drawn in place over the stale tile, so nothing flashes or doubles.
- P2.20. `Item::constrain` restricts a proposed move or handle drag (minimum size, fixed aspect, a port kept on its edge).
- P2.21. Snapping is `SnapProvider<Space2d>`s resolved per axis by the `SnapResolver` (S5 to S8); snapped values are exact world units.
- P2.22. Providers ship for the grid, item edges and centres, equal spacing, angles and `Item::snap_points`; each can be removed.

Commands and history
- P2.23. `canvas::commands(preset)` returns `Command`s (K4) for zoom, fit, rotate, selection, delete, nudge, duplicate, snap toggle, cancel, undo, redo and tools.
- P2.24. The view answers those ids on its focus handle and provides their state (K3); it propagates the rest.
- P2.25. Destructive and structural commands are reported as events; the application edits its layers.
- P2.26. Keyboard traversal is commands too: next and previous item in draw order (Tab), activate (Enter), nudge (arrows).
- P2.27. Every transaction returns its inverse; the optional `History` stores inverses with a label and coalesces one gesture into one entry.

| Action | `Default` | `Design` | `Cad` | `Map` | `Plot` |
| --- | --- | --- | --- | --- | --- |
| Pan by drag | middle; Space+left | as default | middle | left; middle | left; middle |
| Mouse wheel | zoom at pointer | pan vertically | zoom at pointer | zoom at pointer | zoom; one axis over its ruler |
| Ctrl+wheel | zoom at pointer | zoom at pointer | pan horizontally | zoom at pointer | zoom y only |
| Shift+wheel | pan horizontally | pan horizontally | pan vertically | zoom at pointer | zoom x only |
| Two-finger scroll, pinch | pan, zoom | pan, zoom | pan, zoom | zoom, zoom | pan, zoom |
| Left drag on empty space | marquee | marquee | marquee | pan | pan |
| Marquee containment | directional | touching | directional | inside (Ctrl+drag) | inside (Ctrl+drag) |
| Zoom rectangle | tool only | tool only | tool only | Shift+drag | right drag |
| Rotate view | commands only | commands only | commands only | right drag; N resets | locked |
| Double click | edit text | edit text | activate | zoom in a level | fit |
| Fit all, selection, 100% | Shift+1, Shift+2, Shift+0; Home | as default | Home, Ctrl+Home, none | Home | Home |
| Zoom in, out | Ctrl+=, Ctrl+- | as default | also +, - | also +, - | also +, - |
| Arrows; with Shift | nudge a pixel or grid step; ten | nudge 1 px; 10 px | nudge a grid step; ten | pan | pan |
| Duplicate | Ctrl+D; Alt+drag | as default | Ctrl+D | none | none |
| Suspend snapping | hold Ctrl; F9 toggles | hold Ctrl | F9 toggles | none | none |
| Glide after drag pan | off | off | off | on | off |

## Phase 3: text editing and rich styling (2 to 3 weeks)

Ships: in-place editing, dashes, markers, gradients, clip paths, symbols.
Risks: editor alignment with rotated labels shaped by the other engine; dash cost on long paths.

- P3.1. `Item::editable_text(part)` names the text a double click, Enter or F2 edits, with its world rectangle and style.
- P3.2. The editor is a Kit input over the label at its on-screen size; it stays in place through pan and zoom, and a rotated label is edited upright.
- P3.3. The label is lifted out of its tiles while edited (P2.18); a table checks that editor and label baselines start within a pixel.
- P3.4. Commit is reported as `CanvasEvent::TextEdited`; `view.cancel` cancels; the canvas does not change the item.
- P3.5. Dashes are up to four on and off lengths in pixels or world units, continuous along a path.
- P3.6. Dashes shorter than one pixel draw solid at reduced opacity, a `LodPolicy` field.
- P3.7. Either end of a stroke takes a `Marker`: arrow, open arrow, diamond, circle, bar or an application path.
- P3.8. `Fill` adds linear and radial gradients of any number of stops and hatch patterns; rectangles may carry a drop shadow.
- P3.9. `Painter` adds a clip to any path, group opacity and blend modes; in a native layer these draw as sprites (P1.45).
- P3.10. A `Symbol` is a `Drawing` in local coordinates, recorded once and placed many times with a transform and paint override.
- P3.11. `PaintCx::lod` lets an item paint less when small; the default replaces an item under 3 pixels with a rectangle of its main paint.
- P3.12. Golden rows: each dash, marker, gradient, clip and blend, at rotations of 0, 30 and 90 degrees.

## Phase 4: streamed, raster, dynamic and non-linear content (3 to 4 weeks)

Ships: tiled sources, large images, scales for plots and time, sampled series, ink.
Risks: image upload cost per tile; linear-only image sampling in GPUI; no pen pressure from GPUI.

- P4.1. `TileSource` is a trait: an extent, a pyramid of levels, and an asynchronous, cancellable load of one tile by level, column and row (W7).
- P4.2. A tile is an image or a `Drawing`, so raster imagery and vector tiles use one mechanism.
- P4.3. `TileLayer` plans the tiles a view needs, nearest the pointer first, through the same `SourceCache` as raster tiles.
- P4.4. A missing tile is drawn from the nearest loaded ancestor and reported `Pending`; a failed one is reported with its error.
- P4.5. A source may be finite (a 100 000 pixel image) or unbounded and wrapping (a world map); levels need not be powers of two.
- P4.6. Image tiles are painted natively at rotation zero and composited by the rasteriser under a rotated view, since GPUI cannot rotate an image.
- P4.7. `Painter::image` draws a raster image or monochrome SVG in a world rectangle, with opacity and `ImageSampling::Linear` or `Nearest`.
- P4.8. `Scale` gains `Log` and `Time`; a `Ticks` trait yields tick positions and labels, with linear, log and calendar providers.
- P4.9. Under a non-linear scale, geometry is flattened in world space and mapped vertex by vertex; pixel-sized marks stay undistorted.
- P4.10. `SampledLine` is an item over sorted samples that draws at most four vertices per pixel column from a min-max pyramid.
- P4.11. Target: a ten million sample series pans and zooms at 60 fps in a native layer; appending samples reuses the pyramid.
- P4.12. A `FrameHook<Space2d>` (F2) runs before planning on the `Clock` (F1); the view repaints only while one asks.
- P4.13. `InkStroke` is an item built by appending points with optional widths; only its tail is re-tessellated.
- P4.14. An ink tool reports every pointer sample it receives with a timestamp, draws the wet stroke as overlay, and commits on release.
- P4.15. A smoothing helper turns samples into a fitted path; width may follow speed, as GPUI reports no pen pressure.
- P4.16. Tests: tables of tiles wanted per view and rotation, of tick positions per scale, and of decimated output against brute force.

## Phase 5: components and export (about 2 weeks)

Ships: minimap, rulers and axes, zoom control, scale bar, statistics overlay, PNG and SVG export.
Risks: minimap cost on large scenes; rulers under rotation.

- P5.1. `Minimap` shows the whole extent and the view outline, rotated with the view; dragging the outline pans, wheel zooms, click centres.
- P5.2. The minimap is a second planned view of the same layers at a coarse LOD with its own tiles, repainted on a `Change` or view move.
- P5.3. `Ruler` shows one axis through its `Scale` and `Ticks`, a pointer marker, the selection extent and a unit label; it serves as a plot axis.
- P5.4. Dragging from a ruler reports a guide request; wheel and drag on a ruler zoom and pan that axis; a ruler hides while the view is rotated.
- P5.5. `ZoomControl`, `ScaleBar`, `StatsOverlay` and `QualityBadge` come from the shared crate (C1), bound to the same commands and `Quality`.
- P5.6. Components take a `CanvasView` entity and use only its public API; each is usable alone, and none is shown unless added or listed in options (C2).
- P5.7. `CanvasView::snapshot(SnapshotOptions)` (X1) returns a `Job` of an image of any size through the rasteriser, from a rested plan.
- P5.8. `export_svg(layers, options)` writes drawings as SVG, with text as text, for a world rectangle or the whole extent.
- P5.9. Each component has a gallery section, a catalogue row and an `llms.txt` line.

## Phase 6: GPU rasteriser and scale (3 to 4 weeks)

Ships: `VelloGpu`, sharp zoom and rotation in motion, million-item layers.
Risks: pixel parity between two rasterisers; compute-shader support; readback latency; device loss.

- P6.1. In `Interactive` mode the plan fits the `BudgetPolicy` budget (Q5) by deferring the smallest items on screen; in `Rested` mode it is complete.
- P6.2. `VelloGpu` implements `Rasterizer` with vello on the shared `GpuContext` (U1), behind the `raster-gpu` feature; tiles return through its readback pool.
- P6.3. With it, a change of scale or rotation re-rasterises the visible tiles each frame while the pacer says they fit, and stretches them otherwise.
- P6.4. Without a compute-capable adapter, or after device loss, the canvas uses `VelloCpu` automatically and reports the backend and reason through `Quality` (`CpuBackend`), the badge and an event, never silently.
- P6.5. Once `VelloGpu` passes the parity table (P6.6) it is the default where an adapter allows; `CanvasOptions` forces either rasteriser.
- P6.6. The golden table renders through both within a tolerance; without a hardware adapter the GPU half is reported as skipped, never as passed.
- P6.7. Target: a one million item layer pans at 60 fps from tiles; 100 000 items zoom at 30 fps or more through `VelloGpu` without stretching.

## Use-case coverage

| Use case | Built from | Left to the application; limits |
| --- | --- | --- |
| Diagrams, flowcharts | `ItemLayer`, parts as ports, handles, `constrain`, snap points, rotated labels, `History`, minimap | graph model, routing, layout, swimlane rules |
| Tiled maps | `TileLayer` for imagery and vector tiles, `Map` preset, whole-level constraint, view rotation, glide | projection, providers, label collision |
| Schematics, PCB, floor plans | `f64` units, layers with lock and visibility, `Cad` preset, snap providers, symbols at any angle, rulers | design rules, netlists, formats |
| Plots, charts | `Aspect::Free`, `Log` and `Time` scales, `SampledLine`, `Ruler` as axis, `Plot` preset | chart types, legends, statistics |
| Node editors | items with port parts, a connect tool, anchored GPUI children for live widgets | evaluation; widgets do not scale with zoom, so items paint a proxy when small |
| Whiteboards, ink | `InkStroke`, ink tool, `Design` preset, text editing, images | shape recognition; no pen pressure or tilt |
| Image annotation | `TileLayer` over an image pyramid, shapes above, nearest sampling | image decoding and pyramid building |
| Timelines, Gantt | `Time` scale on x, locked y axis, rulers, items with handles | calendars, dependencies, row virtualisation above 100 000 rows |
| Level and sprite editors | `ImmediateLayer`, sprite images, nearest sampling, grid snap, `FrameHook` | asset pipeline; whole-number zoom for exact pixels |

