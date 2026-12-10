# graphite-ui

A reusable component library on GPUI Kit (`gpui-kit =0.9.0`). Applications
compose its components instead of setting raw colours, font sizes, radii or
control heights. It re-exports the Kit as `graphite_ui::gpui_kit`, so an
application needs this one dependency.

How to use each area: [guides](../../docs/guides/getting-started.md). Each component, with a
screenshot: [catalogue](../../docs/components/inputs.md). Palettes, icon sets and highlighters:
[theming](../../docs/guides/theming.md). Licensed `MIT OR Apache-2.0`;
the vendored Phosphor icons are MIT, see [third-party notices](../../THIRD_PARTY_NOTICES.md).

## Parts

```mermaid
flowchart TD
    app[application pages] --> components
    app --> extend[theme::install, icon_set!, Assets::with]
    components[components<br/>buttons, menus, toolbars, choices, fields, forms, lists, tables, trees, facts,<br/>sections, log, panels, split, status, overlays, command palette, charts, code editor,<br/>title bar, menu bar, ribbon]
    components --> theme[theme<br/>tokens, light and dark palettes, Tone]
    components --> icons[icons<br/>Glyph, icon, Assets]
    extend --> theme
    extend --> icons
    theme --> kit[gpui-kit]
    icons --> kit
    gallery[gallery feature<br/>GalleryPage] --> components
```

- **Components** are exported from the crate root; `prelude` holds the common
  names and `text` the typography helpers.
- **Lists, tables and trees** share one row, one keyed `Selection` and the cell
  editors; `TableState` and `TreeState` entities keep the lasting state and
  report changes as `TableEvent`s and `TreeEvent`s.
- **Menus and commands**: one `Menu` serves `MenuButton`, `SplitButton`, `context_menu` and `MenuBar`;
  one `Commands` registry feeds menus, `Ribbon`, `Toolbar` and the palette via `RunCommand`.
- **`Section`, `Accordion` and `Tree`** share one `Expansion` set of open keys.
- **`theme`** holds the tokens and the palette. `theme::install` swaps palette sources and
  monospace families before first use; `theme::apply` projects the palette onto the Kit theme.
- **Icons**: every icon parameter takes any Kit `IconNamed`; `Glyph` is the built-in Phosphor vocabulary,
  feature `phosphor` adds all of Phosphor as `Phosphor`, and `icon_set!` with `Assets::with` adds an app's own.
- **`gallery`** (feature `gallery`) shows every component in every state.

## Use

[Getting started](../../docs/guides/getting-started.md) shows the dependency,
`graphite_ui::init`, the theme and a first window.

## Build, test, run

```powershell
cargo test --locked -p graphite-ui
cargo run --locked -p graphite-ui --example gallery --features gallery
# GRAPHITE_UI_DARK, GRAPHITE_UI_TAB, GRAPHITE_UI_OPEN: see docs/contributing.md
```
