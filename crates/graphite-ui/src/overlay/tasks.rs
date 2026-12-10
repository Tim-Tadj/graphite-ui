//! The task centre: one app-wide list of background jobs that feeds toasts,
//! the notification history, a status bar item and OS notifications. The app
//! supplies the executors; this only tracks and presents.
use super::popover;
use super::toast::{Job, Toast, ToastRecord, dismiss_toast, toast_layer};
use crate::button::{Button, IconButton};
use crate::icons::{Glyph, icon};
use crate::motion;
use crate::status::{progress_bar, spinner, tone_icon};
use crate::strings::Text;
use crate::text;
use crate::theme::{self, Tone, palette};
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, AnyWindowHandle, App, AppContext, Context, CursorStyle, Entity, Global,
    IntoElement, ParentElement, Render, SharedString, Styled, SystemNotification, Task, WeakEntity,
    Window, canvas, div, px,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often reported progress is read back from the jobs' threads.
const POLL: Duration = Duration::from_millis(100);
const INDETERMINATE: u32 = 0x7fc0_0000;

/// Mount the busy-cursor layer in every window opened afterwards.
pub(crate) fn init(cx: &mut App) {
    Root::register_plugin(cx, TaskLayer::new);
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TaskId(u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskState {
    Running,
    Done,
    Failed,
    Cancelled,
}

/// What the task list shows about one job.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskInfo {
    pub id: TaskId,
    pub key: SharedString,
    pub title: SharedString,
    pub state: TaskState,
    /// 0..=1, or `None` while the amount of work is unknown.
    pub progress: Option<f32>,
    /// The status line while running, then the result or the error.
    pub detail: SharedString,
    pub cancellable: bool,
    pub retryable: bool,
    pub blocking: bool,
}

/// Application-wide task behaviour; install with [`TaskSettings::set`].
#[derive(Clone, Copy, Debug)]
pub struct TaskSettings {
    /// Raise an OS notification when a job ends while its window is inactive.
    pub os_notifications: bool,
}

impl Default for TaskSettings {
    fn default() -> Self {
        Self {
            os_notifications: true,
        }
    }
}

impl Global for TaskSettings {}

impl TaskSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
    pub fn set(self, cx: &mut App) {
        cx.set_global(self);
    }
}

/// How a job is shown. Start it with [`Self::run`] or [`Self::run_once`].
#[derive(Clone)]
pub struct TaskSpec {
    key: SharedString,
    title: SharedString,
    cancellable: bool,
    blocking: bool,
    start_toast: bool,
    finish_toast: bool,
    os_notification: Option<bool>,
}

impl TaskSpec {
    /// A job with the same key replaces the earlier one in the list.
    pub fn new(key: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            cancellable: false,
            blocking: false,
            start_toast: true,
            finish_toast: true,
            os_notification: None,
        }
    }
    /// Offer Cancel; cancelling drops the job, which stops it.
    pub fn cancellable(mut self, cancellable: bool) -> Self {
        self.cancellable = cancellable;
        self
    }
    /// Show the busy cursor in the starting window while it runs.
    pub fn blocking(mut self, blocking: bool) -> Self {
        self.blocking = blocking;
        self
    }
    /// A spinner toast while it runs; on by default.
    pub fn start_toast(mut self, on: bool) -> Self {
        self.start_toast = on;
        self
    }
    /// A success or danger toast when it ends; on by default. Either way the
    /// outcome joins the notification history.
    pub fn finish_toast(mut self, on: bool) -> Self {
        self.finish_toast = on;
        self
    }
    /// Overrides [`TaskSettings::os_notifications`] for this job.
    pub fn os_notification(mut self, on: bool) -> Self {
        self.os_notification = Some(on);
        self
    }

    /// Start `work`, which is called again on retry. `done` words the success.
    /// Spawn on whichever executor suits the job and report through the
    /// [`TaskProgress`], which may be used from any thread.
    pub fn run<T: 'static>(
        self,
        work: impl Fn(&TaskProgress, &mut Window, &mut App) -> Job<T> + 'static,
        done: impl Fn(&T) -> SharedString + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> TaskId {
        let done = Rc::new(done);
        let work: Work = Rc::new(move |progress, window, cx| {
            let (job, done) = (work(progress, window, cx), done.clone());
            cx.spawn(async move |_| job.await.map(|value| done(&value)))
        });
        let shared = Arc::new(Shared::default());
        let job = work(&TaskProgress(shared.clone()), window, cx);
        start(self, shared, job, Some(work), window, cx)
    }

    /// Start `job`, which cannot be retried.
    pub fn run_once<T: 'static>(
        self,
        job: Job<T>,
        done: impl FnOnce(&T) -> SharedString + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> TaskId {
        let job = cx.spawn(async move |_| job.await.map(|value| done(&value)));
        start(self, Arc::default(), job, None, window, cx)
    }
}

