# Video

`graphite-ui-media` plays video without bundling a decoder: the application
implements `VideoSource` over its own (ffmpeg, the OS media stack, GStreamer),
and `VideoPlayer` paces, draws and controls it. `TestPattern` is a source that
generates frames, so examples and tests run without a codec. Example:
[`examples/player.rs`](../../crates/graphite-ui-media/examples/player.rs).

![Player](../images/player-light.png)

## Which one

| Need | Use |
| --- | --- |
| A video with controls | `VideoPlayer` over a `VideoPlayerState` |
| Frames from a codec or the OS | Your own `VideoSource` |
| Sound that follows the player | Your own `AudioSink` |
| A stand-in video for tests and demos | `TestPattern` |

## Play a source

```rust
let source = TestPattern::new(Duration::from_secs(90)).with_audio(true);
let player = cx.new(|cx| VideoPlayerState::new(source, cx));
// in render:
VideoPlayer::new("player", &self.player).h(px(420.))
```

Register the volume icons once: `Assets::default().with(MediaGlyph::ASSETS)`.
The state opens the source on a thread of its own and decodes a few frames
ahead; the UI thread only draws. `VideoPlayerState::autoplay(false)` opens it
paused; with reduced motion on it always does. Subscribe to `PlayerEvent`
(`Opened`, `Ended`, `Failed`) to react, and drive it from commands with
`play`, `pause`, `toggle`, `seek`, `skip`, `set_volume`, `set_muted` and
`set_fit`.

## Controls

The band under the picture has play and pause, the time, a scrubber that shows
what is buffered, volume and mute (only when the source has audio), a fit mode
and fullscreen. Dragging the scrubber previews the time and seeks on release;
a live stream, which has no duration, shows no scrubber thumb.

| Input | Does |
| --- | --- |
| Click, Space | Play or pause |
| Double click, `f` | Toggle fullscreen (`Escape` leaves it) |
| Left, Right | Skip back or forward 5 seconds |
| Up, Down, `m` | Volume, mute |
| Home, End | Start, end |

Space and the arrows go to a focused control first; click the picture to give
them back to the player. The fit button cycles `Fit::Contain`, `Cover`, `Fill`,
`ScaleDown` and `Actual`. Fullscreen is the window's, so lay the player out
to fill the window when you want it to fill the screen.

## Plug in a decoder

Implement `VideoSource` over your decoder; it is called on the player's
thread, so blocking is fine. Sketch with `ffmpeg-next` (a dependency of
your application, never of this crate):

```rust
impl VideoSource for FfmpegSource {
    fn open(&mut self) -> Result<MediaInfo, MediaError> {
        // format::input(path), best video stream, its decoder, a scaler to BGRA
        Ok(MediaInfo { width, height, duration: Some(length), has_audio })
    }
    fn seek(&mut self, to: Duration) -> Result<(), MediaError> {
        // input.seek(micros, ..micros), then decoder.flush()
    }
    fn next_frame(&mut self) -> Result<Option<VideoFrame>, MediaError> {
        // read packets until a frame decodes, scale it, then:
        VideoFrame::new(pts, width, height, bgra_bytes).map(Some)
    }
}
```

`next_frame` returns frames in presentation order and `None` at the end. After
a `seek` it may start at the keyframe before the target; the player drops
what lies before it. A network source answers `buffered()` so the scrubber
shows its download. Errors from any call end up as `PlayerEvent::Failed` and
the failure state of the player.

## Sound

The player's clock is the master. An `AudioSink` receives `play`, `pause`,
`seek` and `set_volume` (zero while muted) on the UI thread and follows; it
decodes and plays the sound itself, typically from the same decoder as the
source. Attach it with `VideoPlayerState::new(source, cx).audio(sink)`.

## Timing

Each frame is shown when the clock reaches its time. A frame the clock has
passed because the decoder or the UI fell behind is dropped for the newest
due one, never queued; `dropped_frames()` counts them. After a seek the first
frame arrives is shown even if it lies ahead, so a paused player shows the
new position at once.
