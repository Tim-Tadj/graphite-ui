//! A full-window page under the title bar: a left navigation rail with a
//! Back item on top, items and separators, a footer group pinned at the
//! bottom, and the caller's page beside it. Escape and Back close it and
//! return focus to whatever had it when it opened.
use crate::icons::icon_at;
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
use crate::{Glyph, icon};
use gpui_kit::component::{IconNamed, WindowExt};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use std::rc::Rc;

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// One destination in a [`Backstage`] navigation rail.
#[derive(Clone)]
pub struct BackstageItem {
    id: SharedString,
    label: SharedString,
    glyph: Option<SharedString>,
    enabled: bool,
}

impl BackstageItem {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            glyph: None,
            enabled: true,
        }
    }
    pub fn glyph(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

enum Entry {
    Item(BackstageItem),
    Separator,
}

/// What a [`Backstage`] keeps between renders: the selection, whether it is
/// open, and the focus to return to on closing.
pub struct BackstageState {
    focus: FocusHandle,
    restore: Option<FocusHandle>,
    selected: Option<SharedString>,
    open: bool,
    on_close: Option<Close>,
    _escape: Subscription,
}

impl Focusable for BackstageState {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl BackstageState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let own = window.window_handle();
        let me = cx.weak_entity();
        let escape = cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key != "escape"
                || window.window_handle() != own
                || window.has_active_dialog(cx)
                || window.has_active_sheet(cx)
            {
                return;
            }
            let closed = me.update(cx, |state, cx| state.close(window, cx));
            if matches!(closed, Ok(true)) {
                cx.stop_propagation();
            }
        });
        Self {
            focus: cx.focus_handle(),
            restore: None,
            selected: None,
            open: false,
            on_close: None,
            _escape: escape,
        }
    }

    /// Opens: remembers what holds focus now and gives focus to the
    /// navigation. Opening an open backstage only refocuses the navigation.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.restore = window.focused(cx);
            self.open = true;
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Closes: focus goes back to what held it at [`Self::open`], then the
    /// registered `on_close` runs. `false` when it was not open.
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.open {
            return false;
        }
        self.open = false;
        if let Some(back) = self.restore.take() {
            back.focus(window, cx);
        }
        if let Some(on_close) = &self.on_close {
            on_close(window, cx);
        }
        cx.notify();
        true
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The selected item's id; the first enabled item once the backstage
    /// has rendered with its items.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Selects the item with this id, as a click on it would.
    pub fn select(&mut self, id: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.selected = Some(id.into());
        cx.notify();
    }
}

pub fn backstage_state(window: &mut Window, cx: &mut App) -> Entity<BackstageState> {
    cx.new(|cx| BackstageState::new(window, cx))
}

/// The backstage surface: navigation data from the caller, the caller's
/// page as its children.
#[derive(IntoElement)]
pub struct Backstage {
    id: ElementId,
    state: Entity<BackstageState>,
    entries: Vec<Entry>,
    footer: Vec<BackstageItem>,
    on_close: Option<Close>,
    page: Vec<AnyElement>,
}

impl Backstage {
    pub fn new(id: impl Into<ElementId>, state: &Entity<BackstageState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            entries: Vec::new(),
            footer: Vec::new(),
            on_close: None,
            page: Vec::new(),
        }
    }
    pub fn item(mut self, item: BackstageItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }
    pub fn items(mut self, items: impl IntoIterator<Item = BackstageItem>) -> Self {
        self.entries.extend(items.into_iter().map(Entry::Item));
        self
    }
    /// A hairline between the items around it.
    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }
    pub fn footer_item(mut self, item: BackstageItem) -> Self {
        self.footer.push(item);
        self
    }
    /// Runs when the backstage closes by any path, after focus is restored.
    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

impl ParentElement for Backstage {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.page.extend(elements);
    }
}