/// Show `title` with a spinner while `job` runs, then a success toast with
/// `done`'s text or a danger toast with the error. A [`TaskSpec`] adds
/// progress, cancel, retry, the status item and OS notifications.
pub fn toast_job<T: 'static>(
    key: impl Into<SharedString>,
    title: impl Into<SharedString>,
    job: Job<T>,
    done: impl FnOnce(&T) -> SharedString + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    TaskSpec::new(key, title).run_once(job, done, window, cx);
}

#[derive(Default)]
struct Shared {
    fraction: AtomicU32,
    detail: Mutex<Option<SharedString>>,
}

impl Shared {
    fn read(&self) -> (Option<f32>, Option<SharedString>) {
        let fraction = f32::from_bits(self.fraction.load(Ordering::Relaxed));
        let detail = self.detail.lock().unwrap_or_else(|e| e.into_inner()).take();
        ((!fraction.is_nan()).then_some(fraction), detail)
    }
}

/// What a running job reports; cheap to clone and safe to use from any thread.
#[derive(Clone)]
pub struct TaskProgress(Arc<Shared>);

impl TaskProgress {
    /// A determinate bar at `fraction` (0..=1).
    pub fn set(&self, fraction: f32) {
        self.0
            .fraction
            .store(fraction.clamp(0., 1.).to_bits(), Ordering::Relaxed);
    }
    /// Back to a spinner when the amount of work is unknown.
    pub fn indeterminate(&self) {
        self.0.fraction.store(INDETERMINATE, Ordering::Relaxed);
    }
    /// The status line under the title, such as "Sheet 4 of 10".
    pub fn detail(&self, text: impl Into<SharedString>) {
        *self.0.detail.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.into());
    }
}

impl Default for TaskProgress {
    fn default() -> Self {
        Self(Arc::new(Shared::default()))
    }
}

type Outcome = Result<SharedString, SharedString>;
type Work = Rc<dyn Fn(&TaskProgress, &mut Window, &mut App) -> Job<SharedString>>;

/// The states and numbers of the list, free of any window or executor.
#[derive(Default)]
struct Ledger {
    tasks: Vec<TaskInfo>,
    next: u64,
    batch: Batch,
}

/// The jobs behind the overall progress since the list was last idle. A job
/// joining freezes the bar where it is and shares out what is left, so the
/// bar never moves back.
#[derive(Default)]
struct Batch {
    base: f32,
    members: Vec<Member>,
    known: bool,
}

struct Member {
    id: TaskId,
    from: f32,
    at: f32,
    done: bool,
}

impl Batch {
    fn level(&self) -> f32 {
        let share = |m: &Member| match m.done || m.from >= 1. {
            true => 1.,
            false => ((m.at - m.from) / (1. - m.from)).clamp(0., 1.),
        };
        let count = self.members.len().max(1) as f32;
        self.base + (1. - self.base) * self.members.iter().map(share).sum::<f32>() / count
    }

    fn join(&mut self, id: TaskId, idle: bool, replaced: Option<TaskId>) {
        if idle {
            *self = Self::default();
        } else {
            self.base = self.level();
            self.members.retain(|m| !m.done && Some(m.id) != replaced);
            for member in &mut self.members {
                member.from = member.at;
            }
        }
        self.members.retain(|m| m.id != id);
        self.members.push(Member {
            id,
            from: 0.,
            at: 0.,
            done: false,
        });
    }

    fn member(&mut self, id: TaskId) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.id == id)
    }
}

