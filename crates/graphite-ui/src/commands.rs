//! The command registry: each command is defined once and every opener (menu
//! bar, ribbon, toolbar, context menu, palette) reads its label, icon,
//! shortcut and state from here. GPUI actions are static types, so every
//! command id travels in one [`RunCommand`] action, sent to the view that had
//! focus when the opener was used. A view answers the ids it owns with
//! `on_action` and propagates the rest; [`command_scope`] at the window root
//! runs the registered handler and propagates again when nothing ran.
use crate::keymap::{self, Keymap, KeymapIssue};
use gpui_kit::{
    Action, App, FocusHandle, Global, InteractiveElement, KeyBinding, KeyBindingContextPredicate,
    SharedString, Subscription, Window, WindowId, actions,
};
use std::any::TypeId;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
#[cfg(windows)]
use std::time::{Duration, Instant};

actions!(graphite_ui, [FocusMenuBar, ToggleRibbon, OpenAppMenu]);

mod keys {
    gpui_kit::actions!(graphite_ui, [AltReleased, DismissChrome]);
}
use keys::AltReleased;
pub(crate) use keys::DismissChrome;

/// The key context of [`command_scope`]; command shortcuts, F10, Alt and
/// Ctrl+F1 are bound to it, so any deeper context (a text field) wins.
pub const COMMAND_SCOPE: &str = "GraphiteCommands";

/// Kit's text field context. A shortcut that types a character is off while
/// focus is in one, as the field has no binding of its own to win with; a
/// view that takes typed text itself sets it while it does.
pub const TEXT_INPUT: &str = "Input";

/// Runs the command `id`; bound to every command shortcut.
#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = graphite_ui, no_json)]
pub struct RunCommand {
    pub id: SharedString,
    /// Where an opener sent it, so its state is read there; `None` for the
    /// focused element.
    pub target: Option<FocusHandle>,
}

impl RunCommand {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            target: None,
        }
    }
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Test = Rc<dyn Fn(&Window, &App) -> bool>;
type Label = Rc<dyn Fn(&Window, &App) -> SharedString>;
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
    label_with: Option<Label>,
    glyph: Option<SharedString>,
    shortcuts: Vec<SharedString>,
    rebound: Option<Vec<SharedString>>,
    enabled: Option<Test>,
    checked: Option<Test>,
    run: Option<Run>,
    key_tip: Option<SharedString>,
}

