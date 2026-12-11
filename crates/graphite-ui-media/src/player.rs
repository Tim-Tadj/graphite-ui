//! The player: the state that owns the decoder and the clock, and the element
//! that draws the picture with its controls.
use crate::decode::Decoder;
use crate::glyph::MediaGlyph;
use crate::pacing::{self, Clock};
use crate::scrub;
use crate::source::{AudioSink, MediaError, MediaInfo, VideoFrame, VideoSource};
use graphite_ui::gpui_kit::prelude::FluentBuilder;
use graphite_ui::gpui_kit::{
    App, Bounds, BoxShadow, Context, Corners, ElementId, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Refineable, RenderImage,
    RenderOnce, Role, StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div,
    point, px, relative,
};
use graphite_ui::strings::Text;
use graphite_ui::theme::{self, palette};
use graphite_ui::{
    Fit, Glyph, IconButton, Image, Slider, SliderEvent, SliderState, TextExt, motion, slider_state,
    text,
};
use image::RgbaImage;
use std::sync::Arc;
use std::time::Duration;

/// What an arrow key skips.
const SKIP_SECONDS: f32 = 5.;
const VOLUME_STEP: f32 = 0.1;
const FITS: [Fit; 5] = [
    Fit::Contain,
    Fit::Cover,
    Fit::Fill,
    Fit::ScaleDown,
    Fit::Actual,
];

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    /// The source opened; the stream's facts are known.
    Opened(MediaInfo),
    /// Playback reached the end and stopped.
    Ended,
    /// Opening or decoding failed; the player shows the reason.
    Failed(MediaError),
}

#[derive(Clone)]
enum Status {
    Opening,
    Ready(MediaInfo),
    Failed(MediaError),
}

/// A player's view state: keep it in your view and pass the same state to a
/// [`VideoPlayer`] each frame. Dropping it stops the decoder.
pub struct VideoPlayerState {
    decoder: Decoder,
    status: Status,
    autoplay: bool,
    playing: bool,
    /// A frame for the position just set is still to arrive.
    awaiting: bool,
    finished: bool,
    clock: Clock,
    shown: Option<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
    buffered: Duration,
    dropped: usize,
    fit: Fit,
    volume: f32,
    muted: bool,
    audio: Option<Box<dyn AudioSink>>,
    slider: Entity<SliderState>,
    track: Bounds<Pixels>,
    scrub: Option<Duration>,
    focus: FocusHandle,
    scrub_focus: FocusHandle,
}

impl EventEmitter<PlayerEvent> for VideoPlayerState {}

impl VideoPlayerState {
    /// Opens `source` on a thread of its own. It plays when it opens, unless
    /// [`Self::autoplay`] says otherwise or the system asks for reduced motion.
    pub fn new(source: impl VideoSource, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for image in this.retired.drain(..).chain(this.shown.take()) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let slider = slider_state(0., 1., 0.05, 1., cx);
        cx.subscribe(&slider, |this, _, event: &SliderEvent, cx| {
            if let SliderEvent::Change(value) = event {
                this.set_volume(value.end(), cx);
            }
        })
        .detach();
        Self {
            decoder: Decoder::spawn(Box::new(source)),
            status: Status::Opening,
            autoplay: true,
            playing: false,
            awaiting: true,
            finished: false,
            clock: Clock::default(),
            shown: None,
            retired: Vec::new(),
            buffered: Duration::ZERO,
            dropped: 0,
            fit: Fit::Contain,
            volume: 1.,
            muted: false,
            audio: None,
            slider,
            track: Bounds::default(),
            scrub: None,
            focus: cx.focus_handle(),
            scrub_focus: cx.focus_handle().tab_stop(true),
        }
    }

    /// Whether playback starts by itself once the source opens (the default).
    /// Reduced motion always opens paused.
    pub fn autoplay(mut self, autoplay: bool) -> Self {
        self.autoplay = autoplay;
        self
    }

