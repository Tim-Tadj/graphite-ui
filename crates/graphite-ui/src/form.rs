//! Settings-style forms: titled sections of label/control rows.
use super::panel::panel;
use super::section::Section;
use super::text;
use crate::icons::{Glyph, icon};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Div, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window,
    div, px,
};

fn error_ring() -> Div {
    div()
        .absolute()
        .inset_0()
        .rounded(px(theme::metrics().radius))
        .border_1()
        .border_color(palette().danger.solid)
}

fn error_line(message: SharedString) -> Div {
    let danger = palette().danger;
    text::row()
        .items_start()
        .gap(px(theme::metrics().s4))
        .text_color(danger.text)
        .child(
            icon(Glyph::Alert, theme::metrics().error_icon)
                .flex_none()
                .mt(px(theme::metrics().s2)),
        )
        .child(text::hint(message).text_color(danger.text))
}

/// `control` with the validation presentation of [`FormRow::error`], for a
/// field outside a form: a danger ring and the message under it.
pub fn validated(control: impl IntoElement, error: Option<SharedString>) -> Div {
    text::column()
        .flex_none()
        .items_start()
        .gap(px(theme::metrics().s4))
        .child(
            div()
                .relative()
                .flex()
                .max_w_full()
                .child(control)
                .when(error.is_some(), |this| this.child(error_ring())),
        )
        .children(error.map(error_line))
}

/// A titled panel of form rows; its header is a [`Section`], so it can collapse.
#[derive(IntoElement)]
pub struct FormSection {
    section: Section,
    label_width: Option<f32>,
    rows: Vec<AnyElement>,
}

impl FormSection {
    pub fn new(title: impl Into<SharedString>) -> Self {
        let title = title.into();
        Self {
            section: Section::new(title.clone(), title).heading().fixed(),
            label_width: None,
            rows: Vec::new(),
        }
    }
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.section = self.section.description(Some(description.into()));
        self
    }
    /// The label column of every row, in place of the theme's `form_label`
    /// metric and scaled with the interface as that is.
    pub fn label_width(mut self, width: f32) -> Self {
        self.label_width = Some(width);
        self
    }
    /// Collapses on a click of its header and keeps that state itself.
    pub fn collapsible(mut self, open: bool) -> Self {
        self.section = self.section.default_open(open);
        self
    }
    /// Collapsible, with the open state owned by the caller.
    pub fn open(mut self, open: bool) -> Self {
        self.section = self.section.open(open);
        self
    }
    pub fn on_toggle(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.section = self.section.on_toggle(f);
        self
    }
}

impl ParentElement for FormSection {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(elements);
    }
}

impl RenderOnce for FormSection {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let rows = self.rows;
        panel()
            .flex_none()
            .child(self.section.when(!rows.is_empty(), |this| {
                let rows = text::column()
                    .p(px(theme::metrics().s12))
                    .gap(px(theme::metrics().s12))
                    .children(rows);
                match self.label_width {
                    Some(width) => this.child(theme::scope(
                        |spec| spec.metrics.form_label = width,
                        || rows,
                    )),
                    None => this.child(rows),
                }
            }))
    }
}

/// A label column beside its control; stacks when `compact`.
#[derive(IntoElement)]
pub struct FormRow {
    label: SharedString,
    hint: Option<SharedString>,
    error: Option<SharedString>,
    compact: bool,
    fit: bool,
    controls: Vec<AnyElement>,
    below: Vec<AnyElement>,
}

impl FormRow {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            hint: None,
            error: None,
            compact: false,
            fit: false,
            controls: Vec::new(),
            below: Vec::new(),
        }
    }
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    /// Rings the controls in the danger colour and shows `message` under them.
    pub fn error(mut self, message: Option<impl Into<SharedString>>) -> Self {
        self.error = message.map(Into::into);
        self
    }
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }
    /// The controls keep their own width rather than filling the row, so an
    /// error rings only them; for a short field such as a number.
    pub fn fit(mut self) -> Self {
        self.fit = true;
        self
    }
    /// A line under the controls that an error does not ring, such as help text.
    pub fn below(mut self, element: impl IntoElement) -> Self {
        self.below.push(element.into_any_element());
        self
    }
}

