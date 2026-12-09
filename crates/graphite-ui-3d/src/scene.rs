//! What a viewport draws: named layers of point clouds and line sets. The
//! geometry sits behind `Arc`s, so a scene clones cheaply for the render thread.
use glam::Vec3;
use std::sync::Arc;

pub type Rgb = [u8; 3];

pub(crate) const NO_COLOR: Rgb = [128, 128, 128];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub const EMPTY: Self = Self {
        min: Vec3::INFINITY,
        max: Vec3::NEG_INFINITY,
    };

    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Self {
        points.into_iter().fold(Self::EMPTY, |bounds, point| Self {
            min: bounds.min.min(point),
            max: bounds.max.max(point),
        })
    }
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.min.cmpgt(self.max).any()
    }
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) * 0.5
    }
    /// Half the diagonal: the radius of the enclosing sphere.
    pub fn radius(&self) -> f32 {
        (self.max - self.min).length() * 0.5
    }
    pub fn corners(&self) -> [Vec3; 8] {
        let pick = |i: usize, axis: usize| {
            if i >> axis & 1 == 0 {
                self.min[axis]
            } else {
                self.max[axis]
            }
        };
        std::array::from_fn(|i| Vec3::new(pick(i, 0), pick(i, 1), pick(i, 2)))
    }
}

/// A colour ramp a scalar is mapped through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ramp {
    Viridis,
    Turbo,
    Terrain,
    Gray,
}

impl Ramp {
    fn stops(self) -> &'static [u32] {
        match self {
            Self::Viridis => &[
                0x440154, 0x472d7b, 0x3b528b, 0x2c728e, 0x21918c, 0x28ae80, 0x5ec962, 0xaddc30,
                0xfde725,
            ],
            Self::Turbo => &[
                0x30123b, 0x4662d7, 0x36aaf9, 0x1ae4b6, 0x72fe5e, 0xc7ef34, 0xfaba39, 0xf66b19,
                0xca2a04, 0x7a0403,
            ],
            Self::Terrain => &[
                0x2f6b4f, 0x5c9a56, 0xa9c66a, 0xe6d9a2, 0xc09a6b, 0x8d6748, 0xf4f1ec,
            ],
            Self::Gray => &[0x1e1e1e, 0xf2f2f2],
        }
    }

    /// The colour at `t`, clamped to `0..=1`.
    pub fn color(self, t: f32) -> Rgb {
        let stops = self.stops();
        let at = t.clamp(0., 1.) * (stops.len() - 1) as f32;
        let low = (at as usize).min(stops.len() - 2);
        let (a, b, mix) = (stops[low], stops[low + 1], at - low as f32);
        std::array::from_fn(|channel| {
            let shift = 16 - 8 * channel as u32;
            let (a, b) = ((a >> shift & 0xff) as f32, (b >> shift & 0xff) as f32);
            (a + (b - a) * mix).round() as u8
        })
    }
}

/// A per-point value, such as intensity, with its cached range.
#[derive(Clone, Debug)]
pub struct ScalarField {
    pub name: Arc<str>,
    pub values: Arc<[f32]>,
    pub range: [f32; 2],
}

/// Positions with optional per-point colours and scalar fields.
#[derive(Clone, Debug)]
pub struct PointCloud {
    positions: Arc<[Vec3]>,
    colors: Option<Arc<[Rgb]>>,
    scalars: Vec<ScalarField>,
    bounds: Aabb,
}

