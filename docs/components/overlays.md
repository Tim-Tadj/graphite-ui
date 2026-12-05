# Overlays

Dialogs, confirmations, sheets, popovers and toasts, plus the code editor the
gallery shows on the same page. Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src). Menus and the command
palette are under [navigation](navigation.md).

## Which one

| Need | Use |
| --- | --- |
| A task that must finish or be cancelled before anything else | `Dialog` |
| A yes or no before an action runs | `Confirm` |
| Details or settings of the selected thing, page still visible | `Sheet` |
| A few controls or a note attached to one button | `popover` |
| Report that something happened; nothing to decide | `notify` |
| A notice with a title or an action that stays until handled | `Toast` |
| A message that belongs to a place on the page | `Banner`, see [feedback](feedback.md) |

## Dialogs and toasts

![Dialogs and toasts](../images/gallery/dialogs-and-toasts-light.png)

Example: [`gallery/overlays.rs`](../../crates/graphite-ui/src/gallery/overlays.rs).

| Component | For | Module |
| --- | --- | --- |
| `Dialog`, `DialogView`, `DialogSize`, `open_dialog` | A titled modal: optional subtitle and tabs, a scrolling body, a footer of status and actions. A view implements `DialogView` and may veto closing. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `notify` | A transient toast with a tone icon in the window corner. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `Toast`, `dismiss_toast` | The one application notice: a title, a message and an optional action; a newer one replaces it, and a persistent one stays until dismissed. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `code_editor`, `code_editor_state` | A monospaced, line-numbered editor on Kit's `EditorState`; the state takes an optional `InputHighlighter`, see [theming](../THEMING.md). | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |

A medium `Dialog`, a `notify` toast and a persistent `Toast`:

![Dialog](../images/gallery/overlay-dialog-light.png)
![Toast](../images/gallery/overlay-toast-light.png)
![Notice](../images/gallery/overlay-notice-light.png)

## Popovers and sheets

![Popovers and sheets](../images/gallery/popovers-and-sheets-light.png)

Example: [`gallery/surfaces.rs`](../../crates/graphite-ui/src/gallery/surfaces.rs).

| Component | For | Module |
| --- | --- | --- |
| `popover` | A floating surface under its trigger, which stays selected while it is open. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `Confirm` | A small modal with a tone icon, a message and two labelled buttons; a danger tone makes the confirming button a danger button. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `Sheet`, `open_sheet`, `close_sheet` | A drawer on the trailing edge: title, scrolling body, footer actions. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |

An open `popover`, a danger `Confirm` and a `Sheet`:

![Popover](../images/gallery/overlay-popover-light.png)
![Confirm](../images/gallery/overlay-confirm-light.png)
![Sheet](../images/gallery/overlay-sheet-light.png)
