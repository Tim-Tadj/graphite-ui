use crate::quality::Quality;
use crate::space::ViewSpace;
use graphite_ui::gpui_kit::SharedString;

/// Playback time for animated views: a time, play and pause, and a rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    time: f64,
    rate: f64,
    playing: bool,
    revision: u64,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            time: 0.,
            rate: 1.,
            playing: false,
            revision: 0,
        }
    }
}

impl Clock {
    pub fn time(&self) -> f64 {
        self.time
    }
    pub fn rate(&self) -> f64 {
        self.rate
    }
    pub fn is_playing(&self) -> bool {
        self.playing
    }
    /// Bumped by every change, so a view can tell its clock moved.
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn play(&mut self) {
        self.set(|c| c.playing = true);
    }
    pub fn pause(&mut self) {
        self.set(|c| c.playing = false);
    }
    pub fn seek(&mut self, time: f64) {
        self.set(|c| c.time = time);
    }
    pub fn set_rate(&mut self, rate: f64) {
        self.set(|c| c.rate = rate);
    }
    /// Moves on by `dt` seconds of wall time when playing.
    pub fn advance(&mut self, dt: f64) {
        if self.playing && dt != 0. && self.rate != 0. {
            self.set(|c| c.time += dt * c.rate);
        }
    }
    fn set(&mut self, change: impl FnOnce(&mut Self)) {
        let before = (self.time, self.rate, self.playing);
        change(self);
        if before != (self.time, self.rate, self.playing) {
            self.revision += 1;
        }
    }
}

/// Runs before each plan and may change scene, pose and style through
/// `S::Cx`; returns `true` to ask for another frame.
pub trait FrameHook<S: ViewSpace> {
    fn before_plan(&mut self, clock: &Clock, cx: &mut S::Cx) -> bool;
}

/// Runs `hooks` in order; `true` when any wants another frame.
pub fn run_hooks<S: ViewSpace>(
    hooks: &mut [Box<dyn FrameHook<S>>],
    clock: &Clock,
    cx: &mut S::Cx,
) -> bool {
    hooks
        .iter_mut()
        .fold(false, |more, hook| hook.before_plan(clock, cx) | more)
}

/// What the zoom control, scale bar, statistics overlay and quality badge
/// read from a view.
pub trait ViewInfo {
    /// 1 is 100%.
    fn zoom(&self) -> f64;
    /// World units per pixel at the frame's centre, for a scale bar.
    fn units_per_pixel(&self) -> Option<f64> {
        None
    }
    fn quality(&self) -> Quality {
        Quality::default()
    }
    /// Labelled figures for a statistics overlay.
    fn stats(&self) -> Vec<(SharedString, SharedString)> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_moves_only_while_playing_and_counts_changes() {
        let mut clock = Clock::default();
        clock.advance(1.);
        assert_eq!((clock.time(), clock.revision()), (0., 0));
        clock.play();
        clock.set_rate(2.);
        clock.advance(0.5);
        clock.play();
        assert_eq!((clock.time(), clock.revision()), (1., 3));
        clock.pause();
        clock.seek(5.);
        clock.advance(1.);
        assert_eq!((clock.time(), clock.revision()), (5., 5));
    }

    #[test]
    fn every_hook_runs_and_any_can_ask_for_frames() {
        struct S;
        impl ViewSpace for S {
            type Pose = ();
            type Point = f64;
            type Pick = ();
            type Cx = Vec<f64>;
        }
        struct Until(f64);
        impl FrameHook<S> for Until {
            fn before_plan(&mut self, clock: &Clock, log: &mut Vec<f64>) -> bool {
                log.push(self.0);
                clock.time() < self.0
            }
        }
        let mut hooks: Vec<Box<dyn FrameHook<S>>> = vec![Box::new(Until(1.)), Box::new(Until(3.))];
        let mut clock = Clock::default();
        let mut log = Vec::new();
        for (time, more) in [(0., true), (2., true), (3., false)] {
            clock.seek(time);
            assert_eq!(run_hooks(&mut hooks, &clock, &mut log), more, "{time}");
        }
        assert_eq!(log.len(), 6);
    }
}
