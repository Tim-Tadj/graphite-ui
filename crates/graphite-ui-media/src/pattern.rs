//! A video made of arithmetic: colour bars, a bouncing square, a progress
//! strip and a time readout, so seeking and pacing can be seen without a codec.
use crate::source::{MediaError, MediaInfo, VideoFrame, VideoSource};
use std::time::Duration;

/// Colour bars are the test signal, not interface colours.
const BARS: [[u8; 3]; 8] = [
    [235, 235, 235],
    [235, 235, 16],
    [16, 235, 235],
    [16, 235, 16],
    [235, 16, 235],
    [235, 16, 16],
    [16, 16, 235],
    [16, 16, 16],
];
const INK: [u8; 3] = [255, 255, 255];
const SHADE: [u8; 3] = [0, 0, 0];
/// The bouncing square crosses the picture this many times a second.
const SWEEPS_PER_SECOND: f64 = 0.4;
const GLYPH_ROWS: usize = 5;
const GLYPHS: [[u8; GLYPH_ROWS]; 12] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b000, 0b010, 0b000, 0b010, 0b000],
    [0b000, 0b000, 0b000, 0b000, 0b010],
];

/// A procedural [`VideoSource`] that needs no decoder, for examples, tests and
/// trying the player.
pub struct TestPattern {
    width: u32,
    height: u32,
    fps: u32,
    duration: Duration,
    audio: bool,
    next: u64,
    backdrop: Vec<u8>,
}

impl TestPattern {
    /// 640 by 360 at 30 frames a second.
    pub fn new(duration: Duration) -> Self {
        Self {
            width: 640,
            height: 360,
            fps: 30,
            duration,
            audio: false,
            next: 0,
            backdrop: Vec::new(),
        }
    }

    pub fn size(mut self, width: u32, height: u32) -> Self {
        (self.width, self.height) = (width.max(16), height.max(16));
        self
    }

    pub fn fps(mut self, fps: u32) -> Self {
        self.fps = fps.max(1);
        self
    }

    /// Claims a sound track, so the player shows volume and mute.
    pub fn with_audio(mut self, audio: bool) -> Self {
        self.audio = audio;
        self
    }

    fn backdrop(&self) -> Vec<u8> {
        let (width, height) = (self.width as usize, self.height as usize);
        let mut bgra = vec![255; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let rgb = if y < height * 2 / 3 {
                    BARS[x * BARS.len() / width]
                } else {
                    [(x * 255 / width) as u8; 3]
                };
                put(&mut bgra, width, x, y, rgb);
            }
        }
        bgra
    }

    fn paint(&self, t: Duration) -> Vec<u8> {
        let (width, height) = (self.width as usize, self.height as usize);
        let mut bgra = self.backdrop.clone();

        let strip = (height / 36).max(1);
        let filled =
            (width as f64 * t.as_secs_f64() / self.duration.as_secs_f64().max(1e-3)) as usize;
        fill(&mut bgra, width, (0, height - strip, width, strip), SHADE);
        fill(
            &mut bgra,
            width,
            (0, height - strip, filled.min(width), strip),
            INK,
        );

        let side = height / 8;
        let sweep = (t.as_secs_f64() * SWEEPS_PER_SECOND).fract();
        let along = 1. - (2. * sweep - 1.).abs();
        let x = ((width - side) as f64 * along) as usize;
        let y = height / 3 - side / 2;
        fill(&mut bgra, width, (x, y, side, side), SHADE);
        fill(
            &mut bgra,
            width,
            (x + side / 8, y + side / 8, side * 3 / 4, side * 3 / 4),
            INK,
        );

        let tenths = t.as_millis() / 100;
        let text = format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10);
        let scale = (height / 24).max(1);
        let (backing, margin) = (text.len() * 4 * scale + scale, scale * 2);
        let (left, top) = (
            width.saturating_sub(backing) / 2,
            height * 2 / 3 - GLYPH_ROWS * scale - margin * 2,
        );
        fill(
            &mut bgra,
            width,
            (left, top, backing, GLYPH_ROWS * scale + margin),
            SHADE,
        );
        for (index, ch) in text.chars().enumerate() {
            let glyph = GLYPHS[ch
                .to_digit(10)
                .map_or(if ch == ':' { 10 } else { 11 }, |d| d as usize)];
            for (row, bits) in glyph.iter().enumerate() {
                for column in 0..3 {
                    if bits >> (2 - column) & 1 == 1 {
                        let at = (
                            left + scale + (index * 4 + column) * scale,
                            top + margin / 2 + row * scale,
                        );
                        fill(&mut bgra, width, (at.0, at.1, scale, scale), INK);
                    }
                }
            }
        }
        bgra
    }
}

fn put(bgra: &mut [u8], width: usize, x: usize, y: usize, [r, g, b]: [u8; 3]) {
    let at = (y * width + x) * 4;
    bgra[at..at + 3].copy_from_slice(&[b, g, r]);
}

/// Fills `(x, y, width, height)`, clipped to the picture.
fn fill(bgra: &mut [u8], stride: usize, (x, y, w, h): (usize, usize, usize, usize), rgb: [u8; 3]) {
    let rows = bgra.len() / 4 / stride;
    for row in y..(y + h).min(rows) {
        for column in x..(x + w).min(stride) {
            put(bgra, stride, column, row, rgb);
        }
    }
}

impl VideoSource for TestPattern {
    fn open(&mut self) -> Result<MediaInfo, MediaError> {
        self.backdrop = self.backdrop();
        Ok(MediaInfo {
            width: self.width,
            height: self.height,
            duration: Some(self.duration),
            has_audio: self.audio,
        })
    }

    fn seek(&mut self, to: Duration) -> Result<(), MediaError> {
        self.next = (to.as_secs_f64() * f64::from(self.fps)) as u64;
        Ok(())
    }

    /// Pretends a quarter of the stream is downloaded ahead of the decoder.
    fn buffered(&self) -> Option<Duration> {
        let decoded = Duration::from_secs_f64(self.next as f64 / f64::from(self.fps));
        Some((decoded + self.duration / 4).min(self.duration))
    }

    fn next_frame(&mut self) -> Result<Option<VideoFrame>, MediaError> {
        let pts = Duration::from_secs_f64(self.next as f64 / f64::from(self.fps));
        if pts >= self.duration {
            return Ok(None);
        }
        self.next += 1;
        VideoFrame::new(pts, self.width, self.height, self.paint(pts)).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_follow_the_frame_rate_and_seeking_lands_on_a_frame() {
        let mut pattern = TestPattern::new(Duration::from_secs(1))
            .size(64, 36)
            .fps(10);
        let info = pattern.open().unwrap();
        assert_eq!((info.width, info.height, info.has_audio), (64, 36, false));
        let mut count = 0;
        while let Some(frame) = pattern.next_frame().unwrap() {
            assert_eq!(frame.pts, Duration::from_millis(100 * count));
            assert_eq!(frame.bgra.len(), 64 * 36 * 4);
            count += 1;
        }
        assert_eq!(count, 10);
        pattern.seek(Duration::from_millis(550)).unwrap();
        let frame = pattern.next_frame().unwrap().unwrap();
        assert_eq!(frame.pts, Duration::from_millis(500));
    }
}
