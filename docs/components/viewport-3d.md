# 3D viewport

`graphite-ui-3d` adds one component to the library: a viewport for point
clouds of millions of points, with lines for grids, axes and boxes, in the
library's theme tokens. Frames are drawn with wgpu, or on the CPU when no
GPU can, and the viewport says which. Which parts to use and how to wire them:
[3D viewport guide](../guides/viewport-3d.md). Modules are under
[`crates/graphite-ui-3d/src`](../../crates/graphite-ui-3d/src).

![3D viewport](../images/viewport-light.png)

Dark: [`viewport-dark.png`](../images/viewport-dark.png). Example:
[`examples/viewport.rs`](../../crates/graphite-ui-3d/examples/viewport.rs), a
point-cloud inspector with layers, colour modes, picking and callouts.

```mermaid
flowchart LR
    host[application view] -->|Scene, ViewportOptions| viewport[Viewport3d]
    host --> pane[ViewportPane]
    pane --> viewport
    viewport -->|RenderRequest| renderer[WgpuRenderer<br/>or SoftwareRenderer]
    renderer -->|Frame| viewport
    viewport -->|ViewportEvent| host
```

## Viewport and events

| Component | For | Module |
| --- | --- | --- |
| `Viewport3d`, `ViewportOptions` | The entity that owns the camera, turns input into camera moves, keeps one render in flight off the UI thread and shows the latest frame. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportPane` | The element that shows a viewport with GPUI children laid over it, and a "CPU rendering" badge, with the reason as a tooltip, unless `ViewportOptions::backend_badge` is off. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportEvent`, `Pick` | Camera changes, picked and hovered elements, presented frames, the renderer chosen or lost. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `rgb` | A palette colour as a layer or background `Rgb`. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `axis_colors` | The theme's X, Y and Z tones, for `LineSet::axes` and the gizmo. | [`overlay.rs`](../../crates/graphite-ui-3d/src/overlay.rs) |

## Scene

| Component | For | Module |
| --- | --- | --- |
| `Scene`, `Layer`, `Content` | Named layers with visibility; a layer's `Content` is points or lines. Geometry is shared, so a scene clones cheaply. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointCloud`, `ScalarField` | Positions with optional colours and named per-point values, each with its range. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointStyle`, `PointColor`, `Ramp`, `Legend` | How a layer sizes and colours points, the colour ramps, and what a ramp-coloured layer's legend shows. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `LineSet`, `LineStyle` | Segments, with builders for grids, axes, polylines and bounding boxes. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `Aabb`, `Rgb` | An axis-aligned bounding box with its centre and radius; a colour as three bytes. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |

## Camera

| Component | For | Module |
| --- | --- | --- |
| `Camera`, `Projection`, `StandardView` | A Z-up orbit camera, perspective or orthographic, with the standard views. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |
| `Projector`, `Ray` | A camera resolved for one viewport size: world to pixels and back, and the ray through a pixel, for picking and overlays. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |

## Renderers

| Component | For | Module |
| --- | --- | --- |
| `Renderer` | The drawing seam: turns a `RenderRequest` into a `Frame`, and reports its backend. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `RenderRequest`, `RenderSettings` | What one frame draws: scene, camera, size, scale, point stride and pointer; and the background and depth shading. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Frame`, `FrameStats`, `Pending` | A frame as BGRA pixels with its picks and timings; a submitted frame still on its way back. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Picks`, `PickBuffer`, `Span`, `Hit` | What a pixel shows, read on demand around it: the nearest element per pixel, the ids a layer owns, and the layer, index and depth found. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `Cancel`, `Pacer`, `EyeDome` | The flag raised when a newer request supersedes a render; the choice of how many points an interactive frame draws; and depth shading. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `WgpuRenderer` | The default renderer, on DX12, Vulkan, Metal or GL; frames are read back as images because GPUI cannot composite a foreign texture. | [`gpu.rs`](../../crates/graphite-ui-3d/src/gpu.rs) |
| `SoftwareRenderer` | The multi-threaded CPU renderer: the fallback, and the reference the GPU's output is tested against. | [`software.rs`](../../crates/graphite-ui-3d/src/software.rs) |
| `RenderBackend`, `CpuReason`, `RENDERER_VAR` | The GPU adapter and API in use, `Undecided` before the first frame, a `Custom` renderer, or why frames are on the CPU: no adapter, a software adapter, a failed or lost device, GPU memory exhausted, or forced; and the name of the variable, `GRAPHITE_3D_RENDERER`, that forces `gpu` or `cpu`. | [`backend.rs`](../../crates/graphite-ui-3d/src/backend.rs) |
