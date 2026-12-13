//! Controlled single-choice controls: a segmented track, underline tabs and a
//! radio group on Kit's unstyled button and radio, and wizard steps on its
//! stepper.
use super::button::focus_ring;
use super::text;
use crate::icons::icon_at;
use crate::theme::{self, palette};
use gpui_kit::base::{Button as BaseButton, Radio as BaseRadio, RadioGroup as BaseRadioGroup};
use gpui_kit::component::Sizable;
use gpui_kit::component::stepper::{Stepper as KitStepper, StepperItem};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Axis, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px, transparent_black,
};
use std::rc::Rc;

type Change = Rc<dyn Fn(&usize, &mut Window, &mut App)>;

struct Choice {
    label: SharedString,
    glyph: Option<SharedString>,
}

/// A click on the active choice is ignored, so the selection can never be emptied.
fn next_choice(clicked: usize, selected: Option<usize>) -> Option<usize> {
    (Some(clicked) != selected).then_some(clicked)
}

macro_rules! choice_builder {
    ($name:ident $(, $field:ident: $value:expr)*) => {
        impl $name {
            /// `selected` is an index, or `None` when no choice is active.
            pub fn new(
                id: &'static str,
                name: impl Into<SharedString>,
                selected: impl Into<Option<usize>>,
            ) -> Self {
                Self {
                    id,
                    name: name.into(),
                    choices: Vec::new(),
                    selected: selected.into(),
                    disabled: false,
                    on_change: None,
                    $($field: $value,)*
                }
            }
            pub fn option(mut self, label: impl Into<SharedString>) -> Self {
                self.choices.push(Choice {
                    label: label.into(),
                    glyph: None,
                });
                self
            }
            pub fn disabled(mut self, disabled: bool) -> Self {
                self.disabled = disabled;
                self
            }
            pub fn on_change(
                mut self,
                f: impl Fn(&usize, &mut Window, &mut App) + 'static,
            ) -> Self {
                self.on_change = Some(Rc::new(f));
                self
            }
        }
    };
}

macro_rules! icon_choices {
    ($name:ident) => {
        impl $name {
            pub fn icon_option(
                mut self,
                glyph: impl gpui_kit::component::IconNamed,
                label: impl Into<SharedString>,
            ) -> Self {
                self.choices.push(Choice {
                    label: label.into(),
                    glyph: Some(glyph.path()),
                });
                self
            }
        }
    };
}

#[derive(IntoElement)]
pub struct Segmented {
    id: &'static str,
    name: SharedString,
    choices: Vec<Choice>,
    selected: Option<usize>,
    disabled: bool,
    on_change: Option<Change>,
}
choice_builder!(Segmented);
icon_choices!(Segmented);

#[derive(IntoElement)]
pub struct Tabs {
    id: &'static str,
    name: SharedString,
    choices: Vec<Choice>,
    selected: Option<usize>,
    disabled: bool,
    on_change: Option<Change>,
}
choice_builder!(Tabs);
icon_choices!(Tabs);

/// Radio buttons in a column, or a wrapping row with [`RadioGroup::horizontal`].
#[derive(IntoElement)]
pub struct RadioGroup {
    id: &'static str,
    name: SharedString,
    choices: Vec<Choice>,
    selected: Option<usize>,
    disabled: bool,
    on_change: Option<Change>,
    horizontal: bool,
}
choice_builder!(RadioGroup, horizontal: false);

impl RadioGroup {
    pub fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self
    }
}

/// Numbered wizard steps: those before `selected` are done. A click on a step
/// reports it, so the owner decides whether the wizard may jump there.
#[derive(IntoElement)]
pub struct Stepper {
    id: &'static str,
    name: SharedString,
    choices: Vec<Choice>,
    selected: Option<usize>,
    disabled: bool,
    on_change: Option<Change>,
}
choice_builder!(Stepper);
icon_choices!(Stepper);

fn choice_button(
    id: &'static str,
    index: usize,
    choice: Choice,
    selected: Option<usize>,
    disabled: bool,
    on_change: &Option<Change>,
    label: fn(SharedString) -> gpui_kit::Div,
) -> BaseButton {
    let on_change = on_change.clone();
    BaseButton::new((id, index))
        .flex_none()
        .gap(px(theme::metrics().s6))
        .border_1()
        .border_color(transparent_black())
        .text_size(px(theme::typography().body))
        .accessibility_label(choice.label.clone())
        .selected(Some(index) == selected)
        .disabled(disabled)
        .focus_visible(focus_ring)
        .children(
            choice
                .glyph
                .map(|path| icon_at(path, theme::metrics().icon)),
        )
        .child(label(choice.label))
        .on_click(move |_, window, cx| {
            if let (Some(next), Some(on_change)) = (next_choice(index, selected), &on_change) {
                on_change(&next, window, cx);
            }
        })
}

