# Application chrome

The frame around an application's pages: title bar, menus, ribbon, toolbar and
command palette. Define each command once; every one of these reads its label,
icon, shortcut and enabled or checked state from that definition, so they never
disagree. The gallery window is built this way, in
[`gallery/chrome.rs`](../../crates/graphite-ui/src/gallery/chrome.rs).

| Need | Use |
| --- | --- |
| A window with its own title bar and File, Edit, View menus | `TitleBar` with a `MenuBar` |
| Many commands in tabs of labelled groups, some tabs only in context | `Ribbon` |
| A few icon commands beside a panel or over a viewport | `Toolbar` |
| Every command, found by typing | `CommandPalette` |
| One menu on a button, a split button or a right-click | `Menu`, see [inputs](inputs.md) |

```mermaid
flowchart LR
    reg[Commands] --> openers[MenuBar, Ribbon, Toolbar, CommandPalette]
    openers -->|RunCommand| scope[command_scope] --> run[Command::on_run]
```

## 1. Register the commands

A `Command` has an id, a label, and optionally an icon, a shortcut (users can
[rebind it](keymap.md)), an enabled test, a checked test (which makes it a toggle) and a handler. The tests run at
every render, so read the application's state in them.

```rust
use graphite_ui::{Command, Commands, Glyph};

let _commands = Commands::register_in(window, [
    Command::new("file.save", "Save").icon(Glyph::Save).shortcut("ctrl-s")
        .enabled_when(move |_, cx| dirty.read(cx).0)
        .on_run(|_, _| save()),
    Command::new("view.grid", "Grid").icon(Glyph::Grid).shortcut("f7")
        .checked_when(move |_, cx| grid.read(cx).0)
        .on_run(move |_, cx| grid.update(cx, |on, cx| { on.0 = !on.0; cx.notify() })),
], cx);
```

Keep the returned `Subscription`: the commands, handlers and shortcuts last
exactly as long as it does. `Commands::register` makes them available to every
window; `register_in` only to one, and wins over an app-wide command of the same
id, so use it for handlers that hold a window's entities.

## 2. Menus, title bar and window root

A `Menu` lists items by command id, so state comes along for free. A `MenuBar`
is an entity of top-level menus built each time they open; a `TitleBar` draws
the window's own bar around it. Wrap the view in `command_scope` so shortcuts,
F10, Alt and Ctrl+F1 reach the registry.

```rust
let menu_bar = cx.new(|cx| {
    MenuBar::new(window, cx).menu("File", |window, cx| {
        Menu::new()
            .item(MenuItem::command("file.save", window, cx))
            .separator()
            .submenu(MenuItem::new("Export"), Menu::new().item(MenuItem::new("PDF")))
    })
});
// in render:
command_scope(page()).child(TitleBar::new().icon(Glyph::Folder).menu_bar(&menu_bar).title("Plotter"))
```

Open the window with `TitleBar::window_options()` (see
[getting-started](getting-started.md)); it sets what a client-drawn bar needs on
each platform. `app_menu` takes an `AppMenuButton` in the icon's place (Alt+F opens it); a `QuickAccess` goes in `leading` and a `CommandBox` in `trailing`; `leading`, `center` and `trailing` add slots (`.occlude()` anything clickable there);
`MenuBar` also works on its own as a strip. F10 or Alt focuses it, arrows move, Escape closes. A `KeyTips` entity made first instead turns Alt or F10 into key tips: give it the `AppMenuButton`, `QuickAccess` and `Ribbon`, and pass it to `TitleBar::key_tips` and `CommandBox::key_tips`.

## 3. Ribbon

A `Ribbon` entity holds `RibbonTab`s of `RibbonGroup`s; buttons name command
ids. A contextual tab shows after `show_contextual(id, true, Focus::Keep, cx)`
(`Focus::Select` brings it to the front). Ctrl+F1 or a double-click collapses it. `without_tab_row()` with `Ribbon::tab_strip(&ribbon)`
in a `TitleBar` slot puts the tabs in the title bar (a dropdown when narrow).

```rust
let ribbon = cx.new(|cx| {
    Ribbon::new(window, cx).tab(
        RibbonTab::new("home", "Home").group(
            RibbonGroup::new("Drawing").large("file.new").small("file.save").small_split("file.open", open_menu),
        ),
    )
});
```

Groups: `large`, `large_split`, `small`, `small_split`, `split_swatch`, `small_menu`, `large_menu`, `icons`,
`control`, `rows`, `launcher`, `visible_when`; `collapse_order` steps to icons, then a dropdown.

## 4. Toolbar and palette

`Toolbar::command(id, window, cx)` adds an icon button for a registered command;
arrow keys move along it, and it has no surface, so place it in a
`panel_toolbar`, a header or over a viewport. `CommandPalette` opens a modal
search; build its entries with `PaletteCommand::command(id, window, cx)`.

```rust
Toolbar::new("tools", "Drawing tools").command("file.save", window, cx).separator().command("view.grid", window, cx)

CommandPalette::new("Run a command")
    .group("File", [PaletteCommand::command("file.save", window, cx)])
    .open(window, cx);
```

Register a command that opens the palette so menus can list it. The palette
reads each command's state when it opens.

## Commands that depend on focus

Every opener sends one `RunCommand { id }` action to the view that had focus
before it opened. `command_scope` runs the registered handler when no view
claims the id, so a command like Copy can mean different things per view:

- Answer it in the view: `on_action(|this, action: &RunCommand, ..|)`, and call
  `cx.propagate()` for ids it does not own.
- Or let the view decide enabled and checked state while it has focus with
  `Commands::provide(&focus_handle, cx, |id, window, cx| Some(CommandState { .. }))`.
- Trigger one from code with `Commands::dispatch(id, window, cx)`.
