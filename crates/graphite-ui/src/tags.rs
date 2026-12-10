//! A field that collects several short values as removable tags.
use super::field::frame;
use super::text;
use crate::icons::{Glyph, icon};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::Button as BaseButton;
use gpui_kit::component::input::{Backspace, Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement, IntoElement,
    ParentElement, RenderOnce, SharedString, Styled, Subscription, Window, div, px,
};

/// `tags` with the comma-separated values of `text` added, skipping blanks and
/// values already present in any letter case.
fn with_added(tags: &[SharedString], text: &str) -> Vec<SharedString> {
    let mut tags = tags.to_vec();
    for value in text.split(',').map(str::trim) {
        let known = tags.iter().any(|tag| tag.eq_ignore_ascii_case(value));
        if !value.is_empty() && !known {
            tags.push(value.to_owned().into());
        }
    }
    tags
}

/// Emitted by [`TagInputState`] after a tag is added or removed.
pub struct TagsChanged;

pub struct TagInputState {
    input: Entity<InputState>,
    tags: Vec<SharedString>,
    _input_changes: Subscription,
}

impl EventEmitter<TagsChanged> for TagInputState {}

impl TagInputState {
    pub fn tags(&self) -> &[SharedString] {
        &self.tags
    }

    pub fn set_tags(&mut self, tags: Vec<SharedString>, cx: &mut Context<Self>) {
        if self.tags != tags {
            self.tags = tags;
            cx.emit(TagsChanged);
            cx.notify();
        }
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        let mut tags = self.tags.clone();
        if index < tags.len() {
            tags.remove(index);
            self.set_tags(tags, cx);
        }
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).value();
        self.set_tags(with_added(&self.tags, &typed), cx);
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }
}

/// State for a [`TagInput`]: Enter or a comma adds what was typed, Backspace
/// in the empty field removes the last tag.
pub fn tag_input_state<S: Into<SharedString>>(
    placeholder: &'static str,
    tags: impl IntoIterator<Item = S>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TagInputState> {
    cx.new(|cx| {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let changes = cx.subscribe_in(
            &input,
            window,
            |state: &mut TagInputState, input, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => state.commit(window, cx),
                InputEvent::Change if input.read(cx).value().contains(',') => {
                    state.commit(window, cx)
                }
                _ => {}
            },
        );
        TagInputState {
            input,
            tags: tags.into_iter().map(Into::into).collect(),
            _input_changes: changes,
        }
    })
}

#[derive(IntoElement)]
pub struct TagInput {
    state: Entity<TagInputState>,
    disabled: bool,
}

impl TagInput {
    pub fn new(state: &Entity<TagInputState>) -> Self {
        Self {
            state: state.clone(),
            disabled: false,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for TagInput {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let disabled = self.disabled;
        let (input, tags) = {
            let state = self.state.read(cx);
            (state.input.clone(), state.tags.clone())
        };
        let focused = !disabled && input.focus_handle(cx).is_focused(window);
        let id = self.state.entity_id();
        let chips = tags.into_iter().enumerate().map(|(index, tag)| {
            let state = self.state.clone();
            text::row()
                .flex_none()
                .max_w_full()
                .h(px(theme::metrics().tag_chip))
                .my(px(theme::metrics().tag_inset))
                .pl(px(theme::metrics().s6))
                .rounded(px(theme::metrics().s4))
                .border_1()
                .border_color(p.border_strong)
                .bg(p.surface)
                .child(text::small(tag.clone()).text_color(p.text).truncate())
                .child(
                    BaseButton::new(("remove-tag", index))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(px(theme::metrics().tag_chip - 2.))
                        .rounded(px(theme::metrics().s2))
                        .text_color(p.faint)
                        .disabled(disabled)
                        .accessibility_label(Text::RemoveTag.fill(&[("tag", &tag)]))
                        .when(!disabled, |this| {
                            this.hover(|style| style.text_color(p.text)).on_click(
                                move |_, _, cx| {
                                    state.update(cx, |state, cx| state.remove(index, cx))
                                },
                            )
                        })
                        .child(icon(Glyph::Close, theme::metrics().tag_remove)),
                )
        });
        let state = self.state.clone();
        frame(focused, disabled, window, cx)
            .id(("tag-input", id))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(theme::metrics().s4))
            .w_full()
            .min_w_0()
            .px(px(theme::metrics().tag_inset))
            .capture_action(move |_: &Backspace, _, cx| {
                state.update(cx, |state, cx| {
                    if state.input.read(cx).value().is_empty() {
                        state.remove(state.tags.len().saturating_sub(1), cx);
                    }
                })
            })
            .children(chips)
            .child(
                div()
                    .flex_1()
                    .min_w(px(theme::metrics().tag_entry_min))
                    .h(px(theme::metrics().control - 2.))
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .disabled(disabled)
                            .h_full()
                            .px(px(theme::metrics().s4)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::with_added;
    use gpui_kit::SharedString;

    #[test]
    fn typed_values_become_tags_once() {
        let tags = |values: &[&str]| -> Vec<SharedString> {
            values.iter().map(|value| (*value).into()).collect()
        };
        for (existing, typed, expected) in [
            (&[][..], "A-WALL", &["A-WALL"][..]),
            (&["A-WALL"], " A-DOOR ", &["A-WALL", "A-DOOR"]),
            (&["A-WALL"], "a-wall", &["A-WALL"]),
            (
                &["A-WALL"],
                "A-DOOR, , A-GLAZ,a-door",
                &["A-WALL", "A-DOOR", "A-GLAZ"],
            ),
            (&["A-WALL"], "  ", &["A-WALL"]),
            (&[], ",", &[]),
        ] {
            assert_eq!(
                with_added(&tags(existing), typed),
                tags(expected),
                "{typed:?}"
            );
        }
    }
}
