# 3D viewport

`graphite-ui-3d` adds one component to the library: a viewport for point
clouds of millions of points, surfaces and CAD line work, cut by sections,
placed at `f64` origins, in the library's theme tokens. Frames are drawn with wgpu, or on the CPU when no
GPU can, and the viewport says which. Which parts to use and how to wire them:
[3D viewport guide](../guides/viewport-3d.md), with [lines and sections](../guides/viewport-3d-lines.md), [fields and volumes](../guides/viewport-3d-fields.md) ([catalogue](viewport-3d-fields.md)),
[navigation](../guides/viewport-3d-navigation.md), [tools](../guides/viewport-3d-tools.md) and [output](../guides/viewport-3d-output.md). Modules are under
[`crates/graphite-ui-3d/src`](../../crates/graphite-ui-3d/src).

![3D viewport](../images/viewport-light.png)

Dark: [`viewport-dark.png`](../images/viewport-dark.png). Example:
[`examples/viewport.rs`](../../crates/graphite-ui-3d/examples/viewport.rs), a
site scan in UTM coordinates with a surface, dashed survey lines, layers,
colour modes, picking and callouts.

```mermaid
flowchart LR
    host[application view] -->|Scene, ViewportOptions| viewport[Viewport3d]
    host --> pane[ViewportPane]
    pane --> viewport
    input[GPUI input] --> tools[ToolStack] -->|passed| router[InputRouter] --> orbit[Orbit, Map or FirstPerson]
    orbit -->|Camera| viewport
    panel[LayerPanel] -->|update_scene| viewport
    viewport -->|RenderRequest| renderer[WgpuRenderer<br/>or SoftwareRenderer]
    renderer -->|Frame| viewport
    viewport -->|ViewportEvent| host
```

## Viewport and events

