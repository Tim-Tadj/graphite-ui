# 3D viewport

`graphite-ui-3d` adds one component to the library: a viewport for point
clouds of millions of points, surfaces, and lines for grids, axes and boxes,
placed at `f64` origins, in the library's theme tokens. Frames are drawn with wgpu, or on the CPU when no
GPU can, and the viewport says which. Which parts to use and how to wire them:
[3D viewport guide](../guides/viewport-3d.md). Modules are under
[`crates/graphite-ui-3d/src`](../../crates/graphite-ui-3d/src).

![3D viewport](../images/viewport-light.png)

Dark: [`viewport-dark.png`](../images/viewport-dark.png). Example:
[`examples/viewport.rs`](../../crates/graphite-ui-3d/examples/viewport.rs), a
site scan in UTM coordinates with a surface, layers, colour modes, picking
and callouts.

```mermaid
flowchart LR
    host[application view] -->|Scene, ViewportOptions| viewport[Viewport3d]
    host --> pane[ViewportPane]
    pane --> viewport
    input[GPUI input] --> tools[ToolStack] -->|passed| router[InputRouter] --> orbit[Orbit]
    orbit -->|Camera| viewport
    viewport -->|RenderRequest| renderer[WgpuRenderer<br/>or SoftwareRenderer]
    renderer -->|Frame| viewport
    viewport -->|ViewportEvent| host
```

## Viewport and events

| Component | For | Module |
| --- | --- | --- |
| `Viewport3d`, `ViewportOptions` | The entity that owns the camera, routes input through tools and bindings to its controller, keeps renders in flight off the UI thread and shows the latest frame; it implements `ViewInfo`. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportPane` | The element that shows a viewport with GPUI children laid over it, and a "CPU rendering" badge, with the reason as a tooltip, unless `ViewportOptions::backend_badge` is off. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportEvent`, `Pick`, `Element` | Camera changes, picked and hovered elements (layer id, point, segment or triangle, world position), presented frames, quality changes, unbound actions, the renderer chosen or lost. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `rgb` | A palette colour as a layer or background `Rgb`. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `axis_colors` | The theme's X, Y and Z tones, for `LineSet::axes` and the gizmo. | [`overlay.rs`](../../crates/graphite-ui-3d/src/overlay.rs) |

## Scene

| Component | For | Module |
| --- | --- | --- |
| `Scene`, `Layer`, `LayerId`, `Content` | Layers with stable ids, visibility, group, transform and pickability; a layer's `Content` is points, lines or a mesh. Geometry is shared, so a scene clones cheaply. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointCloud`, `Attribute` | `f32` offsets from an `f64` origin, with optional colours and named per-point values, each with its range. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `Mesh`, `MeshStyle`, `Shading` | Indexed triangles with smooth normals, height grids with holes, and smooth, flat or unlit shading. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointStyle`, `ColorBy`, `Ramp`, `Legend` | Point size; uniform, own, height or attribute colour for points and meshes; the ramps; and what a ramp-coloured layer's legend shows. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `LineSet`, `LineStyle` | Segments from an origin, with builders for grids, axes, polylines and bounding boxes. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `Aabb`, `Rgb` | An axis-aligned bounding box with its centre and radius; a colour as three bytes. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |

## Camera

| Component | For | Module |
| --- | --- | --- |
| `Camera`, `Projection`, `StandardView`, `turntable` | An `f64` eye and orientation, perspective or orthographic, with no target or up of its own; the standard views and the axes for a heading and elevation. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |
| `Projector`, `Ray` | A camera resolved for one frame, eye-relative in `f32` and placed per layer; world to pixels and back, and the ray through a pixel. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |

## Navigation

| Component | For | Module |
| --- | --- | --- |
| `Orbit` | The default controller: turntable orbit, pan and zoom that keep the point under the cursor, centre, fit, the standard views and the projection switch. | [`nav.rs`](../../crates/graphite-ui-3d/src/nav.rs) |
| `Space3d`, `ToolContext` | The 3D `ViewSpace`, and what a 3D tool reads: camera, frame size and hover. | [`nav.rs`](../../crates/graphite-ui-3d/src/nav.rs) |
| `presets3d`, `actions3d` | The default `cad` preset and 3D view keys, and the ids of the view and projection actions. | [`nav.rs`](../../crates/graphite-ui-3d/src/nav.rs) |

## Renderers

| Component | For | Module |
| --- | --- | --- |
| `Renderer` | The drawing seam: turns a `RenderRequest` into a `Frame`, and reports its backend. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `RenderRequest`, `RenderSettings`, `kind` | What one frame draws: scene, camera, size, scale, point stride and pointer; the background and depth shading; and a content's capability name. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Frame`, `FrameStats`, `Pending` | A frame as BGRA pixels with its picks, counts, timings and `Quality`; a submitted frame still on its way back. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Picks`, `PickBuffer`, `Span`, `Hit` | What a pixel shows, read on demand around it: the nearest element per pixel, the ids a layer owns, and the layer, index and depth found. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Cancel`, `Pacer`, `EyeDome` | The flag raised when a newer request supersedes a render; the choice of how many points an interactive frame draws; and depth shading. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `WgpuRenderer` | The default renderer, on the shared `GpuContext` or one you pass; frames are read back as images because GPUI cannot composite a foreign texture. | [`gpu.rs`](../../crates/graphite-ui-3d/src/gpu.rs) |
| `SoftwareRenderer` | The multi-threaded CPU renderer: the fallback, and the reference the GPU's output is tested against. | [`software.rs`](../../crates/graphite-ui-3d/src/software.rs) |
| `RenderBackend`, `CpuReason`, `RENDERER_VAR` | Re-exported from the view core: the backend in use or why frames are on the CPU; and the variable, `GRAPHITE_3D_RENDERER`, that forces `gpu` or `cpu`. | [`backend.rs`](../../crates/graphite-ui-3d/src/backend.rs) |
