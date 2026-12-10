use crate::drawing::{Drawing, Op, Shape, is_level};
use crate::geom::linear_scale;
use crate::paint::{Align, Baseline, Cap, Join, Length, Paint, Path, Seg, Stroke};
use crate::text::{FontBytes, SystemText, TextEngine};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{Rgba, SharedString};
use graphite_ui::theme::Palette;
use graphite_ui_view::{Cancel, Capabilities, Support};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine, BezPath};
use vello_cpu::peniko::{Blob, FontData};
use vello_cpu::{Glyph, Pixmap, RenderContext, Resources};

/// Drawings of one layer, drawn at its opacity.
#[derive(Clone, Debug)]
pub struct RasterLayer {
    pub opacity: f32,
    pub drawings: Vec<Arc<Drawing>>,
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
    /// Leave out text that is level on screen, as GPUI draws it.
    pub native_text: bool,
    /// Text below this many logical pixels is drawn as a bar; below one pixel, not at all.
    pub legibility: f64,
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
}

/// vello_cpu, one tile per thread: no GPU, the same pixels on every machine.
pub struct VelloCpu {
    text: Arc<dyn TextEngine>,
    contexts: Mutex<Vec<(RenderContext, Resources)>>,
    fonts: Mutex<HashMap<usize, FontData>>,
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
            fonts: Mutex::new(HashMap::new()),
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

    fn font(&self, bytes: &FontBytes) -> FontData {
        let key = Arc::as_ptr(&bytes.data) as usize;
        let mut fonts = self.fonts.lock().unwrap_or_else(PoisonError::into_inner);
        fonts
            .entry(key)
            .or_insert_with(|| FontData::new(Blob::new(bytes.data.clone()), bytes.index))
            .clone()
    }
}

fn color(paint: &Paint, palette: &Palette, opacity: f32) -> AlphaColor<Srgb> {
    let rgba = Rgba::from(paint.resolve(palette));
    AlphaColor::new([rgba.r, rgba.g, rgba.b, rgba.a * opacity])
}

fn bez(path: &Path, to: &DAffine2) -> BezPath {
    let p = |v: DVec2| {
        let d = to.transform_point2(v);
        kurbo::Point::new(d.x, d.y)
    };
    let mut out = BezPath::new();
    for seg in &path.segs {
        match *seg {
            Seg::Move(a) => out.move_to(p(a)),
            Seg::Line(a) => out.line_to(p(a)),
            Seg::Quad(c, a) => out.quad_to(p(c), p(a)),
            Seg::Cubic(c1, c2, a) => out.curve_to(p(c1), p(c2), p(a)),
            Seg::Close => out.close_path(),
        }
    }
    out
}

fn stroke_style(stroke: &Stroke, width: f64) -> kurbo::Stroke {
    let join = match stroke.join {
        Join::Miter => kurbo::Join::Miter,
        Join::Round => kurbo::Join::Round,
        Join::Bevel => kurbo::Join::Bevel,
    };
    let cap = match stroke.cap {
        Cap::Butt => kurbo::Cap::Butt,
        Cap::Round => kurbo::Cap::Round,
        Cap::Square => kurbo::Cap::Square,
    };
    kurbo::Stroke::new(width).with_join(join).with_caps(cap)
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
    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
            .with("rotated_text", Support::Full)
            .with("clip", Support::Full)
            .with("gradients", Support::Unsupported)
    }

    fn rasterize(&self, job: &RasterJob, cancel: &Cancel) -> Option<TilePixels> {
        let (width, height) = (
            u16::try_from(job.width).ok()?,
            u16::try_from(job.height).ok()?,
        );
        let (mut ctx, mut resources) = self.context(width, height);
        ctx.reset();
        for layer in &job.layers {
            if cancel.is_cancelled() {
                self.contexts
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((ctx, resources));
                return None;
            }
            let faded = layer.opacity < 1.;
            if faded {
                ctx.push_opacity_layer(layer.opacity);
            }
            for drawing in &layer.drawings {
                self.draw(&mut ctx, &mut resources, drawing, job);
            }
            if faded {
                ctx.pop_layer();
            }
        }
        let mut pixmap = Pixmap::new(width, height);
        ctx.flush();
        ctx.render(&mut pixmap, &mut resources);
        self.contexts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((ctx, resources));
        let mut bgra = pixmap.data_as_u8_slice().to_vec();
        straight_bgra(&mut bgra);
        Some(TilePixels {
            width: job.width,
            height: job.height,
            bgra,
        })
    }
}

