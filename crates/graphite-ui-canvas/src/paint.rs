use crate::geom::WorldRect;
use glam::DVec2;
use graphite_ui::gpui_kit::{Hsla, SharedString};
use graphite_ui::theme::Palette;
use std::sync::Arc;

/// A theme colour, resolved when drawn so that content follows the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Token {
    Text,
    Muted,
    Faint,
    Accent,
    Border,
    BorderStrong,
    Background,
    Surface,
    Sunken,
    Selected,
    Info,
    Success,
    Warning,
    Danger,
}

impl Token {
    pub fn resolve(self, palette: &Palette) -> Hsla {
        match self {
            Self::Text => palette.text,
            Self::Muted => palette.muted,
            Self::Faint => palette.faint,
            Self::Accent => palette.accent,
            Self::Border => palette.border,
            Self::BorderStrong => palette.border_strong,
            Self::Background => palette.background,
            Self::Surface => palette.surface,
            Self::Sunken => palette.sunken,
            Self::Selected => palette.selected,
            Self::Info => palette.info.solid,
            Self::Success => palette.success.solid,
            Self::Warning => palette.warning.solid,
            Self::Danger => palette.danger.solid,
        }
    }
}

/// What fills or strokes: a theme token, or a colour of the application's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Token(Token),
    /// A token at an opacity.
    Faded(Token, f32),
    Color(Hsla),
}

impl Paint {
    pub fn resolve(&self, palette: &Palette) -> Hsla {
        match *self {
            Self::Token(token) => token.resolve(palette),
            Self::Faded(token, opacity) => token.resolve(palette).opacity(opacity),
            Self::Color(color) => color,
        }
    }
    /// The same paint at `opacity` times its own.
    pub(crate) fn faded(&self, opacity: f32) -> Self {
        match *self {
            Self::Token(token) => Self::Faded(token, opacity),
            Self::Faded(token, own) => Self::Faded(token, own * opacity),
            Self::Color(color) => Self::Color(color.opacity(opacity)),
        }
    }
}

impl From<Token> for Paint {
    fn from(token: Token) -> Self {
        Self::Token(token)
    }
}

impl From<Hsla> for Paint {
    fn from(color: Hsla) -> Self {
        Self::Color(color)
    }
}

/// A size in logical pixels, constant at any zoom, or in world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Length {
    Pixels(f64),
    World(f64),
}