fn nav_row(
    id: ElementId,
    item: &BackstageItem,
    selected: bool,
    state: Entity<BackstageState>,
) -> AnyElement {
    let (m, p) = (theme::metrics(), palette());
    let row = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(m.s8))
        .h(px(m.row))
        .mx(px(m.s4))
        .px(px(m.s12))
        .rounded(px(m.radius))
        .when(item.enabled, |this| {
            this.role(Role::Button).aria_label(item.label.clone())
        })
        .when(selected, |this| this.bg(p.hover))
        .when(item.enabled && !selected, |this| {
            this.hover(|style| style.bg(p.hover))
        })
        .when(!item.enabled, |this| this.opacity(p.alpha.disabled));
    let row = match item.enabled {
        true => {
            let (state, id) = (state, item.id.clone());
            row.on_click(move |_, _window, cx| {
                state.update(cx, |state, cx| state.select(id.clone(), cx));
            })
        }
        false => row,
    };
    row.children(
        item.glyph
            .as_ref()
            .map(|glyph| icon_at(glyph.clone(), m.icon)),
    )
    .child(text::body(item.label.clone()))
    .into_any_element()
}

impl RenderOnce for Backstage {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (m, p) = (theme::metrics(), palette());
        let mut nav_items: Vec<BackstageItem> = self
            .entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) => Some(item.clone()),
                Entry::Separator => None,
            })
            .collect();
        nav_items.extend(self.footer.iter().cloned());
        let selected = self.state.update(cx, |state, cx| {
            state.on_close = self.on_close.clone();
            let valid = state
                .selected
                .as_ref()
                .is_some_and(|id| nav_items.iter().any(|item| &item.id == id && item.enabled));
            if !valid {
                let next = nav_items
                    .iter()
                    .find(|item| item.enabled)
                    .map(|item| item.id.clone());
                if next != state.selected {
                    state.selected = next;
                    cx.notify();
                }
            }
            state.selected.clone()
        });
        let (keys_state, keys_items) = (self.state.clone(), nav_items.clone());
        let nav_focus = self.state.read(cx).focus.clone();
        let keys = move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            let key = event.keystroke.key.as_str();
            if !matches!(key, "up" | "down" | "home" | "end") || !nav_focus.is_focused(window) {
                return;
            }
            let enabled: Vec<usize> = keys_items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.enabled)
                .map(|(at, _)| at)
                .collect();
            if enabled.is_empty() {
                return;
            }
            keys_state.update(cx, |state, cx| {
                let current = state
                    .selected
                    .as_ref()
                    .and_then(|id| keys_items.iter().position(|item| &item.id == id));
                let next = match key {
                    "home" => enabled[0],
                    "end" => *enabled.last().unwrap(),
                    "down" => enabled
                        .iter()
                        .copied()
                        .find(|&at| Some(at) > current)
                        .unwrap_or(*enabled.last().unwrap()),
                    _ => enabled
                        .iter()
                        .rev()
                        .copied()
                        .find(|&at| Some(at) < current)
                        .unwrap_or(enabled[0]),
                };
                state.selected = Some(keys_items[next].id.clone());
                cx.notify();
            });
            cx.stop_propagation();
        };
        let back_state = self.state.clone();
        let back = div()
            .id((self.id.clone(), SharedString::from("back")))
            .flex()
            .items_center()
            .gap(px(m.s8))
            .h(px(m.row))
            .mx(px(m.s4))
            .px(px(m.s12))
            .rounded(px(m.radius))
            .role(Role::Button)
            .aria_label(Text::Back.get())
            .on_click(move |_, window, cx| {
                back_state.update(cx, |state, cx| {
                    state.close(window, cx);
                });
            })
            .child(icon(Glyph::Back, m.icon))
            .child(text::body(Text::Back.get()).font_weight(FontWeight::SEMIBOLD));
        let mut nav: Vec<AnyElement> = vec![back.into_any_element()];
        for (at, entry) in self.entries.iter().enumerate() {
            match entry {
                Entry::Item(item) => nav.push(nav_row(
                    (self.id.clone(), SharedString::from(format!("item-{at}"))).into(),
                    item,
                    selected.as_ref() == Some(&item.id),
                    self.state.clone(),
                )),
                Entry::Separator => {
                    nav.push(div().px(px(m.s4)).child(text::divider()).into_any_element())
                }
            }
        }
        nav.push(text::spacer().into_any_element());
        if !self.footer.is_empty() {
            nav.push(div().px(px(m.s4)).child(text::divider()).into_any_element());
            for item in &self.footer {
                nav.push(nav_row(
                    (
                        self.id.clone(),
                        SharedString::from(format!("footer-{}", item.id)),
                    )
                        .into(),
                    item,
                    selected.as_ref() == Some(&item.id),
                    self.state.clone(),
                ));
            }
        }
        div()
            .id(self.id.clone())
            .bg(p.background)
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .track_focus(&self.state.read(cx).focus)
            .on_key_down(keys)
            .child(
                text::row()
                    .flex_1()
                    .min_h_0()
                    .child(
                        text::column()
                            .flex_none()
                            .w(px(m.sidebar))
                            .h_full()
                            .py(px(m.s8))
                            .gap(px(m.s2))
                            .bg(p.surface)
                            .border_r_1()
                            .border_color(p.border)
                            .children(nav),
                    )
                    .child(
                        text::column()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .bg(p.background)
                            .children(self.page),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::base::Root;
    use gpui_kit::{Modifiers, Render, TestAppContext, VisualTestContext, point};

    struct Host {
        current: FocusHandle,
        other: FocusHandle,
        page: FocusHandle,
        state: Entity<BackstageState>,
        open: bool,
        disabled_only: bool,
        page_keys: Vec<String>,
        state_notifies: usize,
        closes: usize,
    }

    impl Host {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let state = backstage_state(window, cx);
            cx.observe(&state, |host, _, cx| {
                host.state_notifies += 1;
                cx.notify();
            })
            .detach();
            Self {
                current: cx.focus_handle(),
                other: cx.focus_handle(),
                page: cx.focus_handle(),
                state,
                open: false,
                disabled_only: false,
                page_keys: Vec::new(),
                state_notifies: 0,
                closes: 0,
            }
        }

        fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            self.open = true;
            let state = self.state.clone();
            state.update(cx, |state, cx| state.open(window, cx));
            cx.notify();
        }
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if !self.open {
                return div()
                    .size_full()
                    .track_focus(&self.current)
                    .child(text::body("closed"))
                    .into_any_element();
            }
            let host = cx.weak_entity();
            let page_host = host.clone();
            let off = self.disabled_only;
            let item =
                |id: &str, enabled: bool| BackstageItem::new(id, id).enabled(enabled && !off);
            Backstage::new("backstage-test", &self.state)
                .item(item("new", true))
                .item(item("open", false))
                .item(item("save", true))
                .separator()
                .item(item("help", true))
                .footer_item(item("settings", true))
                .footer_item(item("exit", true))
                .on_close(move |window, cx| {
                    host.update(cx, |host, cx| {
                        host.open = false;
                        host.closes += 1;
                        cx.notify();
                    })
                    .ok();
                    let _ = window;
                })
                .child(
                    div()
                        .track_focus(&self.page)
                        .on_key_down(move |event, _window, cx| {
                            let key = event.keystroke.key.clone();
                            page_host
                                .update(cx, |host, _| host.page_keys.push(key))
                                .ok();
                        })
                        .child(text::body(format!(
                            "page {}",
                            self.state.read(cx).selected().unwrap_or("-")
                        ))),
                )
                .into_any_element()
        }
    }

    fn show(cx: &mut TestAppContext) -> (Entity<Host>, VisualTestContext) {
        cx.update(crate::init);
        let made = Rc::new(std::cell::RefCell::new(None));
        let put = made.clone();
        let window = cx.add_window(move |window, cx| {
            let host = cx.new(|cx| Host::new(window, cx));
            *put.borrow_mut() = Some(host.clone());
            Root::new(host, window, cx)
        });
        let host = made.borrow().clone().expect("the window was built");
        (host, VisualTestContext::from_window(window.into(), cx))
    }

    fn open_at<'a>(
        cx: &'a mut VisualTestContext,
        host: &Entity<Host>,
        at: &FocusHandle,
    ) -> &'a mut VisualTestContext {
        cx.update(|window, cx| {
            at.focus(window, cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            host.update(cx, |host, cx| host.show(window, cx));
        });
        cx.run_until_parked();
        cx
    }

    #[gpui_kit::test]
    fn arrows_move_the_selection_skipping_disabled(cx: &mut TestAppContext) {
        let (host, mut cx) = show(cx);
        let state = host.read_with(&cx, |host, _| host.state.clone());
        let current = host.read_with(&cx, |host, _| host.current.clone());
        open_at(&mut cx, &host, &current);
        let selected = |cx: &VisualTestContext| {
            state.read_with(cx, |state, _| state.selected().map(str::to_owned))
        };
        assert_eq!(
            selected(&cx).as_deref(),
            Some("new"),
            "opens on the first item"
        );
        for (key, want) in [
            ("down", "save"),
            ("down", "help"),
            ("down", "settings"),
            ("down", "exit"),
            ("down", "exit"),
            ("up", "settings"),
            ("home", "new"),
            ("up", "new"),
            ("end", "exit"),
        ] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            assert_eq!(selected(&cx).as_deref(), Some(want), "after {key}");
        }
        for (y, want) in [(52., "new"), (82., "new"), (112., "save")] {
            cx.simulate_click(point(px(100.), px(y)), Modifiers::default());
            cx.run_until_parked();
            assert_eq!(selected(&cx).as_deref(), Some(want), "click at {y}");
        }
    }

    #[gpui_kit::test]
    fn a_caller_can_select_an_item(cx: &mut TestAppContext) {
        let (host, mut cx) = show(cx);
        let state = host.read_with(&cx, |host, _| host.state.clone());
        let current = host.read_with(&cx, |host, _| host.current.clone());
        open_at(&mut cx, &host, &current);
        state.update(&mut cx, |state, cx| state.select("help", cx));
        cx.run_until_parked();
        assert_eq!(
            state
                .read_with(&cx, |state, _| state.selected().map(str::to_owned))
                .as_deref(),
            Some("help"),
            "the caller's selection shows"
        );
    }

    #[gpui_kit::test]
    fn escape_and_back_close_and_return_focus(cx: &mut TestAppContext) {
        let (host, mut cx) = show(cx);
        let (state, current, page) = host.read_with(&cx, |host, _| {
            (host.state.clone(), host.current.clone(), host.page.clone())
        });
        for case in ["escape from nav", "escape from page", "back click"] {
            open_at(&mut cx, &host, &current);
            let nav_focused =
                cx.update(|window, cx| state.read(cx).focus_handle(cx).is_focused(window));
            assert!(nav_focused, "{case}: open focuses the nav");
            match case {
                "escape from page" => {
                    cx.update(|window, cx| page.focus(window, cx));
                    cx.run_until_parked();
                    cx.simulate_keystrokes("escape");
                }
                "back click" => {
                    cx.simulate_click(point(px(100.), px(22.)), Modifiers::default());
                }
                _ => cx.simulate_keystrokes("escape"),
            }
            cx.run_until_parked();
            let shown = host.read_with(&cx, |host, _| host.open);
            assert!(!shown, "{case}: host hides the backstage");
            cx.update(|window, cx| {
                assert!(!state.read(cx).is_open(), "{case}: closed");
                assert!(current.is_focused(window), "{case}: focus restored");
            });
        }
    }

    #[gpui_kit::test]
    fn reopening_returns_focus_to_the_new_holder(cx: &mut TestAppContext) {
        let (host, mut cx) = show(cx);
        let (state, first, other) = host.read_with(&cx, |host, _| {
            (host.state.clone(), host.current.clone(), host.other.clone())
        });
        open_at(&mut cx, &host, &first);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        host.update(&mut cx, |host, _| host.current = host.other.clone());
        cx.run_until_parked();
        open_at(&mut cx, &host, &other);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(!state.read(cx).is_open(), "closed again");
            assert!(
                other.is_focused(window),
                "focus returns to the second holder"
            );
            assert!(!first.is_focused(window), "not to the first");
        });
    }

    #[gpui_kit::test]
    fn arrows_stay_with_the_page_when_the_page_holds_focus(cx: &mut TestAppContext) {
        let (host, mut cx) = show(cx);
        let (state, current, page) = host.read_with(&cx, |host, _| {
            (host.state.clone(), host.current.clone(), host.page.clone())
        });
        open_at(&mut cx, &host, &current);
        cx.update(|window, cx| page.focus(window, cx));
        cx.run_until_parked();
        for key in ["down", "up", "home", "end"] {
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
        }
        let selected = state.read_with(&cx, |state, _| state.selected().map(str::to_owned));
        assert_eq!(
            selected.as_deref(),
            Some("new"),
            "page arrows keep selection"
        );
        let seen = host.read_with(&cx, |host, _| host.page_keys.clone());
        assert_eq!(seen, ["down", "up", "home", "end"], "page sees its arrows");
        cx.update(|window, _| assert!(page.is_focused(window), "page keeps focus"));
    }

    #[gpui_kit::test]
    fn staying_unselected_does_not_notify(cx: &mut TestAppContext) {
        let (host, mut cx) = show(cx);
        let state = host.read_with(&cx, |host, _| host.state.clone());
        let current = host.read_with(&cx, |host, _| host.current.clone());
        host.update(&mut cx, |host, _| host.disabled_only = true);
        cx.run_until_parked();
        open_at(&mut cx, &host, &current);
        let selected = state.read_with(&cx, |state, _| state.selected().map(str::to_owned));
        assert_eq!(selected, None, "no enabled item, no selection");
        let notifies = host.read_with(&cx, |host, _| host.state_notifies);
        assert_eq!(
            notifies, 1,
            "only opening notifies; rendering an unchanged empty selection does not"
        );
    }

    #[gpui_kit::test]
    fn closing_a_closed_backstage_changes_nothing(cx: &mut TestAppContext) {
        let (host, mut cx) = show(cx);
        let (state, current, other) = host.read_with(&cx, |host, _| {
            (host.state.clone(), host.current.clone(), host.other.clone())
        });
        open_at(&mut cx, &host, &current);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(host.read_with(&cx, |host, _| host.closes), 1, "closed once");
        host.update(&mut cx, |host, _| host.current = host.other.clone());
        cx.run_until_parked();
        cx.update(|window, cx| other.focus(window, cx));
        cx.run_until_parked();
        let closed = cx.update(|window, cx| state.update(cx, |state, cx| state.close(window, cx)));
        assert!(!closed, "second close reports false");
        cx.run_until_parked();
        assert_eq!(
            host.read_with(&cx, |host, _| host.closes),
            1,
            "on_close not refired"
        );
        cx.update(|window, cx| {
            assert!(!state.read(cx).is_open(), "still closed");
            assert!(other.is_focused(window), "focus not restored again");
            assert!(!current.is_focused(window), "not back to the first holder");
        });
    }

    #[gpui_kit::test]
    fn escape_over_a_dialog_closes_the_dialog_not_the_backstage(cx: &mut TestAppContext) {
        use crate::theme::Tone;
        use std::cell::RefCell;
        use std::time::Duration;
        let (host, mut cx) = show(cx);
        let (state, current) =
            host.read_with(&cx, |host, _| (host.state.clone(), host.current.clone()));
        open_at(&mut cx, &host, &current);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        cx.update(|window, cx| {
            crate::overlay::confirm("Title", "Message")
                .tone(Tone::Neutral)
                .on_result(move |result, _, _| log.borrow_mut().push(result.confirmed))
                .open(window, cx);
            assert!(window.has_active_dialog(cx), "dialog is open");
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(*seen.borrow(), [false], "escape cancels the dialog");
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx), "dialog closed");
            assert!(state.read(cx).is_open(), "backstage stays open");
        });
        assert!(
            host.read_with(&cx, |host, _| host.open),
            "host keeps showing it"
        );
    }
}
