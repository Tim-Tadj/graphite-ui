//! One icon vocabulary of vendored Phosphor glyphs, the whole Phosphor set
//! behind the `phosphor` feature, and Kit's bundled icons by name.
//! An application adds its own set with [`icon_set!`](crate::icon_set).
use gpui_kit::component::{Icon, IconNamed, Sizable, Size};
use gpui_kit::{AssetSource, Result, SharedString, px};
use std::borrow::Cow;

/// An asset path and the bytes embedded for it.
pub type EmbeddedAsset = (&'static str, &'static [u8]);

/// Declares a `Copy` icon enum implementing Kit's `IconNamed`, with `ALL` and
/// `ASSETS` constants. The variants of each `embedded "dir"` block embed
/// `<crate>/assets/dir/<file>.svg` under the asset path `dir/<file>.svg`;
/// `kit` variants name icons bundled with the Kit.
#[macro_export]
macro_rules! icon_set {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $( embedded $dir:literal { $( $vendored:ident => $file:literal ),* $(,)? } )*
            $( kit { $( $bundled:ident => $kit:literal ),* $(,)? } )?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        $vis enum $name { $($( $vendored, )*)* $($( $bundled, )*)? }
        impl $name {
            pub const ALL: &[Self] = &[$($( Self::$vendored, )*)* $($( Self::$bundled, )*)?];
            pub const ASSETS: &[$crate::EmbeddedAsset] = &[$($((
                concat!($dir, "/", $file, ".svg"),
                include_bytes!(concat!(
                    env!("CARGO_MANIFEST_DIR"), "/assets/", $dir, "/", $file, ".svg"
                )),
            ),)*)*];
        }
        impl $crate::gpui_kit::component::IconNamed for $name {
            fn path(self) -> $crate::gpui_kit::SharedString {
                match self {
                    $($( Self::$vendored => concat!($dir, "/", $file, ".svg"), )*)*
                    $($( Self::$bundled => concat!("icons/", $kit, ".svg"), )*)?
                }
                .into()
            }
        }
    };
}

icon_set! {
    /// The built-in vocabulary, all Phosphor regular, for menus, ribbons,
    /// toolbars and status. Enable the `phosphor` feature for every other
    /// Phosphor icon as [`Phosphor`](crate::Phosphor).
    pub enum Glyph {
        embedded "phosphor" {
            // Files and documents
            File => "file",
            Folder => "folder",
            FolderOpen => "folder-open",
            Save => "floppy-disk",
            Export => "export",
            Import => "file-arrow-down",
            Upload => "upload-simple",
            Download => "download-simple",
            Print => "printer",
            Image => "image",
            Table => "table",
            Columns => "columns",
            Chart => "chart-bar",
            Code => "code",
            Terminal => "terminal-window",
            Empty => "tray",
            // Editing
            Add => "plus",
            Minus => "minus",
            Remove => "trash",
            Edit => "pencil-simple",
            Cut => "scissors",
            Copy => "copy",
            Paste => "clipboard",
            Undo => "arrow-counter-clockwise",
            Redo => "arrow-clockwise",
            Link => "link",
            MoveUp => "arrow-up",
            MoveDown => "arrow-down",
            // Finding and arranging
            Search => "magnifying-glass",
            ZoomIn => "magnifying-glass-plus",
            ZoomOut => "magnifying-glass-minus",
            ZoomFit => "corners-out",
            Filter => "funnel",
            Sort => "sort-ascending",
            Layers => "stack",
            Grid => "grid-four",
            Ruler => "ruler",
            Snap => "magnet",
            Preview => "eye",
            Hidden => "eye-slash",
            Pin => "push-pin",
            Star => "star",
            // Running
            Run => "play",
            Pause => "pause",
            Stop => "stop",
            Reload => "arrows-clockwise",
            Tool => "wrench",
            Settings => "gear-six",
            // Navigation and windows
            Home => "house",
            Back => "arrow-left",
            Forward => "arrow-right",
            ChevronDown => "caret-down",
            ChevronUp => "caret-up",
            ChevronLeft => "caret-left",
            ChevronRight => "caret-right",
            Expand => "arrows-out-simple",
            Collapse => "arrows-in-simple",
            Window => "app-window",
            Sidebar => "sidebar-simple",
            External => "arrow-square-out",
            More => "dots-three",
            Close => "x",
            // People and time
            User => "user",
            Bell => "bell",
            Calendar => "calendar-blank",
            Clock => "clock",
            // Status
            Info => "info",
            Help => "question",
            Check => "check",
            Success => "check-circle",
            Failure => "x-circle",
            Warning => "warning",
            Alert => "warning-circle",
            Blocked => "prohibit",
            Sun => "sun",
            Moon => "moon",
        }
        embedded "graphite" {
            Lock => "lock",
            Unlock => "lock-open",
        }
    }
}

