# Shortcuts and rebinding

A `Command`'s shortcuts are only its defaults. A profile `Keymap` sits over
them and the application's `Keymap` of overrides over that, at startup or
later. A command
may have several; the first is its primary one, which menus, tooltips, the
ribbon and the toolbar show, while the palette and `ShortcutSheet` show all.
The gallery's menus page rebinds Grid with a recorder, beside a cheat sheet.

| Need | Use |
| --- | --- |
| Override or unbind shortcuts | `Commands::set_keymap` with a `Keymap` |
| Save and load the user's choices | `Keymap::to_text`, `Keymap::parse` |
| Know what clashes or is invalid | the `KeymapIssue`s it returns, `Commands::issues` |
| Let users press the keys they want | `HotkeyInput` on a `HotkeyState` |
| Let users edit every shortcut, with conflicts and reset | `ShortcutEditor` on a `ShortcutEditorState`; save `Commands::keymap(cx).to_text()` on `ShortcutsChanged` |
| List every shortcut | `ShortcutSheet` |

## 1. Set a keymap

Keystrokes are written as in GPUI: `ctrl-shift-s`, `f7`, and chords such as
`ctrl-k ctrl-s`; commas separate several bindings, as in `ctrl-y, ctrl-shift-z`.
A command left out keeps its defaults and one given no keys is unbound. Setting
a keymap before commands register is fine; it applies to them when they do.

```rust
let issues = Commands::set_keymap(
    Keymap::new().bind("file.save", "ctrl-shift-s").unbind("view.grid"),
    cx,
);
Commands::bind("file.new", Some("ctrl-alt-n"), cx); // one command
Commands::reset_binding("file.new", cx);            // back to the active profile
```

## 2. Several shortcuts and the platform

Give a command defaults with `.shortcuts([..])`; `.shortcut(..)` sets one.
Write the platform's main modifier as `secondary-`: Ctrl on Windows and Linux,
Cmd on macOS. `UndoStack::commands` does this: undo is `secondary-z`; redo is
Ctrl+Y and `secondary-shift-z` (only the latter on macOS).

```rust
Command::new("edit.redo", "Redo").shortcuts(["ctrl-y", "secondary-shift-z"])
Commands::bind_all("edit.redo", &["ctrl-y".into(), "f4".into()], cx);
```

## 3. Persist it

The text form is one `id = keys` line per override, with `#` comments; an
unbound command has nothing after the `=`. Files with one shortcut per line
read as before.

```rust
std::fs::write(path, Commands::keymap(cx).to_text())?;
let (keymap, bad_lines) = Keymap::parse(&std::fs::read_to_string(path)?);
Commands::set_keymap(keymap, cx);
```

## 4. Conflicts

Nothing panics. An invalid shortcut is not bound (`KeymapIssue::Invalid`);
keys that two commands share, or a command and the chrome's F10, Alt, Ctrl+F1
or Escape, are `KeymapIssue::Conflict` and the one bound last wins. Every
binding of every command is checked, and `secondary-z` equals `ctrl-z` where
that is the main modifier. Report them however suits the application:

```rust
for issue in Commands::set_keymap(keymap, cx) {
    eprintln!("keymap: {issue}");
}
```

## 5. Cheat sheet and recorder

`ShortcutSheet::new()` lists the commands that have a shortcut, all of each,
grouped by the
id before its first dot (`file.save` is under File); `.group(prefix, title)`
names a group and `.show_unbound()` adds the rest. It reads the registry at
every render, so it follows rebinding.

`HotkeyState::for_command(id, cx)` edits a registered command: click the field
or press Enter, then the keys, which replace its bindings; Escape cancels and
Backspace unbinds. The plus adds a binding and a binding's cross removes it.
Changes are bound at once and a clash is shown under the field.
`HotkeyState::new` edits a free list instead; subscribe to `HotkeyChanged`.

```rust
let state = cx.new(|cx| HotkeyState::for_command("view.grid", cx));
HotkeyInput::new(&state).width(160.)
ShortcutSheet::new().group("view", "View")
```

## 6. Profiles

A `KeyProfile` is a named delta from the defaults: where its keys differ from
a command's defaults, including unbound. `Commands::set_profile` puts it under
the overrides at once, keeping every override; `reset_binding` and Reset all
return to it. Its text form is `riffle-keys 1`, then `name` and `base` lines,
then the delta rows; parse it against the registered ids and report the issues
either way. A `ProfileStore` holds custom profiles by validated unique name;
the application owns their `<slug>.riffle-keys` files.

```rust
Commands::set_profile(Keymap::new().bind("file.save", "ctrl-shift-s"), cx);
let saved = KeyProfile::from_effective("Site team", "revu", &defaults, &effective);
std::fs::write(path, saved.to_text())?;
let (profile, skipped) = KeyProfile::parse(&std::fs::read_to_string(path)?, &known)?;
```
