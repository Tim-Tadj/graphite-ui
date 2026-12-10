//! Images that colour surfaces: RGBA, or one channel mapped through a ramp.
//! Each texture builds one mip pyramid, which the CPU samples and the GPU
//! uploads unchanged, so both filter the same texels with the same
//! arithmetic: bilinear within a level and linear between levels.
use crate::scene::{Ramp, Rgb};
use glam::{DVec2, DVec3, DVec4, Vec2, Vec3, Vec4};
use std::sync::{Arc, OnceLock};

/// The most textures a surface item blends: its own slots and drapes.
pub const MAX_SLOTS: usize = 4;

/// A texture's texels, row by row from the top left.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum TextureData {
    Rgba(Arc<[[u8; 4]]>),
    /// One channel, mapped through a slot's ramp.
    Gray(Arc<[u8]>),
    /// One channel, mapped through a slot's ramp; NaN is transparent.
    Float(Arc<[f32]>),
}

/// The levels of a pyramid, finest first.
#[derive(Debug)]
pub(crate) enum Levels {
    Rgba(Vec<Arc<[[u8; 4]]>>),
    Float(Vec<Arc<[f32]>>),
}

#[derive(Debug)]
pub(crate) struct Pyramid {
    pub(crate) sizes: Vec<[u32; 2]>,
    pub(crate) levels: Levels,
}

/// An immutable image, shared behind `Arc` by every surface showing it.
#[derive(Debug)]
pub struct Texture {
    width: u32,
    height: u32,
    data: TextureData,
    pyramid: OnceLock<Pyramid>,
}

