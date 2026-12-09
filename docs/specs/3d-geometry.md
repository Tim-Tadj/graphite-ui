# Spec: 3D geometry, planning and tools

Decision and rejected alternatives: [ADR 0001](../adr/0001-3d-geometry.md).
Shared types are specified once in [view-core](view-core.md) and cited here by id (`I4`, `S5`). Each phase ships alone; efforts are rough. Performance figures are targets to confirm in `tests/timings.rs`, on the GPU unless stated.

## Rules for every phase

- G1. Every kind, style and pass is drawn by both `WgpuRenderer` and `SoftwareRenderer` from the same `DrawList`.
- G2. Nothing is skipped, reduced or deferred without an entry in `FrameStats` or `Quality`.
- G3. No wgpu, kernel, tile-provider, projection or file-format type appears in the public API of `graphite-ui-3d`, and only wgpu is a dependency.
- G4. Geometry is immutable behind `Arc`; a change is a new value that shares unchanged chunks.
- G5. Every world position in the public API is `DVec3`; `f32` is used only for offsets from a geometry origin.
- G6. No lock-in (R2 to R4): controllers, tools, bindings, pick, snap, LOD and budget policies, renderers, overlays and components are replaceable defaults on public API only.
- G7. Each phase adds its rows to the parity table (P1.28) and keeps earlier rows green.
- G8. Public enums and option structs that will grow are `#[non_exhaustive]` and built through `Default` or builders.
- G9. Long work is a `Job` (W1, W2): off the UI thread, with progress and cooperative cancel; `Viewport3d::new` alone gives a working viewport (R5).
- G10. The library ships interfaces and components that serve several domains; domain specifics stay in applications or optional adapter crates.

## Phase 1: foundation (4 to 5 weeks)
Ships: millimetre precision at any origin, chunked point clouds, the planner, quality reporting, the camera and controller seam, jobs, snapshots.
Risks: the one breaking release; pick-span bookkeeping; cost-model tuning; overlays drawn outside GPUI for snapshots.

