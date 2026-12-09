# 3D viewport

`graphite-ui-3d` adds a viewport for point clouds of millions of points,
surfaces and line work. Geometry can sit anywhere, from the origin to UTM or
Earth-centred coordinates, without jitter. Example:
[`examples/viewport.rs`](../../crates/graphite-ui-3d/examples/viewport.rs), a
site scan in UTM coordinates with a surface around it.

| Need | Use |
| --- | --- |
| Show points, surfaces or lines in 3D | `Viewport3d` over a `Scene` |
| Data too large to hold, loaded as needed | `Layer::source` with your `GeometrySource` |
| Overlays, or labels pinned to world points | `ViewportPane` children, `anchor` |
| React to clicks and hover | `ViewportEvent::Picked`, `Hovered` |
| Different mouse buttons, keys or camera | `set_preset`, `set_controller` |
| Measure, draw or select with the mouse | push a `Tool<Space3d>` on `tools_mut()` |
| An image to save or print | `snapshot` |

## Build a scene

A `Scene` holds `Layer`s: `Layer::points`, `Layer::lines`, `Layer::mesh` and
`Layer::source`. Each gets a stable `LayerId` from `Scene::push`, keeps it
through `move_to` and removal, and can carry a `transform`, a `group`,
`opacity(0.5)`, `clipped(false)` and `reference()` (drawn, never picked).
Geometry is shared, so scenes clone cheaply.

Geometry stores `f32` offsets from an `f64` origin. Pass world points to
`from_world` and the origin is chosen for you, or give offsets and call
`with_origin`. Keep offsets within a few kilometres of their origin. A
`PointCloud` splits itself into shuffled chunks, so the viewport can cull and
thin it cheaply; `from_chunks` takes chunks you made.

```rust
let origin = DVec3::new(500_000., 6_400_000., 0.);
let scan = PointCloud::new(offsets).with_origin(origin).with_scalar("Intensity", values);
let ground = Mesh::grid(origin, DVec2::splat(2.), [181, 181], &heights);
let mut scene = Scene::new();
let scan_id = scene.push(Layer::points("Scan", scan, PointStyle::default()));
let ramp = Ramp::from(&elevation); // any graphite_ui::ColorRamp
scene.push(Layer::mesh("Ground", ground, MeshStyle::new(
    ColorBy::Height { ramp, range: None }, Shading::Smooth)).opacity(0.7));
let viewport = cx.new(|cx| Viewport3d::new(scene, cx));
```

`Mesh::grid` builds a height grid; a `NaN` height leaves a hole. `Shading` is
`Smooth`, `Flat` or `Unlit`. `ColorBy` is `Uniform`, the geometry's `Own`
colours, a `Height` ramp or an `Attribute` ramp over `with_scalar` values. A
`Ramp` is built in, `Ramp::custom(stops)`, or any `ColorRamp`. `LineSet` has
`grid`, `axes`, `polyline` and `bounding_box`; `axis_colors()` and
`rgb(hsla)` give theme colours. Change the scene with `set_scene` or
`update_scene`.

A streamed layer reads a `GeometrySource`, a tree of `SourceNode`s whose `load`
returns a `Job<Geometry>`; `MemorySource` wraps geometry you hold. Until a node
lands, `quality()` says the layer is pending.

## Navigate

Input goes to the tools first, then through the preset's bindings to the
controller. The default, `presets3d::cad()`, is the drafting preset with orbit:

| Input | Does |
| --- | --- |
| Middle drag, right drag | Pan; the point you grabbed stays under the cursor |
| Left drag, Shift middle drag, Shift touchpad | Orbit about the point under the press |
| Wheel, pinch, Ctrl middle drag | Zoom toward the point under the cursor |
| Double click | Centre on the point; later orbits turn about it |
| Home or F, middle double click | Fit everything |
| 1, 3, 7 (Ctrl for the opposite), 0 | Front, right, top, isometric |
| 5 | Switch perspective and orthographic, keeping the scale |

`Orbit` is a turntable about `up` (+Z by default) that keeps the horizon
level; `NavOptions::pivot` picks what it turns about. Fit, centre, zoom
buttons and the standard views ease over `NavOptions::transition_ms`, and a
binding with `ActionParams::glide` carries a drag on; both stop at once when
the system asks for reduced motion. The commands also run from code (`fit`,
`look`, `set_projection`, `run_command`, `set_camera`) and answer
`RunCommand`, so they can sit in a command palette.

## Events, overlays and snapshots

A `Pick` has the `LayerId`, the source `node` if streamed, the `Element` (a
point, segment or triangle by index) and the world `position`.
`CameraChanged`, `FramePresented(FrameStats)` and `QualityChanged` report the
view, each frame's cost and what was left out. `ViewportOptions` turns the
`gizmo`, `legend`, `stats`, `zoom_control` and `scale_bar` overlays on or
off; `ZoomControl` and `ScaleBar` come from the view core for other views.

```rust
let mut options = SnapshotOptions::default();
options.size = Some((3000, 2000));
let job = viewport.read(cx).snapshot(&options, SnapshotContent::Composited, cx);
cx.spawn(async move |_| job.await.map(|shot| shot.image.save("site.png"))).detach();
```

`SnapshotContent::Frame` is the 3D image alone; `Composited` draws in the
legend, scale bar and axes. Either is drawn in full, tile by tile, and
`left_out` names what it could not include.

## Budgets and GPU

While the view moves, each frame draws what its budget affords: chunks out of
view are skipped, dense ones thinned, and uploads to the GPU spread over
frames. Once the view rests it draws everything. `set_budget` takes any
`BudgetPolicy`, `set_planner` a `Planner` with your `LodPolicy` and
`CostModel`, and `ViewportOptions::gpu_memory_bytes` caps what the GPU keeps.

`Viewport3d::new` draws on the GPU with wgpu and moves to the CPU
`SoftwareRenderer` only when it must, saying why:

| Situation | Backend and reason |
| --- | --- |
| A hardware adapter works | GPU |
| No adapter, or only a software one | CPU: `NoAdapter`, `SoftwareAdapter` |
| The device fails, fails again once reopened, or runs out of memory | CPU: `DeviceFailed`, `DeviceLost`, `OutOfMemory` |
| `GRAPHITE_3D_RENDERER=cpu` (`RENDERER_VAR`) | CPU: `Forced` |

The reason is in `backend()`, `BackendChanged`, the log and a badge on
`ViewportPane`. `Viewport3d::with_renderer` takes `WgpuRenderer::with_context`
for a device you opened, or your own `Renderer` of a `DrawList`.
