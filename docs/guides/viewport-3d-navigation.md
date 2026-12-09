# 3D navigation and tools

Part of the [3D viewport](viewport-3d.md). Input goes to the tools first, then
through the preset's bindings to the controller.

## Mouse and keys

The default, `presets3d::cad()`, is the drafting preset with orbit:

| Input | Does |
| --- | --- |
| Middle drag, right drag | Pan; the point you grabbed stays under the cursor |
| Left drag, Shift middle drag, Shift touchpad | Orbit about the point under the press |
| Wheel, pinch, Ctrl middle drag | Zoom toward the point under the cursor |
| Double click | Centre on the point; later orbits turn about it |
| Home or F, middle double click | Fit everything |
| 1, 3, 7 (Ctrl for the opposite), 0 | Front, right, top, isometric |
| 5 | Switch perspective and orthographic, keeping the scale |

## Controllers and commands

`Orbit` is a turntable about `up` (+Z by default) that keeps the horizon
level; `NavOptions::pivot` picks what it turns about. Fit, centre, zoom
buttons and the standard views ease over `NavOptions::transition_ms`, and a
binding with `ActionParams::glide` carries a drag on; both stop at once when
the system asks for reduced motion.

The commands also run from code (`fit`, `look`, `set_projection`,
`run_command`, `set_camera`) and answer `RunCommand`, so they can sit in a
command palette.

```rust
viewport.update(cx, |viewport, cx| {
    viewport.set_preset(presets3d::cad());
    viewport.set_controller(Box::new(Orbit::new(NavOptions::default()).up(DVec3::Z)));
    viewport.look(StandardView::Top, cx);
});
```

Any `CameraController<Space3d>` can replace `Orbit`, for a globe, a
walkthrough or a game pad; it reads picks and bounds through the same queries.

## Tools

A `Tool<Space3d>` on `tools_mut()` sees input before the bindings, so a
measuring, drawing or selection tool can claim the left button while the
middle button still pans. `view.cancel` cancels the gesture, then the tool,
and never moves the camera. `ToolContext` gives a tool the camera, the frame
size and what is under the pointer.
