//! Menus: one description of a menu for dropdown, split, context, menu bar and
//! table use, shown in [`MenuPopup`], which scrolls under the library's bars.
mod context;
mod grid;
mod popup;

pub use context::{ContextMenu, context_menu};
pub use grid::GalleryItem;
pub(crate) use popup::{MenuPopup, init};

use self::grid::{Cell, Grid};
use super::button::{Button, IconButton, Join, Variant};
use super::display::key_label;
use super::swatch::Swatch;
use super::text::{self, TextExt};
use crate::commands::{Commands, RunCommand};
use crate::icons::{Glyph, icon_at};
use crate::scroll::{ScrollbarExt, ScrollbarStyle};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::Selectable;
use gpui_kit::component::IconNamed;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, App, ClickEvent, Context, DismissEvent, ElementId, Focusable, IntoElement,
    Menu as OsMenu, MenuItem as OsItem, ParentElement, RenderOnce, SharedString, Styled, Window,
    div, px,
};
use std::rc::Rc;

/// The most swatches a menu puts in one row.
const MENU_COLUMNS: usize = 10;

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(super) type Build = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    detail: Option<SharedString>,
    glyph: Option<SharedString>,
    shortcut: Option<SharedString>,
    checked: bool,
    marked: bool,
    danger: bool,
    disabled: bool,
    on_click: Option<Handler>,
    /// The command a click runs, which a system menu can run too.
    command: Option<SharedString>,
}

impl MenuItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            glyph: None,
            shortcut: None,
            checked: false,
            marked: false,
            danger: false,
            disabled: false,
            on_click: None,
            command: None,
        }
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    /// A hint in keystroke syntax, such as `ctrl-d`, shown at the trailing
    /// edge as the platform writes it; it binds no key.
    pub fn shortcut(mut self, keys: &str) -> Self {
        self.shortcut = Some(key_label(keys));
        self
    }
    /// A check mark in the icon column, for toggles and the chosen one of a set.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        let detail = detail.into();
        self.detail = (!detail.is_empty()).then_some(detail);
        self
    }
    pub fn marked(mut self, marked: bool) -> Self {
        self.marked = marked;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
    /// The registered command `id`, with its state as of now for the element
    /// focused now; a click sends [`RunCommand`](crate::RunCommand) there.
    pub fn command(id: &str, window: &Window, cx: &App) -> Self {
        let target = window.focused(cx);
        let (Some(command), Some(state)) = (
            Commands::get(id, window, cx),
            Commands::state(id, target.as_ref(), window, cx),
        ) else {
            return Self::new(SharedString::from(id.to_string())).disabled(true);
        };
        let run_id = command.id().clone();
        let mut item = Self::new(command.label().clone())
            .checked(state.checked.unwrap_or(false))
            .disabled(!state.enabled)
            .on_click(move |_, window, cx| {
                Commands::dispatch_to(run_id.clone(), target.clone(), window, cx)
            });
        // A toggle keeps the icon column for its check mark.
        item.glyph = command.glyph().filter(|_| state.checked.is_none());
        item.command = Some(command.id().clone());
        item.shortcut = command.shortcut_keys().map(key_label);
        item
    }

    fn into_kit(self) -> PopupMenuItem {
        let p = palette();
        let color = self.danger.then_some(p.danger.text);
        let item = if self.shortcut.is_none() && !self.danger {
            PopupMenuItem::new(self.label)
        } else {
            let (label, shortcut) = (self.label, self.shortcut);
            PopupMenuItem::element(move |_, _| {
                text::row()
                    .flex_1()
                    .justify_between()
                    .gap(px(theme::metrics().s16))
                    .child(text::body(label.clone()).when_some(color, |this, c| this.text_color(c)))
                    .children(shortcut.clone().map(|keys| text::small(keys).faint()))
            })
        };
        item.checked(self.checked)
            .disabled(self.disabled)
            .when_some(self.glyph, |item, path| {
                item.icon(
                    icon_at(path, theme::metrics().icon_sm)
                        .when_some(color, |this, c| this.text_color(c)),
                )
            })
            .when_some(self.on_click, |item, f| {
                item.on_click(move |event, window, cx| f(event, window, cx))
            })
    }
}

#[derive(Clone)]
enum Entry {
    Item(MenuItem),
    Separator,
    Label(SharedString),
    Submenu(MenuItem, Menu),
    Grid(Grid),
}

/// The entries of a menu, top to bottom.
#[derive(Clone, Default)]
pub struct Menu {
    entries: Vec<Entry>,
    scrollbar: ScrollbarStyle,
    max_height: Option<f32>,
    filter: bool,
}

