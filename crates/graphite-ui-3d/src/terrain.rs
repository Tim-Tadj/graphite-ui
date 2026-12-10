//! Terrain as a grid of heights, drawn in tiles of [`TILE`] cells a side.
//! Each tile is drawn at the coarsest power-of-two stride whose error stays
//! under the planner's pixel threshold, as an ordinary mesh built once and
//! cached, with skirts hanging from its inner edges so that neighbours at
//! other strides leave no cracks.
use crate::lines::LineSet;
use crate::scene::{Aabb, ColorBy, Edges, FEATURE_ANGLE, Mesh, Ramp, Rgb, Shading};
use crate::selection::Ranges;
use glam::{DVec2, DVec3, Vec2, Vec3};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Cells a side of a tile.
pub const TILE: usize = 128;
/// Strides from one to a whole tile.
pub(crate) const LEVELS: usize = TILE.trailing_zeros() as usize + 1;
/// Tile meshes and edges kept for reuse.
const CACHED: usize = 4096;

/// The most each stride, `1 << k`, strays from the full grid, per tile.
type Errors = Arc<[[f32; LEVELS]]>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Mesh,
    Edges(u8),
}

#[derive(Clone)]
enum Built {
    Mesh(Arc<Mesh>),
    Edges(Arc<LineSet>),
}

#[derive(Default)]
struct Cache {
    entries: HashMap<(usize, usize, Part), (Built, u64)>,
    clock: u64,
}

/// Heights on a regular grid from an `f64` origin, `NaN` where there is a
/// hole. Each tile's height range is found when the grid is made; how far
/// each stride strays, which picks the stride to draw, by [`Self::prepare`],
/// which a viewport runs off the UI thread. Until then tiles are drawn at
/// their coarsest.
#[derive(Clone)]
pub struct HeightGrid {
    origin: DVec3,
    spacing: DVec2,
    columns: usize,
    rows: usize,
    heights: Arc<[f32]>,
    tiles: [usize; 2],
    /// Each tile's lowest and highest finite height.
    ranges: Arc<[[f32; 2]]>,
    errors: Arc<OnceLock<Errors>>,
    bounds: Aabb,
    cache: Arc<Mutex<Cache>>,
}

impl std::fmt::Debug for HeightGrid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeightGrid")
            .field("origin", &self.origin)
            .field("spacing", &self.spacing)
            .field("columns", &self.columns)
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

