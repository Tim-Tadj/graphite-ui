# View core

`graphite-ui-view` is the shared core under the 3D viewport and any 2D view
(canvas, map, plot, schematic, diagram). It has no renderer: input bindings
and presets, navigation, tools, selection, picking, snapping, jobs, a
streaming cache, pacing and quality. Every behaviour is a default you can
replace per view: logic is a trait, numbers are data, discrete actions are
commands. Catalogue: [view core](../components/view-core.md).

```mermaid
flowchart LR
    input[GPUI events] -->|ViewInput| tools[ToolStack]
    tools -->|Pass| router[InputRouter + InputBindings]
    router -->|Action| ctl[CameraController]
    ctl -->|proposed pose| view[your view]
    keys[Commands + Keymap] -->|view.fit, view.cancel| view
    view --> cache[SourceCache] --> jobs[Job]
```

| Need | Use |
| --- | --- |
| Name a view's pose, point, pick and context once | implement `ViewSpace` |
| Mouse, wheel, touchpad, pinch, held keys, 3D mice | `InputBindings` of `Trigger` → action id |
| A ready set of bindings and shortcuts | `presets::standard`, `cad`, `modeller`, `map`, `image`, `design`, `plot` |
| Turn raw events into actions | `InputRouter` with a `DeviceClassifier` |
| Pan and zoom a 2D view | `View2d` and `PanZoom2d` |
| Eased moves and drag glide | `Transition`, `Inertia` |
| Selecting, measuring, drawing | `Tool` in a `ToolStack`; `EditGesture` for a change in progress |
| Click and box selection rules | `SelectionPolicy`, `Containment`, `SelectionOps` on `Selection` |
| Which candidate a click hits | `PickPolicy` (`NearestPick`) |
| Snap to grid, geometry, guides | `Snapping` of `SnapProvider`s and a `SnapResolver` |
| Background work with cancel and progress | `Job`, shown in the task list through `into_tracked` |
| Stream tiles or nodes under a memory budget | `SourceCache` with a `CachePolicy` |
| Frame budgets and level of detail | `Pacer`, `BudgetPolicy`, `LodPolicy`, `Quality` |
| Axis ticks and scale bars | `nice_steps`, `Ticks`, `scale_bar` |

## Bindings and presets

A view owns its `InputBindings`; nothing is process-wide. The most specific
trigger wins (a device class beats any scroll, a held key beats none), then
the earliest. `conflicts()` lists triggers bound twice, for a settings page.

```rust
let mut preset = presets::cad();
preset.bindings.unbind(&Trigger::drag(Button::Middle).with(Modifiers::SHIFT));
preset.bindings.bind(Binding { trigger: Trigger::drag(Button::Right),
    action: actions::ORBIT.into(), params: ActionParams::default().speed(0.5) });
Commands::register(view_commands(&preset), cx).detach();
```

The defaults: middle drag pans, the wheel zooms about the cursor, a touchpad
scroll pans and Ctrl with it zooms (as does a pinch), Space with left drag
pans, Alt held suspends snapping. Discrete actions (`view.fit`, `view.zoom_in`,
`view.cancel` on Escape, `view.toggle_snap`) are `Command`s: `view_commands`
makes them with the preset's `Keymap`, and users rebind them like any other
command with `Commands::set_keymap`. Answer `RunCommand` for them on the
view's focus handle. Your own actions are just new ids in your bindings.

## Routing input

Offer each event to the tools first, then route what they pass:

```rust
let input = ViewInput::from(event);
let event = ToolEvent { input: input.clone(), world, time };
if self.tools.dispatch(&event, &mut self.cx) == Flow::Pass {
    let opts = &self.preset.input;
    for action in self.router.handle(&input, &self.preset.bindings, &DefaultClassifier, opts) {
        if let Some(pose) = self.controller.navigate(&self.pose, &action, &self.queries()) {
            self.pose = self.constrain(pose);
        }
    }
}
```

`Action::amount` is in steps (wheel notches, pinch steps, drag height), so a
zoom is `params.step.powf(amount)` whatever the device. The classifier
decides wheel or touchpad per event: pixel deltas and touch phases are a
touchpad. On Windows and macOS wheel lines are a wheel, fractions of a notch
too, as high-resolution wheels send; on Linux, where X11 sends a touchpad as
lines, fractions are a touchpad. Replace it for unusual hardware.

## Tools, selection and snapping

The active tool is the top of the `ToolStack` (push modal tools over it;
returning `Flow::Finished` pops one), then always-on tools, then bindings.
`ToolStack::cancel` is the Escape chain: the gesture, then the tool, then
`CancelStep::Selection` for you to clear. `ModifierPolicy` maps Ctrl to toggle,
Shift to add and both to remove; `SelectionOps::apply` works on any store,
including `graphite_ui::Selection`. Snapping resolves each axis on its own, so
a guide can hold x while the grid holds y; `Snapped::offset` moves a group.

## Jobs and streaming

`Job::spawn` runs a closure on a GPUI background executor with a `Cancel`
flag and `TaskProgress`; dropping the handle cancels it. Hand
`job.into_tracked(executor)` to `TaskSpec::run_once` to show it in the task
list. `SourceCache::plan(wanted, now)` returns the loads to start this frame,
cancels the unwanted, retries failures with back-off and evicts the least
recently drawn; `CacheKey::stand_in` names a coarser key to draw meanwhile.

## Replacing behaviour

Implement the trait: `CameraController`, `DeviceClassifier`, `Tool`,
`SelectionPolicy`, `PickPolicy`, `SnapProvider`, `SnapResolver`, `Eviction`,
`BudgetPolicy`, `FrameHook`, `Ticks`. Built-ins use only public API, so you can
also wrap one. Numbers live in `NavOptions`, `InputOptions`, `CachePolicy`,
`PacerOptions`, `LodPolicy` and `SnapshotOptions`; the `serde` feature
serialises them, and the bindings.