impl PointCloud {
    pub fn new(positions: impl Into<Arc<[Vec3]>>) -> Self {
        let positions = positions.into();
        let bounds = Aabb::from_points(positions.iter().copied());
        Self {
            positions,
            colors: None,
            scalars: Vec::new(),
            bounds,
        }
    }
    /// # Panics
    /// When there is not one colour per point.
    pub fn with_colors(mut self, colors: impl Into<Arc<[Rgb]>>) -> Self {
        let colors = colors.into();
        assert_eq!(colors.len(), self.positions.len(), "one colour per point");
        self.colors = Some(colors);
        self
    }
    /// # Panics
    /// When there is not one value per point.
    pub fn with_scalar(mut self, name: &str, values: impl Into<Arc<[f32]>>) -> Self {
        let values = values.into();
        assert_eq!(values.len(), self.positions.len(), "one value per point");
        let range = values
            .iter()
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], value| {
                [low.min(*value), high.max(*value)]
            });
        self.scalars.push(ScalarField {
            name: name.into(),
            values,
            range,
        });
        self
    }
    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }
    pub fn colors(&self) -> Option<&[Rgb]> {
        self.colors.as_deref()
    }
    /// The shared data, which identifies it in a GPU upload cache.
    pub(crate) fn shared_positions(&self) -> &Arc<[Vec3]> {
        &self.positions
    }
    pub(crate) fn shared_colors(&self) -> Option<&Arc<[Rgb]>> {
        self.colors.as_ref()
    }
    pub fn scalars(&self) -> &[ScalarField] {
        &self.scalars
    }
    pub fn scalar(&self, name: &str) -> Option<&ScalarField> {
        self.scalars.iter().find(|field| &*field.name == name)
    }
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
    pub fn len(&self) -> usize {
        self.positions.len()
    }
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }
}

