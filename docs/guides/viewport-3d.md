# 3D viewport

`graphite-ui-3d` adds a viewport for point clouds of millions of points,
surfaces and line work. Geometry can sit anywhere, from the origin to UTM or
Earth-centred coordinates, without jitter. Example:
[`examples/viewport.rs`](../../crates/graphite-ui-3d/examples/viewport.rs), a
site scan in UTM coordinates with a surface around it.

| Need | Use |
| --- | --- |
| Show points, surfaces or lines in 3D | `Viewport3d` over a `Scene` |
| Overlays, or labels pinned to world points | `ViewportPane` children, `anchor` |
| React to clicks and hover | `ViewportEvent::Picked`, `Hovered` |
| Different mouse buttons or keys | `set_preset`, or a changed `presets3d::cad()` |
| Different camera behaviour | `set_controller` with your `CameraController<Space3d>` |
| Measure, draw or select with the mouse | push a `Tool<Space3d>` on `tools_mut()` |

## Build a scene

A `Scene` holds `Layer`s: `Layer::points`, `Layer::lines` and `Layer::mesh`.
Each gets a stable `LayerId` from `Scene::push`, keeps it through reordering
(`move_to`) and removal, and can carry a `transform`, a `group` and
`reference()` (drawn, never picked). Geometry is shared, so scenes clone
cheaply.

Geometry stores `f32` offsets from an `f64` origin. Pass world points to
`from_world` and the origin is chosen for you, or give offsets and call
`with_origin`. Keep offsets within a few kilometres of their origin.

```rust
let origin = DVec3::new(500_000., 6_400_000., 0.);
let scan = PointCloud::new(offsets).with_origin(origin).with_scalar("Intensity", values);
let ground = Mesh::grid(origin, DVec2::splat(2.), [181, 181], &heights);
let mut scene = Scene::new();
let scan_id = scene.push(Layer::points("Scan", scan, PointStyle::default()));
scene.push(Layer::mesh("Ground", ground, MeshStyle::new(
    ColorBy::Height { ramp: Ramp::Terrain, range: None }, Shading::Smooth)));
let viewport = cx.new(|cx| Viewport3d::new(scene, cx));
```

A `Mesh` is indexed triangles with smooth normals worked out for you, or your
own via `with_normals`. `Mesh::grid` builds a height grid; a `NaN` height
leaves a hole. `Shading` is `Smooth`, `Flat` (one normal per triangle) or
`Unlit`. `ColorBy` colours points and meshes: `Uniform`, the geometry's `Own`
colours, a `Height` ramp, or an `Attribute` ramp over values added with
`with_scalar`. `LineSet` has `grid`, `axes`, `polyline` and `bounding_box`;
`axis_colors()` gives the theme's X, Y and Z tones and `rgb(hsla)` turns a
palette colour into an `Rgb`. Change the scene with `set_scene` or
`update_scene`; `Scene::legend()` feeds the legend overlay.

## Navigate

Input goes to the tools first (`tools_mut`), then through the preset's
bindings to the controller. The default preset, `presets3d::cad()`, is the
drafting preset with orbit added:

| Input | Does |
| --- | --- |
| Middle drag, right drag | Pan; the point you grabbed stays under the cursor |
| Left drag, Shift middle drag, Shift touchpad | Orbit about the point under the press |
| Wheel, pinch, Ctrl middle drag | Zoom toward the point under the cursor |
| Double click | Centre on the point; later orbits turn about it |
| Home or F, middle double click | Fit everything |
| 1, 3, 7 (Ctrl for the opposite), 0 | Front, right, top, isometric |
| 5 | Switch perspective and orthographic, keeping the scale |

When nothing is under the cursor, orbit and zoom use the last pivot, then
the middle of the scene, at its depth under the cursor; `NavOptions::pivot`
can put the pivot at the frame's centre or the selection instead. `Orbit` is a turntable about `up` (+Z
by default; `Orbit::new(nav).up(DVec3::Y)` for Y-up data) that keeps the
horizon level. Its numbers come from the preset's `NavOptions`.

```rust
let mut preset = presets3d::cad();
let left = Trigger::drag(Button::Left);
preset.bindings.unbind(&left);
preset.bindings = preset.bindings.with(left, actions::PAN);
viewport.update(cx, |view, _| view.set_preset(preset));
```

The same commands run from code: `fit`, `look(StandardView)`,
`set_projection`, `run_command(actions3d::VIEW_TOP)` and `set_camera`. They
are answered for `RunCommand` too, so they can sit in a command palette.

## Events and queries

`Picked` is a click and `Hovered` the element under the pointer. A `Pick` has
the `LayerId`, the `Element` (a point, segment or triangle by index) and the
world `position`. `CameraChanged`, `FramePresented(FrameStats)` and
`QualityChanged` report the view, each frame's cost and what was left out
(`quality()`). Unbound actions arrive as `ViewportEvent::Action`.
`screen_position(world)` and `pick_at(point)` map between the frame and the
world. `ViewportOptions` (`update_options`) holds `max_pixels`,
`frame_budget_ms`, `eye_dome`, `background`, `gizmo`, `legend`, `stats` and
`backend_badge`. A cloud too large for the budget is subsampled while the view
moves and refined once it rests.

## GPU first, CPU as a reported fallback

`Viewport3d::new` draws on the GPU with wgpu. It moves to the CPU
`SoftwareRenderer` only when it must, and always says why:

| Situation | Backend and reason |
| --- | --- |
| A hardware adapter works | GPU |
| No adapter, or only a software one | CPU: `NoAdapter`, `SoftwareAdapter` |
| The device fails, fails again once reopened, or runs out of memory | CPU: `DeviceFailed`, `DeviceLost`, `OutOfMemory` |
| `GRAPHITE_3D_RENDERER=cpu` (`RENDERER_VAR`) | CPU: `Forced` |

The reason is in `backend()`, `BackendChanged`, the log and a "CPU rendering"
badge on `ViewportPane`. Views share one device; to use one your application
opened, pass `WgpuRenderer::with_context(gpu)` to `Viewport3d::with_renderer`.

## Another renderer

Implement `Renderer`: draw a `RenderRequest` into a `Frame` (BGRA, `Picks`,
`Quality`) off the UI thread, stopping when the `Cancel` is raised, each layer
eye-relative via `camera.projector(size, near).placed(layer.placement())`. The
built-ins, [`gpu.rs`](../../crates/graphite-ui-3d/src/gpu.rs) and
[`software.rs`](../../crates/graphite-ui-3d/src/software.rs), draw the same pixels.
