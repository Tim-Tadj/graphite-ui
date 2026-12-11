//! The popup a [`Menu`] opens in. Kit's popup menu keeps its scroll handle to
//! itself, so this one is drawn here, with Kit's look, keys, submenus and
//! dismissal, around the library's scroll frame.
use super::{Entry, Menu, MenuItem};
use crate::icons::icon_at;
use crate::scroll::{self, Handle, ScrollbarStyle};
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::base::actions::{
    Cancel, Confirm, SelectDown, SelectFirst, SelectLast, SelectLeft, SelectRight, SelectUp,
};
use gpui_kit::base::{ElementExt, POPUP_PRIORITY};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, ThemeStyled};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Axis, Bounds, ClickEvent, Context, DismissEvent, Edges, Entity,
    EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Render, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, accesskit::Toggled, anchored, deferred,
    div, px, rems,
};

const CONTEXT: &str = "GraphiteMenu";

// Kit's popup menu measures, so a menu looks as it did on Kit's popup.
const ITEM_HEIGHT: Pixels = px(26.);
const MAX_WIDTH: Pixels = px(500.);
const EDGE: Pixels = px(4.);
/// A submenu overlaps its parent by this much on the right, twice it on the left.
const OVERLAP: Pixels = px(8.);

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectUp, Some(CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(CONTEXT)),
        KeyBinding::new("left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("home", SelectFirst, Some(CONTEXT)),
        KeyBinding::new("end", SelectLast, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
    ]);
}

enum Row {
    Item(MenuItem),
    Separator,
    Label(SharedString),
    Submenu(MenuItem, Entity<MenuPopup>),
}

impl Row {
    fn enabled(&self) -> bool {
        matches!(self, Row::Item(item) | Row::Submenu(item, _) if !item.disabled)
    }
}

/// An open [`Menu`]: emits [`DismissEvent`] when it closes, after handing
/// focus back.
pub(crate) struct MenuPopup {
    focus: FocusHandle,
    rows: Vec<Row>,
    highlighted: Option<usize>,
    scroll: ScrollHandle,
    scrollbar: ScrollbarStyle,
    max_height: Option<f32>,
    parent: Option<WeakEntity<Self>>,
    restore: Option<FocusHandle>,
    bounds: Bounds<Pixels>,
    /// The corner submenus hang from and their offset from this menu.
    submenu_at: (gpui_kit::Anchor, Pixels),
    /// Each level paints over the one that opened it.
    priority: usize,
    /// Drawn once laid out, so a gutter that only an overflow needs is
    /// measured before the menu is seen.
    shown: bool,
}

impl EventEmitter<DismissEvent> for MenuPopup {}

impl Focusable for MenuPopup {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MenuPopup {
    /// Closing hands focus to `restore`, or else to what has it now.
    pub(crate) fn build(
        menu: Menu,
        restore: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let restore = restore.or_else(|| window.focused(cx));
        cx.new(|cx| Self::new(menu, restore, None, POPUP_PRIORITY, cx))
    }

    fn new(
        menu: Menu,
        restore: Option<FocusHandle>,
        parent: Option<WeakEntity<Self>>,
        priority: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let mut rows: Vec<Row> = Vec::new();
        for entry in menu.entries {
            rows.push(match entry {
                Entry::Separator if matches!(rows.last(), None | Some(Row::Separator)) => continue,
                Entry::Separator => Row::Separator,
                Entry::Item(item) => Row::Item(item),
                Entry::Label(label) => Row::Label(label),
                Entry::Submenu(head, mut sub) => {
                    if sub.scrollbar == ScrollbarStyle::default() {
                        sub.scrollbar = menu.scrollbar;
                    }
                    let (restore, this) = (restore.clone(), Some(this.clone()));
                    let sub = cx.new(|cx| Self::new(sub, restore, this, priority + 1, cx));
                    Row::Submenu(head, sub)
                }
            });
        }
        if matches!(rows.last(), Some(Row::Separator)) {
            rows.pop();
        }
        Self {
            focus: cx.focus_handle(),
            rows,
            highlighted: None,
            scroll: ScrollHandle::new(),
            scrollbar: menu.scrollbar,
            max_height: menu.max_height,
            parent,
            restore,
            bounds: Bounds::default(),
            submenu_at: (gpui_kit::Anchor::TopLeft, px(0.)),
            priority,
            shown: false,
        }
    }

