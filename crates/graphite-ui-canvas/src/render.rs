//! A [`Drawing`] to vello calls, shared by the CPU and GPU rasterisers so
//! that both draw the same thing.
use crate::bitmap::{CanvasImage, ImageSampling};
use crate::drawing::{Drawing, Op, Shape, is_level};
use crate::geom::linear_scale;
use crate::paint::{
    Blend, Cap, Fill, HALO_MIN_PIXELS, Halo, Join, Length, Paint, Path, Seg, ShapeStyle, Stops,
    Stroke,
};
use crate::raster::{RasterJob, text_origin};
use crate::style::{Outline, Scale, hatch, stroke_parts};
use crate::text::{FontBytes, GlyphRun, TextEngine};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{Hsla, Rgba};
use graphite_ui::theme::Palette;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use vello_cpu::color::{AlphaColor, Srgb};
use vello_cpu::kurbo::{self, Affine, BezPath, Shape as _};
use vello_cpu::peniko::{self, BlendMode, Blob, Compose, FontData, Mix};

pub(crate) type Color = AlphaColor<Srgb>;

pub(crate) enum Brush {
    Solid(Color),
    /// A gradient in item coordinates, placed by the transform.
    Gradient(peniko::Gradient, Affine),
}

/// What a rasteriser draws into; every path is in output pixels.
pub(crate) trait Target {
    /// Fills by the even-odd rule when `even_odd`, else non-zero.
    fn fill(&mut self, path: &BezPath, brush: &Brush, even_odd: bool);
    fn stroke(&mut self, path: &BezPath, style: &kurbo::Stroke, color: Color);
    fn shadow(&mut self, place: Affine, rect: kurbo::Rect, radius: f64, std_dev: f64, color: Color);
    fn push(&mut self, clip: Option<&BezPath>, blend: BlendMode, opacity: f32);
    fn pop(&mut self);
    /// An image's pixels placed by `place`, from image pixels to output pixels.
    fn image(&mut self, image: &CanvasImage, place: Affine, opacity: f32, nearest: bool);
    /// Glyph ids at offsets along the run, placed by `place`.
    fn glyphs(
        &mut self,
        font: &FontData,
        size: f32,
        place: Affine,
        color: Color,
        run: &[(u32, f32, f32)],
    );
    /// An empty target to draw part of a job into on another thread, when
    /// this one can [`merge`](Target::merge) it back.
    fn split(&self) -> Option<Self>
    where
        Self: Sized,
    {
        None
    }
    /// Appends a part from [`split`](Target::split), drawn over what is here.
    fn merge(&mut self, _part: Self)
    where
        Self: Sized,
    {
    }
}

/// Drawings in a layer worth a thread of their own: a whole view while it
/// zooms, not a tile.
const SPLIT: usize = 2048;

/// Fonts as vello holds them, kept by the address of their bytes and the
/// face among them.
#[derive(Default)]
pub(crate) struct Fonts(Mutex<HashMap<(usize, u32), FontData>>);

impl Fonts {
    pub fn get(&self, bytes: &FontBytes) -> FontData {
        let key = (Arc::as_ptr(&bytes.data) as usize, bytes.index);
        let mut fonts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        fonts
            .entry(key)
            .or_insert_with(|| FontData::new(Blob::new(bytes.data.clone()), bytes.index))
            .clone()
    }
}

pub(crate) fn color(paint: &Paint, palette: &Palette, opacity: f32) -> Color {
    let rgba = Rgba::from(paint.resolve(palette));
    AlphaColor::new([rgba.r, rgba.g, rgba.b, rgba.a * opacity])
}

/// A shape's path in output pixels; a plain rectangle, the most common
/// shape by far, skips the intermediate [`Path`].
fn outline(shape: &Shape, to: &DAffine2) -> BezPath {
    match shape {
        Shape::Rect { rect, radius } if *radius <= 0. => {
            let mut out = BezPath::from_vec(Vec::with_capacity(5));
            for (i, corner) in rect.corners().into_iter().enumerate() {
                let d = to.transform_point2(corner);
                let at = kurbo::Point::new(d.x, d.y);
                if i == 0 {
                    out.move_to(at)
                } else {
                    out.line_to(at)
                }
            }
            out.close_path();
            out
        }
        _ => bez(&shape.to_path(), to),
    }
}

