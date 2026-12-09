//! Stars that show a score or take one.
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::component::{Size, rating::Rating as KitRating};
use gpui_kit::{
    App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use std::rc::Rc;

type Change = Rc<dyn Fn(&usize, &mut Window, &mut App)>;

/// A row of stars. Read-only unless [`Rating::on_change`] is set; clicking
/// the star that is already the value clears it by one.
#[derive(IntoElement)]
pub struct Rating {
    id: ElementId,
    value: usize,
    max: usize,
    name: Option<SharedString>,
    on_change: Option<Change>,
}

impl Rating {
    pub fn new(id: impl Into<ElementId>, value: usize) -> Self {
        Self {
            id: id.into(),
            value,
            max: 5,
            name: None,
            on_change: None,
        }
    }
    /// How many stars there are; five by default.
    pub fn max(mut self, max: usize) -> Self {
        self.max = max.max(1);
        self
    }
    /// What the rating is of, for a screen reader.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }
    /// Makes the stars clickable; the callback gets the new value.
    pub fn on_change(mut self, f: impl Fn(&usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for Rating {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let value = self.value.min(self.max);
        let spoken = Text::RatingValue.fill(&[("value", &value), ("max", &self.max)]);
        let label = match self.name {
            Some(name) => format!("{name}: {spoken}").into(),
            None => spoken,
        };
        let stars = KitRating::new(self.id.clone())
            .max(self.max)
            .value(value)
            .color(palette().warning.solid)
            .with_size(Size::Size(px(theme::metrics().icon)))
            .disabled(self.on_change.is_none());
        let stars = match self.on_change {
            Some(on_change) => {
                stars.on_click(move |value, window, cx| on_change(value, window, cx))
            }
            None => stars,
        };
        div()
            .id((self.id, "rating"))
            .role(Role::Group)
            .aria_label(label)
            .flex_none()
            .child(stars)
    }
}
