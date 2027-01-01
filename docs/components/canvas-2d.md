# 2D canvas

`graphite-ui-canvas` is a zoomable, rotatable 2D canvas of application
layers and items, drawn from cached raster tiles with a GPUI-native
interactive layer and labels. How to wire it: [2D canvas guide](../guides/canvas-2d.md), [editing](../guides/canvas-2d-editing.md), [styling](../guides/canvas-2d-styling.md), [streamed, plotted and live content](../guides/canvas-2d-content.md), [drawing, measuring and snapping](../guides/canvas-2d-drawing.md), [sheets drawn by the application](../guides/canvas-2d-sheets.md) and [rulers, controls and export](../guides/canvas-2d-output.md).
Modules are under [`crates/graphite-ui-canvas/src`](../../crates/graphite-ui-canvas/src);
the examples are [`canvas.rs`](../../crates/graphite-ui-canvas/examples/canvas.rs), [`drafting.rs`](../../crates/graphite-ui-canvas/examples/drafting.rs), [`sheets.rs`](../../crates/graphite-ui-canvas/examples/sheets.rs) and [`items.rs`](../../crates/graphite-ui-canvas/examples/items.rs).

## The canvas

| Component | For | Module |
| --- | --- | --- |
| `CanvasView` | The entity: layers, view, input, tiles, labels, selection, snapshots, `viewport_size`, `insert_item` with undo, `tool_key`, `set_tool_mode` (`ToolMode`), `rearm_last_tool`, `set_tool_cursor` (`ToolCursor`), `lose_input`, `set_cursor` and `cursor`, `text_edit_changed`, `link` (`Link`), `transact` for one undo step; fits its content once sized and reports each size as `CanvasEvent::Resized`. | [`view.rs`](../../crates/graphite-ui-canvas/src/view.rs) |
| `CanvasOptions` | Tile size, `LodPolicy`, tile memory, label zoom threshold, rest delay, background, statistics overlay, quality badge, zoom control, scale bar, forced rasteriser, `live_zoom`. | [`view.rs`](../../crates/graphite-ui-canvas/src/view.rs) |
| `CanvasPane` | The canvas with GPUI children over it, free or anchored to world points. | [`view/element.rs`](../../crates/graphite-ui-canvas/src/view/element.rs) |
| `CanvasEvent` | Pointer presses, moves and releases with their world point, hover, click, double click, context menu, selection and view changes, edits, text edits, drawn shapes, measurements, unhandled actions and rasteriser backend changes. | [`state.rs`](../../crates/graphite-ui-canvas/src/state.rs) |
| `CanvasState`, `Space2d` | What tools act on (pick, region, select, overlay, emit) and the canvas's `ViewSpace`. | [`state.rs`](../../crates/graphite-ui-canvas/src/state.rs) |
| `Pick`, `ItemKey` | An item under a point: layer, item, part and world point; an item across layers. `CanvasState::picks` lists every hit topmost first and `pick_below` steps to the next down, wrapping. | [`state.rs`](../../crates/graphite-ui-canvas/src/state.rs) |
| `ViewConstraint`, `ViewLimits` | Corrects a proposed view: zoom limits, extent, locked or stepped rotation. | [`state.rs`](../../crates/graphite-ui-canvas/src/state.rs) |
| `SelectTool` | The default tool: click to select, drag items, handles or the selection box, Alt-drag to duplicate, a box or lasso on empty space selects, with a live preview. | [`tools.rs`](../../crates/graphite-ui-canvas/src/tools.rs) |
| `PanTool`, `ZoomTool`, `PointTool` | Left drag pans, a click may report the item; a dragged box zooms; one snapped point is picked and reported. | [`tools.rs`](../../crates/graphite-ui-canvas/src/tools.rs) |
| `SelectRegion`, `RegionCx`, `Cover` | A box or lasso outline and how it covers what an item draws. | [`region.rs`](../../crates/graphite-ui-canvas/src/region.rs) |
| `ItemFilter` | Which items selection may take and which go together as a unit. | [`sweep.rs`](../../crates/graphite-ui-canvas/src/sweep.rs) |
| `CanvasStats`, `LayerEntry` | What the last plan and paint did; a layer with its settings as the canvas keeps it. | [`plan.rs`](../../crates/graphite-ui-canvas/src/plan.rs) |

## Interaction