impl Menu {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn item(mut self, item: MenuItem) -> Self {
        self.entries.push(Entry::Item(item));
        self
    }
    /// The labels of the item rows and submenu heads in order, with whether
    /// each is disabled.
    #[cfg(test)]
    pub(crate) fn rows(&self) -> Vec<(SharedString, bool)> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) | Entry::Submenu(item, _) => {
                    Some((item.label.clone(), item.disabled))
                }
                _ => None,
            })
            .collect()
    }
    /// A row for the registered command `id`; see [`MenuItem::command`].
    pub fn command(self, id: &str, window: &Window, cx: &App) -> Self {
        self.item(MenuItem::command(id, window, cx))
    }
    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }
    /// A quiet heading over the entries that follow.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.entries.push(Entry::Label(label.into()));
        self
    }
    /// `head` supplies the label, icon and disabled state of the entry that
    /// opens `menu`; `menu` takes this menu's scrollbar unless it sets its own.
    pub fn submenu(mut self, head: MenuItem, menu: Menu) -> Self {
        self.entries.push(Entry::Submenu(head, menu));
        self
    }
    /// Scrolls past `height` pixels at a `ui_scale` of 1; a menu otherwise
    /// scrolls only where the window ends.
    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = Some(height);
        self
    }
    pub fn filterable(mut self) -> Self {
        self.filter = true;
        self
    }
    /// Colour swatches in a grid, up to ten to a row: arrows move, Enter
    /// picks, and each swatch's key hint picks it. `on_pick` gets its index.
    pub fn swatches(
        self,
        swatches: impl IntoIterator<Item = Swatch>,
        on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let on_pick = Rc::new(on_pick);
        let cells: Vec<Cell> = swatches
            .into_iter()
            .enumerate()
            .map(|(index, swatch)| {
                let on_pick = on_pick.clone();
                let pick: Handler = Rc::new(move |_, window, cx| on_pick(&index, window, cx));
                Cell::Swatch(swatch, pick)
            })
            .collect();
        let columns = cells.len().clamp(1, MENU_COLUMNS);
        self.grid(Grid { columns, cells })
    }
    /// Tiles with a preview over a label, `columns` to a row, for choosing a
    /// style; each item's own click handler runs on a pick.
    pub fn gallery(self, columns: usize, items: impl IntoIterator<Item = GalleryItem>) -> Self {
        let cells = items.into_iter().map(Cell::Tile).collect();
        self.grid(Grid {
            columns: columns.max(1),
            cells,
        })
    }
    fn grid(mut self, grid: Grid) -> Self {
        if !grid.cells.is_empty() {
            self.entries.push(Entry::Grid(grid));
        }
        self
    }
    /// One entry per option with `selected` checked, as a radio group.
    pub fn choice<S: Into<SharedString>>(
        self,
        options: impl IntoIterator<Item = S>,
        selected: Option<usize>,
        on_change: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        let on_change = Rc::new(on_change);
        options
            .into_iter()
            .enumerate()
            .fold(self, |menu, (index, option)| {
                let on_change = on_change.clone();
                menu.item(
                    MenuItem::new(option)
                        .checked(Some(index) == selected)
                        .on_click(move |_, window, cx| on_change(&index, window, cx)),
                )
            })
    }

    /// The entries as a system menu holds them: [`RunCommand`] items from
    /// [`MenuItem::command`], separators and submenus. An item that only has a
    /// click handler, and a quiet label, have no system form and are left out.
    pub(crate) fn native(&self) -> Vec<OsItem> {
        let mut items: Vec<OsItem> = Vec::new();
        for entry in &self.entries {
            match entry {
                Entry::Item(item) => {
                    if let Some(id) = &item.command {
                        let action = RunCommand::new(id.clone());
                        items.push(
                            OsItem::action(item.label.clone(), action)
                                .checked(item.checked)
                                .disabled(item.disabled),
                        );
                    }
                }
                Entry::Separator => {
                    if !matches!(items.last(), None | Some(OsItem::Separator)) {
                        items.push(OsItem::separator());
                    }
                }
                Entry::Label(_) | Entry::Grid(_) => {}
                Entry::Submenu(head, menu) => {
                    let inner = menu.native();
                    if !inner.is_empty() {
                        let submenu = OsMenu::new(head.label.clone()).items(inner);
                        items.push(OsItem::submenu(submenu.disabled(head.disabled)));
                    }
                }
            }
        }
        if matches!(items.last(), Some(OsItem::Separator)) {
            items.pop();
        }
        items
    }

    /// Adds the entries to a Kit menu, for a Kit hook that hands one over.
    /// Kit's menu has neither the library's scrollbars nor `max_height`.
    #[deprecated(
        note = "Kit's PopupMenu ignores `scrollbar` and `max_height`; open a Menu with                 MenuButton, SplitButton, context_menu or MenuBar"
    )]
    pub fn build(
        self,
        popup: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        self.entries
            .into_iter()
            .fold(popup, |popup, entry| match entry {
                Entry::Item(item) => popup.item(item.into_kit()),
                Entry::Separator => popup.separator(),
                Entry::Label(label) => popup.label(label),
                Entry::Grid(grid) => grid.cells.into_iter().fold(popup, |popup, cell| {
                    let item = PopupMenuItem::new(cell.label()).checked(cell.checked());
                    popup.item(match cell.on_click() {
                        Some(f) => item.on_click(move |event, window, cx| f(event, window, cx)),
                        None => item,
                    })
                }),
                Entry::Submenu(head, menu) => {
                    let submenu = PopupMenu::build(window, cx, move |popup, window, cx| {
                        #[allow(deprecated)]
                        menu.build(popup, window, cx)
                    });
                    popup.item(
                        PopupMenuItem::submenu(head.label, submenu)
                            .disabled(head.disabled)
                            .when_some(head.glyph, |item, path| {
                                item.icon(icon_at(path, theme::metrics().icon_sm))
                            }),
                    )
                }
            })
    }
}

