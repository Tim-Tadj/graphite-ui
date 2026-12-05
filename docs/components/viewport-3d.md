# 3D viewport

`graphite-ui-3d` adds one component to the library: a viewport for point
clouds of millions of points, with lines for grids, axes and boxes, in the
library's theme tokens. Modules are under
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
    viewport -->|RenderRequest| renderer[Renderer]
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
| A different drawing backend | implement `Renderer`, see [theming](../THEMING.md) |

## Parts

| Component | For | Module |
| --- | --- | --- |
| `Viewport3d`, `ViewportOptions` | The entity that owns the camera, turns input into camera moves, keeps one render in flight off the UI thread and shows the latest frame. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportPane` | The element that shows a viewport with GPUI children laid over it. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `ViewportEvent`, `Pick` | Camera changes, picked and hovered elements, presented frames. | [`viewport.rs`](../../crates/graphite-ui-3d/src/viewport.rs) |
| `Scene`, `Layer` | Named layers with visibility; geometry is shared, so a scene clones cheaply. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `PointCloud`, `PointStyle`, `PointColor`, `Ramp` | Positions with optional colours and scalar fields, and how a layer sizes and colours them. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `LineSet`, `LineStyle` | Segments, with builders for grids, axes, polylines and bounding boxes. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `Camera`, `Projection`, `StandardView` | A Z-up orbit camera, perspective or orthographic, with the standard views. | [`camera.rs`](../../crates/graphite-ui-3d/src/camera.rs) |
| `Renderer`, `SoftwareRenderer`, `EyeDome` | The drawing seam, the built-in multi-threaded CPU renderer and its depth shading. | [`render.rs`](../../crates/graphite-ui-3d/src/render.rs), [`software.rs`](../../crates/graphite-ui-3d/src/software.rs) |
