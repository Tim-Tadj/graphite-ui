//! Paints drawings, labels and outlines with GPUI's own primitives. Paths of
//! a band are tessellated here with 32-bit indices and merged into one GPUI
//! path per paint and clip.
use crate::bitmap::ImageSampling;
use crate::drawing::{Drawing, Op, Shape, is_level};
use crate::geom::{WorldRect, linear_scale};
use crate::paint::{Cap, Fill, Join, Paint, Stroke};
use crate::plan::{PlacedLabel, level_texts, place_labels};
use crate::render::{output_outline, stroke_width};
use crate::style::{Scale, stroke_parts};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Corners, Font, Hsla, Path, Pixels, Point, RenderImage,
    SharedString, TextAlign, TextRun, Window, point, px, quad, size,
};
use graphite_ui::theme::{self, Palette};
use lyon_tessellation::math::point as lpoint;
use lyon_tessellation::path::Path as LyonPath;
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex, LineCap, LineJoin,
    StrokeOptions, StrokeTessellator, StrokeVertex, VertexBuffers,
};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Copy)]
pub(crate) struct Painting<'a> {
    pub to_screen: DAffine2,
    /// The view's rotation on screen.
    pub turn: f64,
    /// The canvas's top left in the window.
    pub origin: Point<Pixels>,
    pub palette: &'a Palette,
    pub opacity: f32,
    /// Dashes shorter than this many pixels draw solid.
    pub min_dash: f64,
    /// Replaces every paint, inside a symbol placed with one.
    pub recolor: Option<Paint>,
}

impl Painting<'_> {
    fn at(&self, screen: DVec2) -> Point<Pixels> {
        point(
            self.origin.x + px(screen.x as f32),
            self.origin.y + px(screen.y as f32),
        )
    }
    fn color(&self, paint: &Paint) -> Hsla {
        let paint = self.recolor.as_ref().unwrap_or(paint);
        paint.resolve(self.palette).opacity(self.opacity)
    }
    fn bounds(&self, rect: WorldRect) -> Bounds<Pixels> {
        let size_px = rect.size();
        Bounds::new(
            self.at(rect.min),
            size(px(size_px.x as f32), px(size_px.y as f32)),
        )
    }
}

fn axis_aligned(t: &DAffine2) -> bool {
    t.matrix2.x_axis.y.abs() < 1e-9 && t.matrix2.y_axis.x.abs() < 1e-9
}

type MaskKey = Option<[u32; 4]>;

fn mask_key(mask: Option<Bounds<Pixels>>) -> MaskKey {
    mask.map(|b| {
        [b.origin.x, b.origin.y, b.size.width, b.size.height].map(|v| f32::from(v).to_bits())
    })
}

/// The paths of one band: triangles merged per colour and clip, painted in
/// one GPUI path each when the band ends.
#[derive(Default)]
pub(crate) struct Batch {
    fill: FillTessellator,
    stroke: StrokeTessellator,
    buffers: VertexBuffers<DVec2, u32>,
    paths: Vec<(Hsla, Option<Bounds<Pixels>>, Path<Pixels>)>,
    index: HashMap<([u32; 4], MaskKey), usize>,
    /// Images painted, by id, so the view can drop them from GPUI's atlas
    /// once they are no longer shown.
    pub images: Vec<(u64, Arc<RenderImage>)>,
}

impl Batch {
    pub fn new() -> Self {
        Self::default()
    }

    fn polyline(points: &[DVec2], closed: bool) -> LyonPath {
        let mut builder = LyonPath::builder();
        let mut points = points.iter().map(|p| lpoint(p.x as f32, p.y as f32));
        if let Some(first) = points.next() {
            builder.begin(first);
            for p in points {
                builder.line_to(p);
            }
            builder.end(closed);
        }
        builder.build()
    }

