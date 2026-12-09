//! The command registry: each command is defined once and every opener (menu
//! bar, ribbon, toolbar, context menu, palette) reads its label, icon,
//! shortcut and state from here. GPUI actions are static types, so every
//! command id travels in one [`RunCommand`] action, sent to the view that had
//! focus when the opener was used. A view answers the ids it owns with
//! `on_action` and propagates the rest; [`command_scope`] at the window root
//! runs the registered handler and propagates again when nothing ran.
use gpui_kit::{
    Action, App, FocusHandle, Global, InteractiveElement, KeyBinding, SharedString, Subscription,
    Window, WindowId, actions,
};
use std::any::TypeId;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

actions!(graphite_ui, [FocusMenuBar, ToggleRibbon]);

mod keys {
    gpui_kit::actions!(graphite_ui, [AltReleased, DismissChrome]);
}
use keys::AltReleased;
pub(crate) use keys::DismissChrome;

/// The key context of [`command_scope`]; command shortcuts, F10, Alt and
/// Ctrl+F1 are bound to it, so any deeper context (a text field) wins.
pub const COMMAND_SCOPE: &str = "GraphiteCommands";

/// Runs the command `id`; bound to every command shortcut.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = graphite_ui, no_json)]
pub struct RunCommand {
    pub id: SharedString,
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Test = Rc<dyn Fn(&Window, &App) -> bool>;
type Provide = Rc<dyn Fn(&str, &Window, &App) -> Option<CommandState>>;
type ChromeHandler = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// What an opener shows for a command right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandState {
    pub enabled: bool,
    /// `None` for a command that is not a toggle.
    pub checked: Option<bool>,
}

/// One command: what openers show and what runs.
#[derive(Clone)]
pub struct Command {
    id: SharedString,
    label: SharedString,
    glyph: Option<SharedString>,
    shortcut: Option<&'static str>,
    enabled: Option<Test>,
    checked: Option<Test>,
    run: Option<Run>,
}

impl Command {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            glyph: None,
            shortcut: None,
            enabled: None,
            checked: None,
            run: None,
        }
    }
    pub fn icon(mut self, glyph: impl gpui_kit::component::IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    /// In keystroke syntax, such as `ctrl-s`; registering binds it.
    pub fn shortcut(mut self, keys: &'static str) -> Self {
        self.shortcut = Some(keys);
        self
    }
    /// Asked at every render, after any [`Commands::provide`]r of the focus.
    pub fn enabled_when(mut self, f: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        self.enabled = Some(Rc::new(f));
        self
    }
    /// Makes the command a toggle; asked like [`Self::enabled_when`].
    pub fn checked_when(mut self, f: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        self.checked = Some(Rc::new(f));
        self
    }
    /// The fallback handler, run when no focused view answers the id itself.
    pub fn on_run(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.run = Some(Rc::new(f));
        self
    }

    pub fn id(&self) -> &SharedString {
        &self.id
    }
    pub fn label(&self) -> &SharedString {
        &self.label
    }
    pub(crate) fn glyph(&self) -> Option<SharedString> {
        self.glyph.clone()
    }
    pub fn shortcut_keys(&self) -> Option<&'static str> {
        self.shortcut
    }
    fn own_state(&self, window: &Window, cx: &App) -> CommandState {
        CommandState {
            enabled: self.enabled.as_ref().is_none_or(|f| f(window, cx)),
            checked: self.checked.as_ref().map(|f| f(window, cx)),
        }
    }
}

struct Entry {
    token: usize,
    window: Option<WindowId>,
    command: Command,
}

#[derive(Default)]
struct Registry {
    next: usize,
    entries: Vec<Entry>,
    providers: Vec<(usize, FocusHandle, Provide)>,
    chrome: Vec<(usize, WindowId, TypeId, ChromeHandler)>,
    alt_used: Vec<WindowId>,
}

impl Registry {
    fn token(&mut self) -> usize {
        self.next += 1;
        self.next
    }
}

/// The application's commands, kept as a GPUI global. Each registration
/// lives as long as the [`Subscription`] it returns.
#[derive(Default)]
pub struct Commands(Rc<RefCell<Registry>>);

