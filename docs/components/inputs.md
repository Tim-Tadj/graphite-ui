# Inputs

Buttons, toggles, choices and fields; which to pick and how to wire them:
[inputs guide](../guides/inputs.md). Modules are under
[`crates/graphite-ui/src`](../../crates/graphite-ui/src); each gallery page
names the source file that is its runnable usage example. Dark captures sit
beside the light ones as `*-dark.png`.

## Controls

![Controls](../images/gallery/controls-light.png)

Example: [`gallery/controls.rs`](../../crates/graphite-ui/src/gallery/controls.rs).

| Component | For | Module |
| --- | --- | --- |
| `Button`, `Variant` | A text action, optionally with an icon; primary, secondary, ghost or danger, medium or small. One primary per surface. | [`button.rs`](../../crates/graphite-ui/src/button.rs) |
| `IconButton` | A square icon-only action; its label is the tooltip and accessible name. | [`button.rs`](../../crates/graphite-ui/src/button.rs) |
| `StatusItem` | A status bar pill: 20 px high in a 24 px bar, at least 24 px wide, `small` tabular text with an optional `icon_sm` glyph. `icon_only()` shows the glyph alone, its label as tooltip and accessible name. | [`button.rs`](../../crates/graphite-ui/src/button.rs) |
| `Segmented` | A track of exclusive options that changes a mode in place. | [`choice.rs`](../../crates/graphite-ui/src/choice.rs) |
| `Tabs` | Underline tabs for the sub-views of a page, panel or `Dialog`. | [`choice.rs`](../../crates/graphite-ui/src/choice.rs) |
| `text_field`, `input_state` | A single-line text input on Kit's `InputState`; changes arrive as `InputEvent`. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `search_field` | A text field with the search icon and a clear button, for filtering a list. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `select`, `select_state`, `ChoiceField`, `ChoiceModel`, `Choices` | A dropdown of fixed options; state is a `SelectModel` (a `ChoiceModel`), changes are `SelectChange`. | [`select.rs`](../../crates/graphite-ui/src/select.rs) |
| `PathField` | A read-only path with the button that chooses another; `browse` opens a file, folder or save dialog and reports the path. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `checkbox`, `switch` | A labelled on/off; `on_click` receives the new value. | [`field.rs`](../../crates/graphite-ui/src/field.rs) |
| `icon`, `Glyph` | An icon at a token size; every icon parameter takes any `IconNamed`. Sets are served by `Assets` as `EmbeddedAsset`s, see the [icons guide](../guides/icons.md). | [`icons.rs`](../../crates/graphite-ui/src/icons.rs) |
| `GeoGlyph` | About 150 icons for 3D views, display modes, solids, 2D drawing, snapping, measurement, diagrams, maps and selection: Phosphor where it has them, drawn in its style otherwise. | [`geo.rs`](../../crates/graphite-ui/src/geo.rs) |
| `Phosphor`, `PhosphorBold`, `PhosphorFill`, `PhosphorDuotone`, `PhosphorLight`, `PhosphorThin` (features `phosphor`, `phosphor-<weight>`) | Every Phosphor icon in one weight, for anything the curated sets lack; the gallery's Icons page searches them all. ![Icons](../images/gallery/icons-light.png) | [`phosphor.rs`](../../crates/graphite-ui/src/phosphor.rs) |

The open `select`: ![Select](../images/gallery/overlay-select-light.png)

## Numbers, choices and text

![Numbers, choices and text](../images/gallery/numbers-choices-and-text-light.png)

Example: [`gallery/inputs.rs`](../../crates/graphite-ui/src/gallery/inputs.rs).

| Component | For | Module |
| --- | --- | --- |
| `NumberField`, `number_state`, `NumberState`, `NumberRange`, `NumberText` | A number with step buttons, a unit right after the right-aligned digits and a range it clamps to, read and written by the reader its `NumberState` was made with; `fill` takes the container width and `presets` puts a menu caret inside the frame. | [`number.rs`](../../crates/graphite-ui/src/number.rs) |
| `Slider`, `slider_state` | A value dragged within a range, with an optional readout; Kit's `SliderState` emits `SliderEvent` with a `SliderValue`. The track is inset so the thumb and its hover ring stay inside the slider at both ends. | [`number.rs`](../../crates/graphite-ui/src/number.rs) |
| `RadioGroup` | Exclusive options in a column or a wrapping row. | [`choice.rs`](../../crates/graphite-ui/src/choice.rs) |
| `combobox`, `combobox_state` | A select that filters as the user types; state is a `ComboboxModel`, changes are `ComboboxChange`. | [`select.rs`](../../crates/graphite-ui/src/select.rs) |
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

## Swatches and galleries

![Swatches and galleries](../images/gallery/swatches-and-galleries-light.png)

Example: [`gallery/swatches.rs`](../../crates/graphite-ui/src/gallery/swatches.rs).

| Component | For | Module |
| --- | --- | --- |
| `Swatch` | A colour as a solid square or an outline with an optional fill; `Swatch::none()` and `Swatch::mixed()` are the empty and mixed faces, `Swatch::categorical()` the theme's eight colours. A selected swatch gets a ring and a check mark; the tooltip is its name and key hint, and a key hint also draws as a keycap on the swatch's corner. | [`swatch.rs`](../../crates/graphite-ui/src/swatch.rs) |
| `SwatchGrid` | Swatches in rows with one tab stop: arrows, Home and End move, Enter and Space pick, a key hint picks directly. | [`swatch.rs`](../../crates/graphite-ui/src/swatch.rs) |
| `ColourPicker`, `ColourPickerState`, `ColourPickerEvent`, `colour_picker_state`, `parse_hex`, `hex_string` | A custom colour: a saturation and value square, a hue strip, a hex field (`#rgb` or `#rrggbb`) and an optional Add to palette button. Dragging, arrows (Shift for 10 times) and typing report `Preview`; release, Enter or an accepted hex report one `Commit`; Esc reports `Cancel` and restores. | [`colour_picker.rs`](../../crates/graphite-ui/src/colour_picker.rs) |
| `Chip`, `ChipPart`, `Dash` | A style summary: parts for a glyph, a line and fill swatch, a stroke, an opacity and short text such as a unit, each a tab stop with a tooltip that reports its index. `handles` and `badge` mark a selection; `Chip::flash` lights a part after a key press. | [`chip.rs`](../../crates/graphite-ui/src/chip.rs) |
| `Menu::swatches`, `Menu::gallery`, `GalleryItem` | A grid of swatches, or of preview tiles with a label and a check for the one in use, as a menu entry with the same keys. | [`menu.rs`](../../crates/graphite-ui/src/menu.rs) |

The open colour menu: ![Colour menu](../images/gallery/overlay-swatch-menu-light.png)

The open style gallery: ![Style gallery](../images/gallery/overlay-style-gallery-light.png)