    fn fill(
        &mut self,
        outline: &[(Vec<DVec2>, bool)],
        even_odd: bool,
        color: Hsla,
        mask: Option<Bounds<Pixels>>,
    ) {
        let mut builder = LyonPath::builder();
        for (points, _) in outline {
            let mut points = points.iter().map(|p| lpoint(p.x as f32, p.y as f32));
            if let Some(first) = points.next() {
                builder.begin(first);
                for p in points {
                    builder.line_to(p);
                }
                builder.end(true);
            }
        }
        let path = builder.build();
        self.buffers.vertices.clear();
        self.buffers.indices.clear();
        let rule = if even_odd {
            FillRule::EvenOdd
        } else {
            FillRule::NonZero
        };
        let options = FillOptions::tolerance(0.1).with_fill_rule(rule);
        let made = self.fill.tessellate_path(
            &path,
            &options,
            &mut BuffersBuilder::new(&mut self.buffers, |v: FillVertex| {
                DVec2::new(f64::from(v.position().x), f64::from(v.position().y))
            }),
        );
        if made.is_ok() {
            self.flush_buffers(color, mask);
        }
    }

    fn stroke(
        &mut self,
        outline: &[(Vec<DVec2>, bool)],
        stroke: &Stroke,
        width: f64,
        color: Hsla,
        mask: Option<Bounds<Pixels>>,
    ) {
        let join = match stroke.join {
            Join::Miter => LineJoin::Miter,
            Join::Round => LineJoin::Round,
            Join::Bevel => LineJoin::Bevel,
        };
        let cap = match stroke.cap {
            Cap::Butt => LineCap::Butt,
            Cap::Round => LineCap::Round,
            Cap::Square => LineCap::Square,
        };
        let options = StrokeOptions::tolerance(0.1)
            .with_line_width(width as f32)
            .with_line_join(join)
            .with_line_cap(cap);
        self.buffers.vertices.clear();
        self.buffers.indices.clear();
        for (points, closed) in outline {
            let path = Self::polyline(points, *closed);
            let _ = self.stroke.tessellate_path(
                &path,
                &options,
                &mut BuffersBuilder::new(&mut self.buffers, |v: StrokeVertex| {
                    DVec2::new(f64::from(v.position().x), f64::from(v.position().y))
                }),
            );
        }
        self.flush_buffers(color, mask);
    }

    /// A rectangle's border `width` thick inside its edge, as a quad draws
    /// it, merged into the path of its colour.
    fn frame(&mut self, rect: WorldRect, width: f64, color: Hsla, mask: Option<Bounds<Pixels>>) {
        self.buffers.vertices.clear();
        self.buffers.indices.clear();
        let w = width.min(rect.size().min_element() / 2.);
        let (a, b) = (rect.min, rect.max);
        let sides = [
            (a, DVec2::new(b.x, a.y + w)),
            (DVec2::new(a.x, b.y - w), b),
            (DVec2::new(a.x, a.y + w), DVec2::new(a.x + w, b.y - w)),
            (DVec2::new(b.x - w, a.y + w), DVec2::new(b.x, b.y - w)),
        ];
        for (lo, hi) in sides {
            let n = self.buffers.vertices.len() as u32;
            self.buffers
                .vertices
                .extend([lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)]);
            self.buffers
                .indices
                .extend([n, n + 1, n + 2, n, n + 2, n + 3]);
        }
        self.flush_buffers(color, mask);
    }

    fn flush_buffers(&mut self, color: Hsla, mask: Option<Bounds<Pixels>>) {
        let Some(first) = self.buffers.vertices.first() else {
            return;
        };
        let key = (
            [color.h, color.s, color.l, color.a].map(f32::to_bits),
            mask_key(mask),
        );
        let slot = *self.index.entry(key).or_insert_with(|| {
            let start = point(px(first.x as f32), px(first.y as f32));
            self.paths.push((color, mask, Path::new(start)));
            self.paths.len() - 1
        });
        let path = &mut self.paths[slot].2;
        let at = |v: DVec2| point(px(v.x as f32), px(v.y as f32));
        let st = (point(0., 1.), point(0., 1.), point(0., 1.));
        for tri in self.buffers.indices.chunks_exact(3) {
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|i| at(self.buffers.vertices[i as usize]));
            path.push_triangle((a, b, c), st);
        }
    }

    /// Paints the merged paths; returns how many.
    pub fn finish(self, window: &mut Window) -> usize {
        let count = self.paths.len();
        for (color, mask, path) in self.paths {
            window.with_content_mask(mask.map(|bounds| ContentMask { bounds }), |window| {
                window.paint_path(path, color);
            });
        }
        count
    }
}