impl VelloCpu {
    fn draw(
        &self,
        ctx: &mut RenderContext,
        resources: &mut Resources,
        drawing: &Drawing,
        job: &RasterJob,
    ) {
        let mut clips = 0usize;
        for op in &drawing.ops {
            match op {
                Op::Shape {
                    shape,
                    fill,
                    stroke,
                    transform,
                } => {
                    let full = drawing.to_output(*transform, &job.to_pixels, job.pixel);
                    ctx.set_transform(Affine::IDENTITY);
                    let path = bez(&shape.to_path(), &full);
                    if let Some(fill) = fill {
                        ctx.set_paint(color(fill, &job.palette, 1.));
                        ctx.fill_path(&path);
                    }
                    if let Some(stroke) = stroke {
                        let width = match stroke.width {
                            Length::Pixels(px) => px * job.pixel,
                            Length::World(units) => units * linear_scale(&full),
                        };
                        ctx.set_stroke(stroke_style(stroke, width));
                        ctx.set_paint(color(&stroke.paint, &job.palette, 1.));
                        ctx.stroke_path(&path);
                    }
                }
                Op::Text {
                    text,
                    at,
                    style,
                    transform,
                } => {
                    let full = drawing.to_output(*transform, &job.to_pixels, job.pixel);
                    let (angle, size) =
                        drawing.text_on_screen(style, *transform, &full, job.turn, job.pixel);
                    let logical = size / job.pixel;
                    if logical < 1.
                        || (job.native_text && is_level(angle) && logical >= job.legibility)
                    {
                        continue;
                    }
                    let family = style.family.as_deref().unwrap_or(&job.family);
                    let Some(shaped) = self.text.shape(text, Some(family), size) else {
                        continue;
                    };
                    let anchor = full.transform_point2(*at);
                    let place = Affine::translate((anchor.x, anchor.y)) * Affine::rotate(angle);
                    let origin = text_origin(
                        style.align,
                        style.baseline,
                        shaped.width,
                        shaped.ascent,
                        shaped.descent,
                    );
                    ctx.set_paint(color(&style.paint, &job.palette, 1.));
                    if logical < job.legibility {
                        // Too small to read: a bar of its extent keeps its shape.
                        let bar = kurbo::Rect::new(
                            origin.x,
                            origin.y - shaped.ascent * 0.6,
                            origin.x + shaped.width,
                            origin.y,
                        );
                        ctx.set_paint(color(&style.paint, &job.palette, 0.35));
                        ctx.set_transform(place);
                        ctx.fill_rect(&bar);
                        continue;
                    }
                    ctx.set_transform(place);
                    let font = self.font(&shaped.font);
                    let glyphs = shaped.glyphs.iter().map(|&(id, x)| Glyph {
                        id,
                        x: (origin.x + x) as f32,
                        y: origin.y as f32,
                    });
                    let _ = ctx
                        .glyph_run(resources, &font)
                        .font_size(size as f32)
                        .hint(false)
                        .fill_glyphs(glyphs);
                }
                Op::Clip { rect, transform } => {
                    let full = drawing.to_output(*transform, &job.to_pixels, job.pixel);
                    ctx.set_transform(Affine::IDENTITY);
                    let outline = Shape::Rect {
                        rect: *rect,
                        radius: 0.,
                    }
                    .to_path();
                    ctx.push_clip_layer(&bez(&outline, &full));
                    clips += 1;
                }
                Op::PopClip => {
                    if clips > 0 {
                        ctx.pop_layer();
                        clips -= 1;
                    }
                }
            }
        }
        for _ in 0..clips {
            ctx.pop_layer();
        }
        ctx.set_transform(Affine::IDENTITY);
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
            layers: vec![RasterLayer {
                opacity: 1.,
                drawings: vec![Arc::new(drawing)],
            }],
            palette: graphite_ui::theme::palette(),
            family: "".into(),
            native_text: true,
            legibility: 4.,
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
