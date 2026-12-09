# 3D viewport

`graphite-ui-3d` adds one component: a viewport for point clouds of millions of
points, with lines for grids, axes and boxes, in the library's theme tokens.
Use it to inspect scans and other large 3D data, not for 2D charts (see
[data display](data-display.md)). Example:
[`examples/viewport.rs`](../../crates/graphite-ui-3d/examples/viewport.rs), a
point-cloud inspector with layers, colour modes, picking and callouts.

| Need | Use |
| --- | --- |
| Show a point cloud or line work in 3D | `Viewport3d` over a `Scene` |
| Buttons, legends or labels over the view | `ViewportPane` children |
| A label pinned to a world position | `ViewportPane::anchor` |
| React to clicks and hover on points | `ViewportEvent::Picked`, `Hovered` |
| Know whether frames are on the GPU | `Viewport3d::backend`, `ViewportEvent::BackendChanged` |
| A different drawing backend | implement `Renderer` |

## Build a scene and show it

A `Scene` is named `Layer`s: `Layer::points(name, cloud, PointStyle)` and
`Layer::lines(name, lines, LineStyle)`. Geometry sits behind `Arc`s, so scenes
clone cheaply. A `PointCloud` has positions and optionally colours and named
scalar fields; `PointColor` picks `Uniform`, the cloud's own `Rgb`, a `Height`
ramp or a `Scalar` ramp. `LineSet` has builders for `grid`, `axes`, `polyline`
and `bounding_box`; `axis_colors()` gives the theme's X, Y and Z tones and
`rgb(hsla)` turns a palette colour into the layer's `Rgb`.

```rust
let cloud = PointCloud::new(positions).with_scalar("intensity", values);
let style = PointStyle { color: PointColor::Scalar { field: "intensity".into(),
    ramp: Ramp::Viridis, range: None }, size: 2. };
let scene = Scene::new().with(Layer::points("Scan", cloud, style));
let viewport = cx.new(|cx| Viewport3d::new(scene, cx));
// in render, so overlays can sit over it:
ViewportPane::new(&viewport).anchor(glam::vec3(0., 0., 5.), graphite_ui::tag("Ridge"))
```

`graphite_ui_3d::glam` is the re-exported vector maths. `Scene::legend()` returns a `Legend` (title, ramp, range) for a ramp-coloured
layer; the viewport draws it when `ViewportOptions::legend` is on. Change the
scene later with `set_scene` or `update_scene`.

## Camera and input

The `Camera` is a Z-up orbit camera, perspective or orthographic. Left-drag
orbits; Shift-drag, middle or right drag pans; the wheel zooms;
a double-click centres on the point under it. In code: `fit`, `look(StandardView)`,
`set_projection`, `set_camera`. A `Projector` (from `camera.projector(size)`)
maps world to pixels, `unproject` and `Ray` go back; `screen_position(world)`
and `pick_at(point)` do this for the current frame.

## Events

```rust
cx.subscribe(&viewport, |this, _, event: &ViewportEvent, cx| match event {
    ViewportEvent::Picked(pick) => this.select(pick.layer, pick.index, pick.position),
    ViewportEvent::Hovered(pick) => this.hover = *pick,
    ViewportEvent::BackendChanged(backend) => this.note_backend(backend),
    _ => {}
}).detach();
```

`Picked` is a click on an element, `Hovered` the element under the pointer.
`CameraChanged` and `FramePresented(FrameStats)` report the view and each frame's
cost. `ViewportOptions` (`update_options`) holds `max_pixels`, `frame_budget_ms`,
`eye_dome`, `background`, `gizmo`, `legend`, `stats` and `backend_badge`.
While the view moves, a cloud too large for the frame budget is subsampled and
refined once it rests.

## GPU first, CPU as a reported fallback

`Viewport3d::new` draws on the GPU with wgpu (DX12, Vulkan, Metal or GL). It moves to the
CPU `SoftwareRenderer` only when it must, and always says why:

| Situation | Backend and reason |
| --- | --- |
| A hardware adapter works | GPU |
| No adapter, or only a software one (WARP, llvmpipe) | CPU: `NoAdapter`, `SoftwareAdapter` |
| The device cannot be set up, fails again once reopened, or runs out of memory | CPU: `DeviceFailed`, `DeviceLost`, `OutOfMemory` |
| `GRAPHITE_3D_RENDERER=cpu` | CPU: `Forced` |
| `GRAPHITE_3D_RENDERER=gpu` | GPU, accepting a software adapter |

The reason is in `viewport.backend()` (a `RenderBackend`; `Undecided` until the
first frame has opened the GPU or fallen back), in
`ViewportEvent::BackendChanged`, in a log warning, and in a "CPU rendering" badge
with the reason as tooltip that `ViewportPane` shows unless
`ViewportOptions::backend_badge` is off. Handle the event to show it in your own
status bar. Set `GRAPHITE_3D_RENDERER` in the environment to test the fallback;
any other value is ignored with a warning. The name is also the constant
`RENDERER_VAR`.

## Another renderer

Implement `Renderer`: draw one `RenderRequest` (scene, camera, size, `RenderSettings`)
into a `Frame` of BGRA pixels with `Picks`, off the UI thread, and return `None`
when the `Cancel` is raised. Pass it to `Viewport3d::with_renderer`. A renderer
that fills a `PickBuffer` with `Span`s per layer can answer `Hit`s, and `Pacer`
chooses how many points an interactive frame draws. The built-ins:
[`gpu.rs`](../../crates/graphite-ui-3d/src/gpu.rs) and
[`software.rs`](../../crates/graphite-ui-3d/src/software.rs).