/// Whether GPUI cannot draw a drawing as it is: text at an angle on
/// screen, a clip that is not an axis-aligned rectangle there, gradients,
/// hatches, shadows, groups, glyph runs, or a symbol with any of them or with text.
pub(crate) fn needs_sprite(drawing: &Drawing, painting: &Painting) -> bool {
    drawing.ops.iter().any(|op| match op {
        Op::Clip {
            shape: Shape::Rect { radius, .. },
            transform,
        } => *radius > 0. || !axis_aligned(&drawing.to_output(*transform, &painting.to_screen, 1.)),
        Op::Clip { .. } | Op::Group { .. } | Op::Glyphs { .. } => true,
        Op::Shape { style, .. } => {
            style.shadow.is_some() || style.fill.as_ref().is_some_and(|f| f.solid().is_none())
        }
        Op::Text {
            style, transform, ..
        } => {
            let full = drawing.to_output(*transform, &painting.to_screen, 1.);
            let (angle, size) = drawing.text_on_screen(style, *transform, &full, painting.turn, 1.);
            size >= 1. && !is_level(angle)
        }
        Op::Symbol {
            symbol, transform, ..
        } => {
            let placed = Painting {
                to_screen: drawing.to_output(*transform, &painting.to_screen, 1.),
                ..*painting
            };
            symbol.0.has_text() || needs_sprite(&symbol.0, &placed)
        }
        Op::Image {
            image,
            rect,
            opacity,
            sampling,
            transform,
        } => {
            let full = drawing.to_output(*transform, &painting.to_screen, 1.);
            let upright = full.matrix2.x_axis.x > 0. && full.matrix2.y_axis.y > 0.;
            let texel = rect.transform(&full).size().x / f64::from(image.width());
            let magnified = *sampling == ImageSampling::Nearest && texel > 1.01;
            !(axis_aligned(&full) && upright) || *opacity * painting.opacity < 1. || magnified
        }
        Op::PopClip | Op::PopGroup => false,
    })
}

