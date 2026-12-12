# Panels and icon rails

A panel is a view in one of the three docks of the [app shell](app-shell.md).
Every panel works on the left, right or bottom, so its bands follow its body,
never its place. A dock set to a rail shows one icon per panel instead of a tab
strip: a 36 px rail beside a side dock, a strip along the bottom one. The
gallery's "Dock and documents" page is built this way, in
[`gallery/docks.rs`](../../crates/graphite-ui/src/gallery/docks.rs).

| Need | Use |
| --- | --- |
| Icons instead of tabs for a dock | `Shell::set_dock_tabs(placement, DockTabs::Rail)` |
| An icon, a shortcut hint and a count on a pinned panel | `RailPanel`: `icon`, `shortcut_of`, `badge` |
| Header with actions and a menu, footer line | `PanelHeader::actions`, `overflow`, `PanelFooter` |
| Move, hide or reset from your own menus and commands | `Shell::move_panel`, `set_panel_hidden`, `reset_layout` |
| Save the arrangement | `ShellEvent::Changed` and `Shell::state`, as in the shell guide |

```mermaid
flowchart LR
    icon[Rail icon] -->|click| open[Opens its panel]
    icon -->|click on the open one| collapse[Collapses the dock to its rail]
    icon -->|drag or menu| move[Moves to another dock]
    move --> ev[ShellEvent::PanelMoved]
```

## 1. Put a dock on a rail

One panel is open per side. A click on an icon opens its panel; a click on the
open panel's icon collapses the dock, and the rail stays. The icon's tooltip is
the panel's title and the current shortcut of its command.

```rust
let search = ShellPanel::pinned("search", "Search", cx.new(|_| Search), cx)
    .icon(Glyph::Search, cx)
    .shortcut_of("view.search", cx)
    .badge(|cx| Some(hits(cx)), cx);
shell.set_dock(DockPlacement::Left, [search], px(240.), window, cx);
shell.set_dock_tabs(DockPlacement::Left, DockTabs::Rail, cx);
```

The badge shows while it returns a count above zero. The icons are focusable
tabs: the arrow keys along the rail, Home and End move between them, and Enter
opens one.

## 2. Move, hide and reset

Dragging an icon onto another rail, an icon or the bottom strip moves its panel
and opens that dock; Escape cancels the drag. The context menu offers Move left,
right and to bottom, Hide and Reset layout. `ShellEvent::PanelMoved` reports a
move, and the dock layout in `AppState` keeps where every panel is, which
are hidden and which are open. A saved layout reuses the pinned panels you gave
`set_dock`, so they keep their icon, shortcut and badge.

`Shell::reset_layout` puts every panel back as `set_dock` placed it, shown, and
is the `view.reset_layout` command: list it in View > Window and in a settings
page. `set_panel_hidden(key, false, ..)` shows a hidden panel and opens it, the
way a "Show Search" command would.

## 3. Bands

`PanelHeader::actions` takes a `Toolbar` or any row of icon buttons and
`overflow` adds a "more" menu after them. `PanelFooter` is the 24 px line under
a body with small text and optional trailing controls. Both use the
`theme::panel` constants, so panels in every dock line up.
