//! Showing frames against a clock: hold a frame that is early, drop one that
//! a newer frame has overtaken.
use crate::source::VideoFrame;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pace {
    Hold,
    Show,
    Drop,
}

/// What to do with the oldest queued frame at `clock`, given the frame after it.
fn pace(pts: Duration, next: Option<Duration>, clock: Duration) -> Pace {
    if pts > clock {
        Pace::Hold
    } else if next.is_some_and(|next| next <= clock) {
        Pace::Drop
    } else {
        Pace::Show
    }
}

/// The frame to show at `clock` and how many late ones were dropped for it.
/// With `first` (after opening or a seek) the oldest frame is shown even if it
/// lies ahead of the clock, since nothing is on screen yet.
pub fn due(
    queue: &mut VecDeque<VideoFrame>,
    clock: Duration,
    first: bool,
) -> (Option<VideoFrame>, usize) {
    let mut dropped = 0;
    while let Some(head) = queue.front() {
        let clock = if first { clock.max(head.pts) } else { clock };
        match pace(head.pts, queue.get(1).map(|next| next.pts), clock) {
            Pace::Hold => return (None, dropped),
            Pace::Show => return (queue.pop_front(), dropped),
            Pace::Drop => {
                queue.pop_front();
                dropped += 1;
            }
        }
    }
    (None, dropped)
}

/// The playback position: where it was set, plus the time it has run since.
#[derive(Default)]
pub struct Clock {
    base: Duration,
    since: Option<Instant>,
}

impl Clock {
    pub fn now(&self) -> Duration {
        self.base + self.since.map_or(Duration::ZERO, |since| since.elapsed())
    }

    pub fn set(&mut self, at: Duration) {
        self.base = at;
        self.since = None;
    }

    pub fn run(&mut self) {
        self.since.get_or_insert_with(Instant::now);
    }

    pub fn hold(&mut self) {
        self.set(self.now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(pts: &[u64]) -> VecDeque<VideoFrame> {
        pts.iter()
            .map(|ms| VideoFrame::new(Duration::from_millis(*ms), 0, 0, vec![]).unwrap())
            .collect()
    }

    #[test]
    fn a_frame_is_held_shown_or_dropped_by_the_clock() {
        // (queued pts, clock, first, shown pts, dropped, left in the queue)
        for (pts, clock, first, shown, dropped, left) in [
            (&[40][..], 10, false, None, 0, 1),
            (&[40], 40, false, Some(40), 0, 0),
            (&[40, 80], 50, false, Some(40), 0, 1),
            (&[40, 80], 100, false, Some(80), 1, 0),
            (&[40, 80, 120], 130, false, Some(120), 2, 0),
            (&[40, 80, 120], 90, false, Some(80), 1, 1),
            (&[], 90, false, None, 0, 0),
            (&[40, 80], 10, true, Some(40), 0, 1),
            (&[20, 40, 80], 50, true, Some(40), 1, 1),
        ] {
            let mut frames = queue(pts);
            let (frame, count) = due(&mut frames, Duration::from_millis(clock), first);
            let label = format!("{pts:?} at {clock}, first {first}");
            assert_eq!(frame.map(|f| f.pts.as_millis() as u64), shown, "{label}");
            assert_eq!((count, frames.len()), (dropped, left), "{label}");
        }
    }
}
