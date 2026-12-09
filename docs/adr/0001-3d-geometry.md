# ADR 0001: one geometry architecture for the 3D viewport

Status: proposed. Requirements per phase and use-case coverage: [spec](../specs/3d-geometry.md). Shared core and the no-lock-in rule: [ADR 0003](0003-view-core.md).

## Context

`graphite-ui-3d` draws point clouds and thin lines behind a Z-up orbit camera. It is to be a general-purpose viewport: maps and globes, CAD and BIM, survey, scientific visualisation, robotics and digital twins, model viewers and walkthroughs, without a fork for any of them. That needs styled lines, glyphs, lit and textured meshes, terrain, sectionable solids, volumes, streamed data, live updates, several ways to navigate, and exact B-rep bodies whose faces can be picked. The library should offer high-level interfaces and generally useful components; domain specifics belong to applications. wgpu is the default renderer; `SoftwareRenderer` is a fallback that must stay honest and visible. Frames are read back as images, because GPUI cannot composite a foreign texture; one device and a pooled, pipelined readback serve every viewport. Positions are `f32`, which lose about 0.5 m at UTM magnitudes.

## Decision

```mermaid
flowchart LR
    app[application or adapter<br/>tiles, kernel, simulation, files] -->|GeometrySource, FrameHook| vp[Viewport3d]
    app -->|Scene: flat layers, sections, selection| vp
    ext[CameraController, Tool, SnapProvider, policies<br/>built-in or the application's] -->|public API only| vp
    vp --> derive[derived geometry<br/>caps, isosurfaces, edges, grid]
    derive --> plan[planner<br/>cull, LOD, budget, capabilities]
    plan -->|DrawList| gpu[WgpuRenderer]
    plan -->|DrawList| cpu[SoftwareRenderer]
    gpu & cpu -->|Frame, Picks, FrameStats| vp
    plan -->|Quality, wanted nodes| vp
```