| Component | For | Module |
| --- | --- | --- |
| `presets`, `commands`, `ids` | The `default`, `design`, `cad`, `map` and `plot` presets; the canvas's commands with their shortcuts and ids. | [`commands.rs`](../../crates/graphite-ui-canvas/src/commands.rs) |
| `EditRequest`, `EditKind` | A move, handle drag, resize, duplicate or delete of the selection, applied or reported. | [`edit.rs`](../../crates/graphite-ui-canvas/src/edit.rs) |
| `EditableText` | The text of an item a double click, Enter or F2 edits in place, reported as `CanvasEvent::TextEdited`. | [`item.rs`](../../crates/graphite-ui-canvas/src/item.rs) |
| `Decorations`, `Outlines`, `DecorationCx`, `HandleSpot` | The replaceable overlay of selection, hover and handles, and what it is given. | [`edit.rs`](../../crates/graphite-ui-canvas/src/edit.rs) |
| `Handle`, `HandleKind`, `HandleCursor`, `Proposal`, `ItemState`, `VERTEX_PART` | Item handles, what a gesture, with its modifiers held, proposes to `Item::constrain`, and the state `paint` receives. | [`item.rs`](../../crates/graphite-ui-canvas/src/item.rs) |
| `SnapCandidate`, `SnapSource` | Every snap near the pointer (`CanvasState::snap_candidates`), stepped with `cycle_snap` and switched per kind with `set_snap_kind`; one mark per kind. | [`snapping.rs`](../../crates/graphite-ui-canvas/src/snapping.rs) |
| `GridSnap2d`, `EdgeSnap`, `SpacingSnap`, `AngleSnap`, `PointSnap`, `default_providers`, `EDGE`, `SPACING`, `ANGLE` | Snap providers for the grid, edges and centres, equal spacing, angles and `Item::snap_points`. | [`snapping.rs`](../../crates/graphite-ui-canvas/src/snapping.rs) |

## Drawing, measuring and snapping

| Component | For | Module |
| --- | --- | --- |
| `DrawTool`, `DrawKind`, `Drawn`, `Gesture` | Rubber-bands a line, polyline, polygon, rectangle, ellipse, arc, cloud or freehand path on snapped points by click, drag or both, Shift holding angles and squares, Alt from the centre, a ring closing loops, Space moving a shape mid-drag, a freehand click a dot; the shape joins an `ItemLayer` as one history step and is reported. | [`draw.rs`](../../crates/graphite-ui-canvas/src/draw.rs) |
| `arc_through`, `cloud_path` | The path of an arc through three points and of a revision cloud around a loop. | [`draw.rs`](../../crates/graphite-ui-canvas/src/draw.rs) |
| `MeasureTool`, `MeasureKind`, `Measurement` | Places a length, polyline length, area with holes, perimeter, angle, radius or count with a live reading, and reports it as plain data that paints itself. | [`measure.rs`](../../crates/graphite-ui-canvas/src/measure.rs) |
| `Readout`, `ReadoutLine`, `Progress` | The pill beside the pointer while measuring: lines with kind glyphs, written by the application from the live segment and the result so far. | [`measure.rs`](../../crates/graphite-ui-canvas/src/measure.rs) |
| `Constraint`, `Parse` | What a number typed mid-shape fixes about the next segment, and how its text is read. | [`typed.rs`](../../crates/graphite-ui-canvas/src/typed.rs) |
| `InlineEntry`, `Anchor` | A one-value entry with a ghost unit at a point, segment or centre, opened by `CanvasView::prompt_at`. | [`prompt.rs`](../../crates/graphite-ui-canvas/src/view/prompt.rs) |
| `Calibration`, `UnitFormat`, `DecimalUnits` | Real units per canvas unit, per axis if need be, or from a known length; how readings are written, by the application or as decimals. | [`measure.rs`](../../crates/graphite-ui-canvas/src/measure.rs) |
| `place_labels`, `LabelRequest`, `LabelTarget`, `LabelPlacement`, `label_point` | Places captions upright above lines and at the deepest point of areas, sliding, stepping away or moving onto a leader to clear obstacles and each other; deterministic. Example `labels.rs`. | [`labels.rs`](../../crates/graphite-ui-canvas/src/labels.rs) |
| `SegmentIndex`, `SegmentHit` | An immutable spatial index of a sheet's segments and circle centres, answering the best snap near a point whatever the sheet's size. | [`segments.rs`](../../crates/graphite-ui-canvas/src/segments.rs) |
| `SegmentSnap`, `SEGMENT_KINDS` | The provider for indexes given with `CanvasView::set_segments`: endpoint, intersection, midpoint, centre, perpendicular, nearest. | [`segments.rs`](../../crates/graphite-ui-canvas/src/segments.rs) |

## Layers and items