impl PartialEq for Texture {
    fn eq(&self, other: &Self) -> bool {
        let same = match (&self.data, &other.data) {
            (TextureData::Rgba(a), TextureData::Rgba(b)) => Arc::ptr_eq(a, b),
            (TextureData::Gray(a), TextureData::Gray(b)) => Arc::ptr_eq(a, b),
            (TextureData::Float(a), TextureData::Float(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        same && (self.width, self.height) == (other.width, other.height)
    }
}

impl Texture {
    fn new(width: u32, height: u32, data: TextureData, len: usize) -> Self {
        assert!(width > 0 && height > 0, "a texture has texels");
        assert_eq!(len, (width * height) as usize, "one texel per pixel");
        Self {
            width,
            height,
            data,
            pyramid: OnceLock::new(),
        }
    }
    /// # Panics
    /// When there is not one texel per pixel.
    pub fn rgba(width: u32, height: u32, texels: impl Into<Arc<[[u8; 4]]>>) -> Self {
        let texels = texels.into();
        let len = texels.len();
        Self::new(width, height, TextureData::Rgba(texels), len)
    }
    /// # Panics
    /// When there is not one value per pixel.
    pub fn gray(width: u32, height: u32, values: impl Into<Arc<[u8]>>) -> Self {
        let values = values.into();
        let len = values.len();
        Self::new(width, height, TextureData::Gray(values), len)
    }
    /// # Panics
    /// When there is not one value per pixel.
    pub fn float(width: u32, height: u32, values: impl Into<Arc<[f32]>>) -> Self {
        let values = values.into();
        let len = values.len();
        Self::new(width, height, TextureData::Float(values), len)
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn data(&self) -> &TextureData {
        &self.data
    }
    /// The range of a one-channel texture's finite values.
    pub fn range(&self) -> Option<[f32; 2]> {
        let fold = |[low, high]: [f32; 2], v: f32| [low.min(v), high.max(v)];
        let start = [f32::INFINITY, f32::NEG_INFINITY];
        let range = match &self.data {
            TextureData::Rgba(_) => return None,
            TextureData::Gray(values) => values.iter().map(|v| f32::from(*v)).fold(start, fold),
            TextureData::Float(values) => values
                .iter()
                .copied()
                .filter(|v| v.is_finite())
                .fold(start, fold),
        };
        (range[0] <= range[1]).then_some(range)
    }
    /// What its pyramid weighs, as caches count it.
    pub fn bytes(&self) -> usize {
        let pyramid = self.pyramid();
        let texels: usize = pyramid.sizes.iter().map(|[w, h]| (w * h) as usize).sum();
        texels * 4
    }
    pub(crate) fn pyramid(&self) -> &Pyramid {
        self.pyramid.get_or_init(|| self.build())
    }
    /// Halves each level, flooring odd sides as GPUs size mips, by the mean
    /// of each 2 by 2 block: rounded for bytes, of finite values for floats.
    fn build(&self) -> Pyramid {
        let mut sizes = vec![[self.width, self.height]];
        while sizes.last().is_some_and(|&[w, h]| w > 1 || h > 1) {
            let [w, h] = sizes[sizes.len() - 1];
            sizes.push([(w >> 1).max(1), (h >> 1).max(1)]);
        }
        fn halve<T: Copy>(
            levels: &mut Vec<Arc<[T]>>,
            sizes: &[[u32; 2]],
            mean: impl Fn([T; 4]) -> T,
        ) {
            for k in 1..sizes.len() {
                let ([pw, ph], [w, h]) = (sizes[k - 1], sizes[k]);
                let parent = &levels[k - 1];
                let at = |x: u32, y: u32| parent[(x.min(pw - 1) + y.min(ph - 1) * pw) as usize];
                let level: Arc<[T]> = (0..w * h)
                    .map(|i| {
                        let (x, y) = (i % w * 2, i / w * 2);
                        mean([at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)])
                    })
                    .collect();
                levels.push(level);
            }
        }
        let levels = match &self.data {
            TextureData::Rgba(texels) => {
                let mut levels = vec![texels.clone()];
                halve(&mut levels, &sizes, |four| {
                    std::array::from_fn(|c| {
                        let sum: u32 = four.iter().map(|t| u32::from(t[c])).sum();
                        ((sum + 2) / 4) as u8
                    })
                });
                Levels::Rgba(levels)
            }
            TextureData::Gray(_) | TextureData::Float(_) => {
                let first: Arc<[f32]> = match &self.data {
                    TextureData::Gray(values) => values.iter().map(|v| f32::from(*v)).collect(),
                    TextureData::Float(values) => values.clone(),
                    TextureData::Rgba(_) => unreachable!(),
                };
                let mut levels = vec![first];
                halve(&mut levels, &sizes, |four| {
                    let finite = four.iter().filter(|v| v.is_finite());
                    let (sum, count) = finite.fold((0., 0.), |(s, n), v| (s + v, n + 1.));
                    if count > 0. { sum / count } else { f32::NAN }
                });
                Levels::Float(levels)
            }
        };
        Pyramid { sizes, levels }
    }
}

impl Pyramid {
    /// The bilinear texel at `uv` on level `k`: channels in 0 to 255, or
    /// the value in `x`; repeated past the edges when `wrap`, else clamped.
    fn bilinear(&self, k: usize, uv: Vec2, wrap: bool) -> Vec4 {
        let [w, h] = self.sizes[k].map(|side| side as i32);
        let at = uv * Vec2::new(w as f32, h as f32) - 0.5;
        let base = at.floor();
        let f = at - base;
        let place = |v: i32, side: i32| {
            if wrap {
                v.rem_euclid(side)
            } else {
                v.clamp(0, side - 1)
            }
        };
        let texel = |dx: i32, dy: i32| {
            let (x, y) = (place(base.x as i32 + dx, w), place(base.y as i32 + dy, h));
            let i = (x + y * w) as usize;
            match &self.levels {
                Levels::Rgba(levels) => Vec4::from(levels[k][i].map(f32::from)),
                Levels::Float(levels) => Vec4::new(levels[k][i], 0., 0., 255.),
            }
        };
        let top = texel(0, 0).lerp(texel(1, 0), f.x);
        let bottom = texel(0, 1).lerp(texel(1, 1), f.x);
        top.lerp(bottom, f.y)
    }

    /// The trilinear texel at `uv`, its level chosen from how far `uv`
    /// moves per frame pixel along each axis.
    pub(crate) fn sample(&self, uv: Vec2, across: [Vec2; 2], wrap: bool) -> Vec4 {
        let [w, h] = self.sizes[0].map(|side| side as f32);
        let size = Vec2::new(w, h);
        let rho = (across[0] * size).length().max((across[1] * size).length());
        let last = (self.sizes.len() - 1) as f32;
        let lod = if rho > 1. { rho.log2().min(last) } else { 0. };
        let low = lod.floor();
        let near = self.bilinear(low as usize, uv, wrap);
        let f = lod - low;
        if f > 0. {
            near.lerp(self.bilinear(low as usize + 1, uv, wrap), f)
        } else {
            near
        }
    }
}

/// A texture on a surface: its UVs scaled and offset, its opacity, and for
/// one channel, the ramp and range its values map through.
#[derive(Clone, Debug)]
pub struct TextureSlot {
    pub texture: Arc<Texture>,
    pub scale: Vec2,
    pub offset: Vec2,
    pub opacity: f32,
    pub ramp: Ramp,
    /// `None` spans the texture's own values.
    pub range: Option<[f64; 2]>,
}

impl PartialEq for TextureSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.texture, &other.texture)
            && (self.scale, self.offset, self.opacity) == (other.scale, other.offset, other.opacity)
            && (&self.ramp, self.range) == (&other.ramp, other.range)
    }
}

