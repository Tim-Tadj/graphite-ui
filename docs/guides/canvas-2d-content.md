# Streamed, plotted and live content on the 2D canvas

Beyond retained items, a canvas shows tiles loaded on demand (map imagery,
vector tiles, a huge image), raster images, plots with log and time axes
over millions of samples, content a frame hook changes, and ink. Each is an
ordinary layer, item or tool. Catalogue: [2D canvas](../components/canvas-2d.md).

| Need | Use |
| --- | --- |
| Map imagery, vector tiles, a 100 000 pixel image | a `TileSource` in a `TileLayer` |
| Pages or sheets drawn by your own renderer | a `SheetLayer`: [sheets](canvas-2d-sheets.md) |
| One raster image in a drawing | `Painter::image` with a `CanvasImage` |
| An icon or symbol from SVG, in one colour | `Painter::svg` with a `CanvasSvg` |
| Log or time axes | `LogScale`, `TimeScale` in `Scales`; their `ticks` |
| A series of millions of samples | `SampledLine` |
| Animation, simulation, playback | a `FrameHook<Space2d>` and the canvas `Clock` |
| Handwriting and sketches | `InkTool`, then `InkStroke` items |

## Tile sources

Implement `TileSource`: a `TilePyramid` (the corner of tile 0, 0, each
level's tile size in world units, coarsest first, and an extent or a
horizontal wrap) and `load`, which runs off the UI thread, several at once,
and may stop once its `Cancel` is raised. A tile is a `TileContent::Image`
or a `TileContent::Drawing` in world coordinates. `TilePyramid::halving`
builds the usual pyramid; levels need not halve.

```rust
struct Scan(TilePyramid);
impl TileSource for Scan {
    fn pyramid(&self) -> &TilePyramid { &self.0 }
    fn load(&self, tile: SourceTile, cancel: &Cancel) -> Result<TileContent, String> {
        let image = read_tile(tile, cancel)?; // your decoder
        Ok(TileContent::Image(image, ImageSampling::Nearest))
    }
}
let extent = WorldRect::new(DVec2::ZERO, DVec2::new(100_000., 60_000.));
let pyramid = TilePyramid::halving(extent, 9, 256);
canvas.add_layer(LayerProps::new("scan"), TileLayer::new(Scan(pyramid)), cx);
```

The layer picks the coarsest level with an image pixel per screen pixel,
loads tiles nearest the pointer first, and draws a missing tile from its
nearest loaded ancestor. `CanvasStats::source_pending` and `source_failed`
count what is missing, and `quality()` names the layer, with the error of a
failure. Tiles are painted natively while the view is level and through the
rasteriser when it turns. A world map wraps with `TilePyramid::wrap_x`.
`TileLayer::cache_policy` sets tile memory, loads at once and retries; a
failed tile is tried again on that back-off even while nothing moves.

## Images

`CanvasImage::from_rgba` (or `from_image`) holds straight-alpha pixels,
shared by every drawing and converted once per rasteriser; `from_bgra`,
`from_premultiplied` and `from_opaque` are painted without another copy. `Painter::image`
stretches one over a world rectangle, its first pixel at `rect.min`, with an
opacity and `ImageSampling::Linear` or `Nearest`. GPUI samples linearly and
cannot fade or turn an image, so a native layer draws a magnified nearest,
faded or turned image as a cached sprite.

`CanvasSvg::parse` reads a monochrome SVG once. `Painter::svg` records its
paths in one paint, each at its own opacity, so it stays sharp at any zoom
and angle and draws natively; colours, text and embedded images are ignored.

## Plots: scales and series

The view stays linear; a `Scale` maps data to the coordinates it shows, so
a log or time axis is data passed through `Scales`. `Scales::polyline` bends
straight data segments where a scale curves them; pixel-sized marks drawn at
`Scales::point` stay undistorted. Each scale's `ticks` gives values and
labels for an axis of a given length: nice steps, decades with their 2 to 9,
or calendar boundaries in UTC seconds.

```rust
let scales = Scales::new(TimeScale, LogScale::default());
let mut line = SampledLine::new(Stroke::new(Token::Accent, Length::Pixels(1.5)))
    .scales(scales);
line.extend(samples.iter().map(|s| DVec2::new(s.time, s.value)));
let id = canvas.add_layer(LayerProps::new("signal"), line, cx);
canvas.update_layer::<SampledLine, _>(id, cx, |line| line.extend(new_samples));
```

`SampledLine` is a native layer: each frame it draws at most four vertices
per pixel column from a min-max pyramid, so ten million samples pan and zoom
smoothly, and appended samples extend the pyramid. Samples must arrive in x
order; earlier ones are skipped. Pair it with `presets::plot()` and
`View2d::aspect` to zoom the axes apart, and add a `CanvasRuler` per axis:
[rulers, controls and export](canvas-2d-output.md).

## Frame hooks and the clock

`CanvasView::add_frame_hook` runs a `FrameHook<Space2d>` before each plan.
It may change layers through `CanvasState::layer_mut` and returns `true` to
ask for another frame; the canvas animates only while a hook asks.
`update_clock` plays, pauses, seeks and sets the rate of the `Clock` hooks
read.

## Ink

`InkTool` records the left button: each pointer sample is reported as
`CanvasEvent::InkSample` with its time, the wet stroke is the overlay, and
release reports `CanvasEvent::InkCommitted`. Add the stroke you want, as the
canvas changes no layer itself. GPUI reports no pen pressure, so
`widths_by_speed` thins a stroke as it speeds up, and `fit_ink` turns the
samples into a few smooth curves.

```rust
canvas.set_tool(Box::new(InkTool::new(Token::Text, 2.)), cx);
cx.subscribe(&canvas, |this, _, event: &CanvasEvent, cx| {
    if let CanvasEvent::InkCommitted(samples) = event {
        let mut samples = samples.to_vec();
        widths_by_speed(&mut samples, 3., 1., 800.);
        this.add_stroke(InkStroke::from_samples(Token::Text, 2., &samples), cx);
    }
}).detach();
```
