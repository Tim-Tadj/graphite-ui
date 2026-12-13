//! A cheat sheet of the registered commands' shortcuts and a field that
//! records the next key combination, for letting users rebind them.
use crate::commands::{Command, Commands};
use crate::display::{kbd, key_label};
use crate::field::frame;
use crate::icons::{Glyph, icon};
use crate::keymap::{self, KeymapIssue};
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement, Keystroke,
    MouseButton, ParentElement, RenderOnce, SharedString, Styled, Subscription, Window, px,
};

/// Every command that has a shortcut in `window`, in groups by the part of
/// the id before its first dot, as the keymap has it now; a command with
/// several shortcuts shows them all.
#[derive(IntoElement)]
pub struct ShortcutSheet {
    titles: Vec<(SharedString, SharedString)>,
    unbound: bool,
}

impl Default for ShortcutSheet {
    fn default() -> Self {
        Self::new()
    }
}

impl ShortcutSheet {
    pub fn new() -> Self {
        Self {
            titles: Vec::new(),
            unbound: false,
        }
    }
    /// Heads the commands whose ids start with `prefix.`; the default is the
    /// prefix with a capital.
    pub fn group(
        mut self,
        prefix: impl Into<SharedString>,
        title: impl Into<SharedString>,
    ) -> Self {
        self.titles.push((prefix.into(), title.into()));
        self
    }
    /// Also lists commands that have no shortcut.
    pub fn show_unbound(mut self) -> Self {
        self.unbound = true;
        self
    }

    fn title(&self, prefix: &str) -> SharedString {
        let named = self.titles.iter().find(|(p, _)| p == prefix);
        named.map_or_else(
            || {
                let mut chars = prefix.chars();
                let head = chars.next().map(|c| c.to_uppercase().chain(chars));
                head.map_or_else(String::new, Iterator::collect).into()
            },
            |(_, title)| title.clone(),
        )
    }
}

impl RenderOnce for ShortcutSheet {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut groups: Vec<(String, Vec<Command>)> = Vec::new();
        for command in Commands::all(window, cx) {
            if command.all_shortcut_keys().is_empty() && !self.unbound {
                continue;
            }
            let prefix = command
                .id()
                .split_once('.')
                .map_or("", |(prefix, _)| prefix);
            match groups.iter_mut().find(|(p, _)| p == prefix) {
                Some((_, commands)) => commands.push(command),
                None => groups.push((prefix.to_owned(), vec![command])),
            }
        }
        let metrics = theme::metrics();
        if groups.is_empty() {
            return text::hint(Text::ShortcutsEmpty.get()).into_any_element();
        }
        text::column()
            .gap(px(metrics.s12))
            .children(groups.iter().map(|(prefix, commands)| {
                let title = self.title(prefix);
                text::column()
                    .gap(px(metrics.s2))
                    .when_some((!title.is_empty()).then_some(title), |this, title| {
                        this.child(text::section_label(title))
                    })
                    .children(commands.iter().map(|command| {
                        let keys = command.all_shortcut_keys();
                        let face = if keys.is_empty() {
                            text::small(Text::HotkeyNone.get())
                                .faint()
                                .into_any_element()
                        } else {
                            text::row()
                                .gap(px(metrics.s8))
                                .children(keys.iter().map(|keys| kbd(keys)))
                                .into_any_element()
                        };
                        text::row()
                            .justify_between()
                            .h(px(metrics.row))
                            .child(text::body(command.label().clone()))
                            .child(face)
                    }))
            }))
            .into_any_element()
    }
}

/// Emitted by [`HotkeyState`] with the bindings now chosen, the primary first;
/// empty when cleared.
pub struct HotkeyChanged(pub Vec<SharedString>);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Ignore,
    Cancel,
    Clear,
    Keys(String),
}