| Component | For | Module |
| --- | --- | --- |
| `CanvasLayer`, `DrawQuery`, `DrawSink`, `LayerHit`, `Dirty` | A layer: bounds, drawings for a region, picks, box selection and what changed. | [`layer.rs`](../../crates/graphite-ui-canvas/src/layer.rs) |
| `LayerLoad`, `LoadCx`, `Loading`, `Wake` | Work a layer runs off the UI thread, such as a tile load, what its last draw lacked, and a handle that draws the canvas again from any thread. | [`layer.rs`](../../crates/graphite-ui-canvas/src/layer.rs) |
| `ItemLayer`, `Placement`, `Change`, `ItemOp` | Retained items with ids, transforms and z in a spatial index and a kept draw order; transactions report the dirty area and return their inverse. | [`layer.rs`](../../crates/graphite-ui-canvas/src/layer.rs) |
| `ImmediateLayer` | A closure painting every frame, for live data. | [`layer.rs`](../../crates/graphite-ui-canvas/src/layer.rs) |
| `LayerId`, `LayerProps`, `LayerCache` | A layer's id and settings: name, visibility, opacity, pickable, locked, raster or native. | [`layer.rs`](../../crates/graphite-ui-canvas/src/layer.rs) |
| `GridLayer`, `GridStyle`, `GridKind` | Lines or dots at nice steps, major lines distinct. | [`grid.rs`](../../crates/graphite-ui-canvas/src/grid.rs) |
| `Item`, `ItemId`, `Part`, `Hit`, `PaintCx` | Anything shown: bounds, painting and hits; ids, parts and the level of detail. | [`item.rs`](../../crates/graphite-ui-canvas/src/item.rs) |
| `Rect`, `Ellipse`, `Polyline`, `PathShape`, `Label` | Built-in items with a style each. | [`item.rs`](../../crates/graphite-ui-canvas/src/item.rs) |

## Drawing

| Component | For | Module |
| --- | --- | --- |
| `Painter`, `Drawing` | Records shapes, paths, text, glyph runs, transforms, rectangle and path clips, groups with opacity and blend, and pixel-sized marks into an immutable drawing. |
| `Symbol` | A drawing recorded once and placed many times with a transform and a paint override. | [`drawing.rs`](../../crates/graphite-ui-canvas/src/drawing.rs) | [`drawing.rs`](../../crates/graphite-ui-canvas/src/drawing.rs) |
| `Paint`, `Token`, `Length`, `Stroke`, `Join`, `Cap`, `ShapeStyle`, `Path` | Theme or application colours, pixel or world sizes, strokes, fills and paths with arcs. |
| `Dash`, `Marker` | Dashes of up to four lengths in pixels or world units; arrows, diamonds, circles, bars or a path at stroke ends. | [`paint.rs`](../../crates/graphite-ui-canvas/src/paint.rs) |
| `Fill`, `Stops`, `Shadow`, `Blend` | Solid, linear and radial gradient and hatch fills; drop shadows under rectangles; the sixteen group blend modes, separable and not. | [`paint.rs`](../../crates/graphite-ui-canvas/src/paint.rs) |
| `TextStyle`, `Align`, `Baseline`, `Halo`, `HALO_MIN_PIXELS` | Text size, paint, anchor, angle, upright, turning with the view, label priority and an outline under the letters, dropped below an em of 6 pixels. | [`paint.rs`](../../crates/graphite-ui-canvas/src/paint.rs) |
| `WorldRect` | An axis-aligned world rectangle in `f64`. | [`geom.rs`](../../crates/graphite-ui-canvas/src/geom.rs) |

## Rasterising

| Component | For | Module |
| --- | --- | --- |
| `Rasterizer`, `RasterJob`, `RasterLayer`, `TilePixels` | Draws layers of drawings into an image off the UI thread. | [`raster.rs`](../../crates/graphite-ui-canvas/src/raster.rs) |
| `VelloGpu`, `RASTERIZER_VAR` | The default rasteriser (feature `raster-gpu`, on by default): vello on the shared GPU device, falling back to `VelloCpu` with a badge and an event; the variable forces `gpu` or `cpu`. | [`gpu.rs`](../../crates/graphite-ui-canvas/src/gpu.rs) |
| `VelloCpu` | vello_cpu: no GPU, the same pixels everywhere; the test reference and the fallback. | [`raster.rs`](../../crates/graphite-ui-canvas/src/raster.rs) |
| `TextEngine`, `SystemText`, `ShapedText`, `FontBytes` | Shapes the text rasterisers draw, with kerning; the default uses installed and registered fonts, and for text the asked-for face cannot write the one that writes the most of it. Without any font each character shows as an empty box. | [`text.rs`](../../crates/graphite-ui-canvas/src/text.rs) |
| `TextItem`, `AutoFit` | A box that fits its text as it is typed, growing from an anchor up to a width, then wrapping; auto or fixed width judged from its size. | [`text.rs`](../../crates/graphite-ui-canvas/src/text.rs) |
| `leader::route`, `Knee`, `Leader`, `Side` | The leader of a callout or note: a stub off the box side facing the tip, kept on its side within 8 units, a knee the user can pin. | [`leader.rs`](../../crates/graphite-ui-canvas/src/leader.rs) |
| `GlyphRun` | Glyphs by id from the bytes of an embedded font for `Painter::glyphs`, and their outlines as a path. | [`text.rs`](../../crates/graphite-ui-canvas/src/text.rs) |
| `TileKey` | A tile's set, scale, rotation, place and revision. | [`tiles.rs`](../../crates/graphite-ui-canvas/src/tiles.rs) |

