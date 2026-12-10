# Getting started

Graphite UI is a component library for desktop applications on GPUI through
GPUI Kit. This guide takes an empty binary to a themed window; the other
[guides](../../README.md#documentation) cover each area.

## Add the crates

```toml
[dependencies]
graphite-ui = { git = "https://github.com/Tim-Tadj/graphite-ui" }
graphite-ui-3d = { git = "https://github.com/Tim-Tadj/graphite-ui" } # optional
```

`graphite-ui` re-exports the Kit as `graphite_ui::gpui_kit`, so it is the only
UI dependency; it pins `gpui-kit =0.9.0`. `graphite-ui-3d` adds the point-cloud
viewport, see [viewport-3d](viewport-3d.md). Cargo features of `graphite-ui`:

| Feature | Adds |
| --- | --- |
| `phosphor` | Every Phosphor regular icon as `Phosphor`, see [icons](icons.md) |
| `phosphor-bold`, `-fill`, `-duotone`, `-light`, `-thin` | The same set in another weight |
| `gallery` | The `gallery` module and the example that shows every component; implies `phosphor` |
| `test-support` | The `testing` module, see [testing](testing.md) |

## Start the application

Do this once, in this order: build the application on `Assets`, call
`graphite_ui::init`, which sets the default theme, following the system's
light or dark.

```rust
use graphite_ui::{Assets, TitleBar, gpui_kit};

fn main() {
    gpui_kit::application().with_assets(Assets::default()).run(|cx| {
        graphite_ui::init(cx);
        gpui_kit::open_window(TitleBar::window_options(), cx, |_, cx| cx.new(|_| Home))
            .expect("failed to open the window");
    });
}
```

`init` registers the command registry, title bar, ribbon, dialog, tool-window
and toast layers; without it those components do nothing. An application with
its own icons adds them with `Assets::default().with(MyIcons::ASSETS)`.
Brand colours, density and scale go through `theme::set`: see [theming](theming.md).

## A first view

A window root is a GPUI view. Compose components in `render`; take colours,
sizes and fonts from `theme` and `text`, never as raw numbers.

```rust
use graphite_ui::prelude::*;
use graphite_ui::gpui_kit::{Context, IntoElement, ParentElement, Render, Window};

struct Home;

impl Render for Home {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        graphite_ui::page()
            .child(PageBar::new("Projects"))
            .child(graphite_ui::workspace().child(text::body("Nothing open yet.")))
    }
}
```

`graphite_ui::prelude` holds the names a page needs most; everything else is
exported from the crate root. Components are builders: `Button::new(id, label)`
then chained setters. The application owns the data and gets changes back as
events or callbacks, so a view keeps its state in its own fields or entities.

Wrap the root in `command_scope` to get menus, shortcuts and the palette:
[app chrome](app-chrome.md). Switch light and dark at run time with
`theme::set_appearance`.

## The starter

[`examples/starter.rs`](../../crates/graphite-ui/examples/starter.rs) is a small
application to copy: title bar and menus from one command registry, a shell with
a panel and documents, a layout saved to a file and restored on the next start,
and a toast. Run it, then read its code from `main` down:

```powershell
cargo run -p graphite-ui --example starter
```

Its test shows how to test an application: [testing](testing.md).

## Where to go next

| To build | Read |
| --- | --- |
| Menus, ribbon, toolbar, command palette, title bar | [app-chrome](app-chrome.md) |
| Dialogs, message boxes, wizards, tool windows, toasts | [overlays](overlays.md) |
| Buttons, fields, choices, numbers, dates, tags | [inputs](inputs.md) |
| Lists, tables, trees | [data-display](data-display.md) |
| Pages, panels, forms, status, badges, banners, logs | [feedback-layout](feedback-layout.md) |
| Icons | [icons](icons.md) |
| Palette, fonts, highlighter, renderer | [theming](theming.md) |
| A 3D point-cloud view | [viewport-3d](viewport-3d.md) |
| Tests for your own views | [testing](testing.md) |

## Run the gallery

The gallery shows every component in every state, with the source of each page
as its usage example:

```powershell
cargo run -p graphite-ui --example gallery --features gallery
```

Starting it on a given page, theme or open overlay: [contributing](../contributing.md).