impl Ledger {
    /// A task with the same key is replaced in place; returns the replaced id.
    fn begin(&mut self, spec: &TaskSpec, retryable: bool) -> (TaskId, Option<TaskId>) {
        let idle = self.count(TaskState::Running) == 0;
        let replaced = self.tasks.iter().find(|t| t.key == spec.key).map(|t| t.id);
        self.next += 1;
        let id = TaskId(self.next);
        let info = TaskInfo {
            id,
            key: spec.key.clone(),
            title: spec.title.clone(),
            state: TaskState::Running,
            progress: None,
            detail: SharedString::default(),
            cancellable: spec.cancellable,
            retryable,
            blocking: spec.blocking,
        };
        self.batch.join(id, idle, replaced);
        match self.tasks.iter_mut().find(|t| t.key == spec.key) {
            Some(task) => (id, Some(std::mem::replace(task, info).id)),
            None => {
                self.tasks.push(info);
                (id, None)
            }
        }
    }

    fn running_task(&mut self, id: TaskId) -> Option<&mut TaskInfo> {
        let running = |t: &&mut TaskInfo| t.id == id && t.state == TaskState::Running;
        self.tasks.iter_mut().find(running)
    }

    /// Whether anything shown changed.
    fn report(&mut self, id: TaskId, progress: Option<f32>, detail: Option<SharedString>) -> bool {
        let Some(task) = self.running_task(id) else {
            return false;
        };
        let progress = progress.map(|fraction| fraction.clamp(0., 1.));
        let changed =
            task.progress != progress || detail.as_ref().is_some_and(|d| *d != task.detail);
        task.progress = progress;
        if let Some(detail) = detail {
            task.detail = detail;
        }
        if let Some(fraction) = progress {
            self.batch.known = true;
            if let Some(member) = self.batch.member(id) {
                member.at = member.at.max(fraction);
            }
        }
        changed
    }

    fn leave_batch(&mut self, id: TaskId) {
        if let Some(member) = self.batch.member(id) {
            member.done = true;
        }
    }

    /// False when the task is no longer running, such as after a cancel.
    fn settle(&mut self, id: TaskId, outcome: &Outcome) -> bool {
        let Some(task) = self.running_task(id) else {
            return false;
        };
        match outcome {
            Ok(message) => {
                task.state = TaskState::Done;
                task.progress = Some(1.);
                task.detail = message.clone();
            }
            Err(error) => {
                task.state = TaskState::Failed;
                task.detail = error.clone();
            }
        }
        self.leave_batch(id);
        true
    }

    fn cancel(&mut self, id: TaskId) -> bool {
        match self.running_task(id) {
            Some(task) if task.cancellable => {
                task.state = TaskState::Cancelled;
                self.leave_batch(id);
                true
            }
            _ => false,
        }
    }

    fn restart(&mut self, id: TaskId) -> bool {
        let idle = self.count(TaskState::Running) == 0;
        let task = self.tasks.iter_mut().find(|t| t.id == id);
        match task {
            Some(task)
                if task.retryable
                    && matches!(task.state, TaskState::Failed | TaskState::Cancelled) =>
            {
                (task.state, task.progress) = (TaskState::Running, None);
                task.detail = SharedString::default();
                self.batch.join(id, idle, None);
                true
            }
            _ => false,
        }
    }

    fn clear_finished(&mut self) -> Vec<TaskId> {
        let (running, finished): (Vec<_>, Vec<_>) = std::mem::take(&mut self.tasks)
            .into_iter()
            .partition(|t| t.state == TaskState::Running);
        self.tasks = running;
        finished.into_iter().map(|t| t.id).collect()
    }

    fn count(&self, state: TaskState) -> usize {
        self.tasks.iter().filter(|t| t.state == state).count()
    }

    /// The progress of the jobs run since the list was last idle, finished
    /// ones counted as whole; `None` while idle or none has reported a fraction.
    fn overall(&self) -> Option<f32> {
        (self.batch.known && self.count(TaskState::Running) > 0).then(|| self.batch.level())
    }
}

struct Run {
    job: Option<Task<()>>,
    retry: Option<Work>,
    shared: Arc<Shared>,
    spec: Rc<TaskSpec>,
    window: AnyWindowHandle,
}

