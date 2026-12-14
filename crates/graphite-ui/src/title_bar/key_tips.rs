//! Key tips: a tap of Alt, or F10, letters every title-bar target; a second
//! key picks one, and picking a ribbon tab letters that tab's commands.
//! [`KeyTips`] works out the letters and hands each target its own, which the
//! target draws as a badge in the deferred layer. While no tips show nothing is
//! drawn and no key is watched; the badges have no role, so a screen reader
//! hears the controls as before.
use super::{AppMenuButton, QuickAccess};
use crate::Ribbon;
use crate::commands::{Commands, FocusMenuBar, Rank, alt_away, on_window_action_at};
use crate::desktop::native_menus_installed;
use crate::motion;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::base::TestTextExt;
use gpui_kit::component::WindowExt;
use gpui_kit::{
    Anchor, AnchoredPositionMode, AnyElement, App, Context, ElementId, Entity, InteractiveElement,
    IntoElement, Keystroke, ParentElement, Render, SharedString, Styled, Subscription, Window,
    anchored, deferred, div, point, px, relative,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// One badge as its target draws it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KeyTip {
    pub keys: SharedString,
    /// Changes at each show and level, so the badge fades in again.
    pub generation: usize,
}

/// The badges of one kind of target, by the id of what each picks.
pub(crate) type TipMap = Vec<(SharedString, KeyTip)>;

pub(crate) fn tip_for<'a>(tips: &'a TipMap, id: &str) -> Option<&'a KeyTip> {
    tips.iter()
        .find(|(known, _)| known == id)
        .map(|(_, tip)| tip)
}

/// Where a badge sits on its target, clear of its glyph and label.
#[derive(Clone, Copy)]
pub(crate) enum Place {
    /// Centred under the control: title-bar items and tabs.
    Below,
    /// Centred on the bottom edge, between the label and the group's.
    Bottom,
    /// Over the left of the button's own glyph, inside its bounds: small and
    /// icon buttons. It hides the glyph while tips show, never a neighbour.
    Start,
    /// Centred over a button too narrow for a badge's usual padding: a split
    /// button's arrow.
    Fit,
}

/// The gap between ribbon columns and icon buttons.
pub(crate) fn tip_room() -> f32 {
    let (m, t) = (theme::metrics(), theme::typography());
    t.label_line - m.s4 - m.s2 - m.s4
}

/// The badge for `tip`, to add as a child of a `relative` target.
pub(crate) fn badge(tip: &KeyTip, place: Place, cx: &App) -> AnyElement {
    let (p, m, t) = (palette(), theme::metrics(), theme::typography());
    let face = text::small(tip.keys.clone())
        .font_weight(text::MEDIUM)
        .text_color(p.surface)
        .bg(p.text)
        .rounded(px(m.radius))
        .shadow_sm()
        .flex()
        .justify_center()
        .h(px(t.label_line));
    let face = if matches!(place, Place::Fit) {
        face
    } else {
        face.px(px(m.s4)).min_w(px(t.label_line))
    };
    let id = ElementId::NamedInteger("key-tip".into(), tip.generation as u64);
    let face = motion::present(face, id, 0., cx).test_text(tip.keys.clone());
    let at = div().absolute().size_0();
    let (anchor, at) = match place {
        Place::Below => (
            Anchor::TopCenter,
            at.left(relative(0.5)).bottom(px(t.label_line / 2.)),
        ),
        // Down into the gap over the group's label, whose line has room above
        // its ink: a large button leaves less than a badge under its label.
        Place::Bottom => (
            Anchor::BottomCenter,
            at.left(relative(0.5)).bottom(px(-m.s4)),
        ),
        Place::Start => (Anchor::LeftCenter, at.left(px(0.)).top(relative(0.5))),
        Place::Fit => (
            Anchor::TopCenter,
            at.left(relative(0.5))
                .top(px((m.control_sm - t.label_line) / 2.)),
        ),
    };
    at.child(deferred(anchored().anchor(anchor).snap_to_window().child(face)).with_priority(1))
        .into_any_element()
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    AppMenu,
    Quick(SharedString),
    Tab(SharedString),
    CommandBox,
    Command(SharedString),
    /// The menu arrow of a split button, by its command.
    Menu(SharedString),
}