pub(crate) fn decide(stroke: &Keystroke) -> Pick {
    let bare = !(stroke.modifiers.control
        || stroke.modifiers.alt
        || stroke.modifiers.shift
        || stroke.modifiers.platform
        || stroke.modifiers.function);
    match stroke.key.as_str() {
        _ if stroke.is_modifier_key() => Pick::Ignore,
        "escape" if bare => Pick::Cancel,
        "backspace" | "delete" if bare => Pick::Clear,
        _ => Pick::Keys(keymap::spell(stroke)),
    }
}

/// What a [`HotkeyInput`] edits: a free list of shortcuts, or those of a
/// registered command, which are rebound at once and show what else uses the
/// keys.
pub struct HotkeyState {
    keys: Vec<SharedString>,
    command: Option<SharedString>,
    notice: Option<SharedString>,
    focus: FocusHandle,
    recording: Option<Subscription>,
    adding: bool,
}

impl EventEmitter<HotkeyChanged> for HotkeyState {}

impl HotkeyState {
    /// Starts with `keys` in keystroke syntax, commas between several;
    /// subscribe to [`HotkeyChanged`].
    pub fn new(keys: Option<&str>, cx: &mut Context<Self>) -> Self {
        Self {
            keys: keys.map(keymap::split_bindings).unwrap_or_default(),
            command: None,
            notice: None,
            focus: cx.focus_handle(),
            recording: None,
            adding: false,
        }
    }
    /// Edits the shortcuts of the command `id` through [`Commands::bind_all`].
    pub fn for_command(id: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut state = Self::new(None, cx);
        state.command = Some(id.into());
        state
    }

    /// The bindings chosen, or for a command the ones now in effect.
    pub fn bindings(&self, window: &Window, cx: &App) -> Vec<SharedString> {
        let Some(id) = &self.command else {
            return self.keys.clone();
        };
        let command = Commands::get(id, window, cx);
        command.map_or_else(Vec::new, |c| c.all_shortcut_keys().to_vec())
    }

    /// Records the next keys; `add` keeps the bindings and appends to them,
    /// else the new keys replace them.
    fn begin(&mut self, add: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.notice = None;
        self.adding = add;
        let this = cx.weak_entity();
        self.recording = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| this.key(&event.keystroke, window, cx));
            }
        }));
        cx.notify();
    }

    fn key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            self.recording = None;
            cx.notify();
            return;
        }
        cx.stop_propagation();
        let keys = match decide(stroke) {
            Pick::Ignore => return,
            Pick::Cancel => None,
            Pick::Clear => (!self.adding).then(Vec::new),
            Pick::Keys(keys) if self.adding => {
                let mut all = self.bindings(window, cx);
                let spelled = keymap::canonical(&keys);
                if !all.iter().any(|have| keymap::canonical(have) == spelled) {
                    all.push(keys.into());
                }
                Some(all)
            }
            Pick::Keys(keys) => Some(vec![keys.into()]),
        };
        self.recording = None;
        if let Some(keys) = keys {
            self.set(keys, window, cx);
        }
        cx.notify();
    }

    fn remove(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) {
        let mut keys = self.bindings(window, cx);
        if index < keys.len() {
            keys.remove(index);
            self.set(keys, window, cx);
            cx.notify();
        }
    }

    fn set(&mut self, keys: Vec<SharedString>, window: &Window, cx: &mut Context<Self>) {
        if let Some(id) = self.command.clone() {
            let issues = Commands::bind_all(&id, &keys, cx);
            self.notice = notice(&id, &issues, window, cx);
        } else {
            self.keys = keys.clone();
        }
        cx.emit(HotkeyChanged(keys));
    }
}

