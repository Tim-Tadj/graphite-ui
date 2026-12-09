//! Drawing a decoded picture: which frame of an animation is due, and a
//! nearest-neighbour magnifier because the GPU samples pictures with a
//! smoothing filter that blurs every pixel edge at high zoom.
use gpui_kit::{App, Bounds, Corners, ObjectFit, Pixels, RenderImage, Window};
use image::{Frame, RgbaImage};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How a picture fills a box of another shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// All of it, centred, keeping its proportions.
    #[default]
    Contain,
    /// The whole box, cropping what overflows.
    Cover,
    /// The whole box, stretching the picture.
    Fill,
    /// As `Contain`, but never larger than the picture.
    ScaleDown,
    /// At the picture's own size, from the top left.
    Actual,
}

impl Fit {
    /// The GPUI fit that draws a picture this way.
    pub fn object_fit(self) -> ObjectFit {
        match self {
            Self::Contain => ObjectFit::Contain,
            Self::Cover => ObjectFit::Cover,
            Self::Fill => ObjectFit::Fill,
            Self::ScaleDown => ObjectFit::ScaleDown,
            Self::Actual => ObjectFit::None,
        }
    }
}

/// Zoom from which pixels are magnified by hand instead of by the GPU.
pub const CRISP_ZOOM: f32 = 2.;
/// Browsers treat a frame delay below this as the default one.
const MIN_DELAY: Duration = Duration::from_millis(20);
const DEFAULT_DELAY: Duration = Duration::from_millis(100);

/// Where an animation is and whether it is moving. Reduced motion starts it
/// paused; pressing play is the user asking for the motion.
#[derive(Default)]
pub struct Playback {
    frame: usize,
    since: Option<Instant>,
    chosen: Option<bool>,
}

impl Playback {
    pub fn playing(&self, cx: &App) -> bool {
        self.chosen.unwrap_or(!crate::motion::reduced(cx))
    }

    pub fn toggle(&mut self, cx: &App) {
        self.chosen = Some(!self.playing(cx));
    }

    pub fn start_paused(&mut self) {
        self.chosen.get_or_insert(false);
    }

    /// The frame to draw now, asking for another turn while it is playing.
    pub fn frame(&mut self, data: &RenderImage, window: &mut Window, cx: &App) -> usize {
        let count = data.frame_count();
        self.frame = self.frame.min(count.saturating_sub(1));
        if count < 2 || !self.playing(cx) || !window.is_window_active() {
            self.since = None;
            return self.frame;
        }
        let now = Instant::now();
        if let Some(since) = self.since {
            let delay = Duration::from(data.delay(self.frame));
            let (frame, rest) = step(self.frame, count, now - since, delay);
            self.frame = frame;
            self.since = Some(now - rest);
        } else {
            self.since = Some(now);
        }
        window.request_animation_frame();
        self.frame
    }
}

/// The frame after `elapsed` on `frame`, and the time already spent on it.
/// A long stall advances one frame, not a burst of them.
pub fn step(frame: usize, count: usize, elapsed: Duration, delay: Duration) -> (usize, Duration) {
    let delay = if delay < MIN_DELAY {
        DEFAULT_DELAY
    } else {
        delay
    };
    if elapsed < delay {
        (frame, elapsed)
    } else {
        ((frame + 1) % count.max(1), (elapsed - delay).min(delay))
    }
}

pub fn paint(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    fit: Fit,
    radius: Pixels,
    data: &Arc<RenderImage>,
    frame: usize,
) {
    if data.frame_count() == 0 {
        return;
    }
    let image = fit.object_fit().get_bounds(bounds, data.size(frame));
    window
        .paint_image(
            bounds,
            image,
            Corners::all(radius),
            data.clone(),
            frame,
            false,
        )
        .ok();
}

/// The part of a magnified picture that is on show, as device pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Crop {
    pub image: usize,
    pub frame: usize,
    /// Device pixel offset and size of the visible part.
    pub device: [i32; 4],
    /// Picture coordinate of the visible part's top left, times 256.
    pub from: [i32; 2],
    /// Device pixels per picture pixel, times 1000.
    pub scale: i32,
}