impl ParentElement for FormRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.controls.extend(elements);
    }
}

impl RenderOnce for FormRow {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let label = text::column()
            .flex_none()
            .when(!self.compact, |this| {
                this.w(px(theme::metrics().form_label))
            })
            .child(
                text::row()
                    .when(!self.compact, |this| this.h(px(theme::metrics().control)))
                    .child(text::label(self.label)),
            )
            .children(self.hint.map(text::hint));
        let controls = text::column()
            .flex_1()
            .gap(px(theme::metrics().s4))
            .child(
                text::row()
                    .relative()
                    .min_h(px(theme::metrics().control))
                    .gap(px(theme::metrics().s8))
                    .when(self.fit, |this| this.self_start().max_w_full())
                    .children(self.controls)
                    .when(self.error.is_some(), |this| this.child(error_ring())),
            )
            .children(self.error.map(error_line))
            .children(self.below);
        div()
            .flex()
            .min_w_0()
            .map(|this| {
                if self.compact {
                    this.flex_col().gap(px(theme::metrics().s4))
                } else {
                    this.items_start().gap(px(theme::metrics().s16))
                }
            })
            .child(label)
            .child(controls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{By, open_view};
    use crate::{
        InputState, NumberField, NumberRange, NumberText, Segmented, SelectModel, checkbox, select,
        select_state,
    };
    use gpui_kit::{AppContext, Context, Entity, Render, Role, TestAppContext};

    const PANE: f32 = 400.;

    struct Pane {
        printer: Entity<SelectModel>,
        copies: Entity<InputState>,
        label_width: Option<f32>,
    }

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let range = NumberRange {
                min: None,
                max: None,
                step: 1.,
            };
            let section = FormSection::new("Print")
                .when_some(self.label_width, FormSection::label_width)
                .child(FormRow::new("Printer").child(select(&self.printer, "Printer", PANE)))
                .child(
                    FormRow::new("Pages").child(
                        Segmented::new("pages", "Pages", 0)
                            .option("All")
                            .option("Current")
                            .option("Range"),
                    ),
                )
                .child(FormRow::new("Copies").child(
                    NumberField::new(&self.copies, range, "Copies", NumberText::point()).fill(),
                ))
                .child(FormRow::new("Collate").child(checkbox("collate", "Collate", true)));
            div().w(px(PANE)).child(section)
        }
    }

    #[gpui_kit::test]
    fn rows_share_the_label_width_of_their_section(cx: &mut TestAppContext) {
        for (label_width, label) in [(None, 200.), (Some(112.), 112.)] {
            let mut window = open_view(cx, move |window, cx| Pane {
                printer: select_state(&["Office", "Plotter"], 0, window, cx),
                copies: cx.new(|cx| InputState::new(window, cx)),
                label_width,
            });
            let metrics = theme::metrics();
            let edge = 1. + metrics.s12;
            let (left, right) = (edge + label + metrics.s16, PANE - edge);
            let mut bounds = |by: By| window.find(by).expect("a control").bounds();

            let border = 1.;
            let printer = bounds(By::name("Printer"));
            let copies = bounds(By::role(Role::SpinButton, "Copies"));
            let first = bounds(By::name("All"));
            assert_eq!(printer.left(), px(left), "{label_width:?}");
            assert_eq!(printer.right(), px(right), "{label_width:?}");
            assert_eq!(copies.left(), px(left + border), "{label_width:?}");
            assert_eq!(copies.right(), px(right - border), "{label_width:?}");
            assert_eq!(first.left(), px(left + border + metrics.segment_inset));
            assert_eq!(bounds(By::id("collate")).left(), px(left));
            if label_width.is_some() {
                assert!(bounds(By::name("Range")).right() < px(right));
            }
        }
    }
}
