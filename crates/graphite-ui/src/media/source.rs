//! Where a picture comes from and how it is decoded off the main thread.
use gpui_kit::{
    App, Asset, Image as KitImage, ImageFormat, ImgResourceLoader, RenderImage, Resource,
    SharedString, SharedUri, SvgRenderer, Window,
};
use image::{Frame, RgbaImage, imageops};
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The picture an [`Image`](super::Image), viewer or thumbnail shows. Decoding
/// happens on a background thread the first time it is drawn.
#[derive(Clone)]
pub enum ImageSource {
    Path(Arc<Path>),
    Bytes(Arc<KitImage>),
    Url(SharedUri),
    Render(Arc<RenderImage>),
}

impl ImageSource {
    pub fn path(path: impl Into<PathBuf>) -> Self {
        Self::Path(path.into().into())
    }

    /// Encoded bytes (PNG, JPEG, GIF, WebP, BMP, TIFF, ICO or SVG); the format
    /// is read from the bytes, not from a name.
    pub fn bytes(bytes: impl Into<Vec<u8>>) -> Self {
        let bytes = bytes.into();
        let format = sniff(&bytes).unwrap_or(ImageFormat::Png);
        Self::Bytes(Arc::new(KitImage::from_bytes(format, bytes)))
    }

    /// Fetched through the application's GPUI HTTP client; without one the
    /// picture shows its error state.
    pub fn url(url: impl Into<SharedString>) -> Self {
        Self::Url(SharedUri::from(url.into()))
    }

    pub fn render(image: Arc<RenderImage>) -> Self {
        Self::Render(image)
    }

    /// Changes when the picture does, so a viewer can start from fit again.
    pub(crate) fn identity(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        match self {
            Self::Path(path) => (0u8, path).hash(&mut hasher),
            Self::Bytes(image) => (1u8, image.id()).hash(&mut hasher),
            Self::Url(url) => (2u8, url).hash(&mut hasher),
            Self::Render(image) => (3u8, image.id.0).hash(&mut hasher),
        }
        hasher.finish()
    }

    /// The decoded picture, started on first use. `max_edge` of 0 keeps the
    /// full size; otherwise a picture is shrunk to at most that many pixels
    /// on its long side and an animation is cut to its first frame.
    pub(crate) fn load(&self, max_edge: u32, window: &mut Window, cx: &mut App) -> Loaded {
        match self {
            Self::Render(image) => Loaded::Ready(image.clone()),
            Self::Url(url) => {
                let resource = Resource::Uri(url.clone());
                match window.use_asset::<ImgResourceLoader>(&resource, cx) {
                    None => Loaded::Pending,
                    Some(Ok(image)) => Loaded::Ready(image),
                    Some(Err(error)) => Loaded::Failed(error.to_string().into()),
                }
            }
            Self::Path(_) | Self::Bytes(_) => {
                match window.use_asset::<Decode>(&self.job(max_edge), cx) {
                    None => Loaded::Pending,
                    Some(Ok(image)) => Loaded::Ready(image),
                    Some(Err(error)) => Loaded::Failed(error),
                }
            }
        }
    }

    /// Drops the decoded picture so that its memory can be reclaimed.
    pub(crate) fn forget(&self, max_edge: u32, cx: &mut App) {
        if matches!(self, Self::Path(_) | Self::Bytes(_)) {
            cx.remove_asset::<Decode>(&self.job(max_edge));
        }
    }

    fn job(&self, max_edge: u32) -> Job {
        let origin = match self {
            Self::Bytes(image) => Origin::Bytes(image.clone()),
            Self::Path(path) => Origin::Path(path.clone()),
            _ => unreachable!("only paths and bytes are decoded by `Decode`"),
        };
        Job { origin, max_edge }
    }
}

impl From<PathBuf> for ImageSource {
    fn from(path: PathBuf) -> Self {
        Self::path(path)
    }
}

impl From<&Path> for ImageSource {
    fn from(path: &Path) -> Self {
        Self::path(path)
    }
}

impl From<Arc<RenderImage>> for ImageSource {
    fn from(image: Arc<RenderImage>) -> Self {
        Self::Render(image)
    }
}

pub(crate) enum Loaded {
    Pending,
    Ready(Arc<RenderImage>),
    Failed(SharedString),
}

