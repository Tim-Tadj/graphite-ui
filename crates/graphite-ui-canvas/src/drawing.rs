use crate::geom::{WorldRect, linear_scale};
use crate::paint::{Length, Paint, Path, ShapeStyle, Stroke, TextStyle};
use glam::{DAffine2, DVec2};
use graphite_ui::gpui_kit::SharedString;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shape {
    Rect { rect: WorldRect, radius: f64 },
    Ellipse { center: DVec2, radii: DVec2 },
    Polyline { points: Arc<[DVec2]>, closed: bool },
    Path(Arc<Path>),
}

impl Shape {
    pub(crate) fn bounds(&self) -> WorldRect {
        match self {
            Self::Rect { rect, .. } => *rect,
            Self::Ellipse { center, radii } => WorldRect::from_center(*center, *radii * 2.),
            Self::Polyline { points, .. } => WorldRect::from_points(points.iter().copied()),
            Self::Path(path) => path.bounds(),
        }
    }
    /// The outline as a path in the same coordinates.
    pub(crate) fn to_path(&self) -> Path {
        use std::f64::consts::{FRAC_PI_2, TAU};
        match self {
            Self::Rect { rect, radius } if *radius <= 0. => {
                let [a, b, c, d] = rect.corners();
                Path::new()
                    .move_to(a)
                    .line_to(b)
                    .line_to(c)
                    .line_to(d)
                    .close()
            }
            Self::Rect { rect, radius } => {
                let r = radius.min(rect.size().min_element() / 2.);
                let (lo, hi) = (rect.min + r, rect.max - r);
                let round = DVec2::splat(r);
                Path::new()
                    .arc(DVec2::new(hi.x, lo.y), round, -FRAC_PI_2, FRAC_PI_2)
                    .arc(hi, round, 0., FRAC_PI_2)
                    .arc(DVec2::new(lo.x, hi.y), round, FRAC_PI_2, FRAC_PI_2)
                    .arc(lo, round, std::f64::consts::PI, FRAC_PI_2)
                    .close()
            }
            Self::Ellipse { center, radii } => Path::new().arc(*center, *radii, 0., TAU).close(),
            Self::Polyline { points, closed } => {
                let mut path = Path::new();
                for (i, p) in points.iter().enumerate() {
                    path = if i == 0 {
                        path.move_to(*p)
                    } else {
                        path.line_to(*p)
                    };
                }
                if *closed { path.close() } else { path }
            }
            Self::Path(path) => (**path).clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    Shape {
        shape: Shape,
        fill: Option<Paint>,
        stroke: Option<Stroke>,
        transform: u32,
    },
    Text {
        text: SharedString,
        at: DVec2,
        style: Arc<TextStyle>,
        transform: u32,
    },
    Clip {
        rect: WorldRect,
        transform: u32,
    },
    PopClip,
}

/// What [`Painter`] recorded: immutable and independent of resolution, the
/// one input of rasterisers, the native painter and labels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawing {
    pub(crate) ops: Vec<Op>,
    pub(crate) transforms: Vec<DAffine2>,
    bounds: WorldRect,
    texts: usize,
    text_scale: f64,
}

impl Drawing {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
    /// The world bounds of its geometry, without pixel-sized strokes or text.
    pub fn bounds(&self) -> WorldRect {
        self.bounds
    }
    pub fn has_text(&self) -> bool {
        self.texts > 0
    }
    /// The largest text size in pixels at one pixel per world unit: infinite
    /// when a size is in pixels, zero without text.
    pub fn text_scale(&self) -> f64 {
        self.text_scale
    }
    pub(crate) fn transform(&self, index: u32) -> DAffine2 {
        self.transforms
            .get(index as usize)
            .copied()
            .unwrap_or(DAffine2::IDENTITY)
    }
    /// Its text runs: the string, the world anchor, the style and the item transform.
    pub(crate) fn texts(
        &self,
    ) -> impl Iterator<Item = (&SharedString, DVec2, &Arc<TextStyle>, DAffine2)> {
        self.ops.iter().filter_map(|op| match op {
            Op::Text {
                text,
                at,
                style,
                transform,
            } => Some((text, *at, style, self.transform(*transform))),
            _ => None,
        })
    }
}

/// Records drawing calls in world (or item) coordinates into a [`Drawing`].
pub struct Painter {
    drawing: Drawing,
    stack: Vec<u32>,
    current: u32,
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}

impl Painter {
    pub fn new() -> Self {
        Self {
            drawing: Drawing {
                transforms: vec![DAffine2::IDENTITY],
                ..Drawing::default()
            },
            stack: Vec::new(),
            current: 0,
        }
    }
    /// The transform in force.
    pub fn transform(&self) -> DAffine2 {
        self.drawing.transform(self.current)
    }
    /// Draws what follows through `transform`, after the one in force.
    pub fn push_transform(&mut self, transform: DAffine2) {
        self.stack.push(self.current);
        let next = self.transform() * transform;
        self.drawing.transforms.push(next);
        self.current = (self.drawing.transforms.len() - 1) as u32;
    }
    pub fn pop_transform(&mut self) {
        self.current = self.stack.pop().unwrap_or(0);
    }
    /// Clips what follows to `rect` until [`Self::pop_clip`].
    pub fn push_clip(&mut self, rect: WorldRect) {
        let transform = self.current;
        self.drawing.ops.push(Op::Clip { rect, transform });
    }
    pub fn pop_clip(&mut self) {
        self.drawing.ops.push(Op::PopClip);
    }

