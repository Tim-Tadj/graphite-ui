use crate::geom::WorldRect;
use glam::{DAffine2, DMat2, DVec2, IVec2};
use graphite_ui_view::{CacheKey, View2d};
use std::collections::{HashMap, VecDeque};

/// The square tiles of one scale and rotation: whole device pixels in
/// screen-aligned space, anchored at the world origin so a pan reuses them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TileGrid {
    /// Device pixels per side.
    pub size: u32,
    pub scale: f64,
    pub rotation: f64,
    pub y_up: bool,
    /// The y axis's scale relative to x.
    pub aspect: f64,
    /// Device pixels per logical pixel.
    pub pixel: f64,
}

impl TileGrid {
    pub fn for_view(view: &View2d, size: u32, pixel: f64) -> Self {
        Self {
            size,
            scale: view.scale,
            rotation: view.rotation,
            y_up: view.y_up,
            aspect: view.aspect,
            pixel,
        }
    }
    /// Whether `other` is this grid at another scale: its tiles can stand
    /// in for this one's, stretched.
    pub fn rescaled(&self, other: &Self) -> bool {
        let same = Self {
            scale: self.scale,
            ..*other
        };
        same == *self && other.scale != self.scale
    }
    /// The view's rotation as seen on screen, y down.
    pub fn turn(&self) -> f64 {
        if self.y_up {
            -self.rotation
        } else {
            self.rotation
        }
    }
    /// World to device pixels about the world origin.
    pub fn linear(&self) -> DMat2 {
        let flip = if self.y_up { -1. } else { 1. };
        let k = self.scale * self.pixel;
        DMat2::from_diagonal(DVec2::new(1., flip))
            * DMat2::from_angle(self.rotation)
            * DMat2::from_diagonal(DVec2::new(k, k * self.aspect))
    }
    pub fn device(&self, world: DVec2) -> DVec2 {
        self.linear() * world
    }
    /// World to the pixels of tile `at`.
    pub fn tile_transform(&self, at: IVec2) -> DAffine2 {
        let origin = at.as_dvec2() * f64::from(self.size);
        DAffine2::from_mat2_translation(self.linear(), -origin)
    }
    /// The world area a tile covers.
    pub fn tile_bounds(&self, at: IVec2) -> WorldRect {
        let inverse = self.linear().inverse();
        let side = f64::from(self.size);
        let origin = at.as_dvec2() * side;
        let corners = [
            DVec2::ZERO,
            DVec2::new(side, 0.),
            DVec2::splat(side),
            DVec2::new(0., side),
        ];
        WorldRect::from_points(corners.map(|c| inverse * (origin + c)))
    }
    /// The tiles under a device-space rectangle, by column and row.
    pub fn cover(&self, device: WorldRect) -> (IVec2, IVec2) {
        let side = f64::from(self.size);
        let low = (device.min / side).floor();
        let high = ((device.max / side).ceil() - 1.).max(low);
        (low.as_ivec2(), high.as_ivec2())
    }
    /// Device pixels from this grid's space to the screen of `view`, as a
    /// stretch and a whole-pixel offset; the offset is snapped so that a
    /// pan never resamples a tile.
    pub fn placement(&self, view: &View2d, frame: DVec2) -> (f64, DVec2) {
        let stretch = view.scale / self.scale;
        let center = self.device(view.center) * stretch;
        let offset = (frame * self.pixel / 2. - center).round();
        (stretch, offset)
    }
    /// World to the canvas's logical pixels, for a `placement`.
    pub fn screen_transform(&self, stretch: f64, offset: DVec2) -> DAffine2 {
        DAffine2::from_mat2_translation(self.linear() * (stretch / self.pixel), offset / self.pixel)
    }
}

/// A tile of a tile set at one scale and rotation, at the revision of the
/// newest change that touched it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub(crate) set: u32,
    pub(crate) scale: u64,
    pub(crate) rotation: u64,
    pub(crate) aspect: u64,
    pub(crate) pixel: u64,
    pub(crate) at: IVec2,
    pub(crate) revision: u64,
}

impl CacheKey for TileKey {}

impl TileKey {
    pub(crate) fn new(set: u32, grid: &TileGrid, at: IVec2, revision: u64) -> Self {
        Self {
            set,
            scale: grid.scale.to_bits(),
            rotation: grid.rotation.to_bits(),
            aspect: grid.aspect.to_bits(),
            pixel: grid.pixel.to_bits(),
            at,
            revision,
        }
    }
    /// Whether it is a tile of `grid`.
    pub(crate) fn on(&self, grid: &TileGrid) -> bool {
        let other = Self::new(self.set, grid, self.at, self.revision);
        self.place() == other.place()
    }
    /// The key without its revision: where on the grid it is.
    pub(crate) fn place(&self) -> (u32, [u64; 4], IVec2) {
        (
            self.set,
            [self.scale, self.rotation, self.aspect, self.pixel],
            self.at,
        )
    }
}

