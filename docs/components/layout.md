# Layout

Forms, typography, panels, the page bands and the split. Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src).

```mermaid
flowchart TD
    page["page()"] --> bar[PageBar]
    page --> work["workspace()"]
    page --> actions[ActionBar]
    page --> status[StatusBar]
    work --> panel["panel()"]
    work --> split["split()"]
    split --> panel
    panel --> header[PanelHeader]
    panel --> tools["panel_toolbar()"]
    panel --> body["panel_body(), List, Table or Tree"]
```

## Which one

| Need | Use |
| --- | --- |
| The root of a page | `page`, with `workspace` for its padded middle |
| A page title with context and trailing actions | `PageBar` |
| The page's summary and primary actions at the bottom | `ActionBar` |
| One quiet line of application status | `StatusBar` |
| A bordered group of related content | `panel` with a `PanelHeader` |
| Two panes the user resizes | `split` |
| Labelled settings | `FormSection` of `FormRow`s |
| Content taller than its space | `scroll_area`, see [data display](data-display.md) |
| Text at a token size | the `text` helpers, never a raw font size |

## Forms and layout

![Forms and layout](../images/gallery/forms-and-layout-light.png)

Example: [`gallery/layout.rs`](../../crates/graphite-ui/src/gallery/layout.rs).

| Component | For | Module |
| --- | --- | --- |
| `FormSection` | A titled, collapsible panel of form rows. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |
| `FormRow` | A label column with a hint beside its control, and the one error presentation; stacks when compact. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |
| `validated` | That error presentation for a field outside a form. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |
| `page`, `workspace` | The page column and its padded area between the bands. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `PageBar` | The band under the top bar: back, title, leading context, trailing actions. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `ActionBar` | The bottom band: summary at the start, actions at the end; stacks when narrow. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `StatusBar` | A thin band with a toned status and a trailing note. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `panel`, `PanelHeader`, `panel_toolbar`, `panel_body` | A bordered surface, its title row with a count and actions, a filter row, and padded content. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `split`, `SplitSizes` | Two resizable panes on either axis, with bounds, on Kit's `ResizableState`. | [`split.rs`](../../crates/graphite-ui/src/split.rs) |
| `is_compact` | Whether the window is narrow enough to stack panes and form rows. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `text`, `TextExt` | Typography helpers (`title`, `heading`, `label`, `body`, `small`, `mono`, `paragraph`, `hint`) and the muted, faint and tabular modifiers. | [`text.rs`](../../crates/graphite-ui/src/text.rs) |
| `divider`, `v_divider`, `spacer` | Hairlines and the flexible gap of a row. | [`text.rs`](../../crates/graphite-ui/src/text.rs) |
