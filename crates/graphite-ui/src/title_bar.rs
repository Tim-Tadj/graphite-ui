//! Application chrome: a menu bar of [`Menu`]s and a client-drawn title bar on
//! Kit's, which owns dragging, snapping, double-click and the window controls
//! on every platform. Kit's `AppMenuBar` reads the platform's action menus, so
//! the bar follows its key context, role and hover switching over our `Menu`.
use super::commands::{FocusMenuBar, on_window_action};
use super::menu::{Build, Menu};
use super::text::{self, TextExt};
use crate::icons::icon_at;
use crate::theme::{self, palette};
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight};
use gpui_kit::component::IconNamed;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{TITLE_BAR_HEIGHT, TitleBar as KitTitleBar};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Decorations, DismissEvent, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Pixels, Render,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowOptions, anchored, deferred, div, px,
};
use std::rc::Rc;

const CONTEXT: &str = "GraphiteMenuBar";

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("space", Confirm { secondary: false }, Some(CONTEXT)),
    ]);
}

/// Top-level menus in a row. A click opens one; while one is open, hovering
/// another switches to it; Left and Right move along; F10 or Alt focus the
/// bar (with a [`command_scope`](crate::command_scope) at the window root);
/// Escape closes. Put it in a [`TitleBar`] or in a strip of its own.
pub struct MenuBar {
    menus: Vec<(SharedString, Build)>,
    open: Option<usize>,
    highlighted: Option<usize>,
    popup: Option<Entity<PopupMenu>>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    /// Where the open menus send their commands: what had focus when the
    /// first of them opened.
    context: Option<FocusHandle>,
    escaping: bool,
    /// Set by a keyboard open; the menu's first item is lit once it is drawn.
    select_first: bool,
    dismiss: Option<Subscription>,
    _subscriptions: [Subscription; 2],
}

impl MenuBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let bar = cx.weak_entity();
        // One bar per window answers F10 and Alt.
        let keys = on_window_action::<FocusMenuBar>(window, cx, move |window, cx| {
            bar.update(cx, |bar, cx| bar.activate(window, cx))
                .unwrap_or(false)
        });
        let blur = cx.on_blur(&focus, window, |bar, _, cx| {
            if bar.open.is_none() {
                bar.highlighted = None;
                cx.notify();
            }
        });
        Self {
            menus: Vec::new(),
            open: None,
            highlighted: None,
            popup: None,
            focus,
            restore: None,
            context: None,
            escaping: false,
            select_first: false,
            dismiss: None,
            _subscriptions: [keys, blur],
        }
    }

    /// A top-level menu, built each time it opens.
    pub fn menu(
        mut self,
        label: impl Into<SharedString>,
        build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.menus.push((label.into(), Rc::new(build)));
        self
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(crate) fn builders(&self) -> Vec<(SharedString, Build)> {
        self.menus.clone()
    }

    /// Opens menu `index`, closing any other.
    pub fn open_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_with(index, false, window, cx);
    }

    /// A menu opened from the keyboard lights its first enabled item, so
    /// Enter runs it straight away.
    fn open_with(
        &mut self,
        index: usize,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, build)) = self.menus.get(index) else {
            return;
        };
        if self.open.is_none() {
            self.context = if self.focus.is_focused(window) {
                self.restore.clone()
            } else {
                window.focused(cx)
            };
        }
        // Each menu is built with the context focused, so its items read
        // their state there, and the menu hands focus back to it on closing.
        if let Some(context) = &self.context {
            context.focus(window, cx);
        }
        let (build, context) = (build.clone(), self.context.clone());
        let popup = PopupMenu::build(window, cx, move |popup, window, cx| {
            let popup = build(window, cx).build(popup, window, cx);
            match context {
                Some(context) => popup.action_context(context),
                None => popup,
            }
        });
        self.dismiss =
            Some(
                cx.subscribe_in(&popup, window, |bar, _, _: &DismissEvent, window, cx| {
                    if std::mem::take(&mut bar.escaping) {
                        bar.back_to_bar(window, cx);
                    } else {
                        bar.reset(cx);
                    }
                }),
            );
        let handle = popup.read(cx).focus_handle(cx);
        handle.focus(window, cx);
        self.select_first = keyboard;
        self.popup = Some(popup);
        self.open = Some(index);
        self.highlighted = Some(index);
        cx.notify();
    }

    /// Escape in a menu closes it and leaves its title lit in the focused bar.
    fn back_to_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.open;
        let context = self.context.take();
        self.reset(cx);
        self.restore = context;
        self.highlighted = at;
        self.focus.focus(window, cx);
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.highlighted = None;
        self.popup = None;
        self.dismiss = None;
        self.restore = None;
        self.context = None;
        self.escaping = false;
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let back = self.restore.clone().or(self.context.clone());
        if (self.open.is_some() || self.focus.is_focused(window))
            && let Some(back) = back
        {
            back.focus(window, cx);
        }
        self.reset(cx);
    }

    /// Focuses the bar with its first title lit, or closes it if it is in
    /// use; false when it has no menus.
    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menus.is_empty() || crate::desktop::native_menus_installed(cx) {
            return false;
        }
        if self.open.is_some() || self.highlighted.is_some() {
            self.close(window, cx);
            return true;
        }
        self.restore = window.focused(cx);
        self.focus.focus(window, cx);
        self.highlighted = Some(0);
        cx.notify();
        true
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.menus.len();
        let Some(at) = self.open.or(self.highlighted).filter(|_| count > 0) else {
            return;
        };
        let next = if forward {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        };
        if self.open.is_some() {
            self.open_with(next, true, window, cx);
        } else {
            self.highlighted = Some(next);
            cx.notify();
        }
    }

    fn open_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (None, Some(at)) = (self.open, self.highlighted) {
            self.open_with(at, true, window, cx);
        }
    }

    fn item(&self, index: usize, label: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let p = palette();
        let open = self.open == Some(index);
        let lit = open || self.highlighted == Some(index);
        div()
            .id(("menu-bar-item", index))
            .child(
                text::row()
                    .id(("menu-bar-title", index))
                    .role(Role::MenuItem)
                    .aria_label(label.clone())
                    .aria_expanded(open)
                    .h(px(theme::metrics().control_sm))
                    .px(px(theme::metrics().s8))
                    .rounded(px(theme::metrics().radius))
                    .when(lit, |this| this.bg(if open { p.pressed } else { p.hover }))
                    .hover(|style| style.bg(p.hover))
                    .child(text::body(label.clone()))
                    // Mouse down, not click, opens it, as in a native bar; it
                    // also keeps the title bar from starting a window drag.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |bar, _, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                            if open {
                                bar.close(window, cx);
                            } else {
                                bar.open_menu(index, window, cx);
                            }
                        }),
                    )
                    .on_hover(cx.listener(move |bar, hovered: &bool, window, cx| {
                        if *hovered && bar.open.is_some_and(|open| open != index) {
                            bar.open_menu(index, window, cx);
                        }
                    })),
            )
            .when_some(self.popup.clone().filter(|_| open), |this, popup| {
                this.child(deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(px(theme::metrics().s8))
                        .child(div().occlude().mt(px(theme::metrics().s2)).child(popup)),
                ))
            })
            .into_any_element()
    }
}

