//! The application-menu button of a title bar: the app's mark opens one menu
//! built from the command registry. Alt+F opens it from anywhere in a
//! [`command_scope`](crate::command_scope); on macOS the system menu bar takes
//! its place.
use crate::button::{Join, Variant, control, tooltip};
use crate::commands::{OpenAppMenu, on_window_action};
use crate::desktop::{install, native_menus_installed};
use crate::icons::icon_at;
use crate::menu::{Build, Menu, MenuPopup};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::component::IconNamed;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, App, Context, DismissEvent, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Window, anchored, deferred, div, px,
};
use std::rc::Rc;

use super::BAR_SQUARE as SQUARE;

/// An icon button that opens a [`Menu`] under itself. Make it with
/// [`AppMenuButton::new`], give it its menu with [`AppMenuButton::menu`] and
/// put the entity in a [`TitleBar`](crate::TitleBar) slot.
pub struct AppMenuButton {
    glyph: SharedString,
    build: Option<Build>,
    popup: Option<Entity<MenuPopup>>,
    dismiss: Option<Subscription>,
    pub(super) key_tip: Option<super::KeyTip>,
    _keys: Subscription,
}

impl AppMenuButton {
    /// The element id of the button, for key tips and tests.
    pub const ID: &'static str = "app-menu";

    pub fn new(glyph: impl IconNamed, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let me = cx.weak_entity();
        let keys = on_window_action::<OpenAppMenu>(window, cx, move |window, cx| {
            me.update(cx, |button, cx| button.open(window, cx))
                .unwrap_or(false)
        });
        Self {
            glyph: glyph.path(),
            build: None,
            popup: None,
            dismiss: None,
            key_tip: None,
            _keys: keys,
        }
    }

    /// The menu, built each time it opens; use [`Menu::command`] for rows that
    /// come from the command registry.
    pub fn menu(mut self, build: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.build = Some(Rc::new(build));
        self
    }

    pub fn is_open(&self) -> bool {
        self.popup.is_some()
    }

    /// Opens the menu, closing it if it is open; false when there is nothing
    /// to open: no menu, or the system menu bar has taken its place.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(build) = self.build.clone().filter(|_| !native_menus_installed(cx)) else {
            return false;
        };
        if self.popup.take().is_some() {
            self.dismiss = None;
            cx.notify();
            return true;
        }
        let popup = MenuPopup::build(build(window, cx), window.focused(cx), window, cx);
        if popup.read(cx).is_empty() {
            return false;
        }
        self.dismiss =
            Some(
                cx.subscribe_in(&popup, window, |button, _, _: &DismissEvent, _, cx| {
                    button.popup = None;
                    button.dismiss = None;
                    cx.notify();
                }),
            );
        popup.focus_handle(cx).focus(window, cx);
        self.popup = Some(popup);
        cx.notify();
        true
    }

    /// On macOS, makes the menu the system menu bar under `title` and hides
    /// the button; returns whether it did. Call it again after the commands
    /// change what the rows show.
    pub fn use_native_menu(
        button: &Entity<Self>,
        title: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(build) = button.read(cx).build.clone() else {
            return false;
        };
        let set = install(vec![(title.into(), build)], window, cx);
        button.update(cx, |_, cx| cx.notify());
        set
    }
}

impl Render for AppMenuButton {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if native_menus_installed(cx) {
            return div().into_any_element();
        }
        let p = palette();
        let label = Text::AppMenu.get();
        let ink = if window.is_window_active() {
            p.accent
        } else {
            p.muted
        };
        let button = control(
            Self::ID.into(),
            Variant::Ghost,
            true,
            self.is_open(),
            false,
            Join::None,
        )
        .size(px(SQUARE))
        .accessibility_label(label.clone())
        .text_color(ink)
        .child(icon_at(self.glyph.clone(), theme::metrics().icon))
        .on_click(cx.listener(|button, _, window, cx| {
            button.open(window, cx);
        }));
        let tip = self.key_tip.as_ref();
        div()
            .occlude()
            .flex_none()
            .relative()
            .child(tooltip(button, Some(label)))
            .children(tip.map(|tip| super::badge(tip, super::Place::Below, cx)))
            .when_some(self.popup.clone(), |this, popup| {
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

#[cfg(test)]
mod tests {
    use super::super::host::{self, COMMANDS};
    use super::*;
    use crate::{Glyph, MenuItem};
    use gpui_kit::{AppContext, TestAppContext};

    fn sample(
        cx: &mut TestAppContext,
    ) -> (
        crate::testing::TestWindow<host::Bar>,
        std::rc::Rc<std::cell::Cell<usize>>,
        Entity<AppMenuButton>,
    ) {
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let made = slot.clone();
        let item: host::Item = Box::new(move |window, cx| {
            let button = made
                .borrow_mut()
                .get_or_insert_with(|| {
                    cx.new(|cx| {
                        AppMenuButton::new(Glyph::Layers, window, cx).menu(|window, cx| {
                            let menu = COMMANDS
                                .iter()
                                .take(2)
                                .fold(Menu::new(), |menu, (id, ..)| menu.command(id, window, cx))
                                .separator()
                                .submenu(
                                    MenuItem::new("More"),
                                    Menu::new().command("edit.redo", window, cx),
                                );
                            menu.command("edit.undo", window, cx)
                                .command("app.exit", window, cx)
                        })
                    })
                })
                .clone();
            button.into_any_element()
        });
        let (mut window, underlay) = host::open(cx, vec![item]);
        let button = slot.borrow().clone().expect("built by the first frame");
        window.draw();
        (window, underlay, button)
    }

    /// Every way in opens the menu and Escape closes it; the button takes its
    /// own clicks and leaves bare bar to the window; a row picked closes it.
    #[gpui_kit::test]
    fn the_menu_opens_from_click_key_and_alt_f_and_closes(cx: &mut TestAppContext) {
        let (mut window, underlay, button) = sample(cx);
        assert_eq!(
            host::leaks(&mut window, &underlay, AppMenuButton::ID),
            [0, 1]
        );
        window.press("escape");
        for (open, closes) in [
            ("click", "escape"),
            ("alt-f", "escape"),
            ("tab", "down enter"),
        ] {
            match open {
                "click" => window.click(AppMenuButton::ID),
                "alt-f" => window.press("alt-f"),
                _ => {
                    window.press("tab");
                    window.activate();
                }
            }
            window.settle();
            assert!(window.update(|_, cx| button.read(cx).is_open()), "{open}");
            window.press(closes);
            window.settle();
            assert!(
                window.update(|_, cx| !button.read(cx).is_open()),
                "{open} closes"
            );
        }
    }

    /// The rows are the registry's commands, with their state, and a command
    /// the registry lacks shows disabled under its id.
    #[gpui_kit::test]
    fn menu_rows_come_from_the_registry(cx: &mut TestAppContext) {
        let (mut window, _, button) = sample(cx);
        let rows = window.update(|window, cx| {
            let build = button.read(cx).build.clone().expect("a menu");
            build(window, cx)
                .command("missing", window, cx)
                .rows()
                .into_iter()
                .map(|(label, off)| (label.to_string(), off))
                .collect::<Vec<_>>()
        });
        let expected: Vec<(String, bool)> = [
            ("New window", false),
            ("Save", false),
            ("More", false),
            ("Undo", true),
            ("Exit", false),
            ("missing", true),
        ]
        .map(|(label, off)| (label.to_string(), off))
        .into();
        assert_eq!(rows, expected);
    }
}