1. **Seven kinds, one shape.** `Content` is `Points`, `Lines`, `Glyphs`, `Mesh`, `HeightGrid`, `Solid` or `Volume`, and is `#[non_exhaustive]`. Every geometry is immutable, behind `Arc`, split into chunks with bounds, and carries named `Attribute`s. A TIN is a `Mesh`; a `Solid` is a `Mesh` proven closed at construction; curves are tessellated into `LineSet`s by builders. Surfaces may carry UVs and `Texture`s; face groups, polylines and instances carry caller ids.
2. **Flat layers.** A `Scene` is an ordered list of layers. A layer has a stable `LayerId`, a group path for the panel, an `f64` transform, optional instances, visibility, opacity, `reference`, `pickable`, `clipped`, one style, and as content one geometry or one `GeometrySource`. The scene also holds the section set and the selection.
3. **`f64` at the boundary, `f32` inside.** Every world position that crosses the public API is `DVec3`. Geometry stores `f32` offsets from its own `f64` origin, and the planner forms eye-relative matrices in `f64`. No frame, up axis or coordinate system is assumed; depth range is fitted to what is visible, so a site and a planet both work.
4. **One styling vocabulary.** `ColorBy` (uniform, own colours, height, attribute through a `Ramp`, texture) serves every kind; ramps reach renderers as a 256-entry table. Each kind adds only its own style fields.
5. **One planner above the seam.** A pure function turns scene, camera, frame size, budget and renderer `Capabilities` into a `DrawList`: culled, LOD-resolved chunk draws tagged with a pass, an eye-relative matrix, a resolved style, a pick span and a selection mask. `RenderRequest` carries the list in place of the scene and stride. The budget is in cost units per kind; the `Pacer` measures, and a replaceable `BudgetPolicy` and `LodPolicy` decide what a frame spends and every threshold the planner reads.
6. **One streaming mechanism.** A `GeometrySource` is a tree of nodes with bounds, a geometric error and content of any kind, loaded asynchronously, in the spirit of 3D Tiles. The planner descends by screen-space error and states the nodes it wants; the shared `SourceCache` holds them under a budget. Map tiles, terrain, huge clouds and tolerance-refined bodies are all this one tree. In-memory geometry is the default and budgets assume it (clouds to about 50 million points, meshes to a few million triangles); streaming from disk is an opt-in source the application chooses. Phase 1 already ships the asynchronous trait and an in-memory source, so only the streaming tree planner waits for phase 4.
7. **Derived geometry is ordinary geometry.** Section caps, isosurfaces, feature edges and the adaptive grid are computed on the CPU above the seam, cached, and drawn as mesh or line chunks. They are therefore identical on both renderers and can be picked, snapped to and measured.
8. **Fixed pass order, shared depth.** Opaque (points, meshes, terrain, solids, caps, isosurfaces, glyphs), then edges and lines, then transparent surfaces (weighted blended, so no sorting) and ray-marched volumes ended at opaque depth, then resolve with eye-dome shade on point pixels only, then overlay layers. Sections discard fragments in both renderers by the same plane test.
9. **Honest degradation.** A renderer declares, per kind and mode, `Full`, `Reduced` or `Unsupported`. The planner turns that, GPU limits, unmet budgets and missing source nodes into the shared `Quality` report: `Viewport3d::quality`, `ViewportEvent::QualityChanged`, the badge tooltip and a mark in the layer panel. Only ray-marched volumes are `Reduced` on the CPU; everything else has full feature parity at a lower budget.
10. **Picking stays an id buffer.** Pick ids are per-frame spans assigned by the planner; a pick resolves to layer, element, instance and caller id, which is how an application maps it back to its own data, and a replaceable `PickPolicy` chooses among candidates near the pointer. Region selection is geometric and renderer-independent.
11. **No lock-in: extension points before built-ins.** Every behaviour is a replaceable default in the forms ADR 0003 defines, and an unconfigured viewport works. Navigation is a `CameraController<Camera>`; interaction is a `Tool`; snapping is an ordered list of `SnapProvider`s; selection follows a `SelectionPolicy`; per-frame change is a `FrameHook` on a `Clock`; long work is a cancellable `Job`; drawing is any `Renderer`. The shipped controllers (orbit, map, first-person) and components (view cube, scale bar, grid, layer panel, measurement, section gizmos, region selection, bookmarks) use only those public interfaces, so an application can replace or remove any of them. Controllers consume action ids from per-viewport `InputBindings`, never raw buttons; `Cad`, `Blender`, `Map` and `Game` are `InputPreset` values, and key actions are commands in the existing registry. `Cad` is the default: middle-drag pan, wheel zoom to the cursor and double-middle-click fit are shared by AutoCAD, Revit, Fusion and Inventor, middle-drag pan also by Unity and Unreal, and the left button stays free for selection, orbiting only when no tool claims it. `snapshot` returns the 3D frame alone or, on request, composited with the overlays.
12. **The pivot belongs to the controller, not the camera.** The camera is only a pose; a controller keeps a separate `f64` pivot, taken at press from the point under the cursor, read from the depth in the last frame's pick tile. Orbit turns the pose about it as a turntable without re-centring the view, zoom and pan keep the point under the cursor fixed, and only an explicit focus or fit moves the view to the pivot. This is what Fusion, Revit and Cesium do; Blender's default of orbiting the view centre is the `Blender` preset's option, not the model. With nothing under the cursor the pivot falls back to the selection, the last pivot, then the visible bounds.
13. **Live data without re-upload.** Transforms, instances, visibility and style change without touching geometry buffers; appended geometry shares existing chunks; layers marked dynamic are rewritten in place.
14. **Exact geometry is an adapter, not a feature.** The viewport has no B-rep kind and no modelling operations. A kernel plugs in through the generic interfaces: a `GeometrySource` whose levels are tessellation tolerances, caller ids as stable topology ids, an optional exact `section`, and `Job`s. One optional reference adapter, `graphite-ui-occt`, shows this for Open CASCADE, the only open kernel whose booleans survive tangent, coplanar and imported geometry and whose history lets ids follow a boolean. It uses a narrow `cxx` shim of its own, linked dynamically to a prebuilt OCCT.

### API impact

