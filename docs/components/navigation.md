# Navigation

Menus, toolbars, breadcrumbs, steps, the command palette, pagination and the
application chrome: command registry, title bar, menu bar and ribbon. Wiring:
[app chrome guide](../guides/app-chrome.md). Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src). `Tabs` is with the
[inputs](inputs.md); a sidebar of pages is a `Tree` with caption nodes, see
[data display](data-display.md).

## Menus and toolbars

![Menus and toolbars](../images/gallery/menus-and-toolbars-light.png)

Example: [`gallery/menus.rs`](../../crates/graphite-ui/src/gallery/menus.rs).

| Component | For | Module |
| --- | --- | --- |
| `Menu`, `MenuItem` | One description of a menu's entries: icons, shortcut hints, checks, headings, radio groups, submenus and danger entries. It serves all three openers below; `max_height` caps it and it scrolls. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `MenuButton` | A labelled or icon-only button that opens a `Menu` under itself; `fill` takes the container width, ellipsizes a long label to a tooltip and pins the caret to the right edge. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `SplitButton` | A default action joined to a chevron that opens the alternatives. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `context_menu`, `ContextMenu` | Wraps an element so that a right-click on it opens a `Menu`. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |
| `ShortcutSheet` | A cheat sheet of every registered command that has a shortcut, grouped by id prefix and following the keymap. | [`shortcuts.rs`](../../crates/graphite-ui/src/shortcuts.rs) |
| `ShortcutEditor`, `ShortcutEditorState`, `ShortcutsChanged` | Every command with its shortcuts: search, chord capture, a conflict warning that names the other command with Replace or Cancel, per-row reset and Reset all. | [`shortcut_editor.rs`](../../crates/graphite-ui/src/shortcut_editor.rs) |
| `HotkeyInput`, `HotkeyState`, `HotkeyChanged` | A field that records the next key combination, with a plus to add bindings and a cross to remove one; for a command it rebinds at once and shows what else uses the keys. | [`shortcuts.rs`](../../crates/graphite-ui/src/shortcuts.rs) |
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
| `Command`, `Commands`, `CommandState`, `RunCommand`, `command_scope`, `COMMAND_SCOPE`, `TEXT_INPUT` | Each command once: label, icon, shortcut, enabled and checked tests asked at render, fallback handler. A view that takes typed text sets `TEXT_INPUT` while it does, turning off shortcuts that type a character. A focused view can `provide` its own state. Every opener sends `RunCommand` to the view focused before it opened. Registrations, global or per window, last as long as their `Subscription`; handlers are not tied to a window unless registered with `register_in`. | [`commands.rs`](../../crates/graphite-ui/src/commands.rs) |
| `Keymap`, `KeymapIssue`, `KeyProfile`, `ProfileIssue`, `ProfileStore` | Shortcut overrides by command id under an active profile, saved as `id = keys` text and applied with `Commands::set_keymap` and `Commands::set_profile`; invalid and shared keys come back as issues. A `KeyProfile` is a named delta stored as `riffle-keys 1` text, parsed with whole-file limits and per-row reports; `ProfileStore` holds custom profiles by validated unique name. See the [shortcuts guide](../guides/keymap.md). | [`keymap.rs`](../../crates/graphite-ui/src/keymap.rs) |
| `TitleBar`, `Fold` | A 32 px client-drawn title bar: app icon, `MenuBar`, `leading`, `center` (title) and `trailing` slots, its own 46 px Windows controls (snap layouts, red close), a drag strip, an inactive look; `transparent(true)` leaves the strip unpainted so the caller's window material shows through, border kept; `Fold::of(window)` says what folds at 1100, 900, 800 and 720 px. | [`title_bar.rs`](../../crates/graphite-ui/src/title_bar.rs) |
| `AppMenuButton` | The title bar's app-icon button: opens one `Menu` built from the registry (`Menu::command`); Alt+F (`OpenAppMenu`) opens it from anywhere in a `command_scope`; on macOS `AppMenuButton::use_native_menu` hands the menu to the system bar and hides the button. | [`title_bar/app_menu.rs`](../../crates/graphite-ui/src/title_bar/app_menu.rs) |
| `QuickAccess` | The title bar's quick-access toolbar, an entity holding command ids: 28 px icon buttons, a customise menu (every command with an icon, Reset), right-click Remove and Move, Alt+Left/Right and Delete on a focused button; `Ribbon::quick_access` adds "Add to quick access" to the ribbon's context menu; `on_change` reports the ids to persist, `set` applies stored ones; folds into its menu under 900 px (`Fold`). | [`title_bar/quick_access.rs`](../../crates/graphite-ui/src/title_bar/quick_access.rs) |
| `CommandBox` | The title bar's search face: a 240 px field with the shortcut hint, or a 28 px icon button under 1100 px (`Fold`), that opens the `CommandPalette` its builder makes (`CommandPalette::open_below` puts it under the button). It holds no search of its own; bind the shortcut as a command. | [`title_bar/command_box.rs`](../../crates/graphite-ui/src/title_bar/command_box.rs) |
| `KeyTips` | The title bar's key tips: Alt or F10 badges F on the app menu, 1 to 9 on quick access, a letter per ribbon tab (from its label, or `RibbonTab::key_tip`) and Q on the command box; a tab's letter badges its commands (`Command::key_tip`, two letters where needed). Esc steps back, a click, focus loss or another key closes. Badges are drawn by the targets in the deferred layer, cost nothing while hidden and have no accessible role. | [`title_bar/key_tips.rs`](../../crates/graphite-ui/src/title_bar/key_tips.rs) |
| `MenuBar`, `FocusMenuBar` | Top-level `Menu`s: click to open, hover to switch, arrows to move, F10 or Alt to focus, Escape to close; also works as a strip. | [`title_bar.rs`](../../crates/graphite-ui/src/title_bar.rs) |
| `UndoStack`, `Edit`, `UndoEvent` | An undo stack that only orders and calls the application's closures: push labelled edits, merge by key, group a transaction, cap the depth, mark the saved position. `UndoStack::commands` gives `edit.undo` and `edit.redo` with labels such as "Undo Move"; one stack per document or app-wide. See the [undo guide](../guides/undo.md). | [`undo.rs`](../../crates/graphite-ui/src/undo.rs) |
| `HistoryList` | The stack's steps under a "Start" row, the position selected and redo steps marked; a click undoes or redoes up to it. | [`history.rs`](../../crates/graphite-ui/src/history.rs) |
| `Ribbon`, `RibbonTab`, `RibbonGroup`, `RibbonRows`, `RibbonRow`, `RibbonTabStrip`, `Focus`, `ToggleRibbon` | Tabs of labelled groups: large, large split, small, split (with a swatch bar), icon-toggle and menu buttons from the registry, rows of small items (a `check` row item ticked while its command is checked), small controls, launchers, conditional groups, a trailing element, one pinned group at the left of every tab that never collapses, contextual tabs with a glyph and tint, groups that collapse to icons then a dropdown as it narrows; collapses with Ctrl+F1 or a double-click. | [`ribbon.rs`](../../crates/graphite-ui/src/ribbon.rs) |

