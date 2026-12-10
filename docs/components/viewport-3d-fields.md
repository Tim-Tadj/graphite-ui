# 3D vector fields and volumes

Glyphs and volumes in the [3D viewport](viewport-3d.md), drawn alike by both
renderers. How to use them: [fields and volumes guide](../guides/viewport-3d-fields.md).
Modules are under [`crates/graphite-ui-3d/src`](../../crates/graphite-ui-3d/src).

## Glyphs

| Component | For | Module |
| --- | --- | --- |
| `GlyphSet` | A position and a vector per glyph from an `f64` origin, chunked as a `PointCloud`, with optional colours and named values, and the range of the vectors' lengths. | [`glyph.rs`](../../crates/graphite-ui-3d/src/glyph.rs) |
| `GlyphStyle`, `GlyphShape` | Arrow, cone, eye-facing line arrow or sphere; colour; width in pixels or world units; length from magnitude, clamped; and a spacing that thins dense fields. | [`glyph.rs`](../../crates/graphite-ui-3d/src/glyph.rs) |
| `GlyphDraw` | A glyph style resolved for drawing, as a `DrawStyle` carries it. | [`glyph.rs`](../../crates/graphite-ui-3d/src/glyph.rs) |

## Volumes

| Component | For | Module |
| --- | --- | --- |
| `Volume`, `VolumeData`, `BRICK` | Values on a grid of points from an `f64` origin, as bytes, 16-bit or `f32`, with a no-data value; a pyramid of coarser levels and each brick's range, `BRICK` points a side, made when the volume is. | [`volume.rs`](../../crates/graphite-ui-3d/src/volume.rs) |
| `VolumeStyle`, `Slice` | Slices through it coloured by value, isosurfaces extracted off the UI thread, or a ray-march; a world plane, or one across an axis. | [`volume.rs`](../../crates/graphite-ui-3d/src/volume.rs) |
| `TransferFunction` | A ramp and opacity stops over a value range, for ray-marching. | [`volume.rs`](../../crates/graphite-ui-3d/src/volume.rs) |
| `VolumeDraw`, `VolumeMode` | A volume item resolved for drawing: slice or march, the level read, the slice's polygon, the march step, its pixels per ray, the bricks worth visiting and each ramp step's opacity. | [`volume.rs`](../../crates/graphite-ui-3d/src/volume.rs) |
