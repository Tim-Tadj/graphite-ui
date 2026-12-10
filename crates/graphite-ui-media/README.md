# graphite-ui-media

Video for [`graphite-ui`](../graphite-ui) with no decoder bundled: the
application implements `VideoSource` over ffmpeg, the OS media stack or
GStreamer, and the player does the rest. Screenshot and parts:
[catalogue](../../docs/components/media.md); usage and a decoder recipe:
[guide](../../docs/guides/video.md). Licensed `MIT OR Apache-2.0`.

## Parts

```mermaid
flowchart LR
    app[application decoder] -->|implements| source[VideoSource]
    source -->|BGRA frames + pts| thread[decoder thread<br/>queue of frames ahead]
    thread -->|due frame at the clock| state[VideoPlayerState<br/>clock, volume, fit]
    state --> player[VideoPlayer<br/>picture, scrubber, controls]
    state -->|play, seek, volume| sink[AudioSink]
    state -->|PlayerEvent| host[application view]
```

- **`VideoSource`** opens, seeks and returns frames; it runs on a thread of
  its own, so it may block. **`TestPattern`** is one that needs no codec.
- **The queue** keeps a few frames decoded ahead. A seek bumps a generation
  so a frame decoded for the old position is discarded.
- **The clock** starts when a frame for the position is on screen; each tick
  shows the frame it has reached and drops the ones it has passed.
- **`VideoPlayer`** is the element; **`VideoPlayerState`** owns the rest and
  stops the thread when dropped.

## Build, test, run

```powershell
cargo test --locked -p graphite-ui-media
cargo run --locked --release -p graphite-ui-media --example player
```
