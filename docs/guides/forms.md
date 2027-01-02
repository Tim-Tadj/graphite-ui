# Forms

A `Form` keeps the state of a set of fields: each one's value, initial value,
dirty and touched flags and error. It never holds your domain model: you read
values out when it reports a submit and write the saved data yourself. It sits
on the fields in [inputs](inputs.md) and shows errors through the one
presentation of `FormRow::error`. Example:
[`gallery/forms.rs`](../../crates/graphite-ui/src/gallery/forms.rs).

## Which one

| Need | Use |
| --- | --- |
| Values, dirty, reset and submit for several fields | `Form` |
| One field's error and nothing else | `validated`, see [inputs](inputs.md) |
| A rule that must be true | `Validator::required`, `range`, `pattern`, `custom` |
| A rule the server answers | `Validator::custom_async` |
| Data that arrives later: spinner, error with retry, empty | `Loadable` drawn by `LoadView` |

## Define the form

Each field has a name, an initial value and its rules. Choose when it is
checked with `ValidateOn::Change`, `Blur` or `Submit`; a field that shows an
error is checked again on every change, so the message clears as it is fixed.

```rust
// An invalid expression is an Err to handle, never a panic.
let code_rule = Validator::pattern(r"^[A-Z]-\d{3}$", "Use A-101.")?;
let form = cx.new(|_| {
    Form::new(ValidateOn::Blur)
        .field("code", "A-101", [Validator::required(), code_rule.clone()])
        .field("weight", weight_text, [Validator::range(WEIGHT, NumberText::point())])
});
```

`pattern` panics on an invalid expression. Rules other than `required` pass an
empty value, so combine them with `required` when the field is mandatory.
A number's text and rule use the reader of its field: make the `NumberState`
first and start with the text of its `input()`.
Rules run in order; an async rule runs only when the others pass.

## Bind the inputs

`bind_input(&form, "code", &code_input, window, cx)` makes a text or number
input follow its field: changes and blur reach the form, a reset or `set_value`
reaches the input, and the input's focus is what `submit` focuses. Any other
control calls `set_value(name, text, window, cx)` and `blur(..)` itself.

```rust
FormRow::new("Sheet code")
    .error(self.form.read(cx).error("code"))
    .child(text_field(&self.code))
```

## Submit and reset

```rust
Button::new("save", "Save").primary().disabled(!form.can_submit())
    .on_click(move |_, window, cx| form.update(cx, |f, cx| f.submit(window, cx)))
```

`submit` checks every field, waits for async rules, then focuses the first
invalid field or emits `FormEvent::Submit(values)` and goes busy. `can_submit`
is false while any field is invalid, an async rule runs or the form is busy.
Subscribe to the form, save the values, then call `finish` (they become the new
initial values) or `fail` (the form stays dirty and editable). `set_error`
shows a refusal that only the server knows.

`reset` restores the initial values and clears errors and touched flags;
`is_dirty` and `dirty(name)` tell whether there is anything to reset or save.

## Loading, failed and empty

Keep a `Loadable<T>` in your view and draw it with `view`; the closure returns
`None` when there is nothing to show.

```rust
self.sheets.view(|sheets| (!sheets.is_empty()).then(|| list(sheets)))
    .empty(EmptyState::new(Glyph::Folder, "No sheets yet"))
    .on_retry(cx.listener(|this, _, _, cx| this.reload(cx)))
```

Set `Loadable::Loading` before you start, then `Ready` or `Failed(message)`
when the task ends. Default texts come from `strings::Text`, so they follow the
app's locale.

## A settings window

`SettingsView` is the body of a settings window: a search box over a list of
sections, and rows of label, description and one control, such as a switch or a
`Segmented`. Rebuild the rows at every render; the `SettingsState` entity keeps
search and scroll. `modified` shows a dot, `on_reset` its reset arrow, `locked`
a lock and `needs_restart` a restart mark. `state.reveal(key, window, cx)`
scrolls to a row and flashes it, except under reduced motion. Example:
[`gallery/settings.rs`](../../crates/graphite-ui/src/gallery/settings.rs).

```rust
SettingsView::new("settings", &state)
    .section(SettingsSection::new("files", "Files", Glyph::Save).row(
        SettingRow::new("files.compression", "Save compression")
            .description("Fast saves quicker; Smaller makes smaller files")
            .control(Segmented::new("compression", "Save compression", 0)
                .option("Fast").option("Smaller"))
            .modified(false)))
    .footer(Button::new("restart", "Restart now").primary())
```