- P1.1. `Camera` is a pose (`DVec3` eye, orientation) and a perspective or orthographic projection; it assumes no orbit target and no world up.
- P1.2. Navigation is a `CameraController<Camera>` (N1 to N3) that may query picks and bounds; `Orbit` is the default and any other is set at run time.
- P1.3. Every geometry has `origin: DVec3` and stores `f32` offsets from it; `from_world` constructors take `DVec3` and choose the origin.
- P1.4. A layer has `transform: DAffine3`; changing it, visibility, opacity or style re-plans without any upload.
- P1.5. Two points 1 mm apart at (500 000, 6 000 000, 100), and at Earth-centred magnitudes, resolve to distinct, correct pixels on both renderers.
- P1.6. Depth is reversed-z with near and far fitted to the visible bounds each frame, so a site and a planet fit one scene.
- P1.7. `Scene` gives each layer a `LayerId` that survives reordering; layers are read, changed, removed and reordered by id or index.
- P1.8. A layer has `name`, `group`, `visible`, `reference`, `pickable`, `opacity`, `clipped`, `transform`, content and style.
- P1.9. `Attribute` (name, values, cached range) replaces `ScalarField`, and `ColorBy` (`Uniform`, `Own`, `Height`, `Attribute`) replaces `PointColor`.
- P1.10. The break is clean: every replaced name and signature is removed in this phase, with no deprecated alias or shim.
- P1.11. `Ramp` gains custom stops and reaches renderers as a 256-entry table; `Scene::legend` reports any ramp-coloured layer.
- P1.12. `Content` is `#[non_exhaustive]`.
- P1.13. `PointCloud::new` splits points spatially into chunks of at most 65 536 with bounds; `from_chunks` takes pre-chunked data without copying.
- P1.14. Points are shuffled within a chunk, deterministically, so any prefix is a uniform subsample; public indices stay the caller's.
- P1.15. `PointCloud::append` returns a cloud sharing every existing chunk, so a growing cloud uploads only what is new.
- P1.16. `plan(scene, camera, size, budget, capabilities, mode)` is pure, deterministic and free of GPU types.
- P1.17. A `DrawList` holds the view, the section planes, draw items, pick spans, `PlanStats` and `Quality`.
- P1.18. A draw item names layer, geometry, chunk, LOD, pass, eye-relative matrix, resolved style, pick base and selection mask.
- P1.19. Chunks outside the frustum are culled by bounds; a point chunk's prefix length follows its projected area and a set density per pixel.
- P1.20. The budget is in cost units with a unit cost per kind; the `Pacer` (Q4) learns cost units per millisecond and a `BudgetPolicy` (Q5) sets what a frame may spend.
- P1.21. `Interactive` plans fit that budget; `Rested` plans are complete up to an optional cap; densities and error thresholds are `LodPolicy` fields (Q6); planning 10 000 chunks takes under 1 ms.
- P1.22. `RenderRequest` carries `Arc<DrawList>`; a `Renderer` declares `Capabilities` (Q7) per kind and mode, and `Viewport3d::with_renderer` installs any.
- P1.23. Uploads are cached per geometry identity and chunk, shared by every layer showing it, and evicted under `ViewportOptions::gpu_memory_bytes`.
- P1.24. Uploads per frame are bounded; chunks still waiting are drawn at the LOD already present and counted.
- P1.25. `FrameStats` reports, per kind, elements submitted and drawn; chunks total, culled and drawn; plan and upload time; cache bytes; deferred cost.
- P1.26. `Quality` (Q1) lists degradations as layer, what (`Reduced`, `Deferred`, `Pending`, `Unsupported`) and cause (`CpuBackend`, `GpuLimit`, `Budget`, `Source`, `Capability`).
- P1.27. `Viewport3d::quality` returns the report and `ViewportEvent::QualityChanged` fires on change (Q2); a moving-view subsample is only a statistic.
- P1.28. A table of golden scenes renders on both backends; images agree within a pixel tolerance and picks at sample pixels are equal.
- P1.29. Without a hardware adapter the GPU half of the table is reported as skipped, never as passed.
- P1.30. The wgpu device, staging pool and pipelined readback are the shared `GpuContext` (U1 to U3), which an application may supply or bypass.
- P1.31. `Viewport3d::snapshot(SnapshotOptions)` (X1) returns a `Job` of an image of any size from a rested plan, tiled if need be, stating its backend and `Quality`.
- P1.32. Content is the 3D frame only (default), or composited with legend, scale bar, view cube and text labels drawn from the overlays' data; other GPUI children are listed as left out.
- P1.33. A layer's content is one geometry or a `GeometrySource`; phase 1 fixes the trait (asynchronous `children`, `load` and `locate` as `Job`s, wanted nodes, `Pending`) and ships an in-memory source, so a streamed source is opt-in and needs no later interface change.
- P1.34. Default budgets assume in-memory data: clouds to about 50 million points, meshes to a few million triangles; the application chooses streaming from disk per layer.

## Phase 2: line work and navigation (3 to 4 weeks)
Ships: CAD-style lines, map and first-person controllers, a clock and frame hook, adaptive grid, scale bar, view cube, bookmarks, layer panel.
Risks: dash parity between renderers; what a scale bar means in perspective; controller feel; pinch events in GPUI differ by platform.

