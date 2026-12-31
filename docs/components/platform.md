# Platform

File dialogs, dropped files, clipboard copy and the system menu bar; which to
pick and how to wire them: [platform guide](../guides/platform.md). Modules are
under [`crates/graphite-ui/src`](../../crates/graphite-ui/src). Dark captures
sit beside the light one as `*-dark.png`.

## Files and clipboard

![Files and clipboard](../images/gallery/files-and-clipboard-light.png)

Example: [`gallery/platform.rs`](../../crates/graphite-ui/src/gallery/platform.rs).

| Component | For | Module |
| --- | --- | --- |
| `pick_path`, `PickKind`, `PickOptions` | Opens the platform's dialog for a file, files, a folder or a save, from a click, and reports the paths. | [`paths.rs`](../../crates/graphite-ui/src/paths.rs) |
| `FileTypes` | Extensions that an open result, a saved name and a drop are filtered by. | [`paths.rs`](../../crates/graphite-ui/src/paths.rs) |
| `DropZone`, `DropState` | A bordered target for files dropped from the desktop, with a hover and a rejected state and an optional browse button. | [`drop.rs`](../../crates/graphite-ui/src/drop.rs) |
| `FileDrop` | `on_file_drop`: makes any element a filtered drop target with the same tint. | [`drop.rs`](../../crates/graphite-ui/src/drop.rs) |
| `COPY`, `tsv` | The `edit.copy` id that tables, trees and lists answer, and the tab-separated formatter they copy with. | [`clipboard.rs`](../../crates/graphite-ui/src/clipboard.rs) |
| `set_native_menus`, `has_native_menus` | Hands a `MenuBar`'s command items to the macOS menu bar; elsewhere the drawn bar stays. | [`desktop.rs`](../../crates/graphite-ui/src/desktop.rs) |
| `add_recent_document` | Adds a path to the platform's recent documents. | [`desktop.rs`](../../crates/graphite-ui/src/desktop.rs) |
| `activate_window` | Brings a window to the front with focus; on Windows the first bare Alt release just after is the fake tap that takes the foreground, so it opens nothing. | [`commands.rs`](../../crates/graphite-ui/src/commands.rs) |
| `ask_before_close` | Asks a handler before a window closes, for the desktop's close request and a drawn Close button alike; false keeps the window. | [`title_bar/bar.rs`](../../crates/graphite-ui/src/title_bar/bar.rs) |

## Testing

Behind the `test-support` feature, see the [testing guide](../guides/testing.md).

| Component | For | Module |
| --- | --- | --- |
| `testing::open_view`, `open_element`, `TestWindow`, `By` | Opens a view or element in a themed headless window, clicks, types, scrolls, runs commands and reads accessibility snapshots by id, name or role. | [`testing.rs`](../../crates/graphite-ui/src/testing.rs) |

`PathField::browse` opens these dialogs from its button; `List::copy_text`
sets what a list copies.
