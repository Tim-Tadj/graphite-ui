# Theming and extension points

Components read every colour, size and font from `graphite_ui::theme`. An
application changes the look and adds its own parts at the seams below, without
forking a component.

```mermaid
flowchart LR
    app[application] -->|"theme::install(ThemeSpec)"| theme[theme: palette, tokens, fonts]
    app -->|"icon_set! + Assets::with"| icons[icons]
    app -->|InputHighlighter| editor[code_editor]
    app -->|"Viewport3d::with_renderer"| viewport[Viewport3d]
    theme -->|"theme::apply(dark, cx)"| kit[Kit theme]
    components[components] --> theme
    components --> icons
```

## Palette and fonts

- **For:** a brand accent, different neutrals or status colours, and the
  monospace families of code, logs and paths.
- **How:** build a `ThemeSpec` from `PaletteSource::LIGHT` and
  `PaletteSource::DARK` with the fields to change, and pass it to
  `theme::install` once, before the first `theme::palette` or `theme::apply`.
  A later call changes nothing and returns `false`.
- **Switching:** `theme::apply(dark, cx)` selects the light or dark palette and
  projects it onto the Kit theme, so Kit parts and charts follow. Call
  `window.refresh()` after a switch at run time.
- **Reading:** `theme::palette()` gives the active `Palette`; `theme::is_dark()`
  says which; `Tone` colours come from `palette().tone(tone)`.
- **Tokens:** type sizes, control and row heights, the spacing scale and radii
  are constants in the same module. Pages use them and never a raw number.

```rust
use graphite_ui::theme::{self, PaletteSource, ThemeSpec};

theme::install(ThemeSpec {
    light: PaletteSource { accent: [0x7a3fb0, 0x66339a, 0x5a2d8a], ..PaletteSource::LIGHT },
    mono_families: &["JetBrains Mono", "Consolas"],
    ..ThemeSpec::default()
});
```

The accent array is rest, hover and active. `mono_families` are in preference
order: the first one installed on the machine is used. Source:
[`theme.rs`](../../crates/graphite-ui/src/theme.rs); a working install is
[`tests/theme.rs`](../../crates/graphite-ui/tests/theme.rs).

## Icon sets

Application icons, domain icons and whole Phosphor weights: see [icons](icons.md).

## Code editor highlighter

- **For:** syntax colours in `code_editor`.
- **How:** `code_editor_state` takes a closure that builds a Kit
  `InputHighlighter`, or returns `None` for plain text. Take the highlighter's
  colours from `theme::palette()` so it follows the theme.
- **Where:** [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs).

## Log view spans

- **For:** dimming parts of a log line the reader should skip, such as
  identifiers a program generated.
- **How:** `LogView::internal` takes a function from a line to the byte ranges
  to draw faint.

## 3D renderer

- **For:** drawing viewport frames another way than the built-in renderers.
- **How:** see [viewport-3d](viewport-3d.md): implement `Renderer` and pass it
  to `Viewport3d::with_renderer`.
