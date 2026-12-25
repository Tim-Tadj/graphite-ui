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
| `FormSection` | A titled, collapsible panel of form rows with one label column; `label_width` narrows it for a narrow pane. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |
| `SettingsView`, `SettingsSection`, `SettingRow` | A settings body: a searchable section list, rows of label, description and one control with marks for changed, locked and restart, `reveal(key)` and a footer; only rows near the view are laid out. | [`settings.rs`](../../crates/graphite-ui/src/settings.rs) |
| `SettingsState` | The entity holding the search, scroll and the row being revealed. | [`settings.rs`](../../crates/graphite-ui/src/settings.rs) |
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
| `panel`, `PanelHeader`, `panel_toolbar`, `panel_body` | A bordered surface, its title row with a count, actions and an overflow menu, a filter row, and padded content. |
| `PanelFooter` | The line under a panel body: small text and trailing controls. | [`panel.rs`](../../crates/graphite-ui/src/panel.rs) |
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

## Scrollbars

![Scrollbars](../images/gallery/scrollbars-light.png)

Example: [`gallery/scrollbars.rs`](../../crates/graphite-ui/src/gallery/scrollbars.rs).
Every graphite scrolling surface (`List`, `Table`, `Tree`, `LogView`,
`VirtualListState`, `ThumbnailGrid`, `scroll_area`, tool windows, menus,
`select`, `combobox`) draws its bars the same way.

An open `select` under classic bars:
![Classic select](../images/gallery/overlay-classic-select-light.png)

| Component | For | Module |
| --- | --- | --- |
| `ScrollbarStyle` | How bars look and sit; app-wide in `spec.components.scrollbar`, or per component. `classic()`, `hidden()`, `custom()`; `arrows` adds step buttons to a reserved bar. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `ScrollbarExt` | `scrollbar(style)` and `classic_scrollbar()` on every scrolling component. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `ScrollFrame` | An application's own scrolling element, tracked by its own Kit scroll handles, with graphite's bars. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `ExtentHandle` | A scrollbar handle for a pan and zoom view: content extent and viewport in view pixels, origin reported by callback; use with `ScrollFrame::vertical_extent` or `horizontal_extent`. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `ScrollbarPlacement` | Overlaid (default), in a reserved gutter, or hidden. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `ScrollbarGutter` | A reserved gutter only while overflowing (default) or always. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `ScrollbarVisibility` | While scrolling, on hover or always; reserved bars default to always. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |
| `RenderScrollbar`, `ScrollbarHook`, `ScrollbarParts` | A bar the application draws in the place graphite gives it, while the content overflows. | [`scroll.rs`](../../crates/graphite-ui/src/scroll.rs) |

## Settings and shortcuts

![Settings and shortcuts](../images/gallery/settings-and-shortcuts-light.png)

Example: [`gallery/settings.rs`](../../crates/graphite-ui/src/gallery/settings.rs); `ShortcutEditor` is in [navigation](navigation.md).
