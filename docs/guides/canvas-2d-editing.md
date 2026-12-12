# Editing on the 2D canvas

How people select, move, reshape and label items on a
[2D canvas](canvas-2d.md), and how your application takes the result. The
canvas never owns your data: gestures change layers that take transactions,
or are reported for you to apply. Catalogue: [2D canvas](../components/canvas-2d.md).

| Need | Use |
| --- | --- |
| Shortcuts, menus and toolbars that know what is enabled | `commands(preset)` with `Commands::register` |
| Undo and redo of gestures | `CanvasView::with_history` and an `UndoStack` |
| Only report edits, apply them yourself | `CanvasOptions::apply_edits(false)` and `CanvasEvent::EditRequested` |
| Corners, vertices or ports a drag reshapes | `Item::handles` and `Item::with_handle` |
| A minimum size, a fixed aspect, a port kept on its edge | `Item::constrain` |
| Text people edit in place | `Item::editable_text`, `CanvasEvent::TextEdited` |
| Your own selection look | implement `Decorations`; `CanvasView::set_decorations` |
| Locked or hidden items, groups selected whole | implement `ItemFilter`; `CanvasView::set_item_filter` |
| Your own item shape for boxes and lassos | `Item::cover` with `RegionCx::cover` |
| Your own pointer behaviour | implement `Tool<Space2d>`; `tools_mut` |
| A hand over a link, an I-beam over text | `CanvasEvent::Pointer` and `CanvasView::set_cursor` |

## Selecting

Input goes to the `ToolStack` first, then to the preset's bindings and the
`PanZoom2d` controller. `SelectTool`, the default, selects by click and by
Ctrl and Shift click. One selected item shows its own handles.

![A node selected, with its eight handles](../images/canvas-select-light.png)

A box on empty space selects several: dragged rightwards it is solid and
takes what is inside, leftwards it is dashed and takes what it touches, by
what items draw (stroke included), not their bounds. `SelectTool::lasso(Modifiers::ALT)`
draws a freehand lasso by the same rule, and `preview(true)` tints live
what a release would select (`CanvasState::preview`, `CanvasEvent::PreviewChanged`).
Each preset chooses its containment; `map` and `plot` box-select with Ctrl.
Middle and Space drags pan over every tool; `PanTool::click_through(true)`
reports `CanvasEvent::Clicked` so links follow in Pan.

![A box dragged rightwards over two nodes](../images/canvas-box-light.png)

![A lasso dragged leftwards, what it touches tinted](../images/canvas-lasso-light.png)

## Moving, reshaping and snapping

A drag lifts its items out of the tiles and draws them natively until it
commits, so nothing flashes. Dragging a handle reshapes one item; the box of
a multi-selection resizes them all. Alt-drag and Ctrl+D duplicate.

![A node and its label being moved](../images/canvas-move-light.png)

![A corner handle being dragged](../images/canvas-reshape-light.png)

Snapping resolves the providers of `snapping_mut` per axis and draws a guide
to what it snapped to: the grid, edges and centres, equal spacing, angles
and `Item::snap_points`. Holding Ctrl suspends it and F9 toggles it by
default.

![A moved node snapping level with its neighbour](../images/canvas-snap-light.png)

## Commands and history

Register `commands` for the preset's shortcuts; the focused canvas answers
them and says which are enabled and checked. Moves, handle drags, resizes
and nudges are applied to layers that take transactions (`ItemLayer` does)
and pushed to the `UndoStack`, one step per gesture. Duplicates and deletes
are always left to you:

```rust
let canvas = cx.new(|cx| CanvasView::new(cx).with_preset(presets::cad()).with_history(history));
Commands::register(commands(canvas.read(cx).preset()), cx).detach();
cx.subscribe(&canvas, |this, _, event: &CanvasEvent, cx| match event {
    CanvasEvent::EditRequested(edit) => this.duplicate_or_delete(edit, cx),
    CanvasEvent::ContextMenu { pick, position } => this.menu(*pick, *position, cx),
    _ => {}
}).detach();
```

Escape (`view.cancel`) ends a drag, then closes a text editor, then pops a
pushed tool, then clears the selection.

## Editing text in place

A double click, Enter or F2 in the `default` and `design` presets opens an
editor over the item's text (`cad` keeps Enter to activate). The editor is a
Kit input at the label's size on screen; it follows pan and zoom, and a
turned label is edited level. Enter or a click away commits, Escape cancels.
Text still empty, as of a box just placed, is typed at its anchor and size.
`Label` is editable as it is; your own items name their text:

```rust
impl Item for Tag {
    fn editable_text(&self, part: Part) -> Option<EditableText> {
        (part == TITLE).then(|| EditableText::new(part, self.title.clone(), self.at, self.style.clone()))
    }
    // bounds, paint and hit as usual; paint draws the title at `at` with `style`.
}
```

The canvas does not change the item. Apply the new text yourself:

```rust
CanvasEvent::TextEdited { item, part, text } => canvas.update(cx, |canvas, cx| {
    canvas.update_layer::<ItemLayer, _>(item.0, cx, |layer| layer.insert(item.1, retitle(item, *part, text)));
}),
```

![A label being edited in place](../images/canvas-edit-light.png)

`edit_text`, `commit_text_edit` and `cancel_text_edit` drive the editor from
code; `text_edit_changed` says whether the open editor's text differs from the
text it opened with. `CanvasView::input` plays pointer and key input for scripted tours.

## Pointer and cursor

Every press, move and release is also reported as `CanvasEvent::Pointer`
with its world point, before a tool acts; `SheetLayer::sheet_at` turns that
point into a sheet and a point on it. `set_cursor` shows
`HandleCursor::Hand` or `Text` wherever no tool or handle sets a pointer;
`cursor` returns the one shown.
