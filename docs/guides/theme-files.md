# Theme files

A theme file is TOML holding any part of a `ThemeSpec`. It is read over a base
spec, so a file names only what it changes. Errors come back as a
`ThemeFileError` with the path and the bad key or value; nothing panics.

TOML because people write these by hand: it takes comments, and the Kit's theme
watcher reads only `.json`, so graphite files can share its directory.

## Format

- **Keys:** the field names of `ThemeSpec` and its parts: `density`,
  `ui_scale`, `appearance`, `contrast`, and tables `[metrics]`, `[typography]`,
  `[motion]`, `[light]`, `[dark]` and `[components.button]` and the like.
  An unknown key is an error, so a typo does not pass silently.
- **Colours:** `"#rrggbb"` or `"#rrggbbaa"`. A tone is a table:
  `[light.danger]` with `solid`, `text` and `tint`.
- **Seeds:** a `[seeds]` table replaces both palettes with ones derived from
  those seeds, before the file's own `[light]` and `[dark]` keys apply.
- **Durations:** `[motion]` times are in milliseconds.

```toml
density = "compact"

[seeds]
accent = "#7a3fb0"

[dark]
accent = "#b68ae0"

[components.button]
radius = 14

[typography]
ui_families = ["Inter", "Segoe UI"]
```

## Loading and saving

- `theme::load(path, base)` and `theme::parse(text, base)` return the spec;
  pass `ThemeSpec::default()`, a seeded spec or `theme::spec()` as the base.
- `theme::save(&spec, path)` and `theme::to_toml(&spec)` write only what
  differs from the default, with colours rounded to `#rrggbb`.

```rust
let spec = theme::load("themes/studio.toml", ThemeSpec::default())?;
theme::set(spec, cx);
```

## Hot reload

`theme::watch_dir(dir, base, cx, on_load)` reads every `*.toml` in `dir` now and
again whenever the directory changes, through the Kit's `ThemeRegistry`
watcher. `on_load` gets each file by name with its spec or error, and decides
what to set; show errors rather than dropping them. Call it once per application.

```rust
theme::watch_dir("themes", ThemeSpec::default(), cx, |themes, cx| {
    for (name, loaded) in themes {
        match loaded {
            Ok(spec) if name == "studio" => theme::set(spec, cx),
            Ok(_) => {}
            Err(error) => log::warn!("{error}"),
        }
    }
})?;
```
