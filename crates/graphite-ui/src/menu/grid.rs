//! Grid entries of a menu: swatches and gallery tiles in columns.
use super::Handler;
use crate::icons::{Glyph, icon};
use crate::swatch::Swatch;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::accesskit::Toggled;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, transparent_black,
};
use std::rc::Rc;

type Preview = Rc<dyn Fn() -> AnyElement>;

/// One tile of [`Menu::gallery`](super::Menu::gallery): a preview over a label.
#[derive(Clone)]
pub struct GalleryItem {
    id: SharedString,
    label: SharedString,
    preview: Option<Preview>,
    checked: bool,
    on_click: Option<Handler>,
}

impl GalleryItem {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            preview: None,
            checked: false,
            on_click: None,
        }
    }
    /// What the tile shows; built afresh each time the menu draws.
    pub fn preview<E: IntoElement>(mut self, preview: impl Fn() -> E + 'static) -> Self {
        self.preview = Some(Rc::new(move || preview().into_any_element()));
        self
    }
    /// Rings the tile and adds a check mark, for the style in use.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }
}

#[derive(Clone)]
pub(super) enum Cell {
    Swatch(Swatch, Handler),
    Tile(GalleryItem),
}

impl Cell {
    pub(super) fn hint(&self) -> Option<&SharedString> {
        match self {
            Cell::Swatch(swatch, _) => swatch.hint(),
            Cell::Tile(_) => None,
        }
    }
    pub(super) fn label(&self) -> SharedString {
        match self {
            Cell::Swatch(swatch, _) => swatch.label(),
            Cell::Tile(item) => item.label.clone(),
        }
    }
    pub(super) fn checked(&self) -> bool {
        match self {
            Cell::Swatch(swatch, _) => swatch.is_selected(),
            Cell::Tile(item) => item.checked,
        }
    }
    pub(super) fn on_click(&self) -> Option<Handler> {
        match self {
            Cell::Swatch(_, click) => Some(click.clone()),
            Cell::Tile(item) => item.on_click.clone(),
        }
    }
}

#[derive(Clone)]
pub(super) struct Grid {
    pub columns: usize,
    pub cells: Vec<Cell>,
}

/// A tile at the width of its column; `lit` marks the keyboard cursor.
pub(super) fn tile(
    id: ElementId,
    item: &GalleryItem,
    lit: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (p, m) = (palette(), theme::metrics());
    let preview = item.preview.as_ref().map(|preview| preview());
    div()
        .id((id, item.id.clone()))
        .role(Role::Button)
        .aria_label(item.label.clone())
        .aria_toggled(Toggled::from(item.checked))
        .relative()
        .flex_none()
        .w(px(m.readout * 2.))
        .p(px(m.s4))
        .gap(px(m.s4))
        .flex()
        .flex_col()
        .rounded(px(m.radius))
        .border(px(m.s2))
        .border_color(if item.checked {
            p.text
        } else {
            transparent_black()
        })
        .when(lit, |this| this.bg(p.hover))
        .cursor_pointer()
        .hover(|style| style.bg(p.hover))
        .on_hover(move |hovered, window, cx| on_hover(hovered, window, cx))
        .on_click(move |event, window, cx| on_click(event, window, cx))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(m.icon_lg * 1.5))
                .overflow_hidden()
                .rounded(px(m.s4))
                .border_1()
                .border_color(p.border)
                .bg(p.sunken)
                .children(preview),
        )
        .child(
            text::row()
                .gap(px(m.s4))
                .child(text::small(item.label.clone()).flex_1())
                .when(item.checked, |this| {
                    this.child(icon(Glyph::Check, m.icon_sm).text_color(p.text))
                }),
        )
        .into_any_element()
}
