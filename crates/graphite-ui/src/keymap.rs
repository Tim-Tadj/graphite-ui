//! Runtime shortcuts: a [`Keymap`] of command id to keystrokes that the
//! application sets at startup or later, saves as text and applies with
//! `Commands::set_keymap`, and the problems such a map can have.
use gpui_kit::{Keystroke, OperatingSystem, SharedString};
use std::collections::BTreeMap;
use std::fmt;

/// What is wrong with a shortcut or a keymap line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeymapIssue {
    /// A line of keymap text that is not `id = keys`.
    Line(SharedString),
    /// `keys` is not keystroke syntax; the command stays unbound.
    Invalid {
        id: SharedString,
        keys: SharedString,
    },
    /// Two or more commands, or a chrome key, share `keys`; the last one bound wins.
    Conflict {
        keys: SharedString,
        ids: Vec<SharedString>,
    },
}

impl fmt::Display for KeymapIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Line(line) => write!(f, "not `id = keys`: {line}"),
            Self::Invalid { id, keys } => write!(f, "{id}: `{keys}` is not a shortcut"),
            Self::Conflict { keys, ids } => write!(f, "{keys} is used by {}", ids.join(", ")),
        }
    }
}

/// Shortcut overrides by command id: each lists one or more bindings, the
/// first the primary. A command not listed keeps the shortcuts it was defined
/// with, and one listed with none is unbound.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap(BTreeMap<SharedString, Vec<SharedString>>);

impl Keymap {
    pub fn new() -> Self {
        Self::default()
    }
    /// Binds `id` to `keys` in keystroke syntax, such as `ctrl-shift-s`;
    /// separate the strokes of a chord with spaces and several bindings with
    /// commas (`ctrl-y, ctrl-shift-z`), the first being the primary.
    pub fn bind(self, id: impl Into<SharedString>, keys: impl AsRef<str>) -> Self {
        self.bind_all(id, split_bindings(keys.as_ref()))
    }
    /// Binds `id` to each of `keys`, the first being the primary; none leaves
    /// it unbound.
    pub fn bind_all<S: Into<SharedString>>(
        mut self,
        id: impl Into<SharedString>,
        keys: impl IntoIterator<Item = S>,
    ) -> Self {
        let keys = keys.into_iter().map(Into::into);
        self.0
            .insert(id.into(), keys.filter(|keys| !keys.is_empty()).collect());
        self
    }
    /// Leaves `id` with no shortcut.
    pub fn unbind(self, id: impl Into<SharedString>) -> Self {
        self.bind_all(id, Vec::<SharedString>::new())
    }
    /// Drops the override of `id`, so it keeps its default.
    pub fn reset(mut self, id: &str) -> Self {
        self.0.remove(id);
        self
    }
    /// `None` when `id` is not overridden, an empty slice when it is unbound.
    pub fn get(&self, id: &str) -> Option<&[SharedString]> {
        self.0.get(id).map(Vec::as_slice)
    }
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[SharedString])> {
        self.0.iter().map(|(id, keys)| (&**id, keys.as_slice()))
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Reads `id = keys` lines, where `keys` is one binding or several
    /// separated by commas; blank lines and `#` comments are skipped. Lines it
    /// cannot read come back as issues.
    pub fn parse(text: &str) -> (Self, Vec<KeymapIssue>) {
        let (mut map, mut issues) = (Self::new(), Vec::new());
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            match line.split_once('=').filter(|(id, _)| !id.trim().is_empty()) {
                Some((id, keys)) => map = map.bind(id.trim().to_owned(), keys),
                None => issues.push(KeymapIssue::Line(line.to_owned().into())),
            }
        }
        (map, issues)
    }
    /// The text [`Self::parse`] reads back.
    pub fn to_text(&self) -> String {
        self.0
            .iter()
            .map(|(id, keys)| {
                format!(
                    "{id} = {}
",
                    keys.join(", ")
                )
            })
            .collect()
    }
}

