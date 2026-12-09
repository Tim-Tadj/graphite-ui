# Undo and history

An `UndoStack` orders the changes an application has made and calls the
closures it gave for undoing and redoing them. The application owns the data
and makes every change itself; the stack never sees it. The gallery's
"Application chrome" page is built this way, in
[`gallery/chrome.rs`](../../crates/graphite-ui/src/gallery/chrome.rs).

| Need | Use |
| --- | --- |
| One change with its way back and forward | `Edit` |
| The steps, the position among them and the saved mark | `UndoStack`, an entity |
| Ctrl+Z, Ctrl+Y, Ctrl+Shift+Z (Cmd on macOS) and "Undo Move" in every menu, ribbon and palette | `UndoStack::commands` with [`Commands`](app-chrome.md) |
| The steps as a list that jumps when clicked | `HistoryList` |
| Know when to react, such as a dirty marker | `UndoEvent` |

```mermaid
flowchart LR
    app[Application] -->|push Edit| stack[UndoStack]
    cmds[edit.undo, edit.redo] --> stack
    list[HistoryList] -->|jump| stack
    stack -->|calls undo or redo closures| app
```

Kit's `UndoHistory` is not wrapped: it keeps unlabelled items and cannot list
steps, jump to one, merge by key or remember a saved position.

## 1. Push edits

Make the change, then push how to reverse it. A later push drops the redo
steps. `merge_key` folds consecutive edits with one key into a single step,
which is how typing becomes one "Type text" and not one per character.

```rust
let history = cx.new(|_| UndoStack::new().limit(200));
doc.update(cx, |doc, _| doc.x += 10);
history.update(cx, |history, cx| {
    let (back, forward) = (doc.clone(), doc.clone());
    history.push(Edit::new("Move",
        move |_, cx| back.update(cx, |doc, _| doc.x -= 10),
        move |_, cx| forward.update(cx, |doc, _| doc.x += 10)), cx);
});
```

`history.transaction("Move all", cx, |history, cx| { .. })` makes every edit
pushed inside one step. The limit drops the oldest steps (100 by default).

## 2. Bind the commands

`UndoStack::commands` returns `edit.undo` (Ctrl+Z) and `edit.redo` (Ctrl+Y and Ctrl+Shift+Z; Cmd+Z and Cmd+Shift+Z on macOS).
Their labels read "Undo Move" and "Redo Move", they are disabled with nothing
to do, and users can [rebind](keymap.md) them. The closure names the stack they
act on, so one registration serves an app-wide stack or, for a stack per
document, the stack of the document in front (`None` disables them).

```rust
let stack = history.clone();
let _undo = Commands::register_in(window, UndoStack::commands(move |_, _| Some(stack.clone())), cx);
```

List the ids in a menu, ribbon, toolbar or palette like any command. Undo and
redo from code with `UndoStack::undo(&history, window, cx)`, `redo` or
`jump(&history, position, window, cx)`.

## 3. Saved and dirty

`mark_clean` records the current position as saved, usually in the save
command's handler; `is_dirty` is true wherever the position differs. Undoing
back to the saved position is clean again; once the saved position can no
longer be reached (new edits after undoing past it, or the limit dropped it)
the document stays dirty until the next save. A step is never merged into the
saved one. Show it with `ShellPanel::set_dirty` from a subscription:

```rust
cx.subscribe(&history, |_, history, _: &UndoEvent, cx| {
    panel.update(cx, |panel, cx| panel.set_dirty(history.read(cx).is_dirty(), cx));
}).detach();
```

`clear` forgets every step and marks the empty stack saved, for a document
just opened.

## 4. History panel

`HistoryList::new("history", &history)` lists "Start" and then every step,
oldest first. The current position is selected and the steps redo would apply
are marked; clicking a row undoes or redoes up to it.
