# View core

`graphite-ui-view` is the renderer-free core shared by the 3D viewport and 2D
views: input, navigation, tools, selection, snapping, jobs, caching and
pacing. Every part is a replaceable default. Which parts to use and how to
wire them: [view core guide](../guides/view-core.md). Modules are under
[`crates/graphite-ui-view/src`](../../crates/graphite-ui-view/src). It has no
gallery page: nothing in it draws.

## View space and input

| Component | For | Module |
| --- | --- | --- |
| `ViewSpace`, `ViewQueries` | Names a view's pose, world point, pick and tool context; what a controller may ask of the view. | [`space.rs`](../../crates/graphite-ui-view/src/space.rs) |
| `Trigger`, `TriggerKind`, `Modifiers`, `Button`, `MotionAxis` | A physical input pattern: scroll by device, pinch, drag, click, double click, held key or motion axis, with exact modifiers and an optional held key. | [`input.rs`](../../crates/graphite-ui-view/src/input.rs) |
| `InputBindings`, `Binding`, `ActionParams`, `ActionId`, `Conflict` | A view's ordered trigger-to-action list with speed, step, axis, inversion and glide; the most specific match wins; conflicts for a settings page. | [`input.rs`](../../crates/graphite-ui-view/src/input.rs) |
| `DeviceClassifier`, `DefaultClassifier`, `DeviceClass`, `ScrollSample`, `ScrollDelta`, `TouchPhase` | Decides wheel or touch surface for each scroll event, never as a sticky mode. | [`input.rs`](../../crates/graphite-ui-view/src/input.rs) |
| `InputRouter`, `ViewInput`, `Action`, `Phase`, `InputOptions` | Turns GPUI events (via `From`) into actions: drags against clicks, held keys and modifiers, scroll and pinch steps. | [`router.rs`](../../crates/graphite-ui-view/src/router.rs) |
| `InputPreset`, `presets`, `actions`, `view_commands`, `NavOptions`, `Pivot`, `Nudge` | Named bindings, view-command shortcuts as a `Keymap`, controller numbers, the controller's name, containment and nudge step: `standard`, `cad`, `modeller`, `map`, `image`, `design`, `plot`. | [`preset.rs`](../../crates/graphite-ui-view/src/preset.rs) |

## Navigation

| Component | For | Module |
| --- | --- | --- |
| `CameraController` | Turns actions into a proposed pose from view queries; the view constrains and applies it. A controller may also move on each frame while a key is held (`tick`) and report the pivot it turns about. | [`nav.rs`](../../crates/graphite-ui-view/src/nav.rs) |
| `View2d`, `PanZoom2d` | A 2D pose (centre, scale, rotation, y up or down) and the default controller: pan, zoom about the cursor, rotate, fit, centre. | [`nav.rs`](../../crates/graphite-ui-view/src/nav.rs) |
| `Transition`, `Interpolate`, `Easing`, `easing` | Eases any interpolable pose to another; zero duration jumps. | [`nav.rs`](../../crates/graphite-ui-view/src/nav.rs) |
| `Inertia` | Carries drag velocity past release and decays it, for bindings that glide. | [`nav.rs`](../../crates/graphite-ui-view/src/nav.rs) |

## Tools, selection and snapping

| Component | For | Module |
| --- | --- | --- |
| `Tool`, `ToolStack`, `ToolEvent`, `Flow`, `CancelStep` | Interactions that see input before bindings: a default tool, modal tools pushed over it, always-on tools, and the Escape chain. | [`tool.rs`](../../crates/graphite-ui-view/src/tool.rs) |
| `EditGesture` | A change in progress: start, update, commit or cancel. | [`tool.rs`](../../crates/graphite-ui-view/src/tool.rs) |
| `SelectionPolicy`, `ModifierPolicy`, `SelectOp`, `SelectGesture` | Modifiers and gesture to replace, add, toggle or remove. | [`select.rs`](../../crates/graphite-ui-view/src/select.rs) |
| `SelectionOps`, `Containment` | Applies an operation to hits on any store, `Selection` included; inside, touching or by drag direction. | [`select.rs`](../../crates/graphite-ui-view/src/select.rs) |
| `PickPolicy`, `NearestPick`, `PickCandidate` | Chooses among candidates near the pointer: nearest, then topmost, within a radius. | [`select.rs`](../../crates/graphite-ui-view/src/select.rs) |
| `Snapping`, `SnapProvider`, `SnapResolver`, `NearestSnap`, `GridSnap` | Providers in order, a per-axis resolver and suspension; moves one point or a group. | [`snap.rs`](../../crates/graphite-ui-view/src/snap.rs) |
| `Snap`, `SnapKind`, `SnapQuery`, `Snapped`, `SnapPoint`, `Axes` | A candidate with kind, held axes, priority and guide; the query and the chosen offset. | [`snap.rs`](../../crates/graphite-ui-view/src/snap.rs) |

