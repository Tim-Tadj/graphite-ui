# Styling the 2D canvas

Strokes take dashes and end markers, fills take gradients and hatches,
rectangles take shadows, and any part of a drawing can be clipped to a path
or drawn as a group with opacity and one of sixteen blend modes. Everything here draws the
same in tiles and in native layers: dashes and markers are geometry, and
what GPUI cannot draw (gradients, hatches, shadows, path clips, groups, glyph runs) turns
a native drawing into a cached sprite. Catalogue: [2D canvas](../components/canvas-2d.md).

| Need | Use |
| --- | --- |
| Dashed or dotted lines | `Stroke::dash(Dash::pixels(..))` or `Dash::world(..)` |
| Arrowheads, diamonds, circles, bars at stroke ends | `Stroke::start` and `Stroke::end` with a `Marker` |
| A gradient or a hatch | `Fill::linear`, `Fill::radial`, `Fill::hatch` in `ShapeStyle::filled` |
| A drop shadow | `ShapeStyle::shadow` on a rectangle |
| Clipping to a shape | `Painter::push_clip_path` and `pop_clip` |
| Faded or multiplied groups | `Painter::push_group` with a `Blend`, then `pop_group` |
| Text in a font a document embeds | `Painter::glyphs` with a `GlyphRun` |
| Text that reads over lines | `TextStyle::halo` or `Painter::glyphs_with_halo` with a `Halo` |
| The same mark many times | a `Symbol` placed with `Painter::symbol` |
| Less detail when small | `PaintCx::lod`, `LodPolicy::proxy_pixels` |

## Dashes and markers

A `Dash` holds up to four on and off lengths, in pixels (constant at any
zoom) or world units, continuous along each subpath; `offset` shifts it.
Dashes shorter than `LodPolicy::min_dash_pixels` draw solid, faded by their
share of on, so a zoomed-out dashed line keeps its weight. A `Marker` is
sized by the stroke's width and turned along the last segment; the line
stops short of filled markers. `Marker::Path` is your own shape in stroke
widths, pointing along +x with its tip at the origin.

```rust
let link = Stroke::new(Token::Text, Length::Pixels(1.5))
    .dash(Dash::pixels(&[6., 3.]))
    .end(Marker::Arrow);
painter.polyline(&[from, bend, to], &link);
```

## Fills, shadows and groups

A `Fill` is a solid `Paint`, a gradient of any number of stops in item
coordinates, or a hatch of lines anchored at the item's origin, so it lines
up across tiles. `ShapeStyle::filled` takes a `Paint` or a `Fill`.

```rust
let stops = [(0., Token::Accent), (1., Token::Info)];
let style = ShapeStyle::filled(Fill::linear(rect.min, rect.max, stops))
    .shadow(Shadow::new(Paint::Faded(Token::Text, 0.4), DVec2::new(2., 2.), 3.));
painter.rect(rect, &style);
painter.push_group(0.5, Blend::Multiply);
painter.polygon(&outline, &ShapeStyle::filled(Fill::hatch(Token::Warning, 0.8, Length::Pixels(6.))));
painter.pop_group();
```

Shadow offsets and blur are logical pixels on screen, so shadows fall down
and right in a rotated view. `Blend` has the separable modes (`Multiply`,
`Screen`, `Overlay`, `Darken`, `Lighten`, `ColorDodge`, `ColorBurn`,
`HardLight`, `SoftLight`, `Difference`, `Exclusion`) and `Hue`,
`Saturation`, `Color` and `Luminosity`; `Blend::name` is the CSS spelling
that SVG export writes.

## Glyph runs

`Painter::text` shapes a string in an installed font. Content that brings
its own fonts and glyph positions, such as a page or a text box of one, is
drawn with `Painter::glyphs`: a `GlyphRun` is the font's bytes, an em size,
a paint and glyph ids with their origins on the baseline. It is placed by
the transform in force like a shape, so it scales and turns with it, and
SVG export writes its outlines (`GlyphRun::outlines`).

```rust
let font = FontBytes { data: Arc::new(bytes), index: 0 };
let glyphs = vec![(36, DVec2::ZERO), (72, DVec2::new(8.7, 0.))];
painter.glyphs(&GlyphRun::new(font, 12., Token::Text, glyphs), baseline_start);
```

Keep one `Arc` of the bytes per font: rasterisers cache a font by it.

## Halos

A `Halo` strokes the letters' outline in its paint under their fill, round
joined, half its width outside them, so that a caption reads over walls and
hatches. Tiles, native layers and SVG (`paint-order="stroke"`) draw it alike.
An em under `HALO_MIN_PIXELS` (6 logical pixels) on screen drops it, as it
would bury the letters; export always keeps it. Haloed text is never a
thinned label. A native layer draws it as triangles each frame (tens of
microseconds a label), so put hundreds of haloed labels in a raster layer.

```rust
let halo = Halo::new(Token::Background, Length::World(0.3 * size));
painter.text("Office", at, &TextStyle::default().halo(halo));
painter.glyphs_with_halo(&run, baseline_start, halo);
```

## Symbols

A `Symbol` records a drawing once in its own coordinates; `Painter::symbol`
places it with any `DAffine2` and optionally one `Paint` for all of it, such
as a highlight. Text in a symbol is drawn by the rasteriser.

```rust
let pin = Symbol::record(|p| {
    p.polygon(&[DVec2::ZERO, DVec2::new(-6., -14.), DVec2::new(6., -14.)], &style);
    p.ellipse(DVec2::new(0., -14.), DVec2::splat(6.), &style);
});
for (at, hot) in sites {
    let paint = hot.then_some(Paint::Token(Token::Danger));
    painter.symbol(&pin, DAffine2::from_translation(at), paint);
}
```

## Level of detail

`PaintCx::lod` is the zoom level from `LodPolicy::zoom_thresholds`, so an
item can paint less when far out. Whatever it paints, an item under
`LodPolicy::proxy_pixels` (3 by default) draws as a rectangle of its main
paint, and under `drop_pixels` it is left out; both are counted in
`CanvasStats` and reported by `quality()`. Set `proxy_pixels` to zero to keep
full drawings.
