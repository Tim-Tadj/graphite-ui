# Contributing

How to build, check and show the library. Conventions, where a new component
goes and the documentation rules are in [AGENTS.md](../AGENTS.md); the guides in
[`docs/guides`](guides/getting-started.md) are for people using the library.

## Check

Run `./scripts/test.ps1` before a pull request: fmt, clippy and nextest on the crates your diff affects. `-Full` runs the whole workspace (dependency or toolchain bumps, releases). See [testing](testing.md).

```powershell
./scripts/test.ps1
./scripts/check-docs.ps1
```

## Accessibility check

`cargo test -p graphite-ui --lib --features gallery a11y` draws every gallery
page and overlay in a headless window and reads Kit's `ElementSnapshot` of each
observed element. It fails for an operable role (button, input, tab, menu item,
progress, toolbar and so on) with an empty accessible name, and for a focusable
element with no role. The failure lists the page or overlay and the element path.

Fix a failure where the control is built: pass a name (`Toolbar::new`,
`progress_bar`, `NumberField::new`, `.aria_label` on a Kit input), or set the
role on the frame. Parts of Kit that offer no hook are listed with a reason in
`KIT_GAPS` in `gallery/a11y.rs`; never add an entry for a control of this crate,
and delete an entry when Kit gains the hook. The snapshot sees only elements
that register for observation, so a bare `div` with a click handler is not
checked: build controls from Kit or `button`, `row` and `choice`, which are.

The tests open pages through [`testing`](guides/testing.md). Kit's own
`test-support` feature does not resolve with the locked `taffy`, so the crate's
`test-support` feature enables `gpui-base` and `gpui-component`'s instead.

The Open CASCADE adapter, `crates/graphite-ui-occt`, is outside the
workspace so that these checks never need OCCT or C++. `scripts/occt.ps1`
checks it (fmt, clippy, tests) against `OCCT_ROOT`; `-Install` first fetches
the official OCCT 8.0.2 Windows build and its runtime DLLs, about 250 MB and
under a minute here. Run it after changing the adapter or the 3D crate's
`GeometrySource`, `Solid` or `Mesh`.

The 3D GPU parity tests, which compare the wgpu renderer with the CPU one, need
a hardware adapter and are `#[ignore]`d: run them with
`cargo test --locked -p graphite-ui-3d --lib --release -- --ignored`. The 2D
`gpu_matches_the_golden_table` runs with the canvas tests. Without an adapter
both print a skip; set `GRAPHITE_REQUIRE_GPU=1` to fail instead. A frame the
CPU drew after the device failed fails them. Canvas goldens are written only
with `GRAPHITE_GOLDEN_UPDATE=1`; a missing one fails.

## Scripts

The scripts need Windows and PowerShell; they drive real windows.

| Script | Does |
| --- | --- |
| `scripts/check-docs.ps1` | Fails on a document over its line limit, a broken link or image, a gallery page or overlay without screenshots, and a component or 3D export that no catalogue page names |
| `scripts/check-a11y.ps1` | Opens every gallery page and overlay in a debug build with a UI Automation client attached and fails if any panics, such as on a duplicate accessibility node id (roles and names are the cargo test above); `-SettleSeconds` waits longer per window |
| `scripts/capture-gallery.ps1` | Renders every gallery page, overlay and the 3D example in the light and dark theme into `docs/images`; `-Only tables, overlay-menu, viewport` limits it, `-Size` sets the window size. The window is parked off screen and read with `PrintWindow`, so the mouse and keyboard stay free |
| `scripts/occt.ps1` | Checks the optional Open CASCADE adapter with OCCT on `PATH`; `-Install` downloads OCCT 8.0.2 first, `-Root` says where it is |
| `scripts/phosphor.ps1` | Vendors one Phosphor weight from a checkout of upstream and regenerates its icon enum |

After adding or changing a component, run `capture-gallery.ps1 -Only <page>`
and look at both images, then `check-docs.ps1`.

## Example environment variables

The gallery (`cargo run -p graphite-ui --example gallery --features gallery`),
the 3D example (`cargo run --release -p graphite-ui-3d --example viewport`),
the sheets example (`cargo run --release -p graphite-ui-canvas --example sheets`),
the drafting example (`cargo run --release -p graphite-ui-canvas --example drafting`),
the items example (`cargo run --release -p graphite-ui-canvas --example items`)
and the video example (`cargo run -p graphite-ui-media --example player`)
read these; the scripts set them to take their screenshots.

| Variable | Example | Used by | Effect |
| --- | --- | --- | --- |
| `GRAPHITE_UI_DARK` | `1` | both | Start in the dark theme |
| `GRAPHITE_UI_TAB` | `5` | gallery | Open the page with this index, counted from zero |
| `GRAPHITE_UI_OPEN` | `menu` | gallery | Open one of the gallery's overlays on its page |
| `GRAPHITE_UI_SIZE` | `1280x960` | both | Window size in logical pixels |
| `GRAPHITE_UI_BACKGROUND` | `1` | both | Open without taking keyboard focus |
| `GRAPHITE_VIDEO_AT` | `12.3` | video | Open the player paused at that second |
| `GRAPHITE_SHEETS_COUNT`, `_COLUMNS`, `_SCALE` | `1000`, `5`, `0.3` | sheets | Number of sheets, sheets per row and the zoom |
| `GRAPHITE_SHEETS_PAN`, `_STEP`, `_DELAY` | `600`, `30`, `40` | sheets | Pan that many frames by that many pixels and print frame, plan, paint and tile times; milliseconds added to each tile |
| `GRAPHITE_ITEMS_COUNT`, `_BENCH`, `_LIVE` | `10000`, `400`, `1` | items | Number of items on the sheet; zoom (within the scale tiles stretch to, past it, and in rested steps) and pan that many frames, add strokes and remove them, then print frame intervals, the canvas's time in each frame with its slowest and the frames over 16.7 ms, and the time a stroke took to show and to leave; force whole-view drawing while zooming on (`0` off) |
| `GRAPHITE_DRAFTING_STAGE` | `draw` | drafting | Stage a gesture mid-way: `draw` or `measure` |
| `GRAPHITE_3D_POINTS` | `10000000` | 3D | Number of points in the sample cloud |
| `GRAPHITE_3D_COLOR` | `height` | 3D | Start in a colour mode: `rgb`, `height`, `intensity` or `layer` |
| `GRAPHITE_3D_ORBIT` | `300` | 3D | Turn the camera that many steps, one per frame, then print the last frame's timings |
| `GRAPHITE_3D_RENDERER` | `cpu` | 3D | Force `gpu` or `cpu` rendering, see [viewport-3d output](guides/viewport-3d-output.md) |

```powershell
$env:GRAPHITE_UI_DARK = '1'; $env:GRAPHITE_UI_TAB = '5'
cargo run -p graphite-ui --example gallery --features gallery
```

`GRAPHITE_3D_RENDERER` is read by `graphite-ui-3d` itself, so it also steers an
application that embeds the viewport.
