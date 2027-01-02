# Inputs

Buttons, toggles, choices and fields. Fields keep their value in a Kit state
entity that the application creates once and reads when it needs the value;
simple controls (`Segmented`, `checkbox`) are stateless: pass the current value
and handle `on_change` or `on_click`. Examples:
[`gallery/controls.rs`](../../crates/graphite-ui/src/gallery/controls.rs),
[`gallery/inputs.rs`](../../crates/graphite-ui/src/gallery/inputs.rs) and
[`gallery/picks.rs`](../../crates/graphite-ui/src/gallery/picks.rs).

## Which one

| Need | Use |
| --- | --- |
| Run an action; no room for a label | `Button`; `IconButton` |
| Several actions behind one button | `MenuButton`; a default plus alternatives: `SplitButton` |
| One of 2 to 4 modes, all visible | `Segmented` |
| One of a few settings with long labels | `RadioGroup` |
| One of a short fixed list in little space | `select` |
| One of a long list, found by typing | `combobox` |
| Switch between views of the same place | `Tabs` |
| On or off, applied at once | `switch`; staged until a confirm: `checkbox` |
| Text: one line, a filter, many lines | `text_field`; `search_field`; `text_area` |
| An exact number; an approximate one in a range | `NumberField`; `Slider` |
| A date; a calendar that is the page's subject | `date_field`; `Calendar` |
| A colour; several short values; a file or folder | `color_field`; `TagInput`; `PathField` |
| Source code | `code_editor`, see [theming](theming.md) |

## Actions

One `Variant::Primary` button per surface: `Button::new(id, label).primary()`;
`.ghost()`, `.danger()`, `.small()`, `.icon(glyph)` and `.disabled(bool)` adjust
it. An `IconButton::new(id, glyph, label)` shows the label as tooltip and
accessible name, so always give one. Menus on buttons use `Menu` from
[app chrome](app-chrome.md): `MenuButton::new(id, label).menu(|window, cx| Menu::new()..)`.

## Choices

Controlled: pass the selected index and update it in `on_change`.

```rust
Segmented::new("mode", "Output mode", self.mode)
    .option("Copies").option("In place")
    .on_change(cx.listener(|this, index: &usize, _, cx| { this.mode = *index; cx.notify(); }))
```

`Tabs`, `RadioGroup` (`.horizontal()`) and `Stepper` take the same builder;
`icon_option(glyph, label)` adds an icon. `select` and `combobox` use state
entities from `select_state(&options, selected, window, cx)` and
`combobox_state(&options, Some(0), window, cx)`: draw them with
`select(&state, "Units", width)`, and subscribe to `SelectChange` or
`ComboboxChange` on the state for changes.

## Text, numbers, dates and colours

```rust
let name = input_state("Layer name", window, cx);              // InputState entity
cx.subscribe(&name, |this, _, event: &InputEvent, cx| { /* InputEvent::Change */ }).detach();
// in render:
FormRow::new("Name").hint("Letters and digits").child(text_field(&self.name))
```

- `text_field`, `search_field` (search icon, clear button) and `text_area`
  (`text_area_state(placeholder, rows, ..)`) fill the width of their container.
- `number_state("0.02", range, reader, window, cx)` with `NumberRange::new(0., 2.11, 0.01)` returns a
  `NumberState` holding its input, range and reader, drawn as
  `NumberField::new(&state, "Lineweight").unit("mm")`: it steps with arrows, wheel and buttons and
  clamps on blur. `state.value(cx)`, `state.error(cx)` and `state.set_value(0.5, ..)` use its
  reader, which is yours (`NumberText::new(parse, write, typable)`) or the decimal point's
  (`NumberText::point()`). Text it cannot read is left as it is.
- `Slider::new(&slider_state(min, max, step, value, cx), "Opacity")`; subscribe to
  `SliderEvent`. `.readout(|v| format!("{v:.2}"))` shows the value.
- `date_state(Some("2026-12-02"), window, cx)` and `date_field(&state, "No date", width)`;
  `DatePickerEvent` reports changes. `color_state(color, ..)` and
  `color_field(&state, "Colour", swatches, width)` with `ColorPickerEvent`.
- `TagInput::new(&tag_input_state("Add tag", ["a"], window, cx))`: Enter or a comma adds a
  tag, Backspace in the empty field removes the last; `TagsChanged` reports it.
- `PathField::new(id, path)` shows a path and a button; `browse(kind, options, on_pick)` opens the dialog, see [platform](platform.md); `on_choose` runs your own.

## Toggles and validation

`checkbox(id, label, checked)` and `switch(..)` take `on_click(|on: &bool, ..|)`; `.bare()` hides the text beside one that a row already names.
Group labelled controls in a `FormSection` of `FormRow`s; `FormRow::error(Some(msg))`
shows the one error presentation (ring and message). Outside a form, wrap a
control with `validated(control, error)`. Validate when the user leaves the field
or on submit, and keep the message next to the field. To track values, dirty
state and submit, use a `Form`: see [forms](forms.md).