    pub fn rect(&mut self, rect: WorldRect, style: &ShapeStyle) {
        self.shape(Shape::Rect { rect, radius: 0. }, style);
    }
    pub fn rounded_rect(&mut self, rect: WorldRect, radius: f64, style: &ShapeStyle) {
        self.shape(Shape::Rect { rect, radius }, style);
    }
    pub fn ellipse(&mut self, center: DVec2, radii: DVec2, style: &ShapeStyle) {
        self.shape(Shape::Ellipse { center, radii }, style);
    }
    pub fn line(&mut self, from: DVec2, to: DVec2, stroke: &Stroke) {
        self.polyline(&[from, to], stroke);
    }
    pub fn polyline(&mut self, points: &[DVec2], stroke: &Stroke) {
        let shape = Shape::Polyline {
            points: points.into(),
            closed: false,
        };
        self.shape(shape, &ShapeStyle::stroked(*stroke));
    }
    pub fn polygon(&mut self, points: &[DVec2], style: &ShapeStyle) {
        let shape = Shape::Polyline {
            points: points.into(),
            closed: true,
        };
        self.shape(shape, style);
    }
    pub fn path(&mut self, path: &Path, style: &ShapeStyle) {
        self.shape(Shape::Path(Arc::new(path.clone())), style);
    }
    /// One line of text anchored at `at`, placed by the style's alignment,
    /// baseline and angle.
    pub fn text(&mut self, text: impl Into<SharedString>, at: DVec2, style: &TextStyle) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        self.drawing.texts += 1;
        let scale = match style.size {
            Length::Pixels(_) => f64::INFINITY,
            Length::World(units) => units * linear_scale(&self.transform()),
        };
        self.drawing.text_scale = self.drawing.text_scale.max(scale);
        let transform = self.current;
        self.grow(WorldRect::new(at, at));
        self.drawing.ops.push(Op::Text {
            text,
            at,
            style: Arc::new(style.clone()),
            transform,
        });
    }

    pub fn finish(self) -> Drawing {
        self.drawing
    }

    fn shape(&mut self, shape: Shape, style: &ShapeStyle) {
        if style.fill.is_none() && style.stroke.is_none() {
            return;
        }
        let half = match style.stroke.map(|s| s.width) {
            Some(Length::World(width)) => width / 2.,
            _ => 0.,
        };
        self.grow(shape.bounds().inflate(half));
        let transform = self.current;
        self.drawing.ops.push(Op::Shape {
            shape,
            fill: style.fill,
            stroke: style.stroke,
            transform,
        });
    }
    fn grow(&mut self, local: WorldRect) {
        let world = local.transform(&self.transform());
        self.drawing.bounds = self.drawing.bounds.union(world);
    }
}

/// Where text with `style` at `transform` points on a screen reached
/// through `to_screen` (y down): its angle there and its size in pixels of
/// that screen for `pixel` pixels per logical pixel.
pub(crate) fn text_on_screen(
    style: &TextStyle,
    transform: &DAffine2,
    to_screen: &DAffine2,
    pixel: f64,
) -> (f64, f64) {
    let full = *to_screen * *transform;
    let angle = if style.upright {
        0.
    } else {
        let along = full.transform_vector2(DVec2::from_angle(style.angle));
        along.y.atan2(along.x)
    };
    let size = match style.size {
        Length::Pixels(px) => px * pixel,
        Length::World(units) => units * linear_scale(&full),
    };
    (angle, size)
}

/// Whether an angle in radians reads as level.
pub(crate) fn is_level(angle: f64) -> bool {
    let turn = angle.rem_euclid(std::f64::consts::TAU);
    turn.min(std::f64::consts::TAU - turn) < 1e-3
}
