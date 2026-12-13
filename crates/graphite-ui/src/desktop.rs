//! Desktop integration that only some platforms have. macOS draws its menu bar
//! itself, so [`set_native_menus`] hands it the menus of a [`MenuBar`] and the
//! drawn bar steps aside; Windows and Linux keep the drawn bar. Recent
//! documents go to the platform's list: the dock menu or the jump list.
use crate::menu::Build;
use crate::title_bar::MenuBar;
use gpui_kit::{App, Entity, Global, Menu as OsMenu, SharedString, Window};
use std::path::Path;

pub(crate) struct NativeMenus;
impl Global for NativeMenus {}

/// Whether this platform draws the menu bar itself.
pub fn has_native_menus() -> bool {
    cfg!(target_os = "macos")
}

pub(crate) fn native_menus_installed(cx: &App) -> bool {
    cx.has_global::<NativeMenus>()
}

/// On macOS, sets the system menu bar to the menus of `bar` and hides the
/// drawn bar; returns whether it did. Command items keep their shortcuts, and
/// their checks and disabled states are read now, so call it again after the
/// commands change what they show. Items without a command are left out.
pub fn set_native_menus(bar: &Entity<MenuBar>, window: &mut Window, cx: &mut App) -> bool {
    let menus = bar.read(cx).builders();
    let set = install(menus, window, cx);
    bar.update(cx, |_, cx| cx.notify());
    set
}

/// Sets the system menu bar to `menus`, built now; false off macOS.
pub(crate) fn install(
    menus: Vec<(SharedString, Build)>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    if !has_native_menus() {
        return false;
    }
    let menus: Vec<OsMenu> = menus
        .into_iter()
        .map(|(label, build)| OsMenu::new(label).items(build(window, cx).native()))
        .collect();
    cx.set_menus(menus);
    cx.set_global(NativeMenus);
    true
}

/// Adds `path` to the platform's recent documents, the most recent last; a
/// path already there moves to the end. The application decides which paths
/// count as documents, usually the ones it opens and saves.
pub fn add_recent_document(path: impl AsRef<Path>, cx: &App) {
    cx.add_recent_document(path.as_ref());
}
