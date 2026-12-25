use crate::bitmap::CanvasImage;
use crate::drawing::Drawing;
use crate::geom::WorldRect;
use crate::layer::{LayerBlend, LayerProps};
use crate::paint::{Align, Baseline};
use crate::render::{Brush, Color, Fonts, Target, Translate};
use crate::text::{SystemText, TextEngine};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{Hsla, SharedString};
use graphite_ui::theme::Palette;
use graphite_ui_view::{Cancel, Capabilities, CpuReason, RenderBackend, Support};
use std::sync::{Arc, Mutex, PoisonError};
use vello_cpu::kurbo::{self, Affine, BezPath};
use vello_cpu::peniko::{self, BlendMode, FontData, ImageQuality, ImageSampler};
use vello_cpu::{Glyph, Pixmap, RenderContext, Resources};

/// Drawings of one layer, drawn as its [`LayerProps`](crate::LayerProps) say.
#[derive(Clone, Debug)]
pub struct RasterLayer {
    pub opacity: f32,
    pub tint: Option<Hsla>,
    pub blend: LayerBlend,
    pub clip: Option<WorldRect>,
    /// Keeps only this layer in the image: those below are there to blend with.
    pub alone: bool,
    pub drawings: Vec<Arc<Drawing>>,
}

impl RasterLayer {
    pub fn new(drawings: Vec<Arc<Drawing>>) -> Self {
        Self {
            opacity: 1.,
            tint: None,
            blend: LayerBlend::Normal,
            clip: None,
            alone: false,
            drawings,
        }
    }
    pub(crate) fn styled(props: &LayerProps, drawings: Vec<Arc<Drawing>>) -> Self {
        Self {
            opacity: props.opacity,
            tint: props.tint,
            blend: props.blend,
            clip: props.clip,
            ..Self::new(drawings)
        }
    }
}

/// One tile, or any image, to rasterise.
#[derive(Clone, Debug)]
pub struct RasterJob {
    pub width: u32,
    pub height: u32,
    /// World to the image's device pixels, y down.
    pub to_pixels: DAffine2,
    /// Device pixels per logical pixel, for sizes given in pixels.
    pub pixel: f64,
    /// The view's rotation on screen: text keeps its angle to the screen
    /// unless its style turns with the view.
    pub turn: f64,
    pub layers: Vec<RasterLayer>,
    pub palette: Palette,
    /// The font of text that names none.
    pub family: SharedString,
    /// Leave out text sized in pixels that is level on screen, as GPUI
    /// draws it; text sized in world units is always drawn.
    pub native_text: bool,
    /// Text below this many logical pixels is drawn as a bar; below one pixel, not at all.
    pub legibility: f64,
    /// Dashes shorter than this many logical pixels draw solid, faded by their share of on.
    pub min_dash: f64,
}

/// BGRA pixels with straight alpha, rows top to bottom, as GPUI images take them.
#[derive(Clone, Debug, PartialEq)]
pub struct TilePixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Premultiplied RGBA, as vello draws it, to the straight-alpha BGRA GPUI
/// images hold: GPUI multiplies by alpha again as it composites.
pub(crate) fn straight_bgra(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        let alpha = u16::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
}

/// Draws a [`RasterJob`] off the UI thread. `VelloCpu` is the default.
pub trait Rasterizer: Send + Sync {
    fn name(&self) -> &str;
    fn capabilities(&self) -> Capabilities;
    /// `None` when cancelled.
    fn rasterize(&self, job: &RasterJob, cancel: &Cancel) -> Option<TilePixels>;
    /// What draws the tiles; a CPU backend is reported with its reason.
    fn backend(&self) -> RenderBackend {
        RenderBackend::Custom
    }
}

/// vello_cpu, one tile per thread: no GPU, the same pixels on every machine.
pub struct VelloCpu {
    text: Arc<dyn TextEngine>,
    contexts: Mutex<Vec<(RenderContext, Resources)>>,
    fonts: Fonts,
}

impl Default for VelloCpu {
    fn default() -> Self {
        Self::new(Arc::new(SystemText::new()))
    }
}

impl VelloCpu {
    pub fn new(text: Arc<dyn TextEngine>) -> Self {
        Self {
            text,
            contexts: Mutex::new(Vec::new()),
            fonts: Fonts::default(),
        }
    }