#[derive(Clone, PartialEq)]
enum Level {
    Bar,
    Tab(SharedString),
}

pub(crate) type Open = Rc<dyn Fn(&mut Window, &mut App)>;

/// What a [`CommandBox`](crate::CommandBox) linked with
/// [`CommandBox::key_tips`](crate::CommandBox::key_tips) shares: it says it is
/// there, and while its tip shows it leaves the way to open it.
#[derive(Default)]
pub(crate) struct BoxLink {
    pub seen: Cell<bool>,
    pub tip: RefCell<Option<KeyTip>>,
    pub open: RefCell<Option<Open>>,
}

/// Title-bar keys that the tabs never take: the app menu, the command box and
/// the quick-access digits.
const RESERVED: [&str; 11] = ["F", "Q", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// The key-tip layer of a window. Give it the title bar's parts, put it in the
/// [`TitleBar`](crate::TitleBar) with [`TitleBar::key_tips`](crate::TitleBar::key_tips)
/// and link the command box with
/// [`CommandBox::key_tips`](crate::CommandBox::key_tips). Alt or F10 (with a
/// [`command_scope`](crate::command_scope) at the window root) shows: F for the
/// app menu, 1 to 9 for quick access, a letter for each ribbon tab and Q for
/// the command box. Esc steps back a level, then closes; a click, the window
/// losing focus or a key that picks nothing closes. With a
/// [`MenuBar`](crate::MenuBar) in the window, Alt and F10 show the tips
/// unless the bar is in use, which they close. Commands of a group folded
/// into a dropdown keep their keys but show no badge.
pub struct KeyTips {
    app_menu: Option<Entity<AppMenuButton>>,
    quick: Option<Entity<QuickAccess>>,
    ribbon: Option<Entity<Ribbon>>,
    level: Option<Level>,
    typed: String,
    generation: usize,
    link: Rc<BoxLink>,
    /// The key watch and the activation watch, only while tips show.
    live: Vec<Subscription>,
    _keys: [Subscription; 2],
}

impl KeyTips {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let me = cx.weak_entity();
        let keys =
            on_window_action_at::<FocusMenuBar>(Rank::KeyTips, window, cx, move |window, cx| {
                me.update(cx, |tips, cx| tips.toggle(window, cx))
                    .unwrap_or(false)
            });
        let away = cx.observe_window_activation(window, |_, window, cx| alt_away(window, cx));
        Self {
            app_menu: None,
            quick: None,
            ribbon: None,
            level: None,
            typed: String::new(),
            generation: 0,
            link: Rc::default(),
            live: Vec::new(),
            _keys: [keys, away],
        }
    }

    pub fn app_menu(mut self, button: &Entity<AppMenuButton>) -> Self {
        self.app_menu = Some(button.clone());
        self
    }

    pub fn quick_access(mut self, quick: &Entity<QuickAccess>) -> Self {
        self.quick = Some(quick.clone());
        self
    }

    /// Tabs take a letter from their label unless
    /// [`RibbonTab::key_tip`](crate::RibbonTab::key_tip) gives one; a tab's
    /// commands likewise, or [`Command::key_tip`](crate::Command::key_tip),
    /// taking two letters where one would clash.
    pub fn ribbon(mut self, ribbon: &Entity<Ribbon>) -> Self {
        self.ribbon = Some(ribbon.clone());
        self
    }

    pub fn is_showing(&self) -> bool {
        self.level.is_some()
    }

    /// The keys of the tips on show, in the order the bar holds them.
    pub fn shown(&self, window: &Window, cx: &App) -> Vec<SharedString> {
        self.visible(window, cx)
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    }

    /// Shows the title-bar tips; false when there is nothing to letter.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.level = Some(Level::Bar);
        if self.tips(window, cx).is_empty() {
            self.level = None;
            return false;
        }
        self.typed.clear();
        self.generation += 1;
        let here = window.window_handle().window_id();
        let me = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle().window_id() != here {
                return;
            }
            let stroke = &event.keystroke;
            let stop = me.update(cx, |tips, cx| tips.key(stroke, window, cx));
            if stop.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let away = cx.observe_window_activation(window, |tips, window, cx| {
            if !window.is_window_active() {
                tips.hide(window, cx);
            }
        });
        self.live = vec![keys, away];
        self.push(window, cx);
        true
    }

    pub fn hide(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(level) = self.level.take() else {
            return;
        };
        if matches!(level, Level::Tab(_)) {
            self.close_peek(cx);
        }
        self.typed.clear();
        self.live.clear();
        self.push(window, cx);
    }

    /// Takes `key` as if typed while tips show, for the gallery.
    #[cfg(feature = "gallery")]
    pub(crate) fn type_key(
        &mut self,
        key: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Ok(stroke) = Keystroke::parse(key) {
            self.key(&stroke, window, cx);
        }
    }

    pub(crate) fn link(&self) -> Rc<BoxLink> {
        self.link.clone()
    }

    /// Alt or F10: hides the tips, or closes an open app menu as a menu bar
    /// would, or shows them unless a dialog has the window.
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.is_showing() {
            self.hide(window, cx);
            return true;
        }
        if let Some(button) = self.app_menu.clone().filter(|b| b.read(cx).is_open()) {
            return button.update(cx, |button, cx| button.open(window, cx));
        }
        if window.has_active_dialog(cx) {
            return false;
        }
        self.show(window, cx)
    }

    /// Handles a key while tips show; true when it is used up here.
    fn key(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let m = stroke.modifiers;
        let chord = m.control || m.alt || m.platform || m.function;
        match stroke.key.as_str() {
            "escape" if !chord => {
                self.back(window, cx);
                return true;
            }
            "alt" | "f10" if !chord => {
                self.hide(window, cx);
                return true;
            }
            _ => {}
        }
        // A shortcut closes the tips and still runs, as Alt+F opens the menu.
        if chord {
            self.hide(window, cx);
            return false;
        }
        let typed = format!("{}{}", self.typed, stroke.key.to_uppercase());
        let tips = self.tips(window, cx);
        let mut matching = tips
            .into_iter()
            .filter(|(keys, _)| keys.starts_with(&typed));
        let first = matching.next();
        match first {
            Some((keys, target)) if *keys == typed => self.pick(target, window, cx),
            Some(_) => {
                self.typed = typed;
                self.push(window, cx);
            }
            None => self.hide(window, cx),
        }
        true
    }

    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.typed.is_empty() {
            self.typed.clear();
        } else if let Some(Level::Tab(_)) = self.level {
            self.close_peek(cx);
            self.level = Some(Level::Bar);
            self.generation += 1;
        } else {
            return self.hide(window, cx);
        }
        self.push(window, cx);
    }

    fn pick(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            Target::Tab(id) => {
                if let Some(ribbon) = &self.ribbon {
                    ribbon.update(cx, |ribbon, cx| ribbon.select(&id, cx));
                }
                self.level = Some(Level::Tab(id));
                self.typed.clear();
                self.generation += 1;
                self.push(window, cx);
            }
            Target::AppMenu => {
                self.hide(window, cx);
                if let Some(button) = self.app_menu.clone() {
                    button.update(cx, |button, cx| button.open(window, cx));
                }
            }
            Target::CommandBox => {
                let open = self.link.open.borrow().clone();
                self.hide(window, cx);
                if let Some(open) = open {
                    open(window, cx);
                }
            }
            Target::Menu(id) => {
                self.hide(window, cx);
                if let Some(ribbon) = &self.ribbon {
                    ribbon.update(cx, |ribbon, cx| ribbon.open_menu(id, cx));
                }
            }
            Target::Quick(id) | Target::Command(id) => {
                self.hide(window, cx);
                Commands::dispatch(id, window, cx);
            }
        }
    }

    fn close_peek(&self, cx: &mut App) {
        if let Some(ribbon) = &self.ribbon {
            ribbon.update(cx, |ribbon, cx| {
                ribbon.close_peek(cx);
            });
        }
    }

    /// Every tip of the level on show, typed or not.
    fn tips(&self, window: &Window, cx: &App) -> Vec<(SharedString, Target)> {
        let mut out = Vec::new();
        match &self.level {
            None => {}
            Some(Level::Bar) => {
                if self.app_menu.is_some() && !native_menus_installed(cx) {
                    out.push(("F".into(), Target::AppMenu));
                }
                if let Some(quick) = &self.quick {
                    let ids = quick.read(cx).tip_ids(window, cx);
                    let digits = ids.into_iter().take(9).enumerate();
                    out.extend(
                        digits.map(|(at, id)| ((at + 1).to_string().into(), Target::Quick(id))),
                    );
                }
                if let Some(ribbon) = &self.ribbon {
                    let tabs = ribbon.read(cx).tip_tabs();
                    let items: Vec<_> = tabs
                        .iter()
                        .map(|(_, label, fixed)| (fixed.as_deref(), &**label))
                        .collect();
                    let keys = assign(&items, &RESERVED);
                    out.extend(
                        keys.into_iter()
                            .zip(tabs)
                            .map(|(keys, (id, ..))| (keys, Target::Tab(id))),
                    );
                }
                if self.link.seen.get() {
                    out.push(("Q".into(), Target::CommandBox));
                }
            }
            Some(Level::Tab(tab)) => {
                let Some(ribbon) = &self.ribbon else {
                    return out;
                };
                let commands: Vec<_> = ribbon
                    .read(cx)
                    .tip_commands(tab, window, cx)
                    .into_iter()
                    .filter_map(|id| Commands::get(&id, window, cx))
                    .collect();
                let arrows: Vec<_> = ribbon
                    .read(cx)
                    .tip_arrows(tab, window, cx)
                    .into_iter()
                    .filter_map(|id| Commands::get(&id, window, cx))
                    .map(|c| (c.id().clone(), c.label().clone()))
                    .collect();
                let items: Vec<_> = commands
                    .iter()
                    .map(|c| (c.key_tip_keys().map(|k| &**k), &**c.label()))
                    .chain(arrows.iter().map(|(_, label)| (None, &**label)))
                    .collect();
                let mut keys = assign(&items, &[]).into_iter();
                out.extend(
                    commands
                        .iter()
                        .map(|c| Target::Command(c.id().clone()))
                        .chain(arrows.iter().map(|(id, _)| Target::Menu(id.clone())))
                        .zip(&mut keys)
                        .map(|(target, keys)| (keys, target)),
                );
            }
        }
        out
    }

    /// The tips that what has been typed so far still leads to.
    fn visible(&self, window: &Window, cx: &App) -> Vec<(SharedString, Target)> {
        let mut tips = self.tips(window, cx);
        tips.retain(|(keys, _)| keys.starts_with(&self.typed));
        tips
    }

    /// Hands each target its badges, or none, and draws again.
    fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.visible(window, cx);
        let generation = self.generation;
        let tip = |keys: &SharedString| KeyTip {
            keys: keys.clone(),
            generation,
        };
        let of = |f: &dyn Fn(&Target) -> Option<SharedString>| -> TipMap {
            shown
                .iter()
                .filter_map(|(keys, t)| Some((f(t)?, tip(keys))))
                .collect()
        };
        let only = |want: Target| {
            shown
                .iter()
                .find(|(_, t)| *t == want)
                .map(|(keys, _)| tip(keys))
        };
        if let Some(button) = &self.app_menu {
            let tip = only(Target::AppMenu);
            button.update(cx, |button, cx| {
                button.key_tip = tip;
                cx.notify();
            });
        }
        if let Some(quick) = &self.quick {
            let tips = of(&|t| match t {
                Target::Quick(id) => Some(id.clone()),
                _ => None,
            });
            quick.update(cx, |quick, cx| {
                quick.key_tips = tips;
                cx.notify();
            });
        }
        if let Some(ribbon) = &self.ribbon {
            let tabs = of(&|t| match t {
                Target::Tab(id) => Some(id.clone()),
                _ => None,
            });
            let commands = of(&|t| match t {
                Target::Command(id) => Some(id.clone()),
                _ => None,
            });
            let arrows = of(&|t| match t {
                Target::Menu(id) => Some(id.clone()),
                _ => None,
            });
            ribbon.update(cx, |ribbon, cx| {
                ribbon.tips = (tabs, commands, arrows);
                cx.notify();
            });
        }
        *self.link.tip.borrow_mut() = only(Target::CommandBox);
        if self.level.is_none() {
            self.link.open.borrow_mut().take();
        }
        cx.notify();
        window.refresh();
    }
}