impl ScrollbarExt for Menu {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

pub(super) fn dropdown<T: Selectable + IntoElement + 'static>(
    id: ElementId,
    button: T,
    end: bool,
    build: Option<Build>,
) -> impl IntoElement {
    dropdown_at(id, button, end, build, false)
}

/// A dropdown that opens as it draws when `open` is set, as for a key tip; it
/// is the user's again on the next draw.
pub(super) fn dropdown_at<T: Selectable + IntoElement + 'static>(
    id: ElementId,
    button: T,
    end: bool,
    build: Option<Build>,
    open: bool,
) -> impl IntoElement {
    let anchor = if end {
        Anchor::TopRight
    } else {
        Anchor::TopLeft
    };
    let popover = Popover::new(ElementId::Name(format!("dropdown-menu:{id:?}").into()));
    let popover = if open { popover.open(true) } else { popover };
    popover
        .appearance(false)
        .overlay_closable(false)
        .trigger(button)
        .anchor(anchor)
        .content(move |_, window, cx| {
            let popover = cx.weak_entity();
            let build = build.clone();
            // Kept while the popover draws it, so each opening builds afresh.
            let state = window.use_keyed_state("menu", cx, move |window, cx| {
                let menu = build.map_or_else(Menu::new, |build| build(window, cx));
                let menu = MenuPopup::build(menu, None, window, cx);
                let empty = menu.read(cx).is_empty();
                if !empty && !menu.read(cx).searching() {
                    menu.focus_handle(cx).focus(window, cx);
                }
                let dismiss =
                    window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                        popover
                            .update(cx, |popover, cx| popover.dismiss(window, cx))
                            .ok();
                    });
                (menu, dismiss, empty)
            });
            let (menu, _, empty) = state.read(cx);
            if !empty {
                return menu.clone().into_any_element();
            }
            // Nothing to show: close again rather than draw an empty box.
            let popover = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                popover
                    .update(cx, |popover, cx| popover.dismiss(window, cx))
                    .ok();
            });
            div().into_any_element()
        })
}

enum Face {
    Text(SharedString, Option<SharedString>),
    Icon(SharedString, SharedString),
}

/// A button that opens a menu under itself.
#[derive(IntoElement)]
pub struct MenuButton {
    id: ElementId,
    face: Face,
    variant: Variant,
    small: bool,
    disabled: bool,
    end: bool,
    fill: bool,
    build: Option<Build>,
}

impl MenuButton {
    /// A labelled button with a trailing chevron.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self::with(
            id.into(),
            Face::Text(label.into(), None),
            Variant::Secondary,
        )
    }
    /// A square icon button, such as the "more" button of a row or header.
    pub fn icon_only(
        id: impl Into<ElementId>,
        glyph: impl IconNamed,
        label: impl Into<SharedString>,
    ) -> Self {
        let face = Face::Icon(glyph.path(), label.into());
        Self::with(id.into(), face, Variant::Ghost)
    }
    fn with(id: ElementId, face: Face, variant: Variant) -> Self {
        Self {
            id,
            face,
            variant,
            small: false,
            disabled: false,
            end: false,
            fill: false,
            build: None,
        }
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        if let Face::Text(_, icon) = &mut self.face {
            *icon = Some(glyph.path());
        }
        self
    }
    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }
    pub fn primary(self) -> Self {
        self.variant(Variant::Primary)
    }
    pub fn ghost(self) -> Self {
        self.variant(Variant::Ghost)
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Fills the container width; a long label ellipsizes to a tooltip of the
    /// full label and the caret stays at the right edge.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }
    /// Aligns the menu with the trailing edge of the button.
    pub fn align_end(mut self) -> Self {
        self.end = true;
        self
    }
    /// Builds the menu each time it opens.
    pub fn menu(mut self, build: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.build = Some(Rc::new(build));
        self
    }
}

