# Icons

Every icon parameter in every component takes any Kit `IconNamed`, so the
built-in sets and an application's own mix freely. Pick the narrowest set that
has the concept: it keeps pages consistent and the binary small. The gallery's
Icons page searches all of them: [`gallery/icons.rs`](../../crates/graphite-ui/src/gallery/icons.rs).

| Need | Use |
| --- | --- |
| Files, editing, view, running, navigation, status | `Glyph` (about 80 Phosphor regular icons) |
| Viewports, 3D, 2D drawing, snapping, measurement, diagrams, maps, selection | `GeoGlyph` (about 150) |
| Anything else Phosphor has | `Phosphor`, or `PhosphorBold` and the other weights |
| An icon the application draws itself | `icon_set!` and `Assets::with` |

## Use an icon

```rust
use graphite_ui::{Button, Glyph, GeoGlyph, IconButton, icon, theme};

Button::new("save", "Save").icon(Glyph::Save);
IconButton::new("fit", GeoGlyph::FitAll, "Fit all");   // the label is the tooltip
icon(Glyph::Info, theme::metrics().icon)                 // a bare icon at a token size
```

Sizes are the `icon_sm`, `icon`, `icon_md` and `icon_lg` fields of `theme::metrics()`. Menus,
commands, tree items, list rows and tone helpers (`tone_glyph`, `tone_icon`) all
take icons the same way. Use an icon only where it carries meaning, and give an
icon-only button a label.

## Glyph and GeoGlyph

Both are always available and need nothing registered beyond `Assets::default()`.
`GeoGlyph` takes the Phosphor drawing where one exists and draws the rest in its
style (256 grid, 16-unit round strokes). `GeoGlyph::CATEGORIES` lists them by
category, such as 3D navigation and view, display modes, 2D drawing and snapping.

## Phosphor sets and weight features

Enable features of `graphite-ui` to embed whole Phosphor sets, all 1,248 icons
each:

| Feature | Enum | Weight |
| --- | --- | --- |
| `phosphor` | `Phosphor` | Regular |
| `phosphor-bold` | `PhosphorBold` | Bold |
| `phosphor-fill` | `PhosphorFill` | Fill |
| `phosphor-duotone` | `PhosphorDuotone` | Duotone |
| `phosphor-light` | `PhosphorLight` | Light |
| `phosphor-thin` | `PhosphorThin` | Thin |

```toml
graphite-ui = { git = "https://github.com/Tim-Tadj/graphite-ui", features = ["phosphor", "phosphor-fill"] }
```

`Assets` serves each enabled weight with no extra registration. Each weight adds
roughly 1.1 to 1.6 MB to the binary; leave off the ones you do not use. The
`gallery` feature enables `phosphor`. Icon licences are in
[third-party notices](../../THIRD_PARTY_NOTICES.md).

## The application's own icons

`icon_set!` declares an enum whose variants are SVG files under the application
crate's `assets/<dir>/` folder, or names of icons bundled with the Kit. Register
its `ASSETS` where the application starts, see [getting started](getting-started.md).

```rust
graphite_ui::icon_set! {
    pub enum Tools {
        embedded "tools" { Dimension => "dimension", Hatch => "hatch" } // assets/tools/*.svg
        kit { Close => "close" }
    }
}
let assets = Assets::default().with(Tools::ASSETS);
```

The enum then works wherever a `Glyph` does, and `Tools::ALL` lists its variants.