One breaking release in phase 1, a clean break with no deprecated aliases; additive afterwards. Unchanged: `PointCloud::new`, `with_colors`, `with_scalar`, the `LineSet` builders, `Layer::points`, `Layer::lines`, the `Scene` builders, `Ramp`, `Viewport3d` and `ViewportPane`. Changed: `Camera` becomes a pose and projection, with orbit state moved into the `Orbit` controller; `Pick` gains `LayerId`, an element enum and a `DVec3` position; `ColorBy` replaces `PointColor` and `Attribute` replaces `ScalarField`; `PointCloud::positions` gives way to indexed access, because storage is chunked and shuffled; `RenderRequest`, `FrameStats`, `Span` and `Hit` change for the draw list, which affects only custom `Renderer`s.

## Rejected alternatives

- **A public wgpu extension trait.** It would put wgpu types in the public API, break on every wgpu bump, have no CPU equivalent and bypass the planner, the budget and quality reporting. Custom drawing stays at the `Renderer` seam. Revisit only if a concrete kind cannot be expressed as chunks and styles.
- **A scene graph.** A flat list keeps planning, pick spans and the layer panel linear; a group path gives the panel its tree. Applications with kinematic chains or assemblies compose world transforms themselves, in a `FrameHook`, and repeat parts through instances.
- **Owning domain data.** File formats, tile providers, projection and datum libraries each bring heavy dependencies, licences and policy. The viewport takes arrays, chunks and sources; examples and adapters show loaders.
- **A streaming scheme per kind.** A point octree, a terrain quadtree and a tolerance ladder would be three caches, three budgets and three sets of bugs.
- **One camera model with modes.** An orbit target and a world up baked into the camera cannot express a globe or a walkthrough; a closed list of modes cannot express the next case.
- **Hard-wired navigation, selection, snapping or budget rules.** Each is somebody's wrong default; they are traits, data and commands with defaults instead, at the cost of a wider public surface.
- **GPU-only kinds.** They would make the fallback silently wrong, remove the reference the GPU output is tested against, and split the API by backend.
- **Stencil caps and GPU-only isosurfaces.** Stencil parity gives caps that cannot be picked, snapped to or exported, and needs a second implementation on the CPU.
- **A kernel inside the viewport, or a `Brep` kind.** Every user would pay a C++ toolchain, an LGPL dependency and tens of megabytes, and the CPU fallback could not match a kernel-specific path.
- **truck as the reference kernel.** Pure Rust, Apache-2.0, NURBS B-rep and STEP with no build friction, but its booleans are limited on tangent and coplanar input, it keeps no operation history for ids, and its last release was in 2024. It remains the obvious second adapter.
- **Mesh CSG: manifold, boolmesh, csgrs.** Manifold is robust and Apache-2.0, but results are facets: no exact faces, curves, sections or STEP, and tolerance is frozen at first tessellation. boolmesh is MPL-2.0 and young; csgrs is BSP-based and not robust. Fornjot is no longer developed; monstertruck and brepkit are too young.
- **Existing OCCT crates: opencascade-rs, cadrum.** They put LGPL-2.1 crates in the graph, compile OCCT from source or link it statically, and expose far more than an adapter needs.
- **A PBR material system.** Base-colour textures under one headlight serve inspection and engineering; physically based materials and environment lighting would double both renderers. `MeshStyle` is `#[non_exhaustive]` should that change.
- **`f64` vertex buffers, or one scene-wide origin.** `f64` attributes are not portable across wgpu backends and double memory; one origin fails when layers sit far apart.
- **Per-kind planners, and sorted transparency.** Kinds would compete for frame time without a common currency; sorting differs between renderers and breaks on intersecting surfaces.

## Consequences

- The CPU renderer gains a triangle rasteriser and texture sampling, and parity tests grow with each phase over a shared table of scenes.
- Custom `Renderer`s are rewritten against `DrawList` once, and callers of the renamed types and of `Camera` change once.
- The device, staging pool and readback, `Pacer`, `Cancel` and the input code move to `graphite-ui-view` in the same release, where the 2D canvas shares them.
- Caps, isosurfaces and source nodes lag on very large data; the lag is visible in `Quality`, never silent.
- Transparent surfaces inside a ray-marched volume composite approximately; photoreal materials are out of scope.
- Globe navigation, tile providers, projections and kernels are written by applications or adapters against the public traits.
- Users of `graphite-ui-occt` ship OCCT's DLLs and take on LGPL-2.1 duties for them; building it needs MSVC and a prebuilt OCCT, which the rest of the workspace does not. The shim and its version pin are ours to maintain.