/// The app-wide job list; reach it with [`task_centre`] and observe it to
/// follow changes.
#[derive(Default)]
pub struct TaskCentre {
    ledger: Ledger,
    runs: HashMap<TaskId, Run>,
    clock: Option<Task<()>>,
}

struct Handle(Entity<TaskCentre>);

impl Global for Handle {}

/// The one task centre of the app, made on first use.
pub fn task_centre(cx: &mut App) -> Entity<TaskCentre> {
    if let Some(handle) = cx.try_global::<Handle>() {
        return handle.0.clone();
    }
    let centre = cx.new(|_| TaskCentre::default());
    cx.set_global(Handle(centre.clone()));
    centre
}

fn start(
    spec: TaskSpec,
    shared: Arc<Shared>,
    job: Job<SharedString>,
    retry: Option<Work>,
    window: &mut Window,
    cx: &mut App,
) -> TaskId {
    let centre = task_centre(cx);
    centre.update(cx, |centre, cx| {
        centre.begin(spec, shared, job, retry, window, cx)
    })
}

/// Cancel a running job that was started cancellable; false otherwise.
pub fn cancel_task(id: TaskId, window: &mut Window, cx: &mut App) -> bool {
    let centre = task_centre(cx);
    centre.update(cx, |centre, cx| centre.cancel(id, window, cx))
}

/// Run a failed or cancelled job's work again; false if it cannot be retried.
pub fn retry_task(id: TaskId, window: &mut Window, cx: &mut App) -> bool {
    let centre = task_centre(cx);
    let Some(work) = centre.update(cx, |centre, _| centre.take_retry(id)) else {
        return false;
    };
    let shared = Arc::new(Shared::default());
    let job = work(&TaskProgress(shared.clone()), window, cx);
    centre.update(cx, |centre, cx| {
        centre.relaunch(id, shared, job, window, cx)
    });
    true
}