/// How the points of one layer are coloured. A `range` of `None` spans the
/// scene's height, or the field's own values.
#[derive(Clone, Debug, PartialEq)]
pub enum PointColor {
    Uniform(Rgb),
    /// The cloud's own colours; mid grey when it has none.
    Rgb,
    Height {
        ramp: Ramp,
        range: Option<[f32; 2]>,
    },
    Scalar {
        field: Arc<str>,
        ramp: Ramp,
        range: Option<[f32; 2]>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointStyle {
    pub color: PointColor,
    /// The splat diameter in logical pixels.
    pub size: f32,
}

impl Default for PointStyle {
    fn default() -> Self {
        Self {
            color: PointColor::Rgb,
            size: 2.,
        }
    }
}

/// What a ramp-coloured layer needs for its legend.
#[derive(Clone, Debug, PartialEq)]
pub struct Legend {
    pub title: Arc<str>,
    pub ramp: Ramp,
    pub range: [f32; 2],
}

/// Independent segments with an optional colour each.
#[derive(Clone, Debug)]
pub struct LineSet {
    segments: Arc<[[Vec3; 2]]>,
    colors: Option<Arc<[Rgb]>>,
    bounds: Aabb,
}

impl LineSet {
    pub fn new(segments: impl Into<Arc<[[Vec3; 2]]>>) -> Self {
        let segments = segments.into();
        let bounds = Aabb::from_points(segments.iter().flatten().copied());
        Self {
            segments,
            colors: None,
            bounds,
        }
    }
    /// # Panics
    /// When there is not one colour per segment.
    pub fn with_colors(mut self, colors: impl Into<Arc<[Rgb]>>) -> Self {
        let colors = colors.into();
        assert_eq!(colors.len(), self.segments.len(), "one colour per segment");
        self.colors = Some(colors);
        self
    }
    pub fn polyline(points: &[Vec3], closed: bool) -> Self {
        let mut segments: Vec<[Vec3; 2]> =
            points.windows(2).map(|pair| [pair[0], pair[1]]).collect();
        if let (true, [first, .., last]) = (closed, points) {
            segments.push([*last, *first]);
        }
        Self::new(segments)
    }
    /// A square grid in the XY plane through `center`, `step` apart.
    pub fn grid(center: Vec3, half_extent: f32, step: f32) -> Self {
        let count = (half_extent / step).floor() as i32;
        let reach = count as f32 * step;
        let segments: Vec<[Vec3; 2]> = (-count..=count)
            .flat_map(|line| {
                let at = line as f32 * step;
                [
                    [Vec3::new(at, -reach, 0.), Vec3::new(at, reach, 0.)],
                    [Vec3::new(-reach, at, 0.), Vec3::new(reach, at, 0.)],
                ]
            })
            .map(|[a, b]| [a + center, b + center])
            .collect();
        Self::new(segments)
    }
    /// The X, Y and Z axes from `origin`, coloured by `colors` in that order.
    pub fn axes(origin: Vec3, length: f32, colors: [Rgb; 3]) -> Self {
        let segments = [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| [origin, origin + axis * length]);
        Self::new(segments).with_colors(colors)
    }
    /// The twelve edges of `bounds`.
    pub fn bounding_box(bounds: Aabb) -> Self {
        let corners = bounds.corners();
        let segments: Vec<[Vec3; 2]> = (0..8)
            .flat_map(|from| (0..3).map(move |axis| (from, from | 1 << axis)))
            .filter(|(from, to)| from != to)
            .map(|(from, to)| [corners[from], corners[to]])
            .collect();
        Self::new(segments)
    }
    pub fn segments(&self) -> &[[Vec3; 2]] {
        &self.segments
    }
    pub fn colors(&self) -> Option<&[Rgb]> {
        self.colors.as_deref()
    }
    pub(crate) fn shared_segments(&self) -> &Arc<[[Vec3; 2]]> {
        &self.segments
    }
    pub(crate) fn shared_colors(&self) -> Option<&Arc<[Rgb]>> {
        self.colors.as_ref()
    }
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineStyle {
    /// Used by segments without a colour of their own.
    pub color: Rgb,
    /// In logical pixels.
    pub width: f32,
}

impl Default for LineStyle {
    fn default() -> Self {
        Self {
            color: NO_COLOR,
            width: 1.,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Content {
    Points {
        cloud: Arc<PointCloud>,
        style: PointStyle,
    },
    Lines {
        lines: Arc<LineSet>,
        style: LineStyle,
    },
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub name: Arc<str>,
    pub visible: bool,
    /// Reference geometry, such as a grid: left out of fitting and picking.
    pub reference: bool,
    pub content: Content,
}

impl Layer {
    fn new(name: &str, content: Content) -> Self {
        Self {
            name: name.into(),
            visible: true,
            reference: false,
            content,
        }
    }
    pub fn points(name: &str, cloud: impl Into<Arc<PointCloud>>, style: PointStyle) -> Self {
        let cloud = cloud.into();
        Self::new(name, Content::Points { cloud, style })
    }
    pub fn lines(name: &str, lines: impl Into<Arc<LineSet>>, style: LineStyle) -> Self {
        let lines = lines.into();
        Self::new(name, Content::Lines { lines, style })
    }
    pub fn reference(mut self) -> Self {
        self.reference = true;
        self
    }
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }
    pub fn bounds(&self) -> Aabb {
        match &self.content {
            Content::Points { cloud, .. } => cloud.bounds(),
            Content::Lines { lines, .. } => lines.bounds(),
        }
    }
    /// The number of points or segments.
    pub fn len(&self) -> usize {
        match &self.content {
            Content::Points { cloud, .. } => cloud.len(),
            Content::Lines { lines, .. } => lines.segments().len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Where element `index` is: a point, or the middle of a segment.
    pub fn position(&self, index: usize) -> Option<Vec3> {
        match &self.content {
            Content::Points { cloud, .. } => cloud.positions().get(index).copied(),
            Content::Lines { lines, .. } => {
                lines.segments().get(index).map(|[a, b]| (*a + *b) * 0.5)
            }
        }
    }
    pub fn point_style_mut(&mut self) -> Option<&mut PointStyle> {
        match &mut self.content {
            Content::Points { style, .. } => Some(style),
            Content::Lines { .. } => None,
        }
    }
    pub fn line_style_mut(&mut self) -> Option<&mut LineStyle> {
        match &mut self.content {
            Content::Lines { style, .. } => Some(style),
            Content::Points { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scene {
    layers: Vec<Layer>,
}

impl Scene {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with(mut self, layer: Layer) -> Self {
        self.layers.push(layer);
        self
    }
    /// Adds a layer and returns its index.
    pub fn push(&mut self, layer: Layer) -> usize {
        self.layers.push(layer);
        self.layers.len() - 1
    }
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }
    pub fn layers_mut(&mut self) -> &mut [Layer] {
        &mut self.layers
    }
    pub fn find(&self, name: &str) -> Option<usize> {
        self.layers.iter().position(|layer| &*layer.name == name)
    }
    fn shown(&self) -> impl Iterator<Item = &Layer> {
        self.layers.iter().filter(|layer| layer.visible)
    }
    /// The extent of the visible data; reference layers count only when
    /// nothing else is shown.
    pub fn bounds(&self) -> Aabb {
        let union = |reference: bool| {
            self.shown()
                .filter(|layer| layer.reference == reference && !layer.is_empty())
                .fold(Aabb::EMPTY, |bounds, layer| bounds.union(layer.bounds()))
        };
        let data = union(false);
        if data.is_empty() { union(true) } else { data }
    }
    /// The number of points in visible layers.
    pub fn point_count(&self) -> usize {
        self.shown()
            .filter(|layer| matches!(layer.content, Content::Points { .. }))
            .map(Layer::len)
            .sum()
    }
    /// The ramp, range and title of the first visible ramp-coloured layer.
    pub fn legend(&self) -> Option<Legend> {
        let height = self.bounds();
        self.shown().find_map(|layer| {
            let Content::Points { cloud, style } = &layer.content else {
                return None;
            };
            match &style.color {
                PointColor::Height { ramp, range } => Some(Legend {
                    title: "Height".into(),
                    ramp: *ramp,
                    range: range.unwrap_or([height.min.z, height.max.z]),
                }),
                PointColor::Scalar { field, ramp, range } => Some(Legend {
                    title: field.clone(),
                    ramp: *ramp,
                    range: range.or(cloud.scalar(field).map(|field| field.range))?,
                }),
                PointColor::Uniform(_) | PointColor::Rgb => None,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramps_interpolate_between_their_stops_and_clamp() {
        for (ramp, t, expected) in [
            (Ramp::Gray, 0., [0x1e, 0x1e, 0x1e]),
            (Ramp::Gray, 1., [0xf2, 0xf2, 0xf2]),
            (Ramp::Gray, 0.5, [0x88, 0x88, 0x88]),
            (Ramp::Gray, -3., [0x1e, 0x1e, 0x1e]),
            (Ramp::Gray, 7., [0xf2, 0xf2, 0xf2]),
            (Ramp::Viridis, 0., [0x44, 0x01, 0x54]),
            (Ramp::Viridis, 0.5, [0x21, 0x91, 0x8c]),
            (Ramp::Viridis, 1., [0xfd, 0xe7, 0x25]),
            (Ramp::Turbo, 1., [0x7a, 0x04, 0x03]),
        ] {
            assert_eq!(ramp.color(t), expected, "{ramp:?} at {t}");
        }
    }

    #[test]
    fn bounds_cover_visible_data_and_fall_back_to_reference_layers() {
        let cloud = PointCloud::new(vec![Vec3::ZERO, Vec3::new(2., 4., 6.)]);
        let grid = LineSet::grid(Vec3::ZERO, 10., 5.);
        assert_eq!(grid.segments().len(), 10);
        assert_eq!(LineSet::bounding_box(cloud.bounds()).segments().len(), 12);
        let mut scene = Scene::new()
            .with(Layer::points("cloud", cloud, PointStyle::default()))
            .with(Layer::lines("grid", grid, LineStyle::default()).reference());
        assert_eq!(scene.bounds().max, Vec3::new(2., 4., 6.));
        assert_eq!(scene.point_count(), 2);
        scene.layers_mut()[0].visible = false;
        assert_eq!(scene.bounds().max, Vec3::new(10., 10., 0.));
        assert_eq!(scene.point_count(), 0);
        scene.layers_mut()[1].visible = false;
        assert!(scene.bounds().is_empty());
    }

    #[test]
    fn the_legend_resolves_the_range_a_ramp_spans() {
        let cloud = PointCloud::new(vec![Vec3::new(0., 0., -1.), Vec3::new(0., 0., 3.)])
            .with_scalar("Intensity", vec![0.25, 0.75]);
        let layer = |color| {
            let style = PointStyle { color, size: 2. };
            Scene::new().with(Layer::points("cloud", cloud.clone(), style))
        };
        let (ramp, field) = (Ramp::Viridis, Arc::<str>::from("Intensity"));
        for (color, expected) in [
            (PointColor::Rgb, None),
            (
                PointColor::Height { ramp, range: None },
                Some(("Height", [-1., 3.])),
            ),
            (
                PointColor::Scalar {
                    field: field.clone(),
                    ramp,
                    range: None,
                },
                Some(("Intensity", [0.25, 0.75])),
            ),
            (
                PointColor::Scalar {
                    field,
                    ramp,
                    range: Some([0., 1.]),
                },
                Some(("Intensity", [0., 1.])),
            ),
            (
                PointColor::Scalar {
                    field: "Missing".into(),
                    ramp,
                    range: None,
                },
                None,
            ),
        ] {
            let legend = layer(color).legend();
            let found = legend.as_ref().map(|legend| (&*legend.title, legend.range));
            assert_eq!(found, expected);
        }
    }
}
