# Data display

Lists, tables, trees, facts, placeholders, stat tiles and charts; which to
pick and how to wire them: [data display guide](../guides/data-display.md).
Modules are under [`crates/graphite-ui/src`](../../crates/graphite-ui/src).

Lists, tables and trees share one row language and one `Selection`: a click
selects a row, Ctrl toggles, Shift extends, the keyboard moves a cursor; the
selected row takes a fill and an accent bar. There are no checkbox columns for
selection. A `Check` is for data that is itself a set of ticks.

## Lists

![Lists](../images/gallery/lists-light.png)

Example: [`gallery/lists.rs`](../../crates/graphite-ui/src/gallery/lists.rs).

| Component | For | Module |
| --- | --- | --- |
| `List` | A scrolling column of rows that holds focus and keys; `List::uniform` virtualises long ones. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `ListRow` | One row: one or two lines, icon, tag, meta, trailing actions, zebra, drag to reorder. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `list_section`, `drag_grip` | A caption band grouping rows; the six-dot mark of a reorderable row. | [`list.rs`](../../crates/graphite-ui/src/list.rs) |
| `scroll_area`, `ScrollArea` | A scrolling column for content that is not a list, such as a page of panels. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `Selection`, `RowSelection` | Keyed multi-selection the application owns for a `List`; tables and trees keep theirs in their state. | [`selection.rs`](../../crates/graphite-ui/src/selection.rs) |
| `Markers` | Ticks on a scrollbar's track marking hits such as search results, set with `markers` on a scroll area or `Table::markers`. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |

![Markups list](../images/gallery/markups-list-light.png)

Example: [`gallery/markups.rs`](../../crates/graphite-ui/src/gallery/markups.rs).

## Tables

![Tables](../images/gallery/tables-light.png)

A held drag, and files over a row: ![Table drag](../images/gallery/overlay-table-drag-light.png)
![Table drop](../images/gallery/overlay-table-drop-light.png)

The menu of the header: ![Table columns](../images/gallery/overlay-table-columns-light.png)

Example: [`gallery/tables.rs`](../../crates/graphite-ui/src/gallery/tables.rs).

| Component | For | Module |
| --- | --- | --- |
| `Table`, `TableRow`, `Cell` | A virtualised table over the application's rows under a sticky header; zebra and grid variants. | [`table/mod.rs`](../../crates/graphite-ui/src/table/mod.rs), [`table/cell.rs`](../../crates/graphite-ui/src/table/cell.rs) |
| `Column`, `Align`, `Sort`, `CellValue` | A column's width, alignment, sortability and editor: text, number, path, choice, checkbox or switch, with validation. | [`table/column.rs`](../../crates/graphite-ui/src/table/column.rs) |
| `TableState`, `TableEvent` | The entity holding selection, sort, widths and the cell being edited; it reports commits, sorts, selection and activation, and `scroll_to` shows a row. | [`table/state.rs`](../../crates/graphite-ui/src/table/state.rs) |
| `Group`, `Table::group_by`, `Table::levels` | Rows under sticky group headers with a tri-state checkbox, count (`Group::count` overrides it) and summary; collapsing renders no offscreen rows. Arrows walk headers and rows, Left and Right fold. `Table::markers` ticks the scrollbar. | [`table/group.rs`](../../crates/graphite-ui/src/table/group.rs) |
| `Table::on_drop`, `RowDrop`, `RowDrag`, `Table::runs`, `Table::drop_target`, `RowTarget` | Rows dragged alone or as the selection, with Ctrl for a copy; `runs` names the application's blocks, so a row can cross a seam. Other values, files from the desktop included, land on or between rows, where the application aims them. It orders the rows. `TableRow::strong_line` marks where a block begins. | [`table/drag.rs`](../../crates/graphite-ui/src/table/drag.rs) |
| `Table::on_context_menu`, `Table::header_menu` | The menus of a right-click on a row, for it and the rows selected with it, and on the header, whose end also has a button for it. The application shows and hides the columns. | [`table/mod.rs`](../../crates/graphite-ui/src/table/mod.rs) |
| `FilterBar` | A search field, removable chips (Backspace on a focused chip), an add menu and a count. | [`filter_bar.rs`](../../crates/graphite-ui/src/filter_bar.rs) |
| `Check`, `CheckState` | A label-less tri-state checkbox for a cell or tree row, from a `bool` or Kit's `CheckboxState`. | [`row.rs`](../../crates/graphite-ui/src/row.rs) |