impl Length {
    /// In pixels, at `pixels_per_unit`.
    pub fn pixels(&self, pixels_per_unit: f64) -> f64 {
        match *self {
            Self::Pixels(px) => px,
            Self::World(units) => units * pixels_per_unit,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Join {
    #[default]
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cap {
    #[default]
    Butt,
    Round,
    Square,
}

/// Dashes along a stroke: up to four on and off lengths, repeated and
/// continuous along each subpath, in pixels or world units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dash {
    lengths: [f64; 4],
    count: u8,
    world: bool,
    offset: f64,
}

impl Dash {
    /// On and off lengths in logical pixels; an odd count repeats twice.
    pub fn pixels(pattern: &[f64]) -> Self {
        Self::make(pattern, false)
    }
    pub fn world(pattern: &[f64]) -> Self {
        Self::make(pattern, true)
    }
    fn make(pattern: &[f64], world: bool) -> Self {
        let mut lengths = [0.; 4];
        let count = pattern.len().min(4);
        for (slot, length) in lengths.iter_mut().zip(pattern) {
            *slot = length.max(0.);
        }
        Self {
            lengths,
            count: count as u8,
            world,
            offset: 0.,
        }
    }
    /// How far into the pattern the stroke starts, in the pattern's units.
    pub fn offset(mut self, offset: f64) -> Self {
        self.offset = offset;
        self
    }
    /// The pattern and offset in output pixels, given output pixels per
    /// logical pixel and per world unit; `None` when it draws nothing dashed.
    pub(crate) fn output(&self, pixel: f64, per_unit: f64) -> Option<(Vec<f64>, f64)> {
        let scale = if self.world { per_unit } else { pixel };
        let mut pattern: Vec<f64> = self.lengths[..usize::from(self.count)]
            .iter()
            .map(|l| l * scale)
            .collect();
        if pattern.len() % 2 == 1 {
            pattern.extend_from_within(..);
        }
        (pattern.iter().sum::<f64>() > 0.).then_some((pattern, self.offset * scale))
    }
}

/// A shape at either end of a stroke, sized by the stroke's width and
/// turned along its last segment.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Marker {
    Arrow,
    OpenArrow,
    Diamond,
    Circle,
    Bar,
    /// Filled, in stroke widths, pointing along +x with its tip at the origin.
    Path(Arc<Path>),
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Stroke {
    pub width: Length,
    pub paint: Paint,
    pub join: Join,
    pub cap: Cap,
    pub dash: Option<Dash>,
    pub start: Option<Marker>,
    pub end: Option<Marker>,
}

impl Stroke {
    pub fn new(paint: impl Into<Paint>, width: Length) -> Self {
        Self {
            width,
            paint: paint.into(),
            join: Join::default(),
            cap: Cap::default(),
            dash: None,
            start: None,
            end: None,
        }
    }
    /// A one pixel hairline.
    pub fn hairline(paint: impl Into<Paint>) -> Self {
        Self::new(paint, Length::Pixels(1.))
    }
    pub fn join(mut self, join: Join) -> Self {
        self.join = join;
        self
    }
    pub fn cap(mut self, cap: Cap) -> Self {
        self.cap = cap;
        self
    }
    pub fn dash(mut self, dash: Dash) -> Self {
        self.dash = Some(dash);
        self
    }
    /// A marker at the first point of an open stroke.
    pub fn start(mut self, marker: Marker) -> Self {
        self.start = Some(marker);
        self
    }
    /// A marker at the last point of an open stroke.
    pub fn end(mut self, marker: Marker) -> Self {
        self.end = Some(marker);
        self
    }
    /// Whether it draws more than a plain outline.
    pub(crate) fn is_styled(&self) -> bool {
        self.dash.is_some() || self.start.is_some() || self.end.is_some()
    }
}

/// Colour stops of a gradient, at offsets from 0 to 1.
pub type Stops = Arc<[(f32, Paint)]>;

/// What fills a closed shape: a paint, a gradient in item coordinates, or a
/// hatch of parallel lines.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Fill {
    Solid(Paint),
    Linear {
        from: DVec2,
        to: DVec2,
        stops: Stops,
    },
    Radial {
        center: DVec2,
        radius: f64,
        stops: Stops,
    },
    Hatch {
        paint: Paint,
        /// Radians from the item's x axis.
        angle: f64,
        spacing: Length,
        width: Length,
    },
}

impl Fill {
    pub fn linear<P: Into<Paint>>(
        from: DVec2,
        to: DVec2,
        stops: impl IntoIterator<Item = (f32, P)>,
    ) -> Self {
        Self::Linear {
            from,
            to,
            stops: collect_stops(stops),
        }
    }
    pub fn radial<P: Into<Paint>>(
        center: DVec2,
        radius: f64,
        stops: impl IntoIterator<Item = (f32, P)>,
    ) -> Self {
        Self::Radial {
            center,
            radius,
            stops: collect_stops(stops),
        }
    }
    /// One pixel lines `spacing` apart at `angle`.
    pub fn hatch(paint: impl Into<Paint>, angle: f64, spacing: Length) -> Self {
        Self::Hatch {
            paint: paint.into(),
            angle,
            spacing,
            width: Length::Pixels(1.),
        }
    }
    /// The paint that stands for it when drawn small: the first stop of a
    /// gradient, the lines of a hatch.
    pub fn main_paint(&self) -> Paint {
        match self {
            Self::Solid(paint) | Self::Hatch { paint, .. } => *paint,
            Self::Linear { stops, .. } | Self::Radial { stops, .. } => stops
                .first()
                .map_or(Paint::Token(Token::Faint), |(_, paint)| *paint),
        }
    }
    pub(crate) fn solid(&self) -> Option<Paint> {
        match self {
            Self::Solid(paint) => Some(*paint),
            _ => None,
        }
    }
}

fn collect_stops<P: Into<Paint>>(stops: impl IntoIterator<Item = (f32, P)>) -> Stops {
    stops
        .into_iter()
        .map(|(offset, paint)| (offset.clamp(0., 1.), paint.into()))
        .collect()
}

impl<T: Into<Paint>> From<T> for Fill {
    fn from(paint: T) -> Self {
        Self::Solid(paint.into())
    }
}

/// A blurred copy under a rectangle, offset on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Shadow {
    pub paint: Paint,
    /// Logical pixels on screen, down and right.
    pub offset: DVec2,
    /// The blur's standard deviation in logical pixels.
    pub blur: f64,
}

impl Shadow {
    pub fn new(paint: impl Into<Paint>, offset: DVec2, blur: f64) -> Self {
        Self {
            paint: paint.into(),
            offset,
            blur,
        }
    }
}

/// How a group mixes with what is under it: the separable modes, then the
/// four that mix hue, saturation and luminosity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl Blend {
    pub const ALL: [Self; 16] = [
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Overlay,
        Self::Darken,
        Self::Lighten,
        Self::ColorDodge,
        Self::ColorBurn,
        Self::HardLight,
        Self::SoftLight,
        Self::Difference,
        Self::Exclusion,
        Self::Hue,
        Self::Saturation,
        Self::Color,
        Self::Luminosity,
    ];
    /// Its name as CSS `mix-blend-mode` and document formats spell it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Multiply => "multiply",
            Self::Screen => "screen",
            Self::Overlay => "overlay",
            Self::Darken => "darken",
            Self::Lighten => "lighten",
            Self::ColorDodge => "color-dodge",
            Self::ColorBurn => "color-burn",
            Self::HardLight => "hard-light",
            Self::SoftLight => "soft-light",
            Self::Difference => "difference",
            Self::Exclusion => "exclusion",
            Self::Hue => "hue",
            Self::Saturation => "saturation",
            Self::Color => "color",
            Self::Luminosity => "luminosity",
        }
    }
}