/// Prefix-free keys for `items` (a fixed key, a label), clear of `taken`:
/// each fixed key as given, the rest a letter of the label, word initials
/// first, then two letters, then any free pair.
fn assign(items: &[(Option<&str>, &str)], taken: &[&str]) -> Vec<SharedString> {
    let fixed: Vec<Option<String>> = items
        .iter()
        .map(|(f, _)| f.map(str::to_uppercase))
        .collect();
    let mut used: Vec<String> = taken.iter().map(|t| t.to_uppercase()).collect();
    used.extend(fixed.iter().flatten().cloned());
    let clash = |used: &[String], keys: &str| {
        used.iter()
            .any(|u| u.starts_with(keys) || keys.starts_with(u.as_str()))
    };
    let alphabet: Vec<char> = ('A'..='Z').collect();
    items
        .iter()
        .zip(fixed)
        .map(|((_, label), fixed)| {
            if let Some(fixed) = fixed {
                return fixed.into();
            }
            let letters = letters(label);
            let singles = letters.iter().map(char::to_string);
            let head = letters.first().copied();
            let pairs = letters
                .iter()
                .skip(1)
                .filter_map(|b| Some(format!("{}{b}", head?)));
            let any = alphabet
                .iter()
                .flat_map(|a| alphabet.iter().map(move |b| format!("{a}{b}")));
            let keys = singles
                .chain(pairs)
                .chain(any)
                .find(|keys| !clash(&used, keys))
                .unwrap_or_default();
            used.push(keys.clone());
            keys.into()
        })
        .collect()
}

