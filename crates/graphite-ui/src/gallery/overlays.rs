//! Dialogs, message boxes, wizards, tool windows, toasts and the code editor.
use super::{GalleryPage, TONES, sample, sample_group, wrap};
use crate::{
    self as ui, Banner, Button, Dialog, DialogSize, DialogView, EmptyState, FormRow, FormSection,
    Glyph, InputState, Job, KeyValue, MessageResult, Segmented, Toast, ToastPlacement, ToastRecord,
    ToastSettings, Tone, ToolWindow, WizardView, text,
};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, SharedString,
    Styled, Window, div, point, px, size,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const EDITOR_HEIGHT: f32 = 260.;
const SIZES: [(DialogSize, &str); 4] = [
    (DialogSize::Sm, "Small"),
    (DialogSize::Md, "Medium"),
    (DialogSize::Lg, "Large"),
    (DialogSize::Full, "Full height"),
];
const PLACEMENTS: [(ToastPlacement, &str); 6] = [
    (ToastPlacement::TopLeft, "Top left"),
    (ToastPlacement::TopCenter, "Top"),
    (ToastPlacement::TopRight, "Top right"),
    (ToastPlacement::BottomLeft, "Bottom left"),
    (ToastPlacement::BottomCenter, "Bottom"),
    (ToastPlacement::BottomRight, "Bottom right"),
];
const LAYER_NAME: &str = "A-FURN";
const SHEET_SET: &str = "Riverside";
const WORK: Duration = Duration::from_millis(1500);
const TOOL_BOUNDS: (f32, f32, f32, f32) = (640., 220., 300., 260.);
static SAVES: AtomicUsize = AtomicUsize::new(0);

impl GalleryPage {
    pub(super) fn overlays(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let button = |id: &'static str, label: &'static str, open: fn(&mut Window, &mut App)| {
            Button::new(id, label).on_click(move |_, window, cx| open(window, cx))
        };
        let dialogs =
            sample_group("Sizes: small and medium follow content; large and full height are fixed")
                .child(wrap().children(SIZES.map(|(size, label)| {
                    Button::new(("open-dialog", size as usize), label)
                        .on_click(move |_, window, cx| open_sample(size, window, cx))
                })))
                .child(text::section_label(
                    "Fade in over a dimmed backdrop; focus is trapped, Escape closes the newest",
                ))
                .child(
                    wrap()
                        .child(button("open-wizard", "Wizard…", sample_wizard))
                        .child(button(
                            "open-tool-window",
                            "Tool window",
                            sample_tool_window,
                        )),
                );
        let messages = sample_group("Alert, confirm and prompt report a result")
            .child(
                wrap()
                    .child(button("message-alert", "Alert", sample_alert))
                    .child(button("message-confirm", "Confirm…", sample_confirm))
                    .child(button("message-prompt", "Prompt…", sample_prompt))
                    .child(button("message-future", "Prompt, awaited…", sample_awaited)),
            )
            .child(text::section_label(
                "Busy while a job runs; errors stay in the box; Cancel drops the job",
            ))
            .child(
                wrap()
                    .child(button("message-busy", "Purge…", sample_busy))
                    .child(button("message-failing", "Upload…", sample_failing))
                    .child(button("message-danger", "Delete sheet set…", sample_danger)),
            );
        let placement = ToastSettings::get(cx).placement;
        let selected = PLACEMENTS.iter().position(|(p, _)| *p == placement);
        let placements = PLACEMENTS.iter().fold(
            Segmented::new("toast-placement", "Placement", selected).on_change(|at, _, cx| {
                let mut settings = ToastSettings::get(cx);
                settings.placement = PLACEMENTS[*at].0;
                settings.set(cx);
            }),
            |segmented, (_, label)| segmented.option(*label),
        );
        let toasts =
            sample_group("Tones: info and success leave soon, warning later, danger stays")
                .child(wrap().children(TONES.map(|(tone, label)| {
                    Button::new(("toast", tone as usize), label)
                        .small()
                        .on_click(move |_, window, cx| sample_tone(tone, window, cx))
                })))
                .child(text::section_label("Placement"))
                .child(placements)
                .child(text::section_label(
                    "Patterns: hover or focus pauses the timer; Escape dismisses the focused toast",
                ))
                .child(
                    wrap()
                        .child(small("toast-undo", "Undo", sample_undo))
                        .child(small("toast-keyed", "Keyed update", sample_keyed))
                        .child(small("toast-progress", "Progress", sample_progress))
                        .child(small("toast-job", "Job", sample_job))
                        .child(small("toast-job-fails", "Failing job", sample_failing_job))
                        .child(small("toast-burst", "Stack of six", sample_stack))
                        .child(small("notice", "Notice with actions", sample_notice)),
                )
                .child(text::section_label("History and unread count"))
                .child(
                    text::row()
                        .gap(px(crate::theme::metrics().s8))
                        .child(ui::notification_button(window, cx))
                        .child(text::small(
                            "Dismissed toasts collect in the notification centre.",
                        )),
                );
        let os = ui::switch(
            "task-os",
            "OS notifications",
            ui::TaskSettings::get(cx).os_notifications,
        )
        .on_click(cx.listener(|_, on: &bool, _, cx| {
            ui::TaskSettings {
                os_notifications: *on,
            }
            .set(cx);
            cx.notify();
        }));
        let tasks = super::tasks::group(self.trigger("tasks", self.task_status.clone()), os);
        (
            vec![
                sample("Dialogs", dialogs),
                sample("Message boxes", messages),
            ],
            vec![
                sample("Toasts", toasts),
                sample("Tasks", tasks),
                sample(
                    "Code editor",
                    div()
                        .h(px(EDITOR_HEIGHT))
                        .child(ui::code_editor(&self.editor)),
                ),
            ],
        )
    }
}

