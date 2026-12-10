# 3D surfaces, terrain and streaming

Part of the [3D viewport](viewport-3d.md). Surfaces carry textures and coarser
levels you supply; terrain grids are tiled and drawn at the detail the view
needs; streamed layers load what the view needs from your source. All draw
alike on the GPU and the CPU. The catalogue is
[surfaces and streaming](../components/viewport-3d-surfaces.md).

| Need | Use |
| --- | --- |
| An image or a value map on a mesh | `ColorBy::Texture` with `TextureSlot`s |
| One image across several layers, by world position | `Scene::set_drapes` with a `Drape` |
| A large terrain from a grid of heights | `Layer::height_grid` with a `HeightGrid` |
| A heavy mesh far away | `Mesh::with_lods` |
| Data replaced every frame | `Layer::dynamic(true)` |
| Data too large to hold | `Layer::source` with your `GeometrySource` |

## Texture a surface

A `Texture` is colour bytes (`Texture::rgba`), bytes or floats on a ramp
(`gray`, `float`). A `TextureSlot` places it by the mesh's UVs (`with_uvs`;
`Mesh::grid` has them), scales and offsets them, and sets its opacity and,
for one channel, its `Ramp` and range. Up to `MAX_SLOTS` slots layer in order
over the surface; more are left out and reported by `quality()`.

```rust
let photo = Texture::rgba(width, height, texels);
let slots = [TextureSlot::new(photo), TextureSlot::new(Texture::float(w, h, wetness))
    .ramp(Ramp::Viridis, None).opacity(0.6)];
let style = MeshStyle::new(ColorBy::Texture(slots.into()), Shading::Smooth);
scene.push(Layer::mesh("Ground", ground, style));
```

A `Drape` lays a slot over listed layers by world X and Y instead of UVs:
`Drape::over(slot, min, max, layers)` fits it to a rectangle, and
`Drape::new` takes any two planes. Past its edges the surface keeps its own
colour.

```rust
let ortho = Drape::over(TextureSlot::new(photo), min, max, [ground_id, roads_id]);
viewport.update_scene(cx, |scene| scene.set_drapes([ortho]));
```

## Show terrain

A `HeightGrid` is an `f64` origin, a spacing, the points along X and Y and
one `f32` height per point, `NaN` for a hole. It is cut into tiles of `TILE`
cells, and each tile is drawn at the coarsest stride whose error stays under
`LodPolicy::pixel_error`; skirts hide the steps between tiles. `HeightStyle`
sets the colour, shading, edges and a vertical exaggeration about height
zero. A pick on it reports `Element::Cell` with the column and row, and a
position on the grid's own heights, before exaggeration.

```rust
let grid = HeightGrid::new(origin, DVec2::splat(1.0), [8192, 8192], heights);
let style = HeightStyle::default().exaggeration(2.0);
scene.push(Layer::height_grid("Terrain", grid, style));
```

## Coarser levels and changing data

`Mesh::with_lods` takes coarser meshes you made, each with its error in world
units; the planner draws the coarsest whose error stays under a pixel, and
`DrawItem::lod` says which. The library does not simplify meshes. A layer
marked `dynamic(true)` has its data rewritten in place when you replace it
with data of the same size, so replacing it every frame allocates nothing.

## Stream large data

A streamed layer reads a `GeometrySource`: a tree of `SourceNode`s, each with
bounds, a geometric `error` in world units and a `Refine` rule. The viewport
starts at `root`, refines the node whose error shows most first, lists a
node's `children` once its error would show as more than
`LodPolicy::pixel_error` pixels, and `load`s what it wants, nearest and
largest first. Refining stops at the draw budget, and `quality()` says so. A
`Replace` node stays drawn until all its children in view have landed; an
`Add` node is drawn with them. Until a node lands, `quality()` says the layer
is pending, or reduced if a load failed. A source told the clock's time by
`set_time` returns the nodes that changed, and only those load again;
`Viewport3d::fit_located` frames what its `locate` finds, loaded or not.
Every call returns a `Job`, so a source may read files or a server off the UI
thread; `MemorySource` builds a tree from geometry you hold. A node may be a
`Geometry::Solid`, capped where sections cut it, and a mesh's `with_groups`
gives picks your id per face. `MeshStyle::edges` draws feature, boundary or
all edges over a mesh, and `Layer::instances` repeats a layer's geometry,
each copy picked by its index.

```rust
let mut tiles = MemorySource::new(Geometry::Points(coarse));
let fine = tiles.add(NodeId(0), 0.0, Refine::Replace, Geometry::Points(detail));
scene.push(Layer::source("Tiles", Arc::new(tiles), SourceStyle::default()));
```

The example's `GRAPHITE_3D_STREAM=1` adds an octree source of 2.4 million
nodes, made as they load: [`sources/octree.rs`](../../crates/graphite-ui-3d/examples/sources/octree.rs).
