//! Dialogs, toasts and the code editor.
use super::{GalleryPage, TONES, sample, sample_group, wrap};
use crate::{
    self as ui, Banner, Button, Dialog, DialogSize, DialogView, EmptyState, FormRow, FormSection,
    Glyph, Toast, Tone, text,
};
use gpui_kit::{AnyElement, App, AppContext, Context, ParentElement, Styled, Window, div, px};

const EDITOR_HEIGHT: f32 = 260.;
const SIZES: [(DialogSize, &str); 4] = [
    (DialogSize::Sm, "Small"),
    (DialogSize::Md, "Medium"),
    (DialogSize::Lg, "Large"),
    (DialogSize::Full, "Full height"),
];

impl GalleryPage {
    pub(super) fn overlays(&self) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let dialogs = wrap().children(SIZES.map(|(size, label)| {
            Button::new(("open-dialog", size as usize), label)
                .on_click(move |_, window, cx| open_sample(size, window, cx))
        }));
        let toasts = wrap().children(TONES.map(|(tone, label)| {
            Button::new(("toast", tone as usize), label)
                .small()
                .on_click(move |_, window, cx| ui::notify(tone, toast_text(tone), window, cx))
        }));
        (
            vec![
                sample(
                    "Dialogs",
                    sample_group(
                        "Sizes: small and medium follow content; large and full height are fixed",
                    )
                    .child(dialogs),
                ),
                sample(
                    "Toasts",
                    sample_group("Tones")
                        .child(toasts)
                        .child(text::section_label(
                            "A titled notice that stays until its action runs",
                        ))
                        .child(
                            wrap().child(
                                Button::new("notice", "Notice with an action")
                                    .small()
                                    .on_click(|_, window, cx| sample_notice(window, cx)),
                            ),
                        ),
                ),
            ],
            vec![sample(
                "Code editor",
                div()
                    .h(px(EDITOR_HEIGHT))
                    .child(ui::code_editor(&self.editor)),
            )],
        )
    }
}

/// Queue the sample success toast for the next frame.
pub fn show_sample_toast(window: &mut Window, cx: &mut App) {
    window.defer(cx, sample_toast);
}

fn open_sample(size: DialogSize, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| SampleDialog(size));
    ui::open_dialog(view, |_, _| {}, window, cx);
}

pub(super) fn sample_dialog(window: &mut Window, cx: &mut App) {
    open_sample(DialogSize::Md, window, cx);
}

pub(super) fn sample_notice(window: &mut Window, cx: &mut App) {
    Toast::new(
        Tone::Warning,
        "Plot style missing",
        "Riverside monochrome.ctb was not found; sheets plot in colour.",
    )
    .persistent(true)
    .action("Choose plot style", |_, _| {})
    .show(window, cx);
}

pub(super) fn sample_toast(window: &mut Window, cx: &mut App) {
    ui::notify(Tone::Success, toast_text(Tone::Success), window, cx);
}

fn toast_text(tone: Tone) -> &'static str {
    match tone {
        Tone::Success => "Added Plot PDFs. Review the sequence, then run the batch.",
        Tone::Warning => "CLEANUP has multiple definitions; the last loaded file wins.",
        Tone::Danger => "The tool could not be prepared. Select it again.",
        _ => "Batch setup saved.",
    }
}

struct SampleDialog(DialogSize);

impl DialogView for SampleDialog {
    fn dialog(&mut self, _: &mut Window, _: &mut Context<Self>) -> Dialog {
        let fixed = matches!(self.0, DialogSize::Lg | DialogSize::Full);
        Dialog::new("Sample dialog")
            .subtitle("Title, optional subtitle and tabs, a scrolling body, a footer")
            .size(self.0)
            .child(Banner::new(
                Tone::Info,
                "Escape, the backdrop and the close button dismiss it.",
            ))
            .child(
                FormSection::new("Form section").child(
                    FormRow::new("Overwrite outputs")
                        .hint("Otherwise the run stops if an output exists.")
                        .child(ui::switch("dialog-switch", "Overwrite outputs", true)),
                ),
            )
            .children(fixed.then(|| {
                EmptyState::new(Glyph::Empty, "Fixed-height body").hint("Long content scrolls.")
            }))
            .footer(text::small("Footer status"))
            .action(Button::new("dialog-cancel", "Cancel"))
            .action(Button::new("dialog-ok", "Confirm").primary())
    }
}
