# Data display

Lists, tables, trees, facts, stat tiles, charts and placeholders. Lists,
tables and trees share one row language and one `Selection`: a click selects,
Ctrl toggles, Shift extends, the keyboard moves a cursor, and the selected row
takes a fill and an accent bar. Never add a checkbox column to select; a
`Check` is for data that is itself a set of ticks. Examples: [`gallery/lists.rs`](../../crates/graphite-ui/src/gallery/lists.rs),
[`tables.rs`](../../crates/graphite-ui/src/gallery/tables.rs) and
[`trees.rs`](../../crates/graphite-ui/src/gallery/trees.rs).

| Need | Use |
| --- | --- |
| Rows with one main text, optional meta and actions | `List` of `ListRow` |
| Rows compared across columns; sorting, resizing, cell editing | `Table` |
| Nested rows; nested with columns | `Tree`; `Tree` with `columns` |
| Pick rows with Ctrl or Shift click | `Selection`; `Tree::multi_select` |
| Copy the selected rows | Ctrl+C or `edit.copy`; `List::copy_text`, see [platform](platform.md) |
| Tick a subset of a hierarchy; edit properties | `Tree::checkable`; `Tree::inspector` |
| A few groups that open and close | `Accordion`, or one `Section` |
| Label and value facts; a headline number; a series | `KeyValue`; `Stat`; `chart` |
| Still loading; nothing to show | `skeleton`; `EmptyState` |

## Lists

A `List` holds `ListRow`s: a primary text with optional `secondary`, `icon`,
`tag`, `meta`, trailing `action`s, `list_section` captions and drag to reorder.
The application owns the selection as a `Selection<K>` (`RowSelection`
for indexes) and passes `selected` and `focused` to each row.

```rust
let rows = items.iter().enumerate().map(|(i, item)| {
    ListRow::new(("item", i), item.name.clone())
        .selected(self.selection.contains(i))
        .on_click(cx.listener(move |this, event, _, cx| {
            this.selection.click(i, event, &present, cx); cx.notify();
        }))
});
List::new("items").focus(&self.focus).on_key(keys).children(rows)
```

In `on_key`, `selection.key_down(event, &visible, cx)` handles Up, Down, Home,
End, Space, Ctrl+A and Escape. `List::uniform(id, count, &scroll, render)`
virtualises; `scroll_area` scrolls other content.

## Tables

A `Table<K>` shows the application's rows under a sticky header and
virtualises them. The `TableState<K>` entity holds selection, sort, widths and
the cell being edited, and reports each change as a `TableEvent`; the
application sorts and stores the data.

```rust
let state = cx.new(|cx| TableState::<usize>::new(window, cx));
cx.subscribe(&state, |this, _, event: &TableEvent<usize>, cx| match event {
    TableEvent::Sort(sort) => this.sort_by(sort),
    TableEvent::Commit { row, column, value } => this.set(*row, column, value),
    _ => {}
}).detach();
// in render:
Table::new("sheets", &self.state)
    .columns([Column::new("title", "Title").flex().sortable().text(), Column::new("size", "Size").width(80.).numeric()])
    .rows(order.clone(), |range, _, _| range.map(|i| TableRow::new().cell(title(i)).cell(size(i))).collect())
```

`order` is the keys in display order. Editors per column: `text`, `number`,
`path`, `choice(options)`, `checkbox`, `switch`, each with `validate`; a cell
starts editing on click, Enter, F2 or a typed character. Other events:
`Browse`, `SelectionChanged`, `Activated`. `striped()`, `grid()` and
`empty(element)` change the look; `state.scroll_to(key)` shows a row. Pictures: [`ThumbnailGrid`](media.md).

## Trees

Describe nodes with `TreeItem::new(key, label)` (`child`, `icon`, `meta`,
`tag`, `lazy`, `caption`) and give them to a `TreeState<K>`; draw it with
`Tree::new(id, &state)`. Options: `multi_select`, `checkable`, `movable`,
`renamable`, `columns` (a tree table), `sticky_headers`, `drop_target::<T>`
or `Tree::inspector`. Customise a row with `.rows(|key, window, cx|
TreeRow::new().action(..))`, which also takes `gutter`, `highlight`, `badge`
and `icon_toggle`. Alt+Up and Alt+Down move rows of a `movable` tree.

```rust
state.update(cx, |tree, cx| tree.set_items(vec![TreeItem::new(1, "Site").child(TreeItem::new(2, "Plan"))], cx));
cx.subscribe(&state, |this, _, event: &TreeEvent<u32>, cx| match event {
    TreeEvent::Moved { keys, target, position } => this.move_nodes(keys, *target, *position),
    TreeEvent::Expanded { key, load: true } => this.load_children(*key, cx), // then set_children
    _ => {}
}).detach();
```

The tree never edits your data: on `Moved` and `Renamed` change your model and
call `set_items` again. A `lazy` branch asks for children on first open and
shows a spinner until `set_children`; `extend` adds rows without moving the
view. `TreeState` also has `expand`, `reveal`, `set_filter` and `selection`.
`Section` and `Accordion` share an `Expansion` with the tree.

## Facts, stats and placeholders

`KeyValue::new().item("Layer", "A-WALL")` aligns label and value rows; `Stat`
is a headline number with unit and toned change; `chart` re-exports Kit's
charts, coloured by the theme. Use `skeleton()` and `skeleton_line(width)` the
size of what is loading, and `EmptyState::new(glyph, title).hint(..).action(..)`
in place of a list or table with no rows.

## Avatars, readings, events and documents

```rust
AvatarGroup::new().avatars(names.map(Avatar::new)).limit(4)
Gauge::radial("cpu", "CPU", 78.).unit("%")
    .bands([(0., Tone::Success), (70., Tone::Warning), (90., Tone::Danger)])
let json = json_state(serde_json::from_str(&text)?, window, cx);
JsonView::new("doc", &json) // inside a parent with a height
```

`Avatar` shows initials without a picture; `Rating` is read-only until
`on_change`. `Markdown` themes headings, tables and code; give it
`code_highlighter` for a language highlighter. `DescriptionList` is `KeyValue`
with columns and spans. `HoverCard` holds detail nobody needs to act. `Carousel`
shows one slide of a `carousel_state`; `Timeline` lists events. `JsonView`
makes children when a node opens and copies a row's path or value. `RampEditor`
edits a `ColorRamp`; `samples(n)` gives a lookup table.
