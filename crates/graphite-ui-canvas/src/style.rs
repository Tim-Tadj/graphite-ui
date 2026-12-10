//! Stroke and fill geometry both painters share, in output pixels, so that
//! tiles and native layers draw the same dashes, markers and hatches.
use crate::paint::{Marker, Path, Stroke};
use glam::DVec2;

/// Polylines with whether each is closed.
pub(crate) type Outline = Vec<(Vec<DVec2>, bool)>;

/// A stroke cut into what is drawn: its lines at an opacity, and its
/// markers, filled or stroked at the stroke's width.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct StrokeParts {
    pub lines: Outline,
    /// Below one for dashes too fine to draw, drawn solid instead.
    pub opacity: f32,
    pub filled: Vec<Outline>,
    pub stroked: Vec<Outline>,
}

/// Output pixels per logical pixel and per world unit, and the shortest
/// dash drawn as one, in output pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Scale {
    pub pixel: f64,
    pub per_unit: f64,
    pub min_dash: f64,
}

/// Cuts a stroke of `width` output pixels along `outline` into dashes and markers.
pub(crate) fn stroke_parts(
    mut outline: Outline,
    stroke: &Stroke,
    width: f64,
    scale: Scale,
) -> StrokeParts {
    let size = 3. * width + 6. * scale.pixel;
    let (mut filled, mut stroked) = (Vec::new(), Vec::new());
    let ends = [(stroke.start.as_ref(), true), (stroke.end.as_ref(), false)];
    for (marker, at_start) in ends {
        let Some(marker) = marker else { continue };
        let line = if at_start {
            outline.first_mut()
        } else {
            outline.last_mut()
        };
        let Some((points, false)) = line else {
            continue;
        };
        if at_start {
            points.reverse();
        }
        if let Some((shape, fill, setback)) = place_marker(marker, points, size, width) {
            trim_end(points, setback);
            if fill { &mut filled } else { &mut stroked }.push(shape);
        }
        if at_start {
            points.reverse();
        }
    }
    let mut opacity = 1.;
    if let Some((pattern, offset)) = stroke
        .dash
        .and_then(|d| d.output(scale.pixel, scale.per_unit))
    {
        let period: f64 = pattern.iter().sum();
        if pattern.iter().any(|l| *l < scale.min_dash) {
            let on: f64 = pattern.iter().step_by(2).sum();
            opacity = (on / period) as f32;
        } else {
            outline = dash(&outline, &pattern, offset.rem_euclid(period));
        }
    }
    StrokeParts {
        lines: outline,
        opacity,
        filled,
        stroked,
    }
}

/// Cuts each subpath into the on lengths of `pattern`, starting `offset` in.
pub(crate) fn dash(outline: &Outline, pattern: &[f64], offset: f64) -> Outline {
    let mut out = Vec::new();
    for (points, closed) in outline {
        let mut points = points.clone();
        if *closed && let Some(first) = points.first().copied() {
            points.push(first);
        }
        let (mut index, mut left) = (0, pattern[0]);
        let mut skip = offset;
        while skip > 0. {
            let step = skip.min(left);
            (skip, left) = (skip - step, left - step);
            if left <= 0. {
                index = (index + 1) % pattern.len();
                left = pattern[index];
            }
        }
        let mut current: Vec<DVec2> = Vec::new();
        for pair in points.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let length = a.distance(b);
            let mut at = 0.;
            while at < length {
                let step = left.min(length - at);
                let on = index % 2 == 0;
                if on {
                    if current.is_empty() {
                        current.push(a.lerp(b, at / length));
                    }
                    current.push(a.lerp(b, (at + step) / length));
                }
                (at, left) = (at + step, left - step);
                if left <= 1e-12 {
                    if on && current.len() > 1 {
                        out.push((std::mem::take(&mut current), false));
                    }
                    current.clear();
                    index = (index + 1) % pattern.len();
                    left = pattern[index];
                }
            }
        }
        if current.len() > 1 {
            out.push((current, false));
        }
    }
    out
}

/// Shortens a polyline at its end by `by`.
fn trim_end(points: &mut Vec<DVec2>, mut by: f64) {
    while by > 0. && points.len() > 1 {
        let n = points.len();
        let (a, b) = (points[n - 2], points[n - 1]);
        let length = a.distance(b);
        if length > by {
            points[n - 1] = b + (a - b) * (by / length);
            return;
        }
        by -= length;
        points.pop();
    }
}

/// A marker at the end of `points`, turned along the last segment: its
/// outline, whether it is filled, and how far the line stops short of it.
fn place_marker(
    marker: &Marker,
    points: &[DVec2],
    size: f64,
    width: f64,
) -> Option<(Outline, bool, f64)> {
    let tip = *points.last()?;
    let from = points.iter().rev().find(|p| p.distance(tip) > 1e-9)?;
    let along = (tip - *from).normalize();
    let place = |v: DVec2, unit: f64| tip + along.rotate(v * unit);
    let shape = |list: &[(f64, f64)], closed| {
        let points = list.iter().map(|&(x, y)| place(DVec2::new(x, y), size));
        vec![(points.collect(), closed)]
    };
    Some(match marker {
        Marker::Arrow => (
            shape(&[(0., 0.), (-1., 0.4), (-1., -0.4)], true),
            true,
            0.8 * size,
        ),
        Marker::OpenArrow => (
            shape(&[(-1., 0.4), (0., 0.), (-1., -0.4)], false),
            false,
            0.,
        ),
        Marker::Diamond => (
            shape(&[(0., 0.), (-0.5, 0.3), (-1., 0.), (-0.5, -0.3)], true),
            true,
            0.5 * size,
        ),
        Marker::Circle => {
            let ring = (0..24).map(|i| {
                let v = DVec2::from_angle(f64::from(i) * std::f64::consts::TAU / 24.);
                place(DVec2::new(-0.3, 0.) + v * 0.3, size)
            });
            (vec![(ring.collect(), true)], true, 0.3 * size)
        }
        Marker::Bar => (shape(&[(0., 0.4), (0., -0.4)], false), false, 0.),
        Marker::Path(path) => {
            let outline = flatten_scaled(path, width.max(1e-9))
                .into_iter()
                .map(|(points, _)| (points.into_iter().map(|p| place(p, width)).collect(), true))
                .collect();
            (outline, true, 0.)
        }
    })
}