/// The bindings in `keys`, split at the commas that follow a stroke; a comma
/// that is itself the key (`ctrl-,`) stays.
pub(crate) fn split_bindings(keys: &str) -> Vec<SharedString> {
    let (mut bindings, mut chord) = (Vec::new(), Vec::new());
    for token in keys.split_whitespace() {
        // `ctrl-,` is the comma key; `ctrl--,` is the minus key and a separator.
        let comma_key = token.ends_with("-,") && !token.ends_with("--,");
        let ends = token.len() > 1 && token.ends_with(',') && !comma_key;
        chord.push(if ends {
            &token[..token.len() - 1]
        } else {
            token
        });
        if ends {
            bindings.push(chord.join(" ").into());
            chord.clear();
        }
    }
    if !chord.is_empty() {
        bindings.push(chord.join(" ").into());
    }
    bindings
}

fn host() -> OperatingSystem {
    if cfg!(target_os = "macos") {
        OperatingSystem::Mac
    } else if cfg!(target_os = "windows") {
        OperatingSystem::Windows
    } else {
        OperatingSystem::Linux
    }
}

/// The strokes of `keys`, or `None` when empty or not keystroke syntax.
pub(crate) fn strokes(keys: &str) -> Option<Vec<Keystroke>> {
    let strokes: Result<Vec<_>, _> = keys
        .split_whitespace()
        .map(|stroke| Keystroke::parse_with_os(stroke, host()))
        .collect();
    strokes.ok().filter(|strokes| !strokes.is_empty())
}

/// `keys` spelled one way, so that `control-s` and `ctrl-s` compare equal.
pub(crate) fn canonical(keys: &str) -> Option<String> {
    let strokes = strokes(keys)?;
    let spelled: Vec<_> = strokes.iter().map(|s| s.unparse(host())).collect();
    Some(spelled.join(" "))
}

/// A stroke as [`Keymap`] text.
pub(crate) fn spell(stroke: &Keystroke) -> String {
    stroke.unparse(host())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keymap_survives_its_text_and_reports_bad_lines() {
        let source = "# mine
file.save = ctrl-shift-s
view.grid =
nonsense
= f1
                      edit.redo = ctrl-y, ctrl-shift-z
view.pan = ctrl-k ctrl-s, f5, ctrl-,
";
        let (map, issues) = Keymap::parse(source);
        for (id, expected) in [
            ("file.save", Some(vec!["ctrl-shift-s"])),
            ("view.grid", Some(vec![])),
            ("edit.copy", None),
            ("edit.redo", Some(vec!["ctrl-y", "ctrl-shift-z"])),
            ("view.pan", Some(vec!["ctrl-k ctrl-s", "f5", "ctrl-,"])),
        ] {
            let found = map
                .get(id)
                .map(|k| k.iter().map(|k| &**k).collect::<Vec<_>>());
            assert_eq!(found, expected, "{id}");
        }
        assert_eq!(issues.len(), 2);
        assert_eq!(Keymap::parse(&map.to_text()), (map, vec![]));
    }

    #[test]
    fn bindings_split_at_commas_that_follow_a_stroke() {
        for (text, expected) in [
            ("", vec![]),
            ("ctrl-s", vec!["ctrl-s"]),
            ("ctrl-y, ctrl-shift-z", vec!["ctrl-y", "ctrl-shift-z"]),
            ("ctrl-k ctrl-s, f5,", vec!["ctrl-k ctrl-s", "f5"]),
            ("ctrl-,", vec!["ctrl-,"]),
            ("ctrl-,, f5", vec!["ctrl-,", "f5"]),
            ("secondary--, -", vec!["secondary--", "-"]),
            (",", vec![","]),
        ] {
            assert_eq!(split_bindings(text), expected, "{text}");
        }
    }

    #[test]
    fn spellings_of_one_shortcut_compare_equal() {
        for (a, b) in [
            ("ctrl-shift-s", "shift-ctrl-s"),
            ("ctrl-k ctrl-s", "ctrl-k  ctrl-s"),
        ] {
            assert_eq!(canonical(a), canonical(b), "{a}");
            assert!(canonical(a).is_some());
        }
        for bad in ["", "hyper-s", "ctrl-a-b"] {
            assert_eq!(canonical(bad), None, "{bad}");
        }
    }
}