impl TaskCentre {
    pub fn tasks(&self) -> &[TaskInfo] {
        &self.ledger.tasks
    }
    pub fn running(&self) -> usize {
        self.ledger.count(TaskState::Running)
    }
    pub fn failed(&self) -> usize {
        self.ledger.count(TaskState::Failed)
    }
    /// The progress of the jobs started since the list was last idle; a job
    /// starting never moves it back.
    pub fn progress(&self) -> Option<f32> {
        self.ledger.overall()
    }
    /// Drop every job that is no longer running from the list.
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        for id in self.ledger.clear_finished() {
            self.runs.remove(&id);
        }
        cx.notify();
    }

    fn begin(
        &mut self,
        spec: TaskSpec,
        shared: Arc<Shared>,
        job: Job<SharedString>,
        retry: Option<Work>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> TaskId {
        let (id, replaced) = self.ledger.begin(&spec, retry.is_some());
        if let Some(old) = replaced {
            self.runs.remove(&old);
        }
        let run = Run {
            job: None,
            retry,
            shared,
            spec: Rc::new(spec),
            window: window.window_handle(),
        };
        self.runs.insert(id, run);
        self.launch(id, job, window, cx);
        id
    }

    fn launch(
        &mut self,
        id: TaskId,
        job: Job<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.runs.get_mut(&id) else {
            return;
        };
        if run.spec.start_toast {
            Toast::new(Tone::Neutral, run.spec.title.clone(), "")
                .key(run.spec.key.clone())
                .busy()
                .show(window, cx);
        }
        run.job = Some(cx.spawn(async move |this, cx| {
            let outcome = job.await;
            cx.update(|cx| settle(&this, id, outcome, cx));
        }));
        self.run_clock(cx);
        cx.notify();
    }

    fn take_retry(&mut self, id: TaskId) -> Option<Work> {
        let work = self.runs.get(&id)?.retry.clone()?;
        self.ledger.restart(id).then_some(work)
    }

    fn relaunch(
        &mut self,
        id: TaskId,
        shared: Arc<Shared>,
        job: Job<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(run) = self.runs.get_mut(&id) {
            (run.shared, run.window) = (shared, window.window_handle());
        }
        self.launch(id, job, window, cx);
    }

    fn cancel(&mut self, id: TaskId, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.ledger.cancel(id) {
            return false;
        }
        if let Some(run) = self.runs.get_mut(&id) {
            run.job = None;
            dismiss_toast(&run.spec.key, window, cx);
            record(
                &run.spec.title,
                Tone::Neutral,
                Text::TaskCancelled.get(),
                window,
                cx,
            );
        }
        cx.notify();
        true
    }

    /// The outcome of a job that was still running: what to announce, and where.
    fn finish(
        &mut self,
        id: TaskId,
        outcome: &Outcome,
        cx: &mut Context<Self>,
    ) -> Option<(Rc<TaskSpec>, AnyWindowHandle, bool)> {
        if !self.ledger.settle(id, outcome) {
            return None;
        }
        cx.notify();
        let run = self.runs.get(&id)?;
        Some((run.spec.clone(), run.window, run.retry.is_some()))
    }

    /// Whether a running blocking job started in `window` wants the busy cursor.
    fn blocks(&self, window: AnyWindowHandle) -> bool {
        self.ledger.tasks.iter().any(|task| {
            task.blocking
                && task.state == TaskState::Running
                && self
                    .runs
                    .get(&task.id)
                    .is_some_and(|run| run.window == window)
        })
    }

    fn run_clock(&mut self, cx: &mut Context<Self>) {
        if self.clock.is_some() {
            return;
        }
        self.clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let more = this.update(cx, |this, cx| {
                    this.sync(cx);
                    let more = this.ledger.count(TaskState::Running) > 0;
                    if !more {
                        this.clock = None;
                    }
                    more
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for (id, run) in &self.runs {
            let (fraction, detail) = run.shared.read();
            changed |= self.ledger.report(*id, fraction, detail);
        }
        if changed {
            cx.notify();
        }
    }
}

/// The row's button: `Some(true)` cancels, `Some(false)` retries.
fn row_action(task: &TaskInfo) -> Option<bool> {
    match task.state {
        TaskState::Running => task.cancellable.then_some(true),
        TaskState::Failed | TaskState::Cancelled => task.retryable.then_some(false),
        TaskState::Done => None,
    }
}

fn settle(centre: &WeakEntity<TaskCentre>, id: TaskId, outcome: Outcome, cx: &mut App) {
    let finished = centre.update(cx, |centre, cx| centre.finish(id, &outcome, cx));
    let Ok(Some((spec, window, retryable))) = finished else {
        return;
    };
    window
        .update(cx, |_, window, cx| {
            announce(id, &spec, retryable, &outcome, window, cx)
        })
        .ok();
}

fn announce(
    id: TaskId,
    spec: &TaskSpec,
    retryable: bool,
    outcome: &Outcome,
    window: &mut Window,
    cx: &mut App,
) {
    let (tone, message) = match outcome {
        Ok(message) => (Tone::Success, message.clone()),
        Err(error) => (Tone::Danger, error.clone()),
    };
    if spec.finish_toast {
        let mut toast = Toast::new(tone, spec.title.clone(), message.clone()).key(spec.key.clone());
        if retryable && tone == Tone::Danger {
            toast = toast.action(Text::Retry.get(), move |window, cx| {
                retry_task(id, window, cx);
            });
        }
        toast.show(window, cx);
    } else {
        dismiss_toast(&spec.key, window, cx);
        record(&spec.title, tone, message.clone(), window, cx);
    }
    let os = spec
        .os_notification
        .unwrap_or_else(|| TaskSettings::get(cx).os_notifications);
    if os && !window.is_window_active() {
        cx.show_system_notification(SystemNotification {
            tag: spec.key.clone(),
            title: spec.title.clone(),
            body: message,
            actions: Vec::new(),
        });
    }
}

/// An entry in the notification history without a toast.
fn record(title: &SharedString, tone: Tone, message: SharedString, window: &Window, cx: &mut App) {
    if let Some(layer) = toast_layer(window, cx) {
        let record = ToastRecord {
            tone,
            title: title.clone(),
            message,
            at: Instant::now(),
        };
        layer.update(cx, |layer, cx| layer.record(record, cx));
    }
}

/// Shows the busy cursor over a window that started a blocking job.
struct TaskLayer {
    centre: Entity<TaskCentre>,
}

impl RootPlugin for TaskLayer {}

impl TaskLayer {
    fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let centre = task_centre(cx);
        cx.observe(&centre, |_, _, cx| cx.notify()).detach();
        Self { centre }
    }
}

impl Render for TaskLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.centre.read(cx).blocks(window.window_handle()) {
            return div().into_any_element();
        }
        // GPUI has no wait or progress cursor on any platform. "Not allowed"
        // is the nearest: it asks for a pause, where an arrow says nothing and
        // the copy, link and menu cursors promise an action.
        canvas(
            |_, _, _| (),
            |_, _, window, _| window.set_window_cursor_style(CursorStyle::OperationNotAllowed),
        )
        .absolute()
        .size_full()
        .into_any_element()
    }
}

