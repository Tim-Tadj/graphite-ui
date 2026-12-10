//! Slides one at a time, with previous and next and the position beneath.
use crate::ids::part_id;
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme;
use crate::{Glyph, IconButton};
use gpui_kit::component::carousel::{
    Carousel as KitCarousel, CarouselContent, CarouselItem, CarouselState,
};
use gpui_kit::{
    AnyElement, App, AppContext, ElementId, Entity, IntoElement, ParentElement, RenderOnce,
    SharedString, Styled, Window, px,
};

/// The slide shown and how many there are; [`Carousel`] reads and moves it.
pub type CarouselIndex = Entity<CarouselState>;

/// State for a [`Carousel`] of `count` slides, the first one showing.
pub fn carousel_state(count: usize, cx: &mut App) -> CarouselIndex {
    cx.new(|_| CarouselState::new(count))
}

/// One slide at a time in a clipped viewport. Arrow keys, Home and End move
/// it when it has focus.
#[derive(IntoElement)]
pub struct Carousel {
    id: ElementId,
    state: CarouselIndex,
    name: SharedString,
    height: f32,
    slides: Vec<AnyElement>,
}

impl Carousel {
    pub fn new(id: impl Into<ElementId>, state: &CarouselIndex) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            name: Text::Carousel.get(),
            height: theme::metrics().fill_min_height,
            slides: Vec::new(),
        }
    }
    /// What the carousel shows, for a screen reader.
    pub fn name(mut self, name: impl Into<SharedString>) -> Self {
        self.name = name.into();
        self
    }
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
    /// Adds a slide; keep the count in the state equal to the slides.
    pub fn slide(mut self, slide: impl IntoElement) -> Self {
        self.slides.push(slide.into_any_element());
        self
    }
}

impl RenderOnce for Carousel {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let m = theme::metrics();
        let (index, count) = {
            let state = self.state.read(cx);
            (state.selected_index().unwrap_or(0), state.item_count())
        };
        let step = |next: bool| {
            let state = self.state.clone();
            move |_: &_, _: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| {
                    if next {
                        state.select_next(cx);
                    } else {
                        state.select_previous(cx);
                    }
                });
            }
        };
        let slides = self.slides.into_iter().enumerate().map(|(at, slide)| {
            CarouselItem::new(part_id(&self.id, at), at, &self.state)
                .accessibility_label(Text::SlideOf.fill(&[("index", &(at + 1)), ("count", &count)]))
                .child(slide)
        });
        let viewport = KitCarousel::new(self.id.clone(), &self.state)
            .accessibility_label(self.name)
            .child(
                CarouselContent::new(&self.state)
                    .h(px(self.height))
                    .children(slides),
            );
        text::column().gap(px(m.s8)).child(viewport).child(
            text::row()
                .justify_center()
                .child(
                    IconButton::new(
                        part_id(&self.id, "previous"),
                        Glyph::Back,
                        Text::Previous.get(),
                    )
                    .small()
                    .disabled(index == 0)
                    .on_click(step(false)),
                )
                .child(
                    text::small(format!("{} / {}", index + 1, count.max(1)))
                        .tabular()
                        .min_w(px(m.icon_lg + m.s16)),
                )
                .child(
                    IconButton::new(part_id(&self.id, "next"), Glyph::Forward, Text::Next.get())
                        .small()
                        .disabled(index + 1 >= count)
                        .on_click(step(true)),
                ),
        )
    }
}
