# Navigation

Menus, toolbars, breadcrumbs, steps, the command palette, pagination and the
application chrome: command registry, title bar, menu bar and ribbon.
Modules are under [`crates/graphite-ui/src`](../../crates/graphite-ui/src).
`Tabs` is with the [inputs](inputs.md); a sidebar of pages is a `Tree` with
caption nodes, see [data display](data-display.md).

## Which one

| Need | Use |
| --- | --- |
| Several actions behind one button | `MenuButton` |
| A default action plus alternatives | `SplitButton` |
| Actions on the thing under the pointer | `context_menu` |
| A row of icon commands for a panel or viewport | `Toolbar` |
| Every command, found by typing | `CommandPalette` |
| Where this page sits, with links up | `Breadcrumb` |
| Progress through an ordered task | `Stepper` |
| Pages of a long result set | `Pagination`; a list that fits in memory scrolls instead |
| One definition of each command for every opener | `Commands` of `Command` |
| A window's own title bar with File, Edit, View menus | `TitleBar` with a `MenuBar` |
| Many commands in tabs of labelled groups | `Ribbon` |

## Menus and toolbars

![Menus and toolbars](../images/gallery/menus-and-toolbars-light.png)

Example: [`gallery/menus.rs`](../../crates/graphite-ui/src/gallery/menus.rs).

| Component | For | Module |
| --- | --- | --- |
| `Menu`, `MenuItem` | One description of a menu's entries: icons, shortcut hints, checks, headings, radio groups, submenus and danger entries. It serves all three openers below. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `MenuButton` | A labelled or icon-only button that opens a `Menu` under itself. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `SplitButton` | A default action joined to a chevron that opens the alternatives. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `context_menu` | Wraps an element so that a right-click on it opens a `Menu`. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `Toolbar` | Buttons in groups with separators and a trailing slot; arrow keys move along it. It has no surface: put it in a `panel_toolbar`, a header or over a viewport. | [`toolbar.rs`](../../crates/graphite-ui/src/toolbar.rs) |

An open `MenuButton` and a context menu:

![Menu](../images/gallery/overlay-menu-light.png)
![Context menu](../images/gallery/overlay-context-menu-light.png)

## Breadcrumbs and steps

![Breadcrumbs and steps](../images/gallery/breadcrumbs-and-steps-light.png)

Example: [`gallery/steps.rs`](../../crates/graphite-ui/src/gallery/steps.rs).

| Component | For | Module |
| --- | --- | --- |
| `Breadcrumb`, `BreadcrumbItem` | Kit's breadcrumb: links to each ancestor, then the current place; it fits the leading slot of a `PageBar`. | [`lib.rs`](../../crates/graphite-ui/src/lib.rs) (re-export) |
| `Stepper` | Numbered or icon wizard steps; those before the current one are done, and a click reports a step so the owner decides whether to jump. | [`choice.rs`](../../crates/graphite-ui/src/choice.rs) |

## Palette and pagination

![Palette and pagination](../images/gallery/palette-and-pagination-light.png)

Example: [`gallery/picks.rs`](../../crates/graphite-ui/src/gallery/picks.rs).

| Component | For | Module |
| --- | --- | --- |
| `CommandPalette`, `PaletteCommand` | A modal search over grouped commands with icons, keywords and shortcut hints; the chosen one runs after it closes. | [`command.rs`](../../crates/graphite-ui/src/command.rs) |
| `Pagination` | Kit's numbered or compact pager; the application shows the range it stands for. | [`lib.rs`](../../crates/graphite-ui/src/lib.rs) (re-export) |

The open palette: ![Command palette](../images/gallery/overlay-command-palette-light.png)

## Application chrome

![Application chrome](../images/gallery/application-chrome-light.png)

Examples: the gallery window itself, [`gallery/frame.rs`](../../crates/graphite-ui/src/gallery/frame.rs), and
[`gallery/chrome.rs`](../../crates/graphite-ui/src/gallery/chrome.rs). Wrap the window root in
`command_scope` so shortcuts, F10, Alt and Ctrl+F1 reach their handlers.

| Component | For | Module |
| --- | --- | --- |
| `Command`, `Commands`, `CommandState`, `RunCommand`, `command_scope`, `COMMAND_SCOPE` | Each command once: label, icon, shortcut, enabled and checked tests asked at render, fallback handler. A focused view can `provide` its own state. Every opener sends `RunCommand` to the view focused before it opened. Registrations, global or per window, last as long as their `Subscription`; handlers are not tied to a window unless registered with `register_in`. | [`commands.rs`](../../crates/graphite-ui/src/commands.rs) |
| `TitleBar` | Kit's client-drawn title bar (dragging, snapping, window controls) filled with an app icon, a `MenuBar`, a centred title and a trailing slot. | [`title_bar.rs`](../../crates/graphite-ui/src/title_bar.rs) |
| `MenuBar`, `FocusMenuBar` | Top-level `Menu`s: click to open, hover to switch, arrows to move, F10 or Alt to focus, Escape to close; also works as a strip. | [`title_bar.rs`](../../crates/graphite-ui/src/title_bar.rs) |
| `Ribbon`, `RibbonTab`, `RibbonGroup`, `ToggleRibbon` | Tabs of labelled groups: large, small, split, icon-toggle and menu buttons from the registry, small controls, launchers, contextual tabs; collapses with Ctrl+F1 or a double-click. | [`ribbon.rs`](../../crates/graphite-ui/src/ribbon.rs) |

An open menu-bar menu and the collapsed ribbon:

![Menu bar](../images/gallery/overlay-menu-bar-light.png)
![Collapsed ribbon](../images/gallery/overlay-ribbon-collapsed-light.png)