/// The visible part of a picture drawn at `scale` device pixels per pixel
/// with its top left at `origin` (device pixels), clipped to `window`
/// (device pixels: x, y, width, height); `None` when none of it shows.
pub fn crop(
    data: &RenderImage,
    frame: usize,
    origin: (f32, f32),
    scale: f32,
    window: [f32; 4],
) -> Option<Crop> {
    let size = data.size(frame);
    let (width, height) = (size.width.0 as f32 * scale, size.height.0 as f32 * scale);
    let left = origin.0.max(window[0]).round();
    let top = origin.1.max(window[1]).round();
    let right = (origin.0 + width).min(window[0] + window[2]).round();
    let bottom = (origin.1 + height).min(window[1] + window[3]).round();
    (right > left && bottom > top).then(|| Crop {
        image: data.id.0,
        frame,
        device: [
            left as i32,
            top as i32,
            (right - left) as i32,
            (bottom - top) as i32,
        ],
        from: [
            (((left - origin.0) / scale) * 256.) as i32,
            (((top - origin.1) / scale) * 256.) as i32,
        ],
        scale: (scale * 1000.) as i32,
    })
}

/// `crop` of `data` with every picture pixel as a hard-edged square.
pub fn magnify(data: &RenderImage, crop: &Crop) -> Option<Arc<RenderImage>> {
    let size = data.size(crop.frame);
    let (width, height) = (size.width.0 as usize, size.height.0 as usize);
    let source = data.as_bytes(crop.frame)?;
    let [_, _, out_width, out_height] = crop.device.map(|v| v.max(0) as usize);
    let scale = crop.scale as f32 / 1000.;
    let at = |from: i32, step: usize, limit: usize| {
        let at = from as f32 / 256. + (step as f32 + 0.5) / scale;
        (at as usize).min(limit - 1)
    };
    let columns: Vec<usize> = (0..out_width).map(|x| at(crop.from[0], x, width)).collect();
    let mut out = vec![0u8; out_width * out_height * 4];
    let mut last = usize::MAX;
    for y in 0..out_height {
        let row = at(crop.from[1], y, height);
        let (done, rest) = out.split_at_mut(y * out_width * 4);
        let line = &mut rest[..out_width * 4];
        if row == last {
            line.copy_from_slice(&done[(y - 1) * out_width * 4..]);
        } else {
            let from = &source[row * width * 4..(row + 1) * width * 4];
            for (pixel, column) in line.chunks_exact_mut(4).zip(&columns) {
                pixel.copy_from_slice(&from[column * 4..column * 4 + 4]);
            }
        }
        last = row;
    }
    let buffer = RgbaImage::from_raw(out_width as u32, out_height as u32, out)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn frames_advance_when_their_delay_is_spent() {
        for (frame, elapsed, delay, expected) in [
            (0, 50, 100, (0, 50)),
            (0, 100, 100, (1, 0)),
            (2, 130, 100, (0, 30)),
            (1, 5_000, 100, (2, 100)),
            (0, 30, 0, (0, 30)),
            (0, 100, 0, (1, 0)),
        ] {
            let (next, rest) = step(frame, 3, ms(elapsed), ms(delay));
            assert_eq!(
                (next, rest),
                (expected.0, ms(expected.1)),
                "{elapsed} of {delay}"
            );
        }
    }

    #[test]
    fn magnify_makes_hard_squares() {
        // A 2x1 picture, BGRA: red then blue.
        let frame =
            Frame::new(RgbaImage::from_raw(2, 1, vec![0, 0, 255, 255, 255, 0, 0, 255]).unwrap());
        let data = RenderImage::new(vec![frame]);
        let shown = crop(&data, 0, (0., 0.), 3., [0., 0., 100., 100.]).unwrap();
        assert_eq!(shown.device, [0, 0, 6, 3]);
        let out = magnify(&data, &shown).unwrap();
        let row = out.as_bytes(0).unwrap();
        let columns: Vec<u8> = row[..6 * 4].chunks(4).map(|px| px[0]).collect();
        assert_eq!(columns, [0, 0, 0, 255, 255, 255]);
        assert_eq!(out.size(0).height.0, 3);
        assert!(crop(&data, 0, (200., 0.), 3., [0., 0., 100., 100.]).is_none());
    }
}