impl Global for Commands {}

fn shared(cx: &mut App) -> Rc<RefCell<Registry>> {
    cx.default_global::<Commands>().0.clone()
}

fn removal(cx: &mut App, remove: impl FnOnce(&mut Registry) + 'static) -> Subscription {
    let weak: Weak<RefCell<Registry>> = Rc::downgrade(&shared(cx));
    Subscription::new(move || {
        if let Some(registry) = weak.upgrade() {
            remove(&mut registry.borrow_mut());
        }
    })
}

impl Commands {
    /// Adds or replaces commands by id for every window. Their handlers live
    /// until the subscription drops; a dropped command's shortcut stops
    /// consuming its key at once and leaves the keymap at the next change.
    pub fn register(commands: impl IntoIterator<Item = Command>, cx: &mut App) -> Subscription {
        Self::add(None, commands, cx)
    }

    /// Like [`Self::register`], but only for `window`, where these take
    /// precedence over app-wide commands with the same id; handlers that hold
    /// one window's entities belong here.
    pub fn register_in(
        window: &Window,
        commands: impl IntoIterator<Item = Command>,
        cx: &mut App,
    ) -> Subscription {
        Self::add(Some(window.window_handle().window_id()), commands, cx)
    }

    fn add(
        window: Option<WindowId>,
        commands: impl IntoIterator<Item = Command>,
        cx: &mut App,
    ) -> Subscription {
        let registry = shared(cx);
        let tokens: Vec<usize> = {
            let mut registry = registry.borrow_mut();
            let mut tokens = Vec::new();
            for command in commands {
                registry
                    .entries
                    .retain(|e| e.window != window || e.command.id != command.id);
                let token = registry.token();
                registry.entries.push(Entry {
                    token,
                    window,
                    command,
                });
                tokens.push(token);
            }
            tokens
        };
        sync_bindings(&registry, cx);
        removal(cx, move |registry| {
            registry.entries.retain(|e| !tokens.contains(&e.token))
        })
    }

    /// The command `id` as `window` sees it.
    pub fn get(id: &str, window: &Window, cx: &App) -> Option<Command> {
        let here = window.window_handle().window_id();
        let registry = cx.try_global::<Commands>()?.0.borrow();
        let visible = registry
            .entries
            .iter()
            .filter(|e| e.command.id == id && e.window.is_none_or(|w| w == here));
        visible
            .max_by_key(|e| e.window.is_some())
            .map(|e| e.command.clone())
    }

    /// Lets the view that owns `focus` decide the state of the ids it answers,
    /// while focus is in it; the innermost provider is asked first.
    pub fn provide(
        focus: &FocusHandle,
        cx: &mut App,
        f: impl Fn(&str, &Window, &App) -> Option<CommandState> + 'static,
    ) -> Subscription {
        let registry = shared(cx);
        let token = registry.borrow_mut().token();
        let entry = (token, focus.clone(), Rc::new(f) as Provide);
        registry.borrow_mut().providers.push(entry);
        removal(cx, move |registry| {
            registry.providers.retain(|p| p.0 != token)
        })
    }

    /// The state of `id` for a command sent to `target`, or to the focused
    /// element when `target` is `None`.
    pub fn state(
        id: &str,
        target: Option<&FocusHandle>,
        window: &Window,
        cx: &App,
    ) -> Option<CommandState> {
        let command = Self::get(id, window, cx)?;
        let target = target.cloned().or_else(|| window.focused(cx));
        let mut providers: Vec<(FocusHandle, Provide)> = target
            .as_ref()
            .and_then(|_| cx.try_global::<Commands>())
            .map(|registry| {
                let registry = registry.0.borrow();
                let reaches = |h: &FocusHandle| {
                    target
                        .as_ref()
                        .is_some_and(|t| h == t || h.contains(t, window))
                };
                let found = registry.providers.iter().filter(|p| reaches(&p.1));
                found.map(|p| (p.1.clone(), p.2.clone())).collect()
            })
            .unwrap_or_default();
        providers.sort_by(|a, b| {
            let (inner, outer) = (b.0.contains(&a.0, window), a.0.contains(&b.0, window));
            inner.cmp(&outer).reverse()
        });
        providers
            .iter()
            .find_map(|(_, f)| f(id, window, cx))
            .or_else(|| Some(command.own_state(window, cx)))
    }

