# Rulers, controls and export on the 2D canvas

Around a canvas sit rulers and on it a minimap, a zoom control and a scale
bar; out of it come images and SVG. None shows unless added. Catalogue:
[2D canvas](../components/canvas-2d.md).

| Need | Use |
| --- | --- |
| Axes along the edges, a plot's axes | `CanvasRuler` per axis |
| An overview to pan and zoom from | `Minimap` |
| Zoom buttons, a scale bar, statistics, a quality badge | `CanvasOptions::zoom_control`, `scale_bar`, `stats`, `backend_badge` |
| A PNG of any size | `CanvasView::snapshot` |
| Vector output with text as text | `export_svg` |

## Rulers

`CanvasRuler` is an entity bound to the canvas: it shows one axis through a
`Scale` (linear by default), a marker at the pointer, the selection's
extent and a unit, and hides while the view is rotated. Place the x ruler
flush above the canvas and the y ruler flush left of it, with a corner of
`metrics().ruler_wide` by `metrics().ruler`.

```rust
let x = cx.new(|cx| CanvasRuler::new(&canvas, RulerAxis::X, cx).unit("mm"));
let y = cx.new(|cx| CanvasRuler::new(&canvas, RulerAxis::Y, cx).scale(LogScale::default()));
cx.subscribe(&x, |this, _, event: &RulerEvent, cx| {
    if let RulerEvent::GuideRequested { world, .. } = event {
        this.add_guide_at(world.y, cx); // a horizontal guide; yours to draw
    }
}).detach();
```

The wheel over a ruler zooms about the pointer: that axis alone where the
preset zooms the axes apart, as `presets::plot()` does, else both. Dragging
along a ruler pans its axis; dragging from it into the canvas shows a guide
line there and reports `RulerEvent::GuideRequested` on release
(`CanvasView::preview_guide` shows one from your own control). Labels that
would touch each other or the unit are left out. Without a canvas, `Ruler`
draws ticks the caller places.

A pointer move repaints the canvas only while something shows the pointer:
each ruler holds a `PointerWatch`, and `watch_pointer` gives one to your own
readout.

## Minimap

`Minimap` shows every visible layer's extent, turned with the view, and
outlines the view. Dragging pans the canvas, a press outside the outline
centres it there and the wheel zooms. The canvas plans it as a second view
whose tiles share its cache, without labels. `CanvasOptions::minimap(true)`
puts one bottom right, above the statistics; to place your own, make one,
and it fills its parent:

```rust
let map = cx.new(|cx| Minimap::new(&canvas, cx));
CanvasPane::new(&canvas).child(div().absolute().left_2().bottom_2().w_48().h_32().child(map))
```

## Zoom control, scale bar, statistics and badge

`CanvasOptions::zoom_control(true)` puts zoom out, in and fit, with the zoom,
at the top right; they run the canvas's commands. `scale_bar("m")` shows a
round length in world units along x at the bottom left. `stats(true)` shows
`ViewInfo::stats` bottom right and `backend_badge` (on by default) a warning
top left while the picture is lastingly reduced, such as drawn on the CPU:
the view core's `StatsOverlay` and `QualityBadge`, usable over any view.
The canvas lays its own overlays out so that none covers another at any
size; keep your own children clear of the corners it uses.

## Snapshots

`CanvasView::snapshot` rasterises the view, or `SnapshotOptions::region` of
it, at any `size` and `scale`, off the UI thread, through the canvas's own
rasteriser. Every visible layer is drawn with its text; selection and tool
overlays are not, and content still loading is drawn as it stands.

```rust
let mut options = SnapshotOptions::default();
(options.size, options.scale) = (Some((1600, 1000)), 2.);
let job = canvas.read(cx).snapshot(&options, cx);
cx.spawn(async move |_, _| {
    if let Some(image) = job.await { image.save("canvas.png").ok(); }
}).detach();
```

## SVG

`export_svg(canvas.read(cx).layers(), &SvgOptions::default())` writes the
visible layers of a world rectangle (`region`, else all) as SVG at `scale`
units per world unit: shapes as paths with gradients, dashes and markers as
the rasterisers draw them, text as `<text>`, images embedded as PNG.
