use graphite_ui::gpui_kit::RenderImage;
use image::RgbaImage;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use vello_cpu::Pixmap;
use vello_cpu::peniko::{self, Blob};

/// How an image is sampled when drawn at another size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ImageSampling {
    #[default]
    Linear,
    /// Whole pixels stay sharp, as sprite and image annotation want. GPUI
    /// samples linearly, so a native layer draws a magnified one as a sprite.
    Nearest,
}

struct Pixels {
    id: u64,
    width: u32,
    height: u32,
    opaque: bool,
    /// Straight-alpha RGBA, row 0 at the top; made from `native` on first
    /// use when the pixels were given as BGRA.
    rgba: OnceLock<Arc<[u8]>>,
    pixmap: OnceLock<Arc<Pixmap>>,
    data: OnceLock<peniko::ImageData>,
    native: OnceLock<Arc<RenderImage>>,
}

/// Pixels for [`Painter::image`](crate::Painter::image), shared by every
/// drawing, rasteriser and frame that shows them; cheap to clone. Each
/// rasteriser converts it once. Pixels given as BGRA, premultiplied or
/// opaque are painted natively without another copy.
#[derive(Clone)]
pub struct CanvasImage(Arc<Pixels>);

impl CanvasImage {
    /// Straight-alpha RGBA. `None` unless `rgba` holds `width * height`
    /// pixels; each side is at most 65 535 pixels.
    pub fn from_rgba(width: u32, height: u32, rgba: impl Into<Arc<[u8]>>) -> Option<Self> {
        let rgba = rgba.into();
        let pixels = Self::sized(width, height, rgba.len(), false)?;
        pixels.rgba.set(rgba).ok();
        Some(Self(Arc::new(pixels)))
    }
    /// Straight-alpha BGRA, kept as given: what GPUI paints, so nothing is
    /// copied or converted for a native layer.
    pub fn from_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Option<Self> {
        Self::native_pixels(width, height, bgra, false)
    }
    /// Premultiplied RGBA, as most renderers draw it, converted in place on
    /// the calling thread.
    pub fn from_premultiplied(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<Self> {
        crate::raster::straight_bgra(&mut rgba);
        Self::native_pixels(width, height, rgba, false)
    }
    /// RGBA whose every pixel is opaque: only the channel order changes, in
    /// place on the calling thread.
    pub fn from_opaque(width: u32, height: u32, mut rgba: Vec<u8>) -> Option<Self> {
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        Self::native_pixels(width, height, rgba, true)
    }
    fn sized(width: u32, height: u32, len: usize, opaque: bool) -> Option<Pixels> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let max = u32::from(u16::MAX);
        let fits = width > 0 && height > 0 && width <= max && height <= max;
        if !fits || len as u64 != u64::from(width) * u64::from(height) * 4 {
            return None;
        }
        Some(Pixels {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            width,
            height,
            opaque,
            rgba: OnceLock::new(),
            pixmap: OnceLock::new(),
            data: OnceLock::new(),
            native: OnceLock::new(),
        })
    }
    fn native_pixels(width: u32, height: u32, bgra: Vec<u8>, opaque: bool) -> Option<Self> {
        let pixels = Self::sized(width, height, bgra.len(), opaque)?;
        let image = RgbaImage::from_raw(width, height, bgra)?;
        let native = Arc::new(RenderImage::new(vec![image::Frame::new(image)]));
        pixels.native.set(native).ok();
        Some(Self(Arc::new(pixels)))
    }
    fn rgba(&self) -> &Arc<[u8]> {
        self.0.rgba.get_or_init(|| {
            let native = self.0.native.get().and_then(|image| image.as_bytes(0));
            let mut rgba = native.unwrap_or_default().to_vec();
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            rgba.into()
        })
    }
    pub fn from_image(image: &RgbaImage) -> Option<Self> {
        Self::from_rgba(image.width(), image.height(), image.as_raw().as_slice())
    }
    pub fn width(&self) -> u32 {
        self.0.width
    }
    pub fn height(&self) -> u32 {
        self.0.height
    }
    pub fn bytes(&self) -> usize {
        self.0.width as usize * self.0.height as usize * 4
    }
    /// As PNG in base64, for SVG export.
    pub(crate) fn png_base64(&self) -> String {
        use image::ImageEncoder;
        let mut png = Vec::new();
        let encoded = image::codecs::png::PngEncoder::new(&mut png).write_image(
            self.rgba(),
            self.0.width,
            self.0.height,
            image::ExtendedColorType::Rgba8,
        );
        if encoded.is_err() {
            return String::new();
        }
        const ALPHABET: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(png.len().div_ceil(3) * 4);
        for chunk in png.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
            for i in 0..4 {
                out.push(if i <= chunk.len() {
                    ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char
                } else {
                    '='
                });
            }
        }
        out
    }
    pub(crate) fn id(&self) -> u64 {
        self.0.id
    }
    pub(crate) fn pixmap(&self) -> Arc<Pixmap> {
        self.0
            .pixmap
            .get_or_init(|| {
                let metadata = vello_cpu::PixelMetadata {
                    may_have_transparency: !self.0.opaque,
                    alpha_type: peniko::ImageAlphaType::Alpha,
                };
                Arc::new(Pixmap::from_parts(
                    self.rgba().to_vec(),
                    self.0.width as u16,
                    self.0.height as u16,
                    metadata,
                ))
            })
            .clone()
    }
    #[cfg_attr(not(feature = "raster-gpu"), allow(dead_code))]
    pub(crate) fn data(&self) -> peniko::ImageData {
        self.0
            .data
            .get_or_init(|| peniko::ImageData {
                data: Blob::new(Arc::new(self.rgba().clone())),
                format: peniko::ImageFormat::Rgba8,
                alpha_type: peniko::ImageAlphaType::Alpha,
                width: self.0.width,
                height: self.0.height,
            })
            .clone()
    }
    /// As GPUI takes it: straight-alpha BGRA.
    pub(crate) fn native(&self) -> Arc<RenderImage> {
        self.0
            .native
            .get_or_init(|| {
                let mut bgra = self.rgba().to_vec();
                for pixel in bgra.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                let image = RgbaImage::from_raw(self.0.width, self.0.height, bgra)
                    .unwrap_or_else(|| unreachable!("sizes are checked on creation"));
                Arc::new(RenderImage::new(vec![image::Frame::new(image)]))
            })
            .clone()
    }
}

impl PartialEq for CanvasImage {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for CanvasImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CanvasImage({}x{})", self.0.width, self.0.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_must_match_the_bytes_without_wrapping() {
        for (width, height, len, ok) in [
            (2, 3, 24, true),
            (2, 3, 23, false),
            (32768, 32768, 0, false),
            (65536, 1, 0, false),
        ] {
            let image = CanvasImage::from_rgba(width, height, vec![0u8; len]);
            assert_eq!(image.is_some(), ok, "{width}x{height}");
        }
    }
}