impl Render for MenuBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.select_first) {
            // After this frame, when the menu is in the focus path.
            cx.defer_in(window, |bar, window, cx| {
                if let Some(popup) = &bar.popup {
                    let menu = popup.read(cx).focus_handle(cx);
                    menu.dispatch_action(&SelectDown, window, cx);
                }
            });
        }
        let items: Vec<AnyElement> = if crate::desktop::native_menus_installed(cx) {
            Vec::new()
        } else {
            let menus = self.menus.iter().enumerate();
            menus
                .map(|(i, (label, _))| self.item(i, label, cx))
                .collect()
        };
        text::row()
            .id("menu-bar")
            .role(Role::MenuBar)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .gap_0()
            .capture_action(cx.listener(|bar, _: &Cancel, _, _| {
                bar.escaping = bar.open.is_some();
            }))
            .on_action(cx.listener(|bar, _: &SelectLeft, window, cx| bar.step(false, window, cx)))
            .on_action(cx.listener(|bar, _: &SelectRight, window, cx| bar.step(true, window, cx)))
            .on_action(
                cx.listener(|bar, _: &SelectDown, window, cx| bar.open_highlighted(window, cx)),
            )
            .on_action(cx.listener(|bar, _: &Confirm, window, cx| bar.open_highlighted(window, cx)))
            .on_action(cx.listener(|bar, _: &Cancel, window, cx| bar.close(window, cx)))
            .children(items)
    }
}

impl Focusable for MenuBar {
    fn focus_handle(&self, _: &App) -> gpui_kit::FocusHandle {
        self.focus.clone()
    }
}

/// A client-drawn title bar: app icon, menu bar, a centred document title, a
/// trailing slot, then the window controls. Open its window with
/// [`TitleBar::window_options`].
#[derive(IntoElement, Default)]
pub struct TitleBar {
    glyph: Option<SharedString>,
    menu_bar: Option<Entity<MenuBar>>,
    title: Option<SharedString>,
    trailing: Vec<AnyElement>,
}