impl RenderOnce for MenuButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (id, build, end) = (self.id.clone(), self.build, self.end);
        match self.face {
            Face::Text(label, glyph) => {
                let button = Button::new(self.id, label.clone())
                    .variant(self.variant)
                    .disabled(self.disabled)
                    .caret()
                    .when(self.small, Button::small)
                    .when(self.fill, Button::fill)
                    .when(self.fill, |this| this.tooltip(label.clone()));
                let button = match glyph {
                    Some(path) => button.icon(Path(path)),
                    None => button,
                };
                let menu = dropdown(id, button, end, build);
                if self.fill {
                    div().flex_1().w_full().child(menu).into_any_element()
                } else {
                    menu.into_any_element()
                }
            }
            Face::Icon(glyph, label) => {
                let button = IconButton::new(self.id, Path(glyph), label)
                    .variant(self.variant)
                    .disabled(self.disabled)
                    .when(self.small, IconButton::small);
                dropdown(id, button, end, build).into_any_element()
            }
        }
    }
}

/// An already resolved icon path, passed back through an `IconNamed` parameter.
pub(super) struct Path(pub(super) SharedString);

impl IconNamed for Path {
    fn path(self) -> SharedString {
        self.0
    }
}

/// A default action joined to a chevron that opens the alternatives.
#[derive(IntoElement)]
pub struct SplitButton {
    id: ElementId,
    label: SharedString,
    glyph: Option<SharedString>,
    variant: Variant,
    small: bool,
    disabled: bool,
    on_click: Option<Handler>,
    build: Option<Build>,
}

impl SplitButton {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            glyph: None,
            variant: Variant::Secondary,
            small: false,
            disabled: false,
            on_click: None,
            build: None,
        }
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    pub fn primary(mut self) -> Self {
        self.variant = Variant::Primary;
        self
    }
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
    /// Builds the menu of alternatives each time it opens.
    pub fn menu(mut self, build: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.build = Some(Rc::new(build));
        self
    }
}

