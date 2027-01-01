# Overlays

Dialogs, message boxes, wizards, tool windows, sheets, popovers and toasts,
plus the code editor the gallery shows on the same page. Which to pick and how
to open them: [overlays guide](../guides/overlays.md). Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src). Menus and the command
palette are under [navigation](navigation.md).

## Dialogs and toasts

![Dialogs and toasts](../images/gallery/dialogs-and-toasts-light.png)

Example: [`gallery/overlays.rs`](../../crates/graphite-ui/src/gallery/overlays.rs).

| Component | For | Module |
| --- | --- | --- |
| `Dialog`, `DialogView`, `DialogSize`, `open_dialog`, `close_dialog` | A titled modal: optional subtitle and tabs, a scrolling body, a footer of status and actions. A view implements `DialogView` and may veto closing. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `DialogEntrance`, `ButtonOrder` | How a dialog enters (fade and settle by default) and where ready-made dialogs put the primary button (last, as Kit does). | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `MessageBox`, `MessageResult`, `MessageView`, `alert`, `confirm`, `prompt` | Ready-made boxes reporting a result to a callback or a future: validation, "Don't ask again", type-to-confirm, and a busy state while a `Job` runs. | [`overlay/message.rs`](../../crates/graphite-ui/src/overlay/message.rs) |
| `Wizard`, `WizardView`, `open_wizard` | A modal on `Stepper` with Back, Next and Finish and a check per step. | [`overlay/message.rs`](../../crates/graphite-ui/src/overlay/message.rs) |
| `ToolWindow`, `ToolWindowLayer`, `open_tool_window`, `close_tool_window` | A non-modal panel that drags by its title, may resize, and reports its bounds. | [`overlay/tool_window.rs`](../../crates/graphite-ui/src/overlay/tool_window.rs) |
| `notify`, `Toast`, `dismiss_toast`, `Job` | Toasts on a root layer, bottom right by default: timed by tone, paused by hover, focus or an inactive window; keyed updates, progress, up to two actions, a "+N more" stack. | [`overlay/toast.rs`](../../crates/graphite-ui/src/overlay/toast.rs) |
| `ToastSettings`, `ToastPlacement`, `ToastLayer`, `ToastRecord`, `toast_layer`, `notification_button`, `open_notification_center` | Placement, timeouts and insets; the history of dismissed toasts and its unread count. | [`overlay/toast.rs`](../../crates/graphite-ui/src/overlay/toast.rs) |
| `TaskSpec`, `TaskProgress`, `TaskCentre`, `TaskId`, `TaskInfo`, `TaskState`, `TaskSettings`, `task_centre`, `cancel_task`, `retry_task`, `toast_job` | One app-wide job list on the app's executors: determinate or open progress, cancel, failure with retry, toasts for start and finish, history entries, an OS notification when the window is inactive and an optional busy cursor (GPUI's "not allowed", as it has no wait cursor). Overall progress never moves back when a job starts. `toast_job` is its one-shot form. | [`overlay/tasks.rs`](../../crates/graphite-ui/src/overlay/tasks.rs) |
| `TaskStatus`, `TaskList`, `task_status` | A status bar item with the running count and overall progress that opens the list of jobs in a popover. | [`overlay/tasks.rs`](../../crates/graphite-ui/src/overlay/tasks.rs) |
| `code_editor`, `code_editor_state` | A monospaced, line-numbered editor on Kit's `EditorState`; the state takes an optional `InputHighlighter`, see the [theming guide](../guides/theming.md). | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |

A medium `Dialog` and one with a nested danger box; a `prompt`, a
type-to-confirm box and a wizard; a toast, a notice with two actions and a
folded stack; a tool window, the notification centre and the task popover:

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
![Task popover](../images/gallery/overlay-tasks-light.png)

## Popovers and sheets

![Popovers and sheets](../images/gallery/popovers-and-sheets-light.png)

Example: [`gallery/surfaces.rs`](../../crates/graphite-ui/src/gallery/surfaces.rs).

| Component | For | Module |
| --- | --- | --- |
| `popover` | A floating surface under its trigger, which stays selected while it is open. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |
| `Sheet`, `open_sheet`, `close_sheet` | A drawer on the trailing edge: title, scrolling body, footer actions. | [`overlay.rs`](../../crates/graphite-ui/src/overlay.rs) |

An open `popover`, a danger `confirm` box and a `Sheet`:

![Popover](../images/gallery/overlay-popover-light.png)
![Danger confirm](../images/gallery/overlay-confirm-light.png)
![Sheet](../images/gallery/overlay-sheet-light.png)