    fn context(&self, width: u16, height: u16) -> (RenderContext, Resources) {
        let mut pool = self.contexts.lock().unwrap_or_else(PoisonError::into_inner);
        match pool
            .iter()
            .position(|(c, _)| c.width() == width && c.height() == height)
        {
            Some(found) => pool.swap_remove(found),
            None => (RenderContext::new(width, height), Resources::new()),
        }
    }
}

/// Where a line of text starts, from its anchor, in pixels along and across it.
pub(crate) fn text_origin(
    align: Align,
    baseline: Baseline,
    width: f64,
    ascent: f64,
    descent: f64,
) -> DVec2 {
    let x = match align {
        Align::Start => 0.,
        Align::Center => -width / 2.,
        Align::End => -width,
    };
    let y = match baseline {
        Baseline::Top => ascent,
        Baseline::Middle => (ascent - descent) / 2.,
        Baseline::Alphabetic => 0.,
        Baseline::Bottom => -descent,
    };
    DVec2::new(x, y)
}

impl Rasterizer for VelloCpu {
    fn name(&self) -> &str {
        "vello_cpu"
    }
    fn backend(&self) -> RenderBackend {
        RenderBackend::Cpu(CpuReason::Forced)
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
            .with("rotated_text", Support::Full)
            .with("clip", Support::Full)
            .with("gradients", Support::Full)
            .with("blend", Support::Full)
    }

    fn rasterize(&self, job: &RasterJob, cancel: &Cancel) -> Option<TilePixels> {
        let (width, height) = (
            u16::try_from(job.width).ok()?,
            u16::try_from(job.height).ok()?,
        );
        let (mut ctx, mut resources) = self.context(width, height);
        ctx.reset();
        let translate = Translate {
            job,
            text: &*self.text,
            fonts: &self.fonts,
        };
        let mut target = CpuTarget {
            ctx: &mut ctx,
            resources: &mut resources,
        };
        let done = translate.layers(&mut target, || cancel.is_cancelled());
        let pixels = done.then(|| {
            let mut pixmap = Pixmap::new(width, height);
            ctx.flush();
            ctx.render(&mut pixmap, &mut resources);
            let mut bgra = pixmap.data_as_u8_slice().to_vec();
            straight_bgra(&mut bgra);
            TilePixels {
                width: job.width,
                height: job.height,
                bgra,
            }
        });
        self.contexts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((ctx, resources));
        pixels
    }
}

struct CpuTarget<'a> {
    ctx: &'a mut RenderContext,
    resources: &'a mut Resources,
}

