# 3D viewport

`graphite-ui-3d` adds a viewport for point clouds of millions of points,
surfaces and CAD line work. Geometry can sit anywhere, from the origin to UTM or
Earth-centred coordinates, without jitter. Example:
[`examples/viewport.rs`](../../crates/graphite-ui-3d/examples/viewport.rs), a
site scan in UTM coordinates with a surface, a dashed boundary and set-out
lines around it.

| Need | Use | Guide |
| --- | --- | --- |
| Show points, surfaces or a TIN in 3D | `Viewport3d` over a `Scene` | this one |
| Lines with widths, dashes, arrows and curves | `LineSet`, `Polyline`, `LineStyle` | [lines and sections](viewport-3d-lines.md) |
| Cut the scene open with planes or a box | `Scene::set_sections` | [lines and sections](viewport-3d-lines.md) |
| Vector fields, and values on a 3D grid | `Layer::glyphs`, `Layer::volume` | [fields and volumes](viewport-3d-fields.md) |
| Data too large to hold, loaded as needed | `Layer::source` with your `GeometrySource` | this one |
| CAD models from STEP or BREP, exact sections | `graphite-ui-occt` (optional, LGPL kernel) | [B-rep bodies](viewport-3d-brep.md) |
| Different mouse buttons, keys or camera | `set_preset`, `set_controller` | [navigation](viewport-3d-navigation.md) |
| Measure, select or snap with the mouse | `MeasureTool`, `SelectTool` on `tools_mut()` | [tools](viewport-3d-tools.md) |
| Animate the scene or camera over time | `add_hook` with a `FrameHook`, `play` | this one |
| Clicks, overlays, labels pinned to world points | `ViewportEvent`, `ViewportPane`, `anchor` | [output](viewport-3d-output.md) |
| An image to save or print | `snapshot` | [output](viewport-3d-output.md) |
| Budgets, the GPU and the CPU fallback | `set_budget`, `with_renderer` | [output](viewport-3d-output.md) |

## Build a scene

A `Scene` holds `Layer`s: `Layer::points`, `Layer::lines`, `Layer::mesh` and
`Layer::source`. Each gets a stable `LayerId` from `Scene::push`, keeps it
through `move_to` and removal, and can carry a `transform`, a `group`,
`opacity(0.5)`, `clipped(false)` (sections leave it whole) and `reference()`
(drawn, never picked). Geometry is shared, so scenes clone cheaply.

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

`Mesh::grid` builds a height grid; a `NaN` height leaves a hole. A TIN is a
`Mesh::from_world` over your survey points and triangles, coloured by
`ColorBy::Height`. `Shading` is `Smooth`, `Flat` or `Unlit`. `ColorBy` is
`Uniform`, the geometry's `Own` colours, a `Height` ramp or an `Attribute`
ramp over `with_scalar` values. A `Ramp` is built in, `Ramp::custom(stops)`,
or any `ColorRamp`; `rgb(hsla)` turns a theme colour into a layer colour.
Change the scene with `set_scene` or `update_scene`.

## Stream large data

A streamed layer reads a `GeometrySource`: a tree of `SourceNode`s, each with
bounds, a geometric `error` in world units and a `Refine` rule. The viewport
starts at `root`, lists a node's `children` once its error would show as more
than `LodPolicy::pixel_error` pixels, and `load`s what it wants, nearest and
largest first. A `Replace` node stays drawn until all its children in view
have landed; an `Add` node is drawn with them. Until a node lands,
`quality()` says the layer is pending, or reduced if a load failed. A
source told the clock's time by `set_time` returns the nodes that changed,
and only those load again; `Viewport3d::fit_located` frames what its
`locate` finds, loaded or not. Every call returns a `Job`, so a
source may read files or a server off the UI thread; `MemorySource` builds a
tree from geometry you hold. A node may be a `Geometry::Solid`, capped where
sections cut it, and a mesh's `with_groups` gives picks your id per face.
`MeshStyle::edges` draws feature, boundary or all edges over a mesh, and
`Layer::instances` repeats a layer's geometry, each copy picked by its index.

```rust
let mut tiles = MemorySource::new(Geometry::Points(coarse));
let fine = tiles.add(NodeId(0), 0.0, Refine::Replace, Geometry::Points(detail));
scene.push(Layer::source("Tiles", Arc::new(tiles), SourceStyle::default()));
```

## Animate

The viewport has a `Clock`: `set_time`, `play`, `pause` and `set_rate`,
reported by `ViewportEvent::TimeChanged` and saved in bookmarks. A
`FrameHook<Space3d>` runs before frames whenever the time moves, or every
frame while it returns `true`, and changes transforms, visibility, styles or
the camera through its `ToolContext`; nothing is uploaded again.

```rust
struct Spin(LayerId);
impl FrameHook<Space3d> for Spin {
    fn before_plan(&mut self, clock: &Clock, cx: &mut ToolContext) -> bool {
        let layer = Arc::make_mut(&mut cx.scene).get_mut(self.0).unwrap();
        layer.transform = DAffine3::from_rotation_z(clock.time());
        clock.is_playing()
    }
}
viewport.update(cx, |viewport, cx| viewport.add_hook(Box::new(Spin(id)), cx));
```
