//! An editor for the keymap: every registered command with its shortcuts, a
//! search over them, key capture with chords, a warning that names the
//! command already using the keys, and per-row and whole reset. It changes
//! the keymap of [`Commands`] at once; save `Commands::keymap(cx).to_text()`
//! when it emits [`ShortcutsChanged`].
use crate::button::{Button, IconButton};
use crate::commands::Commands;
use crate::display::{kbd, key_label};
use crate::field::{frame, search_field};
use crate::icons::Glyph;
use crate::keymap::{self, Keymap};
use crate::scroll::ScrollFrame;
use crate::settings::{keyed, matches, terms};
use crate::shortcuts::{Pick, decide};
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use crate::{InputEvent, InputState};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, Keystroke, MouseButton, ParentElement, RenderOnce, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};

/// Emitted by [`ShortcutEditorState`] after the keymap changed.
pub struct ShortcutsChanged;

/// A command as the editor sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub id: SharedString,
    pub label: SharedString,
    pub keys: Vec<SharedString>,
    pub base: Vec<SharedString>,
}

impl Entry {
    fn is_changed(&self) -> bool {
        self.keys != self.base
    }
}

/// Whether two bindings cannot both fire: the same chord, or one the start of
/// the other, which would make the longer unreachable.
fn overlap(a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (keymap::canonical(a), keymap::canonical(b)) else {
        return false;
    };
    let (a, b): (Vec<_>, Vec<_>) = (a.split(' ').collect(), b.split(' ').collect());
    a.iter().zip(&b).all(|(x, y)| x == y)
}

/// The commands other than `id` that already use `keys`.
pub(crate) fn clashes<'a>(entries: &'a [Entry], id: &str, keys: &str) -> Vec<&'a Entry> {
    let uses = |e: &&Entry| e.keys.iter().any(|have| overlap(have, keys));
    entries.iter().filter(|e| e.id != id).filter(uses).collect()
}

fn entries(window: &Window, cx: &App) -> Vec<Entry> {
    let commands = Commands::all(window, cx);
    let profile = Commands::profile(cx);
    commands
        .iter()
        .map(|c| Entry {
            id: c.id().clone(),
            label: c.label().clone(),
            keys: c.all_shortcut_keys().to_vec(),
            base: profile
                .get(c.id())
                .map(<[_]>::to_vec)
                .unwrap_or_else(|| c.default_shortcuts().to_vec()),
        })
        .collect()
}

enum Mode {
    Idle,
    /// Keystrokes taken so far, spelled as keymap text.
    Recording {
        id: SharedString,
        strokes: Vec<String>,
    },
    /// Keys chosen that other commands use; Enter replaces, Escape cancels.
    Confirm {
        id: SharedString,
        keys: String,
        others: Vec<Entry>,
    },
}

/// What a [`ShortcutEditor`] keeps between renders: the search, the capture
/// in progress and the scroll position.
pub struct ShortcutEditorState {
    search: Entity<InputState>,
    query: SharedString,
    scroll: ScrollHandle,
    mode: Mode,
    focus: Option<FocusHandle>,
    capture: Option<Subscription>,
    _search: Subscription,
}

impl EventEmitter<ShortcutsChanged> for ShortcutEditorState {}

fn bare(stroke: &Keystroke, key: &str) -> bool {
    let m = stroke.modifiers;
    stroke.key == key && !(m.control || m.alt || m.shift || m.platform || m.function)
}