impl Target for CpuTarget<'_> {
    fn image(&mut self, image: &CanvasImage, place: Affine, opacity: f32, nearest: bool) {
        let quality = if nearest {
            ImageQuality::Low
        } else {
            ImageQuality::Medium
        };
        let sampler = ImageSampler::new()
            .with_quality(quality)
            .with_alpha(opacity);
        self.ctx.set_transform(place);
        self.ctx.reset_paint_transform();
        self.ctx.set_paint(vello_cpu::Image {
            image: vello_cpu::ImageSource::Pixmap(image.pixmap()),
            sampler,
        });
        let (w, h) = (f64::from(image.width()), f64::from(image.height()));
        self.ctx.fill_rect(&kurbo::Rect::new(0., 0., w, h));
        self.ctx.set_transform(Affine::IDENTITY);
    }
    fn fill(&mut self, path: &BezPath, brush: &Brush, even_odd: bool) {
        self.ctx.set_transform(Affine::IDENTITY);
        self.ctx.set_fill_rule(if even_odd {
            peniko::Fill::EvenOdd
        } else {
            peniko::Fill::NonZero
        });
        match brush {
            Brush::Solid(color) => {
                self.ctx.reset_paint_transform();
                self.ctx.set_paint(*color);
            }
            Brush::Gradient(gradient, place) => {
                self.ctx.set_paint_transform(*place);
                self.ctx.set_paint(gradient.clone());
            }
        }
        self.ctx.fill_path(path);
        self.ctx.reset_paint_transform();
        self.ctx.set_fill_rule(peniko::Fill::NonZero);
    }
    fn stroke(&mut self, path: &BezPath, style: &kurbo::Stroke, color: Color) {
        self.ctx.set_transform(Affine::IDENTITY);
        self.ctx.set_stroke(style.clone());
        self.ctx.set_paint(color);
        self.ctx.stroke_path(path);
    }
    fn shadow(
        &mut self,
        place: Affine,
        rect: kurbo::Rect,
        radius: f64,
        std_dev: f64,
        color: Color,
    ) {
        self.ctx.set_transform(place);
        self.ctx.set_paint(color);
        self.ctx
            .fill_blurred_rounded_rect(&rect, radius as f32, std_dev as f32);
        self.ctx.set_transform(Affine::IDENTITY);
    }
    fn push(&mut self, clip: Option<&BezPath>, blend: BlendMode, opacity: f32) {
        self.ctx.set_transform(Affine::IDENTITY);
        self.ctx
            .push_layer(clip, Some(blend), Some(opacity), None, None);
    }
    fn pop(&mut self) {
        self.ctx.pop_layer();
    }
    fn glyphs(
        &mut self,
        font: &FontData,
        size: f32,
        place: Affine,
        color: Color,
        run: &[(u32, f32, f32)],
    ) {
        self.ctx.set_transform(place);
        self.ctx.set_paint(color);
        let glyphs = run.iter().map(|&(id, x, y)| Glyph { id, x, y });
        let _ = self
            .ctx
            .glyph_run(self.resources, font)
            .font_size(size)
            .hint(false)
            .fill_glyphs(glyphs);
        self.ctx.set_transform(Affine::IDENTITY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawing::Painter;
    use crate::geom::WorldRect;
    use crate::paint::{ShapeStyle, Token};
    use graphite_ui::gpui_kit::{Hsla, hsla};

    fn job(drawing: Drawing, to_pixels: DAffine2) -> RasterJob {
        RasterJob {
            width: 16,
            height: 16,
            to_pixels,
            pixel: 1.,
            turn: 0.,
            layers: vec![RasterLayer::new(vec![Arc::new(drawing)])],
            palette: graphite_ui::theme::palette(),
            family: "".into(),
            native_text: true,
            legibility: 4.,
            min_dash: 1.,
        }
    }

    #[test]
    fn tiles_draw_world_geometry_at_their_transform() {
        let red: Hsla = hsla(0., 1., 0.5, 1.);
        let mut painter = Painter::new();
        painter.rect(
            WorldRect::new(DVec2::ZERO, DVec2::splat(4.)),
            &ShapeStyle::filled(red),
        );
        painter.rect(
            WorldRect::new(DVec2::splat(4.), DVec2::splat(8.)),
            &ShapeStyle::filled(Token::Accent),
        );
        let drawing = painter.finish();
        let bgra = |pixels: &TilePixels, x: usize, y: usize| {
            let i = (y * 16 + x) * 4;
            [
                pixels.bgra[i],
                pixels.bgra[i + 1],
                pixels.bgra[i + 2],
                pixels.bgra[i + 3],
            ]
        };
        // (transform, pixel, expected BGRA)
        let scale2 = DAffine2::from_scale(DVec2::splat(2.));
        let shifted = DAffine2::from_translation(DVec2::new(-4., 0.)) * scale2;
        for (name, to_pixels, x, y, expected) in [
            ("unit", DAffine2::IDENTITY, 1, 1, [0, 0, 255, 255]),
            ("unit outside", DAffine2::IDENTITY, 12, 12, [0, 0, 0, 0]),
            ("doubled", scale2, 7, 7, [0, 0, 255, 255]),
            ("shifted", shifted, 2, 2, [0, 0, 255, 255]),
            ("shifted off", shifted, 6, 1, [0, 0, 0, 0]),
        ] {
            let pixels = VelloCpu::default()
                .rasterize(&job(drawing.clone(), to_pixels), &Cancel::default())
                .unwrap();
            assert_eq!(bgra(&pixels, x, y), expected, "{name} at {x},{y}");
        }
        let cancelled = Cancel::default();
        cancelled.cancel();
        assert!(
            VelloCpu::default()
                .rasterize(&job(drawing, DAffine2::IDENTITY), &cancelled)
                .is_none()
        );
    }

    #[test]
    fn text_origin_follows_alignment_and_baseline() {
        for (align, baseline, expected) in [
            (Align::Start, Baseline::Alphabetic, DVec2::new(0., 0.)),
            (Align::Center, Baseline::Top, DVec2::new(-50., 8.)),
            (Align::End, Baseline::Middle, DVec2::new(-100., 3.)),
            (Align::Start, Baseline::Bottom, DVec2::new(0., -2.)),
        ] {
            assert_eq!(
                text_origin(align, baseline, 100., 8., 2.),
                expected,
                "{align:?} {baseline:?}"
            );
        }
    }
}