- P2.1. `LineSet` holds polylines and independent segments, each with an optional caller `u64` id; a pick reports polyline, segment and id.
- P2.2. Width is in logical pixels or world units; dashes are up to four on and off lengths in either unit, continuous along a polyline.
- P2.3. Joins and caps are round; either end can carry an arrowhead; lines are biased towards the eye so edges do not fight faces.
- P2.4. Builders tessellate arcs, circles, Béziers and splines to a chord tolerance in world units, at construction.
- P2.5. Line sets are chunked at 16 384 segments or fewer and never subsampled; sub-pixel chunks are dropped, lines over budget deferred and reported.
- P2.6. Width, dashes and arrowheads match between renderers within the parity tolerance.
- P2.7. `Map` controller: pans the ground under the cursor, zooms to the cursor, tilts and rotates; with tilt locked and an orthographic camera it is 2.5D.
- P2.8. `FirstPerson` controller: moves with keys and looks with the pointer at a set speed and eye height; ground following uses scene queries.
- P2.9. Controllers swap at run time without a jump; an application's own (globe, turntable, follow, game pad) uses the same trait.
- P2.10. The viewport has a `Clock` (F1): `set_time`, play, pause and rate, reported by `ViewportEvent::TimeChanged`.
- P2.11. A `FrameHook<Space3d>` (F2) runs before each plan with the clock and may change transforms, instances, visibility, style and camera; frames continue while it asks.
- P2.12. `fly_to(camera, duration)` is a `Transition` (N4) along the shortest arc, interrupted by input; `look`, `fit` and the view cube use it.
- P2.13. `ViewportOptions::grid` draws a grid on a plane the application sets, stepped by `nice_steps` (C3), 8 to 80 pixels apart by default, fading between steps.
- P2.14. The grid is derived geometry: a reference layer that is not picked or fitted, identical on both renderers.
- P2.15. The scale bar is the shared `ScaleBar` (C1) with a round length and the application's unit; in perspective it measures at the focus depth and says so.
- P2.16. The view cube replaces the axis gizmo: 26 views, drag to orbit, the application's axis labels; it reads and sets only the camera, and like every overlay it can be removed (C2).
- P2.17. A `Bookmark` is plain data (name, camera, time, sections, hidden layers), captured and applied animated; it and `Camera` have serde behind a feature.
- P2.18. `LayerPanel` shows layers as a tree by group path; a row has a visibility toggle, kind icon, legend swatch and a degradation mark with its reason.
- P2.19. Rows select with Ctrl and Shift through `Selection`; opacity and colour-by are edited for the selection through `Viewport3d::update_scene`, and changes are emitted.
- P2.20. Controllers consume action ids (`view.orbit`, `view.pan`, `view.zoom`, `view.look`, `view.move`, `view.pivot`) from `InputBindings` (I1 to I3), never raw buttons.
- P2.21. An `InputPreset` (I4) is bindings, shortcuts and a controller: `Cad` (default; the AutoCAD, Revit and Fusion family), `Blender`, `Map` (Google Earth, Cesium), `Game` (Unity and Unreal fly-through).
- P2.22. Key actions are commands with shortcut lists (K1 to K4), so rebinding, palette and menus cover them; pointer bindings are edited per viewport (I5).
- P2.23. `point_at(pixel)` gives the world point under a pixel from the last frame's pick tile, which carries depth, with one bounded tile read on a miss; navigation never renders.
- P2.24. A controller keeps a pivot, a `DVec3` separate from the camera pose; orbit turns the pose about it without re-centring the view, and a marker shows it while orbiting.
- P2.25. Trackpads are told from wheels by the `DeviceClassifier` (I6); Ctrl with scroll as pinch is a default binding (I7), not code.
- P2.26. `MotionInput` (I8) feeds six-axis motion and device buttons to the active controller, for 3D mice; the library ships no device driver.
- P2.27. Pivot at press: the point under the cursor in `Cad`, `Map` and `Game`, the view focus in `Blender`; options are cursor, selection centre, focus and a fixed point.
- P2.28. On a miss the pivot is the selection centre if on screen, else the last pivot if on screen, else the cursor ray at the depth of the visible bounds' centre.
- P2.29. Zoom keeps the point under the cursor fixed and moves a fraction of the distance to it per step, so it neither stalls far away nor passes through the surface.
- P2.30. Over empty space zoom uses the last anchor's depth; it stops at a minimum distance tied to the fitted near plane; orthographic zoom scales about the same point.
- P2.31. Pan keeps the grabbed point under the cursor at its picked depth, alike in perspective and orthographic; `Map` slides it on the ground and caps the rate near the horizon.
- P2.32. Orbit is a turntable about the application's up axis: no roll, elevation clamped at the poles, heading kept as state so pole views do not spin; `Trackball` is an option.
- P2.33. `Map` clamps tilt between top-down and short of the horizon, keeps the eye above the ground beneath it and resets to north-up; `FirstPerson` clamps pitch.
- P2.34. Focus (double-click, or F over a point) sets the pivot and flies to centre it, framing the picked element; fits set the pivot to the bounds' centre; nothing else re-centres.
- P2.35. Transition time (250 ms), inertia (on only in `Map`) and key, fly and zoom speeds scaled by distance to the pivot or height above ground are binding and controller options (N5, N6).
- P2.36. Switching projection keeps the framing at the pivot's depth; controller maths is `f64` on the pose, tested by orbiting pivots at UTM and Earth-centred magnitudes without jitter.

