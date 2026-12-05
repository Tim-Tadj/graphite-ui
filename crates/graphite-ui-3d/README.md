# graphite-ui-3d

A 3D viewport for [`graphite-ui`](../graphite-ui): point clouds of millions of
points, with lines for grids, axes and boxes, in the library's theme tokens.
Screenshot and parts: [catalogue](../../docs/components/viewport-3d.md). Licensed `MIT OR Apache-2.0`.

## Parts

```mermaid
flowchart LR
    host[application view] -->|scene, options| viewport
    host --> pane[ViewportPane<br/>overlay children, world anchors]
    pane --> viewport[Viewport3d entity<br/>camera, input, pacing, overlays]
    viewport -->|RenderRequest| renderer[Renderer trait<br/>SoftwareRenderer]
    renderer -->|Frame: BGRA + pick buffer| viewport
    viewport -->|RenderImage| gpui[GPUI window]
    viewport -->|ViewportEvent| host
    scene[Scene<br/>layers of PointCloud, LineSet] --> renderer
    camera[Camera, Projector] --> renderer
```

- **`Scene`** holds named layers with visibility. Geometry is behind `Arc`s, so
  a scene clones cheaply for the render thread.
- **`Camera`** is a Z-up orbit camera; its `Projector` maps world to pixels for
  the renderer, picking and overlays alike.
- **`Renderer`** draws one `RenderRequest` into a `Frame`. `SoftwareRenderer`
  races splats into a pick buffer on every core, then shades each pixel from
  the id it kept and applies eye-dome lighting.
- **`Viewport3d`** keeps one render in flight on the background executor. While
  the view changes it draws every n-th point to hold its frame budget, and
  refines to the whole cloud once the view rests.
- **`ViewportPane`** lays GPUI children over a viewport and pins elements to
  world positions.

## Why frames are images

GPUI on Windows draws with Direct3D 11 and exposes neither its device nor
custom shaders; the one path for foreign pixels is an image painted into the
scene. So a frame is rendered on the CPU, off the UI thread, wrapped in a
`RenderImage` and painted; the frame it replaces is dropped from the atlas, or
its texture would leak. A GPU backend fits behind `Renderer` as an offscreen
render with readback.

## Use

```rust
let scene = Scene::new().with(Layer::points("Scan", cloud, PointStyle::default()));
let viewport = cx.new(|cx| Viewport3d::new(scene, cx));
cx.subscribe(&viewport, |this, _, event: &ViewportEvent, cx| { /* picks, hover */ }).detach();
// in render:
ViewportPane::new(&viewport).anchor(world_position, graphite_ui::tag("Ridge"))
```

## Build, test, run

```powershell
cargo test --locked -p graphite-ui-3d
$env:GRAPHITE_3D_POINTS = '10000000'; cargo run --locked --release -p graphite-ui-3d --example viewport
cargo test --locked --release -p graphite-ui-3d --test timings -- --ignored --nocapture
```
