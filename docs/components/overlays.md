# Overlays

Dialogs, message boxes, wizards, tool windows, sheets, popovers and toasts,
plus the code editor the gallery shows on the same page. Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src). Menus and the command
palette are under [navigation](navigation.md).

## Which one

| Need | Use |
| --- | --- |
| A task that must finish or be cancelled before anything else | `Dialog` |
| A yes or no before an action runs | `confirm` (`Confirm`) |
| A note, or one typed value, before going on | `alert`, `prompt` |
| A task in ordered steps, each checked before the next | `open_wizard` |
| A floating panel that leaves the app usable | `open_tool_window` |
| Details or settings of the selected thing, page still visible | `Sheet` |
| A few controls or a note attached to one button | `popover` |
| Report that something happened; nothing to decide | `notify` |
| A notice with a title, actions or progress | `Toast`, `toast_job` |
| A message that belongs to a place on the page | `Banner`, see [feedback](feedback.md) |

## Dialogs and toasts

![Dialogs and toasts](../images/gallery/dialogs-and-toasts-light.png)

Example: [`gallery/overlays.rs`](../../crates/graphite-ui/src/gallery/overlays.rs).

| Component | For | Module |
| --- | --- | --- |
| `Dialog`, `DialogView`, `DialogSize`, `open_dialog` | A titled modal: optional subtitle and tabs, a scrolling body, a footer of status and actions. A view implements `DialogView` and may veto closing. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `DialogEntrance`, `ButtonOrder` | How a dialog enters (fade and settle by default) and where ready-made dialogs put the primary button (last, as Kit does). | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `MessageBox`, `MessageResult`, `MessageView`, `alert`, `confirm`, `prompt` | Ready-made boxes reporting a result to a callback or a future: validation, "Don't ask again", type-to-confirm, and a busy state while a `Job` runs. | [`overlay/message.rs`](../../crates/graphite-ui/src/overlay/message.rs) |
| `Wizard`, `WizardView`, `open_wizard` | A modal on `Stepper` with Back, Next and Finish and a check per step. | [`overlay/message.rs`](../../crates/graphite-ui/src/overlay/message.rs) |
| `ToolWindow`, `ToolWindowLayer`, `open_tool_window`, `close_tool_window` | A non-modal panel that drags by its title, may resize, and reports its bounds. | [`overlay/tool_window.rs`](../../crates/graphite-ui/src/overlay/tool_window.rs) |
| `notify`, `Toast`, `dismiss_toast`, `toast_job`, `Job` | Toasts on a root layer, bottom right by default: timed by tone, paused by hover, focus or an inactive window; keyed updates, progress, up to two actions, a "+N more" stack. | [`overlay/toast.rs`](../../crates/graphite-ui/src/overlay/toast.rs) |
| `ToastSettings`, `ToastPlacement`, `ToastLayer`, `ToastRecord`, `toast_layer`, `notification_button`, `open_notification_center` | Placement, timeouts and insets; the history of dismissed toasts and its unread count. | [`overlay/toast.rs`](../../crates/graphite-ui/src/overlay/toast.rs) |
| `code_editor`, `code_editor_state` | A monospaced, line-numbered editor on Kit's `EditorState`; the state takes an optional `InputHighlighter`, see [theming](../THEMING.md). | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |

A medium `Dialog` and one with a nested danger box; a `prompt`, a
type-to-confirm box and a wizard; a toast, a notice with two actions and a
folded stack; a tool window and the notification centre:

![Dialog](../images/gallery/overlay-dialog-light.png)
![Nested dialogs](../images/gallery/overlay-dialog-nested-light.png)
![Prompt](../images/gallery/overlay-message-prompt-light.png)
![Type to confirm](../images/gallery/overlay-message-danger-light.png)
![Wizard](../images/gallery/overlay-wizard-light.png)
![Toast](../images/gallery/overlay-toast-light.png)
![Notice](../images/gallery/overlay-notice-light.png)
![Toast stack](../images/gallery/overlay-toast-stack-light.png)
![Tool window](../images/gallery/overlay-tool-window-light.png)
![Notification centre](../images/gallery/overlay-notification-center-light.png)

## Popovers and sheets

![Popovers and sheets](../images/gallery/popovers-and-sheets-light.png)

Example: [`gallery/surfaces.rs`](../../crates/graphite-ui/src/gallery/surfaces.rs).

| Component | For | Module |
| --- | --- | --- |
| `popover` | A floating surface under its trigger, which stays selected while it is open. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `Confirm` | `MessageBox` under its older name: a tone icon, a message and two labelled buttons; a danger tone makes the confirming button a danger button. | [`overlay/message.rs`](../../crates/graphite-ui/src/overlay/message.rs) |
| `Sheet`, `open_sheet`, `close_sheet` | A drawer on the trailing edge: title, scrolling body, footer actions. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |

An open `popover`, a danger `Confirm` and a `Sheet`:

![Popover](../images/gallery/overlay-popover-light.png)
![Confirm](../images/gallery/overlay-confirm-light.png)
![Sheet](../images/gallery/overlay-sheet-light.png)
