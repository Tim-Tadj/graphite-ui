# ADR 0003: one shared view core, and every behaviour a replaceable default

Status: proposed. Requirements: [spec](../specs/view-core.md). Used by [ADR 0001](0001-3d-geometry.md) (3D) and [ADR 0002](0002-2d-canvas.md) (2D).

## Context

The 3D viewport and the 2D canvas need the same machinery around their renderers: input bindings, navigation, tools, selection, snapping, background work, a streaming cache, pacing, quality reporting, frame hooks, snapshots and a few small components. Written twice they drift. Developers must also be able to change all of this behaviour and be locked in to nothing, while an unconfigured view still works. Three facts shape the design. The command registry gives a command one shortcut as a `&'static str` (`commands.rs:54`), so a preset cannot bind two keys to one command or load keys from data. The wgpu device, staging pool and asynchronous readback are private to `graphite-ui-3d` (`gpu.rs:52`, `406`, `202`), and neither viewport may depend on the other. GPUI reports wheels as line deltas, touch surfaces as pixel deltas, pinch as its own event and platform inertia as further scroll events (`interactive.rs:575`, `592`; Windows `direct_manipulation.rs:218`).

## Decision

```mermaid
flowchart LR
    ui[graphite-ui<br/>Commands, theme, Kit] --> core[graphite-ui-view]
    core --> v3[graphite-ui-3d]
    core --> v2[graphite-ui-canvas]
    subgraph core_parts [graphite-ui-view]
        input[Trigger, InputBindings, InputPreset, DeviceClassifier]
        nav[CameraController, Transition, Inertia]
        tools[Tool, ToolStack, EditGesture, SelectionPolicy, PickPolicy, SnapProvider]
        work[Job, SourceCache, Pacer, BudgetPolicy, LodPolicy, Quality]
        comp[ZoomControl, ScaleBar, StatsOverlay, QualityBadge]
        gpu[GpuContext, feature gpu]
    end
    app[application] -.->|replaces any of these per view| core_parts
```

1. **A new crate, `graphite-ui-view`.** It depends on `graphite-ui` and on no renderer; both viewports depend on it and not on each other.
2. **No lock-in is a rule, with three forms.** Logic that varies is a public trait with a default implementation; numbers, tables and thresholds are plain data; discrete actions are commands. A view has a getter and setter for each. Built-ins are made by public functions from public API, so an application can wrap one as well as replace it.
3. **The default path is zero-config.** A view made with `new` installs the default preset, controller, policies and components. Configuration is only ever a departure from a working default.
4. **`ViewSpace` carries what differs.** A viewport names its pose, world point, pick and context types once; every shared trait is generic over that, so 2D and 3D share definitions without sharing dimensions.
5. **Input is data.** A `Trigger` (wheel, touch scroll, pinch, drag, click, key, motion axis) maps to an action id through `InputBindings`, per view. An `InputPreset` is bindings, shortcuts and a controller, as a value. A `DeviceClassifier` decides wheel or touch surface for each event; its default never keeps a mode.
6. **Commands take shortcut lists.** `Command` holds an ordered list of owned shortcut strings and the registry accepts run-time overrides, in `graphite-ui`. This is the one change outside the new crate.
7. **Navigation is `CameraController<Pose>`.** A controller turns actions into a proposed pose from view queries; the view applies its constraints. `Transition` and `Inertia` are helpers any controller uses.
8. **One tool trait, `Tool<S>`.** Event vocabulary, arbitration between tools and navigation, the cancel chain and edit-gesture phases are the same in both viewports and are the rules most easily made subtly different; what differs (picks, overlay drawing, coordinates) arrives through `S::Cx`. `ViewportTool` and `CanvasTool` are dropped as names.
9. **One `SnapProvider<S>`; separate `SelectionSet`s.** A snap is a candidate position with a kind, the axes it holds, a priority and a guide. That covers a 3D vertex and a 2D alignment guide alike, and one `SnapResolver` chooses. Selection storage differs (index ranges in chunks, item ids with parts), so each viewport keeps its own set and both obey a shared `SelectionPolicy`, `Containment` and `SelectionOps`.
10. **One cache, two source traits.** `SourceCache` loads, cancels, retries and evicts keyed values under a `CachePolicy`. Loads are asynchronous from the start, so in-memory and streamed sources are interchangeable. `GeometrySource` is a tree of bounded nodes of any kind and `TileSource` a pyramid addressed by level, column and row; forcing them into one trait would make each awkward.
11. **Budgets and thresholds are policy.** `Pacer` measures; `BudgetPolicy` decides what a frame may spend; `LodPolicy` holds every threshold a planner reads; `Capabilities` and `Quality` have one definition, so a degradation reads the same in both viewports.
12. **`Job`, `Clock`, `FrameHook`, `SnapshotOptions`** have one definition each.
13. **Components are optional views of a view.** The zoom control, scale bar, statistics overlay and quality badge read a small `ViewInfo` trait and act through commands. A view's overlays are a list the application edits.
14. **`GpuContext` moves here behind a `gpu` feature.** The 3D renderer and the canvas's GPU rasteriser share one device, staging pool and readback path. The default feature set has no wgpu.

## Rejected alternatives

- **A module of `graphite-ui`.** Streaming caches and pacing do not belong in a widget crate whose every root export is a catalogued component, and the `gpu` feature would put wgpu behind the widget crate.
- **A copy in each viewport.** Two input systems and two tool arbitration rules would drift, and an application embedding both would configure each differently.
- **`ViewportTool` and `CanvasTool` as separate traits, and two snap traits.** Less generic code, but the shared rules would be duplicated and tested twice. Revisit if `S::Cx` grows a method only one viewport can honour.
- **One `SelectionSet` and one source trait for both.** The storage and addressing differ for good reasons; only the rules are common.
- **Option flags for each behaviour.** Flags select among behaviours we foresaw; a trait admits the one we did not. Flags remain for numbers.
- **Closed enums of actions, snap kinds or presets.** Applications add their own of each.
- **Process-wide bindings.** A map view and a drawing view in one window need different wheels; bindings are per view and presets are shared values.
- **A separate crate for `GpuContext`.** A fourth crate for one module; a feature keeps the default build free of wgpu.
- **Callbacks on the view in place of traits.** Closures cannot be wrapped, inspected or serialised, and a preset could not carry them.

## Consequences

- `Command::shortcut` and `shortcut_keys` change in `graphite-ui`; openers show the first shortcut.
- Device, readback pool, `Pacer` and `Cancel` leave `graphite-ui-3d` for the shared crate in the 3D breaking release.
- Whichever viewport first needs a part writes it in the shared crate; the spec's table fixes the order.
- Generic traits over `ViewSpace` read less plainly than concrete ones; examples carry that cost.
- More public surface to keep stable: each seam is an API promise. `#[non_exhaustive]` data and default trait methods keep additions non-breaking.
