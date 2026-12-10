//! Breadcrumbs and wizard steps.
use super::{GalleryPage, sample, sample_group};
use crate::theme;
use crate::{self as ui, Breadcrumb, BreadcrumbItem, Button, Glyph, Stepper, TextExt, Tone, text};
use gpui_kit::{AnyElement, Context, ParentElement, Styled, px};

const STEPS: [&str; 4] = ["Drawings", "Commands", "Output", "Review"];
const HINTS: [&str; 4] = [
    "Choose the drawings this batch runs on.",
    "Build the command sequence run on each drawing.",
    "Choose copies or in place, and the output folder.",
    "Check the summary, then run the batch.",
];

#[derive(Default)]
pub struct Steps {
    step: usize,
}

impl GalleryPage {
    pub(super) fn steps(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let crumb = |label: &'static str| {
            BreadcrumbItem::new(label).on_click(move |_, window, cx| {
                ui::notify(Tone::Neutral, format!("Open {label}"), window, cx)
            })
        };
        let breadcrumbs = sample_group("Links to each ancestor, then the current place")
            .child(
                Breadcrumb::new()
                    .child(crumb("Projects"))
                    .child(crumb("Riverside Clinic"))
                    .child(crumb("Sheets"))
                    .child("A-101 Ground Floor Plan.dwg"),
            )
            .child(text::section_label("In a page bar"))
            .child(
                ui::PageBar::new("History").leading(
                    Breadcrumb::new()
                        .child(crumb("Runs"))
                        .child("02 Dec 2026 · Plot PDFs"),
                ),
            );
        let step = self.steps.step;
        let go = |to: usize| {
            cx.listener(move |page, _, _, cx| {
                page.steps.step = to;
                cx.notify();
            })
        };
        let steps = |id: &'static str| {
            STEPS
                .iter()
                .fold(Stepper::new(id, "Batch setup", step), |stepper, label| {
                    stepper.option(*label)
                })
        };
        let wizard = sample_group("Steps before the current one are done; a click reports a step")
            .child(
                steps("wizard").on_change(cx.listener(|page, index: &usize, _, cx| {
                    page.steps.step = *index;
                    cx.notify();
                })),
            )
            .child(text::paragraph(HINTS[step]))
            .child(
                text::row()
                    .gap(px(theme::metrics().s8))
                    .child(
                        Button::new("step-back", "Back")
                            .icon(Glyph::Back)
                            .disabled(step == 0)
                            .on_click(go(step.saturating_sub(1))),
                    )
                    .child(
                        Button::new("step-next", "Next")
                            .primary()
                            .disabled(step + 1 == STEPS.len())
                            .on_click(go((step + 1).min(STEPS.len() - 1))),
                    )
                    .child(ui::spacer())
                    .child(text::small(format!("Step {} of {}", step + 1, STEPS.len())).tabular()),
            );
        let variants = sample_group("With icons")
            .child(
                Stepper::new("wizard-icons", "Run", 1)
                    .icon_option(Glyph::Folder, "Collect")
                    .icon_option(Glyph::Run, "Run")
                    .icon_option(Glyph::Save, "Publish"),
            )
            .child(text::section_label("Disabled"))
            .child(steps("wizard-disabled").disabled(true));
        (
            vec![sample("Breadcrumb", breadcrumbs), sample("Stepper", wizard)],
            vec![sample("Stepper variants", variants)],
        )
    }
}
