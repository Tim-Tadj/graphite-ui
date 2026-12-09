# Spec: shared view core, `graphite-ui-view`

Decision and rejected alternatives: [ADR 0003](../adr/0003-view-core.md). Cited by id from the [3D](3d-geometry.md) and [2D](2d-canvas.md) specs.
A part is written in the viewport phase that first needs it (table at the end). `S` is a `ViewSpace` throughout.

## Rules

- R1. The crate depends on `graphite-ui` (commands, theme, Kit) and glam; on no renderer, rasteriser or viewport crate; on wgpu only behind the `gpu` feature.
- R2. No lock-in: every behaviour is a default that an application replaces per view at run time, as a trait object, as plain-data configuration, or as a command.
- R3. Logic that varies is a trait; numbers, tables and thresholds are data; discrete actions are commands. Nothing is a private constant or a closed enum.
- R4. Built-ins use only the public API an application has, and are constructed by public functions, so each can be wrapped as well as replaced.
- R5. Zero-config: a view made with `new` installs the default preset, controller, policies and components without the caller naming one.
- R6. Every seam has a getter and a setter on the view; replacing one during a gesture cancels that gesture and nothing else.
- R7. Configuration structs are `#[non_exhaustive]`, `Default`, and have serde behind a feature.
- R8. Everything but the components is tested without a window, from tables of inputs and expected outputs.
- R9. A viewport may add seams of its own; it may not fork one defined here.

## View space

- V1. `ViewSpace` names a viewport's types: `Pose`, `Point` (world, `f64`), `Pick`, and the context `Cx` it hands to tools and hooks.
- V2. `Space2d` (`View2d`, `DVec2`) and `Space3d` (`Camera`, `DVec3`) implement it in their own crates; an application may define another.

## Commands (in `graphite-ui`)

- K1. A `Command` holds an ordered list of shortcuts as owned strings; openers show the first and every one is bound.
- K2. `Commands::set_shortcuts(id, keys)` overrides a command's shortcuts at run time, survives re-registration, and unbinds with an empty list.
- K3. A view answers its command ids on its own focus handle and supplies their state through `Commands::provide`.
- K4. A viewport crate returns its `Command`s from a function of a preset; the application may relabel, filter or not register them.

## Input

- I1. A `Trigger` is a physical pattern: wheel, touch scroll, pinch, drag by button, click, double click, held key or motion axis, with modifiers and a `DeviceClass`.
- I2. An action is an id in command syntax (`view.pan`, `view.zoom`, `view.orbit`); the set is open and a controller declares the ids it understands.
- I3. `InputBindings` is an ordered list of trigger, action id and parameters (speed, step per notch, axis, inversion, glide); the most specific match wins.
- I4. An `InputPreset` is a name, `InputBindings`, shortcut lists for discrete commands, and a controller with its options; it is a value to edit or build.
- I5. Bindings belong to a view, not the process: `set_bindings`, `bind`, `unbind` and `conflicts`, enough to build a settings page.
- I6. A `DeviceClassifier` gives each scroll event a `DeviceClass`; the default reads pixel deltas or a touch phase as a touch surface and line deltas as a wheel.
- I7. Classification is per event, never a sticky mode; where the platform reports no pinch, Ctrl with touch scroll as pinch is a default binding.
- I8. `MotionInput` feeds six-axis motion and device buttons as triggers; the library ships no device driver.

## Navigation

- N1. A `CameraController<Pose>` receives actions with phase, deltas, cursor and clock, reads the pose and view queries, and returns a proposed pose.
- N2. View queries are the point under a pixel, visible bounds, selection centre and frame size; a controller never renders and never reads raw input.
- N3. The view corrects the proposed pose with its own constraints, then applies it; controllers swap at run time, starting from the current pose.
- N4. A `Transition` eases any interpolable pose to another over a duration with an easing; input interrupts it; the default is 250 ms and zero disables it.
- N5. `Inertia` tracks drag velocity and decays it where a binding asks for glide; any input stops it; platform scroll inertia is passed through, not doubled.
- N6. Speeds, steps, durations and pivot rules are binding or controller options.

## Tools

- T1. A `Tool<S>` receives pointer and key events with world and screen positions before bindings do, and answers consumed or not.
- T2. Through `S::Cx` a tool sets the cursor, draws overlay, adds world-anchored GPUI children, asks for picks and snaps, starts `Job`s and requests frames.
- T3. A `ToolStack<S>` offers each event to the active tool, then the always-on tools in order, then the bindings; the order and the default tool are settings.
- T4. `view.cancel` (Escape by default) is a command; its default chain is the gesture, the tool, the default tool, then the selection, and a tool may answer first.
- T5. An `EditGesture` has phases start, update, commit and cancel and carries a transient change; the application commits it.

## Selection, picking and snapping