## Phase 3: surfaces (5 to 7 weeks)
Ships: lit, textured meshes with edges and picking, instances, dynamic layers, terrain grids, TINs, transparency.
Risks: CPU rasteriser and texture-sampling speed; edge z-fighting; cracks between terrain LODs; texture memory.

- P3.1. `Mesh` is indexed triangles with optional normals, UVs, vertex colours and attributes per vertex or face; missing normals are computed, split at a crease angle.
- P3.2. Face groups map triangle ranges to caller `u64` ids; a pick reports triangle, group id, position and normal.
- P3.3. A `Texture` is an immutable image behind `Arc` (RGBA8, or one channel as `u8` or `f32`), mipped on upload and counted in the memory budget.
- P3.4. `ColorBy::Texture` samples through UVs, a one-channel texture through a `Ramp`; filtering matches between renderers within the parity tolerance.
- P3.5. A surface chunk carries up to four texture slots, each with a UV scale and offset and an opacity, blended in order.
- P3.6. A `Drape` projects a texture onto chosen surface layers through an `f64` affine of two world axes; non-planar cases supply UVs instead.
- P3.7. `MeshStyle` sets `ColorBy`, shading (`Flat`, `Smooth`, `Unlit`), edges (`None`, `Feature`, `Boundary`, `All`), edge colour and width.
- P3.8. Edges are derived line chunks cached per mesh; lighting is one headlight and a hemisphere ambient term, two-sided, the same formula in both renderers.
- P3.9. Meshes are chunked at 65 536 triangles or fewer; `Mesh::with_lods` takes coarser levels from the caller, picked by screen-space error; the library does not simplify.
- P3.10. A layer may carry instances, `DAffine3` transforms with caller ids, sharing one upload; a pick reports the instance; changing them uploads only the table.
- P3.11. A layer marked `dynamic` has replaced chunks rewritten in place; target: 100 000 elements replaced per frame at 60 Hz.
- P3.12. Mesh chunks over an interactive budget are deferred largest-on-screen first and drawn when the view rests.
- P3.13. A TIN is a `Mesh` coloured by `ColorBy::Height` or an attribute.
- P3.14. `HeightGrid` is an origin, a spacing, dimensions and `f32` heights with NaN as a hole, tiled at 128 cells a side with bounds and an error per level.
- P3.15. A tile's level is a power-of-two stride chosen by screen-space error; skirts hide cracks between levels.
- P3.16. `HeightStyle` sets `ColorBy`, vertical exaggeration and edges; a pick reports cell and interpolated position; 8192 by 8192 stays interactive.
- P3.17. Opaque surfaces and points share one depth buffer and pick target; eye-dome shade applies to point pixels only.
- P3.18. A layer with opacity below one is drawn with weighted blended transparency and can be picked; the nearest fragment wins.
- P3.19. `SoftwareRenderer` rasterises in tiles on every core with the same shading and sampling; target: one million triangles at 1920 by 1080 in under 250 ms on eight cores. Parity rows: flat, smooth and textured meshes, all edge modes, instances, terrain with holes and mixed levels, overlapping transparent layers.

## Phase 4: streamed sources (3 to 4 weeks)
Ships: one streaming mechanism for map tiles, terrain, huge clouds and refinable geometry.
Risks: cache thrash; request storms while flying; popping; slow or failing sources.

- P4.1. A `GeometrySource` (P1.33) is a tree of nodes, each with `f64` bounds, a geometric error and content of any kind; this phase adds the tree planner.
- P4.2. The source answers `children(node)` and `load(node)` as `Job`s; the library never learns where data comes from.
- P4.3. A node replaces its parent or adds to it, so quadtree terrain, octree clouds and tolerance levels are the same tree.
- P4.4. The planner descends while a node's error projects above a pixel threshold, within budget, and states wanted nodes nearest and largest first.
- P4.5. Loaded nodes are held by `SourceCache` (W3 to W6) under a byte budget, least recently drawn evicted first; a parent stays until its replacements are present.
- P4.6. Requests in flight are bounded and cancelled when unwanted; missing nodes are reported `Pending`, failed ones `Reduced` with cause `Source`.
- P4.7. Picks, snaps, selection and sections work on loaded nodes and report node and caller ids; a snapshot waits for wanted nodes or states what is missing.
- P4.8. A source is told the clock and may invalidate nodes, so live and time-varying data re-request only what changed.
- P4.9. A source may answer `section(plane)` with exact loops (P6.6) and `locate(id)` with bounds, for `fit` and selection over unloaded nodes.
- P4.10. Sample sources live in `examples`, not the library: an octree over a point cloud, a folder of terrain and image tiles. Target: flying over a million-node tree stays interactive; parity rows use a deterministic in-memory source.

