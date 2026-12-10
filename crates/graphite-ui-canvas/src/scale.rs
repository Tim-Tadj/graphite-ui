//! Axis scales for plots and timelines. The view stays linear over axis
//! coordinates; a [`Scale`] maps data values to them, and [`Scales`] maps
//! geometry vertex by vertex, flattening it where the mapping bends it.
use glam::DVec2;
use graphite_ui_view::{nice_step, nice_steps};
use std::sync::Arc;

/// A tick of an axis: a data value, its label (empty for an unlabelled
/// minor tick) and whether it is major.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub value: f64,
    pub label: String,
    pub major: bool,
}

impl Tick {
    fn new(value: f64, label: impl Into<String>, major: bool) -> Self {
        Self {
            value,
            label: label.into(),
            major,
        }
    }
}

/// Maps data values along one axis to the linear coordinates the view
/// shows, and yields that axis's ticks.
pub trait Scale: Send + Sync {
    fn forward(&self, value: f64) -> f64;
    fn inverse(&self, axis: f64) -> f64;
    /// Ticks between data values `min` and `max` on an axis `pixels` long.
    fn ticks(&self, min: f64, max: f64, pixels: f64) -> Vec<Tick>;
}

/// Pixels between ticks that every built-in scale aims for.
const SPACING: f64 = 80.;

/// Data shown as it is, with ticks at 1, 2 or 5 times a power of ten.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LinearScale;

impl Scale for LinearScale {
    fn forward(&self, value: f64) -> f64 {
        value
    }
    fn inverse(&self, axis: f64) -> f64 {
        axis
    }
    fn ticks(&self, min: f64, max: f64, pixels: f64) -> Vec<Tick> {
        let step = nice_step((max - min).abs() * SPACING / pixels.max(1.));
        nice_steps(min, max, pixels, SPACING)
            .into_iter()
            .map(|v| Tick::new(v, number(v, step), true))
            .collect()
    }
}

/// Logarithmic, for positive data: decades are major, and the 2 to 9 of
/// each decade show as minor ticks where they have room.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogScale {
    pub base: f64,
}

impl Default for LogScale {
    fn default() -> Self {
        Self { base: 10. }
    }
}

impl Scale for LogScale {
    fn forward(&self, value: f64) -> f64 {
        value.max(f64::MIN_POSITIVE).log(self.base)
    }
    fn inverse(&self, axis: f64) -> f64 {
        self.base.powf(axis)
    }
    fn ticks(&self, min: f64, max: f64, pixels: f64) -> Vec<Tick> {
        let (lo, hi) = (self.forward(min.min(max)), self.forward(min.max(max)));
        if hi.is_nan() || lo.is_nan() || hi <= lo || pixels <= 0. {
            return Vec::new();
        }
        let per_decade = pixels / (hi - lo);
        let stride = nice_step(SPACING / per_decade).max(1.).round() as i64;
        let (first, last) = (lo.ceil() as i64, hi.floor() as i64);
        let mut ticks = Vec::new();
        let minors = stride == 1 && per_decade >= 2. * SPACING;
        for decade in (lo.floor() as i64)..=last {
            let at = self.base.powi(decade as i32);
            if decade >= first && decade.rem_euclid(stride) == 0 {
                ticks.push(Tick::new(at, number(at, at), true));
            }
            if minors {
                for m in 2..self.base.ceil() as i64 {
                    let value = at * m as f64;
                    let labelled = (m == 2 || m == 5) && per_decade >= 4. * SPACING;
                    let label = if labelled {
                        number(value, at)
                    } else {
                        String::new()
                    };
                    if (min.min(max)..=min.max(max)).contains(&value) {
                        ticks.push(Tick::new(value, label, false));
                    }
                }
            }
        }
        ticks
    }
}

/// Seconds since 1970 in UTC, ticked on calendar boundaries: seconds,
/// minutes, hours, days, months and years.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TimeScale;

const MINUTE: f64 = 60.;
const HOUR: f64 = 3600.;
const DAY: f64 = 86_400.;
/// Steps shorter than a day, in seconds.
const CLOCK_STEPS: [f64; 16] = [
    1.,
    2.,
    5.,
    10.,
    15.,
    30.,
    MINUTE,
    2. * MINUTE,
    5. * MINUTE,
    10. * MINUTE,
    15. * MINUTE,
    30. * MINUTE,
    HOUR,
    3. * HOUR,
    6. * HOUR,
    12. * HOUR,
];