## Streamed, plotted and live content

| Component | For | Module |
| --- | --- | --- |
| `TileSource`, `TilePyramid`, `SourceTile`, `TileContent` | A pyramid of image or vector tiles loaded on demand, bounded or wrapping, levels of any ratio. | [`source.rs`](../../crates/graphite-ui-canvas/src/source.rs) |
| `TileLayer` | Draws the tiles a view needs, nearest the pointer first, from an ancestor until they load; failures reported. | [`source.rs`](../../crates/graphite-ui-canvas/src/source.rs) |
| `SheetLayer`, `Sheet` | Many sheets in one canvas, in a column, rows or placed freely: an overview each, then tiles at the exact scale the view rests at, with an optional `prefetch` margin; only sheets in view cost anything; a `Sheet::key` keeps a sheet's pixels when the list is replaced. | [`sheets.rs`](../../crates/graphite-ui-canvas/src/sheets.rs) |
| `SheetSource`, `SheetRequest`, `SheetReply` | The application's renderer for a `SheetLayer`: requests queued on its own scheduler, answered from any thread with a draft, the pixels or an error; cancelled when no longer shown. | [`sheets.rs`](../../crates/graphite-ui-canvas/src/sheets.rs) |
| `CanvasImage`, `ImageSampling` | Shared pixels for `Painter::image`, linear or nearest: RGBA, or BGRA, premultiplied or opaque pixels painted without another copy. | [`bitmap.rs`](../../crates/graphite-ui-canvas/src/bitmap.rs) |
| `CanvasSvg` | A monochrome SVG for `Painter::svg`: its paths, tinted by one paint, sharp at any zoom. | [`svg.rs`](../../crates/graphite-ui-canvas/src/svg.rs) |
| `Scale`, `LinearScale`, `LogScale`, `TimeScale`, `Tick` | Data to axis coordinates, with ticks and labels: nice steps, decades, calendar boundaries. | [`scale.rs`](../../crates/graphite-ui-canvas/src/scale.rs) |
| `Scales` | A scale per axis; maps points and bends polylines where a scale does. | [`scale.rs`](../../crates/graphite-ui-canvas/src/scale.rs) |
| `SampledLine` | A native layer of one sorted series, at most four vertices per pixel column, appendable. | [`series.rs`](../../crates/graphite-ui-canvas/src/series.rs) |
| `InkStroke`, `InkSample`, `InkSamples` | A stroke built sample by sample with optional widths. | [`ink.rs`](../../crates/graphite-ui-canvas/src/ink.rs) |
| `InkTool`, `fit_ink`, `widths_by_speed` | Records timed samples and commits on release; smooths them to curves; widths from speed. | [`ink.rs`](../../crates/graphite-ui-canvas/src/ink.rs) |

## Rulers, minimap and export

| Component | For | Module |
| --- | --- | --- |
| `CanvasRuler`, `RulerAxis`, `RulerEvent` | A `Ruler` bound to a canvas: one axis through a `Scale`, the pointer and the selection; zooms and pans that axis; previews and reports guide drags. | [`ruler.rs`](../../crates/graphite-ui-canvas/src/ruler.rs) |
| `PointerWatch` | Held, it makes pointer moves repaint the canvas for a readout of the pointer, as rulers do. | [`view.rs`](../../crates/graphite-ui-canvas/src/view.rs) |
| `Minimap` | The whole extent, turned with the view, and the view's outline; drag pans, a press centres, the wheel zooms. | [`minimap.rs`](../../crates/graphite-ui-canvas/src/minimap.rs) |
| `export_svg`, `SvgOptions` | Visible layers as SVG, text as text, for a world rectangle or everything. | [`export.rs`](../../crates/graphite-ui-canvas/src/export.rs) |