An open menu-bar menu, the app menu on the title bar icon, key tips on the title bar and on a tab, and the collapsed ribbon:

![Menu bar](../images/gallery/overlay-menu-bar-light.png)
![App menu](../images/gallery/overlay-app-menu-light.png)
![Key tips](../images/gallery/overlay-key-tips-light.png)
![Key tips on a tab](../images/gallery/overlay-key-tips-ribbon-light.png)
![Collapsed ribbon](../images/gallery/overlay-ribbon-collapsed-light.png)

## Application shell

![Dock and documents](../images/gallery/dock-and-documents-light.png)

Wiring: [app shell guide](../guides/app-shell.md). Example:
[`gallery/docks.rs`](../../crates/graphite-ui/src/gallery/docks.rs). Wraps Kit's dock; panels,
tabs and layouts are Kit's, the look is Graphite's.

| Component | For | Module |
| --- | --- | --- |
| `Shell`, `ShellEvent`, `DockPlacement` | Left, right and bottom panels around tabbed documents, in one entity. `active_document` is the one on show where focus is, and `ShellEvent::ActiveDocumentChanged` reports another. Tabs close (an unsaved one asks through `ShellEvent::CloseRequested`), reorder by dragging, show a dirty marker and overflow into a menu. Its commands (`view.next_region`, `window.close_document`, panel toggles) go to the registry. | [`shell/mod.rs`](../../crates/graphite-ui/src/shell/mod.rs) |
| `DocumentTarget`, `Slot` | Where a document tab dragged out of its window was let go, from `ShellEvent::DocumentDropped`: another window's shell and the slot in its strip (pass both to `Shell::insert_document`), or a point on the screen for a new window. | [`shell/tear.rs`](../../crates/graphite-ui/src/shell/tear.rs) |
| `ShellPanel`, `RailPanel`, `TabMenu` | One titled view in the dock: a document or a pinned panel, with a key that names it in saved layouts; a pinned one also takes a rail icon, a shortcut hint and a count badge. `TabMenu` builds a tab's context menu, set with `ShellPanel::set_tab_menu`. | [`shell/panel.rs`](../../crates/graphite-ui/src/shell/panel.rs) |
| `DockTabs` | How a dock picks its panels: tabs, or one icon each on a rail that stays when the dock collapses, with drag to move and a context menu. `Hidden` draws no rail and no tab strip and shows no panel, as in full screen. Moves report `ShellEvent::PanelMoved`; `Shell::reset_layout` restores the first layout. See the [panels guide](../guides/panels.md). | [`shell/rail.rs`](../../crates/graphite-ui/src/shell/rail.rs) |
| `AppState`, `WindowState` | One serialisable value: window bounds, maximised flag, display and dock layout. The application stores the JSON; a missing display opens centred on the primary one. | [`shell/state.rs`](../../crates/graphite-ui/src/shell/state.rs) |
| `Region` | A part of the window F6 and Shift+F6 move focus to, in order: title bar (`Region::TITLE_BAR`), ribbon, panels, documents, or your own. | [`shell/regions.rs`](../../crates/graphite-ui/src/shell/regions.rs) |

## Backstage

![Backstage](../images/gallery/backstage-light.png)

Example: [`gallery/backstage.rs`](../../crates/graphite-ui/src/gallery/backstage.rs). The host opens it with `BackstageState::open` in place of the window body below the title bar and hides it from `on_close`.

| Component | For | Module |
| --- | --- | --- |
| `Backstage`, `BackstageItem`, `BackstageState`, `backstage_state` | A full-window page below the title bar: a Back item, items, separators and a footer group in a left rail, the caller's page beside it. Up, Down, Home and End move the selection among enabled items and a click selects one; Escape anywhere (unless a dialog is open) and Back close it, focus returns to whatever held it at open, then `on_close` runs. The state owns selection and focus only. | [`backstage.rs`](../../crates/graphite-ui/src/backstage.rs) |
