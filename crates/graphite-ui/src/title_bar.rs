//! Application chrome: a menu bar of [`Menu`]s, and the client-drawn
//! [`TitleBar`] in [`bar`]. Kit's `AppMenuBar` reads the platform's action
//! menus, so the bar follows its key context, role and hover switching over
//! our `Menu`.
mod app_menu;
mod bar;
mod command_box;
#[cfg(test)]
mod host;
mod key_tips;
mod quick_access;
pub use app_menu::AppMenuButton;
pub use bar::{Fold, TitleBar, ask_before_close};
pub use command_box::CommandBox;
pub use key_tips::KeyTips;
pub(crate) use key_tips::{KeyTip, Place, TipMap, badge, tip_for, tip_room};
pub use quick_access::QuickAccess;

/// The side of the square buttons the bar holds, in logical pixels.
pub(crate) const BAR_SQUARE: f32 = 28.;

use super::commands::{FocusMenuBar, Rank, alt_away, on_window_action, on_window_action_at};
use super::menu::{Build, Menu, MenuPopup};
use super::text;
use crate::TEXT_INPUT;
use crate::theme::{self, palette};
use gpui_kit::base::actions::{Cancel, Confirm, SelectDown, SelectLeft, SelectRight};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, App, Context, DismissEvent, Entity, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred,
    div, px,
};
use std::rc::Rc;

const CONTEXT: &str = "GraphiteMenuBar";

pub(crate) fn init(cx: &mut App) {
    cx.on_window_closed(|cx, id| bar::forget_close(id, cx))
        .detach();
    let not_typing = format!("{CONTEXT} && !{TEXT_INPUT}");
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
        KeyBinding::new("left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("space", Confirm { secondary: false }, Some(&not_typing)),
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
    popup: Option<Entity<MenuPopup>>,
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    /// Where the open menus send their commands: what had focus when the
    /// first of them opened.
    context: Option<FocusHandle>,
    escaping: bool,
    /// Set by a keyboard open; the menu's first item is lit once it is drawn.
    select_first: bool,
    dismiss: Option<Subscription>,
    _subscriptions: [Subscription; 4],
}

impl MenuBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let bar = cx.weak_entity();
        // One bar per window answers F10 and Alt: before key tips while in
        // use, to close, and after them otherwise.
        let in_use = bar.clone();
        let close =
            on_window_action_at::<FocusMenuBar>(Rank::InUse, window, cx, move |window, cx| {
                in_use
                    .update(cx, |bar, cx| {
                        let used = bar.open.is_some() || bar.highlighted.is_some();
                        if used {
                            bar.close(window, cx);
                        }
                        used
                    })
                    .unwrap_or(false)
            });
        let keys = on_window_action::<FocusMenuBar>(window, cx, move |window, cx| {
            bar.update(cx, |bar, cx| bar.activate(window, cx))
                .unwrap_or(false)
        });
        let away = cx.observe_window_activation(window, |_, window, cx| alt_away(window, cx));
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
            _subscriptions: [close, keys, blur, away],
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
        let popup = MenuPopup::build(build(window, cx), self.context.clone(), window, cx);
        if popup.read(cx).is_empty() {
            return;
        }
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
        if !popup.read(cx).searching() {
            popup.focus_handle(cx).focus(window, cx);
        }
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
                    .occlude()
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