| Component | For | Module |
| --- | --- | --- |
| `Viewport3d`, `ViewportOptions` | The entity that owns the camera, routes input through tools and bindings to its controller, keeps renders in flight off the UI thread and shows the latest frame with its view cube, legend, scale bar and statistics; `fly_to`, `look_from` and `perform` move it from code. It implements `ViewInfo`. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportPane` | The element that shows a viewport with GPUI children laid over it, and a "CPU rendering" badge, with the reason as a tooltip, unless `ViewportOptions::backend_badge` is off. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportEvent`, `Pick`, `Element` | Camera changes, picked and hovered elements (layer id, source node, instance, point, segment, triangle, glyph, a volume's grid point or a solid's cap, world position and a face's normal), presented frames, quality changes, unbound actions, the renderer chosen or lost, the clock's time, measurements, selection and section changes. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `rgb` | A palette colour as a layer or background `Rgb`. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `axis_colors` | The theme's X, Y and Z tones, for `LineSet::axes` and the view cube. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `LayerPanel`, `LayerKey`, `LayerPanelEvent` | A viewport's layers as a tree by group path: visibility toggle, kind icon, legend swatch and a mark with what the frame left out; Ctrl and Shift select, and opacity and colouring change for the selection. | [`layers.rs`](../../crates/graphite-ui-3d/src/layers.rs) |
| `Grid` | `ViewportOptions::grid`: lines on a plane, a decade apart, the finer fading in from 8 pixels apart; reference geometry, drawn alike by both renderers and never picked or fitted. | [`grid.rs`](../../crates/graphite-ui-3d/src/grid.rs) |
| `Bookmark` | A named view as plain data: camera, time, sections and hidden layers, captured with `Viewport3d::bookmark` and applied with a flight, setting the clock's time; serde with the `serde` feature. | [`bookmark.rs`](../../crates/graphite-ui-3d/src/bookmark.rs) |

## Scene

| Component | For | Module |
| --- | --- | --- |
| `Scene`, `Layer`, `LayerId`, `Content`, `Instance` | Layers with stable ids, visibility, group, transform, opacity, clipping and pickability; a layer's `Content` is points, lines, a mesh, a solid, glyphs, a volume or a streamed source, drawn once or as `Instance`s that share one upload and that picks name. The scene also holds its sections and the selection renderers tint. Geometry is shared, so a scene clones cheaply. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointCloud`, `PointChunk`, `CHUNK_POINTS`, `Attribute` | `f32` offsets from an `f64` origin in shuffled, spatially split chunks of up to `CHUNK_POINTS`, with optional colours and named per-point values, each with its range; any prefix of a chunk is an even sample. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `Mesh`, `MeshStyle`, `Shading`, `Edges`, `CHUNK_TRIANGLES`, `FEATURE_ANGLE` | Indexed triangles in chunks of up to `CHUNK_TRIANGLES`, with smooth normals split at a crease angle (`with_crease`), height grids with holes, face groups whose caller ids picks report (`with_groups`, `group`); smooth, flat or unlit shading, and feature, boundary or all edges drawn over the faces. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointStyle`, `ColorBy`, `Ramp`, `RAMP_STEPS`, `Legend` | Point size; uniform, own, height, attribute or vector-length colour for points, meshes and glyphs; the built-in ramps, custom stops and any `graphite_ui::ColorRamp`; and what a ramp-coloured layer's legend shows. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `LineSet`, `Polyline`, `CHUNK_SEGMENTS` | Polylines and independent segments from an origin, with caller ids, in chunks of up to `CHUNK_SEGMENTS`; builders for grids, axes, boxes, arcs, circles, Béziers and splines to a chord tolerance. | [`lines.rs`](../../crates/graphite-ui-3d/src/lines.rs) |
| `LineStyle`, `LineUnit`, `Dashes`, `Arrows` | Width in pixels or world units, up to four dash lengths in either, and arrowheads at polyline ends. | [`lines.rs`](../../crates/graphite-ui-3d/src/lines.rs) |
| `Solid`, `SolidError`, `SolidStyle`, `CapStyle`, `Hatch` | A mesh proven closed, or why it is not; its surface style and the fill, hatch and outline of the caps sections cut in it, which the viewport builds as ordinary geometry and `Solid::cap` returns. | [`solid.rs`](../../crates/graphite-ui-3d/src/solid.rs) |
| `Section`, `Keep`, `Cuts`, `MAX_PLANES` | Planes and oriented boxes, keeping their inside or outside, that cut every `clipped` layer; resolved per frame to at most `MAX_PLANES` planes. | [`section.rs`](../../crates/graphite-ui-3d/src/section.rs) |
| `Aabb`, `Rgb` | An axis-aligned bounding box with its centre and radius; a colour as three bytes. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |

## Camera

| Component | For | Module |
| --- | --- | --- |
| `Camera`, `Projection`, `StandardView`, `turntable` | An `f64` eye and orientation, perspective or orthographic, with no target or up of its own; the standard views and the axes for a heading and elevation. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |
| `Projector`, `Ray` | A camera resolved for one frame, eye-relative in `f32` and placed per layer; world to pixels and back, and the ray through a pixel. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |

## Navigation

| Component | For | Module |
| --- | --- | --- |
| `Orbit` | The default controller: turntable orbit, pan and zoom that keep the point under the cursor, centre, fit, the standard views and the projection switch; a miss turns about the selection, the last pivot or the scene's depth, and zoom stops short of the surface. | [`nav.rs`](../../crates/graphite-ui-3d/src/nav.rs) |
| `Map` | Ground navigation as map viewers do: the grabbed point slides along the ground, tilt stays between straight down and short of the horizon, N turns north up, and with `flat` and an orthographic camera it is 2.5D. | [`walk.rs`](../../crates/graphite-ui-3d/src/walk.rs) |
| `FirstPerson` | Walking and flying: held keys move at a set or distance-scaled speed, a drag looks with the pitch clamped, and `walk` follows the ground at eye height. | [`walk.rs`](../../crates/graphite-ui-3d/src/walk.rs) |
| `MotionInput` | Six axes and buttons of a 3D mouse, fed by the application's driver through `Viewport3d::motion` to the bindings. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `Space3d`, `ToolContext`, `Overlay` | The 3D `ViewSpace`; what a 3D tool and frame hook read and change: camera, frame size, hover, pointer, snap, scene and events; and the lines, points, labels and outline a tool draws. | [`nav.rs`](../../crates/graphite-ui-3d/src/nav.rs) |
| `presets3d`, `actions3d` | The `cad` (default), `blender`, `map` and `game` presets, each naming its controller, `motion` bindings for a 3D mouse, the 3D view keys, the ids of the view, projection and move actions, and `commands` for a preset's keys as registered commands. | [`nav.rs`](../../crates/graphite-ui-3d/src/nav.rs) |

## Tools, selection and snapping

| Component | For | Module |
| --- | --- | --- |
| `MeasureTool`, `MeasureKind`, `Measurement`, `Areas` | Distance, polyline, area, height and angle from clicked, snapped points, exact in `f64`; the readout, plan and sloped areas, and the overlay that draws one. | [`measure.rs`](../../crates/graphite-ui-3d/src/measure.rs) |
| `SelectTool`, `SelectionSet`, `Ranges`, `Region`, `select_region` | Box and lasso selection by containment with the view core's `SelectOp`s; a selection as index ranges per layer, tinted and outlined by both renderers; region selection off the UI thread that skips what sections cut away. | [`selection.rs`](../../crates/graphite-ui-3d/src/selection.rs) |
| `SelectGranularity`, `Occlusion` | `ViewportOptions` for what a hit selects (element, polyline or layer) and whether a region keeps only what the frame on screen shows, read back from the ids over the region alone. | [`selection.rs`](../../crates/graphite-ui-3d/src/selection.rs) |
| `SectionTool` | Handles that slide, tilt, resize, turn and flip one of the scene's sections, snapping to axes and snapped points, and lay a plane on a picked face. | [`gizmo.rs`](../../crates/graphite-ui-3d/src/gizmo.rs) |
| `ElementSnap`, `PrioritySnap`, `snap_kinds` | Snaps to cloud points, segment ends and middles, edges, triangle corners and faces within a pixel radius, best kind first; the 3D snap kinds. | [`snapping.rs`](../../crates/graphite-ui-3d/src/snapping.rs) |

## Planning, streaming and snapshots

| Component | For | Module |
| --- | --- | --- |
| `Planner`, `CostModel` | Turns a scene, a view and the view core's `Budgets` into a draw list: culls chunks out of view, thins points by on-screen density and to the budget, and says what it left out. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `DrawList`, `DrawItem`, `DrawStyle`, `LineDraw`, `Coloring`, `Pass`, `PlanView` | What a frame draws: chunks in drawing order with their eye-relative placement, resolved style, line style, cuts and pick ids, for the frame size and camera planned. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `PlanStats`, `KindStats` | Elements, chunks culled and drawn, cost planned and deferred, the share of points drawn and the time planning took. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `GeometrySource`, `SourceNode`, `NodeId`, `Refine`, `MemorySource`, `SourceStyle` | Geometry loaded on demand as a tree of nodes that the planner descends by screen-space error, as jobs on the background executor, optionally with exact section loops; an in-memory source; and a streamed layer's styles. | [`source.rs`](../../crates/graphite-ui-3d/src/source.rs) |
| `Geometry`, `NodeKey`, `NodeLookup`, `kind` | One node's points, lines, mesh or solid, whose caps are sliced from its triangles until the source's exact loops arrive or if they fail; a node of a streamed layer, as the viewport's `SourceCache` keys it; what the planner reads loaded nodes from; and a geometry's capability name. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `Snapshot`, `SnapshotContent` | `Viewport3d::snapshot` draws the view in full at any size, tile by tile, on an opaque or clear background: the frame alone or with the legend, scale bar and view cube drawn in, with what it left out. | [`snapshot.rs`](../../crates/graphite-ui-3d/src/snapshot.rs) |

## Renderers

| Component | For | Module |
| --- | --- | --- |
| `Renderer`, `RAY_MARCH` | The drawing seam: turns a `RenderRequest` into a `Frame`, and reports its backend and what it can draw; the capability a renderer reduces when it ray-marches volumes only in part. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `RenderRequest`, `RenderSettings`, `Highlight` | One frame or tile of a draw list, with the pointer; the background, depth shading, the selection's tint and outline, and the GPU's upload budget and memory. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Frame`, `FrameStats`, `Pending` | A frame as BGRA pixels with its picks, plan, timings, cache use and `Quality`; a submitted frame still on its way back. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Picks`, `PickBuffer`, `Span`, `Hit` | What a pixel shows, read on demand around it or over a region: the nearest element per pixel, the ids an item owns, and the item, index and depth found. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Cancel`, `EyeDome` | The flag raised when a newer request supersedes a render, and depth shading. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `WgpuRenderer` | The default renderer, on the shared `GpuContext` or one you pass; frames are read back as images because GPUI cannot composite a foreign texture. | [`gpu.rs`](../../crates/graphite-ui-3d/src/gpu.rs) |
| `SoftwareRenderer` | The multi-threaded CPU renderer: the fallback, and the reference the GPU's output is tested against. | [`software.rs`](../../crates/graphite-ui-3d/src/software.rs) |
| `RenderBackend`, `CpuReason`, `RENDERER_VAR` | Re-exported from the view core: the backend in use or why frames are on the CPU; and the variable, `GRAPHITE_3D_RENDERER`, that forces `gpu` or `cpu`. | [`backend.rs`](../../crates/graphite-ui-3d/src/backend.rs) |

## B-rep adapter

Crate `graphite-ui-occt`, optional and outside the workspace, links the LGPL
Open CASCADE kernel: [B-rep guide](../guides/viewport-3d-brep.md).

| Component | For | Module |
| --- | --- | --- |
| `Body`, `OcctError` | An immutable kernel shape read from STEP or BREP: meshing, edges, vertices, exact sections, bounds, booleans and the kernel's reason when one fails. | [`body.rs`](../../crates/graphite-ui-occt/src/body.rs) |
| `TopoId`, `TopoKind`, `BodyMesh`, `Outline` | A face, edge or vertex, stable across tessellations, as picks carry it; one level's faces; a section outline with the face it cuts. | [`body.rs`](../../crates/graphite-ui-occt/src/body.rs) |
| `Origin`, `Operand`, `Change` | Where a boolean result's face came from by kernel history: the input body and face, and whether it was kept, modified (with a part per piece) or generated. | [`body.rs`](../../crates/graphite-ui-occt/src/body.rs) |
| `BodySource`, `Part`, `Levels` | A body's faces or edges as a `GeometrySource` whose levels halve the chord tolerance, answering `section` and `locate` exactly. | [`source.rs`](../../crates/graphite-ui-occt/src/source.rs) |
