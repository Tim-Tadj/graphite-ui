# Feedback and layout

Status carriers (badges, tags, progress, banners, the log view) and the page
structure around them (bands, panels, split, forms, typography). Every status
colour is a `Tone`: `Neutral`, `Info`, `Success`, `Warning` or `Danger`.
Examples: [`gallery/status.rs`](../../crates/graphite-ui/src/gallery/status.rs),
[`gallery/layout.rs`](../../crates/graphite-ui/src/gallery/layout.rs).
Transient notices are toasts, see [overlays](overlays.md).

## Which one

| Need | Use |
| --- | --- |
| The state of one row or object | `Badge::new(label, tone)` |
| A count beside a title; a neutral label | `count_badge`; `tag` |
| A status with no room for words | `dot(tone)`, `tone_icon(tone)` |
| Known progress; unknown | `progress_bar(id, name, fraction, tone)`; `spinner` |
| A message tied to a place on the page, optionally with an action | `Banner::new(tone, message)` |
| A list, table or tree with nothing in it | `EmptyState` |
| Output of a run, line by line | `LogView` |
| The root of a page and its padded middle | `page`, `workspace` |
| A title with context and actions; a summary with actions; one status line | `PageBar`; `ActionBar`; `StatusBar` |
| A bordered group of content; two panes; any number of panes | `panel`; `split`; `PaneGroup` of `Pane`s |
| Navigation down the side, with an icon-only rail | `Sidebar` of `SidebarGroup`s of `SidebarItem`s |
| Thousands of rows of different heights, with section headers that stay put | `VirtualListState` of `VirtualRow`s |
| A layout that changes with the window width | `Breakpoint::of(window)` |
| Labelled settings | `FormSection` of `FormRow` |
| Text at a token size | the `text` helpers |

## Status

```rust
Banner::new(Tone::Warning, "Two sheets have no title block.")
    .child(Button::new("fix", "Review").small())
```

`LogView::new(id)` is virtualised and monospaced: add `line(tone, text)` or
`lines(..)`, `search(query)` to highlight matches, `placeholder` for no lines,
and `internal(fn)` to dim byte ranges the reader should skip. `filters(true)`
adds level toggles with counts, a search that keeps matching lines and a
`follow(true)` switch for the newest line. Show a
`EmptyState::new(glyph, title).hint(..)` where a list would be, rather than a
blank area.

## Page structure

A page is a column of bands around a padded workspace:

```mermaid
flowchart TD
    page["page()"] --> bar[PageBar]
    page --> work["workspace()"]
    page --> actions[ActionBar]
    page --> status[StatusBar]
    work --> panel["panel() or split()"]
    panel --> header[PanelHeader] & tools["panel_toolbar()"] & body["panel_body(), List, Table, Tree"]
```

```rust
page()
    .child(PageBar::new("Sheets").leading(text::small("Riverside")).child(Button::new("add", "Add")))
    .child(workspace().child(panel().child(PanelHeader::new("Layers").count("12")).child(layers)))
    .child(StatusBar::new(Tone::Success, "Ready").note("12 layers"))
```

- `PanelHeader::new(title)` has `count`, `selected(n, total)` and trailing actions;
  `panel_toolbar()` is the filter or tool row below it, `panel_body()` padded content.
- `ActionBar::new()` takes a `leading` summary and trailing child actions, and
  `stacked(is_compact(window))` stacks them in a narrow window.
- `split(id, axis, &resizable_state, first, second, SplitSizes { initial, first_min,
  second_min })` makes two panes with an invisible handle; keep the `ResizableState`
  in your view. It is `PaneGroup` with two panes, see below.

## Forms and typography

`FormSection::new("Output")` is a titled, optionally `collapsible(open)` group of
`FormRow::new(label).hint(..).error(..).child(control)`; rows stack when compact, and
`label_width(112.)` on the section narrows the label column of all its rows. `text::title`,
`heading`, `label`, `body`, `small`, `mono`, `paragraph` and `hint` return elements at
token sizes; `TextExt` adds `.muted()`, `.faint()` and `.tabular()` numbers. Use `divider`,
`v_divider` and `spacer` for hairlines and the flexible gap of a row. Never set a raw
colour, font size, radius or control height: take it from [`theme`](theming.md).

## Collapsible groups

`Section::new(id, title)` is one collapsible header over its body; `Accordion`
stacks several with one (`single()`) or many open. Both can share an
`Expansion` set of keys with a `Tree`, so the application owns what is open.

## Panes, sidebars and long lists

`PaneGroup` is `split` for any number of panes. A `Pane` has a starting `size`, a
`min` and a `max`, and can be `collapsed`: it leaves the layout, the others share
its space, and expanding it restores its size. `on_resize` reports every pane's
size when a drag ends; keep them and pass them back to `Pane::size` to restore.

```rust
PaneGroup::new("main", Axis::Horizontal, &self.panes)
    .pane(Pane::new(tree).size(220.).min(160.).max(320.))
    .pane(Pane::new(canvas).min(240.))
    .pane(Pane::new(inspector).size(260.).min(200.).collapsed(self.hide_inspector))
    .on_resize(move |sizes, _, cx| save(sizes, cx))
```

`Sidebar` takes `SidebarGroup`s of `SidebarItem`s; `SidebarItem::command(id, ..)`
reads icon, label and state from a registered command, and `toggle(id)` adds the
command that flips `collapsed` at the foot. You own `collapsed` and `active`.

```rust
Sidebar::new("nav")
    .group(SidebarGroup::new([SidebarItem::new(Glyph::Folder, "Drawings").active(true)]).label("Project"))
    .collapsed(self.collapsed)
    .toggle("view.sidebar")
```

`VirtualListState` shows `VirtualRow`s of declared heights, building only those in
view; `VirtualRow::header` rows stay at the top while their section is on screen.
`set_rows` replaces the rows and keeps the scroll, `scroll_to(row)` moves it.
`Breakpoint` is `Compact`, `Medium` or `Wide`, ordered, from the `compact_width`
and `wide_width` of `ThemeSpec::metrics`; `is_compact` is `Compact`.
