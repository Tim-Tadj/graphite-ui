# 3D navigation and tools

Part of the [3D viewport](viewport-3d.md). Input goes to the tools first, then
through the preset's bindings to the controller the preset names.

## Presets

| Preset | Feels like | Controller |
| --- | --- | --- |
| `presets3d::cad()` (default) | AutoCAD, Revit, Fusion | `Orbit` about the point under the cursor |
| `presets3d::blender()` | Blender | `Orbit` about the middle of the frame |
| `presets3d::map()` | Google Earth, Cesium | `Map`, with glide after a pan |
| `presets3d::game()` | Unity and Unreal fly-through | `FirstPerson` |

`set_preset` swaps bindings, shortcuts and controller; the camera stays put.

| Input | CAD | Blender | Map | Game |
| --- | --- | --- | --- | --- |
| Left drag | Orbit | | Slide the ground | Alt: orbit |
| Middle drag | Pan | Orbit | Tilt and turn | Pan |
| Shift middle drag | Orbit | Pan | | |
| Right drag | Pan | | Tilt and turn | Look |
| Wheel, pinch | Zoom to the cursor | Zoom to the middle | Zoom to the cursor | Move to the cursor |
| Double click | Centre | Centre | Zoom in | Centre |
| Keys | | | N north up | W A S D, Q E down and up |

Every preset shares Home or F to fit, 1, 3, 7 (Ctrl for the opposite) and 0
for front, right, top and isometric, and 5 to switch perspective and
orthographic at the same scale. A touchpad pans (orbits in Blender) and
pinches to zoom. While an orbit drag is on, a dot marks the point it turns about.

Keys are commands, so rebinding, the palette and menus cover them, the
game's W A S D, Q and E and the map's N included; a held move key moves until
it is released, and run from a menu it steps:

```rust
let preset = viewport.read(cx).preset().clone();
Commands::register(presets3d::commands(&preset), cx).detach();
```

## Controllers

`Orbit` is a turntable about `up` that keeps the horizon level and turns
about the point under the press; over empty space it turns about the
selection's middle, then the last pivot if either is in view, then the depth
of the scene's middle. Zoom keeps the point under the cursor, holds the last
zoom's depth over empty space and stops just short of the surface. `Map` slides the grabbed ground point under
the cursor, slows near the horizon, keeps the tilt between straight down and
`min_elevation` and the eye above the ground; `Map::flat` with an
orthographic camera is a 2.5D map. `FirstPerson` looks about the eye with the
pitch clamped and moves while keys are held, at `speed` or, at 0, half the
distance to what is ahead per second, `fast` times quicker with Shift down;
`walk(height)` follows the ground.

```rust
viewport.update(cx, |viewport, cx| {
    viewport.set_preset(presets3d::game());
    let walk = FirstPerson::new(Orbit::default()).walk(1.7).speed(4.);
    viewport.set_controller(Box::new(walk));
});
```

Any `CameraController<Space3d>` can replace them, for a globe, a follow
camera or a game pad; it reads picks and bounds through the same queries,
and its `tick` keeps it moving while it holds something.

## Moving from code

`fit`, `look`, `look_from`, `set_projection` and `run_command` ease over
`NavOptions::transition_ms`; `fly_to` eases to any camera, turning the
shortest way. Any input stops a flight, and reduced motion jumps. `perform`
runs an `Action` as if a binding had made it, which is how the view cube
orbits. A `Bookmark` is plain data, with serde under the `serde` feature:

```rust
let saved = viewport.read(cx).bookmark("North wall");
viewport.update(cx, |viewport, cx| viewport.apply_bookmark(&saved, cx));
```

## View cube, grid and layers

The view cube sits in the top right: a click on a face, edge or corner
flies to one of 26 views, a drag orbits. `ViewportOptions::gizmo` removes it
and `axis_labels` names its faces. `ViewportOptions::grid` lays a grid on any
plane, never picked or fitted:

```rust
viewport.update_options(cx, |options| {
    options.grid = Some(Grid::horizontal(DVec3::new(500_000., 6_400_000., 0.)));
    options.axis_labels = Some(["E", "W", "N", "S", "Up", "Down"]);
});
```

`LayerPanel` shows the scene's layers by `Layer::group` path. It changes the
viewport's scene itself and reports `LayerPanelEvent::Changed`:

```rust
let layers = cx.new(|cx| LayerPanel::new(&viewport, window, cx));
panel().child(PanelHeader::new("Layers")).child(layers.clone())
```

## 3D mice

The library ships no device driver. Read the device yourself and feed it in;
`presets3d::motion` binds push to pan and zoom, twist and tilt to orbit or
look, and button 0 to fit.

```rust
viewport.update(cx, |viewport, cx| {
    viewport.motion(MotionInput::Axes([tx, ty, tz, rx, ry, rz]), cx);
});
```

Tools that measure, select and snap: [measuring, selecting and
snapping](viewport-3d-tools.md).