/// The jobs, newest last as started, with Cancel, Retry and Clear finished.
pub struct TaskList {
    centre: Entity<TaskCentre>,
}

impl TaskList {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let centre = task_centre(cx);
        cx.observe(&centre, |_, _, cx| cx.notify()).detach();
        Self { centre }
    }

    fn row(&self, task: &TaskInfo, cx: &mut Context<Self>) -> AnyElement {
        let (id, key) = (task.id, task.id.0 as usize);
        let p = palette();
        let lead = match task.state {
            TaskState::Running => spinner().into_any_element(),
            TaskState::Done => tone_icon(Tone::Success).into_any_element(),
            TaskState::Failed => tone_icon(Tone::Danger).into_any_element(),
            TaskState::Cancelled => icon(Glyph::Blocked, theme::metrics().icon)
                .text_color(p.muted)
                .into_any_element(),
        };
        let detail = match (task.state, task.detail.is_empty()) {
            (TaskState::Cancelled, _) => Text::TaskCancelled.get(),
            (TaskState::Done, true) => Text::TaskDone.get(),
            _ => task.detail.clone(),
        };
        let running = task.state == TaskState::Running;
        let action = row_action(task).map(|cancel| {
            let button = if cancel {
                IconButton::new(("task-cancel", key), Glyph::Stop, Text::Cancel.get())
            } else {
                IconButton::new(("task-retry", key), Glyph::Reload, Text::Retry.get())
            };
            button
                .small()
                .on_click(cx.listener(move |_, _, window, cx| {
                    if cancel {
                        cancel_task(id, window, cx);
                    } else {
                        retry_task(id, window, cx);
                    }
                }))
        });
        let row = text::row()
            .items_start()
            .gap(px(theme::metrics().s8))
            .child(div().flex_none().pt(px(theme::metrics().s2)).child(lead))
            .child(
                text::column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(theme::metrics().s2))
                    .child(text::body(task.title.clone()))
                    .when(!detail.is_empty(), |this| {
                        let line = text::hint(detail);
                        let failed = task.state == TaskState::Failed;
                        this.child(
                            line.when(failed, |line| line.text_color(p.tone(Tone::Danger).text)),
                        )
                    })
                    .when_some(task.progress.filter(|_| running), |this, fraction| {
                        this.child(div().pt(px(theme::metrics().s4)).child(progress_bar(
                            ("task-progress", key),
                            task.title.clone(),
                            fraction,
                            Tone::Neutral,
                        )))
                    }),
            )
            .children(action);
        motion::present(row, ("task-row", key), theme::metrics().toast_travel, cx)
    }
}

impl Render for TaskList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tasks = self.centre.read(cx).tasks().to_vec();
        let any_finished = tasks.iter().any(|t| t.state != TaskState::Running);
        let rows: Vec<AnyElement> = tasks.iter().rev().map(|t| self.row(t, cx)).collect();
        text::column()
            .gap(px(theme::metrics().s8))
            .child(
                text::row()
                    .child(text::heading(Text::Tasks.get()))
                    .child(text::spacer())
                    .child(
                        Button::new("task-clear", Text::ClearFinished.get())
                            .ghost()
                            .small()
                            .disabled(!any_finished)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.centre
                                    .update(cx, |centre, cx| centre.clear_finished(cx))
                            })),
                    ),
            )
            .when(rows.is_empty(), |this| {
                this.child(text::hint(Text::NoTasks.get()))
            })
            .children(rows)
    }
}

