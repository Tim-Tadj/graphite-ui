# 3D events, snapshots and rendering

Part of the [3D viewport](viewport-3d.md): what the viewport tells you, the
images it makes, and how it spends the GPU and the CPU.

## Events and overlays

A `Pick` has the `LayerId`, the source `node` if streamed, the `Element` (a
point, a segment with its polyline, or a triangle, by index), your `id` where
the geometry carries one, and the world `position`. `CameraChanged`,
`FramePresented(FrameStats)` and `QualityChanged` report the view, each
frame's cost and what was left out; `TimeChanged`, `Measured` and
`SelectionChanged` the clock, tools and selection.

`ViewportOptions` turns the `gizmo`, `legend`, `stats`, `zoom_control` and
`scale_bar` overlays on or off; `ZoomControl` and `ScaleBar` come from the
view core for other views. In perspective the scale bar holds at the depth
of what is in the middle of the frame and says "at focus".
`ViewportPane::anchor` pins any GPUI element to a world point, such as a label
on a picked corner.

## Snapshots

```rust
let mut options = SnapshotOptions::default();
options.size = Some((3000, 2000));
options.transparent = true;
let job = viewport.read(cx).snapshot(&options, SnapshotContent::Composited, cx);
cx.spawn(async move |_| job.await.map(|shot| shot.image.save("site.png"))).detach();
```

`SnapshotContent::Frame` is the 3D image alone; `Composited` draws in the
legend, scale bar and view cube. Either is drawn in full, tile by tile, and
`left_out` names what it could not include. With `transparent` the
background is left clear, for laying the image over a page or a map.

## Budgets

While the view moves, each frame draws what its budget affords: chunks out of
view are skipped, dense point chunks thinned, line chunks deferred, and
uploads to the GPU spread over frames. Once the view rests it draws
everything. `set_budget` takes any `BudgetPolicy`, `set_planner` a `Planner`
with your `LodPolicy` and `CostModel`, and `ViewportOptions::gpu_memory_bytes`
caps what the GPU keeps.

## Rendering quality

Every rendering choice is a `ViewportOptions` field with a default:

```rust
viewport.update(cx, |view, cx| view.update_options(cx, |options| {
    options.antialias = Antialias { samples: Supersample::X4, cpu: CpuAntialias::Always };
    options.lighting = Lighting { ambient: 0.4, headlight: 0.6 };
    options.highlight = Some(Highlight { width: 3., ..Highlight::default() });
    options.eye_dome = None;
    options.rest_ms = 250.;
    options.renderer = GpuPreference::Cpu;
}));
```

`Antialias::OFF` turns smoothing off; picks stay exact either way.

## GPU and CPU

`Viewport3d::new` draws on the GPU with wgpu and moves to the CPU
`SoftwareRenderer` only when it must, saying why:

| Situation | Backend and reason |
| --- | --- |
| A hardware adapter works | GPU |
| No adapter, or only a software one | CPU: `NoAdapter`, `SoftwareAdapter` |
| The device fails, fails again once reopened, or runs out of memory | CPU: `DeviceFailed`, `DeviceLost`, `OutOfMemory` |
| `ViewportOptions::renderer` is `Cpu`, or `Auto` with `GRAPHITE_3D_RENDERER=cpu` (`RENDERER_VAR`) | CPU: `Forced` |

The reason is in `backend()`, `BackendChanged`, the log and a badge on
`ViewportPane`. Both renderers draw every kind, style and section from the
same `DrawList`, and the GPU's frames are tested against the CPU's.
`Viewport3d::with_renderer` takes `WgpuRenderer::with_context` for a device
you opened, or your own `Renderer` of a `DrawList`.