/// How a closed shape is drawn: a fill, an outline or both, and under a
/// rectangle a shadow.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct ShapeStyle {
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    pub shadow: Option<Shadow>,
}

impl ShapeStyle {
    pub fn filled(fill: impl Into<Fill>) -> Self {
        Self {
            fill: Some(fill.into()),
            ..Self::default()
        }
    }
    pub fn stroked(stroke: Stroke) -> Self {
        Self {
            stroke: Some(stroke),
            ..Self::default()
        }
    }
    pub fn fill(mut self, fill: impl Into<Fill>) -> Self {
        self.fill = Some(fill.into());
        self
    }
    pub fn stroke(mut self, stroke: Stroke) -> Self {
        self.stroke = Some(stroke);
        self
    }
    /// Drawn under rectangles only.
    pub fn shadow(mut self, shadow: Shadow) -> Self {
        self.shadow = Some(shadow);
        self
    }
}

/// Where the anchor point sits along the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// Where the anchor point sits across the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Baseline {
    Top,
    #[default]
    Middle,
    Alphabetic,
    Bottom,
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TextStyle {
    pub size: Length,
    pub paint: Paint,
    pub align: Align,
    pub baseline: Baseline,
    /// Radians from the item's x axis, turning as the item's y axis runs.
    pub angle: f64,
    /// Kept level on screen whatever the angle of the view or the item.
    pub upright: bool,
    /// Turns with a rotated view. By default text keeps its angle to the
    /// screen as the view turns, so level labels stay level and are drawn
    /// by GPUI.
    pub turns_with_view: bool,
    /// `None` is the theme's interface font.
    pub family: Option<SharedString>,
    /// Where labels collide, the higher priority is kept.
    pub priority: i32,
    /// An outline under the letters; text with one is drawn by the
    /// rasteriser or as outlines, never as a thinned label.
    pub halo: Option<Halo>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: Length::Pixels(f64::from(graphite_ui::theme::Typography::DEFAULT.body)),
            paint: Paint::Token(Token::Text),
            align: Align::Start,
            baseline: Baseline::Middle,
            angle: 0.,
            upright: false,
            turns_with_view: false,
            family: None,
            priority: 0,
            halo: None,
        }
    }
}

impl TextStyle {
    pub fn size(mut self, size: Length) -> Self {
        self.size = size;
        self
    }
    pub fn paint(mut self, paint: impl Into<Paint>) -> Self {
        self.paint = paint.into();
        self
    }
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
    pub fn baseline(mut self, baseline: Baseline) -> Self {
        self.baseline = baseline;
        self
    }
    pub fn angle(mut self, radians: f64) -> Self {
        self.angle = radians;
        self
    }
    pub fn upright(mut self, upright: bool) -> Self {
        self.upright = upright;
        self
    }
    pub fn turns_with_view(mut self, turns: bool) -> Self {
        self.turns_with_view = turns;
        self
    }
    pub fn family(mut self, family: impl Into<SharedString>) -> Self {
        self.family = Some(family.into());
        self
    }
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
    pub fn halo(mut self, halo: Halo) -> Self {
        self.halo = Some(halo);
        self
    }
}

/// An em on screen smaller than this many logical pixels drops its text's
/// halo, as an outline would bury letters that small; export always keeps it.
pub const HALO_MIN_PIXELS: f64 = 6.;

/// An outline stroked round letters, under their fill, so that text reads
/// over the lines and fills behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Halo {
    pub paint: Paint,
    /// The stroke's full width: half of it lies outside the letters.
    pub width: Length,
}

