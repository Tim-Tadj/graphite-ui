# Sheets drawn by the application

A `SheetLayer` shows many sheets in one canvas: the pages of a drawing set,
boards, slides, scans. Your own renderer draws their pixels on your own
threads, at exactly the zoom the view rests at, so text and thin lines are
sharp at every zoom stop. Only sheets in view cost anything, so thousands
can share a canvas. Catalogue: [2D canvas](../components/canvas-2d.md).

![Sheets of a drawing set laid out in rows](../images/sheets-light.png)

| Need | Use |
| --- | --- |
| Pages one under the other, or in rows | `Sheet::column`, `Sheet::grid` |
| Sheets placed, scaled or turned freely | `Sheet::new(size).transform(..)` |
| Pixels from your renderer, on your scheduler | a `SheetSource` |
| A quick drawing first, the full one after | `SheetReply::draft`, then `finish` |
| Pixels handed over without a copy | `CanvasImage::from_bgra` |
| One memory limit for every layer and view | `SharedBudget` |

## Sheets and the layer

A `Sheet` has a size in its own units, with (0, 0) at its first pixel, and a
transform to the world. The two layouts place sheets of any sizes; build
the list yourself for anything else.

```rust
let sizes = pages.iter().map(|page| DVec2::new(page.width, page.height));
let sheets = Sheet::column(sizes, 24.); // or Sheet::grid(sizes, 4, 24.)
let layer = SheetLayer::new(Renderer::new(queue), sheets)
    .paper(ShapeStyle::filled(Token::Surface));
let id = canvas.add_layer(LayerProps::new("pages").pickable(false), layer, cx);
```

`paper` is drawn under each sheet, so a sheet shows before any pixels
arrive. `sheet_at` gives the sheet under a world point and the point in the
sheet's units, for your own tools. Put markups in an `ItemLayer` above.

## The source

`SheetSource::request` runs on the UI thread, so it only queues. Whoever
draws the request answers through its `SheetReply` from any thread, and the
canvas draws again by itself.

```rust
impl SheetSource for Renderer {
    fn request(&self, request: SheetRequest, reply: SheetReply) {
        self.queue.push(request, reply); // your scheduler
    }
}
// On one of your threads:
let (request, reply) = queue.next();
if !reply.is_cancelled() {
    let pixels = draw(request.sheet, request.rect, request.width, request.height);
    reply.finish(CanvasImage::from_bgra(request.width, request.height, pixels)?);
}
```

A `SheetRequest` names the sheet, the rectangle to draw in the sheet's
units and the size of the image in device pixels; `scale` is device pixels
per unit. Each sheet in view is asked for twice over:

- an `overview`, the whole sheet at a low resolution, asked for first. It
  shows at once, stands in for what is missing and is all that is drawn
  while a sheet is small on screen;
- tiles at the exact scale of the view, once the zoom has rested for
  `SheetLayer::settle` seconds. A zoom on its way asks for nothing. Until
  the tiles arrive, the tiles of the scale before and the overview show.

`SheetLayer::prefetch(pixels)` also asks for what lies that far outside the
view, marked `prefetch`, so the next page is there when turned to. Order
your queue by `prefetch` (last), `overview`, `generation` (newest first: it
counts the scales rested at), then `distance` in pixels from the pointer.

`SheetReply::cancel` is raised when a tile leaves the view, the scale
changes or the sheet is invalidated: check it before and while drawing.
`draft` shows a quick or partial image until `finish`; `fail` reports an
error, which the layer shows in `quality()` and asks for again on the
back-off of its `cache_policy`. A reply dropped unanswered counts as failed.

## Pixels without a copy

| Your renderer gives | Use | Cost |
| --- | --- | --- |
| BGRA, straight alpha or opaque | `CanvasImage::from_bgra` | none: the buffer is what is painted |
| RGBA, premultiplied | `CanvasImage::from_premultiplied` | one pass in place |
| RGBA, every pixel opaque | `CanvasImage::from_opaque` | one channel swap in place |
| RGBA, straight alpha | `CanvasImage::from_rgba` | a copy on the UI thread when first painted |

The first three convert on the thread that calls them, so do it on yours;
`Painter::image` and `TileContent::Image` take them just the same.

## Changing content

```rust
canvas.update_layer::<SheetLayer, _>(id, cx, |layer| {
    layer.invalidate(3);               // sheet 3 changed: ask again
    layer.set_sheets(new_layout);      // moved, added or removed sheets
});
```

An invalidated sheet keeps its old pixels until the new ones arrive. A sheet
with a `Sheet::key` keeps its pixels wherever `set_sheets` moves it; one
without keeps those of its index, so invalidate an index that changed.

## Memory

`cache_policy` sets the layer's own tile memory and how many requests are
out at once. To hold several layers or views to one limit, give each the
same `SharedBudget`; `TileLayer::budget` takes one too. A layer over the
limit gives up what it no longer shows, never what is on screen.

## Limits

- Images are painted directly while the view and the sheet are level; a
  turned view or sheet goes through the canvas rasteriser, which is slower.
- `snapshot` and `export_svg` draw the pixels the layer holds, not new ones.
- A sheet under two pixels across is not asked for; one view asks for at most
  256 tiles of a sheet (past that, its overview), draws the 4096 sheets nearest
  its centre and has 2048 requests out, up to half of them for sharp tiles.
- Example: `cargo run --release -p graphite-ui-canvas --example sheets` ([variables](../contributing.md)).
