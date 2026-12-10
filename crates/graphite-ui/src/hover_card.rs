//! A card that opens beside what the pointer rests on.
use crate::theme;
use gpui_kit::component::hover_card::HoverCard as KitCard;
use gpui_kit::{
    Anchor, App, ElementId, IntoElement, ParentElement, RenderOnce, Styled, Window, px,
};
use std::rc::Rc;
use std::time::Duration;

type Body = Rc<dyn Fn(&mut Window, &mut App) -> gpui_kit::AnyElement>;

/// Extra detail about its trigger, shown while the pointer rests there and
/// never the only way to reach the information: the same facts belong in a
/// place a keyboard can open.
#[derive(IntoElement)]
pub struct HoverCard {
    id: ElementId,
    trigger: Option<gpui_kit::AnyElement>,
    content: Option<Body>,
    width: f32,
    below: bool,
}

impl HoverCard {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            trigger: None,
            content: None,
            width: theme::metrics().task_popover,
            below: true,
        }
    }
    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Some(trigger.into_any_element());
        self
    }
    /// The card's body, built each time it opens.
    pub fn content<E: IntoElement>(
        mut self,
        content: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.content = Some(Rc::new(move |window, cx| {
            content(window, cx).into_any_element()
        }));
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    /// Open above the trigger instead of below it.
    pub fn above(mut self) -> Self {
        self.below = false;
        self
    }
}

impl RenderOnce for HoverCard {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let m = theme::metrics();
        let content = self.content;
        let mut card = KitCard::new(self.id)
            .anchor(if self.below {
                Anchor::TopCenter
            } else {
                Anchor::BottomCenter
            })
            .open_delay(Duration::from_millis(400))
            .w(px(self.width))
            .p(px(m.s12))
            .rounded(px(m.panel_radius))
            .text_size(px(theme::typography().body));
        if let Some(trigger) = self.trigger {
            card = card.trigger(trigger);
        }
        card.content(move |_, window, cx| {
            let body = content.as_ref().map(|build| build(window, cx));
            gpui_kit::div().children(body)
        })
    }
}