fn notice(id: &str, issues: &[KeymapIssue], window: &Window, cx: &App) -> Option<SharedString> {
    let mut others: Vec<&SharedString> = issues
        .iter()
        .filter_map(|issue| match issue {
            KeymapIssue::Conflict { ids, .. } if ids.iter().any(|other| other == id) => {
                Some(ids.iter().filter(|other| *other != id))
            }
            _ => None,
        })
        .flatten()
        .collect();
    others.sort();
    others.dedup();
    if !others.is_empty() {
        let commands = Commands::all(window, cx);
        let names: Vec<String> = others
            .into_iter()
            .map(|other| {
                let found = commands.iter().find(|c| c.id() == other);
                found.map_or(other.to_string(), |c| c.label().to_string())
            })
            .collect();
        return Some(Text::HotkeyInUse.fill(&[("commands", &names.join(", "))]));
    }
    let invalid = issues
        .iter()
        .any(|issue| matches!(issue, KeymapIssue::Invalid { id: bad, .. } if bad == id));
    invalid.then(|| Text::HotkeyInvalid.get())
}

/// A field that records the next key combination: click it or press Enter,
/// then press the keys, which replace the bindings shown. Escape cancels and
/// Backspace clears; the plus adds a binding and a binding's cross removes it.
#[derive(IntoElement)]
pub struct HotkeyInput {
    state: Entity<HotkeyState>,
    width: f32,
    disabled: bool,
}

