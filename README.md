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
    v3d --> ui
    ui --> kit[gpui-kit<br/>GPUI, base, component, assets]
```

`graphite-ui` re-exports the Kit as `graphite_ui::gpui_kit`, so an application
needs no other UI dependency; `graphite-ui-3d` is optional.

## Use

```toml
[dependencies]
graphite-ui = { git = "https://github.com/Tim-Tadj/graphite-ui" }
graphite-ui-3d = { git = "https://github.com/Tim-Tadj/graphite-ui" } # optional
```

```rust
use graphite_ui::{Assets, gpui_kit, theme};

gpui_kit::application().with_assets(Assets::default()).run(|cx| {
    graphite_ui::init(cx);
    theme::apply(false, cx);
    // open a window with gpui_kit::open_window and compose components
});
```

## Build, test, run

```powershell
# Rust 1.95; developed and tested on Windows. GRAPHITE_UI_DARK=1 starts an example dark.
cargo test --locked --workspace --all-targets --all-features
cargo run --locked -p graphite-ui --example gallery --features gallery
cargo run --locked --release -p graphite-ui-3d --example viewport
./scripts/check-docs.ps1        # doc limits, links, screenshots, catalogue
./scripts/capture-gallery.ps1   # regenerate docs/images
```

## Documentation

- Component catalogue: [inputs](docs/components/inputs.md), [navigation](docs/components/navigation.md), [overlays](docs/components/overlays.md), [feedback](docs/components/feedback.md), [data display](docs/components/data-display.md), [layout](docs/components/layout.md), [3D viewport](docs/components/viewport-3d.md)
- [Theming and extension points](docs/THEMING.md)
- [`llms.txt`](llms.txt) for AI models choosing a component, [`AGENTS.md`](AGENTS.md) for coding agents

## Licence

`MIT OR Apache-2.0` ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)), Copyright (c) 2026 Tim Tadj. Bundled and upstream work: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