impl TitleBar {
    pub fn new() -> Self {
        Self::default()
    }
    /// The window options a title-bar window needs on every platform.
    pub fn window_options() -> WindowOptions {
        KitTitleBar::window_options()
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    pub fn menu_bar(mut self, menu_bar: &Entity<MenuBar>) -> Self {
        self.menu_bar = Some(menu_bar.clone());
        self
    }
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
    /// Before the window controls, such as a search field or an account button.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let (left, right) = kit_insets(window);
        // Painted first, under the menus; it takes no clicks, so it drags.
        // Its box reaches out over Kit's padding and the window controls, so
        // the title centres on the whole bar.
        let title = self.title.map(|title| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(-left)
                .right(-right)
                .flex()
                .items_center()
                .justify_center()
                .child(text::label(title).muted())
        });
        KitTitleBar::new().child(
            text::row()
                .relative()
                .size_full()
                .gap(px(theme::metrics().s8))
                .pr(px(theme::metrics().s8))
                .children(title)
                .children(
                    self.glyph
                        .map(|path| icon_at(path, theme::metrics().icon).text_color(p.accent)),
                )
                .children(self.menu_bar)
                .child(text::spacer())
                .children(self.trailing),
        )
    }
}

/// Kit's leading padding on macOS, the room for the traffic lights.
const KIT_TRAFFIC_LIGHTS: f32 = 80.;

/// The widths Kit's title bar takes beside our content: its leading padding
/// and its window controls. Kit exports only the controls' size; its other
/// paddings are the unscaled `s12` step, so they come from the default
/// metrics rather than the scaled ones.
fn kit_insets(window: &Window) -> (Pixels, Pixels) {
    let pad = theme::Metrics::DEFAULT.s12;
    let fullscreen = if window.is_fullscreen() { pad } else { 0. };
    if cfg!(target_os = "macos") {
        return (px(KIT_TRAFFIC_LIGHTS + fullscreen), px(0.));
    }
    let drawn = cfg!(target_os = "windows")
        || cfg!(target_os = "linux")
            && matches!(window.window_decorations(), Decorations::Client { .. });
    let controls = window.window_controls();
    let count = if drawn {
        1 + usize::from(controls.minimize) + usize::from(controls.maximize)
    } else {
        0
    };
    (px(pad + fullscreen), TITLE_BAR_HEIGHT * count as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Command, Commands, RunCommand, command_scope};
    use crate::menu::MenuItem;
    use gpui_kit::{AppContext, Global, TestAppContext};

    struct Host {
        bar: Entity<MenuBar>,
        view: FocusHandle,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            command_scope(div().id("root"))
                .child(self.bar.clone())
                .child(div().id("view").track_focus(&self.view).on_action(
                    |action: &RunCommand, _, cx| {
                        cx.default_global::<Ran>().0.push(action.id.clone())
                    },
                ))
        }
    }

    #[derive(Default)]
    struct Ran(Vec<SharedString>);
    impl Global for Ran {}

    #[gpui_kit::test]
    fn the_bar_steps_closes_and_sends_commands_to_the_focused_view(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let (host, window) = cx.add_window_view(|window, cx| {
            let item = |window: &mut Window, cx: &mut App| {
                Menu::new()
                    .item(MenuItem::new("Cut").disabled(true))
                    .item(MenuItem::command("edit.copy", window, cx))
            };
            Host {
                bar: cx.new(|cx| {
                    MenuBar::new(window, cx)
                        .menu("Edit", item)
                        .menu("View", item)
                }),
                view: cx.focus_handle(),
            }
        });
        let copy = Command::new("edit.copy", "Copy").on_run(|_, _| {});
        let _commands = window.update(|window, cx| Commands::register_in(window, [copy], cx));
        window.update(|window, cx| host.read(cx).view.clone().focus(window, cx));
        // (keys, open, lit, focus on the bar, else on the view)
        for (keys, open, lit, on_bar) in [
            ("f10", None, Some(0), true),
            ("right", None, Some(1), true),
            ("down", Some(1), Some(1), false),
            ("right", Some(0), Some(0), false),
            ("escape", None, Some(0), true),
            ("escape", None, None, false),
            ("f10 down", Some(0), Some(0), false),
            ("enter", None, None, false),
            ("f10 right enter", Some(1), Some(1), false),
            ("right", Some(0), Some(0), false),
            ("enter", None, None, false),
        ] {
            window.simulate_keystrokes(keys);
            window.run_until_parked();
            window.update(|window, cx| {
                let host = host.read(cx);
                let bar = host.bar.read(cx);
                let got = (bar.open, bar.highlighted, bar.focus.is_focused(window));
                assert_eq!(got, (open, lit, on_bar), "{keys}");
                if open.is_none() {
                    assert_eq!(host.view.is_focused(window), !on_bar, "{keys}");
                }
            });
        }
        let ran = window.update(|_, cx| cx.default_global::<Ran>().0.clone());
        assert_eq!(ran, ["edit.copy", "edit.copy"]);

        window.update(|_, cx| cx.set_global(crate::desktop::NativeMenus));
        window.simulate_keystrokes("f10");
        let on_bar =
            window.update(|window, cx| host.read(cx).bar.read(cx).focus.is_focused(window));
        assert!(!on_bar, "F10 leaves an undrawn bar alone");
    }
}