## Trees

![Trees](../images/gallery/trees-light.png)

Example: [`gallery/trees.rs`](../../crates/graphite-ui/src/gallery/trees.rs).

| Component | For | Module |
| --- | --- | --- |
| `Tree`, `TreeRow` | A virtualised tree: outline, checkbox tree, explorer with rename and drag, search hits with gutter and sticky headers, filtered tree, tree table, inspector. | [`tree/mod.rs`](../../crates/graphite-ui/src/tree/mod.rs), [`tree/row.rs`](../../crates/graphite-ui/src/tree/row.rs) |
| `TreeItem`, `DropPosition` | A node as the application describes it; where a dragged node lands. | [`tree/model.rs`](../../crates/graphite-ui/src/tree/model.rs) |
| `TreeState`, `TreeEvent` | The entity holding nodes, open, selected and checked keys, the filter and lazy loads; it reports each change. | [`tree/state.rs`](../../crates/graphite-ui/src/tree/state.rs) |
| `Section`, `Accordion` | A collapsible header over its body; sections stacked with one or several open. | [`section.rs`](../../crates/graphite-ui/src/section.rs) |
| `Expansion` | The set of open keys trees, sections and accordions share, for an owner that keeps it. | [`expansion.rs`](../../crates/graphite-ui/src/expansion.rs) |

## Tiles

![Tiles](../images/gallery/tiles-light.png)

Example: [`gallery/tiles.rs`](../../crates/graphite-ui/src/gallery/tiles.rs).

| Component | For | Module |
| --- | --- | --- |
| `TileGrid`, `TileState`, `Corner` | A virtualised, wrapping grid of keyed tiles, or one sideways strip: headed sections, Ctrl, Shift and box select, 2D keyboard, drag to reorder or, with Ctrl, to copy, corner badges, context menu, file drop; square tiles or a height of their own. | [`tile_grid.rs`](../../crates/graphite-ui/src/tile_grid.rs) |
| `TileGridState`, `TileEvent`, `TilePlace` | The entity holding keys, selection, cursor and scroll; reports selection changes and activation. A section and index tiles are dropped at. | [`tile_grid.rs`](../../crates/graphite-ui/src/tile_grid.rs) |
| `TileDrag`, `TileDrop`, `TileSide` | The value of a tile drag, which any element can take; the place, the side of the gap and whether it is a copy. | [`tile_grid/drag.rs`](../../crates/graphite-ui/src/tile_grid/drag.rs) |
| `TileBacking` | The style of the box behind a run of tiles: plain or accent. | [`tile_grid/drag.rs`](../../crates/graphite-ui/src/tile_grid/drag.rs) |
| `reorder`, `tile_placeholder` | Applies a reorder to a key list; the square a tile shows until its picture is ready. | [`tile_grid.rs`](../../crates/graphite-ui/src/tile_grid.rs) |

A held drag: ![Tile drag](../images/gallery/overlay-tile-drag-light.png)

A box pulled over runs of tiles: ![Tile box](../images/gallery/overlay-tile-box-light.png)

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
| `chart` | Kit's bar, line and other charts, coloured by the theme. | [`lib.rs`](../../crates/graphite-ui/src/lib.rs) (re-export) |

## Rulers

![Rulers](../images/gallery/rulers-light.png)

Example: [`gallery/rulers.rs`](../../crates/graphite-ui/src/gallery/rulers.rs).

| Component | For | Module |
| --- | --- | --- |
| `Ruler`, `RulerTick` | Ticks and labels along the top or left edge of a view, the pointer, a shaded extent and the unit; hidden while the view turns. The canvas binds it as `CanvasRuler`. | [`ruler.rs`](../../crates/graphite-ui/src/ruler.rs) |
