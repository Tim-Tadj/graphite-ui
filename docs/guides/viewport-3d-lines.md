# 3D line work, sections and solids

Part of the [3D viewport](viewport-3d.md). Lines draw CAD and survey work:
boundaries, set-out, centrelines, contours, grids and annotations, the same on
the GPU and the CPU. Sections cut the scene open, and solids show filled caps
where they are cut.

## Polylines and segments

A `LineSet` holds polylines and independent segments. `LineSet::new` and
`from_world` take independent segments; `from_polylines` takes `Polyline`s in
world coordinates, each optionally `closed()` and with your `id(…)`. The
builders `grid`, `axes`, `polyline` and `bounding_box` cover reference lines.

Curves are tessellated once, at construction, to a chord tolerance in world
units: `Polyline::arc`, `circle`, `bezier` (cubic) and `spline` (through its
points). `then` joins pieces into one polyline.

```rust
let corner = Polyline::arc(centre, start, DVec3::Z, FRAC_PI_2, 0.01);
let edge = Polyline::new(vec![a, b, c]).then(corner).id(boundary_id);
let kerb = Polyline::spline(&survey_points, 0.01).id(kerb_id);
let lines = LineSet::from_polylines([edge, kerb]);
```

A pick on a line reports `Element::Segment { index, polyline }` and the
polyline's id in `Pick::id`, which is how you map it back to your data.

## Styles

`LineStyle::new(colour, width)` draws a solid line with round joins and caps.
Builders add the rest:

| Setter | Does |
| --- | --- |
| `unit(LineUnit::World)` | Width in world units, so lines thin with distance; the default is logical pixels |
| `dashes(Dashes::new(&[on, off, …], unit))` | Up to four lengths, on and off in turn, continuous along each polyline |
| `arrows(start, end)` | Arrowheads at polyline ends; `arrows.length` sets their length in the width's unit |

```rust
let boundary = LineStyle::new(rgb(palette().danger.solid), 0.35)
    .unit(LineUnit::World)
    .dashes(Dashes::new(&[4., 1.5, 0.6, 1.5], LineUnit::World));
let set_out = LineStyle::new(rgb(palette().accent), 2.).arrows(false, true);
```

Lines are drawn a little towards the eye, so edges on a surface stay visible.
Pixel dashes are continuous along a polyline where its scale on screen is
even; world dashes always are. A stamp is at most 32 pixels wide.

Large sets are split into chunks of `CHUNK_SEGMENTS`. Lines are never thinned:
chunks too small to see are skipped, and chunks over the frame's budget wait
for the view to rest and are reported in `quality()`.

## Sections

`Scene::set_sections` cuts every layer marked `clipped` (the default) with
`Section`s: a `Section::plane(point, normal)` keeps the side the normal points
to; `Section::aabb(bounds, Keep::Inside)` or a turned `Section::Box` keeps
the inside or the outside of a box. Points, lines and surfaces are cut by the
same test on both renderers, and picks ignore what was cut away.

```rust
viewport.update_scene(cx, |scene| {
    scene.set_sections([
        Section::plane(DVec3::new(500_010., 6_400_000., 0.), -DVec3::X),
        Section::aabb(building_bounds, Keep::Outside),
    ]);
});
```

Sections resolve to at most `MAX_PLANES` planes; a box takes six, and only one
box may keep its outside. Sections beyond that are left out and reported in
`quality()` under `sections`. Use `clipped(false)` for layers that stay whole,
such as a reference grid.

## Solids and caps

A `Solid` is a mesh proven closed: `Solid::new` checks that every edge joins
exactly two faces wound the same way, and otherwise returns a `SolidError`
naming the edge. A solid layer draws like a mesh, and where a section cuts it
the viewport draws a cap: the cross-section sliced from its triangles, holes
and islands included, filled, hatched and outlined by `SolidStyle::cap`.

```rust
let solid = Solid::new(mesh)?;
let cap = CapStyle::new(rgb(palette().danger.solid)).hatch(Hatch {
    color: rgb(palette().border_strong), spacing: 0.25, angle: FRAC_PI_4, width: 1.,
});
scene.push(Layer::solid("Wall", solid, SolidStyle::new(MeshStyle::default(), cap)));
```

Caps are ordinary geometry, so both renderers draw them alike. A pick on one
reports the solid's layer and `Element::Cap { section, triangle }`, and tools
snap to its corners and edges. Caps are built off the UI thread; while a
section moves, the last cap stands in and `quality()` lists the solid as
pending. `Solid::cap` gives the same layers for export. A streamed source
that knows exact sections answers `GeometrySource::section` with loops, and
its layer is capped from those with `SourceStyle::cap`; nodes it loads as
`Geometry::Solid` are sliced meanwhile, and that cap stays, reported, if the
loops fail. B-rep models: [B-rep bodies](viewport-3d-brep.md).

## Moving sections

`SectionTool::new(index, colour)` puts handles on one of the scene's
sections. A plane gets an arrow that slides it and two rings that tilt it; a
box gets arrows that move it, a handle on each face that resizes it and a
ring that turns it. Turns snap to the world's axes and to 15° steps, slides
follow the snapped point, `F` flips the side kept, and Alt with a click on a
surface lays the plane on that face. Each change arrives as
`ViewportEvent::SectionsChanged`; bookmarks keep sections.

![A section box cutting a capped, hatched solid](../images/viewport-sections-light.png)

Dark: [`viewport-sections-dark.png`](../images/viewport-sections-dark.png),
from `GRAPHITE_3D_SECTION=1` with the viewport example.
