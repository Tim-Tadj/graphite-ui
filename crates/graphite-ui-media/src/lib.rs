//! Video for graphite-ui without a decoder: the application implements
//! [`VideoSource`] over its own (ffmpeg, the OS media stack, GStreamer), and
//! [`VideoPlayer`] paces, draws and controls it. [`TestPattern`] is a source
//! that needs no codec.
mod decode;
mod glyph;
mod pacing;
mod pattern;
mod player;
mod scrub;
mod source;

pub use glyph::MediaGlyph;
pub use pattern::TestPattern;
pub use player::{PlayerEvent, VideoPlayer, VideoPlayerState};
pub use source::{AudioSink, MediaError, MediaInfo, VideoFrame, VideoSource};