impl ShortcutEditorState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(Text::ShortcutsSearch.get().to_string())
        });
        let subscription = cx.subscribe(&search, |this, search, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = search.read(cx).value();
                cx.notify();
            }
        });
        Self {
            search,
            query: SharedString::default(),
            scroll: ScrollHandle::new(),
            mode: Mode::Idle,
            focus: None,
            capture: None,
            _search: subscription,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether a shortcut is being captured.
    pub fn capturing(&self) -> bool {
        !matches!(self.mode, Mode::Idle)
    }

    /// Starts capturing a new shortcut for the command `id`; `focus` is the
    /// handle of the field that shows it, which must keep focus meanwhile.
    pub fn begin(
        &mut self,
        id: impl Into<SharedString>,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        focus.focus(window, cx);
        self.focus = Some(focus.clone());
        self.mode = Mode::Recording {
            id: id.into(),
            strokes: Vec::new(),
        };
        let this = cx.weak_entity();
        self.capture = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| this.key(&event.keystroke, window, cx));
            }
        }));
        cx.notify();
    }

    fn end(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Idle;
        self.capture = None;
        cx.notify();
    }

    fn key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let held = self.focus.as_ref().is_some_and(|f| f.is_focused(window));
        if !held {
            return self.end(cx);
        }
        cx.stop_propagation();
        match std::mem::replace(&mut self.mode, Mode::Idle) {
            Mode::Recording { id, mut strokes } => match decide(stroke) {
                Pick::Ignore => self.mode = Mode::Recording { id, strokes },
                Pick::Cancel => self.end(cx),
                Pick::Clear if strokes.is_empty() => {
                    self.set(&id, &[], window, cx);
                    self.end(cx);
                }
                Pick::Clear => {
                    strokes.pop();
                    self.mode = Mode::Recording { id, strokes };
                }
                Pick::Keys(_) if bare(stroke, "enter") => {
                    if strokes.is_empty() {
                        self.mode = Mode::Recording { id, strokes };
                    } else {
                        self.choose(id, strokes.join(" "), window, cx);
                    }
                }
                Pick::Keys(keys) => {
                    strokes.push(keys);
                    self.mode = Mode::Recording { id, strokes };
                }
            },
            Mode::Confirm { id, keys, others } => {
                if bare(stroke, "enter") {
                    self.replace(&id, &keys, &others, cx);
                    self.end(cx);
                } else if bare(stroke, "escape") {
                    self.end(cx);
                } else {
                    self.mode = Mode::Confirm { id, keys, others };
                }
            }
            Mode::Idle => {}
        }
        cx.notify();
    }

    fn choose(&mut self, id: SharedString, keys: String, window: &Window, cx: &mut Context<Self>) {
        let all = entries(window, cx);
        let others: Vec<Entry> = clashes(&all, &id, &keys).into_iter().cloned().collect();
        if others.is_empty() {
            self.set(&id, &[keys.into()], window, cx);
            self.end(cx);
        } else {
            self.mode = Mode::Confirm { id, keys, others };
        }
    }

    fn set(&mut self, id: &str, keys: &[SharedString], _: &Window, cx: &mut Context<Self>) {
        Commands::bind_all(id, keys, cx);
        cx.emit(ShortcutsChanged);
    }

    /// Takes `keys` from the commands in `others` and gives them to `id`.
    fn replace(&mut self, id: &str, keys: &str, others: &[Entry], cx: &mut Context<Self>) {
        let mut map = Commands::keymap(cx);
        for other in others {
            let kept = other.keys.iter().filter(|have| !overlap(have, keys));
            map = map.bind_all(other.id.clone(), kept.cloned());
        }
        map = map.bind_all(id.to_owned(), [keys.to_owned()]);
        Commands::set_keymap(map, cx);
        cx.emit(ShortcutsChanged);
    }

    /// Returns the command `id` to the active profile's shortcuts.
    pub fn reset(&mut self, id: &str, cx: &mut Context<Self>) {
        Commands::reset_binding(id, cx);
        cx.emit(ShortcutsChanged);
        cx.notify();
    }

    /// Returns every command to the active profile's shortcuts.
    pub fn reset_all(&mut self, cx: &mut Context<Self>) {
        Commands::set_keymap(Keymap::new(), cx);
        cx.emit(ShortcutsChanged);
        cx.notify();
    }
}

/// The searchable list of commands and their shortcuts.
#[derive(IntoElement)]
pub struct ShortcutEditor {
    id: ElementId,
    state: Entity<ShortcutEditorState>,
}