    /// The application's sound output, which follows play, pause, seeks and volume.
    pub fn audio(mut self, sink: impl AudioSink + 'static) -> Self {
        self.audio = Some(Box::new(sink));
        self
    }

    pub fn info(&self) -> Option<MediaInfo> {
        match self.status {
            Status::Ready(info) => Some(info),
            _ => None,
        }
    }

    pub fn duration(&self) -> Option<Duration> {
        self.info().and_then(|info| info.duration)
    }

    pub fn position(&self) -> Duration {
        let now = self.clock.now();
        self.duration().map_or(now, |end| now.min(end))
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn fit(&self) -> Fit {
        self.fit
    }

    /// Frames dropped so far because the clock had overtaken them.
    pub fn dropped_frames(&self) -> usize {
        self.dropped
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn play(&mut self, cx: &mut Context<Self>) {
        if self.playing || self.info().is_none() {
            return;
        }
        if self.finished {
            self.seek(Duration::ZERO, cx);
        }
        self.playing = true;
        if !self.awaiting {
            self.clock.run();
        }
        if let Some(audio) = &mut self.audio {
            audio.play();
        }
        cx.notify();
    }

    pub fn pause(&mut self, cx: &mut Context<Self>) {
        if !self.playing {
            return;
        }
        self.playing = false;
        self.clock.hold();
        if let Some(audio) = &mut self.audio {
            audio.pause();
        }
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.playing {
            self.pause(cx);
        } else {
            self.play(cx);
        }
    }

    /// Moves to `to`, kept inside the stream. A live stream cannot seek.
    pub fn seek(&mut self, to: Duration, cx: &mut Context<Self>) {
        let Some(duration) = self.duration() else {
            return;
        };
        let to = to.min(duration);
        self.clock.set(to);
        self.awaiting = true;
        self.finished = false;
        self.decoder.seek(to);
        if let Some(audio) = &mut self.audio {
            audio.seek(to);
        }
        cx.notify();
    }

    /// Moves by `seconds`, negative to go back.
    pub fn skip(&mut self, seconds: f32, cx: &mut Context<Self>) {
        self.seek(scrub::skip(self.position(), seconds, self.duration()), cx);
    }

    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0., 1.);
        self.apply_volume(cx);
    }

