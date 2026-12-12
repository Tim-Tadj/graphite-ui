# Graphite UI

![The tables page of the component gallery](docs/images/gallery/tables-light.png)

Graphite UI is a component library for desktop applications on
[GPUI](https://gpui.rs) through [GPUI Kit](https://gpui-kit.com): buttons, fields, menus, dialogs,
lists, tables, trees, forms and a 3D point-cloud viewport. Its look is dense, flat and quiet:
13 px text, 28 px rows, hairline borders and one accent, in a light and a dark palette.

## Crates

```mermaid
flowchart LR
    app[your application] --> ui[graphite-ui<br/>components, theme, icons, gallery]
    app --> v3d[graphite-ui-3d<br/>Viewport3d, Scene, Renderer]
    v3d --> view[graphite-ui-view<br/>bindings, tools, snapping, jobs, cache]
    app --> c2d[graphite-ui-canvas<br/>CanvasView, layers, tiles]
    c2d --> view
    view --> ui
    app --> media[graphite-ui-media<br/>VideoPlayer, VideoSource]
    media --> ui
    ui --> kit[gpui-kit<br/>GPUI, base, component, assets]
```

`graphite-ui` re-exports the Kit as `graphite_ui::gpui_kit`, so an application
needs no other UI dependency; the other crates are optional.

## Use

Add the crates, start the application and open a themed window:
[getting started](docs/guides/getting-started.md).

## Build, test, run

```powershell
# Rust 1.95; developed and tested on Windows, where the scripts also run.
cargo test --locked --workspace --all-targets --all-features
cargo run --locked -p graphite-ui --example gallery --features gallery
cargo run --locked --release -p graphite-ui-3d --example viewport
./scripts/check-docs.ps1        # doc limits, links, screenshots, catalogue
./scripts/capture-gallery.ps1   # regenerate docs/images
```

## Documentation

- Guides, for using the library: [getting started](docs/guides/getting-started.md), [app chrome](docs/guides/app-chrome.md), [app shell](docs/guides/app-shell.md), [panels](docs/guides/panels.md), [overlays](docs/guides/overlays.md), [inputs](docs/guides/inputs.md), [data display](docs/guides/data-display.md), [feedback and layout](docs/guides/feedback-layout.md), [media](docs/guides/media.md), [video](docs/guides/video.md), [icons](docs/guides/icons.md), [theming](docs/guides/theming.md), [theme files](docs/guides/theme-files.md), [3D viewport](docs/guides/viewport-3d.md) ([lines and sections](docs/guides/viewport-3d-lines.md), [navigation](docs/guides/viewport-3d-navigation.md), [output](docs/guides/viewport-3d-output.md)), [2D canvas](docs/guides/canvas-2d.md) ([editing](docs/guides/canvas-2d-editing.md), [drawing and measuring](docs/guides/canvas-2d-drawing.md), [sheets](docs/guides/canvas-2d-sheets.md)), [platform](docs/guides/platform.md), [testing](docs/guides/testing.md)
- Component catalogue, one row per component: [inputs](docs/components/inputs.md), [navigation](docs/components/navigation.md), [overlays](docs/components/overlays.md), [feedback](docs/components/feedback.md), [data display](docs/components/data-display.md), [media](docs/components/media.md), [layout](docs/components/layout.md), [platform](docs/components/platform.md), [3D viewport](docs/components/viewport-3d.md), [2D canvas](docs/components/canvas-2d.md)
- [Contributing](docs/contributing.md): scripts and the example environment variables
- [`llms.txt`](llms.txt) for AI models choosing a component, [`AGENTS.md`](AGENTS.md) for coding agents

## Licence

`MIT OR Apache-2.0` ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)), Copyright (c) 2026 Tim Tadj. Bundled and upstream work: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
