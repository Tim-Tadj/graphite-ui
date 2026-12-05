# Navigation

Menus, toolbars, breadcrumbs, steps, the command palette and pagination.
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