fn small(id: &'static str, label: &'static str, open: fn(&mut Window, &mut App)) -> Button {
    Button::new(id, label)
        .small()
        .on_click(move |_, window, cx| open(window, cx))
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

/// Work that ends after `after` with `result`.
fn work<T: 'static>(after: Duration, result: Result<T, &'static str>, cx: &mut App) -> Job<T> {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(after).await;
        result.map_err(SharedString::from)
    })
}

fn report(result: &MessageResult, window: &mut Window, cx: &mut App) {
    let text = match (result.confirmed, result.text.is_empty(), result.dont_ask) {
        (false, ..) => "Cancelled.".to_string(),
        (true, true, dont_ask) => format!("Confirmed; don't ask again: {dont_ask}."),
        (true, false, _) => format!("Confirmed with \"{}\".", result.text),
    };
    ui::notify(Tone::Neutral, text, window, cx);
}

/// A success toast once the box closes confirmed.
pub(super) fn confirmed_notice(
    text: &'static str,
) -> impl Fn(&MessageResult, &mut Window, &mut App) + 'static {
    move |result, window, cx| {
        if result.confirmed {
            ui::notify(Tone::Success, text, window, cx);
        }
    }
}

fn sample_alert(window: &mut Window, cx: &mut App) {
    ui::alert(
        "Plot finished",
        "12 sheets were plotted to Output\\Riverside. 2 used the fallback plot style.",
    )
    .tone(Tone::Success)
    .open(window, cx);
}

fn sample_confirm(window: &mut Window, cx: &mut App) {
    ui::confirm(
        "Close A-101 Ground Floor Plan?",
        "Changes since the last save are lost.",
    )
    .tone(Tone::Warning)
    .confirm_label("Close without saving")
    .dont_ask_again("Don't ask again this session")
    .on_result(report)
    .open(window, cx);
}

fn layer_name(text: &str) -> Result<(), SharedString> {
    let valid = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if valid {
        Ok(())
    } else {
        Err("Use letters, digits and hyphens only.".into())
    }
}

pub(super) fn sample_prompt(window: &mut Window, cx: &mut App) {
    ui::prompt("Rename layer", "Enter a new name for layer A-FURN.")
        .initial("A-FURN 2")
        .placeholder("Layer name")
        .confirm_label("Rename")
        .validate(layer_name)
        .on_result(report)
        .open(window, cx);
}

fn sample_awaited(window: &mut Window, cx: &mut App) {
    let answer = ui::prompt("New sheet number", "The next free number is A-104.")
        .initial("A-104")
        .result(window, cx);
    window
        .spawn(cx, async move |cx| {
            let result = answer.await;
            cx.update(|window, cx| report(&result, window, cx)).ok();
        })
        .detach();
}

fn sample_busy(window: &mut Window, cx: &mut App) {
    ui::confirm(
        "Purge unused blocks?",
        "37 block definitions that nothing references are removed from the drawing.",
    )
    .confirm_label("Purge")
    .run(|_, _, cx| work(WORK, Ok(()), cx))
    .on_result(confirmed_notice("Purged 37 blocks."))
    .open(window, cx);
}