pub(crate) fn bez(path: &Path, to: &DAffine2) -> BezPath {
    let p = |v: DVec2| {
        let d = to.transform_point2(v);
        kurbo::Point::new(d.x, d.y)
    };
    let mut out = BezPath::from_vec(Vec::with_capacity(path.segs.len()));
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

fn polylines(outline: &Outline) -> BezPath {
    let mut out = BezPath::new();
    for (points, closed) in outline {
        for (i, p) in points.iter().enumerate() {
            let at = kurbo::Point::new(p.x, p.y);
            if i == 0 {
                out.move_to(at)
            } else {
                out.line_to(at)
            }
        }
        if *closed {
            out.close_path();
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

pub(crate) fn blend_mode(blend: Blend) -> BlendMode {
    match blend {
        Blend::Normal => Mix::Normal,
        Blend::Multiply => Mix::Multiply,
        Blend::Screen => Mix::Screen,
        Blend::Overlay => Mix::Overlay,
        Blend::Darken => Mix::Darken,
        Blend::Lighten => Mix::Lighten,
        Blend::ColorDodge => Mix::ColorDodge,
        Blend::ColorBurn => Mix::ColorBurn,
        Blend::HardLight => Mix::HardLight,
        Blend::SoftLight => Mix::SoftLight,
        Blend::Difference => Mix::Difference,
        Blend::Exclusion => Mix::Exclusion,
        Blend::Hue => Mix::Hue,
        Blend::Saturation => Mix::Saturation,
        Blend::Color => Mix::Color,
        Blend::Luminosity => Mix::Luminosity,
    }
    .into()
}

/// The outline of a shape flattened in output pixels, as native layers
/// stroke it, so dashes and markers fall in the same places.
pub(crate) fn output_outline(shape: &Shape, full: &DAffine2) -> Outline {
    shape
        .to_path()
        .flatten(0.25 / linear_scale(full).max(1e-300))
        .into_iter()
        .map(|(points, closed)| {
            let points = points.iter().map(|p| full.transform_point2(*p)).collect();
            (points, closed)
        })
        .collect()
}

/// A stroke's width in output pixels.
pub(crate) fn stroke_width(stroke: &Stroke, full: &DAffine2, pixel: f64) -> f64 {
    match stroke.width {
        Length::Pixels(px) => px * pixel,
        Length::World(units) => units * linear_scale(full),
    }
}

/// Draws drawings of a job into a target.
pub(crate) struct Translate<'a> {
    pub job: &'a RasterJob,
    pub text: &'a dyn TextEngine,
    pub fonts: &'a Fonts,
}

impl Translate<'_> {
    pub fn layers(&self, target: &mut (impl Target + Send), cancelled: impl Fn() -> bool) -> bool {
        for layer in &self.job.layers {
            if cancelled() {
                return false;
            }
            let compose = if layer.alone {
                Compose::Copy
            } else {
                Compose::SrcOver
            };
            let blend = BlendMode::new(blend_mode(layer.blend.into()).mix, compose);
            let grouped =
                layer.opacity < 1. || layer.tint.is_some() || blend != BlendMode::default();
            if grouped {
                target.push(None, blend, layer.opacity);
            }
            if let Some(clip) = layer.clip {
                let clip = Shape::Rect {
                    rect: clip,
                    radius: 0.,
                };
                let clip = outline(&clip, &self.job.to_pixels);
                target.push(Some(&clip), BlendMode::default(), 1.);
            }
            if let Some(tint) = layer.tint {
                self.fill_tint(target, tint);
                target.push(None, BlendMode::new(Mix::Screen, Compose::SrcIn), 1.);
            }
            self.drawings(target, &layer.drawings);
            if layer.tint.is_some() {
                target.pop();
            }
            if layer.clip.is_some() {
                target.pop();
            }
            if grouped {
                target.pop();
            }
        }
        true
    }

    /// Fills the group with what a layer is screened over for `tint`: opaque,
    /// as a blend counts only as far as its backdrop covers.
    fn fill_tint(&self, target: &mut impl Target, tint: Hsla) {
        let (width, height) = (f64::from(self.job.width), f64::from(self.job.height));
        let all = kurbo::Rect::new(0., 0., width, height).to_path(0.1);
        let tint = Rgba::from(tint);
        let [r, g, b] = [tint.r, tint.g, tint.b].map(|c| c * tint.a);
        target.fill(&all, &Brush::Solid(Color::new([r, g, b, 1.])), false);
    }

    /// Encodes large layers in parallel parts when the target can split.
    fn drawings<T: Target + Send>(&self, target: &mut T, drawings: &[Arc<Drawing>]) {
        let job = self.job;
        let draw = |target: &mut T, chunk: &[Arc<Drawing>]| {
            for drawing in chunk {
                self.drawing(target, drawing, &job.to_pixels, None, job.native_text);
            }
        };
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let parts = threads.min(drawings.len() / SPLIT);
        let split: Option<Vec<T>> = (1..parts).map(|_| target.split()).collect();
        let Some(split) = split.filter(|split| !split.is_empty()) else {
            draw(target, drawings);
            return;
        };
        let mut chunks = drawings.chunks(drawings.len().div_ceil(parts));
        let first = chunks.next().unwrap_or_default();
        std::thread::scope(|scope| {
            let draw = &draw;
            let running: Vec<_> = chunks
                .zip(split)
                .map(|(chunk, mut part)| {
                    scope.spawn(move || {
                        draw(&mut part, chunk);
                        part
                    })
                })
                .collect();
            draw(target, first);
            for part in running {
                match part.join() {
                    Ok(part) => target.merge(part),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
        });
    }

    fn paint(&self, paint: &Paint, recolor: Option<&Paint>, opacity: f32) -> Color {
        color(recolor.unwrap_or(paint), &self.job.palette, opacity)
    }

    fn stops(&self, stops: &Stops, recolor: Option<&Paint>) -> Vec<(f32, Color)> {
        stops
            .iter()
            .map(|(offset, paint)| (*offset, self.paint(paint, recolor, 1.)))
            .collect()
    }

    fn drawing(
        &self,
        target: &mut impl Target,
        drawing: &Drawing,
        to_pixels: &DAffine2,
        recolor: Option<&Paint>,
        native_text: bool,
    ) {
        let job = self.job;
        let mut layers = 0usize;
        for op in &drawing.ops {
            match op {
                Op::Shape {
                    shape,
                    style,
                    transform,
                } => {
                    let ShapeStyle {
                        fill,
                        stroke,
                        shadow,
                    } = &**style;
                    let full = drawing.to_output(*transform, to_pixels, job.pixel);
                    if let (Some(shadow), Shape::Rect { rect, radius }) = (shadow, shape) {
                        let offset = shadow.offset * job.pixel;
                        let place = Affine::translate((offset.x, offset.y)) * affine(&full);
                        let r = kurbo::Rect::new(rect.min.x, rect.min.y, rect.max.x, rect.max.y);
                        let blur = shadow.blur * job.pixel / linear_scale(&full).max(1e-300);
                        let c = self.paint(&shadow.paint, recolor, 1.);
                        target.shadow(place, r, *radius, blur, c);
                    }
                    // One outline serves the fill and a plain stroke.
                    let path = outline(shape, &full);
                    if let Some(fill) = fill {
                        self.fill(target, shape, &path, fill, &full, recolor);
                    }
                    if let Some(stroke) = stroke {
                        self.stroke(target, shape, &path, stroke, &full, recolor);
                    }
                }
                Op::Text {
                    text,
                    at,
                    style,
                    transform,
                } => {
                    let full = drawing.to_output(*transform, to_pixels, job.pixel);
                    let (angle, size) =
                        drawing.text_on_screen(style, *transform, &full, job.turn, job.pixel);
                    let logical = size / job.pixel;
                    let label = native_text
                        && style.halo.is_none()
                        && drawing.text_in_pixels(style, *transform)
                        && is_level(angle)
                        && logical >= job.legibility;
                    if logical < 1. || label {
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
                    if logical < job.legibility {
                        // Too small to read: a bar of its extent keeps its shape.
                        let bar = kurbo::Rect::new(
                            origin.x,
                            origin.y - shaped.ascent * 0.6,
                            origin.x + shaped.width,
                            origin.y,
                        );
                        let path = place * kurbo::Shape::to_path(&bar, 0.1);
                        target.fill(
                            &path,
                            &Brush::Solid(self.paint(&style.paint, recolor, 0.35)),
                            false,
                        );
                        continue;
                    }
                    if let Some(halo) = style.halo.filter(|_| logical >= HALO_MIN_PIXELS) {
                        let place = DAffine2::from_translation(anchor)
                            * DAffine2::from_angle(angle)
                            * DAffine2::from_translation(origin);
                        if let Some(path) = GlyphRun::from_shaped(&shaped, style.paint).outlines() {
                            self.halo(target, &path, &place, &halo, &full, recolor);
                        }
                    }
                    let run: Vec<(u32, f32, f32)> = shaped
                        .glyphs
                        .iter()
                        .map(|&(id, x)| (id, (origin.x + x) as f32, origin.y as f32))
                        .collect();
                    let font = self.fonts.get(&shaped.font);
                    let c = self.paint(&style.paint, recolor, 1.);
                    target.glyphs(&font, size as f32, place, c, &run);
                }
                Op::Glyphs {
                    run,
                    at,
                    transform,
                    halo,
                } => {
                    let full = drawing.to_output(*transform, to_pixels, job.pixel);
                    let em = run.size * linear_scale(&full) / job.pixel;
                    let placed = full * DAffine2::from_translation(*at);
                    if let Some(halo) = halo.filter(|_| em >= HALO_MIN_PIXELS)
                        && let Some(path) = run.outlines()
                    {
                        self.halo(target, &path, &placed, &halo, &full, recolor);
                    }
                    let place = affine(&placed);
                    let glyphs: Vec<(u32, f32, f32)> = run
                        .glyphs
                        .iter()
                        .map(|&(id, offset)| (id, offset.x as f32, offset.y as f32))
                        .collect();
                    let font = self.fonts.get(&run.font);
                    let c = self.paint(&run.paint, recolor, 1.);
                    target.glyphs(&font, run.size as f32, place, c, &glyphs);
                }
                Op::Clip { shape, transform } => {
                    let full = drawing.to_output(*transform, to_pixels, job.pixel);
                    target.push(
                        Some(&bez(&shape.to_path(), &full)),
                        BlendMode::default(),
                        1.,
                    );
                    layers += 1;
                }
                Op::Group { opacity, blend } => {
                    target.push(None, blend_mode(*blend), *opacity);
                    layers += 1;
                }
                Op::PopClip | Op::PopGroup => {
                    if layers > 0 {
                        target.pop();
                        layers -= 1;
                    }
                }
                Op::Symbol {
                    symbol,
                    transform,
                    paint,
                } => {
                    let full = drawing.to_output(*transform, to_pixels, job.pixel);
                    let recolor = paint.as_ref().or(recolor);
                    self.drawing(target, &symbol.0, &full, recolor, false);
                }
                Op::Image {
                    image,
                    rect,
                    opacity,
                    sampling,
                    transform,
                } => {
                    let full = drawing.to_output(*transform, to_pixels, job.pixel);
                    let size = rect.size();
                    let texel = DVec2::new(f64::from(image.width()), f64::from(image.height()));
                    let place = full
                        * DAffine2::from_translation(rect.min)
                        * DAffine2::from_scale(size / texel);
                    let nearest = *sampling == ImageSampling::Nearest;
                    target.image(image, affine(&place), *opacity, nearest);
                }
            }
        }
        for _ in 0..layers {
            target.pop();
        }
    }

    /// The halo of glyph outlines placed by `place`, its width through
    /// `full`, the text's transform.
    fn halo(
        &self,
        target: &mut impl Target,
        outlines: &Path,
        place: &DAffine2,
        halo: &Halo,
        full: &DAffine2,
        recolor: Option<&Paint>,
    ) {
        let stroke = halo.stroke();
        let width = stroke_width(&stroke, full, self.job.pixel);
        let color = self.paint(&halo.paint, recolor, 1.);
        target.stroke(&bez(outlines, place), &stroke_style(&stroke, width), color);
    }

    fn fill(
        &self,
        target: &mut impl Target,
        shape: &Shape,
        path: &BezPath,
        fill: &Fill,
        full: &DAffine2,
        recolor: Option<&Paint>,
    ) {
        let brush = match fill {
            Fill::Solid(paint) => Brush::Solid(self.paint(paint, recolor, 1.)),
            Fill::Linear { from, to, stops } => {
                let g = peniko::Gradient::new_linear((from.x, from.y), (to.x, to.y))
                    .with_stops(self.stops(stops, recolor).as_slice());
                Brush::Gradient(g, affine(full))
            }
            Fill::Radial {
                center,
                radius,
                stops,
            } => {
                let g = peniko::Gradient::new_radial((center.x, center.y), *radius as f32)
                    .with_stops(self.stops(stops, recolor).as_slice());
                Brush::Gradient(g, affine(full))
            }
            Fill::Hatch {
                paint,
                angle,
                spacing,
                width,
            } => {
                let pixel = self.job.pixel;
                let scale = linear_scale(full);
                let along = full.transform_vector2(DVec2::from_angle(*angle));
                let bounds = kurbo::Shape::bounding_box(path);
                let lines = hatch(
                    DVec2::new(bounds.x0, bounds.y0),
                    DVec2::new(bounds.x1, bounds.y1),
                    full.transform_point2(DVec2::ZERO),
                    along.y.atan2(along.x),
                    spacing.pixels(scale / pixel) * pixel,
                );
                let outline: Outline = lines.iter().map(|l| (l.to_vec(), false)).collect();
                let w = width.pixels(scale / pixel) * pixel;
                target.push(Some(path), BlendMode::default(), 1.);
                let c = self.paint(paint, recolor, 1.);
                target.stroke(&polylines(&outline), &kurbo::Stroke::new(w), c);
                target.pop();
                return;
            }
        };
        target.fill(path, &brush, shape.even_odd());
    }

    fn stroke(
        &self,
        target: &mut impl Target,
        shape: &Shape,
        path: &BezPath,
        stroke: &Stroke,
        full: &DAffine2,
        recolor: Option<&Paint>,
    ) {
        let job = self.job;
        let width = stroke_width(stroke, full, job.pixel);
        let c = |opacity| self.paint(&stroke.paint, recolor, opacity);
        if !stroke.is_styled() {
            target.stroke(path, &stroke_style(stroke, width), c(1.));
            return;
        }
        let scale = Scale {
            pixel: job.pixel,
            per_unit: linear_scale(full),
            min_dash: job.min_dash * job.pixel,
        };
        let parts = stroke_parts(output_outline(shape, full), stroke, width, scale);
        let style = stroke_style(stroke, width);
        target.stroke(&polylines(&parts.lines), &style, c(parts.opacity));
        for marker in &parts.filled {
            target.fill(&polylines(marker), &Brush::Solid(c(1.)), false);
        }
        for marker in &parts.stroked {
            target.stroke(&polylines(marker), &style, c(1.));
        }
    }
}

pub(crate) fn affine(t: &DAffine2) -> Affine {
    let m = t.matrix2;
    Affine::new([
        m.x_axis.x,
        m.x_axis.y,
        m.y_axis.x,
        m.y_axis.y,
        t.translation.x,
        t.translation.y,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_of_one_file_are_kept_apart() {
        let data = Arc::new(vec![0u8; 4]);
        let fonts = Fonts::default();
        let face = |index| {
            let data = data.clone();
            fonts.get(&FontBytes { data, index }).index
        };
        assert_eq!([face(0), face(1), face(0)], [0, 1, 0]);
    }
}
