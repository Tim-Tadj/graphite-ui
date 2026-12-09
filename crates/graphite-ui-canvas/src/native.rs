//! Paints drawings, labels and outlines with GPUI's own primitives. Paths of
//! a band are tessellated here with 32-bit indices and merged into one GPUI
//! path per paint and clip.
use crate::drawing::{Drawing, Op, Shape, is_level};
use crate::geom::{WorldRect, linear_scale};
use crate::paint::{Align, Cap, Join, Length, Paint, Stroke};
use crate::plan::{PlacedLabel, level_texts, place_labels};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Corners, Font, Hsla, Path, Pixels, Point, SharedString,
    TextAlign, TextRun, Window, point, px, quad, size,
};
use graphite_ui::theme::{self, Palette};
use lyon_tessellation::math::point as lpoint;
use lyon_tessellation::path::Path as LyonPath;
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex, LineCap, LineJoin,
    StrokeOptions, StrokeTessellator, StrokeVertex, VertexBuffers,
};
use std::collections::HashMap;

pub(crate) struct Painting<'a> {
    pub to_screen: DAffine2,
    /// The view's rotation on screen.
    pub turn: f64,
    /// The canvas's top left in the window.
    pub origin: Point<Pixels>,
    pub palette: &'a Palette,
    pub opacity: f32,
}

impl Painting<'_> {
    fn at(&self, screen: DVec2) -> Point<Pixels> {
        point(
            self.origin.x + px(screen.x as f32),
            self.origin.y + px(screen.y as f32),
        )
    }
    fn color(&self, paint: &Paint) -> Hsla {
        let color = paint.resolve(self.palette);
        color.opacity(color.a * self.opacity)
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

    fn fill(&mut self, outline: &[(Vec<DVec2>, bool)], color: Hsla, mask: Option<Bounds<Pixels>>) {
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
        let options = FillOptions::tolerance(0.1).with_fill_rule(FillRule::NonZero);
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

/// Whether GPUI cannot draw a drawing as it is: text at an angle on screen,
/// or a clip that is not an axis-aligned rectangle there.
pub(crate) fn needs_sprite(drawing: &Drawing, painting: &Painting) -> bool {
    drawing.ops.iter().any(|op| match op {
        Op::Clip { transform, .. } => {
            !axis_aligned(&drawing.to_output(*transform, &painting.to_screen, 1.))
        }
        Op::Text {
            style, transform, ..
        } => {
            let full = drawing.to_output(*transform, &painting.to_screen, 1.);
            let (angle, size) = drawing.text_on_screen(style, *transform, &full, painting.turn, 1.);
            size >= 1. && !is_level(angle)
        }
        Op::Shape { .. } | Op::PopClip => false,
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
                fill,
                stroke,
                transform,
            } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let width = stroke.map(|s| match s.width {
                    Length::Pixels(px) => px,
                    Length::World(units) => units * linear_scale(&full),
                });
                if axis_aligned(&full)
                    && let Some(rect) = quad_bounds(shape, &full)
                {
                    let radius = match shape {
                        Shape::Rect { radius, .. } => *radius * linear_scale(&full),
                        Shape::Ellipse { .. } => rect.size().min_element() / 2.,
                        _ => 0.,
                    };
                    let background = fill.map_or(Hsla::transparent_black(), |f| painting.color(&f));
                    let border =
                        stroke.map_or(Hsla::transparent_black(), |s| painting.color(&s.paint));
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
                let outline: Vec<(Vec<DVec2>, bool)> = shape
                    .to_path()
                    .flatten(0.25 / linear_scale(&full).max(1e-300))
                    .into_iter()
                    .map(|(points, closed)| {
                        let screen = points
                            .iter()
                            .map(|p| full.transform_point2(*p) + painting_offset(painting))
                            .collect();
                        (screen, closed)
                    })
                    .collect();
                if let Some(fill) = fill {
                    batch.fill(&outline, painting.color(fill), mask);
                }
                if let (Some(stroke), Some(width)) = (stroke, width) {
                    batch.stroke(&outline, stroke, width, painting.color(&stroke.paint), mask);
                }
            }
            Op::Text { .. } => {}
            Op::Clip { rect, transform } => {
                let full = drawing.to_output(*transform, &painting.to_screen, 1.);
                let clip = painting.bounds(rect.transform(&full));
                masks.push(Some(match mask {
                    Some(outer) => outer.intersect(&clip),
                    None => clip,
                }));
            }
            Op::PopClip => _ = masks.pop(),
        }
    }
    let mut labels = Vec::new();
    level_texts(
        drawing,
        &painting.to_screen,
        painting.turn,
        1.,
        0,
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
    let width = f64::from(f32::from(line.width));
    let x = match label.align {
        Align::Start => label.anchor.x,
        Align::Center => label.anchor.x - width / 2.,
        Align::End => label.anchor.x - width,
    };
    let at = painting.at(DVec2::new(x, label.origin.y));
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

/// A closed outline through screen points, painted at once.
pub(crate) fn outline(
    points: &[DVec2],
    color: Hsla,
    width: f64,
    painting: &Painting,
    window: &mut Window,
) {
    let offset = painting_offset(painting);
    let screen: Vec<DVec2> = points.iter().map(|p| *p + offset).collect();
    let mut batch = Batch::new();
    batch.stroke(
        &[(screen, true)],
        &Stroke::hairline(Paint::Color(color)),
        width,
        color,
        None,
    );
    batch.finish(window);
}
