//! Point clouds stored in spatial chunks of at most [`CHUNK_POINTS`], each
//! shuffled so that any prefix of it is an even subsample: the planner thins
//! a chunk by drawing fewer of its first points. Chunks sit behind `Arc`s, so
//! a coloured, re-placed or grown cloud shares the chunks it did not change
//! and nothing is uploaded twice.
use crate::scene::{Aabb, Rgb};
use glam::{DVec3, Vec3};
use std::sync::{Arc, OnceLock};

/// The most points in one chunk.
pub const CHUNK_POINTS: usize = 1 << 16;

/// Bounds of offsets, as `f32` corners.
fn extent(points: impl IntoIterator<Item = Vec3>) -> [Vec3; 2] {
    points
        .into_iter()
        .fold([Vec3::INFINITY, Vec3::NEG_INFINITY], |[low, high], p| {
            [low.min(p), high.max(p)]
        })
}

/// A deterministic shuffle: the same points always land in the same order.
fn shuffle<T>(items: &mut [T], seed: u64) {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    for at in (1..items.len()).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        items.swap(at, (state % (at as u64 + 1)) as usize);
    }
}

/// Splits caller indices in place along the longest axis at the median until
/// each part fits a chunk, and returns the parts' lengths in order.
fn split(positions: &[Vec3], indices: &mut [u32], parts: &mut Vec<usize>) {
    if indices.len() <= CHUNK_POINTS {
        parts.push(indices.len());
        return;
    }
    let [low, high] = extent(indices.iter().map(|&i| positions[i as usize]));
    let axis = (high - low).max_position();
    let middle = indices.len() / 2;
    indices.select_nth_unstable_by(middle, |&a, &b| {
        positions[a as usize][axis].total_cmp(&positions[b as usize][axis])
    });
    let (left, right) = indices.split_at_mut(middle);
    split(positions, left, parts);
    split(positions, right, parts);
}

/// Up to [`CHUNK_POINTS`] points with their colours and values, as offsets
/// from an origin.
#[derive(Clone, Debug)]
pub struct PointChunk {
    origin: DVec3,
    positions: Arc<[Vec3]>,
    colors: Option<Arc<[Rgb]>>,
    fields: Vec<(Arc<str>, Arc<[f32]>)>,
    vectors: Option<Arc<[Vec3]>>,
    /// The caller's index of each point, less `base`; `None` when they run
    /// on in order.
    indices: Option<Arc<[u32]>>,
    base: usize,
    extent: [Vec3; 2],
}

impl PointChunk {
    /// A chunk of offsets from `origin`, taken as they are: shuffle them
    /// first if the planner is to thin it evenly.
    ///
    /// # Panics
    /// When there are more than [`CHUNK_POINTS`].
    pub fn new(origin: DVec3, positions: impl Into<Arc<[Vec3]>>) -> Self {
        let positions = positions.into();
        assert!(
            positions.len() <= CHUNK_POINTS,
            "a chunk holds 65,536 points or fewer"
        );
        Self {
            origin,
            extent: extent(positions.iter().copied()),
            positions,
            colors: None,
            fields: Vec::new(),
            vectors: None,
            indices: None,
            base: 0,
        }
    }
    /// # Panics
    /// When there is not one colour per point.
    pub fn with_colors(mut self, colors: impl Into<Arc<[Rgb]>>) -> Self {
        let colors = colors.into();
        assert_eq!(colors.len(), self.len(), "one colour per point");
        self.colors = Some(colors);
        self
    }
    /// # Panics
    /// When there is not one value per point.
    pub fn with_scalar(mut self, name: &str, values: impl Into<Arc<[f32]>>) -> Self {
        let values = values.into();
        assert_eq!(values.len(), self.len(), "one value per point");
        self.fields.push((name.into(), values));
        self
    }
    pub fn origin(&self) -> DVec3 {
        self.origin
    }
    /// Offsets from the origin, in drawing order.
    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }
    pub fn colors(&self) -> Option<&[Rgb]> {
        self.colors.as_deref()
    }
    /// The values of the cloud's attribute `index`, in drawing order.
    pub fn values(&self, index: usize) -> Option<&[f32]> {
        self.fields.get(index).map(|(_, values)| &**values)
    }
    /// A glyph set's vectors, in drawing order.
    pub fn vectors(&self) -> Option<&[Vec3]> {
        self.vectors.as_deref()
    }
    /// The caller's index of the point at `slot` in drawing order.
    pub fn index(&self, slot: usize) -> usize {
        self.base + self.indices.as_ref().map_or(slot, |i| i[slot] as usize)
    }
    /// The caller's indices it holds, in some order.
    pub(crate) fn span(&self) -> std::ops::Range<usize> {
        self.base..self.base + self.len()
    }
    pub fn bounds(&self) -> Aabb {
        let [low, high] = self.extent;
        if low.cmpgt(high).any() {
            return Aabb::EMPTY;
        }
        Aabb {
            min: self.origin + low.as_dvec3(),
            max: self.origin + high.as_dvec3(),
        }
    }
    pub fn len(&self) -> usize {
        self.positions.len()
    }
    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }
    pub(crate) fn shared_positions(&self) -> &Arc<[Vec3]> {
        &self.positions
    }
    pub(crate) fn shared_colors(&self) -> Option<&Arc<[Rgb]>> {
        self.colors.as_ref()
    }
    pub(crate) fn shared_vectors(&self) -> Option<&Arc<[Vec3]>> {
        self.vectors.as_ref()
    }
    pub(crate) fn shared_values(&self, index: usize) -> Option<&Arc<[f32]>> {
        self.fields.get(index).map(|(_, values)| values)
    }
    fn gather<T: Copy>(&self, all: &[T]) -> Arc<[T]> {
        (0..self.len()).map(|slot| all[self.index(slot)]).collect()
    }
}

