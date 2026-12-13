# Drawing, measuring and snapping on the 2D canvas

Three tools place points by clicks on a [canvas](canvas-2d.md): `DrawTool`
makes shapes, `MeasureTool` reads lengths, areas and angles, and both snap
to the line work of your content through `SegmentSnap`. Shapes go into an
`ItemLayer` you name; measurements are reported for you to keep. The
[`drafting`](../../crates/graphite-ui-canvas/examples/drafting.rs) example
does all three on a floor plan. Catalogue: [2D canvas](../components/canvas-2d.md).

| Need | Use |
| --- | --- |
| Lines, paths, boxes, ellipses, arcs, revision clouds, freehand | `DrawTool::new(DrawKind::..)` |
| The same shape from stored points | `DrawKind::item`, `arc_through`, `cloud_path` |
| A length, path, area, perimeter, angle, radius or count | `MeasureTool::new(MeasureKind::..)` |
| A drawing scale, a calibration from a known length | `Calibration::uniform`, `::new`, `::from_known` |
| Feet and inches, or any other units | your `UnitFormat`; `DecimalUnits` is the default |
| Snapping to content with millions of segments | `CanvasView::set_segments` with a `SegmentIndex` |
| Adding an item with undo yourself | `CanvasView::insert_item` |

## Drawing

![A cloud drawn on a plan and a polyline snapping to a wall's end](../images/canvas-draw-light.png)

Set the tool with the kind, a style and the layer to draw into. A click
places a point and the shape follows the pointer; a line, rectangle or
ellipse can also be dragged out in one press. Paths, polygons and clouds
end on a double click or Enter, Backspace takes the last point back and
Escape drops the shape. Shift holds a line to steps of 45 degrees
(`angle_step`) and a rectangle or ellipse to a square. The canvas's own
Enter and Backspace commands give way to a shape in progress; where your
shortcut or focus takes a key first, hand it on with `CanvasView::tool_key`.

```rust
let style = ShapeStyle::stroked(Stroke::new(Token::Danger, Length::Pixels(1.5)));
let tool = DrawTool::new(DrawKind::Cloud).style(style).layer(markup);
canvas.update(cx, |canvas, cx| canvas.set_tool(Box::new(tool), cx));
cx.subscribe(&canvas, |_, _, event: &CanvasEvent, _| {
    if let CanvasEvent::Drawn(drawn) = event {
        // drawn.kind, drawn.points and, once added, drawn.item
    }
})
.detach();
```

Each finished shape is added to the layer as one [history](canvas-2d-editing.md)
step and reported as `CanvasEvent::Drawn` with its points and `ItemKey`.
Without a layer, or with `CanvasOptions::apply_edits` off, it is only
reported; build the item with `DrawKind::item`. Built-in items carry
handles, so a drawn shape reshapes with `SelectTool` at once.

`gesture` picks how presses become points: `Points` (above), `Drag` (the
drag is the shape) or `ClickOrDrag` (a click makes a default size). Alt
draws a box from its centre, a right click or a click on a loop's first
point ends it, and `reposition_key("space")` moves the shape mid-drag.
`set_tool_mode(ToolMode::Once)` returns to Select with the shape selected
after `CanvasEvent::ToolFinished`; `rearm_last_tool` arms it again, as on a
`CanvasEvent::KeyTapped` of Space. `set_tool_cursor` shows a colour dot or
a ghost by the pointer; Freehand strokes `join_within` a time are one item.

## Measuring

![An area being measured over rooms of a plan, with its reading](../images/canvas-measure-light.png)

A `Measurement` is a kind and its points in canvas coordinates; its
readings take the scale. `Calibration` is real units per canvas unit, one
factor or one per axis for a sheet stretched one way, and
`Calibration::from_known` makes it from two points a known length apart.
`UnitFormat` writes lengths, areas, angles and counts.

```rust
let scale = Calibration::uniform(0.02); // 50 canvas units to the metre
let format: Arc<dyn UnitFormat> = Arc::new(DecimalUnits::new("m", 2));
let tool = MeasureTool::new(MeasureKind::Area).scale(scale).format(format)
    .typed_input(true).typed_unit("m")
    .readout(|p| Readout::new().line(Glyph::Ruler, format!("{:.2} m", p.length)));
canvas.update(cx, |canvas, cx| canvas.set_tool(Box::new(tool), cx));
// On CanvasEvent::Measured { measurement, last }:
let square_metres = measurement.value(&scale);
```

| Kind | Points | Reads |
| --- | --- | --- |
| `Length` | two | the distance |
| `Polyline` | any, ended by hand | the length along the path |
| `Area`, `Perimeter` | a loop, ended by hand | inside the loop less its holes; around the loop and its holes |
| `Angle` | three | the angle at the middle one |
| `Radius` | three | the radius of the circle through them |
| `Count` | any, ended by hand | how many |

End a loop with Alt held to go on with a hole. The result arrives as
`CanvasEvent::Measured` with its last point, where `start_from` begins the
next; nothing is added to a layer: wrap it in an `Item` whose `paint` calls
`Measurement::paint`, as the example's `Dimension` does. With `typed_input`
(here and on `DrawTool`) a number typed mid-shape, `5`, `5<45` or `<45`,
read by `typed_parse`, fixes the next segment; Tab, Enter and Esc work the
entry. A typed value beats Shift, Shift a snap, and a snap the view's
`set_ortho_lock` and `set_polar_angles`. `prompt_at` asks for one value
with an `InlineEntry` at an `Anchor`.

## Snapping to content

Items snap by their `snap_points`, which suits hundreds of them. For the
line work of a whole sheet, give the canvas its segments once: a
`SegmentIndex` is built off the UI thread if you like, shared by `Arc`, and
placed in the world by a transform, so the same index serves a sheet
wherever it lies. One sheet's segments replace what that sheet had.

```rust
let index = SegmentIndex::new(segments).centers(circle_centres);
canvas.update(cx, |canvas, _| {
    canvas.set_segments(sheet_id, Arc::new(index), sheet_to_world);
});
```

`SegmentSnap`, a default provider, looks only at segments near the pointer:
a million cost microseconds a move. Within the snap radius it prefers an
endpoint, crossing, midpoint or centre, then the perpendicular foot from
the last point, then the nearest point of a segment, each shown by its
mark. Limit the kinds with a `SnapQuery`'s `kinds` and `SEGMENT_KINDS`, or
ask `CanvasState::snap_to_segments` or `SegmentIndex::snap` yourself.