impl ShortcutEditor {
    pub fn new(id: impl Into<ElementId>, state: &Entity<ShortcutEditorState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
        }
    }
}

impl RenderOnce for ShortcutEditor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (m, p) = (theme::metrics(), palette());
        let state = self.state.read(cx);
        let (search, query, scroll) = (
            state.search.clone(),
            state.query.clone(),
            state.scroll.clone(),
        );
        let active = match &state.mode {
            Mode::Idle => None,
            Mode::Recording { id, strokes } => Some((id.clone(), strokes.clone(), None)),
            Mode::Confirm { id, keys, others } => {
                Some((id.clone(), vec![keys.clone()], Some(others.clone())))
            }
        };
        let terms = terms(&query);
        let all = entries(window, cx);
        let changed = all.iter().any(Entry::is_changed);
        let rows = all.into_iter().filter_map(|entry| {
            let hit = matches(&terms, &entry.label, "", &entry.id)?;
            Some((entry, hit.label))
        });
        let rows: Vec<AnyElement> = rows
            .map(|(entry, mark)| {
                let id = entry.id.clone();
                let focus = window
                    .use_keyed_state((self.id.clone(), id.clone()), cx, |_, cx| cx.focus_handle())
                    .read(cx)
                    .clone();
                let focused = focus.is_focused(window);
                let mine = active.as_ref().filter(|(a, ..)| *a == id);
                let face = match mine {
                    Some((_, strokes, _)) if strokes.is_empty() => {
                        text::small(Text::ShortcutsRecord.get()).into_any_element()
                    }
                    Some((_, strokes, _)) => kbd(&strokes.join(" ")).into_any_element(),
                    None if entry.keys.is_empty() => text::small(Text::HotkeyNone.get())
                        .faint()
                        .into_any_element(),
                    None => text::row()
                        .gap(px(m.s8))
                        .children(entry.keys.iter().map(|keys| kbd(keys)))
                        .into_any_element(),
                };
                let label = Text::ShortcutsChange.fill(&[("command", &entry.label)]);
                let begin = (self.state.clone(), id.clone(), focus.clone());
                let enter = begin.clone();
                let field = frame(focused || mine.is_some(), false, window, cx)
                    .id(keyed("shortcut", &id))
                    .test_support()
                    .track_focus(&focus.clone().tab_stop(true))
                    .role(Role::Button)
                    .aria_label(label)
                    .flex()
                    .items_center()
                    .flex_none()
                    .w(px(m.name_column * 2.))
                    .h(px(m.control))
                    .px(px(m.s8))
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        let (state, id, focus) = &begin;
                        state.update(cx, |s, cx| s.begin(id.clone(), focus, window, cx));
                    })
                    .on_key_down(move |event, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space" | "f2") {
                            let (state, id, focus) = &enter;
                            state.update(cx, |s, cx| s.begin(id.clone(), focus, window, cx));
                        }
                    })
                    .child(face);
                let reset = entry.is_changed().then(|| {
                    let state = self.state.clone();
                    let target = id.clone();
                    IconButton::new(
                        keyed("reset-shortcut", &id),
                        Glyph::Undo,
                        Text::ShortcutsReset.fill(&[("command", &entry.label)]),
                    )
                    .small()
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.reset(&target, cx)))
                });
                let conflict = mine
                    .and_then(|(_, _, others)| others.as_ref())
                    .map(|others| {
                        let names: Vec<_> = others.iter().map(|o| o.label.to_string()).collect();
                        let keys =
                            mine.map_or_else(String::new, |(_, strokes, _)| strokes.join(" "));
                        let (replace, cancel) = (self.state.clone(), self.state.clone());
                        let (target, taken) = (id.clone(), others.clone());
                        text::row()
                            .gap(px(m.s8))
                            .child(
                                text::small(Text::ShortcutsConflict.fill(&[
                                    ("keys", &key_label(&keys)),
                                    ("command", &names.join(", ")),
                                ]))
                                .text_color(p.warning.text),
                            )
                            .child(
                                Button::new(keyed("replace", &id), Text::ShortcutsReplace.get())
                                    .small()
                                    .on_click(move |_, _, cx| {
                                        replace.update(cx, |s, cx| {
                                            s.replace(&target, &keys, &taken, cx);
                                            s.end(cx);
                                        })
                                    }),
                            )
                            .child(
                                Button::new(keyed("cancel", &id), Text::ShortcutsCancel.get())
                                    .small()
                                    .ghost()
                                    .on_click(move |_, _, cx| cancel.update(cx, |s, cx| s.end(cx))),
                            )
                    });
                text::column()
                    .flex_none()
                    .px(px(m.s16))
                    .py(px(m.s4))
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        text::row()
                            .gap(px(m.s16))
                            .min_h(px(m.row))
                            .child(text::marked_all(entry.label.clone(), mark).flex_1())
                            .child(field)
                            .child(div().flex_none().w(px(m.control)).children(reset)),
                    )
                    .children(conflict)
                    .into_any_element()
            })
            .collect();

        let reset_all = {
            let state = self.state.clone();
            Button::new(
                (self.id.clone(), "reset-all"),
                Text::ShortcutsResetAll.get(),
            )
            .disabled(!changed)
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.reset_all(cx)))
        };
        text::column()
            .id(self.id.clone())
            .size_full()
            .child(
                text::row()
                    .flex_none()
                    .gap(px(m.s8))
                    .p(px(m.s8))
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().flex_1().child(search_field(&search)))
                    .child(reset_all),
            )
            .child(
                div().relative().flex_1().min_h_0().child(
                    div().absolute().size_full().child(
                        ScrollFrame::new(
                            (self.id, "rows"),
                            div()
                                .id("shortcut-rows")
                                .size_full()
                                .flex()
                                .flex_col()
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .children(rows),
                        )
                        .vertical(&scroll),
                    ),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{By, open_view};
    use crate::{Command, command_scope};
    use gpui_kit::{Context, ParentElement, Render, TestAppContext};

    fn entry(id: &str, keys: &[&str]) -> Entry {
        let keys: Vec<_> = keys.iter().map(|k| (*k).to_owned().into()).collect();
        Entry {
            id: id.to_owned().into(),
            label: id.to_owned().into(),
            keys: keys.clone(),
            base: keys,
        }
    }

    #[test]
    fn keys_clash_with_the_same_chord_or_one_that_starts_it() {
        let all = [
            entry("save", &["ctrl-s"]),
            entry("settings", &["ctrl-k ctrl-s"]),
            entry("copy", &["ctrl-c", "ctrl-insert"]),
            entry("palette", &["ctrl-shift-p"]),
            entry("none", &[]),
        ];
        for (id, keys, expected) in [
            ("new", "ctrl-s", vec!["save"]),
            ("new", "shift-ctrl-p", vec!["palette"]),
            ("new", "ctrl-k", vec!["settings"]),
            ("new", "ctrl-k ctrl-s", vec!["settings"]),
            ("new", "ctrl-k ctrl-x", vec![]),
            ("new", "ctrl-insert", vec!["copy"]),
            ("save", "ctrl-s", vec![]),
            ("new", "f5", vec![]),
        ] {
            let found: Vec<_> = clashes(&all, id, keys).iter().map(|e| &*e.id).collect();
            assert_eq!(found, expected, "{id} {keys}");
        }
    }

    struct Host(Entity<ShortcutEditorState>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            command_scope(div().id("root").w(px(800.)).h(px(600.)))
                .child(ShortcutEditor::new("editor", &self.0))
        }
    }

    fn bindings(id: &'static str, win: &mut crate::testing::TestWindow<Host>) -> Vec<String> {
        win.update(|window, cx| {
            let command = Commands::get(id, window, cx).expect("registered");
            command
                .all_shortcut_keys()
                .iter()
                .map(ToString::to_string)
                .collect()
        })
    }

    #[gpui_kit::test]
    fn capture_conflict_replace_and_reset(cx: &mut TestAppContext) {
        let mut win = open_view(cx, |window, cx| {
            Host(cx.new(|cx| ShortcutEditorState::new(window, cx)))
        });
        let _commands = win.update(|window, cx| {
            Commands::register_in(
                window,
                [
                    Command::new("file.save", "Save").shortcut("ctrl-s"),
                    Command::new("edit.copy", "Copy").shortcut("ctrl-c"),
                    Command::new("view.grid", "Grid"),
                ],
                cx,
            )
        });
        win.update_view(|_, _, cx| cx.notify());
        let view = win.view().clone();
        let state = win.update(|_, cx| view.read(cx).0.clone());
        let begin = |win: &mut crate::testing::TestWindow<Host>, label: &str| {
            let name = Text::ShortcutsChange.fill(&[("command", &label)]);
            win.click(By::role(Role::Button, name));
            win.update(|_, cx| assert!(state.read(cx).capturing(), "{label}"));
        };

        begin(&mut win, "Grid");
        win.press("ctrl-k");
        win.press("ctrl-g");
        win.press("enter");
        assert_eq!(bindings("view.grid", &mut win), ["ctrl-k ctrl-g"]);

        begin(&mut win, "Grid");
        win.press("ctrl-s");
        win.press("enter");
        win.update(|_, cx| assert!(matches!(state.read(cx).mode, Mode::Confirm { .. })));
        assert_eq!(
            bindings("view.grid", &mut win),
            ["ctrl-k ctrl-g"],
            "not yet"
        );
        win.press("escape");
        assert_eq!(bindings("file.save", &mut win), ["ctrl-s"]);

        begin(&mut win, "Grid");
        win.press("ctrl-s");
        win.press("enter");
        win.press("enter");
        assert_eq!(bindings("view.grid", &mut win), ["ctrl-s"]);
        assert!(bindings("file.save", &mut win).is_empty());

        win.update(|_, cx| state.update(cx, |s, cx| s.reset("view.grid", cx)));
        assert!(bindings("view.grid", &mut win).is_empty());
        win.update(|_, cx| state.update(cx, |s, cx| s.reset_all(cx)));
        assert_eq!(bindings("file.save", &mut win), ["ctrl-s"]);
        win.update(|_, cx| assert!(Commands::keymap(cx).is_empty()));

        win.update(|_, cx| {
            let profile = Keymap::new()
                .bind("file.save", "ctrl-shift-s")
                .bind("view.grid", "ctrl-g");
            Commands::set_profile(profile, cx);
        });
        win.update_view(|_, _, cx| cx.notify());
        assert_eq!(bindings("file.save", &mut win), ["ctrl-shift-s"]);
        assert_eq!(bindings("view.grid", &mut win), ["ctrl-g"]);
        let reset = |win: &mut crate::testing::TestWindow<Host>, label: &str| {
            let name = Text::ShortcutsReset.fill(&[("command", &label)]);
            win.find(By::role(Role::Button, name)).is_some()
        };
        assert!(!reset(&mut win, "Save"), "no marker under the profile");
        begin(&mut win, "Save");
        win.press("ctrl-alt-s");
        win.press("enter");
        assert_eq!(bindings("file.save", &mut win), ["ctrl-alt-s"]);
        assert!(reset(&mut win, "Save"), "marker once an override differs");
        win.update(|_, cx| state.update(cx, |s, cx| s.reset("file.save", cx)));
        assert_eq!(
            bindings("file.save", &mut win),
            ["ctrl-shift-s"],
            "reset returns to the profile, not the default"
        );
        assert!(!reset(&mut win, "Save"));
        begin(&mut win, "Save");
        win.press("ctrl-alt-s");
        win.press("enter");
        win.update(|_, cx| state.update(cx, |s, cx| s.reset_all(cx)));
        assert_eq!(bindings("file.save", &mut win), ["ctrl-shift-s"]);
        assert_eq!(bindings("view.grid", &mut win), ["ctrl-g"]);
        assert!(win.update(|_, cx| Commands::keymap(cx).is_empty()));
    }
}