/// A status bar item: running count and overall progress, opening the task
/// list in a popover. Empty while the list is.
pub struct TaskStatus {
    centre: Entity<TaskCentre>,
    list: Entity<TaskList>,
}

impl TaskStatus {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let centre = task_centre(cx);
        cx.observe(&centre, |_, _, cx| cx.notify()).detach();
        Self {
            centre,
            list: cx.new(TaskList::new),
        }
    }
}

impl Render for TaskStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let centre = self.centre.read(cx);
        let (running, failed, progress) = (centre.running(), centre.failed(), centre.progress());
        if centre.tasks().is_empty() {
            return div().into_any_element();
        }
        let label = if running > 0 {
            Text::TasksRunning.fill(&[("count", &running)])
        } else if failed > 0 {
            Text::TasksFailed.fill(&[("count", &failed)])
        } else {
            Text::Tasks.get()
        };
        let lead = if running > 0 {
            spinner().into_any_element()
        } else if failed > 0 {
            tone_icon(Tone::Danger).into_any_element()
        } else {
            tone_icon(Tone::Success).into_any_element()
        };
        text::row()
            .flex_none()
            .gap(px(theme::metrics().s6))
            .child(lead)
            .child(
                popover(
                    "task-status",
                    Button::new("task-status-trigger", label).ghost().small(),
                )
                .anchor(Anchor::BottomRight)
                .w(px(theme::metrics().task_popover))
                .child(self.list.clone()),
            )
            .when_some(progress.filter(|_| running > 0), |this, fraction| {
                this.child(div().w(px(theme::metrics().task_bar)).child(progress_bar(
                    "task-status-progress",
                    Text::Tasks.get(),
                    fraction,
                    Tone::Neutral,
                )))
            })
            .into_any_element()
    }
}

