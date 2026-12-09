# Inputs

Buttons, toggles, choices and fields. Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src); each gallery page
names the source file that is its runnable usage example. Dark captures sit
beside the light ones as `*-dark.png`.

## Which one

| Need | Use |
| --- | --- |
| Run an action | `Button`; `IconButton` where there is no room for a label |
| One of 2 to 4 modes, all visible | `Segmented` |
| One of a few settings with long labels | `RadioGroup` |
| One of a short fixed list, in little space | `select` |
| One of a long list, found by typing | `combobox` |
| Switch between views of the same place | `Tabs` |
| On or off, applied at once | `switch`; staged until a confirm: `checkbox` |
| An exact number | `NumberField`; an approximate one in a range: `Slider` |
| Several short free-text values | `TagInput` |

## Controls

![Controls](../images/gallery/controls-light.png)

Example: [`gallery/controls.rs`](../../crates/graphite-ui/src/gallery/controls.rs).

| Component | For | Module |
| --- | --- | --- |
| `Button`, `Variant` | A text action, optionally with an icon; primary, secondary, ghost or danger, medium or small. One primary per surface. | [`button.rs`](../../crates/graphite-ui/src/button.rs) |
| `IconButton` | A square icon-only action; its label is the tooltip and accessible name. | [`button.rs`](../../crates/graphite-ui/src/button.rs) |
| `Segmented` | A track of exclusive options that changes a mode in place. | [`choice.rs`](../../crates/graphite-ui/src/choice.rs) |
| `Tabs` | Underline tabs for the sub-views of a page, panel or `Dialog`. | [`choice.rs`](../../crates/graphite-ui/src/choice.rs) |
| `text_field`, `input_state` | A single-line text input on Kit's `InputState`; changes arrive as `InputEvent`. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `search_field` | A text field with the search icon and a clear button, for filtering a list. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `select`, `select_state` | A dropdown of fixed options; state is a `SelectModel`, changes are `SelectChange`. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `PathField` | A read-only path with the button that chooses another; the application opens the file dialog. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `checkbox`, `switch` | A labelled on/off; `on_click` receives the new value. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `icon`, `Glyph` | An icon at a token size; every icon parameter takes any `IconNamed`. Sets are served by `Assets` as `EmbeddedAsset`s, see [theming](../THEMING.md). | [`icons.rs`](../../crates/graphite-ui/src/icons.rs) |
| `GeoGlyph` | About 150 icons for 3D views, display modes, solids, 2D drawing, snapping, measurement, diagrams, maps and selection: Phosphor where it has them, drawn in its style otherwise. | [`geo.rs`](../../crates/graphite-ui/src/geo.rs) |
| `Phosphor`, `PhosphorBold`, `PhosphorFill`, `PhosphorDuotone`, `PhosphorLight`, `PhosphorThin` (features `phosphor`, `phosphor-<weight>`) | Every Phosphor icon in one weight, for anything the curated sets lack; the gallery's Icons page searches them all. ![Icons](../images/gallery/icons-light.png) | [`phosphor.rs`](../../crates/graphite-ui/src/phosphor.rs) |

The open `select`: ![Select](../images/gallery/overlay-select-light.png)

## Numbers, choices and text

![Numbers, choices and text](../images/gallery/numbers-choices-and-text-light.png)

Example: [`gallery/inputs.rs`](../../crates/graphite-ui/src/gallery/inputs.rs).

| Component | For | Module |
| --- | --- | --- |
| `NumberField`, `number_state`, `NumberRange` | A number with step buttons, a unit and a range it clamps to. | [`number.rs`](../../crates/graphite-ui/src/number.rs) |
| `Slider`, `slider_state` | A value dragged within a range, with an optional readout; Kit's `SliderState` emits `SliderEvent` with a `SliderValue`. | [`number.rs`](../../crates/graphite-ui/src/number.rs) |
| `RadioGroup` | Exclusive options in a column or a wrapping row. | [`choice.rs`](../../crates/graphite-ui/src/choice.rs) |
| `combobox`, `combobox_state` | A select that filters as the user types; state is a `ComboboxModel`, changes are `ComboboxChange`. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `color_field`, `color_state` | A swatch and hex value that open Kit's colour picker, offering the application's swatches first; `ColorPickerState` emits `ColorPickerEvent`. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `text_area`, `text_area_state` | A multi-line text input on Kit's `TextareaState`. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `validated` | The error ring and message of a form row, for a field outside a form. | [`form.rs`](../../crates/graphite-ui/src/form.rs) |

The open `combobox` and colour picker:

![Combobox](../images/gallery/overlay-combobox-light.png)
![Colour picker](../images/gallery/overlay-color-picker-light.png)

## Dates and tags

![Dates and tags](../images/gallery/dates-and-tags-light.png)

Example: [`gallery/picks.rs`](../../crates/graphite-ui/src/gallery/picks.rs).

| Component | For | Module |
| --- | --- | --- |
| `date_field`, `DateField`, `date_state` | A date that opens a calendar and can be cleared; `DatePickerState` emits `DatePickerEvent`. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `Calendar`, `CalendarState` | Kit's calendar shown inline, when the date is the page's subject rather than one field. | [`lib.rs`](../../crates/graphite-ui/src/lib.rs) (re-export) |
| `TagInput`, `tag_input_state` | A field collecting short values as removable tags; `TagInputState` emits `TagsChanged`. | [`tags.rs`](../../crates/graphite-ui/src/tags.rs) |

The open date picker: ![Date picker](../images/gallery/overlay-date-picker-light.png)
