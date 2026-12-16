# Theming and extension points

Components read every colour, size and font from `graphite_ui::theme`. An
application changes the look and adds its own parts at the seams below, without
forking a component.

```mermaid
flowchart LR
    seeds[Seeds] -->|ThemeSpec::from_seeds| spec[ThemeSpec]
    files[TOML files] -->|"theme::load / watch_dir"| spec
    app[application] -->|"theme::set / update"| spec
    spec --> active[active theme]
    os[OS appearance] -->|"theme::follow_system"| active
    active -->|"theme::scope / set_window"| region[region or window]
    active -->|"palette(), metrics(), components()"| components[components]
    region --> components
    active -->|projected| kit[Kit theme]
```

## Theme, appearance and density

- **For:** brand colours, a denser or roomier layout, a larger UI, and light or
  dark that follows the operating system.
- **Defaults:** `graphite_ui::init` sets `ThemeSpec::default()`, which follows
  the system's light or dark. Keep it in step with `theme::follow_system(window)`;
  hold the returned subscription.
- **Seeds:** `ThemeSpec::from_seeds` derives both palettes from an accent, a
  neutral and four status colours; each role keeps its lightness, so contrast holds.
- **Every token:** a `ThemeSpec` holds the light and dark `Palette`, `Metrics`,
  `Typography`, `motion`, `density`, `ui_scale`, `contrast` and `components`.
- **Run time:** `theme::set(spec, cx)` or `theme::update(cx, |spec| ...)`
  refreshes every window; `theme::set_appearance` picks `Light`, `Dark` or `System`.
- **Reading:** while building elements, `theme::palette()`, `metrics()`,
  `typography()` and `components()` give the tokens in force; never a raw number.
- **Files:** themes as TOML, layered and hot reloaded: see [theme files](theme-files.md).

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

## Scopes and window themes

- **For:** a denser inspector beside a regular canvas, a panel in a brand
  colour, or a second window in dark.
- **Region:** `theme::scope(edit, build)` changes the theme in force for what
  `build` returns. Build the children inside `build`; scopes nest, each starting
  from the one around it. Kit parts inside follow too.
- **Window:** `theme::set_window(window, cx, edit)` wraps the whole window,
  dialogs and notifications included; `theme::clear_window` undoes it. `edit`
  layers over the global theme, so global changes still arrive.
- **Example:** the Icons page, `gallery/icons.rs`; series colours: ![Light](../images/gallery/categorical-colours-light.png) ![Dark](../images/gallery/categorical-colours-dark.png)

```rust
theme::scope(|spec| spec.density = Density::Compact, || {
    panel().child(inspector_rows())
})
```

## Component tokens, fonts and contrast

- **Component tokens:** `spec.components` sets a component's own sizes over the
  shared metrics: `button` radius, height and padding; `panel` radius, padding
  and header; `table` row. `None` follows the metric; heights and padding follow
  density. Other components read the shared metrics only.
- **Scrollbars:** `spec.components.scrollbar` styles graphite's scrolling components; one overrides it with
  `.scrollbar(style)` or `.classic_scrollbar()`. Kit's own surfaces (dialogs, sheets, pickers) take only its
  `visibility`; a pan and zoom view uses `ScrollFrame` with `vertical_extent`/`horizontal_extent` over an `ExtentHandle`.
- **Interface font:** `typography.ui_families` in preference order; the first
  installed is used for graphite and Kit text, else the system font.
  `typography.mono_families` works the same way for code and numbers.
- **High contrast:** `spec.contrast = Contrast::High` swaps in built-in light
  and dark palettes with text at 7:1 or better, borders at 3:1 and solid focus
  rings. GPUI does not report the system's high-contrast setting; offer it as an
  application preference.

```rust
theme::update(cx, |spec| {
    spec.components.button.radius = Some(14.);
    spec.components.scrollbar = ScrollbarStyle::classic();
    spec.typography.ui_families = &["Inter", "Segoe UI"];
    spec.contrast = Contrast::High;
});
```

## Motion and reduced motion

- **For:** one set of durations and curves for dialogs, sheets, popovers,
  sections, toasts and the ribbon peek, and one switch that stills them all.
- **Tokens:** `ThemeSpec::motion` holds `fast`, `normal` and `slow` durations
  and the `enter`, `exit` and `shift` curves. They start from the Kit's own and
  are written back onto it, so Kit parts move the same way.
- **Reduced motion:** `ReduceMotion::System` (default) follows the operating
  system; `Always` and `Never` override it, as in
  `theme::update(cx, |spec| spec.motion.reduce = ReduceMotion::Always)`.
  Reduced motion shows the final state at once; nothing slides.
- **Your own parts:** `motion::present` fades an element in and
  `motion::dismiss` out, using the tokens; change the element id for each
  appearance.

## Other extension points

- **Icons:** application icons, domain icons and whole Phosphor weights: see
  [icons](icons.md).
- **Code editor highlighter:** `code_editor_state` takes a closure that builds
  a Kit `InputHighlighter`, or returns `None` for plain text; take its colours
  from `theme::palette()` ([`overlay.rs`](../../crates/graphite-ui/src/overlay.rs)).
- **Log view spans:** `LogView::internal` takes a function from a line to the
  byte ranges to draw faint, such as identifiers a program generated.
- **3D renderer:** implement `Renderer` and pass it to
  `Viewport3d::with_renderer`: see [viewport-3d](viewport-3d.md).