    /// A menu with no entries, which openers leave closed.
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    fn enabled(&self) -> Vec<usize> {
        let rows = self.rows.iter().enumerate();
        rows.filter(|(_, row)| row.enabled())
            .map(|(at, _)| at)
            .collect()
    }

    /// Lights row `at` from the keyboard and scrolls it into view.
    fn highlight(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        if let Some(row) = at
            && self.highlighted != at
        {
            self.highlighted = at;
            self.scroll.scroll_to_item(row);
            cx.notify();
        }
    }

    /// The next enabled row down or up, wrapping round.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let enabled = self.enabled();
        let next = match (down, self.highlighted) {
            (true, at) => enabled.iter().find(|row| at.is_none_or(|at| **row > at)),
            (false, at) => enabled
                .iter()
                .rev()
                .find(|row| at.is_some_and(|at| **row < at)),
        };
        let wrapped = if down {
            enabled.first()
        } else {
            enabled.last()
        };
        self.highlight(next.or(wrapped).copied(), cx);
    }

    fn end(&mut self, last: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let enabled = self.enabled();
        let at = if last {
            enabled.last()
        } else {
            enabled.first()
        };
        self.highlight(at.copied(), cx);
    }

    fn submenu(&self) -> Option<Entity<Self>> {
        match self.highlighted.and_then(|at| self.rows.get(at)) {
            Some(Row::Submenu(_, menu)) => Some(menu.clone()),
            _ => None,
        }
    }

