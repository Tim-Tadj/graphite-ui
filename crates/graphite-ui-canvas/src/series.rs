//! Long sampled series drawn at screen resolution: a min-max pyramid over
//! the samples gives each pixel column its first, lowest, highest and last
//! sample, so a view never draws more than four vertices per column.
use crate::drawing::Painter;
use crate::geom::WorldRect;
use crate::layer::{CanvasLayer, Dirty, DrawQuery, DrawSink, LayerCache};
use crate::paint::Stroke;
use crate::scale::Scales;
use glam::DVec2;
use std::sync::Arc;

/// A line through samples sorted by x, drawn natively every frame from a
/// min-max pyramid; appending samples extends the pyramid. Data passes
/// through its [`Scales`] into view coordinates.
pub struct SampledLine {
    xs: Vec<f64>,
    ys: Vec<f64>,
    /// `levels[k]` holds the indices of the lowest and highest sample of
    /// each whole block of `2^(k + 1)` samples.
    levels: Vec<Vec<(u32, u32)>>,
    stroke: Stroke,
    scales: Scales,
    data_bounds: WorldRect,
    dirty: Dirty,
}

impl SampledLine {
    pub fn new(stroke: Stroke) -> Self {
        Self {
            xs: Vec::new(),
            ys: Vec::new(),
            levels: Vec::new(),
            stroke,
            scales: Scales::default(),
            data_bounds: WorldRect::EMPTY,
            dirty: Dirty::None,
        }
    }
    pub fn scales(mut self, scales: Scales) -> Self {
        self.scales = scales;
        self.dirty = Dirty::All;
        self
    }
    pub fn len(&self) -> usize {
        self.xs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.xs.is_empty()
    }
    /// Appends samples; one whose x is below the last sample's, or not a
    /// number, is skipped. Returns how many were taken.
    pub fn extend(&mut self, samples: impl IntoIterator<Item = DVec2>) -> usize {
        let before = self.len();
        for sample in samples {
            let in_order = self.xs.last().is_none_or(|last| sample.x >= *last);
            if !in_order || sample.is_nan() || self.xs.len() >= u32::MAX as usize {
                continue;
            }
            self.xs.push(sample.x);
            self.ys.push(sample.y);
            self.data_bounds = self.data_bounds.include(sample);
            self.grow();
        }
        let added = self.len() - before;
        if added > 0 {
            self.dirty = Dirty::All;
        }
        added
    }
    /// Completes the blocks the last sample closes, level by level.
    fn grow(&mut self) {
        let n = self.xs.len();
        let mut k = 0;
        while n.is_multiple_of(2 << k) {
            let block = n / (2 << k) - 1;
            let pair = |i: usize| -> (u32, u32) {
                match k {
                    0 => (i as u32, i as u32),
                    _ => self.levels[k - 1][i],
                }
            };
            let (a, b) = (pair(2 * block), pair(2 * block + 1));
            let merged = (self.lower(a.0, b.0), self.higher(a.1, b.1));
            if self.levels.len() == k {
                self.levels.push(Vec::new());
            }
            self.levels[k].push(merged);
            k += 1;
        }
    }
    fn lower(&self, a: u32, b: u32) -> u32 {
        if self.ys[b as usize] < self.ys[a as usize] {
            b
        } else {
            a
        }
    }
    fn higher(&self, a: u32, b: u32) -> u32 {
        if self.ys[b as usize] > self.ys[a as usize] {
            b
        } else {
            a
        }
    }
    /// The lowest and highest samples of `lo..hi`, through whole blocks.
    fn extremes(&self, lo: usize, hi: usize) -> (u32, u32) {
        let mut best = (lo as u32, lo as u32);
        let mut i = lo;
        while i < hi {
            let mut k = 0;
            while k < self.levels.len() && i.is_multiple_of(2 << k) && i + (2 << k) <= hi {
                k += 1;
            }
            let (low, high, width) = match k {
                0 => (i as u32, i as u32, 1),
                _ => {
                    let (low, high) = self.levels[k - 1][i / (1 << k)];
                    (low, high, 1 << k)
                }
            };
            best = (self.lower(best.0, low), self.higher(best.1, high));
            i += width;
        }
        best
    }
    /// Sample indices to draw for data x from `x0` to `x1` split into
    /// `columns` equal columns in view coordinates: per column the first,
    /// lowest, highest and last, in order, and a sample either side.
    pub(crate) fn decimate(&self, x0: f64, x1: f64, columns: usize) -> Vec<usize> {
        let n = self.len();
        if n == 0 || columns == 0 {
            return Vec::new();
        }
        let scale = &self.scales.x;
        let (a0, a1) = (scale.forward(x0), scale.forward(x1));
        let edge = |c: usize| {
            let axis = a0 + (a1 - a0) * c as f64 / columns as f64;
            self.xs.partition_point(|x| *x < scale.inverse(axis))
        };
        let mut out = Vec::with_capacity(columns * 4 + 2);
        let mut lo = edge(0);
        if lo > 0 {
            out.push(lo - 1);
        }
        for c in 0..columns {
            let hi = if c + 1 == columns {
                self.xs.partition_point(|x| *x <= x1)
            } else {
                edge(c + 1)
            };
            if hi > lo {
                let (low, high) = self.extremes(lo, hi);
                let (low, high) = (low as usize, high as usize);
                let mut column = [lo, low.min(high), low.max(high), hi - 1];
                column.sort_unstable();
                for i in column {
                    if out.last() != Some(&i) {
                        out.push(i);
                    }
                }
            }
            lo = hi.max(lo);
        }
        if lo < n && out.last() != Some(&lo) {
            out.push(lo);
        }
        out
    }
}