## Phase 5: selection and measurement (about 3 weeks)
Ships: selection sets, box and lasso selection, the tool and snap interfaces, distance, area and angle tools.
Risks: region selection over 100 million points; snapping rules across kinds.

- P5.1. `Pick` is `LayerId`, an `Element` (point, segment, glyph, face, cell, voxel or cap), instance, caller id, a `DVec3` position and an optional normal; a `PickPolicy` (S4) chooses among candidates.
- P5.2. A `SelectionSet` holds elements per layer as compact index ranges, and whole layers (S3); the scene holds it, the application may set it, and changes are events.
- P5.3. The `SelectionPolicy` (S1) drives it: by default click replaces, Ctrl toggles and Shift adds, for clicks and regions; `SelectGranularity` chooses element, group, instance or layer.
- P5.4. Selected elements show a tint and an outline in theme tokens, on both renderers.
- P5.5. Region selection takes a rectangle or lasso and is geometric: chunk bounds first, then elements, in parallel, as a `Job`.
- P5.6. `Containment` (S2) is `Inside`, `Touching` or `Directional`; the default is `Directional`: left to right is `Inside` (window), right to left `Touching` (crossing).
- P5.7. `Occlusion::VisibleOnly` keeps elements whose ids appear in the frame's picks; the GPU copies back only the tiles the region covers.
- P5.8. Region selection gives the same set on both backends; target: a lasso over 100 million points in under one second.
- P5.9. Tools implement `Tool<Space3d>` (T1 to T3) and receive input before the controller; `view.cancel` (T4) cancels the gesture, then the tool, then the selection, never the camera.
- P5.10. A tool contributes overlay layers, drawn after resolve with optional x-ray, and GPUI children with world anchors.
- P5.11. `Viewport3d::snap_at(position, kinds)` returns the best `Snap` in a pixel radius through the `SnapResolver` (S6): point, vertex, end, middle, on edge, on face, grid crossing.
- P5.12. Snaps are computed from scene geometry in `f64`, never from pixels alone; a replaceable marker shows the kind and a binding suspends snapping (S7, S8).
- P5.13. Each built-in kind is a `SnapProvider<Space3d>` (S5) in the view's ordered list; an application or source adds its own, such as arc centres, or removes ours.
- P5.14. Distance reports length and axis deltas, a polyline its total; area reports best-fit-plane and horizontal areas; angle takes three points or two edges.
- P5.15. A `Measurement` is plain `f64` data owned by the application; the library draws and edits it. Tests: a table of selection sets per region, containment and occlusion; a table of snaps; measurements exact in `f64`.

## Phase 6: sections and solids (3 to 4 weeks)
Ships: section planes and boxes on every kind, gizmos, capped solids.
Risks: open or self-intersecting input; cap triangulation; lag while dragging on large solids.

- P6.1. A `Section` is a plane or an oriented box with `keep` inside or outside, in `f64`; a scene holds up to eight clip planes and a box uses six.
- P6.2. A layer with `clipped` off ignores sections; the planner culls chunks wholly removed and marks chunks wholly kept as unclipped.
- P6.3. Both renderers discard by the same plane test, per fragment, per point and by clipping segments; picks, snaps and selection ignore clipped geometry.
- P6.4. `Solid::new` accepts a mesh only if every edge joins exactly two faces with consistent winding; otherwise it returns the reason.
- P6.5. A cap is the cross-section on a plane, loops sliced from triangles and triangulated with holes: derived mesh chunks cached per solid and plane.
- P6.6. A source that answers `section` supplies exact loops; the sliced cap is drawn until they arrive, and kept and reported if the source fails.
- P6.7. `SolidStyle` adds the cap's fill, hatch and outline to `MeshStyle`; a box section caps each of its faces.
- P6.8. Caps and their outlines can be picked, snapped to and measured; a pick names solid and section.
- P6.9. While a section moves, caps may lag and are reported `Pending`; only crossing chunks are sliced; target: one million triangles capped in under 50 ms.
- P6.10. Plane and box gizmos are tools: move, tilt, resize, rotate, snapping to axes and picked faces; sections are saved in bookmarks. Parity rows: each kind cut by a plane and by a box; nested and holed caps; a rejected open mesh.

