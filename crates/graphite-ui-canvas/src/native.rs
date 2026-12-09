//! Paints drawings, labels and outlines with GPUI's own primitives.
use crate::drawing::{Drawing, Op, Shape};
use crate::geom::linear_scale;
use crate::paint::{Align, Length, Paint};
use crate::plan::{PlacedLabel, level_texts, place_labels};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::{
    App, BorderStyle, Bounds, Corners, Font, Hsla, PathBuilder, Pixels, Point, SharedString,
    TextAlign, TextRun, Window, point, px, quad, size,
};
use graphite_ui::theme::{self, Palette};

pub(crate) struct Painting<'a> {
    pub to_screen: DAffine2,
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
}

fn axis_aligned(t: &DAffine2) -> bool {
    t.matrix2.x_axis.y.abs() < 1e-9 && t.matrix2.y_axis.x.abs() < 1e-9
}

/// Paints a drawing; returns how many of its operations GPUI cannot draw.
pub(crate) fn paint_drawing(
    drawing: &Drawing,
    painting: &Painting,
    window: &mut Window,
    cx: &mut App,
) -> usize {
    let mut unsupported = 0;
    let mut labels = Vec::new();
    for op in &drawing.ops {
        match op {
            Op::Shape {
                shape,
                fill,
                stroke,
                transform,
            } => {
                let full = painting.to_screen * drawing.transform(*transform);
                let width = stroke.map(|s| match s.width {
                    Length::Pixels(px) => px,
                    Length::World(units) => units * linear_scale(&full),
                });
                if axis_aligned(&full)
                    && let Some(bounds) = quad_bounds(shape, &full)
                {
                    let (min, size_px) = bounds;
                    let radius = match shape {
                        Shape::Rect { radius, .. } => *radius * linear_scale(&full),
                        Shape::Ellipse { .. } => size_px.min_element() / 2.,
                        _ => 0.,
                    };
                    let background = fill.map_or(Hsla::transparent_black(), |f| painting.color(&f));
                    let border =
                        stroke.map_or(Hsla::transparent_black(), |s| painting.color(&s.paint));
                    window.paint_quad(quad(
                        Bounds::new(
                            painting.at(min),
                            size(px(size_px.x as f32), px(size_px.y as f32)),
                        ),
                        Corners::all(px(radius as f32)),
                        background,
                        px(width.unwrap_or(0.) as f32),
                        border,
                        BorderStyle::Solid,
                    ));
                    continue;
                }
                let outline = shape
                    .to_path()
                    .flatten(0.25 / linear_scale(&full).max(1e-300));
                for (points, closed) in &outline {
                    let screen: Vec<_> = points
                        .iter()
                        .map(|p| painting.at(full.transform_point2(*p)))
                        .collect();
                    if let Some(fill) = fill
                        && *closed
                    {
                        polygon(&screen, PathBuilder::fill(), painting.color(fill), window);
                    }
                    if let (Some(stroke), Some(width)) = (stroke, width) {
                        let mut line = screen.clone();
                        if *closed && let Some(first) = screen.first() {
                            line.push(*first);
                        }
                        polygon(
                            &line,
                            PathBuilder::stroke(px(width as f32)),
                            painting.color(&stroke.paint),
                            window,
                        );
                    }
                }
            }
            Op::Text { .. } => {}
            // Clipping is drawn by the rasteriser; a native layer draws unclipped.
            Op::Clip { .. } | Op::PopClip => unsupported += 1,
        }
    }
    level_texts(drawing, &painting.to_screen, 1., &mut labels);
    unsupported += drawing.texts().count() - labels.len();
    let (placed, _) = place_labels(labels, usize::MAX, DVec2::splat(f64::INFINITY));
    for label in &placed {
        paint_label(label, painting, window, cx);
    }
    unsupported
}

/// The screen rectangle of a shape that a quad draws exactly.
fn quad_bounds(shape: &Shape, full: &DAffine2) -> Option<(DVec2, DVec2)> {
    let bounds = match shape {
        Shape::Rect { rect, .. } => rect.transform(full),
        Shape::Ellipse { radii, .. }
            if (radii.x - radii.y).abs() < 1e-12 * radii.x.abs().max(1.) =>
        {
            shape.bounds().transform(full)
        }
        _ => return None,
    };
    Some((bounds.min, bounds.size()))
}

fn polygon(points: &[Point<Pixels>], mut builder: PathBuilder, color: Hsla, window: &mut Window) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    builder.move_to(*first);
    for p in rest {
        builder.line_to(*p);
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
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

/// A closed outline through screen points.
pub(crate) fn outline(
    points: &[DVec2],
    color: Hsla,
    width: f64,
    painting: &Painting,
    window: &mut Window,
) {
    let mut screen: Vec<_> = points.iter().map(|p| painting.at(*p)).collect();
    if let Some(first) = screen.first().copied() {
        screen.push(first);
    }
    polygon(
        &screen,
        PathBuilder::stroke(px(width as f32)),
        color,
        window,
    );
}