    pub fn set_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        self.muted = muted;
        self.apply_volume(cx);
    }

    pub fn set_fit(&mut self, fit: Fit, cx: &mut Context<Self>) {
        self.fit = fit;
        cx.notify();
    }

    fn apply_volume(&mut self, cx: &mut Context<Self>) {
        let heard = if self.muted { 0. } else { self.volume };
        if let Some(audio) = &mut self.audio {
            audio.set_volume(heard);
        }
        cx.notify();
    }

    fn cycle_fit(&mut self, cx: &mut Context<Self>) {
        let at = FITS.iter().position(|fit| *fit == self.fit).unwrap_or(0);
        self.set_fit(FITS[(at + 1) % FITS.len()], cx);
    }

    fn fail(&mut self, error: MediaError, cx: &mut Context<Self>) {
        self.playing = false;
        self.clock.hold();
        if let Some(audio) = &mut self.audio {
            audio.pause();
        }
        self.status = Status::Failed(error.clone());
        cx.emit(PlayerEvent::Failed(error));
    }

    fn open(&mut self, info: MediaInfo, cx: &mut Context<Self>) {
        self.status = Status::Ready(info);
        self.playing = self.autoplay && !motion::reduced(cx);
        if self.playing
            && let Some(audio) = &mut self.audio
        {
            audio.play();
        }
        cx.emit(PlayerEvent::Opened(info));
    }

    /// Takes what the decoder has produced and shows the frame the clock is
    /// at. Called as the element renders, once per frame while anything moves.
    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Failed(_)) {
            return;
        }
        let (opened, failed) = {
            let mut queue = self.decoder.lock();
            (queue.opened.take(), queue.failed.clone())
        };
        match opened {
            Some(Ok(info)) => self.open(info, cx),
            Some(Err(error)) => return self.fail(error, cx),
            None => {}
        }
        if let Some(error) = failed {
            return self.fail(error, cx);
        }
        let Status::Ready(info) = self.status else {
            window.request_animation_frame();
            return;
        };

        let clock = self.clock.now();
        let (frame, dropped, drained, buffered) = {
            let mut queue = self.decoder.lock();
            let (frame, dropped) = pacing::due(&mut queue.frames, clock, self.awaiting);
            let buffered = queue
                .buffered
                .or_else(|| queue.frames.back().map(|f| f.pts));
            (
                frame,
                dropped,
                queue.ended && queue.frames.is_empty(),
                buffered,
            )
        };
        if dropped > 0 || frame.is_some() {
            self.decoder.wake();
        }
        self.dropped += dropped;
        self.buffered = buffered.unwrap_or(self.buffered);
        let shown = frame.is_some_and(|frame| self.show(frame));
        if self.awaiting && (shown || drained) {
            self.awaiting = false;
            if self.playing {
                self.clock.run();
            }
        }
        if self.playing && drained && !self.awaiting && info.duration.is_none_or(|end| clock >= end)
        {
            self.playing = false;
            self.finished = true;
            self.clock.set(info.duration.unwrap_or(clock));
            if let Some(audio) = &mut self.audio {
                audio.pause();
            }
            cx.emit(PlayerEvent::Ended);
        }
        if self.playing || self.awaiting {
            window.request_animation_frame();
        }
    }

    fn show(&mut self, frame: VideoFrame) -> bool {
        let Some(pixels) = RgbaImage::from_raw(frame.width, frame.height, frame.bgra) else {
            return false;
        };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
        self.retired.extend(self.shown.replace(image));
        true
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        if let Some(image) = &self.shown {
            let placed = self.fit.object_fit().get_bounds(bounds, image.size(0));
            let _ = window.paint_image(bounds, placed, Corners::default(), image.clone(), 0, false);
        }
        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
    }

    fn scrub_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(duration) = self.duration() else {
            return;
        };
        let track = self.track;
        let at = scrub::fraction(x.into(), track.origin.x.into(), track.size.width.into());
        self.scrub = Some(scrub::time_at(at, duration));
        cx.notify();
    }

    fn end_scrub(&mut self, cx: &mut Context<Self>) {
        if let Some(to) = self.scrub.take() {
            self.seek(to, cx);
        }
    }

    /// Returns whether `key` was a player key. Space, arrows, Home and End
    /// are left to a focused control unless `own` says the player has focus.
    fn key(&mut self, key: &str, own: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let end = self.duration().unwrap_or_default();
        match key {
            "f" => window.toggle_fullscreen(),
            "escape" if window.is_fullscreen() => window.toggle_fullscreen(),
            "m" => self.set_muted(!self.muted, cx),
            "space" if own => self.toggle(cx),
            "left" if own => self.skip(-SKIP_SECONDS, cx),
            "right" if own => self.skip(SKIP_SECONDS, cx),
            "up" if own => self.set_volume(self.volume + VOLUME_STEP, cx),
            "down" if own => self.set_volume(self.volume - VOLUME_STEP, cx),
            "home" if own => self.seek(Duration::ZERO, cx),
            "end" if own => self.seek(end, cx),
            _ => return false,
        }
        true
    }
}

/// A video with a play button, a scrubber showing what is buffered, the time,
/// volume when the source has sound, a fit mode and fullscreen. Click
/// toggles play, a double click fullscreen. Keys: Space, Left and Right
/// (5 s), Up and Down (volume), Home and End, `f`, `m`.
#[derive(IntoElement)]
pub struct VideoPlayer {
    id: ElementId,
    state: Entity<VideoPlayerState>,
    style: StyleRefinement,
}

