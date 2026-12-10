# 3D measuring, selecting and snapping

Part of the [3D viewport](viewport-3d.md). Tools see input before the
bindings, so a tool can claim the left button while the middle button still
pans and the wheel still zooms.

| Need | Use |
| --- | --- |
| Measure a distance, path, area, height or angle | `MeasureTool` with a `MeasureKind` |
| Keep and show measurements | `ViewportEvent::Measured`, `set_measurements` |
| Select by click, box or lasso | the `view.select` binding, `SelectTool` |
| Move, tilt, resize or flip a section | `SectionTool`, see [sections](viewport-3d-lines.md#moving-sections) |
| Read or set the selection | `selection`, `set_selection`, `SelectionChanged` |
| Snap to points, ends, middles, edges and faces | on by default for tools; `snap_at` |
| Your own interaction | a `Tool<Space3d>` on `tools_mut()` |

## Tools

`tools_mut()` gives the `ToolStack` and the `ToolContext` it works on.
`set_tool` replaces the active tool; popping every tool returns to plain
navigation. Escape (`view.cancel`) cancels the gesture, then the tool, then
the selection, and never moves the camera.

```rust
viewport.update(cx, |viewport, _| {
    let (tools, tool_cx) = viewport.tools_mut();
    tools.set_tool(Box::new(MeasureTool::new(MeasureKind::Area)), tool_cx);
});
```

## Measuring

A click places a point on the snapped position, and the measurement follows
the pointer until it is complete: two points for `Distance` and `Height`,
three for `Angle`, and a double click or Enter ends a `Polyline` or `Area`.
The finished `Measurement` arrives as `ViewportEvent::Measured`. It is plain
`f64` data with serde under the `serde` feature; your application keeps it
and hands back what should stay on screen, with its readout in
`ViewportOptions::unit`:

```rust
ViewportEvent::Measured(measurement) => {
    self.kept.push(measurement.clone());
    viewport.update(cx, |viewport, cx| viewport.set_measurements(self.kept.clone(), cx));
}
```

`length` and `delta` give the path and the axis deltas; `height(up)` the
rise; `areas(up)` the area on the plane fitted through the points and the
area in plan; `angle` the angle at the middle of three points, or between two
edges given as four points.

## Selecting

With no tool active, a click selects what it hits: Ctrl toggles, Shift adds,
both remove, and a click on nothing clears. `SelectTool::new()` drags a box
and `SelectTool::new().lasso()` an outline; a click still selects. A box
dragged rightwards takes what is wholly inside, leftwards what it touches;
`InputPreset::containment` or the tool's `containment` changes that.
Regions are computed from the scene's geometry off the UI thread, so both
renderers select the same set.

A `SelectionSet` holds element indices per layer as ranges, and whole layers.
Both renderers tint its pixels with the accent colour and outline them
(`RenderSettings::highlight`); the viewport reports `SelectionChanged` and
orbits about its middle when the pointer is over empty space. Regions skip
what sections cut away. `ViewportOptions::granularity` widens a hit to its
polyline or layer (`SelectGranularity`), and `occlusion: Occlusion::VisibleOnly`
keeps only what the frame on screen shows inside the region.
`select_region` runs a region from code; the free function
`select_region` does the same on any scene and camera.

## Snapping

While a tool is active the pointer snaps within a few pixels: cloud points
first, then corners and line ends, middles, the nearest point on an edge, and
the surface itself. A square marks the snap. Alt held suspends it and F3
(`view.toggle_snap`) turns it off. `snap_at(position, kinds)` asks the same
question from code. `snapping_mut()` holds the providers: keep
`ElementSnap`, add your own `SnapProvider<Space3d>`, such as arc centres, or
replace the `PrioritySnap` resolver.

## Writing a tool

A tool reads `event.world`, `cx.snap` and `cx.hover`, and acts through the
`ToolContext`: `set_overlay` draws layers, labels at world points and a
screen outline over the scene; `events` are emitted as `ViewportEvent`s;
`select_region` asks for a region selection; changing `camera` or the
`scene` (through `Arc::make_mut`) moves or edits the view.
