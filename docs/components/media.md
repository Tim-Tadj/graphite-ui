# Media

Pictures, a zooming viewer and a thumbnail grid; which to pick and how to wire
them: [media guide](../guides/media.md). Modules are under
[`crates/graphite-ui/src/media`](../../crates/graphite-ui/src/media).

![Media](../images/gallery/media-light.png)

Example: [`gallery/media.rs`](../../crates/graphite-ui/src/gallery/media.rs).
The gallery draws and encodes its sample pictures at run time.

| Component | For | Module |
| --- | --- | --- |
| `Image`, `Fit` | A picture with fit mode, radius and aspect ratio; themed loading, failure and placeholder states; GIF and WebP with a play and pause button. | [`image.rs`](../../crates/graphite-ui/src/media/image.rs) |
| `ImageSource` | Where a picture is: a path, bytes, a URL or a decoded image, decoded on a background thread. | [`source.rs`](../../crates/graphite-ui/src/media/source.rs) |
| `ImageViewer`, `ImageViewerState` | Wheel zoom about the pointer, pan, fit to window, 1:1, a zoom readout and hard pixels when magnified. | [`viewer.rs`](../../crates/graphite-ui/src/media/viewer.rs) |
| `ViewerBindings`, `Nav` | The one value that names the viewer's keys and buttons, and the commands they issue. | [`view.rs`](../../crates/graphite-ui/src/media/view.rs) |
| `ThumbnailGrid`, `ThumbnailGridState`, `ThumbnailItem`, `GridEvent` | A virtualised grid with lazily decoded thumbnails, captions and `Selection` by Ctrl and Shift click; `scroll_to`, pending items, an overlay per item and activation on one click. | [`grid.rs`](../../crates/graphite-ui/src/media/grid.rs) |

## Video

The optional `graphite-ui-media` crate plays video through a source the
application implements; no decoder is bundled. How to wire it:
[video guide](../guides/video.md). Modules are under
[`crates/graphite-ui-media/src`](../../crates/graphite-ui-media/src).

![Video player](../images/player-light.png)

Dark: [`player-dark.png`](../images/player-dark.png). Example:
[`examples/player.rs`](../../crates/graphite-ui-media/examples/player.rs).

| Component | For | Module |
| --- | --- | --- |
| `VideoPlayer`, `VideoPlayerState`, `PlayerEvent` | The picture with play and pause, a scrubber with its buffered range, time, volume, fit mode and fullscreen; the state owns the decoder thread and the clock and drops late frames. | [`player.rs`](../../crates/graphite-ui-media/src/player.rs) |
| `VideoSource`, `MediaInfo`, `VideoFrame`, `MediaError` | What the application implements over its decoder: open, duration, seek and BGRA frames with timestamps, off the UI thread. | [`source.rs`](../../crates/graphite-ui-media/src/source.rs) |
| `AudioSink` | The application's sound output, which follows play, pause, seeks and volume. | [`source.rs`](../../crates/graphite-ui-media/src/source.rs) |
| `TestPattern` | A source that generates colour bars, a moving square and a time readout, so demos and tests need no codec. | [`pattern.rs`](../../crates/graphite-ui-media/src/pattern.rs) |
| `MediaGlyph` | The speaker icons of the volume control; register `MediaGlyph::ASSETS` with `Assets`. | [`glyph.rs`](../../crates/graphite-ui-media/src/glyph.rs) |