impl VideoPlayer {
    pub fn new(id: impl Into<ElementId>, state: &Entity<VideoPlayerState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            style: StyleRefinement::default(),
        }
    }
}

impl Styled for VideoPlayer {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

fn fit_name(fit: Fit) -> Text {
    match fit {
        Fit::Contain => Text::FitContain,
        Fit::Cover => Text::FitCover,
        Fit::Fill => Text::FitFill,
        Fit::ScaleDown => Text::FitScaleDown,
        Fit::Actual => Text::FitActual,
    }
}

/// The scrubber: a hairline track, the buffered range, the played part and a
/// thumb. It records its bounds for the state, which turns the pointer into time.
/// Focused, it takes the player's seek keys.
fn scrubber(
    id: &ElementId,
    state: &Entity<VideoPlayerState>,
    focus: &FocusHandle,
    (position, duration): (Duration, Option<Duration>),
    loaded: f32,
) -> impl IntoElement {
    let (m, p) = (theme::metrics(), palette());
    let (bounds, down) = (state.clone(), state.clone());
    let enabled = duration.is_some();
    let played = duration.map_or(0., |end| scrub::fraction_of(position, end));
    div()
        .id((id.clone(), "scrub"))
        .role(Role::Slider)
        .aria_label(Text::VideoSeek.get())
        .aria_value(scrub::clock_text(position, duration))
        .aria_numeric_value(position.as_secs_f64())
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(duration.unwrap_or_default().as_secs_f64())
        .when(enabled, |track| {
            track.track_focus(focus).focus_visible(|style| {
                style.shadow(vec![BoxShadow {
                    color: palette().accent.opacity(palette().alpha.focus_ring),
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(theme::metrics().s2),
                    inset: false,
                }])
            })
        })
        .relative()
        .flex_1()
        .h(px(m.control))
        .when(enabled, |track| track.cursor_pointer())
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |_, area, _, cx| bounds.update(cx, |state, _| state.track = area),
            )
            .absolute()
            .size_full(),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px((m.control - m.progress_bar) / 2.))
                .h(px(m.progress_bar))
                .rounded_full()
                .overflow_hidden()
                .bg(p.border)
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative(loaded))
                        .bg(p.border_strong),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(relative(played))
                        .bg(p.accent),
                ),
        )
        .when(enabled, |track| {
            track.child(
                div()
                    .absolute()
                    .top(px((m.control - m.s12) / 2.))
                    .left(relative(played))
                    .ml(px(-m.s12 / 2.))
                    .size(px(m.s12))
                    .rounded_full()
                    .bg(p.accent),
            )
        })
        .when(enabled, |track| {
            track.on_mouse_down(MouseButton::Left, move |event, _, cx| {
                down.update(cx, |state, cx| state.scrub_to(event.position.x, cx));
            })
        })
}

