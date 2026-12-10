use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::paint::{Cap, Join, Length, Paint, Path, ShapeStyle, Stroke};
use glam::{DAffine2, DVec2};
use std::sync::Arc;
use usvg::tiny_skia_path::PathSegment;

struct Piece {
    path: Arc<Path>,
    fill: Option<f32>,
    stroke: Option<(f64, Join, Cap, f32)>,
}

/// A monochrome SVG, such as an icon, for [`Painter::svg`]: its paths and
/// their opacities, tinted by one paint where it is drawn. Colours, text,
/// embedded images, clips and masks are ignored. Cheap to clone.
#[derive(Clone)]
pub struct CanvasSvg {
    pieces: Arc<[Piece]>,
    size: DVec2,
}

impl CanvasSvg {
    /// `None` unless `data` parses as SVG.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
        let mut pieces = Vec::new();
        collect(tree.root(), 1., &mut pieces);
        let size = tree.size();
        Some(Self {
            pieces: pieces.into(),
            size: DVec2::new(f64::from(size.width()), f64::from(size.height())),
        })
    }
    /// Its width and height in SVG units.
    pub fn size(&self) -> DVec2 {
        self.size
    }
}

impl std::fmt::Debug for CanvasSvg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CanvasSvg({}x{})", self.size.x, self.size.y)
    }
}

fn collect(group: &usvg::Group, opacity: f32, out: &mut Vec<Piece>) {
    let opacity = opacity * group.opacity().get();
    for node in group.children() {
        match node {
            usvg::Node::Group(inner) => collect(inner, opacity, out),
            usvg::Node::Path(path) if path.is_visible() => {
                let t = path.abs_transform();
                let to = DAffine2::from_cols_array(&[
                    f64::from(t.sx),
                    f64::from(t.ky),
                    f64::from(t.kx),
                    f64::from(t.sy),
                    f64::from(t.tx),
                    f64::from(t.ty),
                ]);
                let even_odd = path
                    .fill()
                    .is_some_and(|f| f.rule() == usvg::FillRule::EvenOdd);
                let stroke = path.stroke().map(|s| {
                    let join = match s.linejoin() {
                        usvg::LineJoin::Round => Join::Round,
                        usvg::LineJoin::Bevel => Join::Bevel,
                        _ => Join::Miter,
                    };
                    let cap = match s.linecap() {
                        usvg::LineCap::Round => Cap::Round,
                        usvg::LineCap::Square => Cap::Square,
                        usvg::LineCap::Butt => Cap::Butt,
                    };
                    let width = f64::from(s.width().get()) * to.matrix2.determinant().abs().sqrt();
                    (width, join, cap, opacity * s.opacity().get())
                });
                out.push(Piece {
                    path: Arc::new(convert(path.data(), &to).fill_even_odd(even_odd)),
                    fill: path.fill().map(|f| opacity * f.opacity().get()),
                    stroke,
                });
            }
            _ => {}
        }
    }
}

fn convert(data: &usvg::tiny_skia_path::Path, to: &DAffine2) -> Path {
    let at = |p: usvg::tiny_skia_path::Point| {
        to.transform_point2(DVec2::new(f64::from(p.x), f64::from(p.y)))
    };
    data.segments().fold(Path::new(), |path, seg| match seg {
        PathSegment::MoveTo(p) => path.move_to(at(p)),
        PathSegment::LineTo(p) => path.line_to(at(p)),
        PathSegment::QuadTo(c, p) => path.quad_to(at(c), at(p)),
        PathSegment::CubicTo(a, b, p) => path.cubic_to(at(a), at(b), at(p)),
        PathSegment::Close => path.close(),
    })
}

impl Painter {
    /// `svg` stretched over `rect`, every path in `paint` at its own
    /// opacity times `opacity`. It is recorded as paths, so it stays sharp
    /// at any zoom and angle and draws natively where its paint allows.
    pub fn svg(&mut self, rect: WorldRect, svg: &CanvasSvg, paint: impl Into<Paint>, opacity: f32) {
        if rect.is_empty() || opacity <= 0. || svg.size.min_element() <= 0. {
            return;
        }
        let paint = paint.into();
        let place =
            DAffine2::from_translation(rect.min) * DAffine2::from_scale(rect.size() / svg.size);
        self.push_transform(place);
        for piece in svg.pieces.iter() {
            let mut style = ShapeStyle::default();
            if let Some(alpha) = piece.fill {
                style = ShapeStyle::filled(paint.faded(alpha * opacity));
            }
            if let Some((width, join, cap, alpha)) = piece.stroke {
                let stroke = Stroke::new(paint.faded(alpha * opacity), Length::World(width));
                style = style.stroke(stroke.join(join).cap(cap));
            }
            self.shared_path(piece.path.clone(), &style);
        }
        self.pop_transform();
    }
}
