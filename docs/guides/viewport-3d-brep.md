# 3D B-rep bodies

Part of the [3D viewport](viewport-3d.md). The optional crate
`graphite-ui-occt` shows exact CAD bodies from STEP and BREP files through
the viewport's generic interfaces: a body streams in as solids that refine
as you zoom, sections are capped with the kernel's exact loops, and picks
name the body's faces, edges and vertices. The viewport itself has no B-rep
kind; another kernel can plug in through the same traits.

| Need | Use |
| --- | --- |
| Read a model | `Body::read_step`, `Body::read_brep` |
| Show it, refining with zoom | `BodySource` for `Part::Faces` and `Part::Edges` |
| Exact caps where sections cut it | on by default for the faces source |
| Which face, edge or vertex was clicked | `Body::resolve` on a `Pick`, giving a `TopoId` |
| Which face a clicked section cap cuts | `Body::resolve_cap` with the pick and its `Section` |
| Frame or select that face again | `Body::bounds_of`, `TopoId::triangles` |
| Combine bodies | `union`, `subtract`, `intersect` |
| Which input faces a result face came from | `Body::origins` |

## Licence and opting in

The crate is `MIT OR Apache-2.0`, but it links
[Open CASCADE](https://dev.opencascade.org) 8.0, which is **LGPL-2.1** with an
exception, dynamically. An application that uses it ships OCCT's DLLs next
to its executable and takes on the LGPL's duties for them: say that it uses
OCCT, ship its licence, and let users replace the DLLs. Nothing else in the
workspace depends on it, so leaving it out keeps your build free of OCCT and
of C++.

It is not a workspace member and not published; depend on it by path or git:

```toml
graphite-ui-occt = { git = "https://github.com/Tim-Tadj/graphite-ui" }
```

Building it needs MSVC and a prebuilt OCCT 8.0, found through `OCCT_ROOT`
(the official release, or `include/opencascade` and `lib` as vcpkg lays them
out) or `VCPKG_ROOT`. Cargo never downloads OCCT; a missing or different
version stops the build with these steps. `scripts/occt.ps1 -Install` fetches
the official Windows build and its runtime DLLs (about 250 MB) from OCCT's
GitHub release; at run time the DLLs in its `win64/vc14/bin` must be on
`PATH` or beside your executable.

## Show a body

Faces and edges are two streamed layers over one body. Level `k` halves the
chord tolerance of level `k - 1`; `Levels` sets the first tolerance (by
default a twentieth of the body's size), how many there are and the angle
between normals. Each level is meshed off the UI thread when the view needs
it, and only faces new to that tolerance are meshed: planes bounded by
straight edges are meshed once, and faces a boolean kept reuse the meshes of
its inputs. A closed body loads as a `Geometry::Solid` with one face group
per face; an open shell loads as a mesh.

```rust
let body = Body::read_step("bracket.step")?;
let part = |part| Arc::new(BodySource::new(body.clone(), part, Levels::default()));
let style = SourceStyle {
    mesh: MeshStyle::new(ColorBy::Uniform([176, 180, 190]), Shading::Flat),
    ..SourceStyle::default()
};
scene.push(Layer::source("Faces", part(Part::Faces), style.clone()).group("Bracket"));
scene.push(Layer::source("Edges", part(Part::Edges), style).group("Bracket"));
```

Flat shading keeps faces crisp at their edges; the levels make curved faces
smooth as you zoom in.

## Sections

The faces source answers `GeometrySource::section` with the kernel's exact
loops at the finest level's tolerance. Until they arrive, the loaded solid is
sliced, so a cap shows at once; if the kernel fails, that cap stays and
`quality()` reports the layer reduced. `Body::section` gives the outlines
with the face each one cuts, for drawings or export.

## Picking back to the model

Triangles carry their face's `TopoId` as the pick id and edge polylines
their edge's; vertices are points by index. `TopoId` indices follow the
kernel's map of the shape, so they are the same at every level.

```rust
ViewportEvent::Picked(pick) => {
    if let Some(id) = body.resolve(pick) {
        let bounds = body.bounds_of(id);
        // Your data for the face, edge or vertex `id`.
    }
}
```

`TopoId::triangles(mesh)` gives a face's triangle range in a loaded mesh, for
`SelectionSet::insert`. A pick on a section cap names the section, not a
face: `body.resolve_cap(pick, &section)` gives the face whose exact outline
passes nearest the point picked.

## Booleans

`union`, `subtract` and `intersect` run the kernel's booleans
non-destructively and return a new body or the kernel's reason. They block,
so run them in a `Job` and show the result as a new source. Face ids of the
result follow the result's own map; `result.origins(face)` follows the
kernel's history back to the input faces, each `Kept`, `Modified` with a
part number per piece of a split face, or `Generated`, so your data for a
face can move to the faces made from it.

## Try it

`crates/graphite-ui-occt/examples/viewer.rs` opens a file, or a holed block,
cut through its middle; `step_info` prints how a file meshes per level.

```powershell
./scripts/occt.ps1   # fmt, clippy and tests of the adapter
cargo run --manifest-path crates/graphite-ui-occt/Cargo.toml --example viewer -- part.step
```
