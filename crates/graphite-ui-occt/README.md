# graphite-ui-occt

An optional adapter from the [Open CASCADE](https://dev.opencascade.org)
B-rep kernel to the [`graphite-ui-3d`](../graphite-ui-3d) viewport: STEP and
BREP bodies stream in as solids refined by chord tolerance, sections are
capped with the kernel's exact loops, and picks resolve to faces, edges and
vertices. Usage: [B-rep guide](../../docs/guides/viewport-3d-brep.md).

**Licences.** This crate is `MIT OR Apache-2.0`. Open CASCADE is LGPL-2.1
with an exception; the crate links its DLLs dynamically and never builds or
downloads it. Shipping an application that uses this crate means shipping
those DLLs under the LGPL. Nothing else in the repository depends on it, and
it is outside the Cargo workspace, so the default build needs neither OCCT
nor a C++ compiler.

## Parts

```mermaid
flowchart LR
    file[STEP or BREP] --> body[Body<br/>immutable kernel shape]
    body --> faces[BodySource Faces<br/>Solid per level, face groups]
    body --> edges[BodySource Edges<br/>LineSet per level, edge ids]
    faces & edges -->|GeometrySource| viewport[Viewport3d]
    viewport -->|section plane| faces -->|exact loops| viewport
    viewport -->|Pick| body -->|TopoId| app[application]
    body -.->|cxx shim, cpp/shim.cpp| occt[OCCT 8.0 DLLs]
```

- **`Body`** wraps one shape behind `Arc`; reading, booleans, meshing and
  sections never change it. `TopoId`s are indices in the kernel's map of the
  shape, so they hold at every tolerance. It keeps each face's triangulation
  per tolerance, which a boolean's result inherits for the faces it kept, and
  each result face's origins in its inputs.
- **The shim** (`src/ffi.rs`, `cpp/`) is the only C++: plain arrays cross
  it, and kernel exceptions come back as `OcctError`.
- **`build.rs`** finds OCCT through `OCCT_ROOT` or `VCPKG_ROOT`, checks the
  pinned version (8.0) and fails with install steps otherwise.

## Build and check

```powershell
./scripts/occt.ps1 -Install   # once: OCCT 8.0.2 and its runtime DLLs
./scripts/occt.ps1            # fmt, clippy and tests, with OCCT on PATH
```

Without `-Install` the script uses `OCCT_ROOT`, or the folder `-Install`
fills by default. The tests and examples need OCCT's `bin` on `PATH`.