    /// Sends [`RunCommand`] to the focused element once the current event is
    /// done.
    pub fn dispatch(id: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        Self::dispatch_to(id, None, window, cx)
    }

    /// Sends [`RunCommand`] to `target`, the element that had focus when an
    /// opener was used, or to the focused element.
    pub fn dispatch_to(
        id: impl Into<SharedString>,
        target: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let action = RunCommand { id: id.into() };
        window.defer(cx, move |window, cx| match target {
            Some(target) => target.dispatch_action(&action, window, cx),
            None => window.dispatch_action(Box::new(action), cx),
        });
    }

    /// Runs the registered handler of `id` if it is enabled; `false` when
    /// nothing ran.
    pub fn run(id: &str, window: &mut Window, cx: &mut App) -> bool {
        let Some(command) = Self::get(id, window, cx) else {
            return false;
        };
        let enabled = Self::state(id, None, window, cx).is_some_and(|s| s.enabled);
        match command.run.filter(|_| enabled) {
            Some(run) => {
                run(window, cx);
                true
            }
            None => false,
        }
    }
}

/// Rebinds every registered shortcut to the scope's context, dropping the
/// bindings of commands that are gone.
fn sync_bindings(registry: &Rc<RefCell<Registry>>, cx: &mut App) {
    let ours = |b: &&KeyBinding| b.action().as_any().is::<RunCommand>();
    let kept: Vec<KeyBinding> = {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap.bindings().filter(|b| !ours(b)).cloned().collect()
    };
    let wanted: Vec<KeyBinding> = registry
        .borrow()
        .entries
        .iter()
        .filter_map(|e| {
            let action = RunCommand {
                id: e.command.id.clone(),
            };
            let keys = e.command.shortcut?;
            Some(KeyBinding::new(keys, action, Some(COMMAND_SCOPE)))
        })
        .collect();
    cx.clear_key_bindings();
    cx.bind_keys(kept.into_iter().chain(wanted));
}