impl HeightGrid {
    /// `columns` by `rows` heights, row by row from `origin` along +X then
    /// +Y, `spacing` apart.
    ///
    /// # Panics
    /// When there is not one height per grid point, or fewer than two a side.
    pub fn new(
        origin: DVec3,
        spacing: DVec2,
        [columns, rows]: [usize; 2],
        heights: impl Into<Arc<[f32]>>,
    ) -> Self {
        let heights = heights.into();
        assert_eq!(heights.len(), columns * rows, "one height per grid point");
        assert!(columns >= 2 && rows >= 2, "a grid has a cell");
        let tiles = [(columns - 1).div_ceil(TILE), (rows - 1).div_ceil(TILE)];
        let mut grid = Self {
            origin,
            spacing,
            columns,
            rows,
            heights,
            tiles,
            ranges: Arc::new([]),
            errors: Arc::default(),
            bounds: Aabb::EMPTY,
            cache: Arc::default(),
        };
        let ranges = grid.each_tile(|tile| {
            let (first, last) = grid.span(tile);
            (first[1]..=last[1])
                .flat_map(|y| (first[0]..=last[0]).map(move |x| (x, y)))
                .map(|(x, y)| grid.height(x, y))
                .filter(|h| h.is_finite())
                .fold([f32::INFINITY, f32::NEG_INFINITY], |[l, h], v| {
                    [l.min(v), h.max(v)]
                })
        });
        let [low, high] = ranges
            .iter()
            .fold([f32::INFINITY, f32::NEG_INFINITY], |[l, h], [low, high]| {
                [l.min(*low), h.max(*high)]
            });
        let far = DVec2::new((columns - 1) as f64, (rows - 1) as f64) * spacing;
        grid.bounds = if low <= high {
            Aabb {
                min: origin + DVec3::new(0., 0., low.into()),
                max: origin + DVec3::new(far.x, far.y, high.into()),
            }
        } else {
            Aabb::EMPTY
        };
        grid.ranges = ranges.into();
        grid
    }
    /// `measure` of every tile, on every core.
    fn each_tile<T: Send + Default + Clone>(&self, measure: impl Fn(usize) -> T + Sync) -> Vec<T> {
        let count = self.tile_count();
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let mut all = vec![T::default(); count];
        std::thread::scope(|scope| {
            let measure = &measure;
            let parts: Vec<_> = (0..threads)
                .map(|part| {
                    scope.spawn(move || {
                        (part..count)
                            .step_by(threads)
                            .map(|tile| (tile, measure(tile)))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            for part in parts {
                for (tile, value) in part.join().unwrap_or_default() {
                    all[tile] = value;
                }
            }
        });
        all
    }
    /// Finds how far each stride of each tile strays from the full grid,
    /// once, on every core; a grid's clones share the result.
    pub fn prepare(&self) {
        self.errors.get_or_init(|| {
            let errors = self.each_tile(|tile| self.measure(tile));
            errors.into()
        });
    }
    /// Whether [`Self::prepare`] has run.
    pub fn is_prepared(&self) -> bool {
        self.errors.get().is_some()
    }
    /// Identifies the grid's data, which its clones share.
    pub(crate) fn key(&self) -> usize {
        Arc::as_ptr(&self.errors) as usize
    }
    pub fn origin(&self) -> DVec3 {
        self.origin
    }
    pub fn spacing(&self) -> DVec2 {
        self.spacing
    }
    /// Grid points along X and Y.
    pub fn dims(&self) -> [usize; 2] {
        [self.columns, self.rows]
    }
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }
    pub fn bounds(&self) -> Aabb {
        self.bounds
    }
    /// Cells: one fewer than points each way.
    pub fn len(&self) -> usize {
        (self.columns - 1) * (self.rows - 1)
    }
    pub fn is_empty(&self) -> bool {
        self.bounds.is_empty()
    }
    /// The number of tiles.
    pub fn tile_count(&self) -> usize {
        self.tiles[0] * self.tiles[1]
    }
    #[inline(always)]
    fn height(&self, x: usize, y: usize) -> f32 {
        self.heights[x + y * self.columns]
    }
    /// The first and last grid point of a tile along each axis.
    fn span(&self, tile: usize) -> ([usize; 2], [usize; 2]) {
        let (tx, ty) = (tile % self.tiles[0], tile / self.tiles[0]);
        let first = [tx * TILE, ty * TILE];
        let last = [
            (first[0] + TILE).min(self.columns - 1),
            (first[1] + TILE).min(self.rows - 1),
        ];
        (first, last)
    }
    /// The grid points a stride of `1 << level` keeps on one axis.
    fn stops(first: usize, last: usize, level: usize) -> Vec<usize> {
        let step = 1 << level;
        let mut stops: Vec<usize> = (first..last).step_by(step).collect();
        stops.push(last);
        stops
    }
    /// The stops of stride `step` from `first` to `last` around `at`, and
    /// how far `at` is between them.
    #[inline(always)]
    fn around(at: usize, first: usize, last: usize, step: usize) -> (usize, usize, f32) {
        let low = first + (at.min(last - 1) - first) / step * step;
        let high = (low + step).min(last);
        (low, high, (at - low) as f32 / (high - low) as f32)
    }
    fn measure(&self, tile: usize) -> [f32; LEVELS] {
        let (first, last) = self.span(tile);
        let mut errors = [0.; LEVELS];
        for (level, error) in errors.iter_mut().enumerate().skip(1) {
            let step = 1 << level;
            for y in first[1]..=last[1] {
                let (y0, y1, fy) = Self::around(y, first[1], last[1], step);
                for x in first[0]..=last[0] {
                    let (x0, x1, fx) = Self::around(x, first[0], last[0], step);
                    let top = self.height(x0, y0) * (1. - fx) + self.height(x1, y0) * fx;
                    let bottom = self.height(x0, y1) * (1. - fx) + self.height(x1, y1) * fx;
                    let stray = (self.height(x, y) - (top * (1. - fy) + bottom * fy)).abs();
                    if stray > *error {
                        *error = stray;
                    }
                }
            }
        }
        for level in 1..LEVELS {
            errors[level] = errors[level].max(errors[level - 1]);
        }
        errors
    }
    /// A tile's bounds and the error of each stride, once prepared.
    pub(crate) fn tile(&self, tile: usize) -> (Aabb, Option<[f32; LEVELS]>) {
        let (first, last) = self.span(tile);
        let [low, high] = self.ranges[tile];
        let at = |p: [usize; 2], z: f32| {
            self.origin
                + DVec3::new(
                    p[0] as f64 * self.spacing.x,
                    p[1] as f64 * self.spacing.y,
                    z.into(),
                )
        };
        let bounds = if low <= high {
            Aabb {
                min: at(first, low),
                max: at(last, high),
            }
        } else {
            Aabb::EMPTY
        };
        (bounds, self.errors.get().map(|errors| errors[tile]))
    }
    /// Whether the cell of stride `step` at grid point `x, y` has a hole.
    fn holed(&self, [x, y]: [usize; 2], [x1, y1]: [usize; 2]) -> bool {
        (y..=y1).any(|y| (x..=x1).any(|x| self.height(x, y).is_nan()))
    }
    fn cached(&self, key: (usize, usize, Part), build: impl FnOnce() -> Built) -> Built {
        let lock = || self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        {
            let mut cache = lock();
            cache.clock += 1;
            let clock = cache.clock;
            if let Some((built, used)) = cache.entries.get_mut(&key) {
                *used = clock;
                return built.clone();
            }
        }
        let built = build();
        let mut cache = lock();
        let clock = cache.clock;
        cache.entries.insert(key, (built.clone(), clock));
        if cache.entries.len() > CACHED {
            let mut ages: Vec<u64> = cache.entries.values().map(|(_, used)| *used).collect();
            ages.sort_unstable();
            let cut = ages[ages.len() - CACHED * 3 / 4];
            cache.entries.retain(|_, (_, used)| *used >= cut);
        }
        built
    }
    /// The mesh of a tile at stride `1 << level`, with skirts, its groups
    /// naming each triangle's cell as `column + row * (columns - 1)`.
    pub(crate) fn tile_mesh(&self, tile: usize, level: usize) -> Arc<Mesh> {
        match self.cached((tile, level, Part::Mesh), || {
            Built::Mesh(Arc::new(self.build(tile, level)))
        }) {
            Built::Mesh(mesh) => mesh,
            Built::Edges(_) => unreachable!("keyed by part"),
        }
    }
    /// The edges `mode` draws over a tile at stride `1 << level`.
    pub(crate) fn tile_edges(
        &self,
        tile: usize,
        level: usize,
        mode: Edges,
    ) -> Option<Arc<LineSet>> {
        let code = match mode {
            Edges::None => return None,
            Edges::Feature => 0,
            Edges::Boundary => 1,
            Edges::All => 2,
        };
        match self.cached((tile, level, Part::Edges(code)), || {
            Built::Edges(Arc::new(self.build_edges(tile, level, mode)))
        }) {
            Built::Edges(edges) => Some(edges),
            Built::Mesh(_) => unreachable!("keyed by part"),
        }
    }
    fn corner(&self, tile: usize) -> DVec3 {
        let (first, _) = self.span(tile);
        self.origin
            + DVec3::new(
                first[0] as f64 * self.spacing.x,
                first[1] as f64 * self.spacing.y,
                0.,
            )
    }
    /// The unit normal at grid point `x, y` from its neighbours.
    fn normal(&self, x: usize, y: usize) -> Vec3 {
        let own = self.height(x, y);
        let at = |x: usize, y: usize| {
            Some(self.height(x, y))
                .filter(|h| h.is_finite())
                .unwrap_or(own)
        };
        let (left, right) = (x.saturating_sub(1), (x + 1).min(self.columns - 1));
        let (down, up) = (y.saturating_sub(1), (y + 1).min(self.rows - 1));
        let dx =
            (at(right, y) - at(left, y)) / ((right - left).max(1) as f64 * self.spacing.x) as f32;
        let dy = (at(x, up) - at(x, down)) / ((up - down).max(1) as f64 * self.spacing.y) as f32;
        Vec3::new(-dx, -dy, 1.).normalize_or(Vec3::Z)
    }
    fn uv(&self, x: usize, y: usize) -> Vec2 {
        Vec2::new(
            x as f32 / (self.columns - 1) as f32,
            1. - y as f32 / (self.rows - 1) as f32,
        )
    }
    /// How far a tile's skirts hang: past the coarsest error of it and its
    /// neighbours, so no crack between strides shows.
    fn skirt(&self, tile: usize) -> f32 {
        let (tx, ty) = (
            (tile % self.tiles[0]) as isize,
            (tile / self.tiles[0]) as isize,
        );
        let [nx, ny] = self.tiles.map(|n| n as isize);
        let around = [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .map(|(dx, dy)| (tx + dx, ty + dy))
            .filter(|&(x, y)| (0..nx).contains(&x) && (0..ny).contains(&y))
            .map(|(x, y)| {
                // Before the errors are known, the height range bounds them.
                let tile = (x + y * nx) as usize;
                let [low, high] = self.ranges[tile];
                (self.errors.get()).map_or((high - low).max(0.), |errors| errors[tile][LEVELS - 1])
            })
            .fold(0., f32::max);
        let span = self.spacing.min_element() as f32;
        around * 2. + span * 0.05
    }
    fn build(&self, tile: usize, level: usize) -> Mesh {
        let (first, last) = self.span(tile);
        let xs = Self::stops(first[0], last[0], level);
        let ys = Self::stops(first[1], last[1], level);
        let corner = self.corner(tile);
        let place = |x: usize, y: usize, drop: f32| {
            let h = self.height(x, y);
            let z = if h.is_nan() { 0. } else { h } - drop;
            Vec3::new(
                ((x - first[0]) as f64 * self.spacing.x) as f32,
                ((y - first[1]) as f64 * self.spacing.y) as f32,
                z + (self.origin.z - corner.z) as f32,
            )
        };
        let (mut positions, mut normals, mut uvs) = (Vec::new(), Vec::new(), Vec::new());
        for &y in &ys {
            for &x in &xs {
                positions.push(place(x, y, 0.));
                normals.push(self.normal(x, y));
                uvs.push(self.uv(x, y));
            }
        }
        let width = xs.len();
        let vertex = |i: usize, j: usize| (i + j * width) as u32;
        let cell = |x: usize, y: usize| (x + y * (self.columns - 1)) as u64;
        let (mut triangles, mut groups) = (Vec::new(), Vec::new());
        let cells = (0..ys.len() - 1).flat_map(|j| (0..width - 1).map(move |i| (i, j)));
        let mut kept = vec![false; (width - 1) * (ys.len() - 1)];
        for (i, j) in cells {
            if self.holed([xs[i], ys[j]], [xs[i + 1], ys[j + 1]]) {
                continue;
            }
            kept[i + j * (width - 1)] = true;
            groups.push((triangles.len() as u32, cell(xs[i], ys[j])));
            let [a, b, c, d] = [
                vertex(i, j),
                vertex(i + 1, j),
                vertex(i, j + 1),
                vertex(i + 1, j + 1),
            ];
            triangles.extend([[a, b, d], [a, d, c]]);
        }
        // Skirts along each inner edge of the tile, under kept cells.
        let drop = self.skirt(tile);
        let sides = [
            (
                first[1] > 0,
                (0..width - 1)
                    .map(|i| ((i, 0), (i + 1, 0), (i, 0)))
                    .collect::<Vec<_>>(),
            ),
            (
                last[1] < self.rows - 1,
                (0..width - 1)
                    .map(|i| ((i, ys.len() - 1), (i + 1, ys.len() - 1), (i, ys.len() - 2)))
                    .collect(),
            ),
            (
                first[0] > 0,
                (0..ys.len() - 1)
                    .map(|j| ((0, j), (0, j + 1), (0, j)))
                    .collect(),
            ),
            (
                last[0] < self.columns - 1,
                (0..ys.len() - 1)
                    .map(|j| ((width - 1, j), (width - 1, j + 1), (width - 2, j)))
                    .collect(),
            ),
        ];
        for (inner, edges) in sides {
            if !inner {
                continue;
            }
            for ((ai, aj), (bi, bj), (ci, cj)) in edges {
                if !kept[ci + cj * (width - 1)] {
                    continue;
                }
                let base = positions.len() as u32;
                for (i, j) in [(ai, aj), (bi, bj)] {
                    for lowered in [0., drop] {
                        positions.push(place(xs[i], ys[j], lowered));
                        normals.push(self.normal(xs[i], ys[j]));
                        uvs.push(self.uv(xs[i], ys[j]));
                    }
                }
                groups.push((triangles.len() as u32, cell(xs[ci], ys[cj])));
                triangles.extend([[base, base + 1, base + 3], [base, base + 3, base + 2]]);
            }
        }
        Mesh::new(positions, triangles)
            .with_origin(corner)
            .with_normals(normals)
            .with_uvs(uvs)
            .with_groups(groups)
    }
    /// Cell sides at a stride: every side, those with a kept cell on one
    /// side only, or those and the sides where the cells' slopes part.
    fn build_edges(&self, tile: usize, level: usize, mode: Edges) -> LineSet {
        let (first, last) = self.span(tile);
        let step = 1 << level;
        let xs = Self::stops(first[0], last[0], level);
        let ys = Self::stops(first[1], last[1], level);
        let corner = self.corner(tile);
        let point = |x: usize, y: usize| {
            let h = self.height(x, y);
            Vec3::new(
                ((x as f64 - first[0] as f64) * self.spacing.x) as f32,
                ((y as f64 - first[1] as f64) * self.spacing.y) as f32,
                if h.is_nan() { 0. } else { h } + (self.origin.z - corner.z) as f32,
            )
        };
        // The kept cell of this stride starting at grid point `x, y`, by
        // its face normal.
        let face = |x: isize, y: isize| -> Option<Vec3> {
            if x < 0 || y < 0 {
                return None;
            }
            let (x, y) = (x as usize, y as usize);
            if x >= self.columns - 1 || y >= self.rows - 1 {
                return None;
            }
            let (x1, y1) = (
                (x + step).min(self.columns - 1),
                (y + step).min(self.rows - 1),
            );
            if self.holed([x, y], [x1, y1]) {
                return None;
            }
            let (a, b, c) = (point(x, y), point(x1, y), point(x, y1));
            Some((b - a).cross(c - a).normalize_or(Vec3::Z))
        };
        let shown = |one: Option<Vec3>, other: Option<Vec3>| match (one, other, mode) {
            (None, None, _) => false,
            (Some(_), Some(_), Edges::All) => true,
            (Some(a), Some(b), Edges::Feature) => a.dot(b) < FEATURE_ANGLE.cos(),
            (Some(_), Some(_), _) => false,
            _ => true,
        };
        let s = step as isize;
        let mut segments = Vec::new();
        for (j, &y) in ys.iter().enumerate() {
            for (i, &x) in xs.iter().enumerate() {
                let (xi, yi) = (x as isize, y as isize);
                if let Some(&x1) = xs.get(i + 1)
                    && shown(face(xi, yi), face(xi, yi - s))
                {
                    segments.push([point(x, y), point(x1, y)]);
                }
                if let Some(&y1) = ys.get(j + 1)
                    && shown(face(xi, yi), face(xi - s, yi))
                {
                    segments.push([point(x, y), point(x, y1)]);
                }
            }
        }
        LineSet::new(segments).with_origin(corner)
    }
    /// The grid cells, columns and rows, under the triangle a tile mesh at
    /// stride `1 << level` names by its group `cell`.
    fn covered(&self, cell: u64, level: usize) -> [Range<usize>; 2] {
        let cell = cell as usize;
        let (x, y) = (cell % (self.columns - 1), cell / (self.columns - 1));
        let step = 1 << level;
        [
            x..(x + step).min(self.columns - 1),
            y..(y + step).min(self.rows - 1),
        ]
    }
    /// The cells under that triangle, by index.
    pub(crate) fn cells(&self, cell: u64, level: usize) -> impl Iterator<Item = usize> + use<> {
        let [columns, rows] = self.covered(cell, level);
        let width = self.columns - 1;
        rows.flat_map(move |row| columns.clone().map(move |column| column + row * width))
    }
    /// Whether `selected` holds any cell under that triangle.
    pub(crate) fn holds(&self, selected: &Ranges, cell: u64, level: usize) -> bool {
        let [columns, rows] = self.covered(cell, level);
        let width = self.columns - 1;
        rows.into_iter()
            .any(|row| selected.overlaps(columns.start + row * width..columns.end + row * width))
    }
    /// The cell under world point `at`, before any exaggeration, and the
    /// height there between its corners.
    pub fn cell_at(&self, at: DVec3) -> Option<([usize; 2], DVec3)> {
        let grid = (at.truncate() - self.origin.truncate()) / self.spacing;
        let last = DVec2::new((self.columns - 1) as f64, (self.rows - 1) as f64);
        if grid.cmplt(DVec2::ZERO).any() || grid.cmpgt(last).any() {
            return None;
        }
        let cell = grid.floor().min(last - 1.);
        let [x, y] = [cell.x as usize, cell.y as usize];
        let f = (grid - cell).as_vec2();
        let top = self.height(x, y) * (1. - f.x) + self.height(x + 1, y) * f.x;
        let bottom = self.height(x, y + 1) * (1. - f.x) + self.height(x + 1, y + 1) * f.x;
        let z = top * (1. - f.y) + bottom * f.y;
        z.is_finite()
            .then(|| ([x, y], DVec3::new(at.x, at.y, self.origin.z + f64::from(z))))
    }
}

/// How a height grid is drawn.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct HeightStyle {
    pub color: ColorBy,
    pub shading: Shading,
    /// Heights times this, about world zero.
    pub exaggeration: f64,
    pub edges: Edges,
    pub edge_color: Rgb,
    /// In logical pixels.
    pub edge_width: f32,
}

impl Default for HeightStyle {
    fn default() -> Self {
        Self {
            color: ColorBy::Height {
                ramp: Ramp::Terrain,
                range: None,
            },
            shading: Shading::Smooth,
            exaggeration: 1.,
            edges: Edges::None,
            edge_color: [40, 40, 40],
            edge_width: 1.,
        }
    }
}

impl HeightStyle {
    pub fn new(color: ColorBy) -> Self {
        Self {
            color,
            ..Self::default()
        }
    }
    pub fn exaggeration(mut self, times: f64) -> Self {
        self.exaggeration = times;
        self
    }
    pub fn shading(mut self, shading: Shading) -> Self {
        self.shading = shading;
        self
    }
    pub fn edges(mut self, edges: Edges, color: Rgb, width: f32) -> Self {
        (self.edges, self.edge_color, self.edge_width) = (edges, color, width);
        self
    }
    /// The same drawing as a mesh style.
    pub(crate) fn mesh(&self) -> crate::scene::MeshStyle {
        crate::scene::MeshStyle::new(self.color.clone(), self.shading).edges(
            self.edges,
            self.edge_color,
            self.edge_width,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slope with a ripple, `side` points square, a hole near the middle.
    pub(crate) fn hills(side: usize) -> HeightGrid {
        let heights: Vec<f32> = (0..side * side)
            .map(|at| {
                let (x, y) = ((at % side) as f32, (at / side) as f32);
                if (x - 60.).abs() < 2. && (y - 70.).abs() < 2. {
                    f32::NAN
                } else {
                    x * 0.05 + (x * 0.2).sin() * (y * 0.15).cos() * 3.
                }
            })
            .collect();
        HeightGrid::new(
            DVec3::new(1000., 2000., 50.),
            DVec2::splat(0.5),
            [side, side],
            heights,
        )
    }

    #[test]
    fn tiles_coarsen_with_growing_error_and_keep_holes_and_skirts() {
        let grid = hills(300);
        assert_eq!(grid.tile_count(), 9);
        let (bounds, unknown) = grid.tile(0);
        assert!(unknown.is_none() && !grid.is_prepared());
        grid.clone().prepare();
        let (prepared, errors) = grid.tile(0);
        let errors = errors.expect("its clone prepared it");
        assert_eq!(bounds, prepared);
        assert!(
            errors[0] == 0. && errors.windows(2).all(|e| e[0] <= e[1]),
            "{errors:?}"
        );
        assert!(errors[LEVELS - 1] > 1., "{errors:?}");
        assert!(bounds.min.x == 1000. && bounds.max.x == 1000. + 64.);
        // Tile, level, triangles on its faces, its inner sides, first cell.
        for (tile, level, faces, sides, cell) in [
            (0, 0, 128 * 128 * 2 - 4 * 4 * 2, 2, 0),
            (4, 7, 2, 4, 128 + 128 * 299),
            (0, 7, 0, 0, 0),
        ] {
            let mesh = grid.tile_mesh(tile, level);
            let edge = 128 >> level;
            assert_eq!(
                mesh.len() - faces,
                sides * 2 * edge,
                "tile {tile} level {level}"
            );
            if faces > 0 {
                assert_eq!(mesh.group(0), Some(cell));
            }
        }
        let corner = grid.tile_mesh(8, 0);
        assert_eq!(
            corner.bounds().max.x,
            1000. + 299. * 0.5,
            "the last tile is partial"
        );
        let boundary = grid.tile_edges(0, 0, Edges::Boundary).expect("edges");
        assert_eq!(
            boundary.segments().len(),
            2 * 128 + 4 * 4,
            "the grid's rim and the hole's"
        );
        let all = grid.tile_edges(4, 7, Edges::All).expect("edges");
        assert_eq!(all.segments().len(), 4);
        let ([x, y], at) = grid
            .cell_at(DVec3::new(1010.25, 2001., 0.))
            .expect("on the grid");
        assert_eq!([x, y], [20, 2]);
        assert!((at.z - 50. - f64::from(grid.height(20, 2))).abs() < 0.2);
        assert!(
            grid.cell_at(DVec3::new(1030., 2035., 0.)).is_none(),
            "in the hole"
        );
    }
}
