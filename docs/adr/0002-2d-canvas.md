# ADR 0002: the 2D canvas rasterises content into cached tiles and keeps interaction GPUI-native

Status: proposed. Requirements per phase, input presets and use-case coverage: [spec](../specs/2d-canvas.md). Shared core: [ADR 0003](0003-view-core.md).

## Context

Applications need a zoomable 2D surface that can draw anything: diagrams, tiled maps, schematics and PCBs, plots with non-linear axes and millions of samples, node editors, whiteboards with ink, annotation over huge images, timelines, level and sprite editors. Three answers now fix the scale: scenes hold 100 000 items and more, rotated text or a rotated view is needed early, and developers must be able to replace every behaviour. The library supplies building blocks and generally useful components; domain specifics (graph models, routing, layout, projections, chart types, file formats) belong to applications. GPUI's own primitives are the obvious renderer; the evidence below shows where they stop.

## Evidence

Read from `gpui-pre` 0.3.11, `gpui-pre-wgpu`, `gpui-pre-windows`, `graphite-ui-3d` and crates.io on 2026-12-09. Nothing was measured; phase 1 starts with a benchmark that confirms or overturns the estimates.

- **Native paths do not reach the scale.** `PathBuilder` tessellates on every `build` with `u16` indices (`path_builder.rs:244`, `262`). A path vertex is 32 bytes (`scene.rs:934`), copied by `scale`, into the path list, into the replay list and again for the GPU each frame (`window.rs:4982`, `scene.rs:111`, `136`, `wgpu_renderer.rs:1867`): about 130 MB per million vertices per frame. Tens of thousands of stroked segments fit a 16 ms frame; an overview of 100 000 items does not.
- **Every path batch is a full-window 4x MSAA pass** (`directx_renderer.rs:615`, `wgpu_renderer.rs:1563`), split wherever draw order interleaves primitive kinds (`scene.rs:320`); inside `paint_layer` order is ours (`window.rs:4760`), and `Path::push_triangle` is public (`scene.rs:876`).
- **Nothing rotates but paths.** `paint_glyph` fixes the sprite transform to the unit matrix (`window.rs:5110`). `PolychromeSprite`, which draws images, has no transformation (`scene.rs:749`); only monochrome SVG sprites take one (`scene.rs:718`). `rasterize_glyph` is crate-private (`text_system.rs:544`) and `get_font_for_id` returns a descriptor, not outlines or bytes (`text_system.rs:335`). There is no native route to rotated text, and none to a rotated view that holds text or images.
- **Other limits.** `Background` is a solid, a two-stop linear gradient or a pattern (`color.rs:784`); clipping is by axis-aligned content mask; images sample linearly.
- **An image is a cheap cache.** `paint_image` uploads an image to the atlas once, keyed by its id, and later frames reuse the sprite at device-pixel-snapped bounds; `drop_image` frees it (`window.rs:5280`, `5402`). A tile therefore costs one upload and nothing per pan frame.
- **Rasterisers.** vello 0.12.1 requires wgpu `^30.0.0`, the version this workspace pins, and needs compute shaders. vello_cpu 0.5.0 is released with it; 0.1.0, read locally, has SIMD, a `multithreading` feature, `glyph_run`, clip paths, blend and opacity layers and any affine. vello_hybrid 0.2.0 requires wgpu `^29` and has had no release since August. tiny-skia 0.11.4 is already in the lock file through resvg; it is single-threaded and draws no text.
- **The 3D side.** `graphite-ui-3d` now keeps one shared device, pooled staging buffers and asynchronous mapping (`gpu.rs:52`, `406`, `202`). A GPU 2D rasteriser would add no device and no new readback code, only vello.
- **Input.** Wheels report lines, touch surfaces pixels, pinch its own event, platform inertia further scroll events (`interactive.rs:575`, `592`); pointer moves carry no pen pressure (`interactive.rs:240`).

## Decision

```mermaid
flowchart LR
    app[application<br/>models, tiles, live data] -->|CanvasLayer, Item, TileSource, FrameHook| view[CanvasView]
    ext[CameraController, Tool, SnapProvider, policies<br/>built-in or the application's] -->|public API only| view
    core[graphite-ui-view] --> view
    view --> plan[planner<br/>cull, LOD, tiles wanted, budget]
    plan -->|Drawing regions| ras[Rasterizer<br/>VelloGpu at parity, else VelloCpu, or the application's]
    ras -->|tiles through SourceCache| paint[GPUI painter<br/>images, quads, paths]
    plan -->|native draws: overlay, live layers, upright labels| paint
    plan -->|CanvasStats, Quality| view
```