impl Scale for TimeScale {
    fn forward(&self, value: f64) -> f64 {
        value
    }
    fn inverse(&self, axis: f64) -> f64 {
        axis
    }
    fn ticks(&self, min: f64, max: f64, pixels: f64) -> Vec<Tick> {
        let (min, max) = (min.min(max), min.max(max));
        if max.is_nan() || min.is_nan() || max <= min || pixels <= 0. {
            return Vec::new();
        }
        let raw = (max - min) * SPACING / pixels;
        if raw < 1. {
            let step = nice_step(raw);
            return nice_steps(min, max, pixels, SPACING)
                .into_iter()
                .map(|v| Tick::new(v, clock(v, step), false))
                .collect();
        }
        if let Some(&step) = CLOCK_STEPS.iter().find(|&&s| s >= raw) {
            let first = (min / step).ceil() as i64;
            let last = (max / step).floor() as i64;
            return (first..=last)
                .map(|k| {
                    let v = k as f64 * step;
                    let midnight = v.rem_euclid(DAY) == 0.;
                    let label = if midnight { day(v) } else { clock(v, step) };
                    Tick::new(v, label, midnight)
                })
                .collect();
        }
        if raw <= 2. * DAY {
            let step = if raw <= DAY { 1. } else { 2. };
            let (first, last) = ((min / DAY).ceil() as i64, (max / DAY).floor() as i64);
            return (first..=last)
                .filter(|d| d.rem_euclid(step as i64) == 0)
                .map(|d| {
                    let v = d as f64 * DAY;
                    let (_, _, date) = civil(d);
                    Tick::new(v, day(v), date == 1)
                })
                .collect();
        }
        let months = [1, 2, 3, 6, 12, 24, 60, 120, 240, 600, 1200]
            .into_iter()
            .find(|&m| f64::from(m) * 30.44 * DAY >= raw)
            .unwrap_or(1200);
        let (y, m, _) = civil((min / DAY).floor() as i64);
        let mut index = i64::from(y) * 12 + i64::from(m) - 1;
        let mut ticks = Vec::new();
        loop {
            let (year, month) = (
                index.div_euclid(12) as i32,
                (index.rem_euclid(12) + 1) as u32,
            );
            let v = days(year, month, 1) as f64 * DAY;
            if v > max {
                break;
            }
            if v >= min && index.rem_euclid(i64::from(months)) == 0 {
                let label = if months >= 12 || month == 1 {
                    year.to_string()
                } else {
                    format!("{year}-{month:02}")
                };
                ticks.push(Tick::new(v, label, month == 1));
            }
            index += 1;
        }
        ticks
    }
}

/// A number with as many decimals as `step` needs.
fn number(value: f64, step: f64) -> String {
    let magnitude = value.abs();
    if magnitude != 0. && !(1e-4..1e6).contains(&magnitude) {
        let exponent = magnitude.log10().floor();
        let mantissa = value / 10f64.powf(exponent);
        let mantissa = format!("{mantissa:.3}");
        let mantissa = mantissa.trim_end_matches('0').trim_end_matches('.');
        return format!("{mantissa}e{exponent}");
    }
    let decimals = (-step.abs().log10().floor()).clamp(0., 12.) as usize;
    format!("{value:.decimals$}")
}

/// Days since 1970-01-01 as (year, month, day), proleptic Gregorian.
fn civil(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + i64::from(m <= 2)) as i32;
    (y, m, d)
}