/// The typeable letters and digits of `label` in upper case, word initials
/// first, each once.
fn letters(label: &str) -> Vec<char> {
    let upper: Vec<char> = label.chars().flat_map(char::to_uppercase).collect();
    let typeable = |c: &char| c.is_ascii_alphanumeric();
    let initials = upper
        .iter()
        .enumerate()
        .filter(|(at, c)| typeable(c) && (*at == 0 || !upper[at - 1].is_alphanumeric()))
        .map(|(_, c)| *c);
    let rest = upper.iter().copied().filter(typeable);
    initials.chain(rest).fold(Vec::new(), |mut all, c| {
        if !all.contains(&c) {
            all.push(c);
        }
        all
    })
}

impl Render for KeyTips {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_showing() {
            return div().into_any_element();
        }
        let viewport = window.viewport_size();
        // Over everything and occluding nothing: a press anywhere closes the
        // tips and still reaches what is under it.
        deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Window)
                .position(point(px(0.), px(0.)))
                .child(
                    div()
                        .id("key-tips-backdrop")
                        .w(viewport.width)
                        .h(viewport.height)
                        .on_any_mouse_down(
                            cx.listener(|tips, _, window, cx| tips.hide(window, cx)),
                        ),
                ),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, TestWindow};
    use crate::{
        Command, CommandBox, CommandPalette, Glyph, PaletteCommand, RibbonGroup, RibbonTab,
        TitleBar, command_scope,
    };
    use gpui_kit::{AppContext, FocusHandle, Global, Modifiers, TestAppContext};

    #[derive(Default)]
    struct Ran(Vec<SharedString>);
    impl Global for Ran {}

    struct Host {
        tips: Entity<KeyTips>,
        menu: Entity<AppMenuButton>,
        quick: Entity<QuickAccess>,
        ribbon: Entity<Ribbon>,
        focus: FocusHandle,
        _commands: Subscription,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let palette = |window: &Window, cx: &App| {
                let save = PaletteCommand::command("file.save", window, cx);
                CommandPalette::new("Run a command").group("File", [save])
            };
            command_scope(div().id("root").track_focus(&self.focus))
                .size_full()
                .child(
                    TitleBar::new()
                        .embedded()
                        .key_tips(&self.tips)
                        .app_menu(self.menu.clone())
                        .leading(self.quick.clone())
                        .leading(Ribbon::tab_strip(&self.ribbon))
                        .trailing(CommandBox::new(palette).key_tips(&self.tips)),
                )
                .child(self.ribbon.clone())
        }
    }

    /// id, label, key tip
    const COMMANDS: [(&str, &str, Option<&str>); 10] = [
        ("file.save", "Save", None),
        ("edit.undo", "Undo", None),
        ("edit.redo", "Redo", None),
        ("edit.cut", "Cut", None),
        ("edit.copy", "Copy", None),
        ("edit.paste", "Paste", None),
        ("insert.table", "Table", None),
        ("insert.image", "Image", None),
        ("view.grid", "Grid", Some("ZA")),
        ("view.snap", "Snap", Some("ZB")),
    ];

    fn open(cx: &mut TestAppContext) -> TestWindow<Host> {
        let mut window = testing::open_view(cx, |window, cx| {
            let commands = COMMANDS.map(|(id, label, tip)| {
                let command = Command::new(id, label)
                    .icon(Glyph::File)
                    .on_run(move |_, cx| cx.default_global::<Ran>().0.push(id.into()));
                match tip {
                    Some(tip) => command.key_tip(tip),
                    None => command,
                }
            });
            let menu = cx.new(|cx| {
                AppMenuButton::new(Glyph::Layers, window, cx)
                    .menu(|window, cx| crate::Menu::new().command("file.save", window, cx))
            });
            let quick = cx.new(|_| QuickAccess::new(["file.save", "edit.undo", "edit.redo"]));
            let ribbon = cx.new(|cx| {
                let group = |name: &str, ids: &[&str]| {
                    ids.iter()
                        .fold(RibbonGroup::new(name.to_string()), |g, id| g.small(*id))
                };
                Ribbon::new(window, cx)
                    .without_tab_row()
                    .tab(
                        RibbonTab::new("home", "Home")
                            .group(group("Clipboard", &["edit.cut", "edit.copy", "edit.paste"])),
                    )
                    .tab(
                        RibbonTab::new("insert", "Insert").group(
                            RibbonGroup::new("Insert")
                                .small("insert.table")
                                .large_split("insert.image", |window, cx| {
                                    crate::Menu::new().command("view.grid", window, cx)
                                }),
                        ),
                    )
                    .tab(
                        RibbonTab::new("view", "View")
                            .group(group("Show", &["view.grid", "view.snap"])),
                    )
            });
            let tips = cx.new(|cx| {
                KeyTips::new(window, cx)
                    .app_menu(&menu)
                    .quick_access(&quick)
                    .ribbon(&ribbon)
            });
            Host {
                tips,
                menu,
                quick,
                ribbon,
                focus: cx.focus_handle(),
                _commands: Commands::register_in(window, commands, cx),
            }
        });
        let focus = window.update_view(|host, _, _| host.focus.clone());
        window.update(|window, cx| focus.focus(window, cx));
        window.draw();
        window
    }

    /// `tap` is a tap of Alt alone and `hold-f` Alt held for Alt+F, sent as
    /// the modifier changes a keyboard makes; `alt-click`, `away` (Alt+Tab
    /// away and back) and `activate` end in a bare Alt release; anything else
    /// is pressed.
    fn send(window: &mut TestWindow<Host>, keys: &str) {
        for key in keys.split(' ') {
            match key {
                "tap" => {
                    window.modifiers(Modifiers::alt());
                    window.modifiers(Modifiers::none());
                }
                "hold-f" => {
                    window.modifiers(Modifiers::alt());
                    window.press("alt-f");
                    window.modifiers(Modifiers::none());
                }
                "click" => window.click_at(point(px(600.), px(300.))),
                "alt-click" => {
                    window.modifiers(Modifiers::alt());
                    window.click_at_with(point(px(600.), px(300.)), Modifiers::alt());
                    window.modifiers(Modifiers::none());
                }
                "away" => {
                    window.modifiers(Modifiers::alt());
                    window.away_and_back();
                    window.modifiers(Modifiers::none());
                }
                // The tap Windows needs to bring a window to the front.
                "activate" => {
                    window.update(crate::activate_window);
                    send(window, "tap");
                }
                key => window.press(key),
            }
        }
        window.settle();
        window.draw();
    }

    fn roles(window: &mut TestWindow<Host>) -> Vec<String> {
        let mut all: Vec<String> = window
            .snapshots()
            .iter()
            .map(|e| format!("{:?} {:?}", e.role(), e.label()))
            .collect();
        all.sort();
        all
    }

    const BAR: &[&str] = &["F", "1", "2", "3", "H", "I", "V", "Q"];

    /// UI-SH-065, UI-SH-212: Alt or F10 letters the bar, a key picks, a tab
    /// letters its commands, two-letter tips narrow, Esc steps back, and a
    /// stray key, a click, a held Alt, Alt+Tab back, the Alt that activating a
    /// window fakes or Alt over an open menu or palette leave no tips. The
    /// badges draw and leave what a screen reader hears unchanged.
    #[gpui_kit::test]
    fn key_tips_show_pick_step_back_and_close(cx: &mut TestAppContext) {
        let mut window = open(cx);
        let heard = roles(&mut window);
        // (keys, tips on show, command run, app menu open, palette open, tab)
        type Row = (
            &'static str,
            &'static [&'static str],
            Option<&'static str>,
            bool,
            bool,
            &'static str,
        );
        let table: [Row; 25] = [
            ("tap", BAR, None, false, false, "home"),
            ("escape", &[], None, false, false, "home"),
            ("activate", &[], None, false, false, "home"),
            ("tap", BAR, None, false, false, "home"),
            ("escape", &[], None, false, false, "home"),
            ("f10", BAR, None, false, false, "home"),
            ("f", &[], None, true, false, "home"),
            ("escape", &[], None, false, false, "home"),
            ("f10 1", &[], Some("file.save"), false, false, "home"),
            ("tap q", &[], None, false, true, "home"),
            ("escape", &[], None, false, false, "home"),
            ("tap i", &["T", "I", "M"], None, false, false, "insert"),
            ("t", &[], Some("insert.table"), false, false, "insert"),
            ("tap i i", &[], Some("insert.image"), false, false, "insert"),
            ("tap h", &["C", "O", "P"], None, false, false, "home"),
            ("escape", BAR, None, false, false, "home"),
            ("escape", &[], None, false, false, "home"),
            ("tap v z", &["ZA", "ZB"], None, false, false, "view"),
            ("a", &[], Some("view.grid"), false, false, "view"),
            ("tap x", &[], None, false, false, "view"),
            ("tap click", &[], None, false, false, "view"),
            ("alt-click", &[], None, false, false, "view"),
            ("away", &[], None, false, false, "view"),
            ("tap f tap", &[], None, false, false, "view"),
            ("tap q tap", &[], None, false, false, "view"),
        ];
        for (keys, tips, ran, menu, palette, tab) in table {
            window.update(|_, cx| cx.default_global::<Ran>().0.clear());
            send(&mut window, keys);
            let (shown, got) = window.update_view(|host, window, cx| {
                let shown = host.tips.read(cx).shown(window, cx);
                let got = (
                    cx.default_global::<Ran>().0.last().cloned(),
                    host.menu.read(cx).is_open(),
                    window.has_active_dialog(cx),
                    host.ribbon.read(cx).active().clone(),
                );
                (shown, got)
            });
            assert_eq!(shown, tips, "{keys}: tips");
            let want = (
                ran.map(SharedString::from),
                menu,
                palette,
                SharedString::from(tab),
            );
            assert_eq!(got, want, "{keys}: effect");
            let texts = window.texts();
            for tip in tips {
                assert!(texts.iter().any(|t| t == tip), "{keys}: {tip} drawn");
            }
            if tips == BAR {
                assert_eq!(roles(&mut window), heard, "{keys}: heard the same");
            }
        }
        // The arrow of a split button has a tip of its own and opens its menu.
        send(&mut window, "escape tap i m");
        window.settle();
        window.draw();
        assert!(
            roles(&mut window).iter().any(|r| r.contains("\"Grid\"")),
            "arrow menu open"
        );
        send(&mut window, "escape");
        // Focus the root again for Alt+F; the palette Alt closed may not.
        let focus = window.update_view(|host, _, _| host.focus.clone());
        window.update(|window, cx| focus.focus(window, cx));
        send(&mut window, "hold-f");
        let (shown, menu) = window.update_view(|host, _, cx| {
            (
                host.tips.read(cx).is_showing(),
                host.menu.read(cx).is_open(),
            )
        });
        assert_eq!(
            (shown, menu),
            (false, true),
            "Alt+F opens the menu, no tips"
        );
        assert!(!window.texts().iter().any(|t| t == "Q"), "no badge left");
        let quick = window.update_view(|host, _, cx| host.quick.read(cx).key_tips.len());
        assert_eq!(quick, 0);
    }

    #[test]
    fn keys_are_prefix_free_mnemonic_and_keep_fixed_ones() {
        // (items as (fixed, label), taken, keys)
        type Items = &'static [(Option<&'static str>, &'static str)];
        let table: [(Items, &[&str], &[&str]); 5] = [
            (
                &[(None, "Home"), (None, "Insert"), (None, "View")],
                &[],
                &["H", "I", "V"],
            ),
            (
                &[(None, "Cut"), (None, "Copy"), (None, "Paste")],
                &[],
                &["C", "O", "P"],
            ),
            (&[(None, "File"), (None, "Format")], &RESERVED, &["I", "O"]),
            (&[(Some("zb"), "Grid"), (None, "Zoom")], &[], &["ZB", "O"]),
            (
                &[(None, "A"), (None, "A"), (None, "A b")],
                &[],
                &["A", "BA", "BB"],
            ),
        ];
        for (items, taken, keys) in table {
            let got = assign(items, taken);
            assert_eq!(got, keys, "{items:?}");
        }
        let many: Vec<String> = (0..40).map(|i| format!("Item {i}")).collect();
        let items: Vec<_> = many.iter().map(|l| (None, l.as_str())).collect();
        let keys = assign(&items, &[]);
        for (at, a) in keys.iter().enumerate() {
            let clash = keys
                .iter()
                .enumerate()
                .any(|(b, k)| b != at && k.starts_with(&**a));
            assert!(!a.is_empty() && !clash, "{a} in {keys:?}");
        }
        assert!(
            keys.iter().any(|k| k.len() == 2),
            "two letters where needed"
        );
    }
}