fn sample_failing(window: &mut Window, cx: &mut App) {
    ui::confirm(
        "Upload to the project server?",
        "The 12 plotted sheets replace the copies on the server.",
    )
    .confirm_label("Upload")
    .run(|_, _, cx| work(WORK, Err("The server did not answer. Try again later."), cx))
    .open(window, cx);
}

pub(super) fn sample_danger(window: &mut Window, cx: &mut App) {
    ui::confirm(
        "Delete sheet set Riverside?",
        "Its 48 sheets are removed from the project. The drawings stay on disk.",
    )
    .tone(Tone::Danger)
    .require_text(SHEET_SET)
    .confirm_label("Delete sheet set")
    .cancel_label("Keep")
    .on_result(confirmed_notice("Deleted sheet set Riverside."))
    .open(window, cx);
}

fn sample_tone(tone: Tone, window: &mut Window, cx: &mut App) {
    let (title, body) = match tone {
        Tone::Success => (
            "Added Plot PDFs",
            "Review the sequence, then run the batch.",
        ),
        Tone::Warning => (
            "CLEANUP has multiple definitions",
            "The last loaded file wins: Support\\cleanup.lsp.",
        ),
        Tone::Danger => (
            "The tool could not be prepared",
            "AutoLISP returned an error while loading. Select it again.",
        ),
        Tone::Info => ("Batch queued", "It starts when the current run ends."),
        Tone::Neutral => ("Batch setup saved", ""),
    };
    Toast::new(tone, title, body).show(window, cx);
}

pub(super) fn sample_toast(window: &mut Window, cx: &mut App) {
    sample_tone(Tone::Success, window, cx);
}

fn sample_undo(window: &mut Window, cx: &mut App) {
    Toast::undo("Deleted layer A-FURN", |window, cx| {
        ui::notify(Tone::Neutral, "Restored layer A-FURN.", window, cx)
    })
    .show(window, cx);
}

fn sample_keyed(window: &mut Window, cx: &mut App) {
    let saves = SAVES.fetch_add(1, Ordering::Relaxed) + 1;
    Toast::new(
        Tone::Success,
        "Drawing saved",
        format!("Saved {saves} times; one toast."),
    )
    .key("saved")
    .show(window, cx);
}

fn sample_progress(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            for step in 0..=10u8 {
                let toast = if step < 10 {
                    Toast::new(Tone::Neutral, "Exporting sheets", format!("{step} of 10"))
                        .progress(f32::from(step) / 10.)
                } else {
                    Toast::new(Tone::Success, "Exported 10 sheets", "Output\\Riverside")
                };
                cx.update(|window, cx| toast.key("export").show(window, cx))
                    .ok();
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
            }
        })
        .detach();
}

fn sample_job(window: &mut Window, cx: &mut App) {
    let job = work(WORK, Ok(48), cx);
    ui::toast_job(
        "audit",
        "Auditing drawings",
        job,
        |count| format!("{count} drawings checked; no errors.").into(),
        window,
        cx,
    );
}

fn sample_failing_job(window: &mut Window, cx: &mut App) {
    let job = work::<()>(WORK, Err("Sheet A-104 is open in another session."), cx);
    ui::toast_job(
        "sync",
        "Synchronising sheets",
        job,
        |_| "".into(),
        window,
        cx,
    );
}

pub(super) fn sample_stack(window: &mut Window, cx: &mut App) {
    Toast::new(Tone::Neutral, "Exporting sheets", "4 of 10")
        .key("export")
        .progress(0.4)
        .show(window, cx);
    sample_tone(Tone::Info, window, cx);
    Toast::new(Tone::Neutral, "Auditing drawings", "")
        .key("audit")
        .busy()
        .show(window, cx);
    sample_tone(Tone::Warning, window, cx);
    sample_undo(window, cx);
    sample_tone(Tone::Success, window, cx);
}

pub(super) fn sample_notice(window: &mut Window, cx: &mut App) {
    Toast::new(
        Tone::Warning,
        "Plot style missing",
        "Riverside monochrome.ctb was not found in the plot style folder or the project \
         support paths, so sheets plot in colour until it is restored or another style \
         is chosen for the sheet set. Plots already queued keep the style they started with.",
    )
    .duration(None)
    .action("Ignore", |_, _| {})
    .action("Choose plot style", |_, _| {})
    .show(window, cx);
}

