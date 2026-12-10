//! The loading, failed and empty states of anything fetched, in one pattern.
use super::button::{Button, Click};
use super::list::EmptyState;
use super::status::spinner;
use super::text;
use crate::icons::Glyph;
use crate::strings::Text;
use crate::theme;
use gpui_kit::{
    AnyElement, App, ClickEvent, IntoElement, ParentElement, RenderOnce, SharedString, Styled,
    Window, px,
};

/// What an app holds for data that arrives later. The caller owns the value;
/// draw it with [`Loadable::view`].
#[derive(Clone, Debug, PartialEq)]
pub enum Loadable<T> {
    Loading,
    Ready(T),
    Failed(SharedString),
}

impl<T> Loadable<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    /// The state as an element: a spinner while loading, the message and a
    /// retry button on failure, and `ready`'s element once loaded. `ready`
    /// returns `None` when there is nothing to show, which draws the empty state.
    pub fn view(&self, ready: impl FnOnce(&T) -> Option<AnyElement>) -> LoadView {
        let state = match self {
            Self::Loading => State::Loading,
            Self::Failed(message) => State::Failed(message.clone()),
            Self::Ready(value) => ready(value).map_or(State::Empty, State::Ready),
        };
        LoadView {
            state,
            empty: None,
            on_retry: None,
        }
    }
}

enum State {
    Loading,
    Failed(SharedString),
    Empty,
    Ready(AnyElement),
}

/// A [`Loadable`] drawn; see [`Loadable::view`].
#[derive(IntoElement)]
pub struct LoadView {
    state: State,
    empty: Option<EmptyState>,
    on_retry: Option<Click>,
}

impl LoadView {
    /// Replaces the default empty state.
    pub fn empty(mut self, empty: EmptyState) -> Self {
        self.empty = Some(empty);
        self
    }
    /// Shows a retry button under a failure.
    pub fn on_retry(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_retry = Some(Box::new(f));
        self
    }
}

impl RenderOnce for LoadView {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        match self.state {
            State::Ready(content) => content,
            State::Loading => text::column()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(theme::metrics().s8))
                .p(px(theme::metrics().s16))
                .child(spinner())
                .child(text::hint(Text::Loading.get()))
                .into_any_element(),
            State::Failed(message) => {
                let retry = self
                    .on_retry
                    .map(|retry| Button::new("load-retry", Text::Retry.get()).on_click(retry));
                let state = EmptyState::new(Glyph::Alert, Text::LoadFailed.get()).hint(message);
                match retry {
                    Some(retry) => state.action(retry),
                    None => state,
                }
                .into_any_element()
            }
            State::Empty => self
                .empty
                .unwrap_or_else(|| EmptyState::new(Glyph::Folder, Text::LoadEmpty.get()))
                .into_any_element(),
        }
    }
}