/// A [`TaskStatus`] to place in a status bar; keep the entity in your view.
pub fn task_status(cx: &mut App) -> Entity<TaskStatus> {
    cx.new(TaskStatus::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(key: &'static str) -> TaskSpec {
        TaskSpec::new(key, key).cancellable(true)
    }

    fn states(ledger: &Ledger) -> Vec<TaskState> {
        ledger.tasks.iter().map(|t| t.state).collect()
    }

    #[test]
    fn a_job_moves_through_its_states() {
        use TaskState::*;
        // (retryable, steps: action, accepted, state after)
        type Step = fn(&mut Ledger, TaskId) -> bool;
        type Case = (bool, Vec<(Step, bool, TaskState)>);
        let cases: [Case; 4] = [
            (
                false,
                vec![(|l, i| l.settle(i, &Ok("done".into())), true, Done)],
            ),
            (
                true,
                vec![
                    (|l, i| l.settle(i, &Err("no".into())), true, Failed),
                    (|l, i| l.restart(i), true, Running),
                    (|l, i| l.settle(i, &Ok("done".into())), true, Done),
                    (|l, i| l.restart(i), false, Done),
                ],
            ),
            (
                false,
                vec![
                    (|l, i| l.settle(i, &Err("no".into())), true, Failed),
                    (|l, i| l.restart(i), false, Failed),
                ],
            ),
            (
                true,
                vec![
                    (|l, i| l.cancel(i), true, Cancelled),
                    (|l, i| l.settle(i, &Ok("late".into())), false, Cancelled),
                    (|l, i| l.restart(i), true, Running),
                    (|l, i| l.cancel(i), true, Cancelled),
                ],
            ),
        ];
        for (at, (retryable, steps)) in cases.into_iter().enumerate() {
            let mut ledger = Ledger::default();
            let (id, _) = ledger.begin(&spec("job"), retryable);
            for (step, (act, accepted, expected)) in steps.into_iter().enumerate() {
                assert_eq!(act(&mut ledger, id), accepted, "case {at} step {step}");
                assert_eq!(ledger.tasks[0].state, expected, "case {at} step {step}");
            }
        }
    }

    #[test]
    fn a_row_offers_only_an_action_that_works() {
        use TaskState::*;
        let mut ledger = Ledger::default();
        ledger.begin(&spec("job"), false);
        let task = &mut ledger.tasks[0];
        // (state, cancellable, retryable, action: Some(true) cancels)
        for (state, cancellable, retryable, expected) in [
            (Running, true, true, Some(true)),
            (Running, false, true, None),
            (Running, false, false, None),
            (Failed, false, true, Some(false)),
            (Cancelled, true, true, Some(false)),
            (Failed, true, false, None),
            (Done, true, true, None),
        ] {
            (task.state, task.cancellable, task.retryable) = (state, cancellable, retryable);
            assert_eq!(
                row_action(task),
                expected,
                "{state:?} {cancellable} {retryable}"
            );
        }
    }

    #[test]
    fn only_cancellable_running_jobs_cancel() {
        let mut ledger = Ledger::default();
        let (fixed, _) = ledger.begin(&TaskSpec::new("fixed", "fixed"), false);
        assert!(!ledger.cancel(fixed));
        assert_eq!(states(&ledger), [TaskState::Running]);
    }

    #[test]
    fn a_keyed_job_replaces_its_namesake_in_place() {
        let mut ledger = Ledger::default();
        let (first, _) = ledger.begin(&spec("a"), false);
        ledger.begin(&spec("b"), false);
        let (again, replaced) = ledger.begin(&spec("a"), false);
        assert_eq!(replaced, Some(first));
        assert_ne!(first, again);
        assert_eq!(ledger.tasks.len(), 2);
        assert_eq!(ledger.tasks[0].id, again);
    }

    #[test]
    fn overall_progress_never_moves_back_when_a_job_starts() {
        enum Step {
            Start(&'static str),
            Report(&'static str, Option<f32>),
            Settle(&'static str),
            Cancel(&'static str),
        }
        use Step::*;
        // Each step and the overall progress after it.
        let script = [
            (Start("a"), None),
            (Report("a", None), None),
            (Report("a", Some(0.5)), Some(0.5)),
            (Report("a", Some(0.3)), Some(0.5)),
            (Start("b"), Some(0.5)),
            (Report("b", Some(0.5)), Some(0.625)),
            (Report("a", Some(1.)), Some(0.875)),
            (Settle("a"), Some(0.875)),
            (Start("c"), Some(0.875)),
            (Cancel("c"), Some(0.9375)),
            (Settle("b"), None),
            (Start("a"), None),
            (Report("a", Some(0.2)), Some(0.2)),
            (Start("a"), Some(0.2)),
            (Report("a", Some(1.5)), Some(1.)),
        ];
        let mut ledger = Ledger::default();
        let id = |ledger: &Ledger, key| ledger.tasks.iter().find(|t| t.key == key).unwrap().id;
        for (at, (step, expected)) in script.into_iter().enumerate() {
            match step {
                Start(key) => _ = ledger.begin(&spec(key), false),
                Report(key, fraction) => _ = ledger.report(id(&ledger, key), fraction, None),
                Settle(key) => _ = ledger.settle(id(&ledger, key), &Ok("".into())),
                Cancel(key) => _ = ledger.cancel(id(&ledger, key)),
            }
            let got = ledger.overall();
            assert!(
                got.zip(expected).is_none_or(|(a, b)| (a - b).abs() < 1e-6)
                    && got.is_some() == expected.is_some(),
                "step {at}: {got:?} vs {expected:?}"
            );
        }
    }

    #[test]
    fn clearing_keeps_only_running_jobs() {
        let mut ledger = Ledger::default();
        let (done, _) = ledger.begin(&spec("a"), false);
        let (running, _) = ledger.begin(&spec("b"), false);
        ledger.settle(done, &Ok("".into()));
        assert_eq!(ledger.clear_finished(), [done]);
        assert_eq!(
            ledger.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
            [running]
        );
    }

    #[test]
    fn progress_reports_change_only_while_running() {
        let mut ledger = Ledger::default();
        let (id, _) = ledger.begin(&spec("a"), false);
        assert!(ledger.report(id, Some(0.5), None));
        assert!(!ledger.report(id, Some(0.5), None), "unchanged");
        assert!(ledger.report(id, Some(0.5), Some("Sheet 2".into())));
        ledger.settle(id, &Err("no".into()));
        assert!(!ledger.report(id, Some(0.9), None), "finished");
    }
}