/// The inverse of [`civil`].
fn days(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn day(seconds: f64) -> String {
    let (y, m, d) = civil((seconds / DAY).floor() as i64);
    format!("{y}-{m:02}-{d:02}")
}

fn clock(seconds: f64, step: f64) -> String {
    let within = seconds.rem_euclid(DAY);
    let (h, m) = ((within / HOUR) as u32, (within % HOUR / MINUTE) as u32);
    let s = within % MINUTE;
    if step >= MINUTE {
        format!("{h:02}:{m:02}")
    } else if step >= 1. {
        format!("{h:02}:{m:02}:{s:02.0}")
    } else {
        let decimals = (-step.log10().floor()).clamp(0., 9.) as usize;
        format!(
            "{h:02}:{m:02}:{:0width$.decimals$}",
            s,
            width = decimals + 3
        )
    }
}

/// A scale per axis, from data to the coordinates the view shows.
#[derive(Clone)]
pub struct Scales {
    pub x: Arc<dyn Scale>,
    pub y: Arc<dyn Scale>,
}

impl Default for Scales {
    fn default() -> Self {
        Self::new(LinearScale, LinearScale)
    }
}

impl Scales {
    pub fn new(x: impl Scale + 'static, y: impl Scale + 'static) -> Self {
        Self {
            x: Arc::new(x),
            y: Arc::new(y),
        }
    }
    pub fn point(&self, data: DVec2) -> DVec2 {
        DVec2::new(self.x.forward(data.x), self.y.forward(data.y))
    }
    pub fn inverse(&self, axis: DVec2) -> DVec2 {
        DVec2::new(self.x.inverse(axis.x), self.y.inverse(axis.y))
    }
    /// A polyline of data points in view coordinates, each segment split
    /// until it strays less than `tolerance` view units from the curve
    /// the scales make of it.
    pub fn polyline(&self, data: &[DVec2], tolerance: f64) -> Vec<DVec2> {
        let mut out = Vec::with_capacity(data.len());
        for (i, &b) in data.iter().enumerate() {
            match i.checked_sub(1).map(|j| data[j]) {
                Some(a) => self.split(a, b, self.point(a), self.point(b), tolerance, 16, &mut out),
                None => out.push(self.point(b)),
            }
        }
        out
    }
    #[allow(clippy::too_many_arguments)]
    fn split(
        &self,
        a: DVec2,
        b: DVec2,
        pa: DVec2,
        pb: DVec2,
        tolerance: f64,
        depth: u32,
        out: &mut Vec<DVec2>,
    ) {
        let mid = (a + b) / 2.;
        let pm = self.point(mid);
        if depth > 0 && pm.distance(pa.midpoint(pb)) > tolerance {
            self.split(a, mid, pa, pm, tolerance, depth - 1, out);
            self.split(mid, b, pm, pb, tolerance, depth - 1, out);
        } else {
            out.push(pb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tick's value, label and whether it is major.
    type Labelled = (f64, &'static str, bool);
    /// A scale, the data range, the axis length and the ticks expected.
    type Case<'a> = (&'a dyn Scale, f64, f64, f64, Vec<Labelled>);

    fn labelled(ticks: &[Tick]) -> Vec<(f64, &str, bool)> {
        ticks
            .iter()
            .map(|t| (t.value, t.label.as_str(), t.major))
            .collect()
    }

    #[test]
    fn scales_tick_where_their_axes_read_best() {
        let t = |v: f64, label: &'static str, major| (v, label, major);
        let at = |y, m, d| days(y, m, d) as f64 * DAY;
        let decades = (0..=4).map(|k| 10f64.powi(k));
        let decade_labels = ["1", "10", "100", "1000", "10000"];
        let one_decade: Vec<_> = (1..=10)
            .map(|v| {
                let label = match v {
                    1 => "1",
                    2 => "2",
                    5 => "5",
                    10 => "10",
                    _ => "",
                };
                t(f64::from(v), label, v == 1 || v == 10)
            })
            .collect();
        let hours: Vec<_> = (0..=6)
            .map(|h| {
                let label = [
                    "2026-03-14",
                    "01:00",
                    "02:00",
                    "03:00",
                    "04:00",
                    "05:00",
                    "06:00",
                ][h];
                t(at(2026, 3, 14) + h as f64 * HOUR, label, h == 0)
            })
            .collect();
        let halves = [
            (2024, 1),
            (2024, 7),
            (2025, 1),
            (2025, 7),
            (2026, 1),
            (2026, 7),
            (2027, 1),
        ]
        .map(|(y, m)| {
            let label: &'static str = match (y, m) {
                (2024, 1) => "2024",
                (2024, 7) => "2024-07",
                (2025, 1) => "2025",
                (2025, 7) => "2025-07",
                (2026, 1) => "2026",
                (2026, 7) => "2026-07",
                _ => "2027",
            };
            t(at(y, m, 1), label, m == 1)
        });
        let scales: [Case; 6] = [
            (
                &LinearScale,
                0.,
                100.,
                400.,
                (0..=5)
                    .map(|k| {
                        t(
                            f64::from(k) * 20.,
                            ["0", "20", "40", "60", "80", "100"][k as usize],
                            true,
                        )
                    })
                    .collect(),
            ),
            (
                &LogScale::default(),
                1.,
                1e4,
                400.,
                decades
                    .zip(decade_labels)
                    .map(|(v, l)| t(v, l, true))
                    .collect(),
            ),
            (&LogScale::default(), 1., 10., 400., one_decade),
            (
                &LogScale::default(),
                1.,
                1e12,
                300.,
                vec![
                    t(1., "1", true),
                    t(1e5, "100000", true),
                    t(1e10, "1e10", true),
                ],
            ),
            (
                &TimeScale,
                at(2026, 3, 14),
                at(2026, 3, 14) + 6. * HOUR,
                600.,
                hours,
            ),
            (
                &TimeScale,
                at(2024, 1, 1),
                at(2027, 1, 1),
                600.,
                halves.to_vec(),
            ),
        ];
        for (scale, min, max, pixels, expected) in scales {
            let ticks = scale.ticks(min, max, pixels);
            let got = labelled(&ticks);
            assert_eq!(got.len(), expected.len(), "{min}..{max}: {got:?}");
            for (g, e) in got.iter().zip(&expected) {
                assert!(
                    (g.0 - e.0).abs() <= 1e-9 * e.0.abs().max(1.) && g.1 == e.1 && g.2 == e.2,
                    "{g:?} {e:?}"
                );
            }
        }
        assert_eq!(civil(days(2024, 2, 29)), (2024, 2, 29));
    }

    #[test]
    fn scaled_lines_bend_only_where_the_scale_does() {
        let line = [DVec2::new(1., 1.), DVec2::new(100., 1.)];
        // (scales, at most this many points, every point on the curve)
        for (scales, most) in [
            (Scales::default(), 2),
            (Scales::new(LinearScale, LogScale::default()), 2),
        ] {
            assert!(scales.polyline(&line, 0.01).len() <= most);
        }
        let log_x = Scales::new(LogScale::default(), LinearScale);
        let diagonal = [DVec2::new(1., 0.), DVec2::new(100., 99.)];
        let bent = log_x.polyline(&diagonal, 0.01);
        assert!(bent.len() > 8, "{}", bent.len());
        for p in bent {
            let data = log_x.inverse(p);
            assert!((data.y - (data.x - 1.)).abs() < 1e-6, "{data}");
        }
    }
}