impl HotkeyInput {
    pub fn new(state: &Entity<HotkeyState>) -> Self {
        Self {
            state: state.clone(),
            width: theme::metrics().number_width,
            disabled: false,
        }
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for HotkeyInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let metrics = theme::metrics();
        let (keys, recording, notice, focus) = {
            let state = self.state.read(cx);
            let keys = state.bindings(window, cx);
            let recording = state.recording.is_some();
            (keys, recording, state.notice.clone(), state.focus.clone())
        };
        let (on_click, on_key) = (self.state.clone(), self.state.clone());
        let disabled = self.disabled;
        let focused = !disabled && focus.is_focused(window);
        let face = if recording {
            text::small(Text::HotkeyPrompt.get())
                .muted()
                .into_any_element()
        } else if keys.is_empty() {
            text::small(Text::HotkeyNone.get())
                .faint()
                .into_any_element()
        } else {
            let chips = keys.iter().enumerate().map(|(index, keys)| {
                let state = self.state.clone();
                text::row()
                    .flex_none()
                    .gap(px(metrics.s2))
                    .child(kbd(keys))
                    .when(!disabled, |this| {
                        this.child(
                            BaseButton::new(("remove-hotkey", index))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(metrics.tag_chip - 2.))
                                .text_color(p.faint)
                                .hover(|style| style.text_color(p.text))
                                .accessibility_label(
                                    Text::HotkeyRemove.fill(&[("keys", &key_label(keys))]),
                                )
                                .on_click(move |_, window, cx| {
                                    state.update(cx, |state, cx| state.remove(index, window, cx))
                                })
                                .child(icon(Glyph::Close, metrics.tag_remove)),
                        )
                    })
            });
            text::row()
                .gap(px(metrics.s8))
                .children(chips)
                .into_any_element()
        };
        let add = self.state.clone();
        let add_button = (!disabled && !recording).then(|| {
            BaseButton::new("add-hotkey")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(metrics.tag_chip - 2.))
                .ml_auto()
                .text_color(p.faint)
                .hover(|style| style.text_color(p.text))
                .accessibility_label(Text::HotkeyAdd.get())
                .on_click(move |_, window, cx| {
                    add.update(cx, |state, cx| state.begin(true, window, cx));
                })
                .child(icon(Glyph::Add, metrics.tag_remove))
        });
        text::column()
            .gap(px(metrics.s4))
            .child(
                frame(focused, disabled, window, cx)
                    .id(("hotkey", self.state.entity_id()))
                    .track_focus(&focus)
                    .flex()
                    .items_center()
                    .flex_none()
                    .w(px(self.width))
                    .h(px(metrics.control))
                    .px(px(metrics.s8))
                    .when(!disabled, |this| {
                        this.on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_click.update(cx, |state, cx| state.begin(false, window, cx));
                        })
                        .on_key_down(move |event, window, cx| {
                            let enter = matches!(event.keystroke.key.as_str(), "enter" | "space");
                            if enter {
                                on_key.update(cx, |state, cx| state.begin(false, window, cx));
                            }
                        })
                    })
                    .child(face)
                    .children(add_button),
            )
            .children(notice.map(|notice| text::small(notice).text_color(p.warning.text)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, command_scope};
    use gpui_kit::{AppContext, Global, ParentElement, Render, TestAppContext, div};

    struct Host(Entity<HotkeyState>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            command_scope(div().id("root")).child(HotkeyInput::new(&self.0))
        }
    }

    #[derive(Default)]
    struct Ran(Vec<&'static str>);
    impl Global for Ran {}

    #[gpui_kit::test]
    fn recording_binds_the_command_and_swallows_the_keys(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let (host, window) = cx
            .add_window_view(|_, cx| Host(cx.new(|cx| HotkeyState::for_command("file.save", cx))));
        let _commands = window.update(|window, cx| {
            crate::Commands::register_in(
                window,
                [
                    Command::new("file.save", "Save")
                        .shortcut("ctrl-s")
                        .on_run(|_, cx| cx.default_global::<Ran>().0.push("save")),
                    Command::new("edit.copy", "Copy")
                        .shortcut("ctrl-c")
                        .on_run(|_, cx| cx.default_global::<Ran>().0.push("copy")),
                ],
                cx,
            )
        });
        let state = window.update(|_, cx| host.read(cx).0.clone());
        let bound = |window: &mut gpui_kit::VisualTestContext| {
            window.update(|window, cx| {
                let keys = state.read(cx).bindings(window, cx);
                keys.iter().map(ToString::to_string).collect::<Vec<_>>()
            })
        };
        window.update(|window, cx| state.update(cx, |state, cx| state.begin(false, window, cx)));
        window.simulate_keystrokes("ctrl-c");
        window.update(|_, cx| {
            assert!(cx.default_global::<Ran>().0.is_empty());
            let state = state.read(cx);
            assert_eq!(state.notice.as_deref(), Some("Also used by Copy"));
            assert!(state.recording.is_none());
        });
        assert_eq!(bound(window), ["ctrl-c"]);
        window.simulate_keystrokes("ctrl-c");
        window.update(|_, cx| assert_eq!(cx.default_global::<Ran>().0.len(), 1));

        window.update(|window, cx| state.update(cx, |state, cx| state.begin(true, window, cx)));
        window.simulate_keystrokes("ctrl-shift-s");
        assert_eq!(bound(window), ["ctrl-c", "ctrl-shift-s"]);
        window.update(|window, cx| state.update(cx, |state, cx| state.begin(true, window, cx)));
        window.simulate_keystrokes("shift-ctrl-s");
        assert_eq!(bound(window), ["ctrl-c", "ctrl-shift-s"], "no duplicates");
        window.update(|window, cx| state.update(cx, |state, cx| state.remove(0, window, cx)));
        assert_eq!(bound(window), ["ctrl-shift-s"]);
        window.update(|window, cx| state.update(cx, |state, cx| state.begin(false, window, cx)));
        window.simulate_keystrokes("backspace");
        assert!(bound(window).is_empty());
    }

    #[test]
    fn a_recorded_key_is_ignored_cancelled_cleared_or_kept() {
        let shift = Keystroke {
            modifiers: Default::default(),
            key: "shift".into(),
            key_char: None,
        };
        assert_eq!(decide(&shift), Pick::Ignore);
        for (stroke, expected) in [
            ("escape", Pick::Cancel),
            ("backspace", Pick::Clear),
            ("delete", Pick::Clear),
            ("ctrl-escape", Pick::Keys("ctrl-escape".into())),
            ("ctrl-shift-s", Pick::Keys("ctrl-shift-s".into())),
            ("f7", Pick::Keys("f7".into())),
        ] {
            let stroke = Keystroke::parse(stroke).unwrap();
            assert_eq!(decide(&stroke), expected, "{stroke:?}");
        }
    }
}