## Phase 7: exact-geometry adapter (4 to 6 weeks)
Ships: the optional crate `graphite-ui-occt`, a reference adapter from a B-rep kernel to the generic interfaces; the viewport gains no modelling feature.
Risks: OCCT is LGPL-2.1 with an exception; C++ toolchain and a prebuilt OCCT on Windows; tens of megabytes of DLLs; booleans failing on dirty imports; shim upkeep.

- P7.1. The viewport's side is generic and already present: caller ids, tolerance levels in a `GeometrySource`, `section`, `SnapProvider`, `Job`.
- P7.2. `graphite-ui-occt` is a separate crate, `MIT OR Apache-2.0`, outside default members; nothing depends on it, and any kernel can implement the same traits.
- P7.3. It reaches OCCT through a narrow `cxx` shim of its own, linked dynamically to a pinned OCCT found through `OCCT_ROOT` or vcpkg.
- P7.4. Cargo never downloads or builds OCCT, no LGPL crate enters the dependency graph, and a missing OCCT fails the build with the steps to install it.
- P7.5. A `Body` wraps an immutable kernel shape; each face, edge and vertex has a `TopoId` that is stable across re-tessellation.
- P7.6. As a source, a body yields a `Solid` with a face group per face, a `LineSet` with a polyline per edge and vertex points, each tagged with its `TopoId`.
- P7.7. Levels halve the chord tolerance and re-mesh only faces that change; adjacent faces share edge points, so a closed body passes `Solid::new`.
- P7.8. `section` returns the kernel's exact plane section, each outline tagged with the face it cuts; `Body::resolve` maps picks and selections to `TopoId`s and back.
- P7.9. `union`, `subtract` and `intersect` pass straight to the kernel and return a `Job` of a new body or the kernel's reason; inputs are never changed.
- P7.10. Through a boolean, ids follow kernel history: a modified face keeps its id, split pieces keep it with a part index, generated faces record their parents.
- P7.11. STEP and BREP reading is the adapter's; feature history, sketches and other modelling are the application's.
- P7.12. Tests: a table of booleans (disjoint, touching, coplanar, tangent, nested) checking volume, validity and ids; a pick-to-topology round trip. CI builds and tests the adapter on Windows MSVC; parity rows use only its `Solid` and `LineSet` output, so both renderers draw the same chunks.

## Phase 8: glyphs (1 to 2 weeks)
Ships: vector fields as instanced arrows.
Risks: clutter and cost at high instance counts.

- P8.1. `GlyphSet` is positions, vectors and attributes in chunks with bounds, shuffled so the planner thins by prefix under a density and cost budget.
- P8.2. `GlyphStyle` sets shape (arrow, cone, line arrow, sphere), `ColorBy`, size in world units or pixels, and length from magnitude with a scale and clamps.
- P8.3. Glyphs are lit, written to depth and picked per instance; `ColorBy::Magnitude` colours by vector length and the legend reports it. Target: one million glyphs interactive. Parity rows: each shape, both size units, thinned and complete.

## Phase 9: volumes (4 to 6 weeks)
Ships: slices, isosurfaces and ray-marched scalar grids.
Risks: 3D texture and memory limits; extraction time; CPU ray-marching speed.

