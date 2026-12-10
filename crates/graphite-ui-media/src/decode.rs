//! The decoder's thread: it keeps a few frames decoded ahead of the clock and
//! follows seeks, while the UI thread only takes frames out of the queue.
use crate::source::{MediaError, MediaInfo, VideoFrame, VideoSource};
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Decoded frames kept waiting for the clock.
const AHEAD: usize = 8;

#[derive(Default)]
pub struct Queue {
    pub opened: Option<Result<MediaInfo, MediaError>>,
    pub frames: VecDeque<VideoFrame>,
    /// The stream ended after the last queued frame.
    pub ended: bool,
    pub failed: Option<MediaError>,
    pub buffered: Option<Duration>,
    seek: Option<Duration>,
    /// Counts seeks, so a frame decoded for an earlier position is discarded.
    generation: u64,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Handle to the decoder thread; dropping it stops the thread.
pub struct Decoder(Arc<Shared>);

impl Decoder {
    pub fn spawn(source: Box<dyn VideoSource>) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let started = std::thread::Builder::new()
            .name("graphite-video".into())
            .spawn(move || run(source, &worker));
        if let Err(error) = started {
            shared.lock().failed = Some(MediaError::new(format!("no decoder thread: {error}")));
        }
        Self(shared)
    }

    pub fn lock(&self) -> MutexGuard<'_, Queue> {
        self.0.lock()
    }

    /// Tells the thread there is room in the queue.
    pub fn wake(&self) {
        self.0.wake.notify_all();
    }

    pub fn seek(&self, to: Duration) {
        let mut queue = self.0.lock();
        queue.frames.clear();
        queue.ended = false;
        queue.generation += 1;
        queue.seek = Some(to);
        self.wake();
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.0.lock().stop = true;
        self.wake();
    }
}

/// Reports a thread that ended without being asked to, such as by a panic.
struct Exit<'a>(&'a Shared);

impl Drop for Exit<'_> {
    fn drop(&mut self) {
        let mut queue = self.0.lock();
        if !queue.stop && queue.failed.is_none() {
            queue.failed = Some(MediaError::new("The decoder stopped unexpectedly."));
        }
    }
}

fn run(mut source: Box<dyn VideoSource>, shared: &Shared) {
    let _exit = Exit(shared);
    let opened = source.open();
    let usable = opened.is_ok();
    shared.lock().opened = Some(opened);
    if !usable {
        return;
    }
    loop {
        let mut queue = shared
            .wake
            .wait_while(shared.lock(), |q| {
                !q.stop && q.seek.is_none() && (q.ended || q.frames.len() >= AHEAD)
            })
            .unwrap_or_else(|e| e.into_inner());
        if queue.stop {
            return;
        }
        if let Some(to) = queue.seek.take() {
            drop(queue);
            let result = source.seek(to);
            if let Err(error) = result {
                shared.lock().failed = Some(error);
                return;
            }
            continue;
        }
        let generation = queue.generation;
        drop(queue);
        let result = source.next_frame();
        let buffered = source.buffered();
        let mut queue = shared.lock();
        if queue.generation != generation {
            continue;
        }
        queue.buffered = buffered;
        match result {
            Ok(Some(frame)) => queue.frames.push_back(frame),
            Ok(None) => queue.ended = true,
            Err(error) => {
                queue.failed = Some(error);
                return;
            }
        }
    }
}
