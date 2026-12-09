//! Path dialogs and the file-type filter that dialogs and drops share. GPUI's
//! dialogs take no filter, so [`FileTypes`] is applied to what the user chose.
//! A dialog opens only from a call made on a user action, and reports its
//! result to a callback; a cancelled or failed dialog reports nothing.
use gpui_kit::{App, AsyncApp, PathPromptOptions, SharedString};
use std::path::{Path, PathBuf};

/// File extensions, compared without case or leading dots; empty accepts any path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileTypes(Vec<String>);

impl FileTypes {
    pub fn any() -> Self {
        Self::default()
    }

    /// `["dwg", ".DXF", "*.dwt"]` accepts those three extensions.
    pub fn new<S: AsRef<str>>(extensions: impl IntoIterator<Item = S>) -> Self {
        let clean = |ext: S| {
            let ext = ext
                .as_ref()
                .trim()
                .trim_start_matches('*')
                .trim_start_matches('.');
            (!ext.is_empty()).then(|| ext.to_lowercase())
        };
        Self(extensions.into_iter().filter_map(clean).collect())
    }

    pub fn is_any(&self) -> bool {
        self.0.is_empty()
    }

    pub fn accepts(&self, path: &Path) -> bool {
        self.is_any()
            || path.extension().is_some_and(|ext| {
                let ext = ext.to_string_lossy().to_lowercase();
                self.0.contains(&ext)
            })
    }

    /// The accepted paths, in order.
    pub fn retain(&self, paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
        paths.into_iter().filter(|p| self.accepts(p)).collect()
    }

    /// `DWG, DXF`, for a hint beside a drop zone or a dialog.
    pub fn summary(&self) -> String {
        self.0.join(", ").to_uppercase()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    File,
    Files,
    Folder,
    Save,
}

#[derive(Clone, Debug, Default)]
pub struct PickOptions {
    pub(crate) types: FileTypes,
    pub(crate) prompt: Option<SharedString>,
    pub(crate) directory: Option<PathBuf>,
    pub(crate) name: Option<String>,
}

impl PickOptions {
    pub fn new() -> Self {
        Self::default()
    }
    /// Files of other types are dropped from an open result; a saved name
    /// with no extension gets the first.
    pub fn types(mut self, types: FileTypes) -> Self {
        self.types = types;
        self
    }
    pub fn prompt(mut self, prompt: impl Into<SharedString>) -> Self {
        self.prompt = Some(prompt.into());
        self
    }
    /// The folder the dialog starts in; a save dialog starts in the working
    /// directory without one.
    pub fn start_in(mut self, directory: impl Into<PathBuf>) -> Self {
        self.directory = Some(directory.into());
        self
    }
    /// The file name a save dialog offers.
    pub fn suggested_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

/// What a result is reduced to: the single kinds keep one path, an open
/// result keeps its accepted types, a saved name gets a default extension.
fn settle(kind: PickKind, types: &FileTypes, paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut paths = match kind {
        PickKind::File | PickKind::Files => types.retain(paths),
        PickKind::Folder => paths,
        PickKind::Save => paths
            .into_iter()
            .map(|mut path| {
                if let (None, Some(first)) = (path.extension(), types.0.first()) {
                    path.set_extension(first);
                }
                path
            })
            .collect(),
    };
    if kind != PickKind::Files {
        paths.truncate(1);
    }
    paths
}

/// Opens the platform's dialog for `kind` and calls `done` with the chosen
/// paths, never with none.
pub fn pick_path(
    kind: PickKind,
    options: PickOptions,
    cx: &mut App,
    done: impl FnOnce(Vec<PathBuf>, &mut App) + 'static,
) {
    let types = options.types;
    let finish = move |paths: Vec<PathBuf>, cx: &mut AsyncApp| {
        let paths = settle(kind, &types, paths);
        if !paths.is_empty() {
            cx.update(|cx| done(paths, cx));
        }
    };
    let task = if kind == PickKind::Save {
        let directory = options.directory.or_else(|| std::env::current_dir().ok());
        let waiting =
            cx.prompt_for_new_path(&directory.unwrap_or_default(), options.name.as_deref());
        cx.spawn(async move |cx| {
            let chosen = waiting.await.ok().and_then(Result::ok).flatten();
            finish(chosen.into_iter().collect(), cx)
        })
    } else {
        let waiting = cx.prompt_for_paths(PathPromptOptions {
            files: kind != PickKind::Folder,
            directories: kind == PickKind::Folder,
            multiple: kind == PickKind::Files,
            prompt: options.prompt,
        });
        cx.spawn(async move |cx| {
            let chosen = waiting.await.ok().and_then(Result::ok).flatten();
            finish(chosen.unwrap_or_default(), cx)
        })
    };
    task.detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn types_accept_by_extension_without_case() {
        let cad = FileTypes::new(["dwg", ".DXF", "*.dwt", ""]);
        for (path, accepted) in [
            ("plan.dwg", true),
            ("PLAN.DWG", true),
            ("plan.dxf", true),
            ("plan.dwt", true),
            ("plan.pdf", false),
            ("plan", false),
            ("dwg", false),
        ] {
            assert_eq!(cad.accepts(Path::new(path)), accepted, "{path}");
        }
        assert!(FileTypes::any().accepts(Path::new("plan")));
        assert_eq!(cad.summary(), "DWG, DXF, DWT");
    }

    #[test]
    fn a_result_is_settled_by_its_kind() {
        let cad = FileTypes::new(["dwg", "dxf"]);
        for (kind, types, chosen, settled) in [
            (
                PickKind::Files,
                &cad,
                &["a.dwg", "b.pdf", "c.DXF"][..],
                &["a.dwg", "c.DXF"][..],
            ),
            (PickKind::File, &cad, &["a.dwg", "c.dxf"], &["a.dwg"]),
            (PickKind::File, &cad, &["b.pdf"], &[]),
            (PickKind::Folder, &cad, &["projects"], &["projects"]),
            (PickKind::Save, &cad, &["out"], &["out.dwg"]),
            (PickKind::Save, &cad, &["out.pdf"], &["out.pdf"]),
            (PickKind::Save, &FileTypes::any(), &["out"], &["out"]),
        ] {
            assert_eq!(
                settle(kind, types, paths(chosen)),
                paths(settled),
                "{kind:?}"
            );
        }
    }
}