/// Adds a drawing to `batch`, painting quads and level text at once.
pub(crate) fn paint_drawing(
    drawing: &Drawing,
    painting: &Painting,
    batch: &mut Batch,
    window: &mut Window,
    cx: &mut App,
) {
    let mut masks: Vec<Option<Bounds<Pixels>>> = Vec::new();
    for op in &drawing.ops {
        let mask = masks.last().copied().flatten();
        match op {
            Op::Shape {
                shape,
                style,
                transform,
            } => {
                let (fill, stroke) = (&style.fill, &style.stroke);
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let fill = fill.as_ref().and_then(Fill::solid);
                let width = stroke.as_ref().map(|s| stroke_width(s, &full, 1.));
                if axis_aligned(&full)
                    && !stroke.as_ref().is_some_and(Stroke::is_styled)
                    && let Some(rect) = quad_bounds(shape, &full)
                {
                    if fill.is_none()
                        && let (Some(stroke), Some(width), Shape::Rect { radius, .. }) =
                            (stroke, width, shape)
                        && *radius == 0.
                    {
                        // One merged path, not a quad each: GPUI's scene costs per primitive.
                        let offset = painting_offset(painting);
                        let rect = WorldRect::new(rect.min + offset, rect.max + offset);
                        batch.frame(rect, width, painting.color(&stroke.paint), mask);
                        continue;
                    }
                    let radius = match shape {
                        Shape::Rect { radius, .. } => *radius * linear_scale(&full),
                        Shape::Ellipse { .. } => rect.size().min_element() / 2.,
                        _ => 0.,
                    };
                    let background = fill.map_or(Hsla::transparent_black(), |f| painting.color(&f));
                    let border = stroke
                        .as_ref()
                        .map_or(Hsla::transparent_black(), |s| painting.color(&s.paint));
                    let quad = quad(
                        painting.bounds(rect),
                        Corners::all(px(radius as f32)),
                        background,
                        px(width.unwrap_or(0.) as f32),
                        border,
                        BorderStyle::Solid,
                    );
                    window.with_content_mask(mask.map(|bounds| ContentMask { bounds }), |w| {
                        w.paint_quad(quad)
                    });
                    continue;
                }
                let offset = painting_offset(painting);
                let screen = DAffine2::from_translation(offset) * full;
                let outline = output_outline(shape, &screen);
                if let Some(fill) = fill {
                    batch.fill(&outline, shape.even_odd(), painting.color(&fill), mask);
                }
                if let (Some(stroke), Some(width)) = (stroke, width) {
                    let color = painting.color(&stroke.paint);
                    if !stroke.is_styled() {
                        batch.stroke(&outline, stroke, width, color, mask);
                        continue;
                    }
                    let scale = Scale {
                        pixel: 1.,
                        per_unit: linear_scale(&full),
                        min_dash: painting.min_dash,
                    };
                    let parts = stroke_parts(outline, stroke, width, scale);
                    let faded = color.opacity(parts.opacity);
                    batch.stroke(&parts.lines, stroke, width, faded, mask);
                    for marker in &parts.filled {
                        batch.fill(marker, false, color, mask);
                    }
                    for marker in &parts.stroked {
                        batch.stroke(marker, stroke, width, color, mask);
                    }
                }
            }
            Op::Text { .. } | Op::Glyphs { .. } | Op::Group { .. } | Op::PopGroup => {}
            Op::Clip { shape, transform } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let clip = painting.bounds(shape.bounds().transform(&full));
                masks.push(Some(match mask {
                    Some(outer) => outer.intersect(&clip),
                    None => clip,
                }));
            }
            Op::PopClip => _ = masks.pop(),
            Op::Image {
                image,
                rect,
                transform,
                ..
            } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let place = painting.bounds(rect.transform(&full));
                let native = image.native();
                window.with_content_mask(mask.map(|bounds| ContentMask { bounds }), |w| {
                    w.paint_image(place, place, Corners::default(), native.clone(), 0, false)
                        .ok()
                });
                batch.images.push((image.id(), native));
            }
            Op::Symbol {
                symbol,
                transform,
                paint,
            } => {
                let placed = Painting {
                    to_screen: drawing.to_output(*transform, &painting.to_screen, 1.),
                    recolor: paint.or(painting.recolor),
                    ..*painting
                };
                paint_drawing(&symbol.0, &placed, batch, window, cx);
            }
        }
    }
    let mut labels = Vec::new();
    level_texts(
        drawing,
        &painting.to_screen,
        painting.turn,
        1.,
        (0, false),
        &mut labels,
    );
    let (placed, _) = place_labels(labels, usize::MAX, DVec2::splat(f64::INFINITY));
    for label in &placed {
        paint_label(label, painting, window, cx);
    }
}

fn painting_offset(painting: &Painting) -> DVec2 {
    DVec2::new(
        f64::from(f32::from(painting.origin.x)),
        f64::from(f32::from(painting.origin.y)),
    )
}

/// The screen rectangle of a shape that a quad draws exactly.
fn quad_bounds(shape: &Shape, full: &DAffine2) -> Option<WorldRect> {
    match shape {
        Shape::Rect { rect, .. } => Some(rect.transform(full)),
        Shape::Ellipse { radii, .. }
            if (radii.x - radii.y).abs() < 1e-12 * radii.x.abs().max(1.) =>
        {
            Some(shape.bounds().transform(full))
        }
        _ => None,
    }
}