pub(super) fn sample_notification_center(window: &mut Window, cx: &mut App) {
    if let Some(layer) = ui::toast_layer(window, cx) {
        let records = [
            (Tone::Success, "Exported 10 sheets", "Output\\Riverside"),
            (
                Tone::Warning,
                "CLEANUP has multiple definitions",
                "The last loaded file wins.",
            ),
            (
                Tone::Danger,
                "Synchronising sheets",
                "Sheet A-104 is open in another session.",
            ),
            (Tone::Neutral, "Batch setup saved", ""),
        ];
        layer.update(cx, |layer, cx| {
            for (tone, title, message) in records {
                let record = ToastRecord {
                    tone,
                    title: title.into(),
                    message: message.into(),
                    at: Instant::now(),
                };
                layer.record(record, cx);
            }
        });
    }
    ui::open_notification_center(window, cx);
}

pub(super) fn sample_tool_window(window: &mut Window, cx: &mut App) {
    let (x, y, w, h) = TOOL_BOUNDS;
    let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    ui::open_tool_window(
        "layer-properties",
        bounds,
        |_, _| {
            ToolWindow::new("Layer properties")
                .resizable(true)
                .on_change(|bounds, window, cx| {
                    let (o, s) = (bounds.origin, bounds.size);
                    let at = format!(
                        "At {:.0}, {:.0}; {:.0} × {:.0}.",
                        f32::from(o.x),
                        f32::from(o.y),
                        f32::from(s.width),
                        f32::from(s.height)
                    );
                    Toast::new(Tone::Neutral, "Tool window moved", at)
                        .key("tool-window")
                        .show(window, cx);
                })
                .child(
                    KeyValue::new()
                        .item("Layer", LAYER_NAME)
                        .item("Colour", "8")
                        .item("Linetype", "Continuous")
                        .item("Objects", "37"),
                )
                .child(ui::switch("tool-frozen", "Frozen", false))
                .child(ui::switch("tool-plot", "Plot", true))
                .child(text::hint("Drag the title to move; the corner resizes."))
        },
        window,
        cx,
    );
}

struct PlotWizard {
    name: Entity<InputState>,
    overwrite: bool,
}

pub(super) fn sample_wizard(window: &mut Window, cx: &mut App) {
    let name = ui::input_state("Batch name", window, cx);
    let view = cx.new(|_| PlotWizard {
        name,
        overwrite: false,
    });
    ui::open_wizard(view, window, cx);
}

impl WizardView for PlotWizard {
    fn title(&self) -> SharedString {
        "New plot batch".into()
    }
    fn steps(&self) -> Vec<SharedString> {
        vec!["Name".into(), "Output".into(), "Review".into()]
    }
    fn step(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = self.name.read(cx).value();
        match index {
            0 => FormRow::new("Batch name")
                .hint("Shown in the batch list and the plot log.")
                .child(ui::text_field(&self.name))
                .into_any_element(),
            1 => FormRow::new("Overwrite outputs")
                .hint("Otherwise the run stops if an output exists.")
                .child(
                    ui::switch("wizard-overwrite", "Overwrite outputs", self.overwrite).on_click(
                        cx.listener(|this, on: &bool, _, cx| {
                            this.overwrite = *on;
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element(),
            _ => KeyValue::new()
                .item("Batch", name)
                .item("Sheets", "12 in Riverside")
                .item("Overwrite", if self.overwrite { "Yes" } else { "No" })
                .into_any_element(),
        }
    }
    fn validate(
        &mut self,
        index: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        let empty = self.name.read(cx).value().trim().is_empty();
        if index == 0 && empty {
            Err("Name the batch to continue.".into())
        } else {
            Ok(())
        }
    }
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value();
        ui::notify(Tone::Success, format!("Created batch {name}."), window, cx);
    }
}

struct SampleDialog(DialogSize);

impl DialogView for SampleDialog {
    fn dialog(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let me = cx.entity_id();
        let fixed = matches!(self.0, DialogSize::Lg | DialogSize::Full);
        Dialog::new("Sample dialog")
            .subtitle("Title, optional subtitle and tabs, a scrolling body, a footer")
            .size(self.0)
            .child(Banner::new(
                Tone::Info,
                "Escape, the backdrop and the close button dismiss it; a nested dialog closes first.",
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
            .footer(
                Button::new("dialog-nested", "Open another")
                    .ghost()
                    .on_click(|_, window, cx| sample_danger(window, cx)),
            )
            .footer(text::small("Footer status"))
            .action(Button::new("dialog-cancel", "Cancel").on_click(move |_, window, cx| {
                ui::close_dialog(me, window, cx)
            }))
            .action(Button::new("dialog-ok", "Confirm").primary())
    }
}
