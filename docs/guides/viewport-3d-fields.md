# 3D vector fields and volumes

Part of the [3D viewport](viewport-3d.md). Glyphs draw a vector at each point:
wind, flow, displacement or stress directions. Volumes draw values on a 3D
grid: a model of ground, a scan or a simulation. Both draw alike on the GPU and
the CPU; the catalogue is [fields and volumes](../components/viewport-3d-fields.md).

| Need | Use |
| --- | --- |
| An arrow, cone or ball per point, sized by its vector | `Layer::glyphs` with a `GlyphSet` and `GlyphStyle` |
| Colour by the vector's length or a value of each point | `ColorBy::Magnitude`, `ColorBy::Attribute` |
| Planes through a volume, coloured by value | `VolumeStyle::Slices` |
| Surfaces where a volume crosses a value | `VolumeStyle::Iso` |
| The whole volume, see-through by value | `VolumeStyle::RayMarch` with a `TransferFunction` |

## Glyphs

A `GlyphSet` holds a position and a vector per glyph, chunked as a
`PointCloud` is, with optional colours and named values. `GlyphStyle` picks the
shape (`GlyphShape::Arrow`, `Cone`, `LineArrow` or `Sphere`), the colour, the
width in pixels or world units, how length follows the vector's magnitude, and
an optional spacing that thins dense fields to about one glyph per square of
that many pixels.

```rust
let field = GlyphSet::from_world(&stations, wind).with_scalar("Gust", gusts);
let style = GlyphStyle::new(GlyphShape::Arrow, ColorBy::Magnitude {
    ramp: Ramp::Viridis,
    range: None,
})
.size(12., LineUnit::Pixels)
.length(4., 0.5, 40.)
.spacing(24.);
scene.push(Layer::glyphs("Wind", field, style));
```

`length(scale, min, max)` sets length to magnitude times `scale`, clamped, in
the width's unit. A line arrow always faces the eye and is unlit; the other
shapes are lit surfaces. Over the frame's budget glyphs thin as points do, and
the plan says so in `quality()`. A pick reports `Element::Glyph(index)` at the
glyph's base.

## Volumes

A `Volume` holds values row by row along X, then Y, then Z, on a grid of
`dims` points `spacing` apart from its origin, as `VolumeData::U8`, `U16` or
`F32`. `with_no_data` names a value that means missing; missing values and
anything beside them draw nothing. The viewport keeps a pyramid of coarser
levels and the range of each `BRICK`-point brick, so empty space is skipped.

```rust
let volume = Volume::new([nx, ny, nz], Vec3::splat(2.), VolumeData::U16(samples.into()))
    .with_origin(corner)
    .with_no_data(0.);
let style = VolumeStyle::Slices {
    slices: vec![Slice::axis(2, 120.), Slice::new(well_top, DVec3::X)],
    ramp: Ramp::Turbo,
    range: None,
};
scene.push(Layer::volume("Resistivity", volume, style));
```

A `Slice` is a world plane, `Slice::axis` one across X, Y or Z. Slices are
surfaces, so sections cut them and other geometry hides behind them.

`VolumeStyle::Iso { values, surface }` extracts a surface where the values
cross each of `values`, off the UI thread through the viewport's node cache.
Until a surface arrives the layer reports `Degraded::Pending`; it then draws
as a mesh with a `value` attribute, styled by `surface`, and picks report its
triangles with the surface's `node`.

`VolumeStyle::RayMarch` marches each pixel's ray front to back through a
`TransferFunction`: a ramp for colour and opacity stops over the value range,
for one finest grid step. Rays stop at the nearest opaque surface, so meshes
and points inside the volume show through it.

```rust
let glow = TransferFunction::new(Ramp::Turbo, [(0., 0.), (0.4, 0.05), (1., 0.6)])
    .range([20., 400.]);
scene.push(Layer::volume("Density", volume, VolumeStyle::RayMarch(glow)));
```

A pick on a slice, or where a march first turns half opaque, reports
`Element::Voxel(index)` at the nearest grid point; `Volume::value` reads it.

## GPU, CPU and limits

The GPU marches every pixel and takes larger steps while the view moves. A
volume too large for one GPU binding is drawn from the finest coarser level
that fits, reported as `Degraded::Reduced` with `Cause::GpuLimit`.

The CPU renderer declares the `RAY_MARCH` capability reduced: at rest it
marches one ray per two-by-two block of pixels, and while the view moves it
draws the volume's box instead. Both are reported with `Cause::CpuBackend`,
and `FrameStats::march_share` says how many pixels were marched. A custom
renderer declares `RAY_MARCH` in `capabilities` the same way.
