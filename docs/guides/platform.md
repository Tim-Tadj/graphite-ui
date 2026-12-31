# Platform helpers

What the desktop gives an application beyond drawing: file dialogs, files
dropped from the desktop, the clipboard, the system menu bar on macOS and the
recent-documents list. Each wraps GPUI, and none acts by itself: a dialog opens
only from a call you make on a click, and the paths it returns go to your
callback. Tray icons, single instance and file associations stay the
application's job. Example:
[`gallery/platform.rs`](../../crates/graphite-ui/src/gallery/platform.rs).

| Need | Use |
| --- | --- |
| Choose a path beside a readout | `PathField::browse` |
| Open a file dialog from any control | `pick_path` with a `PickKind` |
| A labelled place to drop files | `DropZone` |
| Any element takes dropped files | `FileDrop::on_file_drop` |
| Copy selected rows | `edit.copy`, `List::copy_text`, `tsv` |
| macOS menu bar from the commands | `set_native_menus` |
| Recent documents in the dock or jump list | `add_recent_document` |
| Ask before a window closes | `ask_before_close` |

## Path dialogs

`PathField::browse(kind, options, on_pick)` opens the dialog when its button is
clicked and reports the chosen path. `PickKind` is `File`, `Files`, `Folder` or
`Save`. The dialog starts beside the field's current path, and a save dialog
offers its file name.

```rust
let this = cx.weak_entity();
PathField::new("drawing", self.drawing.clone()).browse(
    PickKind::File,
    PickOptions::new().types(FileTypes::new(["dwg", "dxf"])),
    move |path, cx| {
        this.update(cx, |this, cx| {
            this.drawing = Some(path.to_string_lossy().into());
            cx.notify();
        }).ok();
    },
)
```

`pick_path(kind, options, cx, done)` does the same for any button; `done` gets
the paths and is never called with none. GPUI's dialogs take no filter, so
`FileTypes` is applied to the result: an open dialog drops other types, and a
saved name without an extension gets the first. `PickOptions` also sets the
`prompt`, the folder to `start_in` and the `suggested_name`. A dialog that is
cancelled or cannot open reports nothing.

## Dropped files

`DropZone` is a bordered target that says what it takes. It tints while files
are over it, in the danger tone when none would be accepted, and calls
`on_drop` with the accepted paths only. `browse()` adds a button that opens the
dialog for the same types, so a keyboard user can do the same.

```rust
DropZone::new("drawings")
    .label("Drop drawings here")
    .types(FileTypes::new(["dwg"]))
    .browse()
    .on_drop(move |paths, window, cx| { /* open them */ })
```

Any element accepts files with the `FileDrop` extension: it gets the same tint
and filtering. Give the element a border to see the border change too.

```rust
div().id("canvas").on_file_drop(FileTypes::any(), move |paths, window, cx| {
    /* import them */
})
```

## Copying a selection

A focused `Table` or `Tree` copies its selected rows on Ctrl+C and on the
`edit.copy` command: one line per row, cells separated by tabs, which
spreadsheets paste into cells. A tree writes the label first, then the cells
of a tree table. A `List` cannot read its rows, so it copies what you give it:
`List::copy_text(|window, cx| Some(text))`. `tsv` formats rows the same way for
a grid of your own.

Register `edit.copy` with a shortcut to show it in menus and the palette; the
focused view answers it, and a copy with nothing selected is disabled.

```rust
Commands::register([Command::new(COPY, "Copy").shortcut("ctrl-c")], cx);
```

## System menu bar and recent documents

macOS draws its own menu bar. After the commands are registered and the window
is open, hand it the menus of the `MenuBar`:

```rust
if graphite_ui::set_native_menus(&self.menu_bar, window, cx) {
    // macOS now draws the menus; the drawn bar hides itself
}
```

On Windows and Linux it returns `false` and the drawn `MenuBar` stays.
`has_native_menus()` says which applies. The system menu carries command items
from `MenuItem::command`, separators and submenus; an item that only has a
click handler is left out. Checks and disabled states are read when you call
it, so call it again after they change. The macOS path is compiled on every
platform but only runs on a Mac.

`add_recent_document(path, cx)` adds a document the application opened or saved
to the platform's list, the dock menu or the jump list. The application keeps
any list of its own that it shows in an "Open recent" menu.

## Closing a window

`ask_before_close(window, cx, ask)` runs `ask` when the window is asked to
close, by the desktop and by a drawn `TitleBar` Close button alike; false
keeps it open. Register it once per window; again replaces the handler.
