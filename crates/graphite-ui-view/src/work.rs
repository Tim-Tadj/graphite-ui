use graphite_ui::TaskProgress;
use graphite_ui::gpui_kit::{BackgroundExecutor, SharedString, Task};
use graphite_ui::strings::Text;
use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A cooperative stop flag, raised by whoever no longer wants the work.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What running work reads: its stop flag and the progress the task list shows.
#[derive(Clone, Default)]
pub struct JobContext {
    pub cancel: Cancel,
    pub progress: TaskProgress,
}

impl JobContext {
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// Work off the UI thread with progress, a result and cooperative cancel.
/// Awaiting it gives `None` when it was cancelled. Dropping the handle
/// cancels the work unless it was detached.
pub struct Job<T> {
    task: Option<Task<Option<T>>>,
    context: JobContext,
    detached: bool,
}

impl<T: Send + 'static> Job<T> {
    /// Runs `work` on `executor`, GPUI's background executor or one the application made.
    pub fn spawn(
        executor: &BackgroundExecutor,
        work: impl FnOnce(&JobContext) -> Option<T> + Send + 'static,
    ) -> Self {
        Self::spawn_with(executor, TaskProgress::default(), work)
    }
    /// As [`Self::spawn`], reporting through `progress`, such as the one
    /// `TaskSpec::run` hands its work.
    pub fn spawn_with(
        executor: &BackgroundExecutor,
        progress: TaskProgress,
        work: impl FnOnce(&JobContext) -> Option<T> + Send + 'static,
    ) -> Self {
        let context = JobContext {
            cancel: Cancel::default(),
            progress,
        };
        let inner = context.clone();
        let task = executor.spawn(async move {
            if inner.is_cancelled() {
                return None;
            }
            work(&inner).filter(|_| !inner.is_cancelled())
        });
        Self {
            task: Some(task),
            context,
            detached: false,
        }
    }

    /// As a `graphite_ui::Job` for `TaskSpec::run_once` or `toast_job`: the
    /// task centre's Cancel drops it, which cancels this work.
    pub fn into_tracked(self, executor: &BackgroundExecutor) -> Task<Result<T, SharedString>> {
        let job = self.into_future();
        executor.spawn(async move { job.await.ok_or_else(|| Text::TaskCancelled.get()) })
    }
}

impl<T> Job<T> {
    pub fn cancel(&self) {
        self.context.cancel.cancel();
    }
    pub fn is_cancelled(&self) -> bool {
        self.context.is_cancelled()
    }
    /// A flag that cancels this job, for whoever supersedes it.
    pub fn canceller(&self) -> Cancel {
        self.context.cancel.clone()
    }
    pub fn progress(&self) -> &TaskProgress {
        &self.context.progress
    }
    /// Lets the work run to its end without anyone awaiting it.
    pub fn detach(mut self) {
        self.detached = true;
        if let Some(task) = self.task.take() {
            task.detach();
        }
    }
}

impl<T: Send + 'static> IntoFuture for Job<T> {
    type Output = Option<T>;
    type IntoFuture = Pin<Box<dyn Future<Output = Option<T>> + Send>>;
    /// Awaiting keeps the job's cancel-on-drop.
    fn into_future(mut self) -> Self::IntoFuture {
        let guard = CancelOnDrop(self.context.cancel.clone());
        let task = self.task.take();
        self.detached = true;
        Box::pin(async move {
            let _guard = guard;
            match task {
                Some(task) => task.await,
                None => None,
            }
        })
    }
}

struct CancelOnDrop(Cancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        if !self.detached {
            self.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use graphite_ui::gpui_kit::TestAppContext;

    #[gpui::test]
    fn jobs_return_cancel_and_cancel_when_dropped(cx: &mut TestAppContext) {
        let executor = cx.executor();
        let done = Job::spawn(&executor, |cx| {
            cx.progress.set(1.);
            Some(42)
        });
        assert_eq!(
            cx.foreground_executor().block_test(done.into_future()),
            Some(42)
        );

        let cancelled = Job::spawn(&executor, |_| Some(1));
        cancelled.cancel();
        assert_eq!(
            cx.foreground_executor().block_test(cancelled.into_future()),
            None
        );

        let dropped = Job::spawn(&executor, |_| Some(1));
        let flag = dropped.canceller();
        drop(dropped);
        assert!(flag.is_cancelled());

        let detached = Job::spawn(&executor, |_| Some(1));
        let flag = detached.canceller();
        detached.detach();
        cx.run_until_parked();
        assert!(!flag.is_cancelled());

        let tracked = Job::spawn(&executor, |_| Some(7)).into_tracked(&executor);
        assert_eq!(cx.foreground_executor().block_test(tracked), Ok(7));
        let flag = {
            let job = Job::spawn(&executor, |_| Some(7));
            let flag = job.canceller();
            drop(job.into_tracked(&executor));
            flag
        };
        cx.run_until_parked();
        assert!(
            flag.is_cancelled(),
            "dropping the tracked task cancels the work"
        );
    }
}
