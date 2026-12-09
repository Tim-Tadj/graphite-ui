# 3D viewport

`graphite-ui-3d` adds one component to the library: a viewport for point
clouds of millions of points, with lines for grids, axes and boxes, in the
library's theme tokens. Frames are drawn with wgpu, or on the CPU when no
GPU can, and the viewport says which. Modules are under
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

## Which one

| Need | Use |
| --- | --- |
| Show a point cloud or line work in 3D | `Viewport3d` over a `Scene` |
| Buttons, legends or labels over the view | `ViewportPane` children |
| A label pinned to a world position | `ViewportPane::anchor` |
| React to clicks and hover on points | `ViewportEvent::Picked` and `Hovered` |
| Charts of 2D data | `chart`, see [data display](data-display.md) |
| Know whether frames are on the GPU | `Viewport3d::backend` and `ViewportEvent::BackendChanged` |
| Test the CPU fallback | `GRAPHITE_3D_RENDERER=cpu`; `gpu` also accepts a software adapter |
| A different drawing backend | implement `Renderer`, see [theming](../THEMING.md) |

## Parts

| Component | For | Module |
| --- | --- | --- |
| `Viewport3d`, `ViewportOptions` | The entity that owns the camera, turns input into camera moves, keeps one render in flight off the UI thread and shows the latest frame. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportPane` | The element that shows a viewport with GPUI children laid over it, and a "CPU rendering" badge, with the reason as a tooltip, unless `ViewportOptions::backend_badge` is off. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportEvent`, `Pick` | Camera changes, picked and hovered elements, presented frames, the renderer chosen or lost. |
| `RenderBackend`, `CpuReason` | The GPU adapter and API in use, or why frames are on the CPU: no adapter, a software adapter, a failed or lost device, GPU memory exhausted, or forced. | [`backend.rs`](../../crates/graphite-ui-3d/src/backend.rs) | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `Scene`, `Layer` | Named layers with visibility; geometry is shared, so a scene clones cheaply. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointCloud`, `PointStyle`, `PointColor`, `Ramp` | Positions with optional colours and scalar fields, and how a layer sizes and colours them. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `LineSet`, `LineStyle` | Segments, with builders for grids, axes, polylines and bounding boxes. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `Camera`, `Projection`, `StandardView` | A Z-up orbit camera, perspective or orthographic, with the standard views. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |
| `Renderer`, `Picks`, `Pending`, `EyeDome` | The drawing seam: a frame as an image, picks read on demand around a pixel, a submitted frame still on its way back, and depth shading. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs) |
| `WgpuRenderer` | The default renderer, on DX12, Vulkan, Metal or GL; frames are read back as images because GPUI cannot composite a foreign texture. | [`gpu.rs`](../../crates/graphite-ui-3d/src/gpu.rs) |
| `SoftwareRenderer` | The multi-threaded CPU renderer: the fallback, and the reference the GPU's output is tested against. | [`software.rs`](../../crates/graphite-ui-3d/src/software.rs) |