#[derive(Clone)]
enum Origin {
    Path(Arc<Path>),
    Bytes(Arc<KitImage>),
}

#[derive(Clone)]
struct Job {
    origin: Origin,
    max_edge: u32,
}

impl Hash for Job {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match &self.origin {
            Origin::Path(path) => path.hash(state),
            Origin::Bytes(image) => image.id().hash(state),
        }
        self.max_edge.hash(state);
    }
}

enum Decode {}

impl Asset for Decode {
    type Source = Job;
    type Output = Result<Arc<RenderImage>, SharedString>;

    fn load(job: Job, cx: &mut App) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        async move { decode(job, renderer).map_err(Into::into) }
    }
}

fn decode(job: Job, renderer: SvgRenderer) -> Result<Arc<RenderImage>, String> {
    let image = match job.origin {
        Origin::Bytes(image) => image,
        Origin::Path(path) => {
            let bytes = std::fs::read(&path).map_err(|error| match error.kind() {
                ErrorKind::NotFound => "File not found".to_string(),
                _ => error.to_string(),
            })?;
            let format = sniff(&bytes).ok_or("Unsupported image format")?;
            Arc::new(KitImage::from_bytes(format, bytes))
        }
    };
    let data = image
        .to_image_data(renderer)
        .map_err(|error| error.to_string())?;
    Ok(shrink(data, job.max_edge))
}

/// A thumbnail needs one frame no larger than `max_edge`; shrinking it here
/// keeps a folder of large photos from holding their full size in memory.
fn shrink(data: Arc<RenderImage>, max_edge: u32) -> Arc<RenderImage> {
    let size = data.size(0);
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    let long = width.max(height);
    if max_edge == 0 || (long <= max_edge && data.frame_count() == 1) || long == 0 {
        return data;
    }
    let Some(bytes) = data.as_bytes(0) else {
        return data;
    };
    let scale = (max_edge as f32 / long as f32).min(1.);
    let to = |edge: u32| ((edge as f32 * scale).round() as u32).max(1);
    // The bytes are BGRA; the resize treats the four channels alike.
    match RgbaImage::from_raw(width, height, bytes.to_vec()) {
        Some(frame) => {
            let small = imageops::thumbnail(&frame, to(width), to(height));
            Arc::new(RenderImage::new(vec![Frame::new(small)]))
        }
        None => data,
    }
}

/// The format of encoded `bytes`, from their first bytes.
pub(crate) fn sniff(bytes: &[u8]) -> Option<ImageFormat> {
    let starts = |prefix: &[u8]| bytes.starts_with(prefix);
    let text = std::str::from_utf8(&bytes[..bytes.len().min(256)]).unwrap_or_default();
    Some(match () {
        _ if starts(b"\x89PNG") => ImageFormat::Png,
        _ if starts(b"\xff\xd8\xff") => ImageFormat::Jpeg,
        _ if starts(b"GIF8") => ImageFormat::Gif,
        _ if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => ImageFormat::Webp,
        _ if starts(b"BM") => ImageFormat::Bmp,
        _ if starts(b"II*\0") || starts(b"MM\0*") => ImageFormat::Tiff,
        _ if starts(b"\0\0\x01\0") => ImageFormat::Ico,
        _ if text.trim_start().starts_with("<svg") || text.contains("<svg") => ImageFormat::Svg,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_read_from_the_first_bytes() {
        let cases: [(&[u8], Option<ImageFormat>); 8] = [
            (b"\x89PNG\r\n\x1a\n", Some(ImageFormat::Png)),
            (b"\xff\xd8\xff\xe0", Some(ImageFormat::Jpeg)),
            (b"GIF89a", Some(ImageFormat::Gif)),
            (b"RIFF\0\0\0\0WEBPVP8 ", Some(ImageFormat::Webp)),
            (b"RIFF\0\0\0\0WAVEfmt ", None),
            (b"II*\0", Some(ImageFormat::Tiff)),
            (b"<?xml version=\"1.0\"?><svg/>", Some(ImageFormat::Svg)),
            (b"not a picture", None),
        ];
        for (bytes, expected) in cases {
            assert_eq!(
                sniff(bytes),
                expected,
                "{:?}",
                String::from_utf8_lossy(bytes)
            );
        }
    }
}