impl RenderOnce for SplitButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let more = ElementId::Name(format!("{}-more", self.id).into());
        let action = Button::new(self.id, self.label.clone())
            .variant(self.variant)
            .disabled(self.disabled)
            .join(Join::Leading)
            .when(self.small, Button::small)
            .when_some(self.on_click, |this, f| {
                this.on_click(move |event, window, cx| f(event, window, cx))
            });
        let action = match self.glyph {
            Some(path) => action.icon(Path(path)),
            None => action,
        };
        let chevron = IconButton::new(
            more.clone(),
            Glyph::ChevronDown,
            Text::MoreOptions.fill(&[("label", &self.label)]),
        )
        .variant(self.variant)
        .disabled(self.disabled)
        .join(Join::Trailing)
        .when(self.small, IconButton::small);
        text::row()
            .flex_none()
            .gap(px(0.))
            .child(action)
            .child(dropdown(more, chevron, true, self.build))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_is_off_until_asked_for() {
        for (fill, expected) in [(false, false), (true, true)] {
            let button = MenuButton::new("id", "Label").when(fill, MenuButton::fill);
            assert_eq!(button.fill, expected, "fill={fill}");
        }
    }

    fn command(label: &str, id: &str) -> MenuItem {
        MenuItem {
            command: Some(id.to_owned().into()),
            ..MenuItem::new(SharedString::from(label.to_owned()))
        }
    }

    #[test]
    fn a_system_menu_keeps_commands_separators_and_submenus_only() {
        let menu = Menu::new()
            .label("Heading")
            .separator()
            .item(command("Copy", "edit.copy").checked(true))
            .item(MenuItem::new("Clicked only"))
            .separator()
            .separator()
            .submenu(
                MenuItem::new("Recent"),
                Menu::new().item(command("Open", "file.open")),
            )
            .submenu(MenuItem::new("Empty"), Menu::new().label("Nothing"))
            .separator();
        let shape: Vec<String> = menu
            .native()
            .iter()
            .map(|item| match item {
                OsItem::Action {
                    name,
                    action,
                    checked,
                    ..
                } => format!("{name} {} {checked}", action.as_any().is::<RunCommand>()),
                OsItem::Submenu(menu) => format!("submenu {} {}", menu.name, menu.items.len()),
                _ => "separator".into(),
            })
            .collect();
        assert_eq!(shape, ["Copy true true", "separator", "submenu Recent 1"]);
    }

    use gpui_kit::{
        FocusHandle, InteractiveElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
        Render, TestAppContext, VisualTestContext, point,
    };
    use std::cell::RefCell;

    type Log = Rc<RefCell<Vec<&'static str>>>;

    fn entries(log: &Log) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
        let log = log.clone();
        move |_, _| {
            let pick = |name: &'static str| {
                let log = log.clone();
                MenuItem::new(name).on_click(move |_, _, _| log.borrow_mut().push(name))
            };
            Menu::new()
                .item(pick("Copy"))
                .submenu(MenuItem::new("More"), Menu::new().item(pick("Paste")))
        }
    }

    /// A focused field, then a right-click target, a menu button and a
    /// target whose menu is empty, stacked from the top.
    struct Bench {
        field: FocusHandle,
        log: Log,
    }

    impl Render for Bench {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let block = |id: &'static str| div().id(id).h(px(40.)).w(px(200.));
            div()
                .flex()
                .flex_col()
                .child(block("field").track_focus(&self.field))
                .child(context_menu(block("target"), entries(&self.log)))
                .child(
                    block("button").child(MenuButton::new("open", "Open").menu(entries(&self.log))),
                )
                .child(context_menu(block("empty"), |_, _| Menu::new()))
        }
    }

    fn draw(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }

    fn right_click(at: gpui_kit::Point<gpui_kit::Pixels>, cx: &mut VisualTestContext) {
        let (button, modifiers) = (MouseButton::Right, Modifiers::default());
        cx.simulate_event(MouseDownEvent {
            button,
            position: at,
            modifiers,
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button,
            position: at,
            modifiers,
            click_count: 1,
        });
    }

    #[gpui_kit::test]
    fn openers_run_entries_walk_submenus_and_hand_focus_back(cx: &mut TestAppContext) {
        for (name, steps, picked) in [
            (
                "a right-click opens; enter runs",
                &["right target", "down", "enter"][..],
                &["Copy"][..],
            ),
            (
                "escape closes",
                &["right target", "escape", "down", "enter"],
                &[],
            ),
            (
                "right enters a submenu",
                &["right target", "down", "down", "right", "enter"],
                &["Paste"],
            ),
            (
                "left leaves it",
                &[
                    "right target",
                    "down",
                    "down",
                    "right",
                    "left",
                    "up",
                    "enter",
                ],
                &["Copy"],
            ),
            (
                "a press outside closes",
                &["right target", "click away", "down", "enter"],
                &[],
            ),
            (
                "an empty menu stays shut",
                &["right empty", "down", "enter"],
                &[],
            ),
            (
                "a menu button opens; enter runs",
                &["click button", "down", "enter"],
                &["Copy"],
            ),
            (
                "escape closes a button's menu",
                &["click button", "escape", "down", "enter"],
                &[],
            ),
            // Enter only reopens the menu from the button.
            (
                "focus is back on the button",
                &["click button", "escape", "enter", "down", "enter"],
                &["Copy"],
            ),
        ] {
            cx.update(|cx| {
                gpui_kit::init(cx);
                super::init(cx);
            });
            let log = Log::default();
            let (bench, cx) = cx.add_window_view(|window, cx| {
                let field = cx.focus_handle();
                field.focus(window, cx);
                Bench {
                    field,
                    log: log.clone(),
                }
            });
            cx.update(|window, _| window.activate_window());
            draw(cx);
            let row = |at: f32| point(px(20.), px(40. * at + 20.));
            for step in steps {
                match *step {
                    "right target" => right_click(row(1.), cx),
                    "right empty" => right_click(row(3.), cx),
                    "click button" => cx.simulate_click(row(2.), Modifiers::default()),
                    "click away" => {
                        cx.simulate_click(point(px(600.), px(400.)), Modifiers::default())
                    }
                    keys => cx.simulate_keystrokes(keys),
                }
                draw(cx);
            }
            assert_eq!(*log.borrow(), picked, "{name}");
            if steps[0] != "click button" {
                let field = bench.read_with(cx, |bench, _| bench.field.clone());
                let focused = cx.update(|window, cx| window.focused(cx));
                assert_eq!(focused, Some(field), "{name}: focus is back");
            }
        }
    }
}
