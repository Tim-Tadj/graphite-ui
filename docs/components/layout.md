# Layout

Forms, typography, panels, the page bands and the split; how they compose:
[feedback and layout guide](../guides/feedback-layout.md). Modules are under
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

## Forms and layout

![Forms and layout](../images/gallery/forms-and-layout-light.png)

Examples: [`gallery/layout.rs`](../../crates/graphite-ui/src/gallery/layout.rs) and
[`gallery/forms.rs`](../../crates/graphite-ui/src/gallery/forms.rs); the form model is
in the [forms guide](../guides/forms.md).

| Component | For | Module |
| --- | --- | --- |
| `FormSection` | A titled, collapsible panel of form rows. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |
| `FormRow` | A label column with a hint beside its control, and the one error presentation; stacks when compact. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |
| `validated` | That error presentation for a field outside a form. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |
| `Form`, `FormEvent` | Values, initial values, dirty, touched and error per field, with reset and submit gating; reports changes and the values to submit. | [`form_model.rs`](../../crates/graphite-ui/src/form_model.rs) |
| `ValidateOn` | When fields are checked: on change, on blur or on submit. | [`form_model.rs`](../../crates/graphite-ui/src/form_model.rs) |
| `Validator` | A rule for a field: required, range, pattern, custom or custom async. | [`form_model.rs`](../../crates/graphite-ui/src/form_model.rs) |
| `bind_input` | Ties a text or number input to a form field, including its focus for the first invalid field. | [`form_model.rs`](../../crates/graphite-ui/src/form_model.rs) |
| `Loadable`, `LoadView` | Loading, failed (with retry) and empty states for data that arrives later. | [`load.rs`](../../crates/graphite-ui/src/load.rs) |
| `page`, `workspace` | The page column and its padded area between the bands. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `PageBar` | The band under the top bar: back, title, leading context, trailing actions. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `ActionBar` | The bottom band: summary at the start, actions at the end; stacks when narrow. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `StatusBar` | A thin band with a toned status and a trailing note. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `panel`, `PanelHeader`, `panel_toolbar`, `panel_body` | A bordered surface, its title row with a count and actions, a filter row, and padded content. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `split`, `SplitSizes` | Two resizable panes on either axis, with bounds, on Kit's `ResizableState`. | [`split.rs`](../../crates/graphite-ui/src/split.rs) |
| `PaneGroup`, `Pane` | Any number of panes with starting size, minimum, maximum, collapse and saved sizes. | [`split.rs`](../../crates/graphite-ui/src/split.rs) |
| `theme::scope`, `Scoped`, `theme::set_window` | A subtree or a whole window under its own palette, density, typography, contrast or component tokens; scopes nest. Shown on the Icons page. | [`theme/scope.rs`](../../crates/graphite-ui/src/theme/scope.rs) |
| `is_compact` | Whether the window is narrow enough to stack panes and form rows. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
| `Breakpoint` | Compact, medium or wide window, with thresholds from the theme metrics. | [`breakpoint.rs`](../../crates/graphite-ui/src/breakpoint.rs) |
| `text`, `TextExt` | Typography helpers (`title`, `heading`, `label`, `body`, `small`, `mono`, `paragraph`, `hint`) and the muted, faint and tabular modifiers. | [`text.rs`](../../crates/graphite-ui/src/text.rs) |
| `divider`, `v_divider`, `spacer` | Hairlines and the flexible gap of a row. | [`text.rs`](../../crates/graphite-ui/src/text.rs) |

## Panes and sidebars

![Panes and sidebars](../images/gallery/panes-and-sidebars-light.png)

Example: [`gallery/panes.rs`](../../crates/graphite-ui/src/gallery/panes.rs).

| Component | For | Module |
| --- | --- | --- |
| `Sidebar`, `SidebarGroup`, `SidebarItem` | Navigation on Kit's sidebar that collapses to an icon rail with label tooltips; items can be commands. | [`sidebar.rs`](../../crates/graphite-ui/src/sidebar.rs) |
| `VirtualListState`, `VirtualRow` | A list of rows of any height built only in view, with section headers that stay at the top. | [`virtual_list.rs`](../../crates/graphite-ui/src/virtual_list.rs) |
