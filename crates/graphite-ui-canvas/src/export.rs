//! Drawings as SVG: shapes as paths, text as text, in the same output
//! coordinates the rasterisers use, so dashes and markers match them.
use crate::bitmap::ImageSampling;
use crate::drawing::{Drawing, Op, Shape};
use crate::geom::{WorldRect, linear_scale};
use crate::layer::{DrawQuery, DrawSink, LayerBlend, LayerProps};
use crate::paint::{Align, Baseline, Blend, Fill, Halo, Paint, Path, Seg, Stops, Stroke};
use crate::plan::LayerEntry;
use crate::render::{output_outline, stroke_width};
use crate::style::{Outline, Scale, hatch, stroke_parts};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::Rgba;
use graphite_ui::theme::{self, Palette};
use graphite_ui_view::LodPolicy;
use std::fmt::Write;

/// What [`export_svg`] writes.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SvgOptions {
    /// The world rectangle written; `None` for every visible layer's bounds.
    pub region: Option<WorldRect>,
    /// SVG units per world unit; pixel-sized marks are this many units per pixel.
    pub scale: f64,
    pub palette: Palette,
    /// A rectangle under everything; `None` leaves it clear.
    pub background: Option<Paint>,
    pub lod: LodPolicy,
}

impl Default for SvgOptions {
    fn default() -> Self {
        Self {
            region: None,
            scale: 1.,
            palette: theme::palette(),
            background: None,
            lod: LodPolicy::default(),
        }
    }
}

/// The visible layers as an SVG document, y down, with text as `<text>`.
pub fn export_svg(layers: &[LayerEntry], options: &SvgOptions) -> String {
    let shown = || layers.iter().filter(|e| e.props.visible);
    let region = options.region.unwrap_or_else(|| {
        shown()
            .map(|e| e.layer.bounds())
            .fold(WorldRect::EMPTY, WorldRect::union)
    });
    let scale = options.scale.max(1e-9);
    let size = if region.is_empty() {
        DVec2::ZERO
    } else {
        region.size() * scale
    };
    let to_svg =
        DAffine2::from_scale(DVec2::splat(scale)) * DAffine2::from_translation(-region.min);
    let mut out = Svg {
        body: String::new(),
        next: 0,
        palette: options.palette,
    };
    if let Some(paint) = options.background {
        let (fill, alpha) = out.color(&paint, None);
        let _ = write!(
            out.body,
            r#"<rect width="{}" height="{}" fill="{fill}" fill-opacity="{alpha}"/>"#,
            size.x, size.y
        );
    }
    for entry in shown() {
        let Some(region) = entry.props.clipped(region) else {
            continue;
        };
        let mut sink = DrawSink::default();
        entry.layer.draw(
            &DrawQuery {
                region,
                pixels_per_unit: scale,
                lod: &options.lod,
                texts_only: false,
                max_texts: usize::MAX,
                hidden: &[],
                part: false,
            },
            &mut sink,
        );
        out.layer(&entry.props, &to_svg);
        for drawing in &sink.drawings {
            out.drawing(drawing, &to_svg, None);
        }
        out.body.push_str("</g>");
    }
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">{}</svg>"#,
        out.body,
        w = size.x,
        h = size.y,
    )
}