## Work, streaming and quality

| Component | For | Module |
| --- | --- | --- |
| `Job`, `JobContext`, `Cancel` | Background work with progress and cooperative cancel; dropping cancels; `into_tracked` shows it in the task list. | [`work.rs`](../../crates/graphite-ui-view/src/work.rs) |
| `SourceCache`, `CacheKey`, `Load`, `LoadStatus` | Keyed asynchronous values under a byte budget: bounded loads, cancel of the unwanted, retry with back-off, stand-ins. | [`cache.rs`](../../crates/graphite-ui-view/src/cache.rs) |
| `CachePolicy`, `RetryPolicy`, `Eviction`, `LeastRecentlyDrawn`, `EntryStats`, `SharedBudget` | The cache's numbers and its eviction rule; one byte limit shared by several caches. | [`cache.rs`](../../crates/graphite-ui-view/src/cache.rs) |
| `Pacer`, `PacerOptions`, `BudgetPolicy`, `PacedBudget`, `FixedBudget`, `Budgets` | Learns cost per millisecond and turns it, the mode and a target time into frame budgets. | [`quality.rs`](../../crates/graphite-ui-view/src/quality.rs) |
| `PlanMode`, `RestDelay`, `LodPolicy` | Moving or rested, and every level-of-detail threshold a planner reads. | [`quality.rs`](../../crates/graphite-ui-view/src/quality.rs) |
| `Quality`, `Degradation`, `Degraded`, `Cause`, `Capabilities`, `Support` | What a frame left out and why; what a renderer can do. | [`quality.rs`](../../crates/graphite-ui-view/src/quality.rs) |
| `SnapshotOptions` | Size, scale, background, region and overlays of an image of a view. | [`quality.rs`](../../crates/graphite-ui-view/src/quality.rs) |
| `Clock`, `FrameHook`, `run_hooks` | Playback time, and hooks that change a view before each plan. | [`frame.rs`](../../crates/graphite-ui-view/src/frame.rs) |
| `ViewInfo` | What zoom controls, scale bars and statistics overlays read from a view. | [`frame.rs`](../../crates/graphite-ui-view/src/frame.rs) |
| `nice_steps`, `nice_step`, `NiceTicks`, `Ticks`, `scale_bar` | Ticks at 1, 2 or 5 times a power of ten, and scale-bar lengths. | [`ticks.rs`](../../crates/graphite-ui-view/src/ticks.rs) |
| `ZoomControl`, `ScaleBar` | Zoom out, zoom in and fit buttons that hand their command id to the view, with the zoom when given; a round length in world units from `ViewInfo::units_per_pixel`. Used by the 3D viewport and usable over any view. | [`controls.rs`](../../crates/graphite-ui-view/src/controls.rs) |
| `StatsOverlay`, `QualityBadge` | `ViewInfo::stats` on one line of a card; a warning badge while `ViewInfo::quality` is lastingly reduced (CPU, GPU limit, capability), not for routine budget or loading shortfalls. Used by the 2D canvas. | [`controls.rs`](../../crates/graphite-ui-view/src/controls.rs) |

## GPU

| Component | For | Module |
| --- | --- | --- |
| `RenderBackend`, `CpuReason` | The backend a view draws with, or why it is on the CPU. | [`backend.rs`](../../crates/graphite-ui-view/src/backend.rs) |
| `GpuContext`, `GpuPreference`, `GpuFault`, `Mapping`, `wgpu` | With the `wgpu` feature: one device per process shared by every view, typed slots for each crate's pipelines, staging buffers, readback mapping, and the fault that sends views to the CPU. | [`gpu.rs`](../../crates/graphite-ui-view/src/gpu.rs) |
| `vulkan_first` | With the `test-support` feature: tests that open the GPU try Vulkan before DX12 on Windows (#83). | [`gpu.rs`](../../crates/graphite-ui-view/src/gpu.rs) |