pub fn icon(glyph: impl IconNamed, size: f32) -> Icon {
    icon_at(glyph.path(), size)
}

pub(crate) fn icon_at(path: SharedString, size: f32) -> Icon {
    Icon::default().path(path).with_size(Size::Size(px(size)))
}

/// The asset source to register with the application: the library's embedded
/// glyphs, then any application sets added with [`Assets::with`], then Kit's.
#[derive(Default)]
pub struct Assets(Vec<&'static [EmbeddedAsset]>);

impl Assets {
    pub fn with(mut self, assets: &'static [EmbeddedAsset]) -> Self {
        self.0.push(assets);
        self
    }

    fn embedded(&self) -> impl Iterator<Item = &'static EmbeddedAsset> {
        #[allow(unused_mut, reason = "the phosphor features push more")]
        let mut sets = vec![Glyph::ASSETS, crate::GeoGlyph::ASSETS];
        #[cfg(feature = "phosphor")]
        sets.push(crate::Phosphor::ASSETS);
        #[cfg(feature = "phosphor-bold")]
        sets.push(crate::PhosphorBold::ASSETS);
        #[cfg(feature = "phosphor-fill")]
        sets.push(crate::PhosphorFill::ASSETS);
        #[cfg(feature = "phosphor-duotone")]
        sets.push(crate::PhosphorDuotone::ASSETS);
        #[cfg(feature = "phosphor-light")]
        sets.push(crate::PhosphorLight::ASSETS);
        #[cfg(feature = "phosphor-thin")]
        sets.push(crate::PhosphorThin::ASSETS);
        sets.into_iter().chain(self.0.iter().copied()).flatten()
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = self.embedded().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut found = gpui_kit::assets::Assets.list(path)?;
        found.extend(
            self.embedded()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| (*name).into()),
        );
        found.sort();
        found.dedup();
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::{Assets, Glyph};
    use gpui_kit::AssetSource;
    use gpui_kit::component::IconNamed;

    #[test]
    fn every_glyph_resolves_to_an_embedded_or_kit_asset() {
        let assets = Assets::default();
        assert!(!Glyph::ASSETS.is_empty());
        for (path, bytes) in Glyph::ASSETS.iter().chain(crate::GeoGlyph::ASSETS) {
            assert!(bytes.starts_with(b"<svg"));
            assert!(assets.load(path).unwrap().is_some());
        }
        let paths = Glyph::ALL.iter().map(|g| g.path());
        for glyph in paths.chain(crate::GeoGlyph::ALL.iter().map(|g| g.path())) {
            assert!(
                assets.load(&glyph).is_ok_and(|asset| asset.is_some()),
                "{glyph:?} has no embedded or bundled Kit icon"
            );
        }
        assert!(assets.load("not-a-real-asset.svg").is_err());
        let listed = |dir: &str| assets.list(dir).unwrap().len();
        let mut paths: Vec<_> = Glyph::ASSETS.iter().map(|(path, _)| *path).collect();
        paths.extend(crate::GeoGlyph::ASSETS.iter().map(|(path, _)| *path));
        for (_, glyphs) in crate::GeoGlyph::CATEGORIES {
            assert!(
                glyphs
                    .iter()
                    .all(|glyph| crate::GeoGlyph::ALL.contains(glyph))
            );
        }
        let categorised: usize = crate::GeoGlyph::CATEGORIES
            .iter()
            .map(|(_, g)| g.len())
            .sum();
        assert_eq!(categorised, crate::GeoGlyph::ALL.len());
        #[cfg(feature = "phosphor")]
        paths.extend(crate::Phosphor::ASSETS.iter().map(|(path, _)| *path));
        paths.sort();
        paths.dedup();
        assert_eq!(listed("phosphor/") + listed("graphite/"), paths.len());
    }
}