impl Halo {
    pub fn new(paint: impl Into<Paint>, width: Length) -> Self {
        Self {
            paint: paint.into(),
            width,
        }
    }
    /// The stroke it draws: round, so that corners stay smooth.
    pub(crate) fn stroke(&self) -> Stroke {
        let mut stroke = Stroke::new(self.paint, self.width);
        (stroke.join, stroke.cap) = (Join::Round, Cap::Round);
        stroke
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Seg {
    Move(DVec2),
    Line(DVec2),
    Quad(DVec2, DVec2),
    Cubic(DVec2, DVec2, DVec2),
    Close,
}

/// A path of lines, quadratic and cubic curves and arcs, in item coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub(crate) segs: Vec<Seg>,
    current: DVec2,
    pub(crate) even_odd: bool,
}

impl Path {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn move_to(mut self, to: DVec2) -> Self {
        self.segs.push(Seg::Move(to));
        self.current = to;
        self
    }
    pub fn line_to(mut self, to: DVec2) -> Self {
        self.segs.push(Seg::Line(to));
        self.current = to;
        self
    }
    pub fn quad_to(mut self, control: DVec2, to: DVec2) -> Self {
        self.segs.push(Seg::Quad(control, to));
        self.current = to;
        self
    }
    pub fn cubic_to(mut self, c1: DVec2, c2: DVec2, to: DVec2) -> Self {
        self.segs.push(Seg::Cubic(c1, c2, to));
        self.current = to;
        self
    }
    /// An elliptical arc about `center` from `start` through `sweep`
    /// radians, joined to the current point by a line.
    pub fn arc(mut self, center: DVec2, radii: DVec2, start: f64, sweep: f64) -> Self {
        let at = |a: f64| center + radii * DVec2::from_angle(a);
        let first = at(start);
        self.segs.push(if self.segs.is_empty() {
            Seg::Move(first)
        } else {
            Seg::Line(first)
        });
        let pieces = (sweep.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.) as usize;
        let step = sweep / pieces as f64;
        let k = 4. / 3. * (step / 4.).tan();
        for i in 0..pieces {
            let (a0, a1) = (start + step * i as f64, start + step * (i + 1) as f64);
            let (p0, p1) = (at(a0), at(a1));
            let t0 = radii * DVec2::from_angle(a0).perp();
            let t1 = radii * DVec2::from_angle(a1).perp();
            self.segs.push(Seg::Cubic(p0 + t0 * k, p1 - t1 * k, p1));
        }
        self.current = at(start + sweep);
        self
    }
    pub fn close(mut self) -> Self {
        self.segs.push(Seg::Close);
        self
    }
    /// Fills by the even-odd rule, so overlaps and inner subpaths are holes
    /// whatever their direction; the default is non-zero.
    pub fn fill_even_odd(mut self, even_odd: bool) -> Self {
        self.even_odd = even_odd;
        self
    }
    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }
    /// The bounds of its points and control points.
    pub fn bounds(&self) -> WorldRect {
        let points = self.segs.iter().flat_map(|seg| match *seg {
            Seg::Move(p) | Seg::Line(p) => vec![p],
            Seg::Quad(c, p) => vec![c, p],
            Seg::Cubic(a, b, p) => vec![a, b, p],
            Seg::Close => vec![],
        });
        WorldRect::from_points(points)
    }
    /// Straight lines within `tolerance` of the curves, one list per subpath,
    /// with whether it is closed.
    pub(crate) fn flatten(&self, tolerance: f64) -> Vec<(Vec<DVec2>, bool)> {
        let mut out: Vec<(Vec<DVec2>, bool)> = Vec::new();
        let mut last = DVec2::ZERO;
        for seg in &self.segs {
            match *seg {
                Seg::Move(p) => {
                    out.push((vec![p], false));
                    last = p;
                }
                Seg::Close => {
                    if let Some((points, closed)) = out.last_mut() {
                        *closed = true;
                        last = points[0];
                    }
                }
                _ => {
                    if out.last().is_none_or(|(_, closed)| *closed) {
                        out.push((vec![last], false));
                    }
                    let points = &mut out.last_mut().expect("a subpath").0;
                    match *seg {
                        Seg::Line(p) => points.push(p),
                        Seg::Quad(c, p) => {
                            let n = steps(last.distance(c) + c.distance(p), tolerance);
                            points.extend((1..=n).map(|i| {
                                let t = i as f64 / n as f64;
                                last.lerp(c, t).lerp(c.lerp(p, t), t)
                            }));
                        }
                        Seg::Cubic(a, b, p) => {
                            let n =
                                steps(last.distance(a) + a.distance(b) + b.distance(p), tolerance);
                            points.extend((1..=n).map(|i| {
                                let t = i as f64 / n as f64;
                                let (ab, bc) = (
                                    last.lerp(a, t).lerp(a.lerp(b, t), t),
                                    a.lerp(b, t).lerp(b.lerp(p, t), t),
                                );
                                ab.lerp(bc, t)
                            }));
                        }
                        _ => unreachable!(),
                    }
                    last = *points.last().expect("a point");
                }
            }
        }
        out
    }
}

fn steps(length: f64, tolerance: f64) -> usize {
    ((length / tolerance.max(1e-9)).sqrt().ceil() as usize).clamp(1, 64)
}
