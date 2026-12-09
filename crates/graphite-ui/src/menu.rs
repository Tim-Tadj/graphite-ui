//! Menus on Kit's popup menu, which owns keyboard movement, submenus and
//! dismissal: one description of a menu for dropdown, split and context use.
use super::button::{Button, IconButton, Join, Variant};
use super::display::key_label;
use super::text::{self, TextExt};
use crate::commands::{Commands, RunCommand};
use crate::icons::{Glyph, icon_at};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::Selectable;
use gpui_kit::component::IconNamed;
use gpui_kit::component::menu::{
    ContextMenu, ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, App, ClickEvent, Context, ElementId, InteractiveElement, Interactivity, IntoElement,
    Menu as OsMenu, MenuItem as OsItem, ParentElement, RenderOnce, SharedString, StyleRefinement,
    Styled, Window, px,
};
use std::rc::Rc;

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
pub(super) type Build = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;

#[derive(Clone)]
pub struct MenuItem {
    label: SharedString,
    glyph: Option<SharedString>,
    shortcut: Option<SharedString>,
    checked: bool,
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
            glyph: None,
            shortcut: None,
            checked: false,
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
}

/// The entries of a menu, top to bottom.
#[derive(Clone, Default)]
pub struct Menu(Vec<Entry>);

impl Menu {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn item(mut self, item: MenuItem) -> Self {
        self.0.push(Entry::Item(item));
        self
    }
    pub fn separator(mut self) -> Self {
        self.0.push(Entry::Separator);
        self
    }
    /// A quiet heading over the entries that follow.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.0.push(Entry::Label(label.into()));
        self
    }
    /// `head` supplies the label, icon and disabled state of the entry that opens `menu`.
    pub fn submenu(mut self, head: MenuItem, menu: Menu) -> Self {
        self.0.push(Entry::Submenu(head, menu));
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
        for entry in &self.0 {
            match entry {
                Entry::Item(item) => {
                    if let Some(id) = &item.command {
                        let action = RunCommand { id: id.clone() };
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
                Entry::Label(_) => {}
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
    pub fn build(
        self,
        popup: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        self.0.into_iter().fold(popup, |popup, entry| match entry {
            Entry::Item(item) => popup.item(item.into_kit()),
            Entry::Separator => popup.separator(),
            Entry::Label(label) => popup.label(label),
            Entry::Submenu(head, menu) => {
                let submenu = PopupMenu::build(window, cx, move |popup, window, cx| {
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

/// The menu a right-click on `element` opens.
#[track_caller]
pub fn context_menu<E: InteractiveElement + ParentElement + Styled>(
    element: E,
    build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
) -> ContextMenu<E> {
    element.context_menu(move |popup, window, cx| build(window, cx).build(popup, window, cx))
}

/// Gives a library button the surface Kit's dropdown trigger expects; Kit only
/// reads the element id and the open state from it.
struct Trigger<T> {
    button: T,
    interactivity: Interactivity,
    style: StyleRefinement,
}

impl<T> Trigger<T> {
    fn new(id: ElementId, button: T) -> Self {
        let mut interactivity = Interactivity::default();
        interactivity.element_id = Some(id);
        Self {
            button,
            interactivity,
            style: StyleRefinement::default(),
        }
    }
}

impl<T> Styled for Trigger<T> {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl<T> InteractiveElement for Trigger<T> {
    fn interactivity(&mut self) -> &mut Interactivity {
        &mut self.interactivity
    }
}

impl<T: Selectable> Selectable for Trigger<T> {
    fn selected(mut self, selected: bool) -> Self {
        self.button = self.button.selected(selected);
        self
    }
    fn is_selected(&self) -> bool {
        self.button.is_selected()
    }
}

impl<T: IntoElement> IntoElement for Trigger<T> {
    type Element = T::Element;
    fn into_element(self) -> Self::Element {
        self.button.into_element()
    }
}

impl<T: Selectable + IntoElement + 'static> DropdownMenu for Trigger<T> {}

pub(super) fn dropdown<T: Selectable + IntoElement + 'static>(
    id: ElementId,
    button: T,
    end: bool,
    build: Option<Build>,
) -> impl IntoElement {
    let anchor = if end {
        Anchor::TopRight
    } else {
        Anchor::TopLeft
    };
    Trigger::new(id, button).dropdown_menu_with_anchor(
        anchor,
        move |popup, window, cx| match &build {
            Some(build) => build(window, cx).build(popup, window, cx),
            None => popup,
        },
    )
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
                let button = Button::new(self.id, label)
                    .variant(self.variant)
                    .disabled(self.disabled)
                    .caret()
                    .when(self.small, Button::small);
                let button = match glyph {
                    Some(path) => button.icon(Path(path)),
                    None => button,
                };
                dropdown(id, button, end, build).into_any_element()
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
}
