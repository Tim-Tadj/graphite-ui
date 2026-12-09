//! The task centre with fake jobs: progress, cancel, failure and retry.
use super::{sample_group, wrap};
use crate::{Button, Job, TaskProgress, TaskSpec, text};
use gpui_kit::{App, IntoElement, ParentElement, SharedString, Styled, Window, px};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const STEP: Duration = Duration::from_millis(150);
const SHEETS: usize = 20;
const AUDIT: Duration = Duration::from_millis(4000);
const PURGE: Duration = Duration::from_millis(3000);
const FOREVER: Duration = Duration::from_secs(3600);
static SYNCS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn group(status: impl IntoElement, os: impl IntoElement) -> impl IntoElement {
    let button = |id: &'static str, label: &'static str, run: fn(&mut Window, &mut App)| {
        Button::new(id, label)
            .small()
            .on_click(move |_, window, cx| run(window, cx))
    };
    sample_group("Jobs report progress; the status item and its popover list them")
        .child(
            wrap()
                .child(button("task-export", "Export sheets", export))
                .child(button("task-audit", "Audit drawings", audit))
                .child(button("task-sync", "Sync (fails once)", sync))
                .child(button("task-purge", "Purge (busy cursor)", purge)),
        )
        .child(text::section_label(
            "OS notification when a job ends while the window is inactive",
        ))
        .child(
            text::row()
                .gap(px(crate::theme::metrics().s8))
                .child(status)
                .child(os),
        )
}

fn pending(cx: &mut App) -> Job<()> {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FOREVER).await;
        Ok(())
    })
}

fn steps(progress: &TaskProgress, cx: &mut App) -> Job<()> {
    let progress = progress.clone();
    cx.spawn(async move |cx| {
        for done in 1..=SHEETS {
            cx.background_executor().timer(STEP).await;
            progress.set(done as f32 / SHEETS as f32);
            progress.detail(format!("{done} of {SHEETS} sheets"));
        }
        Ok(())
    })
}

fn after(wait: Duration, result: Result<(), &'static str>, cx: &mut App) -> Job<()> {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(wait).await;
        result.map_err(SharedString::from)
    })
}

fn export(window: &mut Window, cx: &mut App) {
    TaskSpec::new("export", "Exporting sheets")
        .cancellable(true)
        .run(
            |progress, _, cx| steps(progress, cx),
            |_| format!("Exported {SHEETS} sheets to Output\\Riverside.").into(),
            window,
            cx,
        );
}

fn audit(window: &mut Window, cx: &mut App) {
    let job = after(AUDIT, Ok(()), cx);
    TaskSpec::new("audit", "Auditing drawings")
        .cancellable(true)
        .finish_toast(false)
        .run_once(
            job,
            |_| "48 drawings checked; no errors.".into(),
            window,
            cx,
        );
}

fn sync(window: &mut Window, cx: &mut App) {
    SYNCS.store(0, Ordering::Relaxed);
    TaskSpec::new("sync", "Synchronising sheets").run(
        |_, _, cx| {
            let failing = SYNCS.fetch_add(1, Ordering::Relaxed) == 0;
            let outcome = if failing {
                Err("Sheet A-104 is open in another session.")
            } else {
                Ok(())
            };
            after(Duration::from_millis(1500), outcome, cx)
        },
        |_| "Synchronised 12 sheets.".into(),
        window,
        cx,
    );
}

fn purge(window: &mut Window, cx: &mut App) {
    let job = after(PURGE, Ok(()), cx);
    TaskSpec::new("purge", "Purging unused layers")
        .blocking(true)
        .run_once(job, |_| "Purged 14 layers.".into(), window, cx);
}

/// Three jobs frozen mid-way, for the popover capture.
pub(super) fn sample_tasks(window: &mut Window, cx: &mut App) {
    TaskSpec::new("export", "Exporting sheets")
        .cancellable(true)
        .start_toast(false)
        .run(
            |progress, _, cx| {
                progress.set(0.4);
                progress.detail(format!("8 of {SHEETS} sheets"));
                pending(cx)
            },
            |_| "".into(),
            window,
            cx,
        );
    let job = pending(cx);
    TaskSpec::new("audit", "Auditing drawings")
        .cancellable(true)
        .start_toast(false)
        .run_once(job, |_| "".into(), window, cx);
    TaskSpec::new("sync", "Synchronising sheets")
        .finish_toast(false)
        .os_notification(false)
        .run(
            |_, _, cx| {
                after(
                    Duration::ZERO,
                    Err("Sheet A-104 is open in another session."),
                    cx,
                )
            },
            |_: &()| "".into(),
            window,
            cx,
        );
}
