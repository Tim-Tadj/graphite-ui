use crate::bitmap::{CanvasImage, ImageSampling};
use crate::geom::{WorldRect, linear_scale};
use crate::paint::{Blend, Fill, Halo, Length, Paint, Path, ShapeStyle, Stroke, TextStyle};
use crate::text::GlyphRun;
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
    pub(crate) fn even_odd(&self) -> bool {
        matches!(self, Self::Path(path) if path.even_odd)
    }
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
        style: Arc<ShapeStyle>,
        transform: u32,
    },
    Text {
        text: SharedString,
        at: DVec2,
        style: Arc<TextStyle>,
        transform: u32,
    },
    Clip {
        shape: Shape,
        transform: u32,
    },
    PopClip,
    Group {
        opacity: f32,
        blend: Blend,
    },
    PopGroup,
    Glyphs {
        run: Arc<GlyphRun>,
        at: DVec2,
        transform: u32,
        halo: Option<Halo>,
    },
    Symbol {
        symbol: Symbol,
        transform: u32,
        paint: Option<Paint>,
    },
    Image {
        image: CanvasImage,
        rect: WorldRect,
        opacity: f32,
        sampling: ImageSampling,
        transform: u32,
    },
}

/// A [`Drawing`] in local coordinates, recorded once and placed many times
/// with [`Painter::symbol`]. Its text is drawn by the rasteriser.
#[derive(Clone, Debug)]
pub struct Symbol(pub(crate) Arc<Drawing>);

impl Symbol {
    pub fn new(drawing: Drawing) -> Self {
        Self(Arc::new(drawing))
    }
    pub fn record(paint: impl FnOnce(&mut Painter)) -> Self {
        let mut painter = Painter::new();
        paint(&mut painter);
        Self::new(painter.finish())
    }
    pub fn bounds(&self) -> WorldRect {
        self.0.bounds()
    }
}

impl PartialEq for Symbol {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The coordinates a run of operations is recorded in: the world through a
/// transform, or logical pixels about a world point, upright on screen and
/// the same size at any zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Space {
    World(DAffine2),
    Pixels { anchor: DVec2, local: DAffine2 },
}

impl Space {
    fn then(self, transform: DAffine2) -> Self {
        match self {
            Self::World(t) => Self::World(t * transform),
            Self::Pixels { anchor, local } => Self::Pixels {
                anchor,
                local: local * transform,
            },
        }
    }
}

