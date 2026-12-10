/// Tick values for an axis, ruler, grid or scale bar.
pub trait Ticks {
    /// Values between `min` and `max` for an axis `pixels` long.
    fn ticks(&self, min: f64, max: f64, pixels: f64) -> Vec<f64>;
}

/// Steps of 1, 2 or 5 times a power of ten, about `spacing` pixels apart.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NiceTicks {
    pub spacing: f64,
}

impl Default for NiceTicks {
    fn default() -> Self {
        Self { spacing: 80. }
    }
}

impl Ticks for NiceTicks {
    fn ticks(&self, min: f64, max: f64, pixels: f64) -> Vec<f64> {
        nice_steps(min, max, pixels, self.spacing)
    }
}

/// The smallest 1, 2 or 5 times a power of ten at or above `raw`.
pub fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0. {
        return 1.;
    }
    let power = 10f64.powf(raw.log10().floor());
    let step = [1., 2., 5., 10.]
        .into_iter()
        .find(|m| m * power >= raw * (1. - 1e-9));
    step.unwrap_or(10.) * power
}

/// Ticks between `min` and `max` at a nice step, about `spacing` of the
/// `pixels` apart; each is an exact multiple of the step.
pub fn nice_steps(min: f64, max: f64, pixels: f64, spacing: f64) -> Vec<f64> {
    let (min, max) = (min.min(max), min.max(max));
    if pixels <= 0. || spacing <= 0. || max - min <= 0. || !(max - min).is_finite() {
        return Vec::new();
    }
    let step = nice_step((max - min) * spacing / pixels);
    let (first, last) = ((min / step).ceil() as i64, (max / step).floor() as i64);
    (first..=last).map(|k| k as f64 * step).collect()
}

/// The longest nice length of at most `max_pixels`, and its length in pixels.
pub fn scale_bar(units_per_pixel: f64, max_pixels: f64) -> Option<(f64, f64)> {
    if units_per_pixel <= 0. || max_pixels <= 0. {
        return None;
    }
    let mut units = nice_step(units_per_pixel * max_pixels);
    if units / units_per_pixel > max_pixels * (1. + 1e-9) {
        let power = 10f64.powf(units.log10().floor());
        let mantissa = (units / power).round();
        units = match mantissa as u32 {
            1 => 0.5 * power,
            2 => power,
            _ => 2. * power,
        };
    }
    Some((units, units / units_per_pixel))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_one_two_or_five() {
        for (raw, step) in [
            (0.7, 1.),
            (1., 1.),
            (1.3, 2.),
            (3., 5.),
            (7., 10.),
            (0.031, 0.05),
            (2500., 5000.),
            (0., 1.),
        ] {
            assert!((nice_step(raw) - step).abs() < 1e-12, "{raw}");
        }
        assert_eq!(
            nice_steps(0., 100., 400., 80.),
            [0., 20., 40., 60., 80., 100.]
        );
        assert_eq!(nice_steps(-0.3, 0.3, 300., 100.), [-0.2, 0., 0.2]);
        assert!(nice_steps(1., 1., 100., 10.).is_empty());
        assert_eq!(
            NiceTicks { spacing: 50. }.ticks(10., 0., 100.),
            [0., 5., 10.]
        );
    }

    #[test]
    fn a_scale_bar_fits_its_room() {
        for (units_per_pixel, max, expected) in [
            (1., 120., (100., 100.)),
            (0.5, 120., (50., 100.)),
            (3., 100., (200., 200. / 3.)),
        ] {
            let (units, pixels) = scale_bar(units_per_pixel, max).unwrap();
            assert!(
                (units - expected.0).abs() < 1e-9 && (pixels - expected.1).abs() < 1e-9,
                "{units_per_pixel}"
            );
            assert!(pixels <= max);
        }
        assert_eq!(scale_bar(0., 100.), None);
    }
}
