//! A row of commands for a panel or viewport on Kit's unstyled toolbar, which
//! moves focus along it with the arrow keys.
use super::command_button::{ButtonSize, CommandButton};
use super::text;
use crate::theme;
use gpui_kit::base::Toolbar as BaseToolbar;
use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, px,
};

/// Buttons in source order, split into groups by [`Toolbar::separator`], with
/// an optional trailing slot. It has no surface of its own: put it in a
/// `panel_toolbar`, a header or over a viewport.
#[derive(IntoElement)]
pub struct Toolbar {
    id: ElementId,
    label: SharedString,
    items: Vec<AnyElement>,
    trailing: Vec<AnyElement>,
}

impl Toolbar {
    /// `label` is what a screen reader announces for the toolbar.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            items: Vec::new(),
            trailing: Vec::new(),
        }
    }
    /// A hairline between the group before it and the group after it.
    pub fn separator(mut self) -> Self {
        self.items.push(text::v_divider().into_any_element());
        self
    }
    /// A small icon button for the registered command `id`, with its state as
    /// of now; an unknown id shows disabled. It is a tab stop, and a click
    /// sends the command to the element focused before the press.
    pub fn command(mut self, id: &str, window: &Window, cx: &App) -> Self {
        let element = ElementId::Name(format!("command-{id}").into());
        let button = CommandButton::command(element, id, ButtonSize::Icon, None, window, cx);
        self.items.push(button.into_any_element());
        self
    }
    /// Pushed to the far end, such as a search field or a view switch.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing.push(element.into_any_element());
        self
    }
}

impl ParentElement for Toolbar {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.items.extend(elements);
    }
}

impl RenderOnce for Toolbar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let spacer = (!self.trailing.is_empty()).then(text::spacer);
        BaseToolbar::new(self.id)
            .aria_label(self.label)
            .flex()
            .flex_1()
            .items_center()
            .min_w_0()
            .gap(px(theme::metrics().s2))
            .children(self.items)
            .children(spacer)
            .children(self.trailing)
    }
}