/// A path flattened within a quarter output pixel once scaled by `unit`.
fn flatten_scaled(path: &Path, unit: f64) -> Outline {
    path.flatten(0.25 / unit)
}

/// Lines `spacing` apart at `angle` that cover `min` to `max`, anchored at
/// `origin` so that neighbouring tiles agree.
pub(crate) fn hatch(
    min: DVec2,
    max: DVec2,
    origin: DVec2,
    angle: f64,
    spacing: f64,
) -> Vec<[DVec2; 2]> {
    let along = DVec2::from_angle(angle);
    let across = along.perp();
    let corners = [min, DVec2::new(max.x, min.y), max, DVec2::new(min.x, max.y)];
    let range = |axis: DVec2| {
        corners.iter().fold((f64::MAX, f64::MIN), |(lo, hi), c| {
            let d = (*c - origin).dot(axis);
            (lo.min(d), hi.max(d))
        })
    };
    let ((lo, hi), (start, end)) = (range(across), range(along));
    let spacing = spacing.max(1.);
    let first = (lo / spacing).ceil() as i64;
    let last = (hi / spacing).floor() as i64;
    (first..=last.min(first + 100_000))
        .map(|k| {
            let base = origin + across * (k as f64 * spacing);
            [base + along * start, base + along * end]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::{Dash, Length, Token};

    fn line(to: f64) -> Outline {
        vec![(vec![DVec2::ZERO, DVec2::new(to, 0.)], false)]
    }

    fn spans(outline: &Outline) -> Vec<(f64, f64)> {
        outline
            .iter()
            .map(|(p, _)| (p[0].x, p.last().unwrap().x))
            .collect()
    }

    #[test]
    fn dashes_run_on_across_vertices_and_offsets() {
        let bent = vec![(
            vec![DVec2::ZERO, DVec2::new(5., 0.), DVec2::new(10., 0.)],
            false,
        )];
        for (name, outline, pattern, offset, expected) in [
            (
                "plain",
                line(10.),
                vec![3., 2.],
                0.,
                vec![(0., 3.), (5., 8.)],
            ),
            ("vertex", bent, vec![3., 2.], 0., vec![(0., 3.), (5., 8.)]),
            (
                "offset",
                line(10.),
                vec![3., 2.],
                4.,
                vec![(1., 4.), (6., 9.)],
            ),
            (
                "four",
                line(10.),
                vec![1., 1., 3., 1.],
                0.,
                vec![(0., 1.), (2., 5.), (6., 7.), (8., 10.)],
            ),
        ] {
            assert_eq!(spans(&dash(&outline, &pattern, offset)), expected, "{name}");
        }
    }

    #[test]
    fn fine_dashes_draw_solid_and_markers_trim_the_line() {
        let scale = Scale {
            pixel: 1.,
            per_unit: 1.,
            min_dash: 1.,
        };
        let stroke = |dash, end| {
            let mut s = Stroke::new(Token::Text, Length::Pixels(2.)).dash(dash);
            s.end = end;
            s
        };
        // (stroke, lines, opacity, filled markers, stroked markers)
        for (name, s, lines, opacity, filled, stroked) in [
            ("dashed", stroke(Dash::pixels(&[4., 4.]), None), 3, 1., 0, 0),
            (
                "too fine",
                stroke(Dash::pixels(&[0.5, 1.5]), None),
                1,
                0.25,
                0,
                0,
            ),
            (
                "arrow",
                stroke(Dash::pixels(&[40.]), Some(Marker::Arrow)),
                1,
                1.,
                1,
                0,
            ),
            (
                "bar",
                stroke(Dash::pixels(&[40.]), Some(Marker::Bar)),
                1,
                1.,
                0,
                1,
            ),
        ] {
            let parts = stroke_parts(line(20.), &s, 2., scale);
            assert_eq!(parts.lines.len(), lines, "{name} lines");
            assert_eq!(parts.opacity, opacity, "{name} opacity");
            assert_eq!(
                (parts.filled.len(), parts.stroked.len()),
                (filled, stroked),
                "{name}"
            );
        }
        let arrow = stroke_parts(
            line(20.),
            &stroke(Dash::pixels(&[40.]), Some(Marker::Arrow)),
            2.,
            scale,
        );
        // An arrow 12 pixels long stops the line 9.6 short of the tip.
        assert!((arrow.lines[0].0[1].x - 10.4).abs() < 1e-9);
    }

    #[test]
    fn hatch_lines_are_anchored_at_the_origin() {
        let lines = hatch(DVec2::ZERO, DVec2::splat(10.), DVec2::new(1., 0.), 0., 4.);
        let ys: Vec<f64> = lines.iter().map(|[a, _]| a.y).collect();
        assert_eq!(ys, vec![0., 4., 8.]);
    }
}
