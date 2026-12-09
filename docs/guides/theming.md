# Theming and extension points

Components read every colour, size and font from `graphite_ui::theme`. An
application changes the look and adds its own parts at the seams below, without
forking a component.

```mermaid
flowchart LR
    seeds[Seeds] -->|ThemeSpec::from_seeds| spec[ThemeSpec: palettes, metrics, typography]
    app[application] -->|"theme::set / update"| spec
    spec --> active[active theme]
    os[OS appearance] -->|"theme::follow_system"| active
    active -->|"palette(), metrics(), typography()"| components[components]
    active -->|projected| kit[Kit theme]
    app -->|"icon_set! + Assets::with"| icons[icons]
    app -->|"Viewport3d::with_renderer"| viewport[Viewport3d]
```

## Theme, appearance and density

- **For:** brand colours, a denser or roomier layout, a larger UI, and light or
  dark that follows the operating system.
- **Defaults:** `graphite_ui::init` sets `ThemeSpec::default()`, which follows
  the system's light or dark. Keep it in step while a window is open with
  `theme::follow_system(window)`; hold the returned subscription.
- **Seeds:** `ThemeSpec::from_seeds` derives both palettes from an accent, a
  neutral and four status colours. Seeds give hue and colourfulness; each role
  keeps its lightness, so contrast holds.
- **Every token:** a `ThemeSpec` holds the light and dark `Palette`, `Metrics`
  (heights, spacing, radii, icon and component sizes), `Typography` (sizes,
  lines, monospace families), `density` and `ui_scale`. Change any field.
- **Run time:** `theme::set(spec, cx)` or `theme::update(cx, |spec| ...)`
  applies a theme and refreshes every window; `theme::set_appearance` picks
  `Light`, `Dark` or `System`. Kit parts and charts follow.
- **Reading:** while building elements, `theme::palette()`, `theme::metrics()`
  and `theme::typography()` give the active tokens; `theme::is_dark()` says
  which palette. Pages use these and never a raw number.

```rust
use graphite_ui::theme::{self, Density, Seeds, ThemeSpec};

theme::set(
    ThemeSpec {
        density: Density::Compact,
        ui_scale: 1.25,
        ..ThemeSpec::from_seeds(Seeds { accent: 0x7a3fb0, ..Seeds::DEFAULT })
    },
    cx,
);
let _follow = theme::follow_system(window);
```

One colour by hand: `theme::update(cx, |spec| spec.dark.accent = my_accent)`.
`typography.mono_families` are in preference order: the first one installed is
used. Source: [`theme.rs`](../../crates/graphite-ui/src/theme.rs).

## Motion and reduced motion

- **For:** one set of durations and curves for dialogs, sheets, popovers,
  sections, toasts and the ribbon peek, and one switch that stills them all.
- **Tokens:** `ThemeSpec::motion` holds `fast`, `normal` and `slow` durations
  and the `enter`, `exit` and `shift` curves. They start from the Kit's own and
  are written back onto it, so Kit parts move the same way.
- **Reduced motion:** `ReduceMotion::System` (default) follows the operating
  system; `Always` and `Never` override it. Reduced motion shows the final
  state at once; nothing slides.
- **Your own parts:** `motion::present` fades an element in and
  `motion::dismiss` out, using the tokens; change the element id for each
  appearance.

```rust
use graphite_ui::motion::ReduceMotion;
use graphite_ui::theme;

theme::update(cx, |spec| {
    spec.motion.normal = std::time::Duration::from_millis(120);
    spec.motion.reduce = ReduceMotion::Never;
});
```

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