    /// Moves focus into the lit submenu with its first entry lit.
    fn enter_submenu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(submenu) = self.submenu() else {
            return false;
        };
        submenu.update(cx, |submenu, cx| {
            submenu.highlighted = None;
            let first = submenu.enabled().first().copied();
            submenu.highlight(first, cx);
            submenu.focus.focus(window, cx);
        });
        cx.notify();
        true
    }

    fn opens_left(&self) -> bool {
        use gpui_kit::Anchor::{BottomRight, TopRight};
        matches!(self.submenu_at.0, TopRight | BottomRight)
    }

    /// Left and Right: into a submenu, back to the parent, or on to a menu
    /// bar when this is a top-level menu.
    fn sideways(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) {
        if right != self.opens_left() && self.enter_submenu(window, cx) {
            return;
        }
        match self.parent.as_ref().and_then(WeakEntity::upgrade) {
            Some(parent) => {
                if right == parent.read(cx).opens_left() {
                    self.highlighted = None;
                    parent.update(cx, |parent, cx| {
                        parent.focus.focus(window, cx);
                        cx.notify();
                    });
                    cx.notify();
                }
            }
            None => cx.propagate(),
        }
    }

    fn activate(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        match self.highlighted.and_then(|at| self.rows.get(at)) {
            Some(Row::Item(item)) if !item.disabled => {
                if let Some(on_click) = item.on_click.clone() {
                    on_click(event, window, cx);
                }
                self.dismiss(window, cx);
            }
            Some(Row::Submenu(item, _)) if !item.disabled => {
                self.enter_submenu(window, cx);
            }
            _ => {}
        }
    }

    /// Closes this menu and every menu that opened it.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.highlighted = None;
        cx.emit(DismissEvent);
        // A click handler that moved focus on, such as into a dialog, keeps it.
        let moved_on = window.focused(cx).is_some() && !self.focus.contains_focused(window, cx);
        if !moved_on && let Some(restore) = &self.restore {
            restore.focus(window, cx);
        }
        if let Some(parent) = self.parent.clone() {
            parent
                .update(cx, |parent, cx| parent.dismiss(window, cx))
                .ok();
        }
    }

    fn mouse_down_out(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parent = self.parent.as_ref().and_then(WeakEntity::upgrade);
        let in_parent =
            parent.is_some_and(|parent| parent.read(cx).bounds.contains(&event.position));
        // An open submenu handles the press, or its own entry would close first.
        if !in_parent && self.submenu().is_none() {
            self.dismiss(window, cx);
        }
    }

    fn hovered(&mut self, at: usize, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        if hovered {
            // Pointing elsewhere closes the open submenu; take back the focus
            // the keyboard may have moved into it.
            if self.highlighted != Some(at)
                && self
                    .submenu()
                    .is_some_and(|submenu| submenu.focus_handle(cx).contains_focused(window, cx))
            {
                self.focus.focus(window, cx);
            }
            self.highlighted = Some(at);
        } else if self.highlighted == Some(at)
            && !matches!(self.rows[at], Row::Submenu(..))
            // A key press ends hover under a still pointer; keep the light so
            // the next arrow moves on from it.
            && !window.last_input_was_keyboard()
        {
            self.highlighted = None;
        }
        cx.notify();
    }

    /// Opens submenus to the right unless they would run past the window.
    fn place_submenus(&mut self, window: &Window, cx: &App) {
        use gpui_kit::Anchor::{TopLeft, TopRight};
        let bounds = self.bounds;
        let width = self
            .submenu()
            .map(|submenu| submenu.read(cx).bounds.size.width)
            .filter(|width| *width > px(0.))
            .unwrap_or(bounds.size.width);
        let (anchor, left) = if bounds.right() + width > window.viewport_size().width {
            (TopRight, -OVERLAP * 2.)
        } else {
            (TopLeft, bounds.size.width - OVERLAP)
        };
        let low = bounds.bottom() > window.bounds().size.height;
        let anchor = if low {
            anchor.other_side_along(Axis::Vertical)
        } else {
            anchor
        };
        self.submenu_at = (anchor, left);
    }

    fn row(&self, at: usize, icons: bool, cx: &mut Context<Self>) -> AnyElement {
        let (p, m) = (palette(), theme::metrics());
        let row = &self.rows[at];
        if let Row::Separator = row {
            return div()
                .flex_none()
                .my_0p5()
                .mx_neg_1()
                .border_b(px(2.))
                .border_color(p.border)
                .into_any_element();
        }
        let lit = self.highlighted == Some(at);
        let enabled = row.enabled();
        let slot = |glyph: Option<SharedString>, checked: bool, color| {
            icons.then(|| {
                let icon = match glyph {
                    Some(path) => {
                        icon_at(path, m.icon_sm).when_some(color, |icon, c| icon.text_color(c))
                    }
                    None if checked => Icon::new(IconName::Check),
                    None => Icon::empty(),
                };
                icon.xsmall()
            })
        };
        let base = div()
            .id(at)
            .role(Role::MenuItem)
            .aria_selected(lit)
            .relative()
            // Full height even where the menu is capped and scrolls.
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_x_1()
            .px_2()
            .text_sm()
            .text_color(p.text)
            .rounded(cx.theme().radius.min(px(8.)))
            .when(enabled, |this| {
                this.hover(|style| style.bg(p.hover))
                    .when(lit, |this| this.bg(p.hover))
                    .on_hover(cx.listener(move |menu, hovered: &bool, window, cx| {
                        menu.hovered(at, *hovered, window, cx)
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |menu, event, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        menu.highlighted = Some(at);
                        menu.activate(event, window, cx);
                    }))
            })
            .when(!enabled, |this| this.text_color(p.muted));
        match row {
            Row::Separator => unreachable!(),
            Row::Label(label) => base
                .aria_label(label.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_x_1()
                        .children(slot(None, false, None))
                        .child(div().flex_1().child(label.clone())),
                )
                .into_any_element(),
            Row::Item(item) => {
                let color = item.danger.then_some(p.danger.text);
                base.aria_label(item.label.clone())
                    .when(item.checked, |this| this.aria_toggled(Toggled::True))
                    .h(ITEM_HEIGHT)
                    .children(slot(item.glyph.clone(), item.checked, color))
                    .child(
                        text::row()
                            .flex_1()
                            .justify_between()
                            .gap(px(m.s16))
                            .child(
                                text::body(item.label.clone())
                                    .when_some(color, |this, c| this.text_color(c)),
                            )
                            .children(item.shortcut.clone().map(|keys| text::small(keys).faint())),
                    )
                    .into_any_element()
            }
            Row::Submenu(head, submenu) => base
                .aria_label(head.label.clone())
                .aria_expanded(lit)
                .h(ITEM_HEIGHT)
                .children(slot(head.glyph.clone(), false, None))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(head.label.clone())
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .xsmall()
                                .text_color(p.muted),
                        ),
                )
                .when(lit, |this| {
                    let (anchor, left) = self.submenu_at;
                    let low = matches!(
                        anchor,
                        gpui_kit::Anchor::BottomLeft | gpui_kit::Anchor::BottomRight
                    );
                    this.child(
                        deferred(
                            anchored()
                                .anchor(anchor)
                                .child(
                                    div()
                                        .id("submenu")
                                        .occlude()
                                        .when(low, |this| this.bottom_0())
                                        .when(!low, |this| this.top_neg_1())
                                        .left(left)
                                        .child(submenu.clone()),
                                )
                                .snap_to_window_with_margin(Edges::all(EDGE)),
                        )
                        .with_priority(self.priority + 1),
                    )
                })
                .into_any_element(),
        }
    }
}