- P9.1. `Volume` is dimensions, spacing and `u8`, `u16` or `f32` values, with NaN or a set value as no-data.
- P9.2. Volumes are bricked at 32 voxels a side with a range per brick and a mip pyramid; `VolumeStyle` is `Slices`, `Iso` or `RayMarch`.
- P9.3. Slices are axis-aligned or oblique planes coloured through a ramp; full parity.
- P9.4. Isosurfaces are extracted per brick as a `Job`, cached per level, skipping bricks whose range excludes it; progress is drawn and reported `Pending`.
- P9.5. Extracted surfaces are mesh chunks: lit, picked, sectioned and identical on both renderers.
- P9.6. A `TransferFunction` is a ramp with an opacity curve over a value range.
- P9.7. The GPU ray-marches front to back with early termination, empty-brick skipping and a jittered start; rays end at opaque depth and respect sections.
- P9.8. While the view moves the GPU marches at half resolution with a longer step, and refines at rest.
- P9.9. A volume over the memory budget or texture limit is drawn from a coarser mip and reported `Reduced` with cause `GpuLimit`.
- P9.10. On the CPU a rested ray-march runs at a quarter of the pixels or fewer within a time cap; a moving view shows the box, slices and isosurfaces only.
- P9.11. Both CPU reductions are reported `Reduced` with cause `CpuBackend` and the factor; a test asserts `Quality` is never empty for them.
- P9.12. A ray-march pick is the first sample where accumulated opacity passes one half; it reports voxel and value. Target: a 512 cubed volume interactive. Parity rows: slices and isosurfaces exact; ray-march at the CPU's resolution with a wider tolerance.

## Input presets

Each column is an `InputPreset` value (I4); every cell is a binding or shortcut an application may change.

| Action | `Cad` (default) | `Blender` | `Map` | `Game` |
| --- | --- | --- | --- | --- |
| Orbit | Shift+MMB drag; LMB drag if no tool claims it | MMB drag | RMB, MMB or Ctrl+LMB drag: tilt and heading | Alt+LMB drag |
| Pan | MMB drag; RMB drag | Shift+MMB drag | LMB drag grabs the ground | MMB drag |
| Zoom | Wheel; Ctrl+MMB drag | Wheel; Ctrl+MMB drag | Wheel; double-click LMB | Wheel; Alt+RMB drag |
| Move and look | none | none | none | RMB held to look; W A S D; Q and E down and up; Shift faster |
| Fit all | Double-click MMB; Home | Home | Home | Home |
| Fit selection | F | Numpad . | F | F |
| Set pivot, fly to point | Double-click LMB | Alt+MMB click | none | Double-click LMB |
| Standard views | Ctrl+1 to Ctrl+7; view cube | Numpad 1, 3, 7, Ctrl for opposite; 5 projection | N north up; U top down | View cube |
| Trackpad | Two fingers pan, Shift orbits, pinch zooms | Two fingers orbit, Shift pans, pinch zooms | Two fingers pan, pinch zooms, Shift tilts | As `Cad` |
## Use-case coverage

| Use case | Geometry | Data flow | Navigation | Left to the application or an adapter |
| --- | --- | --- | --- | --- |
| Maps and globes | Textured `Mesh` or `HeightGrid` tiles, `Drape`, `Lines` | Quadtree `GeometrySource`, fitted depth, `f64` origins | `Map`; a globe controller | Tile providers, projections, ellipsoid maths |
| CAD and BIM | `Solid`, `Lines`, instances, caller ids | Tolerance levels, `section`, `Job` | `Orbit`, view cube | Kernel (`graphite-ui-occt`), IFC, modelling |
| Point clouds and survey | `Points`, `Lines`, TIN | `append`, octree source | `Orbit`, `Map` | LAS and E57 readers, classification |
| Scientific visualisation | `Volume`, `Glyphs`, attributes and ramps | Clock, source told the time | `Orbit` | Solvers and their formats |
| Robotics, simulation, twins | Instances, `dynamic` layers | `FrameHook`, transforms without upload | Any; follow camera in a hook | Kinematics, transport, recording |
| Product and model viewers | Textured, lit `Mesh` | Static scene, `with_lods` | `Orbit`, turntable hook | glTF loaders; no PBR materials |
| Architectural walkthroughs | Textured `Mesh`, `Solid`, sections | Source tree for large models | `FirstPerson` | Collision and navigation rules |

## Library or example

| `graphite-ui-3d` | Example, application or adapter |
| --- | --- |
| Kinds, textures, styles, planner, both renderers | File loaders, tile providers, sample sources |
| `GeometrySource`, `Renderer`; from `graphite-ui-view`: `CameraController`, `Tool`, `SnapProvider`, `FrameHook`, `Job`, the policies | Projections and datums; globe navigation |
| Controllers and presets; view cube, scale bar, grid, `LayerPanel`, measurement, snapping, gizmos, region selection, bookmarks, snapshots | Kernels and modelling (`graphite-ui-occt` as reference); storing bookmarks, selections and measurements; simplification |