/// What [`Painter`] recorded: immutable and independent of resolution, the
/// one input of rasterisers, the native painter and labels.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawing {
    pub(crate) ops: Vec<Op>,
    pub(crate) spaces: Vec<Space>,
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
    /// The paint of its first fill, else of its first stroke.
    pub fn main_paint(&self) -> Option<Paint> {
        let shapes = || {
            self.ops.iter().filter_map(|op| match op {
                Op::Shape { style, .. } => Some((&style.fill, &style.stroke)),
                _ => None,
            })
        };
        let fill = shapes().find_map(|(fill, _)| fill.as_ref().map(Fill::main_paint));
        fill.or_else(|| shapes().find_map(|(_, stroke)| stroke.as_ref().map(|s| s.paint)))
    }
    /// The same drawing with its text left out.
    pub(crate) fn without_text(&self) -> Self {
        let mut out = self.clone();
        out.ops.retain(|op| !matches!(op, Op::Text { .. }));
        (out.texts, out.text_scale) = (0, 0.);
        out
    }
    /// The same drawing without the text runs of `text` at `at`, as the
    /// text editor covers them.
    pub(crate) fn without_run(&self, text: &str, at: DVec2) -> Self {
        let mut out = self.clone();
        out.ops.retain(
            |op| !matches!(op, Op::Text { text: t, at: a, .. } if t.as_ref() == text && *a == at),
        );
        out.texts = out.texts().count();
        out
    }
    /// Without the lines of text starting at `at` and below it, as text
    /// in a box paints them.
    pub(crate) fn without_lines(&self, at: DVec2) -> Self {
        let mut out = self.clone();
        out.ops
            .retain(|op| !matches!(op, Op::Text { at: a, .. } if a.x == at.x && a.y >= at.y));
        out.texts = out.texts().count();
        out
    }
    fn space(&self, index: u32) -> Space {
        self.spaces
            .get(index as usize)
            .copied()
            .unwrap_or(Space::World(DAffine2::IDENTITY))
    }
    /// Whether operations under `index` are sized in pixels about an anchor.
    pub(crate) fn is_pixels(&self, index: u32) -> bool {
        matches!(self.space(index), Space::Pixels { .. })
    }
    /// From the coordinates of operations under `index` to an output reached
    /// from the world through `to_output`, with `pixel` output pixels per
    /// logical pixel.
    pub(crate) fn to_output(&self, index: u32, to_output: &DAffine2, pixel: f64) -> DAffine2 {
        match self.space(index) {
            Space::World(t) => *to_output * t,
            Space::Pixels { anchor, local } => {
                DAffine2::from_translation(to_output.transform_point2(anchor))
                    * DAffine2::from_scale(DVec2::splat(pixel))
                    * local
            }
        }
    }
    /// Its text runs: the string, the anchor, the style and the space index.
    pub(crate) fn texts(
        &self,
    ) -> impl Iterator<Item = (&SharedString, DVec2, &Arc<TextStyle>, u32)> {
        self.ops.iter().filter_map(|op| match op {
            Op::Text {
                text,
                at,
                style,
                transform,
            } => Some((text, *at, style, *transform)),
            _ => None,
        })
    }
    /// Whether text of `style` under space `index` keeps its size on screen
    /// at any zoom: GPUI draws it as a label where it is level, while text
    /// sized in world units is drawn into the tiles and zooms with them.
    pub(crate) fn text_in_pixels(&self, style: &TextStyle, index: u32) -> bool {
        matches!(style.size, Length::Pixels(_)) || self.is_pixels(index)
    }
    /// The on-screen angle and size of text under space `index`, through
    /// `full` from [`Self::to_output`], with the view turned by `turn`.
    pub(crate) fn text_on_screen(
        &self,
        style: &TextStyle,
        index: u32,
        full: &DAffine2,
        turn: f64,
        pixel: f64,
    ) -> (f64, f64) {
        let angle = if style.upright {
            0.
        } else {
            let along = full.transform_vector2(DVec2::from_angle(style.angle));
            let base = if self.is_pixels(index) { 0. } else { turn };
            let follow = if style.turns_with_view { turn } else { 0. };
            along.y.atan2(along.x) - base + follow
        };
        let size = match style.size {
            Length::Pixels(px) => px * pixel,
            Length::World(units) => units * linear_scale(full),
        };
        (angle, size)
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
                spaces: vec![Space::World(DAffine2::IDENTITY)],
                ..Drawing::default()
            },
            stack: Vec::new(),
            current: 0,
        }
    }
    /// The transform in force: to the world, or to pixels about the anchor
    /// inside [`Self::push_pixels`].
    pub fn transform(&self) -> DAffine2 {
        match self.drawing.space(self.current) {
            Space::World(t) => t,
            Space::Pixels { local, .. } => local,
        }
    }
    /// Draws what follows through `transform`, after the one in force.
    pub fn push_transform(&mut self, transform: DAffine2) {
        let next = self.drawing.space(self.current).then(transform);
        self.push_space(next);
    }
    /// Draws what follows in logical pixels about `at`, upright on screen and
    /// the same size at any zoom: markers, handles, pins. Inside it, `at` is
    /// already in pixels and moves the anchor's origin.
    pub fn push_pixels(&mut self, at: DVec2) {
        let next = match self.drawing.space(self.current) {
            Space::World(t) => Space::Pixels {
                anchor: t.transform_point2(at),
                local: DAffine2::IDENTITY,
            },
            pixels => pixels.then(DAffine2::from_translation(at)),
        };
        self.push_space(next);
    }
    fn push_space(&mut self, space: Space) {
        self.stack.push(self.current);
        self.drawing.spaces.push(space);
        self.current = (self.drawing.spaces.len() - 1) as u32;
    }
    /// Ends the innermost [`Self::push_transform`] or [`Self::push_pixels`].
    pub fn pop_transform(&mut self) {
        self.current = self.stack.pop().unwrap_or(0);
    }
    /// Clips what follows to `rect` until [`Self::pop_clip`].
    pub fn push_clip(&mut self, rect: WorldRect) {
        let transform = self.current;
        let shape = Shape::Rect { rect, radius: 0. };
        self.drawing.ops.push(Op::Clip { shape, transform });
    }
    /// Clips what follows to the inside of `path` until [`Self::pop_clip`].
    /// A native layer draws anything clipped by a path as a sprite.
    pub fn push_clip_path(&mut self, path: &Path) {
        let transform = self.current;
        let shape = Shape::Path(Arc::new(path.clone()));
        self.drawing.ops.push(Op::Clip { shape, transform });
    }
    pub fn pop_clip(&mut self) {
        self.drawing.ops.push(Op::PopClip);
    }
    /// Draws what follows as one group at `opacity`, mixed with what is
    /// under it by `blend`, until [`Self::pop_group`]. A native layer draws
    /// it as a sprite.
    pub fn push_group(&mut self, opacity: f32, blend: Blend) {
        let opacity = opacity.clamp(0., 1.);
        self.drawing.ops.push(Op::Group { opacity, blend });
    }
    pub fn pop_group(&mut self) {
        self.drawing.ops.push(Op::PopGroup);
    }
    /// Places `symbol` through `place`, after the transform in force, with
    /// every paint of it replaced by `paint` when given.
    pub fn symbol(&mut self, symbol: &Symbol, place: DAffine2, paint: Option<Paint>) {
        if symbol.0.is_empty() {
            return;
        }
        self.push_transform(place);
        self.grow(symbol.bounds());
        let transform = self.current;
        self.drawing.ops.push(Op::Symbol {
            symbol: symbol.clone(),
            transform,
            paint,
        });
        self.pop_transform();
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
        self.shape(shape, &ShapeStyle::stroked(stroke.clone()));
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
    pub(crate) fn shared_path(&mut self, path: Arc<Path>, style: &ShapeStyle) {
        self.shape(Shape::Path(path), style);
    }
    /// `image` stretched over `rect`, its first pixel at `rect.min`.
    pub fn image(
        &mut self,
        rect: WorldRect,
        image: &CanvasImage,
        opacity: f32,
        sampling: ImageSampling,
    ) {
        if rect.is_empty() || opacity <= 0. {
            return;
        }
        self.grow(rect);
        let transform = self.current;
        self.drawing.ops.push(Op::Image {
            image: image.clone(),
            rect,
            opacity: opacity.min(1.),
            sampling,
            transform,
        });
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
            Length::World(units) if !self.drawing.is_pixels(self.current) => {
                units * linear_scale(&self.transform())
            }
            _ => f64::INFINITY,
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

    /// Glyphs of an embedded font by id, anchored at `at` and placed by the
    /// transform in force like any shape: they scale and turn with it, are
    /// always drawn by the rasteriser, and take no part in label thinning.
    pub fn glyphs(&mut self, run: &GlyphRun, at: DVec2) {
        self.push_glyphs(run, at, None);
    }
    /// Glyphs as [`Self::glyphs`] places them, over an outline of theirs.
    pub fn glyphs_with_halo(&mut self, run: &GlyphRun, at: DVec2, halo: Halo) {
        self.push_glyphs(run, at, Some(halo));
    }
    fn push_glyphs(&mut self, run: &GlyphRun, at: DVec2, halo: Option<Halo>) {
        if run.glyphs.is_empty() || run.size <= 0. {
            return;
        }
        let reach = run.glyphs.iter().map(|(_, offset)| at + *offset);
        self.grow(WorldRect::from_points(reach).inflate(run.size));
        let transform = self.current;
        self.drawing.ops.push(Op::Glyphs {
            run: Arc::new(run.clone()),
            at,
            transform,
            halo,
        });
    }

    pub fn finish(self) -> Drawing {
        self.drawing
    }

    fn shape(&mut self, shape: Shape, style: &ShapeStyle) {
        if style.fill.is_none() && style.stroke.is_none() {
            return;
        }
        let half = match style.stroke.as_ref().map(|s| s.width) {
            Some(Length::World(width)) => width / 2.,
            _ => 0.,
        };
        self.grow(shape.bounds().inflate(half));
        let transform = self.current;
        let shadow = style.shadow.filter(|_| matches!(shape, Shape::Rect { .. }));
        let style = Arc::new(ShapeStyle {
            shadow,
            ..style.clone()
        });
        self.drawing.ops.push(Op::Shape {
            shape,
            style,
            transform,
        });
    }
    fn grow(&mut self, local: WorldRect) {
        let world = match self.drawing.space(self.current) {
            Space::World(t) => local.transform(&t),
            Space::Pixels { anchor, .. } => WorldRect::new(anchor, anchor),
        };
        self.drawing.bounds = self.drawing.bounds.union(world);
    }
}

/// Whether an angle in radians reads as level.
pub(crate) fn is_level(angle: f64) -> bool {
    let turn = angle.rem_euclid(std::f64::consts::TAU);
    turn.min(std::f64::consts::TAU - turn) < 1e-3
}
