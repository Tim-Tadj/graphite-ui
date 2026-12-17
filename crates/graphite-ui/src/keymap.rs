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
    /// `self` over `base`: rows here win, the rest come from `base`.
    pub fn over(mut self, base: &Keymap) -> Self {
        for (id, keys) in base.iter() {
            self.0
                .entry(id.to_owned().into())
                .or_insert_with(|| keys.to_vec());
        }
        self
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
                if keys.is_empty() {
                    format!("{id} =\n")
                } else {
                    format!("{id} = {}\n", keys.join(", "))
                }
            })
            .collect()
    }
}

const PROFILE_VERSION: u32 = 1;
const PROFILE_LIMIT_BYTES: usize = 256 * 1024;
const PROFILE_LIMIT_LINES: usize = 10_000;
const PROFILE_LIMIT_LINE: usize = 1_024;

/// What is wrong with a profile file or a custom profile's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileIssue {
    /// The whole file was refused; nothing from it applies.
    Refused(SharedString),
    /// One line was skipped; the rest of the file still applies.
    Skipped { line: usize, reason: SharedString },
    /// A name over 40 characters, empty, or with a path separator, a `#` or a control.
    InvalidName(SharedString),
    /// A custom profile with this name, ignoring case and surrounding spaces,
    /// is already held.
    DuplicateName(SharedString),
}

impl fmt::Display for ProfileIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(reason) => write!(f, "{reason}"),
            Self::Skipped { line, reason } => write!(f, "line {line}: {reason}"),
            Self::InvalidName(name) => write!(f, "{name} is not a valid profile name"),
            Self::DuplicateName(name) => write!(f, "{name} is already a profile name"),
        }
    }
}

/// One named profile as stored or exported: its name, the id of the built-in
/// profile it came from, and its delta from a command's defaults, where an
/// empty list unbinds. Put `keys` under the user's overrides with
/// `Commands::set_profile`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyProfile {
    name: String,
    base: String,
    keys: Keymap,
    unknown: Vec<(String, String)>,
}