impl RenderOnce for Segmented {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let (selected, disabled) = (self.selected, self.disabled);
        let inner = theme::metrics().control - 2. * (theme::metrics().segment_inset + 1.);
        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(self.name)
            .flex_none()
            .flex()
            .items_center()
            .h(px(theme::metrics().control))
            .p(px(theme::metrics().segment_inset))
            .gap(px(theme::metrics().segment_inset))
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(p.border)
            .bg(p.sunken)
            .when(disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .children(self.choices.into_iter().enumerate().map(|(index, choice)| {
                let on_change = &self.on_change;
                choice_button(
                    self.id,
                    index,
                    choice,
                    selected,
                    disabled,
                    on_change,
                    text::body,
                )
                .h(px(inner))
                .px(px(theme::metrics().s8))
                .rounded(px(theme::metrics().radius - theme::metrics().segment_inset))
                .text_color(p.muted)
                // An accent fill, so the choice reads at a glance in both themes.
                .styles(|styles| {
                    styles.selected(|style| {
                        style
                            .bg(p.accent)
                            .border_color(p.accent)
                            .text_color(p.on_accent)
                    })
                })
                .when(!disabled && Some(index) != selected, |this| {
                    this.hover(|style| style.text_color(p.text))
                })
            }))
    }
}

impl RenderOnce for Tabs {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let (selected, disabled) = (self.selected, self.disabled);
        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(self.name)
            .flex_none()
            .flex()
            .h_full()
            .gap(px(theme::metrics().s4))
            .when(disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .children(self.choices.into_iter().enumerate().map(|(index, choice)| {
                let active = Some(index) == selected;
                let label: fn(SharedString) -> gpui_kit::Div =
                    if active { text::heading } else { text::body };
                choice_button(
                    self.id,
                    index,
                    choice,
                    selected,
                    disabled,
                    &self.on_change,
                    label,
                )
                .relative()
                .h_full()
                .px(px(theme::metrics().s8))
                .rounded(px(theme::metrics().radius))
                .text_color(if active { p.text } else { p.muted })
                .when(!disabled && !active, |this| {
                    this.hover(|style| style.text_color(p.text))
                })
                .when(active, |this| {
                    this.child(
                        div()
                            .absolute()
                            .bottom(px(-1.))
                            .left(px(theme::metrics().s8))
                            .right(px(theme::metrics().s8))
                            .h(px(theme::metrics().tab_indicator))
                            .bg(p.accent),
                    )
                })
            }))
    }
}

impl RenderOnce for RadioGroup {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let (selected, disabled, total) = (self.selected, self.disabled, self.choices.len());
        let on_change = self.on_change;
        let radios = self.choices.into_iter().enumerate().map(|(index, choice)| {
            let checked = Some(index) == selected;
            let on_change = on_change.clone();
            let mark = div()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(px(theme::metrics().icon))
                .rounded_full()
                .border_1()
                .border_color(if checked { p.accent } else { p.border_strong })
                .bg(if checked { p.accent } else { p.sunken })
                .when(checked, |this| {
                    this.child(
                        div()
                            .size(px(theme::metrics().s6))
                            .rounded_full()
                            .bg(p.on_accent),
                    )
                });
            BaseRadio::new((self.id, index))
                .checked(checked)
                .disabled(disabled)
                .set_position(index + 1, total)
                .accessibility_label(choice.label.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(px(theme::metrics().s8))
                .pr(px(theme::metrics().s4))
                .rounded(px(theme::metrics().radius))
                .border_1()
                .border_color(transparent_black())
                .focus_visible(focus_ring)
                .child(mark)
                .child(text::body(choice.label))
                .when_some(on_change, |radio, on_change| {
                    radio.on_change(move |_, _, window, cx| on_change(&index, window, cx))
                })
        });
        BaseRadioGroup::new(self.id)
            .axis(if self.horizontal {
                Axis::Horizontal
            } else {
                Axis::Vertical
            })
            .aria_label(self.name)
            .flex()
            .flex_none()
            .map(|this| {
                if self.horizontal {
                    this.flex_wrap()
                        .gap_x(px(theme::metrics().s16))
                        .gap_y(px(theme::metrics().s6))
                } else {
                    this.flex_col().items_start().gap(px(theme::metrics().s6))
                }
            })
            .when(disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .children(radios)
    }
}

impl RenderOnce for Stepper {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let steps = self.choices.into_iter().map(|choice| {
            StepperItem::new()
                .when_some(choice.glyph, |item, path| {
                    item.icon(icon_at(path, theme::metrics().icon_sm))
                })
                .child(choice.label)
        });
        div()
            .id(self.id)
            .role(Role::Group)
            .aria_label(self.name)
            .min_w_0()
            .text_size(px(theme::typography().body))
            .when(self.disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .child(
                KitStepper::new((self.id, 0usize))
                    .small()
                    .selected_index(self.selected.unwrap_or(0))
                    .disabled(self.disabled)
                    .items(steps)
                    .when_some(self.on_change, |stepper, on_change| {
                        stepper.on_click(move |index, window, cx| on_change(index, window, cx))
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::next_choice;

    #[test]
    fn choice_changes_without_allowing_an_empty_selection() {
        for (clicked, selected, expected) in [
            (0, Some(0), None),
            (2, Some(0), Some(2)),
            (1, Some(2), Some(1)),
            (1, None, Some(1)),
        ] {
            assert_eq!(next_choice(clicked, selected), expected);
        }
    }
}