impl RenderOnce for VideoPlayer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (m, p) = (theme::metrics(), palette());
        let (id, state) = (self.id, self.state);
        state.update(cx, |state, cx| state.tick(window, cx));
        let volume = state.read(cx).volume;
        let slider = state.read(cx).slider.clone();
        if (slider.read(cx).value().end() - volume).abs() > 1e-3 {
            slider.update(cx, |slider, cx| slider.set_value(volume, window, cx));
        }
        let (status, playing, fit, muted, focus, scrub_focus, position, buffered) = {
            let state = state.read(cx);
            let position = state.scrub.unwrap_or_else(|| state.position());
            let (focus, scrub_focus) = (state.focus.clone(), state.scrub_focus.clone());
            let (status, playing) = (state.status.clone(), state.playing);
            (
                status,
                playing,
                state.fit,
                state.muted,
                focus,
                scrub_focus,
                position,
                state.buffered,
            )
        };
        let info = match &status {
            Status::Ready(info) => Some(*info),
            _ => None,
        };
        let duration = info.and_then(|info| info.duration);

        let surface = match &status {
            Status::Ready(_) => {
                let target = state.clone();
                div().absolute().inset_0().child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, cx| {
                            target.update(cx, |state, _| state.paint(bounds, window));
                        },
                    )
                    .size_full(),
                )
            }
            Status::Opening => div()
                .absolute()
                .inset_0()
                .child(Image::loading((id.clone(), "wait")).size_full().radius(0.)),
            Status::Failed(error) => div().absolute().inset_0().child(
                Image::failed((id.clone(), "error"), error.to_string())
                    .size_full()
                    .radius(0.),
            ),
        };
        let (clicks, grab) = (state.clone(), focus.clone());
        let viewport = div()
            .id((id.clone(), "viewport"))
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(p.sunken)
            .child(surface)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&grab, cx)
            })
            .on_click(move |event, window, cx| {
                clicks.update(cx, |state, cx| state.toggle(cx));
                if event.click_count() == 2 {
                    window.toggle_fullscreen();
                }
            });

        let toggle = {
            let target = state.clone();
            let (glyph, label) = if playing {
                (Glyph::Pause, Text::VideoPause)
            } else {
                (Glyph::Run, Text::VideoPlay)
            };
            IconButton::new((id.clone(), "play"), glyph, label.get())
                .small()
                .disabled(info.is_none())
                .on_click(move |_, _, cx| target.update(cx, |state, cx| state.toggle(cx)))
        };
        let readout = {
            let now = scrub::clock_text(position, duration);
            let total = duration.map(|end| format!(" / {}", scrub::clock_text(end, duration)));
            text::mono(format!("{now}{}", total.unwrap_or_default()))
                .tabular()
                .muted()
                .flex_none()
        };
        let volume_controls = info.is_some_and(|info| info.has_audio).then(|| {
            let (mute, glyph) = (
                state.clone(),
                if muted || volume == 0. {
                    MediaGlyph::Muted
                } else {
                    MediaGlyph::Volume
                },
            );
            let label = if muted {
                Text::VideoUnmute
            } else {
                Text::VideoMute
            };
            text::row()
                .gap(px(m.s2))
                .child(
                    IconButton::new((id.clone(), "mute"), glyph, label.get())
                        .small()
                        .on_click(move |_, _, cx| {
                            mute.update(cx, |state, cx| state.set_muted(!state.muted, cx))
                        }),
                )
                .child(
                    div()
                        .w(px(m.readout * 2.))
                        .child(Slider::new(&slider, Text::VideoVolume.get())),
                )
        });
        let fit_button = {
            let target = state.clone();
            let label = Text::VideoFit.fill(&[("mode", &fit_name(fit).get())]);
            IconButton::new((id.clone(), "fit"), Glyph::ZoomFit, label)
                .small()
                .on_click(move |_, _, cx| target.update(cx, |state, cx| state.cycle_fit(cx)))
        };
        let fullscreen = {
            let (glyph, label) = if window.is_fullscreen() {
                (Glyph::Collapse, Text::VideoExitFullscreen)
            } else {
                (Glyph::Expand, Text::VideoFullscreen)
            };
            IconButton::new((id.clone(), "fullscreen"), glyph, label.get())
                .small()
                .on_click(|_, window, _| window.toggle_fullscreen())
        };

        let loaded = duration.map_or(0., |end| scrub::fraction_of(buffered.max(position), end));
        let bar = text::row()
            .flex_none()
            .h(px(m.control))
            .px(px(m.s8))
            .gap(px(m.s8))
            .border_t_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(toggle)
            .child(readout)
            .child(scrubber(
                &id,
                &state,
                &scrub_focus,
                (position, duration),
                loaded,
            ))
            .children(volume_controls)
            .child(fit_button)
            .child(fullscreen);

        let (moving, releasing, leaving, keys) =
            (state.clone(), state.clone(), state.clone(), state.clone());
        let (focused, scrubbing) = (focus.clone(), scrub_focus.clone());
        let mut root = div()
            .id(id)
            .role(Role::Group)
            .flex()
            .flex_col()
            .min_h_0()
            .track_focus(&focus)
            .focus_visible(|style| style.border_color(palette().accent))
            .on_mouse_move(move |event, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    moving.update(cx, |state, cx| {
                        if state.scrub.is_some() {
                            state.scrub_to(event.position.x, cx);
                        }
                    });
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                releasing.update(cx, |state, cx| state.end_scrub(cx));
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                leaving.update(cx, |state, cx| state.end_scrub(cx));
            })
            .on_key_down(move |event, window, cx| {
                let key = &event.keystroke;
                let modifiers = key.modifiers;
                if modifiers.control || modifiers.alt || modifiers.platform {
                    return;
                }
                let own = focused.is_focused(window) || scrubbing.is_focused(window);
                let handled = keys.update(cx, |state, cx| state.key(&key.key, own, window, cx));
                if handled {
                    cx.stop_propagation();
                }
            });
        root.style().refine(&self.style);
        root.child(viewport).child(bar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestPattern;
    use graphite_ui::gpui_kit::{self, AppContext, TestAppContext};
    use graphite_ui::testing;

    struct Broken;

    impl VideoSource for Broken {
        fn open(&mut self) -> Result<MediaInfo, MediaError> {
            Ok(MediaInfo {
                width: 16,
                height: 9,
                duration: None,
                has_audio: true,
            })
        }
        fn seek(&mut self, _: Duration) -> Result<(), MediaError> {
            Ok(())
        }
        fn next_frame(&mut self) -> Result<Option<VideoFrame>, MediaError> {
            Err(MediaError::new("decode failed"))
        }
    }

    struct Sink(std::sync::Arc<std::sync::atomic::AtomicBool>);

    impl AudioSink for Sink {
        fn play(&mut self) {}
        fn pause(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        fn seek(&mut self, _: Duration) {}
        fn set_volume(&mut self, _: f32) {}
    }

    #[gpui_kit::test]
    fn a_decode_error_pauses_the_audio(cx: &mut TestAppContext) {
        let paused = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sink = Sink(paused.clone());
        let state = cx.update(|cx| cx.new(|cx| VideoPlayerState::new(Broken, cx).audio(sink)));
        let shown = state.clone();
        let mut window = testing::open_element(cx, move |_, _| VideoPlayer::new("player", &shown));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !paused.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline, "the audio pauses");
            std::thread::sleep(Duration::from_millis(10));
            window.draw();
        }
    }

    #[gpui_kit::test]
    fn tab_reaches_the_seek_slider_and_right_seeks(cx: &mut TestAppContext) {
        let source = TestPattern::new(Duration::from_secs(60)).size(16, 9);
        let state = cx.update(|cx| cx.new(|cx| VideoPlayerState::new(source, cx).autoplay(false)));
        let shown = state.clone();
        let mut window = testing::open_element(cx, move |_, _| VideoPlayer::new("player", &shown));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while window.update(|_, cx| state.read(cx).duration().is_none()) {
            assert!(std::time::Instant::now() < deadline, "the pattern opens");
            std::thread::sleep(Duration::from_millis(10));
            window.draw();
        }
        let scrubbing = |window: &mut testing::TestWindow<_>| {
            window.update(|window, cx| state.read(cx).scrub_focus.is_focused(window))
        };
        for _ in 0..8 {
            if scrubbing(&mut window) {
                break;
            }
            window.update(|window, cx| window.focus_next(cx));
            window.draw();
        }
        assert!(scrubbing(&mut window), "Tab reaches the seek slider");
        window.press("right");
        let position = window.update(|_, cx| state.read(cx).position());
        assert_eq!(position, Duration::from_secs(5), "Right seeks");
    }
}
