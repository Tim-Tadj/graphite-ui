# Application shell

The frame of a document-based application below its title bar and ribbon:
panels on the left, right and bottom around a tabbed document area, one
saveable state for the window and the layout, and F6 to move between the parts.
It wraps Kit's dock, so tabs drag (between windows too), panels resize and
layouts persist. The gallery's "Dock and documents" page is built this way, in
[`gallery/docks.rs`](../../crates/graphite-ui/src/gallery/docks.rs).

| Need | Use |
| --- | --- |
| The dock, its panels and its documents | `Shell` |
| One tab or panel: a titled view, with a dirty marker | `ShellPanel` |
| Window bounds, maximised, display and layout in one value | `AppState` |
| Another part of the window for F6 to reach | `Region` |
| Menus, ribbon and shortcuts for all of this | `Shell::commands` with [`Commands`](app-chrome.md) |
| Panels as icon rails, with header and footer bands | [Panels and icon rails](panels.md) |

```mermaid
flowchart LR
    app[Application] -->|panels, documents| shell[Shell]
    shell --> dock[Kit DockArea]
    shell -->|state| st[AppState]
    st <-->|JSON| file[(A file the app picks)]
    shell --> regions[F6 regions]
    shell --> cmds[Commands]
```

## 1. Build the shell

`Shell` is an entity. Give it panels by area, then open documents. A panel's
`key` names it in saved layouts, so keep it stable; `pinned` panels have no
close button, `ShellPanel::new` ones are documents.

```rust
let shell = cx.new(|cx| Shell::new("main", window, cx));
shell.update(cx, |shell, cx| {
    let files = ShellPanel::pinned("files", "Files", cx.new(|_| FileList), cx);
    shell.set_dock(DockPlacement::Left, [files], px(220.), window, cx);
    let plan = ShellPanel::new("doc:plan", "Ground floor", cx.new(|_| Plan), cx);
    shell.open_document(plan, window, cx);
});
```

Fill the other docks the same way with `DockPlacement::Right` or `Bottom`,
and the document area with `set_documents`. Put the entity below the ribbon,
in a `flex_1` box. An unsaved document shows a dot for its close button:
`panel.update(cx, |panel, cx| panel.set_dirty(true, cx))`. Tabs scroll on
overflow; closing the last shows `set_empty_view`.

Closing an unsaved document (its tab's close button or Ctrl+W) only sends
`ShellEvent::CloseRequested`. Save or discard, then close it; to keep it open,
do nothing. A document tab let go outside its window sends
`ShellEvent::DocumentDropped` with another shell and slot or a screen point:
move it there with `insert_document`, or open a window at the point.

```rust
cx.subscribe_in(&shell, window, |_, shell, event, window, cx| {
    if let ShellEvent::CloseRequested(doc) = event {
        // after the user agrees:
        shell.update(cx, |shell, cx| shell.close_document_now(doc, window, cx));
    }
}).detach();
```

## 2. Register the commands

`Shell::commands` returns `view.next_region` (F6), `view.previous_region`
(Shift+F6), `window.close_document` (Ctrl+W), `view.reset_layout` and
`view.toggle_left_panel`, `…right_panel`, `…bottom_panel` (checked while open).

```rust
let _commands = Commands::register_in(window, Shell::commands(&shell), cx);
```

## 3. Save and restore

`AppState` holds the window's restore bounds, the maximised flag, the display
and the dock layout. The library never picks a path: write the JSON where the
application keeps its settings.

```rust
let state = shell.read(cx).state(window, cx);
std::fs::write(path, state.to_json()?)?;
```

Subscribe to `ShellEvent::Changed` to save after layout changes, and once when
the window closes for the bounds. To start from the saved state, open the first
window with it, then restore the layout with a function from a panel key back
to its view (return `None` for a key that no longer exists, which shows a
placeholder):

```rust
let state = AppState::from_json(&std::fs::read_to_string(path)?)?;
let options = state.window_options(TitleBar::window_options(), cx);
// in the new window, once the shell exists:
shell.update(cx, |shell, cx| shell.restore(&state, |key, _, cx| view_for(key, cx), window, cx))?;
```

A display that is gone, or a window that would open off screen, opens centred
on the primary display at the saved size, never larger than the display. State
saved by another version is an error; start from `AppState::default()` then.

## 4. Focus regions

F6 and Shift+F6 move focus through `Region`s in order: the left panel, the
documents, the right panel and the bottom panel (closed ones are skipped). Add
the parts of your window around them, such as the menu bar, the ribbon or a
status bar, with an order; smaller comes first.

```rust
shell.update(cx, |shell, _| {
    let bar = menu_bar.clone();
    shell.add_region(Region::new("menu", "Menu bar", move |_, cx| Some(bar.read(cx).focus_handle(cx))).at(0));
});
```

`Ribbon` and `MenuBar` are `Focusable`. `Shell::focused_region` says which
region holds focus, for a status bar. Wrap the window root in `command_scope`
so the shortcuts reach the registry wherever focus is.
