//! Themes as TOML files: any part of a [`ThemeSpec`], layered over a base.
use super::{Seeds, ThemeSpec, color, set, spec};
use gpui_kit::component::theme::ThemeRegistry;
use gpui_kit::{App, SharedString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use toml::{Table, Value};

/// Why a theme file could not be read, parsed or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeFileError {
    pub path: Option<PathBuf>,
    pub message: String,
}

impl ThemeFileError {
    fn new(message: impl fmt::Display) -> Self {
        Self {
            path: None,
            message: message.to_string(),
        }
    }

    fn at(mut self, path: &Path) -> Self {
        self.path = Some(path.to_path_buf());
        self
    }
}

impl fmt::Display for ThemeFileError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match &self.path {
            Some(path) => write!(f, "{}: {}", path.display(), self.message),
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ThemeFileError {}

fn table(spec: &ThemeSpec) -> Table {
    Table::try_from(spec).expect("every theme token has a TOML form")
}

fn merge(base: &mut Table, over: Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(Value::Table(base)), Value::Table(over)) if !is_color(base) => merge(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

fn is_color(table: &Table) -> bool {
    table.len() == 4
        && ["h", "s", "l", "a"]
            .iter()
            .all(|key| table.contains_key(*key))
}

/// `text` layered over `base`. A `[seeds]` table first replaces both palettes
/// with ones derived from those seeds; every other key replaces the same
/// token of the spec. Colours are `"#rrggbb"` or `"#rrggbbaa"`.
pub fn parse(text: &str, base: ThemeSpec) -> Result<ThemeSpec, ThemeFileError> {
    let mut over: Table = text.parse().map_err(ThemeFileError::new)?;
    let mut base = base;
    if let Some(seeds) = over.remove("seeds") {
        let seeds: Seeds = seeds
            .try_into()
            .map_err(|e| ThemeFileError::new(format!("seeds: {e}")))?;
        let derived = ThemeSpec::from_seeds(seeds);
        (base.light, base.dark) = (derived.light, derived.dark);
    }
    let mut merged = table(&base);
    merge(&mut merged, over);
    Value::Table(merged).try_into().map_err(ThemeFileError::new)
}

/// The file at `path` layered over `base`, as [`parse`] does.
pub fn load(path: impl AsRef<Path>, base: ThemeSpec) -> Result<ThemeSpec, ThemeFileError> {
    let path = path.as_ref();
    std::fs::read_to_string(path)
        .map_err(ThemeFileError::new)
        .and_then(|text| parse(&text, base))
        .map_err(|e| e.at(path))
}

fn diff(spec: &Table, base: &Table) -> Table {
    let mut changed = Table::new();
    for (key, value) in spec {
        let old = base.get(key);
        if old == Some(value) {
            continue;
        }
        let value = match (value, old) {
            (Value::Table(t), _) if is_color(t) => match color::deserialize(value.clone()) {
                Ok(c) => Value::String(color::hex(c)),
                Err(_) => value.clone(),
            },
            (Value::Table(t), Some(Value::Table(b))) => Value::Table(diff(t, b)),
            _ => value.clone(),
        };
        changed.insert(key.clone(), value);
    }
    changed
}

/// `spec` as a theme file holding only what differs from the default, with
/// colours rounded to `"#rrggbb"`.
pub fn to_toml(spec: &ThemeSpec) -> String {
    let changed = diff(&table(spec), &table(&ThemeSpec::default()));
    toml::to_string_pretty(&changed).expect("a TOML table always writes")
}

/// Write [`to_toml`] to `path`.
pub fn save(spec: &ThemeSpec, path: impl AsRef<Path>) -> Result<(), ThemeFileError> {
    let path = path.as_ref();
    std::fs::write(path, to_toml(spec)).map_err(|e| ThemeFileError::new(e).at(path))
}

/// Each `*.toml` in `dir` by file stem, layered over `base`, sorted by name.
fn load_dir(dir: &Path, base: ThemeSpec) -> Vec<(SharedString, Result<ThemeSpec, ThemeFileError>)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return vec![("".into(), Err(ThemeFileError::new(e).at(dir)))],
    };
    let mut paths: Vec<_> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|path| {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            (name.into_owned().into(), load(&path, base))
        })
        .collect()
}

/// Load every `*.toml` theme in `dir` over `base` now and again whenever the
/// directory changes, through the Kit's theme watcher. `on_load` gets every
/// file by name with its spec or error, and picks what to [`set`]. Call once:
/// the watch lasts for the life of the application.
pub fn watch_dir(
    dir: impl Into<PathBuf>,
    base: ThemeSpec,
    cx: &mut App,
    on_load: impl Fn(Vec<(SharedString, Result<ThemeSpec, ThemeFileError>)>, &mut App) + 'static,
) -> Result<(), ThemeFileError> {
    let dir = dir.into();
    ThemeRegistry::watch_dir(dir.clone(), cx, |_| {})
        .map_err(|e| ThemeFileError::new(e).at(&dir))?;
    let load = Rc::new(move |cx: &mut App| on_load(load_dir(&dir, base), cx));
    let reload = load.clone();
    // A Kit reload puts its own theme back first; project ours over it again.
    cx.observe_global::<ThemeRegistry>(move |cx| {
        set(spec(), cx);
        reload(cx);
    })
    .detach();
    load(cx);
    Ok(())
}
