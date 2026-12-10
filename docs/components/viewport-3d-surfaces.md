# 3D surfaces and streaming

Meshes, solids, textures and terrain grids in the [3D viewport](viewport-3d.md),
drawn alike by both renderers, and the planner and sources that decide what a
frame draws. How to use them: [surfaces and streaming guide](../guides/viewport-3d-surfaces.md).
Modules are under [`crates/graphite-ui-3d/src`](../../crates/graphite-ui-3d/src).

## Surfaces

| Component | For | Module |
| --- | --- | --- |
| `Mesh`, `MeshStyle`, `Shading`, `Edges`, `CHUNK_TRIANGLES`, `FEATURE_ANGLE` | Indexed triangles in chunks of up to `CHUNK_TRIANGLES`, with smooth normals split at a crease angle (`with_crease`), height grids with holes, face groups whose caller ids picks report (`with_groups`, `group`), UVs and coarser levels drawn by screen error (`with_lods`); smooth, flat or unlit shading, and feature, boundary or all edges drawn over the faces. | [`scene.rs`](../../crates/graphite-ui-3d/src/scene.rs) |
| `Texture`, `TextureData`, `TextureSlot`, `MAX_SLOTS` | Colour, byte or float texels with their mip levels; a slot placing one by a mesh's UVs (`Mesh::with_uvs`) with its opacity and ramp, up to `MAX_SLOTS` per surface under `ColorBy::Texture`. | [`texture.rs`](../../crates/graphite-ui-3d/src/texture.rs) |
| `Drape`, `TextureDraw` | A slot laid over listed layers by two world planes (`Scene::set_drapes`); a slot resolved for one draw item. | [`texture.rs`](../../crates/graphite-ui-3d/src/texture.rs) |
| `HeightGrid`, `HeightStyle`, `TILE` | Terrain heights with holes, tiled at `TILE` cells and drawn per tile at a power-of-two stride by screen error, with skirts; its colour, shading, edges and exaggeration. Picks report `Element::Cell`. | [`terrain.rs`](../../crates/graphite-ui-3d/src/terrain.rs) |
| `Solid`, `SolidError`, `SolidStyle`, `CapStyle`, `Hatch` | A mesh proven closed, or why it is not; its surface style and the fill, hatch and outline of the caps sections cut in it, which the viewport builds as ordinary geometry and `Solid::cap` returns. | [`solid.rs`](../../crates/graphite-ui-3d/src/solid.rs) |

## Planning, streaming and snapshots

| Component | For | Module |
| --- | --- | --- |
| `Planner`, `CostModel` | Turns a scene, a view and the view core's `Budgets` into a draw list: culls chunks out of view, picks mesh and terrain levels, refines sources within the budget, thins points by on-screen density and to the budget, and says what it left out. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `DrawList`, `DrawItem`, `DrawStyle`, `LineDraw`, `Coloring`, `Pass`, `PlanView` | What a frame draws: chunks in drawing order with their eye-relative placement, resolved style, line style, cuts and pick ids, for the frame size and camera planned. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `PlanStats`, `KindStats` | Elements, chunks culled and drawn, cost planned and deferred, the share of points drawn and the time planning took. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `GeometrySource`, `SourceNode`, `NodeId`, `Refine`, `MemorySource`, `SourceStyle` | Geometry loaded on demand as a tree of nodes that the planner descends by screen-space error, as jobs on the background executor, optionally with exact section loops; an in-memory source; and a streamed layer's styles. | [`source.rs`](../../crates/graphite-ui-3d/src/source.rs) |
| `Geometry`, `NodeKey`, `NodeLookup`, `kind` | One node's points, lines, mesh or solid, whose caps are sliced from its triangles until the source's exact loops arrive or if they fail; a node of a streamed layer, as the viewport's `SourceCache` keys it; what the planner reads loaded nodes from; and a geometry's capability name. | [`plan.rs`](../../crates/graphite-ui-3d/src/plan.rs) |
| `Snapshot`, `SnapshotContent` | `Viewport3d::snapshot` draws the view in full at any size, tile by tile, on an opaque or clear background: the frame alone or with the legend, scale bar and view cube drawn in, with what it left out. | [`snapshot.rs`](../../crates/graphite-ui-3d/src/snapshot.rs) |
