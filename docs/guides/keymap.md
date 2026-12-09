# Shortcuts and rebinding

A `Command`'s shortcut is only its default. The application's `Keymap` maps
command ids to keystrokes and wins over it, at startup or later; menus,
tooltips, the ribbon, the toolbar and the palette show the binding in effect.
The gallery's menus page rebinds Grid with a recorder, beside a cheat sheet.

| Need | Use |
| --- | --- |
| Override or unbind shortcuts | `Commands::set_keymap` with a `Keymap` |
| Save and load the user's choices | `Keymap::to_text`, `Keymap::parse` |
| Know what clashes or is invalid | the `KeymapIssue`s it returns, `Commands::issues` |
| Let users press the keys they want | `HotkeyInput` on a `HotkeyState` |
| List every shortcut | `ShortcutSheet` |

## 1. Set a keymap

Keystrokes are written as in GPUI: `ctrl-shift-s`, `f7`, and chords such as
`ctrl-k ctrl-s`. A command left out keeps its default and one given no keys is
unbound. Setting a keymap before commands register is fine; it applies to them
when they do.

```rust
let issues = Commands::set_keymap(
    Keymap::new().bind("file.save", "ctrl-shift-s").unbind("view.grid"),
    cx,
);
Commands::bind("file.new", Some("ctrl-alt-n"), cx); // one command
Commands::reset_binding("file.new", cx);            // back to its default
```

## 2. Persist it

The text form is one `id = keys` line per override, with `#` comments; an
unbound command has nothing after the `=`.

```rust
std::fs::write(path, Commands::keymap(cx).to_text())?;
let (keymap, bad_lines) = Keymap::parse(&std::fs::read_to_string(path)?);
Commands::set_keymap(keymap, cx);
```

## 3. Conflicts

Nothing panics. An invalid shortcut leaves its command unbound
(`KeymapIssue::Invalid`); keys that two commands share, or a command and the
chrome's F10, Alt, Ctrl+F1 or Escape, are `KeymapIssue::Conflict` and the one
bound last wins. Report them however suits the application:

```rust
for issue in Commands::set_keymap(keymap, cx) {
    eprintln!("keymap: {issue}");
}
```

## 4. Cheat sheet and recorder

`ShortcutSheet::new()` lists the commands that have a shortcut, grouped by the
id before its first dot (`file.save` is under File); `.group(prefix, title)`
names a group and `.show_unbound()` adds the rest. It reads the registry at
every render, so it follows rebinding.

`HotkeyState::for_command(id, cx)` edits a registered command: click the field
or press Enter, then the keys; Escape cancels and Backspace unbinds. The new
keys are bound at once and a clash is shown under the field. `HotkeyState::new`
edits a free value instead; subscribe to `HotkeyChanged`.

```rust
let state = cx.new(|cx| HotkeyState::for_command("view.grid", cx));
HotkeyInput::new(&state).width(160.)
ShortcutSheet::new().group("view", "View")
```