/// Changes to rastered content as world rectangles, so that a tile is
/// redrawn only when one touches it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Revisions {
    base: u64,
    latest: u64,
    log: VecDeque<(u64, WorldRect)>,
    sets: HashMap<u32, u64>,
}

impl Revisions {
    const KEPT: usize = 256;

    /// Everything changed.
    pub fn all(&mut self) {
        self.latest += 1;
        self.base = self.latest;
        self.log.clear();
    }
    pub fn region(&mut self, rect: WorldRect) {
        if rect.is_empty() {
            return;
        }
        if self.log.len() >= Self::KEPT {
            return self.all();
        }
        self.latest += 1;
        self.log.push_back((self.latest, rect));
    }
    /// Everything in one tile set changed.
    pub fn set(&mut self, set: u32) {
        self.latest += 1;
        self.sets.insert(set, self.latest);
    }
    /// The newest change.
    pub fn latest(&self) -> u64 {
        self.latest
    }
    /// The revision a tile of `set` covering `bounds` must be drawn at.
    pub fn of(&self, set: u32, bounds: &WorldRect) -> u64 {
        let changed = self
            .log
            .iter()
            .rev()
            .find(|(_, rect)| rect.intersects(bounds))
            .map_or(self.base, |(revision, _)| *revision);
        changed.max(self.sets.get(&set).copied().unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(rotation: f64, y_up: bool, aspect: f64) -> TileGrid {
        TileGrid {
            size: 256,
            scale: 2.,
            rotation,
            y_up,
            aspect,
            pixel: 1.5,
        }
    }

    #[test]
    fn tiles_map_world_to_screen_like_the_view() {
        let frame = DVec2::new(800., 600.);
        for (rotation, y_up, aspect) in [
            (0., false, 1.),
            (0., true, 1.),
            (0.6, false, 1.),
            (-2.1, true, 1.),
            (0.6, true, 0.1),
        ] {
            let view = View2d {
                center: DVec2::new(1e9 + 0.25, -3e8),
                scale: 2.,
                rotation,
                y_up,
                aspect,
            };
            let grid = grid(rotation, y_up, aspect);
            let (stretch, offset) = grid.placement(&view, frame);
            for world in [view.center, view.center + DVec2::new(17.3, -40.1)] {
                let device = grid.device(world) * stretch + offset;
                let screen = view.to_screen(world, frame) * grid.pixel;
                assert!(
                    device.distance(screen) <= 0.75,
                    "{rotation} {y_up}: {device} vs {screen}"
                );
                let at = (grid.device(world) / f64::from(grid.size))
                    .floor()
                    .as_ivec2();
                assert!(
                    grid.tile_bounds(at).inflate(1e-6).contains(world),
                    "{world} in its tile"
                );
                let local = grid.tile_transform(at).transform_point2(world);
                assert!(
                    local.cmpge(DVec2::splat(-1e-6)).all() && local.cmple(DVec2::splat(256.)).all()
                );
            }
        }
        let half = grid(0., false, 1.).placement(
            &View2d {
                scale: 4.,
                ..Default::default()
            },
            frame,
        );
        assert_eq!(half.0, 2., "a zoom stretches the tiles of the old scale");
    }

    #[test]
    fn a_change_redraws_only_the_tiles_it_touches() {
        let tile = |x: f64| WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 10., 10.));
        let mut revisions = Revisions::default();
        revisions.region(tile(0.).inflate(-2.));
        revisions.region(tile(20.).inflate(-2.));
        revisions.region(WorldRect::EMPTY);
        // (tile, revision drawn at)
        for (x, expected) in [(0., 1), (10., 0), (20., 2), (30., 0)] {
            assert_eq!(revisions.of(0, &tile(x)), expected, "tile at {x}");
        }
        revisions.set(7);
        assert_eq!(
            [0, 7].map(|set| revisions.of(set, &tile(30.))),
            [0, 3],
            "one set is redrawn"
        );
        revisions.all();
        assert_eq!(revisions.of(0, &tile(30.)), 4, "everything is redrawn");
        for i in 0..Revisions::KEPT + 1 {
            revisions.region(tile(1000. + i as f64));
        }
        assert_eq!(
            revisions.of(0, &tile(30.)),
            revisions.latest,
            "an overflowing log redraws all"
        );
    }
}
