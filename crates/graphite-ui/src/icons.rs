//! One icon vocabulary: vendored Phosphor glyphs plus Kit's bundled Lucide set.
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
    pub enum Glyph {
        embedded "phosphor" {
            Settings => "gear-six",
            FolderOpen => "folder-open",
            Add => "plus",
            Remove => "trash",
            Edit => "pencil-simple",
            MoveUp => "arrow-up",
            MoveDown => "arrow-down",
            Run => "play",
            Stop => "stop",
            Reload => "arrows-clockwise",
            ChevronDown => "caret-down",
            ChevronRight => "caret-right",
            Check => "check",
            Alert => "warning-circle",
            Save => "floppy-disk",
        }
        embedded "graphite" {
            Lock => "lock",
            Unlock => "lock-open",
        }
        kit {
            Search => "search",
            Close => "close",
            Sun => "sun",
            Moon => "moon",
            Info => "info",
            Success => "circle-check",
            Failure => "circle-x",
            Warning => "triangle-alert",
            Blocked => "ban",
            ChevronUp => "chevron-up",
            Back => "arrow-left",
            Folder => "folder",
            Copy => "copy",
            Empty => "inbox",
            External => "external-link",
            Calendar => "calendar",
            More => "ellipsis",
            Preview => "eye",
            Tool => "settings-2",
            File => "file",
            Hidden => "eye-off",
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
        std::iter::once(Glyph::ASSETS)
            .chain(self.0.iter().copied())
            .flatten()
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
        for (path, bytes) in Glyph::ASSETS {
            assert!(bytes.starts_with(b"<svg"));
            assert!(assets.load(path).unwrap().is_some());
        }
        for glyph in Glyph::ALL {
            assert!(
                assets
                    .load(&glyph.path())
                    .is_ok_and(|asset| asset.is_some()),
                "{glyph:?} has no embedded or bundled Kit icon"
            );
        }
        assert!(assets.load("not-a-real-asset.svg").is_err());
        let listed = |dir: &str| assets.list(dir).unwrap().len();
        assert_eq!(
            listed("phosphor/") + listed("graphite/"),
            Glyph::ASSETS.len()
        );
    }
}
