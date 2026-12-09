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
| Known progress; unknown | `progress_bar(id, fraction, tone)`; `spinner` |
| A message tied to a place on the page, optionally with an action | `Banner::new(tone, message)` |
| A list, table or tree with nothing in it | `EmptyState` |
| Output of a run, line by line | `LogView` |
| The root of a page and its padded middle | `page`, `workspace` |
| A title with context and actions; a summary with actions; one status line | `PageBar`; `ActionBar`; `StatusBar` |
| A bordered group of content; two resizable panes | `panel`; `split` |
| Labelled settings | `FormSection` of `FormRow` |
| Text at a token size | the `text` helpers |

## Status

```rust
Banner::new(Tone::Warning, "Two sheets have no title block.")
    .child(Button::new("fix", "Review").small())
```

`LogView::new(id)` is virtualised and monospaced: add `line(tone, text)` or
`lines(..)`, `search(query)` to highlight matches, `placeholder` for no lines,
and `internal(fn)` to dim byte ranges the reader should skip. Show a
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
  in your view.

## Forms and typography

`FormSection::new("Output")` is a titled, optionally `collapsible(open)` group of
`FormRow::new(label).hint(..).error(..).child(control)`; rows stack when compact.
`text::title`, `heading`, `label`, `body`, `small`, `mono`, `paragraph` and
`hint` return elements at token sizes; `TextExt` adds `.muted()`, `.faint()`
and `.tabular()` numbers. Use `divider`, `v_divider` and `spacer` for hairlines and the
flexible gap of a row. Never set a raw colour, font size, radius or control
height: take it from [`theme`](theming.md).

## Collapsible groups

`Section::new(id, title)` is one collapsible header over its body; `Accordion`
stacks several with one (`single()`) or many open. Both can share an
`Expansion` set of keys with a `Tree`, so the application owns what is open.