/// Lets a part of `window` answer the window-wide action `A` for as long as
/// the subscription lives; `f` returns whether it acted, and the first part
/// that acts ends the search.
pub(crate) fn on_window_action<A: Action>(
    window: &Window,
    cx: &mut App,
    f: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> Subscription {
    let registry = shared(cx);
    let token = registry.borrow_mut().token();
    let id = window.window_handle().window_id();
    let entry = (token, id, TypeId::of::<A>(), Rc::new(f) as ChromeHandler);
    registry.borrow_mut().chrome.push(entry);
    removal(cx, move |registry| registry.chrome.retain(|c| c.0 != token))
}

fn run_window_action<A: Action>(window: &mut Window, cx: &mut App) -> bool {
    let here = window.window_handle().window_id();
    let handlers: Vec<ChromeHandler> = cx
        .try_global::<Commands>()
        .map(|registry| {
            let registry = registry.0.borrow();
            let wanted = registry
                .chrome
                .iter()
                .filter(|c| c.1 == here && c.2 == TypeId::of::<A>());
            wanted.map(|c| c.3.clone()).collect()
        })
        .unwrap_or_default();
    handlers.iter().any(|f| f(window, cx))
}

fn answer<A: Action>(window: &mut Window, cx: &mut App) {
    if !run_window_action::<A>(window, cx) {
        cx.propagate();
    }
}

fn alt_used(window: &Window, cx: &mut App, used: Option<bool>) -> bool {
    let here = window.window_handle().window_id();
    let registry = shared(cx);
    let mut registry = registry.borrow_mut();
    let was = registry.alt_used.contains(&here);
    match used {
        Some(true) if !was => registry.alt_used.push(here),
        Some(false) => registry.alt_used.retain(|w| *w != here),
        _ => {}
    }
    was
}

/// Wrap the root element of a window in this so that command shortcuts, F10,
/// Alt, Ctrl+F1 and Escape reach the chrome wherever focus is. It answers in
/// the [`COMMAND_SCOPE`] context and propagates whatever it did not act on.
pub fn command_scope<E: InteractiveElement>(element: E) -> E {
    element
        .key_context(COMMAND_SCOPE)
        .on_action(|action: &RunCommand, window, cx| {
            if !Commands::run(&action.id, window, cx) {
                cx.propagate();
            }
        })
        .on_action(|_: &FocusMenuBar, window, cx| answer::<FocusMenuBar>(window, cx))
        .on_action(|_: &ToggleRibbon, window, cx| answer::<ToggleRibbon>(window, cx))
        .on_action(|_: &DismissChrome, window, cx| answer::<DismissChrome>(window, cx))
        // A bare Alt that ends an Alt+click or Alt+drag is not a menu key.
        .capture_any_mouse_down(|event, window, cx| {
            if event.modifiers.alt {
                alt_used(window, cx, Some(true));
            }
        })
        .on_action(|_: &AltReleased, window, cx| {
            if alt_used(window, cx, Some(false)) {
                cx.propagate();
            } else {
                answer::<FocusMenuBar>(window, cx);
            }
        })
}

pub(crate) fn init(cx: &mut App) {
    let scope = Some(COMMAND_SCOPE);
    cx.bind_keys([
        KeyBinding::new("f10", FocusMenuBar, scope),
        KeyBinding::new("alt", AltReleased, scope),
        KeyBinding::new("ctrl-f1", ToggleRibbon, scope),
        KeyBinding::new("escape", DismissChrome, scope),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        Context, IntoElement, Keystroke, ParentElement, Render, TestAppContext, VisualTestContext,
        div,
    };

    actions!(graphite_ui_test, [InputCopy]);

    struct Host {
        view: FocusHandle,
        input: FocusHandle,
        other: FocusHandle,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            command_scope(div().id("root"))
                .child(div().id("view").track_focus(&self.view).on_action(
                    |action: &RunCommand, _, cx| {
                        if action.id == "edit.copy" {
                            ran(cx, "view copy");
                        } else {
                            cx.propagate();
                        }
                    },
                ))
                .child(
                    div()
                        .id("input")
                        .key_context("TestInput")
                        .track_focus(&self.input)
                        .on_action(|_: &InputCopy, _, cx| ran(cx, "input copy")),
                )
                .child(div().id("other").track_focus(&self.other))
        }
    }

    #[derive(Default)]
    struct Log(Vec<&'static str>);
    impl Global for Log {}

    fn ran(cx: &mut App, what: &'static str) {
        cx.default_global::<Log>().0.push(what);
    }

    fn commands() -> Vec<Command> {
        vec![
            Command::new("file.save", "Save")
                .shortcut("ctrl-s")
                .on_run(|_, cx| ran(cx, "save")),
            Command::new("edit.copy", "Copy")
                .shortcut("ctrl-c")
                .on_run(|_, cx| ran(cx, "copy")),
            Command::new("view.grid", "Grid")
                .shortcut("f9")
                .enabled_when(|_, _| false)
                .on_run(|_, cx| ran(cx, "grid")),
        ]
    }

    fn host(cx: &mut TestAppContext) -> (gpui_kit::Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| {
            crate::init(cx);
            cx.bind_keys([KeyBinding::new("ctrl-c", InputCopy, Some("TestInput"))]);
        });
        cx.add_window_view(|_, cx| Host {
            view: cx.focus_handle(),
            input: cx.focus_handle(),
            other: cx.focus_handle(),
        })
    }

    fn first(window: &mut VisualTestContext) -> Option<&'static str> {
        window.update(|_, cx| cx.default_global::<Log>().0.first().copied())
    }

    #[gpui_kit::test]
    fn shortcuts_reach_the_focused_view_then_the_registry(cx: &mut TestAppContext) {
        let (host, window) = host(cx);
        let _commands = window.update(|window, cx| Commands::register_in(window, commands(), cx));
        for (focus, keys, expected) in [
            ("other", "ctrl-s", Some("save")),
            ("view", "ctrl-c", Some("view copy")),
            ("input", "ctrl-c", Some("input copy")),
            ("other", "ctrl-c", Some("copy")),
            ("other", "f9", None),
        ] {
            window.update(|window, cx| {
                let host = host.read(cx);
                let handle = match focus {
                    "view" => host.view.clone(),
                    "input" => host.input.clone(),
                    _ => host.other.clone(),
                };
                handle.focus(window, cx);
                cx.default_global::<Log>().0.clear();
            });
            window.run_until_parked();
            window.simulate_keystrokes(keys);
            assert_eq!(first(window), expected, "{keys} in {focus}");
        }
    }

    #[gpui_kit::test]
    fn openers_reach_their_target_and_registrations_end_with_their_subscription(
        cx: &mut TestAppContext,
    ) {
        let (host, window) = host(cx);
        let (view, other) = window.update(|_, cx| {
            let host = host.read(cx);
            (host.view.clone(), host.other.clone())
        });
        let commands = window.update(|_, cx| Commands::register(commands(), cx));
        let provided = window.update(|_, cx| {
            Commands::provide(&view, cx, |id, _, _| {
                (id == "file.save").then_some(CommandState {
                    enabled: false,
                    checked: None,
                })
            })
        });
        window.update(|window, cx| other.focus(window, cx));
        window.run_until_parked();
        for (target, id, expected, enabled) in [
            (&view, "edit.copy", Some("view copy"), true),
            (&other, "edit.copy", Some("copy"), true),
            (&view, "file.save", None, false),
            (&other, "file.save", Some("save"), true),
        ] {
            window.update(|window, cx| {
                let state = Commands::state(id, Some(target), window, cx).unwrap();
                assert_eq!(state.enabled, enabled, "{id}");
                cx.default_global::<Log>().0.clear();
                if state.enabled {
                    Commands::dispatch_to(id, Some(target.clone()), window, cx);
                }
            });
            window.run_until_parked();
            assert_eq!(first(window), expected, "{id}");
        }
        drop((commands, provided));
        window.update(|window, cx| {
            assert!(Commands::get("file.save", window, cx).is_none());
            let registry = cx.global::<Commands>().0.borrow();
            assert!(registry.providers.is_empty());
        });
        let _other = window.update(|_, cx| Commands::register([], cx));
        window.update(|_, cx| {
            let input = [Keystroke::parse("ctrl-s").unwrap()];
            let bound = cx.all_bindings_for_input(&input);
            assert!(!bound.iter().any(|b| b.action().as_any().is::<RunCommand>()));
        });
    }

    #[gpui_kit::test]
    fn a_command_reports_its_enabled_and_checked_state(cx: &mut TestAppContext) {
        let (_host, window) = host(cx);
        let _commands = window.update(|window, cx| {
            Commands::register_in(
                window,
                [
                    Command::new("plain", "Plain"),
                    Command::new("off", "Off").enabled_when(|_, _| false),
                    Command::new("on", "On").checked_when(|_, _| true),
                    Command::new("unchecked", "Unchecked").checked_when(|_, _| false),
                ],
                cx,
            )
        });
        window.update(|window, cx| {
            for (id, enabled, checked) in [
                ("plain", Some(true), None),
                ("off", Some(false), None),
                ("on", Some(true), Some(true)),
                ("unchecked", Some(true), Some(false)),
                ("missing", None, None),
            ] {
                let state = Commands::state(id, None, window, cx);
                assert_eq!(state.map(|s| s.enabled), enabled, "{id} enabled");
                assert_eq!(state.and_then(|s| s.checked), checked, "{id} checked");
            }
        });
    }

    #[gpui_kit::test]
    fn a_command_keeps_its_shortcut(cx: &mut TestAppContext) {
        let (_host, window) = host(cx);
        let _commands = window.update(|window, cx| Commands::register_in(window, commands(), cx));
        window.update(|window, cx| {
            for (id, keys) in [
                ("file.save", Some("ctrl-s")),
                ("view.grid", Some("f9")),
                ("missing", None),
            ] {
                let found = Commands::get(id, window, cx);
                assert_eq!(found.and_then(|c| c.shortcut_keys()), keys, "{id}");
            }
        });
    }
}