impl KeyProfile {
    pub fn new(name: impl Into<String>, base: impl Into<String>, keys: Keymap) -> Self {
        Self {
            name: name.into(),
            base: base.into(),
            keys,
            unknown: Vec::new(),
        }
    }
    /// The delta of `effective` from `defaults`, for export: a row whose keys
    /// match the defaults is left out, and an unbound row stays.
    pub fn from_effective(
        name: impl Into<String>,
        base: impl Into<String>,
        defaults: &Keymap,
        effective: &Keymap,
    ) -> Self {
        let mut delta = Keymap::new();
        for (id, keys) in effective.iter() {
            if keys != defaults.get(id).unwrap_or(&[]) {
                delta = delta.bind_all(id.to_owned(), keys.iter().cloned());
            }
        }
        Self::new(name, base, delta)
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn base(&self) -> &str {
        &self.base
    }
    pub fn keys(&self) -> &Keymap {
        &self.keys
    }
    /// Rows naming commands this build does not know, kept so a rewrite of
    /// the profile does not lose them.
    pub fn unknown_rows(&self) -> &[(String, String)] {
        &self.unknown
    }
    /// This profile with `unknown` as its rows for commands this build does not know.
    pub fn with_unknown_rows(mut self, unknown: Vec<(String, String)>) -> Self {
        self.unknown = unknown;
        self
    }
    /// `name` as a file stem: lower case, runs of anything else one `-`.
    pub fn slug(&self) -> String {
        slug(&self.name)
    }

    /// Reads a `riffle-keys` file: first line `riffle-keys 1`, then optional
    /// `name <text>` and `base <id>`, then `id = keys` rows as in
    /// [`Keymap::parse`], where `#` starts a comment. An oversize file or a
    /// newer version is refused whole; unknown commands, unknown keys,
    /// malformed rows and duplicate rows are skipped and reported by line,
    /// the last duplicate winning. Nothing in the file is executed.
    pub fn parse(text: &str, known: &[&str]) -> Result<(Self, Vec<ProfileIssue>), ProfileIssue> {
        let refused = |reason: String| ProfileIssue::Refused(reason.into());
        if text.len() > PROFILE_LIMIT_BYTES {
            return Err(refused("file is over the 256 KiB limit".to_owned()));
        }
        let lines: Vec<&str> = text.lines().collect();
        if lines.len() > PROFILE_LIMIT_LINES {
            return Err(refused("file is over the 10,000-line limit".to_owned()));
        }
        if lines.iter().any(|line| line.len() > PROFILE_LIMIT_LINE) {
            return Err(refused("a line is over the 1,024-byte limit".to_owned()));
        }
        let bad_header = || refused("first line is not `riffle-keys 1`".to_owned());
        let mut header = lines
            .first()
            .map(|line| line.split_whitespace())
            .ok_or_else(bad_header)?;
        if header.next() != Some("riffle-keys") {
            return Err(bad_header());
        }
        match (header.next(), header.next()) {
            (Some(version), None) => match version.parse::<u32>() {
                Ok(PROFILE_VERSION) => {}
                Ok(newer) if newer > PROFILE_VERSION => {
                    return Err(refused(format!(
                        "riffle-keys {newer} is newer than version {PROFILE_VERSION}"
                    )));
                }
                _ => return Err(bad_header()),
            },
            _ => return Err(bad_header()),
        }
        let (mut profile, mut issues, mut seen) = (Self::default(), Vec::new(), Vec::new());
        for (index, raw) in lines.iter().enumerate().skip(1) {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let named = |keyword: &str| {
                line.strip_prefix(keyword)
                    .filter(|rest| !rest.trim_start().starts_with('='))
                    .map(|rest| rest.split('#').next().unwrap_or("").trim())
            };
            if let Some(name) = named("name ").or_else(|| named("name\t")) {
                profile.name = name.to_owned();
                continue;
            }
            if let Some(base) = named("base ").or_else(|| named("base\t")) {
                profile.base = base.to_owned();
                continue;
            }
            let number = index + 1;
            let skip = |reason: String| ProfileIssue::Skipped {
                line: number,
                reason: reason.into(),
            };
            let keys = line
                .split_once('=')
                .filter(|(id, _)| !id.trim().is_empty())
                .map(|(id, keys)| (id.trim(), keys.split('#').next().unwrap_or("").trim()));
            let Some((id, keys)) = keys else {
                issues.push(skip("not `id = keys`".to_owned()));
                continue;
            };
            if !known.contains(&id) {
                issues.push(skip(format!("unknown command {id}")));
                if let Some(held) = profile.unknown.iter_mut().find(|(held, _)| held == id) {
                    held.1 = keys.to_owned();
                } else {
                    profile.unknown.push((id.to_owned(), keys.to_owned()));
                }
                continue;
            }
            if seen.iter().any(|held| held == id) {
                issues.push(skip(format!("duplicate row for {id}")));
            }
            seen.push(id.to_owned());
            if split_bindings(keys)
                .iter()
                .any(|keys| canonical(keys).is_none())
            {
                issues.push(skip(format!("invalid keys `{keys}`")));
                continue;
            }
            profile.keys = profile.keys.bind(id.to_owned(), keys);
        }
        Ok((profile, issues))
    }

    /// The text [`Self::parse`] reads back: header, name, base, delta rows.
    pub fn to_text(&self) -> String {
        let mut text = format!("riffle-keys {PROFILE_VERSION}\n");
        if !self.name.is_empty() {
            text.push_str(&format!("name {}\n", self.name));
        }
        if !self.base.is_empty() {
            text.push_str(&format!("base {}\n", self.base));
        }
        text.push_str(&self.keys.to_text());
        for (id, keys) in &self.unknown {
            if keys.is_empty() {
                text.push_str(&format!("{id} =\n"));
            } else {
                text.push_str(&format!("{id} = {keys}\n"));
            }
        }
        text
    }
}

fn slug(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "profile".to_owned()
    } else {
        slug.to_owned()
    }
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn name_issue(name: &str) -> Result<(), ProfileIssue> {
    let name = name.trim();
    let invalid = name.is_empty()
        || name.chars().count() > 40
        || name.contains('/')
        || name.contains('\\')
        || name.contains('#')
        || name.chars().any(char::is_control);
    if invalid {
        return Err(ProfileIssue::InvalidName(name.to_owned().into()));
    }
    Ok(())
}

/// The custom profiles an application holds, by name. The application owns
/// the files (`<slug>.riffle-keys` beside its settings); this holds the
/// profiles themselves, each name unique ignoring case and surrounding
/// spaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileStore(Vec<KeyProfile>);

impl ProfileStore {
    pub fn new() -> Self {
        Self::default()
    }
    /// Holds `profile` under its trimmed name.
    pub fn add(&mut self, mut profile: KeyProfile) -> Result<(), ProfileIssue> {
        profile.name = profile.name.trim().to_owned();
        name_issue(&profile.name)?;
        if self.get(&profile.name).is_some() {
            return Err(ProfileIssue::DuplicateName(profile.name.clone().into()));
        }
        self.0.push(profile);
        Ok(())
    }
    pub fn get(&self, name: &str) -> Option<&KeyProfile> {
        self.0.iter().find(|profile| same_name(&profile.name, name))
    }
    /// Drops the profile `name`; `None` when it is not held.
    pub fn remove(&mut self, name: &str) -> Option<KeyProfile> {
        let at = self
            .0
            .iter()
            .position(|profile| same_name(&profile.name, name))?;
        Some(self.0.remove(at))
    }
    /// Renames a held profile; `false` when `old` is not held.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<bool, ProfileIssue> {
        let new = new.trim();
        name_issue(new)?;
        let clashes = self
            .get(new)
            .is_some_and(|found| !same_name(&found.name, old));
        if clashes {
            return Err(ProfileIssue::DuplicateName(new.to_owned().into()));
        }
        let Some(profile) = self
            .0
            .iter_mut()
            .find(|profile| same_name(&profile.name, old))
        else {
            return Ok(false);
        };
        profile.name = new.to_owned();
        Ok(true)
    }
    /// `desired` trimmed, or with ` 2`, ` 3`, … until the name is free.
    pub fn unique_name(&self, desired: &str) -> String {
        let desired = desired.trim();
        let mut suffix = 1;
        loop {
            let candidate = if suffix == 1 {
                desired.to_owned()
            } else {
                format!("{desired} {suffix}")
            };
            if self.get(&candidate).is_none() {
                return candidate;
            }
            suffix += 1;
        }
    }
    pub fn iter(&self) -> impl Iterator<Item = &KeyProfile> {
        self.0.iter()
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
/// A `+`-joined spelling such as `Ctrl+D` reads as the same stroke as `ctrl-d`.
pub(crate) fn strokes(keys: &str) -> Option<Vec<Keystroke>> {
    let strokes: Result<Vec<_>, _> = keys
        .split_whitespace()
        .map(|stroke| {
            let joined = stroke.contains('+') && !stroke.ends_with('+');
            if joined {
                Keystroke::parse_with_os(&stroke.replace('+', "-").to_lowercase(), host())
            } else {
                Keystroke::parse_with_os(stroke, host())
            }
        })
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
        assert_eq!(
            map.to_text(),
            "edit.redo = ctrl-y, ctrl-shift-z\nfile.save = ctrl-shift-s\n\
             view.grid =\nview.pan = ctrl-k ctrl-s, f5, ctrl-,\n"
        );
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
            ("Ctrl+D", "ctrl-d"),
            ("Ctrl+Shift+P", "ctrl-shift-p"),
        ] {
            assert_eq!(canonical(a), canonical(b), "{a}");
            assert!(canonical(a).is_some());
        }
        for bad in ["", "hyper-s", "ctrl-a-b"] {
            assert_eq!(canonical(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_profile_file_round_trips_through_its_whole_effective_map() {
        let known = ["file.save", "edit.copy", "view.grid", "edit.redo"];
        let defaults = Keymap::new()
            .bind("file.save", "ctrl-s")
            .bind("edit.copy", "ctrl-c")
            .bind("view.grid", "f9")
            .bind("edit.redo", "ctrl-y");
        let effective = defaults
            .clone()
            .bind("file.save", "ctrl-shift-s")
            .bind("edit.redo", "ctrl-y, ctrl-shift-z")
            .unbind("view.grid");
        let profile = KeyProfile::from_effective("Site team", "revu", &defaults, &effective);
        assert_eq!(
            profile.to_text(),
            "riffle-keys 1\nname Site team\nbase revu\n\
             edit.redo = ctrl-y, ctrl-shift-z\nfile.save = ctrl-shift-s\nview.grid =\n"
        );
        let (parsed, issues) = KeyProfile::parse(&profile.to_text(), &known).unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(parsed, profile);
        assert_eq!(parsed.keys().clone().over(&defaults), effective);
        let example = "riffle-keys 1\nname Site team\nbase revu\n\
                       file.properties = Ctrl+D\nedit.duplicate =\ntool.cloud = C\n";
        let (parsed, issues) = KeyProfile::parse(
            example,
            &["file.properties", "edit.duplicate", "tool.cloud"],
        )
        .unwrap();
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(parsed.name(), "Site team");
        assert_eq!(parsed.base(), "revu");
        assert_eq!(
            parsed.keys().get("file.properties"),
            Some(&["Ctrl+D".into()][..])
        );
        assert_eq!(parsed.keys().get("edit.duplicate"), Some(&[][..]));
    }

    #[test]
    fn a_profile_file_reports_bad_rows_and_refuses_whole_files() {
        let known = ["file.save", "edit.copy", "edit.duplicate", "tool.cloud"];
        for (text, expected) in [
            (
                "".to_owned(),
                "first line is not `riffle-keys 1`".to_owned(),
            ),
            (
                "keymap 1\nfile.save = ctrl-s\n".to_owned(),
                "first line is not `riffle-keys 1`".to_owned(),
            ),
            (
                "riffle-keys 2\nfile.save = ctrl-s\n".to_owned(),
                "riffle-keys 2 is newer than version 1".to_owned(),
            ),
            (
                format!("riffle-keys 1\n# {}\n", "x".repeat(300_000)),
                "file is over the 256 KiB limit".to_owned(),
            ),
            (
                format!("riffle-keys 1\n{}", "# x\n".repeat(10_000)),
                "file is over the 10,000-line limit".to_owned(),
            ),
            (
                format!("riffle-keys 1\n# {}\n", "x".repeat(1_024)),
                "a line is over the 1,024-byte limit".to_owned(),
            ),
        ] {
            assert_eq!(
                KeyProfile::parse(&text, &known).unwrap_err().to_string(),
                expected,
                "{text:.40}"
            );
        }
        for text in [
            format!("riffle-keys 1\n# {}\n", "x".repeat(1_022)),
            format!("riffle-keys 1\n{}", "# x\n".repeat(9_999)),
        ] {
            let (_, issues) = KeyProfile::parse(&text, &known).unwrap();
            assert!(issues.is_empty(), "{text:.40}");
        }
        let text = "riffle-keys 1\nname Site # team\nbase revu # mine\n\
                    file.save = ctrl-shift-s\nfile.save = ctrl-alt-s\n\
                    unknown.cmd = ctrl-a\nedit.copy = hyper-c\nnonsense row\n\
                    edit.duplicate = $(rm -rf /)\ntool.cloud = ctrl-c # mine\n";
        let (profile, issues) = KeyProfile::parse(text, &known).unwrap();
        assert_eq!(profile.name(), "Site");
        assert_eq!(profile.base(), "revu");
        for (id, expected) in [
            ("file.save", Some(vec!["ctrl-alt-s"])),
            ("tool.cloud", Some(vec!["ctrl-c"])),
            ("edit.copy", None),
            ("edit.duplicate", None),
        ] {
            let found = profile
                .keys()
                .get(id)
                .map(|k| k.iter().map(|k| &**k).collect::<Vec<_>>());
            assert_eq!(found, expected, "{id}");
        }
        assert_eq!(
            issues.iter().map(ToString::to_string).collect::<Vec<_>>(),
            [
                "line 5: duplicate row for file.save",
                "line 6: unknown command unknown.cmd",
                "line 7: invalid keys `hyper-c`",
                "line 8: not `id = keys`",
                "line 9: invalid keys `$(rm -rf /)`",
            ]
        );
    }

    #[test]
    fn a_profile_store_keeps_names_unique_and_slugs_files() {
        let mut store = ProfileStore::new();
        let profile = |name: &str| KeyProfile::new(name, "revu", Keymap::new());
        assert_eq!(store.add(profile(" Site team ")), Ok(()));
        assert_eq!(
            store.get("site TEAM").map(KeyProfile::name),
            Some("Site team")
        );
        assert_eq!(
            store.add(profile("site team")),
            Err(ProfileIssue::DuplicateName("site team".into()))
        );
        for name in [
            "".to_owned(),
            "   ".to_owned(),
            "x".repeat(41),
            "a/b".to_owned(),
            "a\\b".to_owned(),
            "a\tb".to_owned(),
            "a\nb".to_owned(),
            "Team #2".to_owned(),
        ] {
            assert!(
                matches!(store.add(profile(&name)), Err(ProfileIssue::InvalidName(_))),
                "{name:?}"
            );
        }
        assert_eq!(store.add(profile(&"x".repeat(40))), Ok(()));
        assert!(store.remove(&"x".repeat(40)).is_some());
        assert_eq!(store.unique_name("site team"), "site team 2");
        assert_eq!(store.add(profile("site team 2")), Ok(()));
        assert_eq!(store.unique_name("Site Team"), "Site Team 3");
        assert_eq!(store.rename("Site team", "Crew"), Ok(true));
        assert_eq!(store.get("crew").map(KeyProfile::name), Some("Crew"));
        assert_eq!(store.rename("missing", "Other"), Ok(false));
        assert!(matches!(
            store.rename("Crew", "site team 2"),
            Err(ProfileIssue::DuplicateName(_))
        ));
        assert_eq!(store.iter().count(), 2);
        assert!(matches!(
            store.rename("Crew", "Team #2"),
            Err(ProfileIssue::InvalidName(_))
        ));
        assert!(store.remove("CREW").is_some());
        assert!(store.remove("CREW").is_none());
        for (name, slug) in [
            ("Site team", "site-team"),
            ("  Weird -- Name!! ", "weird-name"),
            ("Café au lait", "caf-au-lait"),
            ("!!!", "profile"),
            ("A/B", "a-b"),
        ] {
            assert_eq!(profile(name).slug(), slug, "{name}");
        }
    }

    #[test]
    fn unknown_rows_survive_a_rewrite() {
        let (mut profile, issues) = KeyProfile::parse(
            "riffle-keys 1\nname Team\nbase revu\nfile.save = ctrl-s\nfuture.cmd = ctrl-x\nfuture.off =\n",
            &["file.save"],
        )
        .expect("parses");
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert_eq!(
            profile.unknown_rows(),
            &[
                ("future.cmd".to_owned(), "ctrl-x".to_owned()),
                ("future.off".to_owned(), String::new())
            ]
        );
        let (again, _) = KeyProfile::parse(&profile.to_text(), &["file.save"]).expect("reparses");
        assert_eq!(again, profile);
        let mut store = ProfileStore::new();
        store.add(profile.clone()).expect("held");
        assert_eq!(store.rename("Team", "Crew"), Ok(true));
        profile.name = "Crew".to_owned();
        let renamed = store.get("Crew").expect("renamed").clone();
        assert_eq!(renamed.to_text(), profile.to_text());
        assert!(renamed.to_text().contains("future.cmd = ctrl-x\n"));
        let carried = KeyProfile::from_effective("Crew", "revu", &Keymap::new(), &profile.keys)
            .with_unknown_rows(profile.unknown_rows().to_vec());
        assert!(carried.to_text().contains("future.cmd = ctrl-x\n"));
        assert!(carried.to_text().contains("future.off =\n"));
    }
}
