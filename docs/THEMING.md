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
  projects it onto the Kit theme, so Kit parts and charts follow.
- **Tokens:** type sizes, control and row heights, the spacing scale and radii
  are constants in the same module. Pages use them and never a raw number.
- **Where:** [`theme.rs`](../crates/graphite-ui/src/theme.rs); a working
  install is [`tests/theme.rs`](../crates/graphite-ui/tests/theme.rs).

## Icon sets

- **For:** icons beyond the built-in `Glyph` vocabulary.
- **How:** `icon_set!` declares an enum whose variants are SVGs under the
  application crate's `assets/<dir>/` folder or names of icons bundled with the
  Kit. Register the embedded ones with `Assets::default().with(MyIcons::ASSETS)`
  as the application's asset source.
- **Use:** every icon parameter of every component takes any Kit `IconNamed`,
  so application icons and `Glyph`s mix freely.
- **Where:** [`icons.rs`](../crates/graphite-ui/src/icons.rs); the vendored and
  original SVGs are in [`assets`](../crates/graphite-ui/assets).

## Code editor highlighter

- **For:** syntax colours in `code_editor`.
- **How:** `code_editor_state` takes a closure that builds a Kit
  `InputHighlighter`, or returns `None` for plain text. The highlighter takes
  its colours from `theme::palette()` so it follows the theme.
- **Where:** [`overlay.rs`](../crates/graphite-ui/src/overlay.rs); the gallery
  accepts an editor state through `GalleryPage::editor` to show one.

## Log view spans

- **For:** dimming parts of a log line the reader should skip, such as
  identifiers a program generated.
- **How:** `LogView::internal` takes a function from a line to the byte ranges
  to draw faint.
- **Where:** [`log.rs`](../crates/graphite-ui/src/log.rs).

## 3D renderer

- **For:** drawing viewport frames another way, such as on a GPU.
- **How:** implement `Renderer`: draw one `RenderRequest` into a `Frame` of
  BGRA pixels and a `PickBuffer`, off the UI thread, and stop early when the
  `Cancel` is raised. Pass it to `Viewport3d::with_renderer`.
- **Where:** [`render.rs`](../crates/graphite-ui-3d/src/render.rs); the
  reference is `SoftwareRenderer` in
  [`software.rs`](../crates/graphite-ui-3d/src/software.rs).
