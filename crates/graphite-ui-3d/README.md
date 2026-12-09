# graphite-ui-3d

A 3D viewport for [`graphite-ui`](../graphite-ui): point clouds of millions of
points, surfaces and CAD line work, cut by sections, at `f64` origins, in the
library's theme tokens, drawn with wgpu and on the CPU when no GPU can.
Screenshot and parts: [catalogue](../../docs/components/viewport-3d.md); usage: [guide](../../docs/guides/viewport-3d.md). Licensed `MIT OR Apache-2.0`.

## Parts

```mermaid
flowchart LR
    host[application view] -->|scene, options| pane[ViewportPane<br/>overlays, anchors, CPU badge]
    pane --> viewport[Viewport3d<br/>camera, pacing]
    input[tools, bindings] --> orbit[Orbit controller] -->|Camera| viewport
    viewport -->|RenderRequest| auto{GPU usable?}
    auto -->|yes, default| gpu[WgpuRenderer<br/>DX12, Vulkan, Metal, GL]
    auto -->|"no, or lost twice: logged, reported"| cpu[SoftwareRenderer]
    gpu & cpu -->|Frame: BGRA image + Picks| viewport
    viewport -->|RenderImage| gpui[GPUI window]
    viewport -->|ViewportEvent| host
```

- **`Scene`** holds layers of points, meshes and line sets, and the sections
  that cut them, as `f32` offsets from
  `f64` origins; geometry sits behind `Arc`s, so a scene clones cheaply for the
  render thread. **`Camera`** is an `f64` pose; its `Projector`, placed per
  layer, draws eye-relative in `f32`, so far-off data does not jitter.
- **`Renderer`** turns a `RenderRequest` into a `Frame`. `WgpuRenderer` draws
  points as instanced discs, lines as stepped discs sized, dashed and cut per
  step, and meshes as lit
  triangles, then shades eye-dome lighting in a full-screen pass; `SoftwareRenderer` does the same on every
  core and is the reference the GPU output is tested against.
- **`Viewport3d`** picks the GPU unless there is no adapter, only a software
  one (WARP, llvmpipe), or the device fails again once reopened, and says why:
  `backend()`, `ViewportEvent::BackendChanged`, a log warning and a badge.
  `GRAPHITE_3D_RENDERER=gpu|cpu` forces either. It subsamples while the view
  moves and refines once it rests.

## Why frames are still images

GPUI exposes no way to composite a foreign GPU texture: Windows draws with a
private Direct3D 11 device and `paint_surface` is macOS video only. So the GPU
renders offscreen and copies the BGRA back into a reused staging buffer,
mapped while the next frame is submitted; the frame becomes a `RenderImage`.
Ids stay on the GPU; each frame brings back the tile around the pointer, and
at most two are in flight. One `GpuContext` (from `graphite-ui-view`) and upload
cache serve all viewports.

## Use

Building a scene, events, the GPU and CPU fallback and custom renderers:
[3D viewport guide](../../docs/guides/viewport-3d.md).

## Build, test, run

```powershell
cargo test --locked -p graphite-ui-3d
$env:GRAPHITE_3D_POINTS = '10000000'; cargo run --locked --release -p graphite-ui-3d --example viewport
cargo test --locked --release -p graphite-ui-3d --test timings -- --ignored --nocapture
```
