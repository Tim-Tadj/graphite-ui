//! A cheat sheet of the registered commands' shortcuts and a field that
//! records the next key combination, for letting users rebind them.
use crate::commands::{Command, Commands};
use crate::display::kbd;
use crate::field::frame;
use crate::keymap::{self, KeymapIssue};
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement, Keystroke,
    MouseButton, ParentElement, RenderOnce, SharedString, Styled, Subscription, Window, px,
};

/// Every command that has a shortcut in `window`, in groups by the part of
/// the id before its first dot, as the keymap has it now.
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
            if command.shortcut_keys().is_none() && !self.unbound {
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
                        let keys = command.shortcut_keys().map(kbd);
                        text::row()
                            .justify_between()
                            .h(px(metrics.row))
                            .child(text::body(command.label().clone()))
                            .child(
                                keys.unwrap_or_else(|| text::small(Text::HotkeyNone.get()).faint()),
                            )
                    }))
            }))
            .into_any_element()
    }
}

/// Emitted by [`HotkeyState`] with the keystrokes now chosen, `None` when
/// cleared.
pub struct HotkeyChanged(pub Option<SharedString>);

#[derive(Debug, PartialEq, Eq)]
enum Pick {
    Ignore,
    Cancel,
    Clear,
    Keys(String),
}

fn decide(stroke: &Keystroke) -> Pick {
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

/// What a [`HotkeyInput`] edits: a free shortcut, or that of a registered
/// command, which is rebound at once and shows what else uses the keys.
pub struct HotkeyState {
    keys: Option<SharedString>,
    command: Option<SharedString>,
    notice: Option<SharedString>,
    focus: FocusHandle,
    recording: Option<Subscription>,
}

impl EventEmitter<HotkeyChanged> for HotkeyState {}

impl HotkeyState {
    /// Starts with `keys` in keystroke syntax; subscribe to [`HotkeyChanged`].
    pub fn new(keys: Option<&str>, cx: &mut Context<Self>) -> Self {
        Self {
            keys: keys.map(|keys| keys.to_owned().into()),
            command: None,
            notice: None,
            focus: cx.focus_handle(),
            recording: None,
        }
    }
    /// Edits the shortcut of the command `id` through [`Commands::bind`].
    pub fn for_command(id: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        let mut state = Self::new(None, cx);
        state.command = Some(id.into());
        state
    }

    /// The keys chosen, or for a command the ones now in effect.
    pub fn keys(&self, window: &Window, cx: &App) -> Option<SharedString> {
        let Some(id) = &self.command else {
            return self.keys.clone();
        };
        let command = Commands::get(id, window, cx)?;
        command.shortcut_keys().map(|keys| keys.to_owned().into())
    }

    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.notice = None;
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
            Pick::Clear => Some(None),
            Pick::Keys(keys) => Some(Some(keys)),
        };
        self.recording = None;
        if let Some(keys) = keys {
            self.set(keys, window, cx);
        }
        cx.notify();
    }

    fn set(&mut self, keys: Option<String>, window: &Window, cx: &mut Context<Self>) {
        let keys: Option<SharedString> = keys.map(Into::into);
        if let Some(id) = self.command.clone() {
            let issues = Commands::bind(&id, keys.as_deref(), cx);
            self.notice = notice(&id, &issues, window, cx);
        } else {
            self.keys = keys.clone();
        }
        cx.emit(HotkeyChanged(keys));
    }
}

fn notice(id: &str, issues: &[KeymapIssue], window: &Window, cx: &App) -> Option<SharedString> {
    let others = issues.iter().find_map(|issue| match issue {
        KeymapIssue::Conflict { ids, .. } if ids.iter().any(|other| other == id) => {
            Some(ids.iter().filter(|other| *other != id))
        }
        _ => None,
    });
    if let Some(others) = others {
        let commands = Commands::all(window, cx);
        let names: Vec<String> = others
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
/// then press the keys. Escape cancels and Backspace clears.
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
            let keys = state.keys(window, cx);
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
        } else {
            match keys {
                Some(keys) => kbd(&keys).into_any_element(),
                None => text::small(Text::HotkeyNone.get())
                    .faint()
                    .into_any_element(),
            }
        };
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
                            on_click.update(cx, |state, cx| state.begin(window, cx));
                        })
                        .on_key_down(move |event, window, cx| {
                            let enter = matches!(event.keystroke.key.as_str(), "enter" | "space");
                            if enter {
                                on_key.update(cx, |state, cx| state.begin(window, cx));
                            }
                        })
                    })
                    .child(face),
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
        window.update(|window, cx| state.update(cx, |state, cx| state.begin(window, cx)));
        window.simulate_keystrokes("ctrl-c");
        window.update(|window, cx| {
            assert!(cx.default_global::<Ran>().0.is_empty());
            let state = state.read(cx);
            assert_eq!(state.keys(window, cx).as_deref(), Some("ctrl-c"));
            assert_eq!(state.notice.as_deref(), Some("Also used by Copy"));
            assert!(state.recording.is_none());
        });
        window.simulate_keystrokes("ctrl-c");
        window.update(|_, cx| assert_eq!(cx.default_global::<Ran>().0.len(), 1));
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