pub(crate) fn font(family: Option<&SharedString>, window: &Window) -> Font {
    let mut font = window.text_style().font();
    match family {
        Some(family) => font.family = family.clone(),
        None => {
            let ui = theme::ui_family();
            if !ui.is_empty() {
                font.family = ui;
            }
        }
    }
    font
}

/// Paints a placed label with GPUI's text, aligned from its anchor by its
/// shaped width.
pub(crate) fn paint_label(
    label: &PlacedLabel,
    painting: &Painting,
    window: &mut Window,
    cx: &mut App,
) {
    let run = TextRun {
        len: label.text.len(),
        font: font(label.family.as_ref(), window),
        color: painting.color(&label.paint),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(label.text.clone(), px(label.size as f32), &[run], None);
    let at = painting.at(label.start(f64::from(f32::from(line.width))));
    line.paint(
        at,
        px(label.line_height as f32),
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .ok();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawing::{Painter, Symbol};
    use crate::paint::{Blend, Dash, Length, Path, Shadow, ShapeStyle, Token};

    #[test]
    fn what_gpui_cannot_draw_goes_to_a_sprite() {
        let unit = WorldRect::new(DVec2::ZERO, DVec2::splat(10.));
        let solid = ShapeStyle::filled(Token::Accent);
        let triangle = Path::new()
            .move_to(DVec2::ZERO)
            .line_to(DVec2::X)
            .line_to(DVec2::Y)
            .close();
        let gradient = Fill::linear(
            DVec2::ZERO,
            DVec2::X,
            [(0., Token::Text), (1., Token::Accent)],
        );
        let rasterised = Symbol::record(|p| p.rect(unit, &ShapeStyle::filled(gradient.clone())));
        let plain = Symbol::record(|p| p.rect(unit, &solid));
        let dashed = Stroke::new(Token::Text, Length::Pixels(1.)).dash(Dash::pixels(&[4., 2.]));
        let shadow = Shadow::new(Token::Text, DVec2::ONE, 2.);
        let drawn = |draw: &dyn Fn(&mut Painter)| {
            let mut painter = Painter::new();
            draw(&mut painter);
            painter.finish()
        };
        let ring = br#"<svg viewBox="0 0 4 4" xmlns="http://www.w3.org/2000/svg">
            <path fill-rule="evenodd" d="M0 0h4v4h-4zM1 1h2v2h-2z"/></svg>"#;
        let icon = crate::CanvasSvg::parse(ring).expect("parses");
        let cases = [
            ("solid", drawn(&|p| p.rect(unit, &solid)), false),
            (
                "svg",
                drawn(&|p| p.svg(unit, &icon, Token::Accent, 1.)),
                false,
            ),
            (
                "dashed",
                drawn(&|p| p.line(DVec2::ZERO, DVec2::X, &dashed)),
                false,
            ),
            (
                "gradient",
                drawn(&|p| p.rect(unit, &ShapeStyle::filled(gradient.clone()))),
                true,
            ),
            (
                "shadow",
                drawn(&|p| p.rect(unit, &solid.clone().shadow(shadow))),
                true,
            ),
            ("clip path", drawn(&|p| p.push_clip_path(&triangle)), true),
            ("group", drawn(&|p| p.push_group(0.5, Blend::Normal)), true),
            (
                "plain symbol",
                drawn(&|p| p.symbol(&plain, DAffine2::IDENTITY, None)),
                false,
            ),
            (
                "gradient symbol",
                drawn(&|p| p.symbol(&rasterised, DAffine2::IDENTITY, None)),
                true,
            ),
        ];
        let palette = graphite_ui::theme::palette();
        let painting = Painting {
            to_screen: DAffine2::IDENTITY,
            turn: 0.,
            origin: point(px(0.), px(0.)),
            palette: &palette,
            opacity: 1.,
            min_dash: 1.,
            recolor: None,
        };
        for (name, drawing, sprite) in cases {
            assert_eq!(needs_sprite(&drawing, &painting), sprite, "{name}");
        }
    }
}