impl CanvasLayer for SampledLine {
    fn bounds(&self) -> WorldRect {
        if self.data_bounds.is_empty() {
            return WorldRect::EMPTY;
        }
        WorldRect::from_points(self.data_bounds.corners().map(|c| self.scales.point(c)))
    }
    fn default_cache(&self) -> LayerCache {
        LayerCache::Native
    }
    fn draw(&self, query: &DrawQuery, out: &mut DrawSink) {
        let region = query.region;
        let (x0, x1) = (
            self.scales.x.inverse(region.min.x),
            self.scales.x.inverse(region.max.x),
        );
        let columns = (region.size().x * query.pixels_per_unit)
            .ceil()
            .clamp(1., 1e5) as usize;
        let indices = self.decimate(x0, x1, columns);
        out.considered += self.len();
        if indices.len() < 2 {
            return;
        }
        let data: Vec<DVec2> = indices
            .into_iter()
            .map(|i| DVec2::new(self.xs[i], self.ys[i]))
            .collect();
        let tolerance = 0.25 / query.pixels_per_unit.max(1e-300);
        let mut painter = Painter::new();
        painter.polyline(&self.scales.polyline(&data, tolerance), &self.stroke);
        out.push(Arc::new(painter.finish()));
    }
    fn take_dirty(&mut self) -> Dirty {
        std::mem::take(&mut self.dirty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::Token;

    /// Per column: the first, lowest, highest and last sample, found by brute force.
    fn brute(xs: &[f64], ys: &[f64], x0: f64, x1: f64, columns: usize) -> Vec<usize> {
        let width = (x1 - x0) / columns as f64;
        let mut out: Vec<usize> = Vec::new();
        for c in 0..columns {
            let (a, b) = (x0 + width * c as f64, x0 + width * (c + 1) as f64);
            let last = c + 1 == columns;
            let inside: Vec<usize> = (0..xs.len())
                .filter(|&i| xs[i] >= a && (xs[i] < b || (last && xs[i] <= b)))
                .collect();
            let (Some(&first), Some(&end)) = (inside.first(), inside.last()) else {
                continue;
            };
            let low = *inside
                .iter()
                .min_by(|&&i, &&j| ys[i].total_cmp(&ys[j]))
                .unwrap_or(&first);
            let high = *inside
                .iter()
                .rev()
                .max_by(|&&i, &&j| ys[i].total_cmp(&ys[j]))
                .unwrap_or(&first);
            let mut column = [first, low.min(high), low.max(high), end];
            column.sort_unstable();
            for i in column {
                if out.last() != Some(&i) {
                    out.push(i);
                }
            }
        }
        out
    }

    #[test]
    fn decimation_matches_brute_force_and_survives_appends() {
        let series = |n: usize| -> Vec<DVec2> {
            (0..n)
                .map(|i| {
                    let x = i as f64 * 0.5 + (i % 3) as f64 * 0.1;
                    let y = ((i * 7919) % 1013) as f64 - (i % 17) as f64;
                    DVec2::new(x, y)
                })
                .collect()
        };
        // (samples, appended later, x from, x to, columns)
        for (n, more, x0, x1, columns) in [
            (1000, 0, 0., 500., 40),
            (1000, 0, 100.3, 220.7, 7),
            (777, 300, 0., 600., 300),
            (5000, 1234, 10., 3000., 1),
            (3, 0, -10., 10., 50),
        ] {
            let all = series(n + more);
            let mut line = SampledLine::new(Stroke::hairline(Token::Accent));
            line.extend(all[..n].iter().copied());
            line.extend(all[n..].iter().copied());
            let (xs, ys): (Vec<f64>, Vec<f64>) = all.iter().map(|p| (p.x, p.y)).unzip();
            let mut expected = brute(&xs, &ys, x0, x1, columns);
            let got = line.decimate(x0, x1, columns);
            let inner: Vec<usize> = got
                .iter()
                .copied()
                .filter(|&i| xs[i] >= x0 && xs[i] <= x1)
                .collect();
            expected.dedup();
            assert_eq!(inner, expected, "{n}+{more} {x0}..{x1} / {columns}");
            assert!(got.len() <= columns * 4 + 2);
        }
        let mut line = SampledLine::new(Stroke::hairline(Token::Accent));
        assert_eq!(
            line.extend([DVec2::X, DVec2::ZERO, DVec2::NAN, DVec2::X * 2.]),
            2
        );
    }
}