struct Svg {
    body: String,
    next: usize,
    palette: Palette,
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn path_data(path: &Path, to: &DAffine2) -> String {
    let p = |v: DVec2| {
        let v = to.transform_point2(v);
        format!("{} {}", v.x, v.y)
    };
    path.segs
        .iter()
        .map(|seg| match *seg {
            Seg::Move(a) => format!("M{}", p(a)),
            Seg::Line(a) => format!("L{}", p(a)),
            Seg::Quad(c, a) => format!("Q{} {}", p(c), p(a)),
            Seg::Cubic(c1, c2, a) => format!("C{} {} {}", p(c1), p(c2), p(a)),
            Seg::Close => "Z".into(),
        })
        .collect()
}

fn outline_data(outline: &Outline) -> String {
    let mut d = String::new();
    for (points, closed) in outline {
        for (i, v) in points.iter().enumerate() {
            let _ = write!(d, "{}{} {}", if i == 0 { 'M' } else { 'L' }, v.x, v.y);
        }
        if *closed {
            d.push('Z');
        }
    }
    d
}

fn matrix(t: &DAffine2) -> String {
    let m = t.matrix2;
    format!(
        "matrix({} {} {} {} {} {})",
        m.x_axis.x, m.x_axis.y, m.y_axis.x, m.y_axis.y, t.translation.x, t.translation.y
    )
}

impl Svg {
    /// Opens the group of a layer.
    fn layer(&mut self, props: &LayerProps, to_svg: &DAffine2) {
        let mut style = String::new();
        if let Some(tint) = props.tint {
            let id = self.id("tint");
            let c = Rgba::from(tint);
            let _ = write!(
                self.body,
                r#"<filter id="{id}" color-interpolation-filters="sRGB"><feComponentTransfer>"#
            );
            for (name, channel) in [("R", c.r), ("G", c.g), ("B", c.b)] {
                let least = channel * c.a;
                let _ = write!(
                    self.body,
                    r#"<feFunc{name} type="linear" slope="{}" intercept="{least}"/>"#,
                    1. - least
                );
            }
            self.body.push_str("</feComponentTransfer></filter>");
            let _ = write!(style, r#" filter="url(#{id})""#);
        }
        if let Some(clip) = props.clip {
            let id = self.id("clip");
            let rect = Shape::Rect {
                rect: clip,
                radius: 0.,
            };
            let d = path_data(&rect.to_path(), to_svg);
            let _ = write!(
                self.body,
                r#"<clipPath id="{id}"><path d="{d}"/></clipPath>"#
            );
            let _ = write!(style, r#" clip-path="url(#{id})""#);
        }
        if props.blend != LayerBlend::Normal {
            let blend = Blend::from(props.blend).name();
            let _ = write!(style, r#" style="mix-blend-mode:{blend}""#);
        }
        let _ = write!(self.body, r#"<g opacity="{}"{style}>"#, props.opacity);
    }
    fn id(&mut self, kind: &str) -> String {
        self.next += 1;
        format!("{kind}{}", self.next)
    }
    fn color(&self, paint: &Paint, recolor: Option<&Paint>) -> (String, f32) {
        let c = recolor.unwrap_or(paint).resolve(&self.palette).to_rgb();
        let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        let hex = format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b));
        (hex, c.a)
    }
    /// The attributes that stroke a halo under the fill, its width through `full`.
    fn halo(&self, halo: Option<&Halo>, full: &DAffine2, recolor: Option<&Paint>) -> String {
        let Some(halo) = halo else {
            return String::new();
        };
        let (c, a) = self.color(&halo.paint, recolor);
        let width = stroke_width(&halo.stroke(), full, 1.);
        format!(
            r#" stroke="{c}" stroke-opacity="{a}" stroke-width="{width}" stroke-linejoin="round" paint-order="stroke""#
        )
    }
    fn stops(&mut self, stops: &Stops, recolor: Option<&Paint>) -> String {
        stops
            .iter()
            .map(|(offset, paint)| {
                let (c, a) = self.color(paint, recolor);
                format!(r#"<stop offset="{offset}" stop-color="{c}" stop-opacity="{a}"/>"#)
            })
            .collect()
    }

    fn drawing(&mut self, drawing: &Drawing, to_svg: &DAffine2, recolor: Option<&Paint>) {
        let mut open = 0usize;
        for op in &drawing.ops {
            match op {
                Op::Shape {
                    shape,
                    style,
                    transform,
                } => {
                    let full = drawing.to_output(*transform, to_svg, 1.);
                    if let (Some(shadow), Shape::Rect { rect, radius }) = (&style.shadow, shape) {
                        let id = self.id("shadow");
                        let (c, a) = self.color(&shadow.paint, recolor);
                        let place = DAffine2::from_translation(shadow.offset) * full;
                        let _ = write!(
                            self.body,
                            r#"<filter id="{id}"><feGaussianBlur stdDeviation="{}"/></filter><rect x="{}" y="{}" width="{}" height="{}" rx="{radius}" fill="{c}" fill-opacity="{a}" filter="url(#{id})" transform="{}"/>"#,
                            shadow.blur / linear_scale(&full).max(1e-300),
                            rect.min.x,
                            rect.min.y,
                            rect.size().x,
                            rect.size().y,
                            matrix(&place),
                        );
                    }
                    if let Some(fill) = &style.fill {
                        self.fill(shape, fill, &full, recolor);
                    }
                    if let Some(stroke) = &style.stroke {
                        self.stroke(shape, stroke, &full, recolor);
                    }
                }
                Op::Text {
                    text,
                    at,
                    style,
                    transform,
                } => {
                    let full = drawing.to_output(*transform, to_svg, 1.);
                    let (angle, size) = drawing.text_on_screen(style, *transform, &full, 0., 1.);
                    let anchor = full.transform_point2(*at);
                    let (c, a) = self.color(&style.paint, recolor);
                    let align = match style.align {
                        Align::Start => "start",
                        Align::Center => "middle",
                        Align::End => "end",
                    };
                    let baseline = match style.baseline {
                        Baseline::Top => "text-before-edge",
                        Baseline::Middle => "central",
                        Baseline::Alphabetic => "alphabetic",
                        Baseline::Bottom => "text-after-edge",
                    };
                    let family = style.family.clone().unwrap_or_else(theme::ui_family);
                    let halo = self.halo(style.halo.as_ref(), &full, recolor);
                    let _ = write!(
                        self.body,
                        r#"<text x="{}" y="{}" font-size="{size}" font-family="{}" fill="{c}" fill-opacity="{a}"{halo} text-anchor="{align}" dominant-baseline="{baseline}" transform="rotate({} {} {})">{}</text>"#,
                        anchor.x,
                        anchor.y,
                        escape(&family),
                        angle.to_degrees(),
                        anchor.x,
                        anchor.y,
                        escape(text),
                    );
                }
                Op::Glyphs {
                    run,
                    at,
                    transform,
                    halo,
                } => {
                    let full = drawing.to_output(*transform, to_svg, 1.);
                    if let Some(outlines) = run.outlines() {
                        let (c, a) = self.color(&run.paint, recolor);
                        let d = path_data(&outlines, &(full * DAffine2::from_translation(*at)));
                        let halo = self.halo(halo.as_ref(), &full, recolor);
                        let _ = write!(
                            self.body,
                            r#"<path d="{d}" fill="{c}" fill-opacity="{a}"{halo}/>"#
                        );
                    }
                }
                Op::Clip { shape, transform } => {
                    let full = drawing.to_output(*transform, to_svg, 1.);
                    let id = self.id("clip");
                    let d = path_data(&shape.to_path(), &full);
                    let _ = write!(
                        self.body,
                        r#"<clipPath id="{id}"><path d="{d}"/></clipPath><g clip-path="url(#{id})">"#
                    );
                    open += 1;
                }
                Op::Group { opacity, blend } => {
                    let blend = blend.name();
                    let _ = write!(
                        self.body,
                        r#"<g opacity="{opacity}" style="mix-blend-mode:{blend}">"#
                    );
                    open += 1;
                }
                Op::PopClip | Op::PopGroup => {
                    if open > 0 {
                        self.body.push_str("</g>");
                        open -= 1;
                    }
                }
                Op::Symbol {
                    symbol,
                    transform,
                    paint,
                } => {
                    let full = drawing.to_output(*transform, to_svg, 1.);
                    self.drawing(&symbol.0, &full, paint.as_ref().or(recolor));
                }
                Op::Image {
                    image,
                    rect,
                    opacity,
                    sampling,
                    transform,
                } => {
                    let full = drawing.to_output(*transform, to_svg, 1.);
                    let place = full
                        * DAffine2::from_translation(rect.min)
                        * DAffine2::from_scale(
                            rect.size() / DVec2::new(image.width().into(), image.height().into()),
                        );
                    let pixelated = if *sampling == ImageSampling::Nearest {
                        r#" image-rendering="pixelated""#
                    } else {
                        ""
                    };
                    let _ = write!(
                        self.body,
                        r#"<image width="{}" height="{}" opacity="{opacity}" transform="{}"{pixelated} href="data:image/png;base64,{}"/>"#,
                        image.width(),
                        image.height(),
                        matrix(&place),
                        image.png_base64(),
                    );
                }
            }
        }
        for _ in 0..open {
            self.body.push_str("</g>");
        }
    }

    fn fill(&mut self, shape: &Shape, fill: &Fill, full: &DAffine2, recolor: Option<&Paint>) {
        let d = path_data(&shape.to_path(), full);
        let rule = if shape.even_odd() {
            "evenodd"
        } else {
            "nonzero"
        };
        let paint = match fill {
            Fill::Solid(paint) => {
                let (c, a) = self.color(paint, recolor);
                format!(r#"fill="{c}" fill-opacity="{a}""#)
            }
            Fill::Linear { from, to, stops } => {
                let id = self.id("gradient");
                let stops = self.stops(stops, recolor);
                let _ = write!(
                    self.body,
                    r#"<linearGradient id="{id}" gradientUnits="userSpaceOnUse" x1="{}" y1="{}" x2="{}" y2="{}" gradientTransform="{}">{stops}</linearGradient>"#,
                    from.x,
                    from.y,
                    to.x,
                    to.y,
                    matrix(full),
                );
                format!(r#"fill="url(#{id})""#)
            }
            Fill::Radial {
                center,
                radius,
                stops,
            } => {
                let id = self.id("gradient");
                let stops = self.stops(stops, recolor);
                let _ = write!(
                    self.body,
                    r#"<radialGradient id="{id}" gradientUnits="userSpaceOnUse" cx="{}" cy="{}" r="{radius}" gradientTransform="{}">{stops}</radialGradient>"#,
                    center.x,
                    center.y,
                    matrix(full),
                );
                format!(r#"fill="url(#{id})""#)
            }
            Fill::Hatch {
                paint,
                angle,
                spacing,
                width,
            } => {
                let scale = linear_scale(full);
                let along = full.transform_vector2(DVec2::from_angle(*angle));
                let bounds = shape.bounds().transform(full);
                let lines = hatch(
                    bounds.min,
                    bounds.max,
                    full.transform_point2(DVec2::ZERO),
                    along.y.atan2(along.x),
                    spacing.pixels(scale),
                );
                let outline: Outline = lines.iter().map(|l| (l.to_vec(), false)).collect();
                let (c, a) = self.color(paint, recolor);
                let id = self.id("clip");
                let _ = write!(
                    self.body,
                    r#"<clipPath id="{id}"><path d="{d}" clip-rule="{rule}"/></clipPath><path d="{}" clip-path="url(#{id})" fill="none" stroke="{c}" stroke-opacity="{a}" stroke-width="{}"/>"#,
                    outline_data(&outline),
                    width.pixels(scale),
                );
                return;
            }
        };
        let _ = write!(self.body, r#"<path d="{d}" fill-rule="{rule}" {paint}/>"#);
    }

    fn stroke(&mut self, shape: &Shape, stroke: &Stroke, full: &DAffine2, recolor: Option<&Paint>) {
        let width = stroke_width(stroke, full, 1.);
        let (c, a) = self.color(&stroke.paint, recolor);
        let join = format!("{:?}", stroke.join).to_lowercase();
        let cap = format!("{:?}", stroke.cap).to_lowercase();
        let line = |body: &mut String, d: String, alpha: f32| {
            let _ = write!(
                body,
                r#"<path d="{d}" fill="none" stroke="{c}" stroke-opacity="{alpha}" stroke-width="{width}" stroke-linejoin="{join}" stroke-linecap="{cap}"/>"#
            );
        };
        if !stroke.is_styled() {
            line(&mut self.body, path_data(&shape.to_path(), full), a);
            return;
        }
        let scale = Scale {
            pixel: 1.,
            per_unit: linear_scale(full),
            min_dash: 0.,
        };
        let parts = stroke_parts(output_outline(shape, full), stroke, width, scale);
        line(
            &mut self.body,
            outline_data(&parts.lines),
            a * parts.opacity,
        );
        for marker in &parts.filled {
            let _ = write!(
                self.body,
                r#"<path d="{}" fill="{c}" fill-opacity="{a}"/>"#,
                outline_data(marker)
            );
        }
        for marker in &parts.stroked {
            line(&mut self.body, outline_data(marker), a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::item::{Label, Rect};
    use crate::layer::{ItemLayer, LayerProps};
    use crate::paint::{Dash, Length, ShapeStyle, TextStyle, Token};
    use crate::{CanvasImage, ImmediateLayer, ItemId, LayerId};
    use graphite_ui::gpui_kit::Hsla;

    #[test]
    fn layers_export_as_paths_text_and_images() {
        let mut layer = ItemLayer::new();
        let rect = WorldRect::new(DVec2::ZERO, DVec2::new(40., 20.));
        let dashed = Stroke::new(Token::Text, Length::Pixels(1.)).dash(Dash::pixels(&[4., 2.]));
        layer.insert(
            ItemId(1),
            Rect::new(rect, ShapeStyle::filled(Token::Accent).stroke(dashed)),
        );
        let label = Label::new("A & B", DVec2::new(5., 30.), TextStyle::default());
        layer.insert(ItemId(2), label);
        let halo = Halo::new(Token::Background, Length::Pixels(3.));
        let haloed = Label::new("C", DVec2::new(5., 36.), TextStyle::default().halo(halo));
        layer.insert(ItemId(3), haloed);
        let image = CanvasImage::from_rgba(1, 1, vec![255; 4]).expect("a pixel");
        let pictured =
            ImmediateLayer::new(move |p, _| p.image(rect, &image, 1., ImageSampling::Nearest));
        let entry = |id, name, layer: Box<dyn crate::CanvasLayer>| LayerEntry {
            id: LayerId(id),
            props: LayerProps::new(name),
            layer,
        };
        let mut styled = entry(2, "styled", Box::new(ItemLayer::new()));
        let blue = Hsla::from(Rgba {
            r: 0.2,
            g: 0.4,
            b: 0.8,
            a: 0.5,
        });
        styled.props = styled
            .props
            .tint(blue)
            .blend(LayerBlend::Multiply)
            .clip(rect);
        let picture = ImmediateLayer::new(move |p, _| p.rect(rect, &ShapeStyle::default()));
        let mut clipped_away = entry(3, "clipped away", Box::new(picture));
        clipped_away.props = clipped_away.props.clip(WorldRect::EMPTY);
        let entries = [
            entry(0, "shapes", Box::new(layer)),
            entry(1, "image", Box::new(pictured)),
            styled,
            clipped_away,
        ];
        let options = SvgOptions {
            region: Some(WorldRect::new(DVec2::ZERO, DVec2::splat(40.))),
            scale: 2.,
            ..SvgOptions::default()
        };
        let svg = export_svg(&entries, &options);
        // (what must appear, why)
        for (part, why) in [
            (r#"viewBox="0 0 80"#, "the region at twice the size"),
            ("<path d=\"M0 0L80 0", "the rectangle in output units"),
            ("A &amp; B</text>", "text as escaped text"),
            ("stroke-width=\"1\"", "a pixel stroke stays a pixel"),
            ("data:image/png;base64,", "images embedded"),
            (
                r#"stroke-width="3" stroke-linejoin="round" paint-order="stroke""#,
                "a halo stroked under its text",
            ),
            (r#"<g opacity="1"><path"#, "a plain layer without a style"),
            (
                r#"filter="url(#tint1)" clip-path="url(#clip2)" style="mix-blend-mode:multiply""#,
                "a tint, a clip and a blend mode",
            ),
            (
                r#"<feFuncB type="linear" slope="0.6" intercept="0.4"/>"#,
                "black to the tint at half strength, white to white",
            ),
            (
                r#"<clipPath id="clip2"><path d="M0 0L80 0"#,
                "the clip in output units",
            ),
        ] {
            assert!(svg.contains(part), "{why}: {svg}");
        }
        assert_eq!(svg.matches("<g opacity").count(), 3, "none clipped away");
    }
}