impl Command {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            label_with: None,
            glyph: None,
            shortcuts: Vec::new(),
            rebound: None,
            enabled: None,
            checked: None,
            run: None,
            key_tip: None,
        }
    }
    /// Replaces the label with `f`'s at every lookup, for a command whose name
    /// follows the application's state, such as "Undo Move".
    pub fn label_when(mut self, f: impl Fn(&Window, &App) -> SharedString + 'static) -> Self {
        self.label_with = Some(Rc::new(f));
        self
    }
    pub fn icon(mut self, glyph: impl gpui_kit::component::IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    /// The default shortcut in keystroke syntax, such as `ctrl-s`; registering
    /// binds it unless the application's [`Keymap`] says otherwise. Use
    /// `secondary-` for the platform's main modifier: Ctrl, or Cmd on macOS.
    pub fn shortcut(self, keys: impl Into<SharedString>) -> Self {
        self.shortcuts([keys.into()])
    }
    /// Several default shortcuts, the first the primary one that menus,
    /// tooltips and the ribbon show.
    pub fn shortcuts<S: Into<SharedString>>(mut self, keys: impl IntoIterator<Item = S>) -> Self {
        let keys = keys.into_iter().map(Into::into);
        self.shortcuts = keys
            .filter(|keys: &SharedString| !keys.is_empty())
            .collect();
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

    /// The letters that pick the command once its ribbon tab's key tips show.
    pub fn key_tip(mut self, tip: impl Into<SharedString>) -> Self {
        self.key_tip = Some(tip.into());
        self
    }

    pub fn id(&self) -> &SharedString {
        &self.id
    }
    pub fn key_tip_keys(&self) -> Option<&SharedString> {
        self.key_tip.as_ref()
    }
    pub fn label(&self) -> &SharedString {
        &self.label
    }
    /// The icon path shown on buttons and menu rows, if the command has one.
    pub fn glyph(&self) -> Option<SharedString> {
        self.glyph.clone()
    }
    /// The primary shortcut in effect: the keymap's, else the default.
    pub fn shortcut_keys(&self) -> Option<&str> {
        self.all_shortcut_keys().first().map(|keys| &**keys)
    }
    /// Every shortcut in effect, the primary first.
    pub fn all_shortcut_keys(&self) -> &[SharedString] {
        self.rebound.as_deref().unwrap_or(&self.shortcuts)
    }
    /// The primary shortcut the command was defined with.
    pub fn default_shortcut(&self) -> Option<&str> {
        self.shortcuts.first().map(|keys| &**keys)
    }
    /// Every shortcut the command was defined with.
    pub fn default_shortcuts(&self) -> &[SharedString] {
        &self.shortcuts
    }
    fn resolved(mut self, window: &Window, cx: &App) -> Self {
        if let Some(label) = &self.label_with {
            self.label = label(window, cx);
        }
        self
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
    /// Kept in [`Rank`] order.
    chrome: Vec<(usize, WindowId, TypeId, ChromeHandler, Rank)>,
    alt_used: Vec<WindowId>,
    alt_down: Vec<WindowId>,
    /// Until when a bare Alt release is the one [`activate_window`] fakes.
    #[cfg(windows)]
    faked_alt: Option<Instant>,
    keymap: Keymap,
    profile: Keymap,
    issues: Vec<KeymapIssue>,
}

impl Registry {
    fn with_keymap(&self, mut command: Command) -> Command {
        // Overrides win, then the active profile, then the command's defaults.
        command.rebound = self
            .keymap
            .get(&command.id)
            .or_else(|| self.profile.get(&command.id))
            .map(<[_]>::to_vec);
        command
    }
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
    /// Adds commands for every window. A command whose id is registered
    /// already shadows the earlier one until its subscription drops, and the
    /// earlier one is back. A dropped command's shortcut stops consuming its
    /// key at once and leaves the keymap at the next change.
    pub fn register(commands: impl IntoIterator<Item = Command>, cx: &mut App) -> Subscription {
        Self::add(None, commands, cx)
    }

    /// Like [`Self::register`], but only for `window`, where these take
    /// precedence over app-wide commands with the same id; handlers that hold
    /// one window's entities belong here. They end when the window closes.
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

    /// Replaces the shortcut overrides, at startup or later, rebinds every
    /// command and returns the problems found; it never panics and an invalid
    /// shortcut only leaves its command unbound. The map applies to commands
    /// registered afterwards too.
    pub fn set_keymap(keymap: Keymap, cx: &mut App) -> Vec<KeymapIssue> {
        let registry = shared(cx);
        registry.borrow_mut().keymap = keymap;
        let issues = sync_bindings(&registry, cx);
        cx.refresh_windows();
        issues
    }

    /// Overrides one command's shortcut, or unbinds it with `None`; commas
    /// separate several, the first the primary. See [`Self::set_keymap`].
    pub fn bind(id: &str, keys: Option<&str>, cx: &mut App) -> Vec<KeymapIssue> {
        let keymap = Self::keymap(cx).bind(id.to_owned(), keys.unwrap_or(""));
        Self::set_keymap(keymap, cx)
    }

    /// Like [`Self::bind`] for a list of shortcuts, the first the primary;
    /// an empty list unbinds the command.
    pub fn bind_all(id: &str, keys: &[SharedString], cx: &mut App) -> Vec<KeymapIssue> {
        let keymap = Self::keymap(cx).bind_all(id.to_owned(), keys.iter().cloned());
        Self::set_keymap(keymap, cx)
    }

    /// Replaces the profile under the overrides and rebinds every command at
    /// once, keeping every override; a command the profile does not list
    /// keeps its defaults, and one listed with no keys is unbound. See
    /// [`Self::set_keymap`].
    pub fn set_profile(profile: Keymap, cx: &mut App) -> Vec<KeymapIssue> {
        let registry = shared(cx);
        registry.borrow_mut().profile = profile;
        let issues = sync_bindings(&registry, cx);
        cx.refresh_windows();
        issues
    }

    /// Returns `id` to the active profile's shortcuts, or to the shortcuts it
    /// was defined with when the profile does not list it.
    pub fn reset_binding(id: &str, cx: &mut App) -> Vec<KeymapIssue> {
        Self::set_keymap(Self::keymap(cx).reset(id), cx)
    }

    /// The profile now in force, under the overrides.
    pub fn profile(cx: &App) -> Keymap {
        cx.try_global::<Commands>()
            .map(|registry| registry.0.borrow().profile.clone())
            .unwrap_or_default()
    }

    /// The overrides now in force; save it with [`Keymap::to_text`].
    pub fn keymap(cx: &App) -> Keymap {
        cx.try_global::<Commands>()
            .map(|registry| registry.0.borrow().keymap.clone())
            .unwrap_or_default()
    }

    /// Invalid shortcuts and shared keys as of the last change.
    pub fn issues(cx: &App) -> Vec<KeymapIssue> {
        cx.try_global::<Commands>()
            .map(|registry| registry.0.borrow().issues.clone())
            .unwrap_or_default()
    }

    /// Every command `window` sees, in registration order, with the
    /// shortcuts in effect.
    pub fn all(window: &Window, cx: &App) -> Vec<Command> {
        let here = window.window_handle().window_id();
        let Some(registry) = cx.try_global::<Commands>().map(|r| r.0.borrow()) else {
            return Vec::new();
        };
        let mut seen: Vec<(bool, Command)> = Vec::new();
        for entry in registry
            .entries
            .iter()
            .filter(|e| e.window.is_none_or(|w| w == here))
        {
            let scoped = entry.window.is_some();
            let command = registry.with_keymap(entry.command.clone());
            match seen.iter_mut().find(|(_, c)| c.id == command.id) {
                Some(slot) if scoped >= slot.0 => *slot = (scoped, command),
                Some(_) => {}
                None => seen.push((scoped, command)),
            }
        }
        drop(registry);
        seen.into_iter()
            .map(|(_, c)| c.resolved(window, cx))
            .collect()
    }

    /// The command `id` as `window` sees it.
    pub fn get(id: &str, window: &Window, cx: &App) -> Option<Command> {
        let here = window.window_handle().window_id();
        let registry = cx.try_global::<Commands>()?.0.borrow();
        let visible = registry
            .entries
            .iter()
            .filter(|e| e.command.id == id && e.window.is_none_or(|w| w == here));
        let found = visible
            .max_by_key(|e| e.window.is_some())
            .map(|e| registry.with_keymap(e.command.clone()));
        drop(registry);
        found.map(|command| command.resolved(window, cx))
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
        let action = RunCommand {
            id: id.into(),
            target: target.clone(),
        };
        window.defer(cx, move |window, cx| match target {
            Some(target) => target.dispatch_action(&action, window, cx),
            None => window.dispatch_action(Box::new(action), cx),
        });
    }

    /// Runs the registered handler of `id` if it is enabled; `false` when
    /// nothing ran.
    pub fn run(id: &str, window: &mut Window, cx: &mut App) -> bool {
        Self::run_for(id, None, window, cx)
    }

    fn run_for(id: &str, target: Option<&FocusHandle>, window: &mut Window, cx: &mut App) -> bool {
        let Some(command) = Self::get(id, window, cx) else {
            return false;
        };
        let enabled = Self::state(id, target, window, cx).is_some_and(|s| s.enabled);
        match command.run.filter(|_| enabled) {
            Some(run) => {
                run(window, cx);
                true
            }
            None => false,
        }
    }
}

/// Chrome keys that a command shortcut would shadow.
const RESERVED: [(&str, &str); 5] = [
    ("f10", "FocusMenuBar"),
    ("alt-f", "OpenAppMenu"),
    ("alt", "FocusMenuBar"),
    ("ctrl-f1", "ToggleRibbon"),
    ("escape", "DismissChrome"),
];

/// Rebinds every registered shortcut to the scope's context, dropping the
/// bindings of commands that are gone, and records what was wrong with them.
fn sync_bindings(registry: &Rc<RefCell<Registry>>, cx: &mut App) -> Vec<KeymapIssue> {
    let ours = |b: &&KeyBinding| b.action().as_any().is::<RunCommand>();
    let kept: Vec<KeyBinding> = {
        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        keymap.bindings().filter(|b| !ours(b)).cloned().collect()
    };
    let parse = |source: &str| KeyBindingContextPredicate::parse(source).ok().map(Rc::new);
    let scope = parse(COMMAND_SCOPE);
    let typing = parse(&format!("{COMMAND_SCOPE} && !{TEXT_INPUT}"));
    let (mut wanted, mut issues) = (Vec::new(), Vec::new());
    let mut used: Vec<(String, SharedString, SharedString)> = RESERVED
        .iter()
        .filter_map(|(keys, id)| Some((keymap::canonical(keys)?, (*id).into(), (*keys).into())))
        .collect();
    let commands: Vec<Command> = {
        let registry = registry.borrow();
        let mut live: Vec<&Entry> = Vec::new();
        for entry in registry.entries.iter().rev() {
            let shadowed =
                |e: &&Entry| e.window == entry.window && e.command.id == entry.command.id;
            if !live.iter().any(shadowed) {
                live.push(entry);
            }
        }
        live.into_iter()
            .rev()
            .map(|e| registry.with_keymap(e.command.clone()))
            .collect()
    };
    for command in commands {
        for keys in command.all_shortcut_keys() {
            let action = RunCommand::new(command.id.clone());
            let context = if types_text(keys) { &typing } else { &scope };
            let load = KeyBinding::load(keys, Box::new(action), context.clone(), false, None, cx);
            let Some((spelled, binding)) = keymap::canonical(keys).zip(load.ok()) else {
                let invalid = KeymapIssue::Invalid {
                    id: command.id.clone(),
                    keys: keys.clone(),
                };
                if !issues.contains(&invalid) {
                    issues.push(invalid);
                }
                continue;
            };
            if used
                .iter()
                .any(|(s, id, _)| *id == command.id && *s == spelled)
            {
                continue;
            }
            used.push((spelled, command.id.clone(), keys.clone()));
            wanted.push(binding);
        }
    }
    issues.extend(conflicts(&used));
    cx.clear_key_bindings();
    cx.bind_keys(kept.into_iter().chain(wanted));
    registry.borrow_mut().issues = issues.clone();
    issues
}

/// Whether `keys` begin with a stroke that types a character.
fn types_text(keys: &str) -> bool {
    let first = keymap::strokes(keys).and_then(|strokes| strokes.into_iter().next());
    first.is_some_and(|stroke| {
        let m = stroke.modifiers;
        let printable = stroke.key.chars().count() == 1 || stroke.key == "space";
        printable && !(m.control || m.alt || m.platform || m.function)
    })
}

fn conflicts(used: &[(String, SharedString, SharedString)]) -> impl Iterator<Item = KeymapIssue> {
    let mut groups: BTreeMap<&str, (SharedString, Vec<SharedString>)> = BTreeMap::new();
    for (spelled, id, keys) in used {
        let group = groups.entry(spelled).or_insert((keys.clone(), Vec::new()));
        group.1.push(id.clone());
    }
    let shared = groups.into_values().filter(|(_, ids)| ids.len() > 1);
    shared
        .map(|(keys, ids)| KeymapIssue::Conflict { keys, ids })
        .collect::<Vec<_>>()
        .into_iter()
}

/// Who answers a window-wide action first, whatever order the parts were
/// made in: a menu in use, then key tips, then the rest in order made.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    InUse,
    KeyTips,
    Rest,
}

/// Lets a part of `window` answer the window-wide action `A` for as long as
/// the subscription lives; `f` returns whether it acted, and the first part
/// that acts ends the search.
pub(crate) fn on_window_action<A: Action>(
    window: &Window,
    cx: &mut App,
    f: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> Subscription {
    on_window_action_at::<A>(Rank::Rest, window, cx, f)
}

pub(crate) fn on_window_action_at<A: Action>(
    rank: Rank,
    window: &Window,
    cx: &mut App,
    f: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> Subscription {
    let registry = shared(cx);
    let mut chrome = registry.borrow_mut();
    let token = chrome.token();
    let id = window.window_handle().window_id();
    let entry = (
        token,
        id,
        TypeId::of::<A>(),
        Rc::new(f) as ChromeHandler,
        rank,
    );
    let at = chrome.chrome.partition_point(|c| c.4 <= rank);
    chrome.chrome.insert(at, entry);
    drop(chrome);
    removal(cx, move |registry| registry.chrome.retain(|c| c.0 != token))
}

/// Leaving the window with Alt held, as Alt+Tab does, leaves a bare Alt
/// pending that ends when the window is next active: it is not a menu key.
pub(crate) fn alt_away(window: &mut Window, cx: &mut App) {
    if !window.is_window_active() && window_flag(window, cx, |r| &mut r.alt_down, None) {
        alt_used(window, cx, Some(true));
    }
}

/// Brings `window` to the front with focus. On Windows GPUI fakes a tap of
/// Alt to take the foreground, and the tap lands in whichever window has
/// focus, so the first bare Alt release in any window soon after opens nothing.
pub fn activate_window(window: &mut Window, _cx: &mut App) {
    #[cfg(windows)]
    {
        shared(_cx).borrow_mut().faked_alt = Some(Instant::now() + Duration::from_secs(1));
    }
    window.activate_window();
}

#[cfg(windows)]
fn faked_alt(cx: &mut App) -> bool {
    let until = shared(cx).borrow_mut().faked_alt.take();
    until.is_some_and(|until| Instant::now() <= until)
}

#[cfg(not(windows))]
fn faked_alt(_cx: &mut App) -> bool {
    false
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
    window_flag(window, cx, |r| &mut r.alt_used, used)
}

/// Sets or clears a per-window flag of the registry; returns what it was.
fn window_flag(
    window: &Window,
    cx: &mut App,
    list: fn(&mut Registry) -> &mut Vec<WindowId>,
    set: Option<bool>,
) -> bool {
    let here = window.window_handle().window_id();
    let registry = shared(cx);
    let mut registry = registry.borrow_mut();
    let list = list(&mut registry);
    let was = list.contains(&here);
    match set {
        Some(true) if !was => list.push(here),
        Some(false) => list.retain(|w| *w != here),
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
            if !Commands::run_for(&action.id, action.target.as_ref(), window, cx) {
                cx.propagate();
            }
        })
        .on_action(|_: &FocusMenuBar, window, cx| answer::<FocusMenuBar>(window, cx))
        .on_action(|_: &ToggleRibbon, window, cx| answer::<ToggleRibbon>(window, cx))
        .on_action(|_: &OpenAppMenu, window, cx| {
            // The Alt that opened it is not a bare Alt press.
            alt_used(window, cx, Some(true));
            answer::<OpenAppMenu>(window, cx)
        })
        .on_action(|_: &DismissChrome, window, cx| answer::<DismissChrome>(window, cx))
        // Kept for leaving the window, by when the window's own modifiers
        // have been read afresh from the platform.
        .on_modifiers_changed(|event, window, cx| {
            window_flag(window, cx, |r| &mut r.alt_down, Some(event.modifiers.alt));
        })
        // A bare Alt that ends an Alt+click or Alt+drag is not a menu key.
        .capture_any_mouse_down(|event, window, cx| {
            if event.modifiers.alt {
                alt_used(window, cx, Some(true));
            }
        })
        .on_action(|_: &AltReleased, window, cx| {
            let faked = faked_alt(cx);
            if alt_used(window, cx, Some(false)) || faked {
                cx.propagate();
            } else {
                answer::<FocusMenuBar>(window, cx);
            }
        })
}

/// Drops what was registered for a window once it is closed, so its handlers
/// and the entities they hold go with it.
fn forget_window(id: WindowId, cx: &mut App) {
    let registry = shared(cx);
    let gone = {
        let mut registry = registry.borrow_mut();
        let (gone, kept): (Vec<Entry>, _) = std::mem::take(&mut registry.entries)
            .into_iter()
            .partition(|e| e.window == Some(id));
        registry.entries = kept;
        registry.chrome.retain(|c| c.1 != id);
        registry.alt_used.retain(|w| *w != id);
        registry.alt_down.retain(|w| *w != id);
        gone
    };
    if !gone.is_empty() {
        sync_bindings(&registry, cx);
    }
}

pub(crate) fn init(cx: &mut App) {
    cx.on_window_closed(|cx, id| forget_window(id, cx)).detach();
    let scope = Some(COMMAND_SCOPE);
    cx.bind_keys([
        KeyBinding::new("f10", FocusMenuBar, scope),
        KeyBinding::new("alt", AltReleased, scope),
        KeyBinding::new("alt-f", OpenAppMenu, scope),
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
                        .key_context(TEXT_INPUT)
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
            Command::new("edit.redo", "Redo")
                .shortcuts(["ctrl-y", "secondary-shift-z"])
                .on_run(|_, cx| ran(cx, "redo")),
            Command::new("view.grid", "Grid")
                .shortcut("f9")
                .enabled_when(|_, _| false)
                .on_run(|_, cx| ran(cx, "grid")),
            Command::new("draw.line", "Line")
                .shortcut("l")
                .on_run(|_, cx| ran(cx, "line")),
        ]
    }

    fn host(cx: &mut TestAppContext) -> (gpui_kit::Entity<Host>, &mut VisualTestContext) {
        cx.update(|cx| {
            crate::init(cx);
            cx.bind_keys([KeyBinding::new("ctrl-c", InputCopy, Some(TEXT_INPUT))]);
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
            ("other", "l", Some("line")),
            ("input", "l", None),
            ("input", "shift-l", None),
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
                let enabled = match id {
                    "file.save" => false,
                    "view.grid" => true,
                    _ => return None,
                };
                Some(CommandState {
                    enabled,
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
            (&view, "view.grid", Some("grid"), true),
            (&other, "view.grid", None, false),
        ] {
            window.update(|window, cx| {
                let state = Commands::state(id, Some(target), window, cx).unwrap();
                assert_eq!(state.enabled, enabled, "{id}");
                cx.default_global::<Log>().0.clear();
                Commands::dispatch_to(id, Some(target.clone()), window, cx);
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
    fn registrations_stack_by_id_and_end_with_their_window(cx: &mut TestAppContext) {
        let (_host, window) = host(cx);
        let label = |window: &mut VisualTestContext| {
            window.update(|window, cx| Commands::get("x", window, cx).map(|c| c.label().clone()))
        };
        let older = window.update(|_, cx| Commands::register([Command::new("x", "Older")], cx));
        let newer = window.update(|_, cx| Commands::register([Command::new("x", "Newer")], cx));
        assert_eq!(label(window).as_deref(), Some("Newer"));
        drop(newer);
        assert_eq!(label(window).as_deref(), Some("Older"));
        drop(older);
        assert_eq!(label(window), None);

        let _scoped = window.update(|window, cx| Commands::register_in(window, commands(), cx));
        window.update(|window, _| window.remove_window());
        window.run_until_parked();
        let left = cx.update(|cx| cx.global::<Commands>().0.borrow().entries.len());
        assert_eq!(left, 0, "a closed window's commands are dropped");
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
                assert_eq!(found.as_ref().and_then(|c| c.shortcut_keys()), keys, "{id}");
            }
        });
    }

    #[gpui_kit::test]
    fn a_keymap_rebinds_shortcuts_and_reports_what_is_wrong(cx: &mut TestAppContext) {
        let (host, window) = host(cx);
        let _commands = window.update(|window, cx| Commands::register_in(window, commands(), cx));
        let other = window.update(|_, cx| host.read(cx).other.clone());
        window.update(|window, cx| other.focus(window, cx));
        for (keymap, shown, issues) in [
            (Keymap::new(), ["ctrl-s", "ctrl-c", "f9"], vec![]),
            (
                Keymap::new()
                    .bind("file.save", "ctrl-shift-s")
                    .unbind("view.grid"),
                ["ctrl-shift-s", "ctrl-c", ""],
                vec![],
            ),
            (
                Keymap::new()
                    .bind("file.save", "ctrl-shift-s")
                    .bind("edit.copy", "shift-ctrl-s"),
                ["ctrl-shift-s", "shift-ctrl-s", "f9"],
                vec!["ctrl-shift-s is used by file.save, edit.copy"],
            ),
            (
                Keymap::new().bind("view.grid", "f10"),
                ["ctrl-s", "ctrl-c", "f10"],
                vec!["f10 is used by FocusMenuBar, view.grid"],
            ),
            (
                Keymap::new().bind("file.save", "hyper-s"),
                ["hyper-s", "ctrl-c", "f9"],
                vec!["file.save: `hyper-s` is not a shortcut"],
            ),
        ] {
            let found = window.update(|window, cx| {
                let found = Commands::set_keymap(keymap.clone(), cx);
                assert_eq!(Commands::issues(cx), found);
                let keys = ["file.save", "edit.copy", "view.grid"].map(|id| {
                    let command = Commands::get(id, window, cx).unwrap();
                    command.shortcut_keys().unwrap_or_default().to_owned()
                });
                assert_eq!(keys, shown, "{keymap:?}");
                found.iter().map(ToString::to_string).collect::<Vec<_>>()
            });
            assert_eq!(found, issues, "{keymap:?}");
        }
        window.update(|_, cx| {
            Commands::set_keymap(Keymap::new().bind("file.save", "ctrl-shift-s"), cx);
        });
        for (keys, expected) in [("ctrl-shift-s", Some("save")), ("ctrl-s", None)] {
            window.update(|_, cx| cx.default_global::<Log>().0.clear());
            window.simulate_keystrokes(keys);
            assert_eq!(first(window), expected, "{keys}");
        }
        let kept = window.update(|_, cx| {
            Commands::reset_binding("file.save", cx);
            Commands::keymap(cx)
        });
        assert!(kept.is_empty());
        window.update(|window, cx| {
            let shown = |window: &Window, cx: &App, id: &str| {
                Commands::get(id, window, cx).and_then(|c| c.shortcut_keys().map(ToOwned::to_owned))
            };
            let profile = Keymap::new()
                .bind("file.save", "ctrl-shift-s")
                .unbind("view.grid");
            assert!(Commands::set_profile(profile, cx).is_empty());
            Commands::set_keymap(Keymap::new().bind("edit.copy", "ctrl-alt-c"), cx);
            for (id, keys) in [
                ("file.save", Some("ctrl-shift-s")),
                ("edit.copy", Some("ctrl-alt-c")),
                ("view.grid", None),
                ("edit.redo", Some("ctrl-y")),
            ] {
                assert_eq!(shown(window, cx, id).as_deref(), keys, "{id}");
            }
            Commands::bind("file.save", Some("ctrl-s"), cx);
            assert_eq!(shown(window, cx, "file.save").as_deref(), Some("ctrl-s"));
            Commands::reset_binding("file.save", cx);
            assert_eq!(
                shown(window, cx, "file.save").as_deref(),
                Some("ctrl-shift-s"),
                "reset returns to the profile, not the default"
            );
            Commands::set_profile(Keymap::new().bind("file.save", "f6"), cx);
            assert_eq!(
                shown(window, cx, "edit.copy").as_deref(),
                Some("ctrl-alt-c"),
                "an override survives a profile switch"
            );
            assert_eq!(shown(window, cx, "file.save").as_deref(), Some("f6"));
            Commands::set_keymap(Keymap::new(), cx);
            assert_eq!(shown(window, cx, "edit.copy").as_deref(), Some("ctrl-c"));
            assert_eq!(shown(window, cx, "file.save").as_deref(), Some("f6"));
            let clashing = Commands::set_profile(Keymap::new().bind("edit.copy", "ctrl-s"), cx);
            assert_eq!(
                clashing.iter().map(ToString::to_string).collect::<Vec<_>>(),
                ["ctrl-s is used by file.save, edit.copy"]
            );
            Commands::set_profile(Keymap::new(), cx);
        });
        window.update(|_, cx| cx.default_global::<Log>().0.clear());
        window.simulate_keystrokes("f6");
        assert_eq!(first(window), None, "f6 no longer binds save");
        window.update(|_, cx| cx.default_global::<Log>().0.clear());
        window.simulate_keystrokes("ctrl-s");
        assert_eq!(
            first(window),
            Some("save"),
            "the default key is bound again"
        );
    }

    #[gpui_kit::test]
    fn a_command_with_several_shortcuts_binds_and_checks_each(cx: &mut TestAppContext) {
        let (host, window) = host(cx);
        let _commands = window.update(|window, cx| Commands::register_in(window, commands(), cx));
        let other = window.update(|_, cx| host.read(cx).other.clone());
        window.update(|window, cx| other.focus(window, cx));
        let secondary = if cfg!(target_os = "macos") {
            "cmd-shift-z"
        } else {
            "ctrl-shift-z"
        };
        for (keymap, shortcuts, issues, pressed) in [
            (
                Keymap::new(),
                vec!["ctrl-y", "secondary-shift-z"],
                vec![],
                vec![("ctrl-y", Some("redo")), (secondary, Some("redo"))],
            ),
            (
                Keymap::new().bind("edit.redo", "ctrl-r, ctrl-shift-r"),
                vec!["ctrl-r", "ctrl-shift-r"],
                vec![],
                vec![
                    ("ctrl-y", None),
                    ("ctrl-r", Some("redo")),
                    ("ctrl-shift-r", Some("redo")),
                ],
            ),
            (
                Keymap::new().bind("edit.redo", "ctrl-y, ctrl-s"),
                vec!["ctrl-y", "ctrl-s"],
                vec!["ctrl-s is used by file.save, edit.redo"],
                vec![("ctrl-y", Some("redo"))],
            ),
            (
                Keymap::new().bind("edit.redo", "ctrl-y, hyper-s"),
                vec!["ctrl-y", "hyper-s"],
                vec!["edit.redo: `hyper-s` is not a shortcut"],
                vec![("ctrl-y", Some("redo"))],
            ),
            (
                Keymap::new().bind("edit.redo", "ctrl-shift-y, shift-ctrl-y"),
                vec!["ctrl-shift-y", "shift-ctrl-y"],
                vec![],
                vec![("ctrl-shift-y", Some("redo")), ("ctrl-y", None)],
            ),
            (
                Keymap::new().unbind("edit.redo"),
                vec![],
                vec![],
                vec![("ctrl-y", None), (secondary, None)],
            ),
        ] {
            let found = window.update(|window, cx| {
                let found = Commands::set_keymap(keymap.clone(), cx);
                let command = Commands::get("edit.redo", window, cx).unwrap();
                let keys: Vec<_> = command.all_shortcut_keys().iter().map(|k| &**k).collect();
                assert_eq!(keys, shortcuts, "{keymap:?}");
                assert_eq!(command.shortcut_keys(), shortcuts.first().copied());
                found.iter().map(ToString::to_string).collect::<Vec<_>>()
            });
            assert_eq!(found, issues, "{keymap:?}");
            for (keys, expected) in pressed {
                window.update(|_, cx| cx.default_global::<Log>().0.clear());
                window.simulate_keystrokes(keys);
                assert_eq!(first(window), expected, "{keymap:?} {keys}");
            }
        }
    }
}