impl TextureSlot {
    pub fn new(texture: impl Into<Arc<Texture>>) -> Self {
        Self {
            texture: texture.into(),
            scale: Vec2::ONE,
            offset: Vec2::ZERO,
            opacity: 1.,
            ramp: Ramp::Gray,
            range: None,
        }
    }
    /// UVs times `scale` plus `offset`: a scale above one repeats it.
    pub fn place(mut self, scale: Vec2, offset: Vec2) -> Self {
        (self.scale, self.offset) = (scale, offset);
        self
    }
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity.clamp(0., 1.);
        self
    }
    pub fn ramp(mut self, ramp: Ramp, range: Option<[f64; 2]>) -> Self {
        (self.ramp, self.range) = (ramp, range);
        self
    }
}

/// A texture projected onto chosen surface layers along world axes, such
/// as a map image over terrain: `u` and `v` are `axis·p + w` of each world
/// point `p`, so non-planar surfaces that need their own mapping carry UVs
/// instead. Outside `0..=1` it leaves the surface as it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Drape {
    pub slot: TextureSlot,
    pub u: DVec4,
    pub v: DVec4,
    pub layers: Arc<[crate::scene::LayerId]>,
}

impl Drape {
    pub fn new(
        slot: TextureSlot,
        u: DVec4,
        v: DVec4,
        layers: impl Into<Arc<[crate::scene::LayerId]>>,
    ) -> Self {
        Self {
            slot,
            u,
            v,
            layers: layers.into(),
        }
    }
    /// The image over the world rectangle from `min` to `max` in X and Y,
    /// its top row along `max.y`, as map tiles are.
    pub fn over(
        slot: TextureSlot,
        min: DVec2,
        max: DVec2,
        layers: impl Into<Arc<[crate::scene::LayerId]>>,
    ) -> Self {
        let span = (max - min).max(DVec2::splat(f64::MIN_POSITIVE));
        let u = DVec4::new(1. / span.x, 0., 0., -min.x / span.x);
        let v = DVec4::new(0., -1. / span.y, 0., max.y / span.y);
        Self::new(slot, u, v, layers)
    }
}

/// A slot resolved for one item: its UV from `[mesh u, mesh v, x, y, z, 1]`
/// of the item's offsets, and its colouring.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureDraw {
    pub texture: Arc<Texture>,
    pub u: [f32; 6],
    pub v: [f32; 6],
    /// Repeats past the edges; a drape leaves the surface alone there.
    pub wrap: bool,
    pub opacity: f32,
    /// A one-channel texture's ramp, its low end and steps per unit.
    pub table: Arc<[Rgb]>,
    pub low: f32,
    pub scale: f32,
}

impl TextureDraw {
    fn ramp_of(slot: &TextureSlot) -> (Arc<[Rgb]>, f32, f32) {
        let own = slot.texture.range().map_or([0., 1.], |r| r.map(f64::from));
        let [low, high] = slot.range.unwrap_or(own);
        let steps = (crate::scene::RAMP_STEPS - 1) as f64;
        let scale = steps / (high - low).max(f64::MIN_POSITIVE);
        (slot.ramp.table().into(), low as f32, scale as f32)
    }
    /// A slot reading a mesh's own UVs.
    pub(crate) fn of_mesh(slot: &TextureSlot) -> Self {
        let (table, low, scale) = Self::ramp_of(slot);
        let (s, o) = (slot.scale, slot.offset);
        Self {
            texture: slot.texture.clone(),
            u: [s.x, 0., 0., 0., 0., o.x],
            v: [0., s.y, 0., 0., 0., o.y],
            wrap: true,
            opacity: slot.opacity,
            table,
            low,
            scale,
        }
    }
    /// A drape for an item whose offsets reach the world through
    /// `eye_relative` and then `eye`.
    pub(crate) fn of_drape(drape: &Drape, eye_relative: glam::DAffine3, eye: DVec3) -> Self {
        let (table, low, scale) = Self::ramp_of(&drape.slot);
        let m = eye_relative.matrix3;
        let shift = eye_relative.translation + eye;
        let (s, o) = (drape.slot.scale.as_dvec2(), drape.slot.offset.as_dvec2());
        let row = |plane: DVec4, scale: f64, offset: f64| {
            let axis = plane.truncate();
            let local = m.transpose() * axis * scale;
            let constant = (axis.dot(shift) + plane.w) * scale + offset;
            [0., 0., local.x, local.y, local.z, constant].map(|c| c as f32)
        };
        Self {
            texture: drape.slot.texture.clone(),
            u: row(drape.u, s.x, o.x),
            v: row(drape.v, s.y, o.y),
            wrap: false,
            opacity: drape.slot.opacity,
            table,
            low,
            scale,
        }
    }
    #[inline(always)]
    pub(crate) fn uv(&self, mesh: Vec2, local: Vec3) -> Vec2 {
        let row = |r: &[f32; 6]| {
            r[0] * mesh.x + r[1] * mesh.y + r[2] * local.x + r[3] * local.y + r[4] * local.z + r[5]
        };
        Vec2::new(row(&self.u), row(&self.v))
    }
    /// How far the UV moves for a change of `mesh` and `local`.
    #[inline(always)]
    pub(crate) fn delta(&self, mesh: Vec2, local: Vec3) -> Vec2 {
        self.uv(mesh, local) - Vec2::new(self.u[5], self.v[5])
    }
    /// The colour in 0 to 255 and its weight at `uv`, or none.
    pub(crate) fn color(&self, uv: Vec2, across: [Vec2; 2]) -> Option<(Vec3, f32)> {
        if !self.wrap && (uv.cmplt(Vec2::ZERO).any() || uv.cmpgt(Vec2::ONE).any()) {
            return None;
        }
        let pyramid = self.texture.pyramid();
        let texel = pyramid.sample(uv, across, self.wrap);
        let (rgb, alpha) = match pyramid.levels {
            Levels::Rgba(_) => (texel.truncate(), texel.w / 255.),
            Levels::Float(_) if texel.x.is_nan() => return None,
            Levels::Float(_) => {
                let step = ((texel.x - self.low) * self.scale).floor().clamp(0., 255.);
                let [r, g, b] = self.table[step as usize];
                (Vec3::new(r.into(), g.into(), b.into()), 1.)
            }
        };
        Some((rgb, alpha * self.opacity))
    }
}