- S1. A `SelectionPolicy` maps modifiers and gesture to `SelectOp`: `Replace`, `Add`, `Toggle` or `Remove`; by default click replaces, Ctrl toggles, Shift adds.
- S2. `Containment` is `Inside`, `Touching` or `Directional` (rightwards inside, leftwards touching); the default comes from the preset.
- S3. Each viewport has its own `SelectionSet`; both implement `SelectionOps`: apply an operation to hits, be set by the application, report changes.
- S4. A `PickPolicy<S>` chooses among the candidates inside the pick radius; the default takes the nearest to the pointer, then the topmost; radius is an option.
- S5. A `SnapProvider<S>` answers a `SnapQuery` (proposed points, pixel radius, scale there, kinds wanted) with `Snap`s: position, kind, axes held, priority, guide.
- S6. `SnapKind` is an open id; a `SnapResolver` picks the best snap per axis, by default the nearest in pixels, then priority; results are exact world values.
- S7. Providers are an ordered list on the view; built-in ones sit in the same list; suspension is a held-key trigger and a toggle command.
- S8. Snap markers and guides are drawn by an overlay that can be replaced.

## Work and streaming

- W1. A `Job<T>` runs off the UI thread with progress, a result and cooperative cancel; dropping its handle cancels unless detached.
- W2. Jobs run on GPUI's background executor or one the application supplies; applications may run their own work as jobs and reuse the progress display.
- W3. `SourceCache<K, V>` holds keyed, asynchronously loaded values under a byte budget.
- W4. Each frame it takes the wanted keys in priority order, bounds loads in flight, cancels the unwanted and retries failures with back-off.
- W5. It reports each key `Loaded`, `Pending` or `Failed` with a reason, and a planner turns the last two into `Quality`.
- W6. Budget, concurrency, retry and the eviction rule (default: least recently drawn, keeping what stands in for a wanted key) are a `CachePolicy`.
- W7. `GeometrySource` (3D) and `TileSource` (2D) stay separate traits in their crates and both load through `SourceCache`; keys, loads and results are asynchronous from phase 1, so in-memory and disk-streamed sources are interchangeable.

## Quality, pacing and budgets

- Q1. `Quality` lists degradations as layer, what (`Reduced`, `Deferred`, `Pending`, `Unsupported`) and cause (`CpuBackend`, `GpuLimit`, `Budget`, `Source`, `Capability`).
- Q2. A view returns it from `quality` and reports changes as an event; counts of what a moving view thinned are statistics, not `Quality`.
- Q3. `PlanMode` is `Interactive` or `Rested`; the delay before rest is an option.
- Q4. A `Pacer` learns cost units per millisecond from frame statistics.
- Q5. A `BudgetPolicy` turns the pacer, the mode and a target frame time into budgets for drawing, uploads and loads; an application may fix or lift them.
- Q6. `LodPolicy` holds every threshold a planner reads: pixel error, drop size, density, legibility, label count and zoom threshold, size steps; planners contain no such number.
- Q7. `Capabilities` declares `Full`, `Reduced` or `Unsupported` per feature; renderers and rasterisers return it and planners obey it.

## Clock, hooks and snapshots

- F1. A `Clock` has a time, play, pause and a rate, and reports changes.
- F2. A `FrameHook<S>` runs before each plan with the clock and `S::Cx` and may change scene, pose and style; frames continue while one asks; hooks run in order.
- X1. `SnapshotOptions` sets size, scale, transparent background, region and which overlays; a snapshot is a `Job` of an image with its backend and `Quality`.

## Components

- C1. `ZoomControl`, `ScaleBar`, `StatsOverlay` and `QualityBadge` each read a view through a small `ViewInfo` trait and act through commands; each works alone.
- C2. A view's overlay set is an ordered list in its options: the defaults can be removed, reordered or joined by any GPUI element.
- C3. `nice_steps` gives tick steps of 1, 2 or 5 times a power of ten for a pixel range that is an option; a `Ticks` trait replaces it.
- C4. `Anchored` places GPUI children at world points for any `ViewSpace`; component styles default to `theme` tokens and can be overridden.
- C5. Each component has a gallery section, a catalogue row and an `llms.txt` line.

## GPU context (feature `gpu`)

- U1. `GpuContext` is the one wgpu device of the process, with adapter preference, loss recovery, a staging-buffer pool and pipelined readback.
- U2. It is public to authors of renderers and rasterisers only; no wgpu type appears in a viewport crate's public API.
- U3. An application may supply the device, and may force the CPU path.

## Where each part lands

| Part | 3D phase | 2D phase |
| --- | --- | --- |
| `Job`, `Quality`, `Pacer`, `BudgetPolicy`, `LodPolicy`, `Capabilities`, `SnapshotOptions` | 1 | 1 |
| `CameraController`, `Transition`, `ViewSpace` | 1 | 1 |
| `SourceCache`, `CachePolicy` | 4 | 1 |
| `GpuContext` | 1 | 6 |
| Command shortcut lists, `InputBindings`, `InputPreset`, `DeviceClassifier`, `Inertia` | 2 | 2 |
| `Clock`, `FrameHook` | 2 | 4 |
| `Tool`, `ToolStack`, `EditGesture`, selection, `PickPolicy`, `SnapProvider`, `SnapResolver` | 5 | 2 |
| `ZoomControl`, `ScaleBar`, `StatsOverlay`, `QualityBadge`, `Anchored`, `nice_steps` | 2 | 5 |
