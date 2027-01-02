# Overlays

Surfaces that sit above the page: modal dialogs, message boxes, wizards,
floating tool windows, side sheets, popovers and toasts. They all open from a
`&mut Window` and `&mut App`, so call them from a click handler or a command.
Menus and the palette are in [app chrome](app-chrome.md). Examples:
[`gallery/overlays.rs`](../../crates/graphite-ui/src/gallery/overlays.rs) and
[`gallery/surfaces.rs`](../../crates/graphite-ui/src/gallery/surfaces.rs).

| Need | Use |
| --- | --- |
| A task that must finish or be cancelled before anything else | `Dialog` |
| Yes or no before an action runs | `confirm` |
| A note, or one typed value, before going on | `alert`, `prompt` |
| A task in ordered steps, each checked before the next | `open_wizard` |
| A floating panel that leaves the app usable | `open_tool_window` |
| Details or settings of the selection, page still visible | `Sheet` |
| A few controls or a note on one button | `popover` |
| Something happened; nothing to decide | `notify` |
| A notice with a title, actions or progress | `Toast`, `toast_job` |
| A job with progress, cancel and retry, in the status bar | `TaskSpec`, `task_status` |
| A message that belongs to a place on the page | `Banner`, see [feedback-layout](feedback-layout.md) |

## Dialogs

Implement `DialogView` on a view entity; `dialog` runs on every frame the
dialog is open and returns a `Dialog`: title, optional subtitle and tabs, body
children, footer status and the `action` buttons (the primary one last).
Sizes are `DialogSize::Sm`, `Md`, `Lg` and `Full`. Override `should_close` to
veto Escape, backdrop and close button, for example with unsaved changes.

```rust
impl DialogView for Rename {
    fn dialog(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let me = cx.entity_id();
        Dialog::new("Rename layer").size(DialogSize::Sm)
            .child(FormRow::new("Name").child(text_field(&self.name)))
            .action(Button::new("cancel", "Cancel").on_click(move |_, w, cx| close_dialog(me, w, cx)))
            .action(Button::new("ok", "Rename").primary())
    }
}
open_dialog(cx.new(|cx| Rename::new(window, cx)), |_, _| {}, window, cx);
```

The last closure runs when the person dismissed the dialog; `close_dialog` calls
nobody, and under another dialog closes with that one. Escape closes the newest.

## Message boxes

`alert`, `confirm` and `prompt` return a `MessageBox` builder; `.open` shows it.
Set a `tone` (danger makes the confirm button a danger button and Enter take the
safe way out), button labels, `dont_ask_again`, `require_text` for type-to-confirm,
and for a prompt `initial`, `placeholder` and `validate`. The result is a
`MessageResult { confirmed, text, dont_ask }`, from a callback or a future.

```rust
confirm("Delete sheet set?", "Its 48 sheets are removed.")
    .tone(Tone::Danger).require_text("Riverside").confirm_label("Delete")
    .on_result(|result, window, cx| if result.confirmed { delete(window, cx) })
    .open(window, cx);
// or: let answer = prompt("Name", "").result(window, cx); then answer.await in a spawned task
```

`.run(|result, window, cx| job)` makes confirming start a `Job`: the box shows
busy, closes on success and shows the error inline on failure.

## Wizards

Implement `WizardView` on an entity: `title`, `steps` (names), `step(index)`
(the content), an optional `validate(index)` that blocks Next and Finish with an
error, and `finish`. `open_wizard(entity, window, cx)` opens it with Back, Next
and Finish; earlier steps can be revisited from the stepper.

## Tool windows and sheets

`open_tool_window(id, bounds, build, window, cx)` shows a non-modal panel that
drags by its title; opening an open id raises it. `build` returns a `ToolWindow`
(`resizable`, `on_change` with the new bounds to persist, `on_close`, children).
`close_tool_window(id, ..)` closes it. A `Sheet` is a drawer on the trailing
edge, shown with `open_sheet(|window, cx| Sheet::new("Details")..., window, cx)`
and closed with `close_sheet`. `popover(id, trigger)` is a floating surface
under a button; give it a width and children.

## Toasts

`notify(tone, message, window, cx)` is the short form. A `Toast::new(tone,
title, message)` adds `key` (a toast with the same key replaces the old one),
`action` (up to two buttons), `progress` or `busy`, `duration` (`None` keeps it until
dismissed) and `on_close`; `Toast::undo` offers an undo. Neutral, info and
success toasts time out after 5 s, warnings after 10 s, danger toasts never;
hover, focus and an inactive window pause the timer. For work that takes a while:

```rust
toast_job("audit", "Auditing drawings", job, |n| format!("{n} checked").into(), window, cx);
```

`toast_job` shows a spinner under the key, then a success or danger toast.
`dismiss_toast(key, ..)` removes one early. A closing toast gives back the focus;
if its place is gone, the window's `on_focus_lost` listener picks the next one.

## Notification centre

Dismissed toasts are kept as `ToastRecord`s in the window's `ToastLayer`.
`open_notification_center` shows them in a sheet and marks them read;
`notification_button(window, cx)` is a bell with the unread count to put in a
title bar or status bar. Placement, limits and timeouts are one `ToastSettings`
value: set the `placement` (`ToastPlacement`), `max_visible`, insets, `short`
and `long` durations, then call `.set(cx)`.

## Tasks

```rust
TaskSpec::new("export", "Exporting sheets").cancellable(true).run(
    |progress, _, cx| cx.spawn(async move |_| { progress.set(0.4); Ok(10) }),
    |n| format!("{n} sheets exported").into(), window, cx);
```

A `TaskSpec` job joins the app-wide list on your executor, with start and finish toasts, Retry
on failure and a history entry. `task_status(cx)` in a status bar shows the count, progress and
a popover of jobs. `TaskSettings` governs the OS notification when a job ends unfocused.