/// `base`, channels in 0 to 255, with each slot laid over it in order.
pub(crate) fn blend(
    base: Vec3,
    slots: &[TextureDraw],
    (mesh, local): (Vec2, Vec3),
    across: [(Vec2, Vec3); 2],
) -> Vec3 {
    slots.iter().fold(base, |color, slot| {
        let uv = slot.uv(mesh, local);
        let moved = across.map(|(m, l)| slot.delta(m, l));
        match slot.color(uv, moved) {
            Some((rgb, weight)) => color.lerp(rgb, weight),
            None => color,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pyramids_halve_and_sampling_filters_between_texels_and_levels() {
        let checker: Vec<[u8; 4]> = (0..16)
            .map(|i| {
                if (i % 4 + i / 4) % 2 == 0 {
                    [0, 0, 0, 255]
                } else {
                    [200, 100, 50, 255]
                }
            })
            .collect();
        let rgba = Texture::rgba(4, 4, checker);
        let pyramid = rgba.pyramid();
        assert_eq!(pyramid.sizes, [[4, 4], [2, 2], [1, 1]]);
        assert_eq!(rgba.bytes(), (16 + 4 + 1) * 4);
        let float = Texture::float(2, 1, vec![1., f32::NAN]);
        let Levels::Float(levels) = &float.pyramid().levels else {
            panic!("one channel");
        };
        assert_eq!(levels[1][0], 1., "NaN is left out of the mean");
        let still = [Vec2::ZERO; 2];
        let far = [Vec2::splat(1.); 2];
        // UV, how far it moves per pixel, wrap: the red channel found.
        for (uv, across, wrap, red) in [
            (Vec2::new(0.125, 0.125), still, true, 0.),
            (Vec2::new(0.375, 0.125), still, true, 200.),
            (Vec2::new(0.25, 0.125), still, true, 100.),
            (Vec2::new(0., 0.125), still, true, 100.),
            (Vec2::new(0., 0.125), still, false, 0.),
            (Vec2::new(0.125, 0.125), far, true, 100.),
        ] {
            let found = pyramid.sample(uv, across, wrap).x;
            assert!((found - red).abs() < 0.6, "{uv} {across:?} {wrap}: {found}");
        }
        let gray = TextureSlot::new(Texture::gray(1, 1, vec![7])).ramp(Ramp::Gray, Some([0., 8.]));
        let draw = TextureDraw::of_mesh(&gray);
        let (rgb, weight) = draw.color(Vec2::splat(0.5), still).expect("a value");
        let [r, g, b] = Ramp::Gray.table()[7 * 255 / 8];
        assert_eq!((rgb, weight), (Vec3::new(r.into(), g.into(), b.into()), 1.));
        let drape = Drape::over(gray, DVec2::ZERO, DVec2::new(10., 20.), []);
        let placed =
            TextureDraw::of_drape(&drape, glam::DAffine3::IDENTITY, DVec3::new(5., 5., 0.));
        let uv = placed.uv(Vec2::ZERO, Vec3::new(-5., 10., 3.));
        assert!(uv.distance(Vec2::new(0., 0.25)) < 1e-6, "{uv}");
        assert!(
            placed.color(Vec2::new(1.5, 0.5), still).is_none(),
            "outside the drape"
        );
    }
}
