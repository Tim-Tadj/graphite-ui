//! What an application implements to play video: the player never decodes.
use std::fmt;
use std::time::Duration;

/// Why a source could not open, seek or decode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaError(String);

impl MediaError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MediaError {}

impl From<&str> for MediaError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl From<String> for MediaError {
    fn from(message: String) -> Self {
        Self(message)
    }
}

/// What an opened source knows about its stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    /// `None` for a live stream: there is nothing to seek in.
    pub duration: Option<Duration>,
    /// Whether the player shows volume and mute.
    pub has_audio: bool,
}

/// One decoded picture, as the BGRA bytes GPUI uploads.
#[derive(Clone, Debug)]
pub struct VideoFrame {
    pub pts: Duration,
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, rows top to bottom, no padding.
    pub bgra: Vec<u8>,
}

impl VideoFrame {
    pub fn new(pts: Duration, width: u32, height: u32, bgra: Vec<u8>) -> Result<Self, MediaError> {
        let expected = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4));
        if expected != Some(bgra.len() as u64) {
            return Err(MediaError::new("a frame's bytes do not match its size"));
        }
        Ok(Self {
            pts,
            width,
            height,
            bgra,
        })
    }
}

/// A decoder, owned by the player on a thread of its own, so every call may
/// block. Frames come in presentation order.
pub trait VideoSource: Send + 'static {
    /// Called once, first.
    fn open(&mut self) -> Result<MediaInfo, MediaError>;

    /// Moves to `to`. Frames before it are dropped by the player, so a source
    /// may restart from the keyframe before it.
    fn seek(&mut self, to: Duration) -> Result<(), MediaError>;

    /// The next frame, or `None` at the end of the stream.
    fn next_frame(&mut self) -> Result<Option<VideoFrame>, MediaError>;

    /// How much of the stream is available, for the scrubber's buffered range.
    /// `None` takes the end of the frames decoded so far.
    fn buffered(&self) -> Option<Duration> {
        None
    }
}

/// The application's sound, told what the player does. The player's clock is
/// the master; the sink follows it. Called on the UI thread.
pub trait AudioSink {
    fn play(&mut self);
    fn pause(&mut self);
    fn seek(&mut self, to: Duration);
    /// `0.0` to `1.0`; `0.0` while muted.
    fn set_volume(&mut self, volume: f32);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_must_match_their_size_without_overflow() {
        for (width, height, len, ok) in [
            (2, 3, 24, true),
            (2, 3, 23, false),
            (1 << 31, 1 << 31, 0, false),
            (u32::MAX, u32::MAX, 4, false),
        ] {
            let frame = VideoFrame::new(Duration::ZERO, width, height, vec![0; len]);
            assert_eq!(frame.is_ok(), ok, "{width}x{height}");
        }
    }
}
