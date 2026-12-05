# Data display

Lists, tables, trees, facts, placeholders, stat tiles and charts. Modules are
under [`crates/graphite-ui/src`](../../crates/graphite-ui/src).

Lists, tables and trees share one row language and one `Selection`: a click
selects a row, Ctrl toggles, Shift extends, the keyboard moves a cursor; the
selected row takes a fill and an accent bar. There are no checkbox columns for
selection. A `Check` is for data that is itself a set of ticks.

## Which one

| Need | Use |
| --- | --- |
| Rows with one main text, optional meta and actions | `List` of `ListRow` |
| Rows compared across columns; sorting, resizing, cell editing | `Table` |
| Nested rows that expand and collapse | `Tree`; with columns it is a tree table |
| Pick rows with Ctrl or Shift click | `List` or `Table` with `Selection`; `Tree::multi_select` |
| Tick a subset of a hierarchy | `Tree::checkable` |
| Edit properties as name and value rows | `Tree::inspector` |
| A few groups that open and close | `Accordion`, or a single `Section` |
| Read-only label and value facts | `KeyValue` |
| A headline number | `Stat`; a series: `chart` |
| Content that is still loading | `skeleton`; nothing to show: `EmptyState` |

## Lists

![Lists](../images/gallery/lists-light.png)

Example: [`gallery/lists.rs`](../../crates/graphite-ui/src/gallery/lists.rs).

| Component | For | Module |
| --- | --- | --- |
| `List` | A scrolling column of rows that holds focus and keys; `List::uniform` virtualises long ones. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `ListRow` | One row: one or two lines, icon, tag, meta, trailing actions, zebra, drag to reorder. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `list_section`, `drag_grip` | A caption band grouping rows; the six-dot mark of a reorderable row. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `scroll_area` | A scrolling column for content that is not a list, such as a page of panels. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `Selection`, `RowSelection` | Keyed multi-selection the application owns for a `List`; tables and trees keep theirs in their state. | [`selection.rs`](../../crates/graphite-ui/src/selection.rs) |

## Tables

![Tables](../images/gallery/tables-light.png)

Example: [`gallery/tables.rs`](../../crates/graphite-ui/src/gallery/tables.rs).

| Component | For | Module |
| --- | --- | --- |
| `Table`, `TableRow`, `Cell` | A virtualised table over the application's rows under a sticky header; zebra and grid variants. | [`table/mod.rs`](../../crates/graphite-ui/src/table/mod.rs), [`table/cell.rs`](../../crates/graphite-ui/src/table/cell.rs) |
| `Column`, `Align`, `Sort`, `CellValue` | A column's width, alignment, sortability and editor: text, number, path, choice, checkbox or switch, with validation. | [`table/column.rs`](../../crates/graphite-ui/src/table/column.rs) |
| `TableState`, `TableEvent` | The entity holding selection, sort, widths and the cell being edited; it reports commits, sorts, selection and activation. | [`table/state.rs`](../../crates/graphite-ui/src/table/state.rs) |
| `Check`, `CheckState` | A label-less tri-state checkbox for a cell or tree row, from a `bool` or Kit's `CheckboxState`. | [`row.rs`](../../crates/graphite-ui/src/row.rs) |

## Trees

![Trees](../images/gallery/trees-light.png)

Example: [`gallery/trees.rs`](../../crates/graphite-ui/src/gallery/trees.rs).

| Component | For | Module |
| --- | --- | --- |
| `Tree`, `TreeRow` | A virtualised tree: outline, checkbox tree, explorer with rename and drag, filtered tree, tree table, inspector. | [`tree/mod.rs`](../../crates/graphite-ui/src/tree/mod.rs), [`tree/row.rs`](../../crates/graphite-ui/src/tree/row.rs) |
| `TreeItem`, `DropPosition` | A node as the application describes it; where a dragged node lands. | [`tree/model.rs`](../../crates/graphite-ui/src/tree/model.rs) |
| `TreeState`, `TreeEvent` | The entity holding nodes, open, selected and checked keys, the filter and lazy loads; it reports each change. | [`tree/state.rs`](../../crates/graphite-ui/src/tree/state.rs) |
| `Section`, `Accordion` | A collapsible header over its body; sections stacked with one or several open. | [`section.rs`](../../crates/graphite-ui/src/section.rs) |
| `Expansion` | The set of open keys trees, sections and accordions share, for an owner that keeps it. | [`expansion.rs`](../../crates/graphite-ui/src/expansion.rs) |

## Facts and placeholders

![Facts and placeholders](../images/gallery/facts-and-placeholders-light.png)

Example: [`gallery/facts.rs`](../../crates/graphite-ui/src/gallery/facts.rs).

| Component | For | Module |
| --- | --- | --- |
| `KeyValue` | Rows of a label beside a text or element value, labels aligned. | [`display.rs`](../../crates/graphite-ui/src/display.rs) |
| `kbd` | A shortcut hint as key caps. | [`display.rs`](../../crates/graphite-ui/src/display.rs) |
| `skeleton`, `skeleton_line` | A pulsing block or text line sized like what it stands in for. | [`display.rs`](../../crates/graphite-ui/src/display.rs) |

## Stats and charts

![Stats and charts](../images/gallery/stats-and-charts-light.png)

Example: [`gallery/charts.rs`](../../crates/graphite-ui/src/gallery/charts.rs).

| Component | For | Module |
| --- | --- | --- |
| `Stat` | A headline number under its label, with a unit, a toned change and a note. | [`display.rs`](../../crates/graphite-ui/src/display.rs) |
| `chart` | Kit's bar, line and other charts, coloured by `theme::apply`. | [`lib.rs`](../../crates/graphite-ui/src/lib.rs) (re-export) |