/// Points in chunks, with optional colours and named values per point.
/// Indices in and out are always the caller's, however the points are
/// stored.
#[derive(Clone, Debug)]
pub struct PointCloud {
    origin: DVec3,
    chunks: Vec<Arc<PointChunk>>,
    /// Each attribute's name and the range of its finite values.
    fields: Vec<(Arc<str>, [f32; 2])>,
    len: usize,
    /// Chunk and slot of each caller index, made on first use.
    lookup: OnceLock<Arc<[(u32, u32)]>>,
}

impl PointCloud {
    /// Points at these offsets from the world origin, split into chunks and
    /// shuffled; move them with [`Self::with_origin`].
    pub fn new(positions: impl Into<Arc<[Vec3]>>) -> Self {
        let positions: Arc<[Vec3]> = positions.into();
        let mut indices: Vec<u32> = (0..positions.len() as u32).collect();
        let mut parts = Vec::new();
        split(&positions, &mut indices, &mut parts);
        let mut start = 0;
        let chunks = parts
            .into_iter()
            .enumerate()
            .map(|(number, length)| {
                let mine = &mut indices[start..start + length];
                start += length;
                shuffle(mine, number as u64);
                let points: Arc<[Vec3]> = mine.iter().map(|&i| positions[i as usize]).collect();
                Arc::new(PointChunk {
                    indices: Some(mine.iter().copied().collect()),
                    ..PointChunk::new(DVec3::ZERO, points)
                })
            })
            .collect();
        Self::assembled(DVec3::ZERO, chunks)
    }
    /// Points in world coordinates, stored as offsets from their centre.
    pub fn from_world(points: &[DVec3]) -> Self {
        let (origin, offsets) = crate::scene::offsets(points);
        Self::new(offsets).with_origin(origin)
    }
    /// Chunks made by the caller, kept as they are, numbered in order.
    ///
    /// # Panics
    /// When the chunks do not all have colours, or the same attributes, as
    /// the first.
    pub fn from_chunks(chunks: impl IntoIterator<Item = PointChunk>) -> Self {
        let mut base = 0;
        let chunks: Vec<Arc<PointChunk>> = chunks
            .into_iter()
            .map(|mut chunk| {
                chunk.base = base;
                base += chunk.len();
                Arc::new(chunk)
            })
            .collect();
        let origin = chunks.first().map_or(DVec3::ZERO, |chunk| chunk.origin);
        Self::assembled(origin, chunks)
    }
    fn assembled(origin: DVec3, chunks: Vec<Arc<PointChunk>>) -> Self {
        let first = chunks.first();
        let names: Vec<Arc<str>> = first.map_or_else(Vec::new, |chunk| {
            chunk.fields.iter().map(|(name, _)| name.clone()).collect()
        });
        let colored = first.is_some_and(|chunk| chunk.colors.is_some());
        for chunk in &chunks {
            let same = chunk.fields.iter().map(|(name, _)| name).eq(names.iter());
            assert!(same, "every chunk has the same attributes");
            assert_eq!(
                chunk.colors.is_some(),
                colored,
                "all chunks or none have colours"
            );
        }
        let fields = names
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let values = chunks.iter().flat_map(|c| c.fields[index].1.iter());
                let range = values
                    .filter(|v| v.is_finite())
                    .fold([f32::INFINITY, f32::NEG_INFINITY], |[low, high], v| {
                        [low.min(*v), high.max(*v)]
                    });
                (name, range)
            })
            .collect();
        Self {
            origin,
            len: chunks.iter().map(|chunk| chunk.len()).sum(),
            chunks,
            fields,
            lookup: OnceLock::new(),
        }
    }
    /// Moves every chunk so that offsets are from `origin`.
    pub fn with_origin(mut self, origin: DVec3) -> Self {
        let shift = origin - self.origin;
        for chunk in &mut self.chunks {
            let mut moved = PointChunk::clone(chunk);
            moved.origin += shift;
            *chunk = Arc::new(moved);
        }
        self.origin = origin;
        self
    }
    /// # Panics
    /// When there is not one colour per point.
    pub fn with_colors(mut self, colors: impl Into<Arc<[Rgb]>>) -> Self {
        let colors = colors.into();
        assert_eq!(colors.len(), self.len, "one colour per point");
        for chunk in &mut self.chunks {
            let mut painted = PointChunk::clone(chunk);
            painted.colors = Some(chunk.gather(&colors));
            *chunk = Arc::new(painted);
        }
        self
    }
    /// # Panics
    /// When there is not one value per point.
    pub fn with_scalar(mut self, name: &str, values: impl Into<Arc<[f32]>>) -> Self {
        let values: Arc<[f32]> = values.into();
        assert_eq!(values.len(), self.len, "one value per point");
        let range = crate::scene::Attribute::new(name, values.clone()).range;
        for chunk in &mut self.chunks {
            let mut valued = PointChunk::clone(chunk);
            valued.fields.push((name.into(), chunk.gather(&values)));
            *chunk = Arc::new(valued);
        }
        self.fields.push((name.into(), range));
        self
    }
    /// A vector per point, for glyphs.
    pub(crate) fn with_vectors(mut self, vectors: &[Vec3]) -> Self {
        assert_eq!(vectors.len(), self.len, "one vector per glyph");
        for chunk in &mut self.chunks {
            let mut turned = PointChunk::clone(chunk);
            turned.vectors = Some(chunk.gather(vectors));
            *chunk = Arc::new(turned);
        }
        self
    }
    /// This cloud with `more` after it, sharing every chunk of both; the
    /// points of `more` are numbered from this cloud's length.
    ///
    /// # Panics
    /// When `more` has other attributes, or colours where this has none.
    pub fn append(&self, more: &PointCloud) -> PointCloud {
        let shifted = more.chunks.iter().map(|chunk| {
            let mut moved = PointChunk::clone(chunk);
            moved.base += self.len;
            Arc::new(moved)
        });
        let chunks = self.chunks.iter().cloned().chain(shifted).collect();
        let mut grown = Self::assembled(self.origin, chunks);
        if self.chunks.is_empty() {
            grown.origin = more.origin;
        }
        grown
    }
    pub fn origin(&self) -> DVec3 {
        self.origin
    }
    pub fn chunks(&self) -> &[Arc<PointChunk>] {
        &self.chunks
    }
    /// Chunk and slot of the caller's point `index`.
    pub(crate) fn locate(&self, index: usize) -> Option<(usize, usize)> {
        let lookup = self.lookup.get_or_init(|| {
            let mut lookup = vec![(u32::MAX, 0); self.len];
            for (number, chunk) in self.chunks.iter().enumerate() {
                for slot in 0..chunk.len() {
                    lookup[chunk.index(slot)] = (number as u32, slot as u32);
                }
            }
            lookup.into()
        });
        let (chunk, slot) = *lookup.get(index)?;
        (chunk != u32::MAX).then_some((chunk as usize, slot as usize))
    }
    /// Point `index` in world coordinates.
    pub fn position(&self, index: usize) -> Option<DVec3> {
        let (chunk, slot) = self.locate(index)?;
        let chunk = &self.chunks[chunk];
        Some(chunk.origin + chunk.positions[slot].as_dvec3())
    }
    /// The colour of point `index`, if the cloud has colours.
    pub fn color(&self, index: usize) -> Option<Rgb> {
        let (chunk, slot) = self.locate(index)?;
        Some(self.chunks[chunk].colors()?[slot])
    }
    /// Attribute names in the order chunks hold their values.
    pub fn attribute_names(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().map(|(name, _)| &**name)
    }
    /// The position of attribute `name` among [`Self::attribute_names`].
    pub fn attribute_index(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|(field, _)| &**field == name)
    }
    /// The range of attribute `name`'s finite values.
    pub fn attribute_range(&self, name: &str) -> Option<[f32; 2]> {
        Some(self.fields[self.attribute_index(name)?].1)
    }
    pub fn has_colors(&self) -> bool {
        self.chunks
            .first()
            .is_some_and(|chunk| chunk.colors.is_some())
    }
    pub fn bounds(&self) -> Aabb {
        self.chunks
            .iter()
            .fold(Aabb::EMPTY, |bounds, chunk| bounds.union(chunk.bounds()))
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(count: usize) -> Vec<Vec3> {
        (0..count)
            .map(|i| Vec3::new(i as f32, (i % 7) as f32, 0.))
            .collect()
    }

    #[test]
    fn clouds_split_into_shuffled_chunks_that_keep_the_callers_indices() {
        for count in [0, 5, CHUNK_POINTS, CHUNK_POINTS + 1, 200_000] {
            let values: Vec<f32> = (0..count).map(|i| i as f32).collect();
            let cloud = PointCloud::new(line(count))
                .with_origin(DVec3::new(1e6, 0., 0.))
                .with_scalar("index", values);
            let chunks = cloud.chunks();
            assert_eq!(chunks.len(), count.div_ceil(CHUNK_POINTS).max(1), "{count}");
            assert!(chunks.iter().all(|chunk| chunk.len() <= CHUNK_POINTS));
            let mut seen = vec![false; count];
            for chunk in chunks {
                for slot in 0..chunk.len() {
                    let index = chunk.index(slot);
                    assert!(!std::mem::replace(&mut seen[index], true));
                    assert_eq!(chunk.values(0).unwrap()[slot], index as f32);
                    let world = chunk.origin() + chunk.positions()[slot].as_dvec3();
                    assert_eq!(cloud.position(index), Some(world));
                }
            }
            assert!(seen.into_iter().all(|seen| seen), "{count}");
            assert!(cloud.attribute_range("index").is_some());
        }
        let shuffled = PointCloud::new(line(100));
        let order: Vec<usize> = (0..100)
            .map(|slot| shuffled.chunks()[0].index(slot))
            .collect();
        assert_ne!(order, (0..100).collect::<Vec<_>>(), "stored shuffled");
        let again = PointCloud::new(line(100));
        assert!((0..100).all(|slot| again.chunks()[0].index(slot) == order[slot]));
    }

    #[test]
    fn appending_and_chunks_of_the_callers_share_their_data() {
        let a = PointCloud::new(line(10)).with_colors(vec![[1, 2, 3]; 10]);
        let b = PointCloud::from_chunks([
            PointChunk::new(DVec3::X * 100., line(4)).with_colors(vec![[9, 9, 9]; 4]),
            PointChunk::new(DVec3::X * 200., line(3)).with_colors(vec![[8, 8, 8]; 3]),
        ]);
        assert_eq!(b.chunks()[1].index(2), 6);
        let grown = a.append(&b);
        assert_eq!(grown.len(), 17);
        assert!(Arc::ptr_eq(&grown.chunks()[0], &a.chunks()[0]));
        assert!(Arc::ptr_eq(
            grown.chunks()[2].shared_positions(),
            b.chunks()[1].shared_positions()
        ));
        assert_eq!(grown.position(16), Some(DVec3::new(202., 2., 0.)));
        assert_eq!(grown.color(12), Some([9, 9, 9]));
        assert_eq!(grown.color(3), Some([1, 2, 3]));
    }
}