1. **A hybrid from the first release.** Retained content is rasterised off the UI thread into cached tiles that GPUI composites as images. The interactive layer (selection, handles, guides, items being dragged, tool previews, live layers) is painted every frame with GPUI's own primitives. Editors, focus, menus and anchored widgets stay ordinary GPUI.
2. **`Painter` records a `Drawing`.** A resolution-independent, immutable recording is the one input of every rasteriser, of the native painter, of snapshots and of SVG export. It carries any affine, clip paths, gradients and text at any angle from phase 1.
3. **`Rasterizer` is a trait; GPU-first once at parity, as 3D is.** `VelloCpu` needs no GPU and is deterministic, so golden images test it without a window; it is the default through phase 5, the test reference and the fallback. `VelloGpu`, vello on the shared `GpuContext`, arrives in phase 6 behind a feature and becomes the default once it passes the parity table. Where there is no compute-capable adapter, or after device loss, `VelloCpu` takes over automatically and the switch is reported through `Quality`, the badge and an event, never silently. An application may install its own.
4. **Tiles are a cache, not a mode.** A tile is a square of whole device pixels in screen-aligned space at the view's scale and rotation. Pan reuses tiles; a change of scale stretches cached tiles until exact ones arrive at rest; a change re-rasterises only the tiles it touches. Tiles load through the shared `SourceCache`, as map tiles do.
5. **The rasteriser is also the native painter's fallback.** What GPUI cannot draw (rotated text, radial gradients, clipped groups, images under rotation) is rasterised to a cached sprite, never dropped. `LayerCache` says per layer whether it is rastered or native, with defaults by layer type.
6. **Canvas text matches GPUI text.** Upright labels in an unrotated view are drawn by GPUI, live in the interactive layer or composited over the tiles, so they are hinted and identical to the chrome and the in-place editor. Only rotated text, or text in a rotated view, goes through the replaceable `TextEngine`, which also serves snapshots and SVG. GPUI shapes and caches line layouts, so the limit is the count, not the glyphs: an estimate of a thousand labels per frame, which the phase 1 benchmark confirms and `LodPolicy` holds as a cap. Labels hide below a zoom threshold and are culled by collision in the planner, by priority, so a 100 000 item overview draws a bounded few hundred.
7. **Layers are a trait, and so are items.** A `CanvasLayer` plans draws and answers picks; `ItemLayer`, `ImmediateLayer` and `TileLayer` ship. An `Item` reports bounds, paints into a `Painter` and answers hit, handle and snap queries.
8. **The view is two scaled axes and a rotation.** `View2d` maps each axis through a `Scale`, with aspect locked or free, then rotates in screen space, corrected by a `ViewConstraint`. Drawings, log plots, map zoom levels and rotated maps are one mechanism.
9. **No lock-in.** Bindings, presets, controllers, tools, pick and snap rules, LOD and budget policy, the rasteriser, the text engine, overlays and components are replaceable defaults in the forms ADR 0003 defines; an unconfigured canvas works.
10. **A pure planner, shared machinery, honest degradation.** The planner is testable without a window. Everything common with 3D comes from `graphite-ui-view`. Anything stale, deferred, loading or unsupported is in `Quality`.

## Rejected alternatives

- **GPUI-native as the only renderer, a raster cache deferred.** The simplest design, and right for small unrotated scenes. It cannot rotate text or images at all, and its path cost stops well short of an overview of 100 000 items; both needs are now early. It survives as the interactive layer and as `LayerCache::Native`.
- **Vello on the GPU for the whole frame, every frame.** A serious option: vello shares our wgpu version, and the 3D viewport already shows a frame read back per redraw from a shared device. It still needs a compute-capable adapter, so a CPU path must exist anyway; it pays a 14.7 MB readback and upload at 2560 by 1440 on pan frames that tiles make free; and handles would trail the pointer by a frame. It is kept as a `Rasterizer`, not as the architecture.
- **`VelloGpu` first, `VelloCpu` later.** The CPU path is the fallback, the test reference and the snapshot path, so it is needed in any case, and it alone meets phase 1. The default flips to `VelloGpu` once it passes parity (decision 3).
- **tiny-skia as the default rasteriser.** No new dependency and mature, but single-threaded per pixmap, without text, and unrelated to the GPU option, so the two would not look alike. It remains possible behind `Rasterizer`.
- **vello_hybrid.** It would add a second wgpu version to the build.
- **Rotated text as GPUI paths.** GPUI exposes no glyph outlines; unhinted outlines under 4x MSAA read poorly at label sizes; each label would add path vertices to the per-frame copy.
- **Native glyphs for every label.** GPUI cannot rotate glyphs, so rotated labels need the `TextEngine` in any case. Upright labels take the native path (decision 6); two paths are the price of identical text where text is read most.
- **Switching a layer between native and raster by item count.** Content would visibly change rendering as the view zooms. The choice is explicit per layer.
- **A closed set of shape or layer kinds; a GPUI element per item; a uniform camera with plot and map special cases.** As before: maps, plots, ink and sprites need kinds the library cannot foresee, elements do not reach 100 000 items, and special cases bypass the view.
- **Fixed input conventions, or a sticky mouse or trackpad mode.** Popular tools disagree on the bare wheel; it zooms by default and is one binding to change.
- **Owning models, routing, layout, projections or formats.** These stay above the library.

## Consequences

- vello_cpu and a text stack enter the dependency graph (Apache-2.0 or MIT), and vello with the `raster-gpu` feature; the notices file grows.
- Upright labels match the chrome and the editor; rotated ones are unhinted and differ slightly. A label is drawn above its tile set, so items of the same raster layer never cover it, and culling and the label cap are counted in `CanvasStats`.
- Zooming shows stretched tiles until the view rests, and a fast pan can outrun the margin; both are counted. Tile memory is a budget to tune.
- Two rasterisers from phase 6 mean a parity table, as in 3D.
- No pen pressure or tilt until GPUI reports them.