impl Render for MenuPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.place_submenus(window, cx);
        let icons = self.rows.iter().any(|row| match row {
            Row::Item(item) => item.glyph.is_some() || item.checked,
            Row::Submenu(head, _) => head.glyph.is_some(),
            _ => false,
        });
        let room = window.viewport_size().height - EDGE * 2.;
        let max_height = self
            .max_height
            .map_or(room, |height| px(height * theme::spec().ui_scale).min(room));
        let rows: Vec<AnyElement> = (0..self.rows.len())
            .map(|at| self.row(at, icons, cx))
            .collect();
        let items = div()
            .id("items")
            .flex()
            .flex_col()
            .p_1()
            .gap_y_0p5()
            .min_w(rems(8.))
            .max_w(MAX_WIDTH)
            .max_h(max_height)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        let view = cx.entity();
        div()
            .id("popup-menu")
            .role(Role::Menu)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|menu, _: &SelectUp, _, cx| menu.step(false, cx)))
            .on_action(cx.listener(|menu, _: &SelectDown, _, cx| menu.step(true, cx)))
            .on_action(cx.listener(|menu, _: &SelectFirst, _, cx| menu.end(false, cx)))
            .on_action(cx.listener(|menu, _: &SelectLast, _, cx| menu.end(true, cx)))
            .on_action(
                cx.listener(|menu, _: &SelectLeft, window, cx| menu.sideways(false, window, cx)),
            )
            .on_action(
                cx.listener(|menu, _: &SelectRight, window, cx| menu.sideways(true, window, cx)),
            )
            .on_action(cx.listener(|menu, _: &Confirm, window, cx| {
                menu.activate(&ClickEvent::default(), window, cx)
            }))
            .on_action(cx.listener(|menu, _: &Cancel, window, cx| menu.dismiss(window, cx)))
            .on_mouse_down_out(cx.listener(Self::mouse_down_out))
            .flex()
            .flex_col()
            .popover_style(cx)
            .relative()
            .occlude()
            .when(!self.shown, |this| this.opacity(0.))
            .child(scroll::frame(
                "menu-scroll",
                self.scrollbar,
                items,
                Some(Handle::new(&self.scroll)),
                None,
            ))
            .on_prepaint(move |bounds, _, cx| {
                view.update(cx, |menu, cx| {
                    let resized = menu.bounds.size.width != bounds.size.width;
                    menu.bounds = bounds;
                    if !std::mem::replace(&mut menu.shown, true) {
                        cx.notify();
                    }
                    // The parent places this submenu by its width.
                    if resized
                        && let Some(parent) = menu.parent.as_ref().and_then(WeakEntity::upgrade)
                    {
                        parent.update(cx, |_, cx| cx.notify());
                    }
                });
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::cell::Cell;
    use std::rc::Rc;

    /// Lays a popup out at its own size, as the anchored layer does.
    struct Host(Entity<MenuPopup>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().items_start().child(self.0.clone())
        }
    }

    /// `menu` open, focused and drawn.
    fn open(menu: Menu, cx: &mut TestAppContext) -> (Entity<MenuPopup>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            Host(cx.new(|cx| MenuPopup::new(menu, None, None, POPUP_PRIORITY, cx)))
        });
        let popup = host.read_with(cx, |host, _| host.0.clone());
        cx.update(|window, cx| popup.read(cx).focus.clone().focus(window, cx));
        // An `Auto` gutter follows the overflow the frame before measured.
        for _ in 0..2 {
            popup.update(cx, |_, cx| cx.notify());
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        (popup, cx)
    }

    /// `count` entries, the second disabled.
    fn rows(count: usize) -> Menu {
        (0..count).fold(Menu::new(), |menu, at| {
            menu.item(MenuItem::new(format!("Sheet {at}")).disabled(at == 1))
        })
    }

    #[gpui_kit::test]
    fn keys_move_the_light_and_keep_it_in_view(cx: &mut TestAppContext) {
        let down = |times| vec!["down"; times];
        for (name, keys, expected) in [
            ("down lights the first", down(1), 0),
            ("a disabled entry is skipped", down(2), 2),
            ("down far scrolls", down(30), 30),
            ("up from nothing wraps to the last", vec!["up"], 39),
            (
                "down from the last wraps to the first",
                vec!["end", "down"],
                0,
            ),
            ("end then home", vec!["end", "home"], 0),
        ] {
            let (popup, cx) = open(rows(40).max_height(120.), cx);
            for key in keys {
                cx.simulate_keystrokes(key);
            }
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let (lit, viewport, row) = popup.read_with(cx, |popup, _| {
                let lit = popup.highlighted;
                // Laid out unscrolled; the offset moves it.
                let row = lit
                    .and_then(|at| popup.scroll.bounds_for_item(at))
                    .map(|row| Bounds::new(row.origin + popup.scroll.offset(), row.size));
                (lit, popup.scroll.bounds(), row)
            });
            assert_eq!(lit, Some(expected), "{name}");
            let row = row.expect("the lit row is laid out");
            assert!(
                row.top() >= viewport.top() && row.bottom() <= viewport.bottom(),
                "{name}: {row:?} lies in {viewport:?}"
            );
        }
    }

    #[gpui_kit::test]
    fn hovering_a_submenu_entry_opens_it_for_a_click(cx: &mut TestAppContext) {
        use gpui_kit::Modifiers;
        let picked = Rc::new(Cell::new(false));
        let paste = {
            let picked = picked.clone();
            MenuItem::new("Paste").on_click(move |_, _, _| picked.set(true))
        };
        let menu = Menu::new()
            .item(MenuItem::new("Copy"))
            .submenu(MenuItem::new("More"), Menu::new().item(paste));
        let (popup, cx) = open(menu, cx);
        let middle = |menu: &MenuPopup, at| {
            let row = menu
                .scroll
                .bounds_for_item(at)
                .expect("the row is laid out");
            row.center() + menu.scroll.offset()
        };
        let at = popup.read_with(cx, |popup, _| middle(popup, 1));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let submenu = popup.read_with(cx, |popup, _| match &popup.rows[1] {
            Row::Submenu(_, submenu) => submenu.clone(),
            _ => unreachable!("the second row opens the submenu"),
        });
        assert_eq!(popup.read_with(cx, |popup, _| popup.highlighted), Some(1));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let at = submenu.read_with(cx, |submenu, _| middle(submenu, 0));
        cx.simulate_click(at, Modifiers::default());
        assert!(picked.get(), "a click in the submenu runs its entry");
    }

    #[gpui_kit::test]
    fn a_classic_bar_takes_a_gutter_beside_the_entries(cx: &mut TestAppContext) {
        use crate::ScrollbarExt;
        for (name, menu, gutter) in [
            ("overlaid", rows(40).max_height(120.), 0.),
            (
                "classic",
                rows(40).max_height(120.).classic_scrollbar(),
                12.,
            ),
            (
                "classic but short",
                rows(3).max_height(120.).classic_scrollbar(),
                0.,
            ),
        ] {
            let (popup, cx) = open(menu, cx);
            let (outer, entries) = popup.read_with(cx, |popup, _| {
                (popup.bounds.size.width, popup.scroll.bounds().size.width)
            });
            assert_eq!(f32::from(outer - entries), gutter, "{name}");
        }
    }
}
