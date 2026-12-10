//! The scrubber's arithmetic: pointer to time, time to fill, stepping and text.
use std::time::Duration;

/// How far along a track `x` is, from 0 to 1.
pub fn fraction(x: f32, left: f32, width: f32) -> f32 {
    if width <= 0. {
        return 0.;
    }
    ((x - left) / width).clamp(0., 1.)
}

pub fn time_at(fraction: f32, duration: Duration) -> Duration {
    duration.mul_f32(fraction.clamp(0., 1.))
}

pub fn fraction_of(time: Duration, duration: Duration) -> f32 {
    if duration.is_zero() {
        return 0.;
    }
    (time.as_secs_f32() / duration.as_secs_f32()).clamp(0., 1.)
}

/// `position` moved by `seconds` (negative goes back), kept inside the stream.
pub fn skip(position: Duration, seconds: f32, duration: Option<Duration>) -> Duration {
    let moved = Duration::from_secs_f32((position.as_secs_f32() + seconds).max(0.));
    duration.map_or(moved, |end| moved.min(end))
}

/// `m:ss`, or `h:mm:ss` once `duration` reaches an hour.
pub fn clock_text(time: Duration, duration: Option<Duration>) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if duration.is_some_and(|d| d.as_secs() >= 3600) {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{}:{seconds:02}", hours * 60 + minutes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f32) -> Duration {
        Duration::from_secs_f32(s)
    }

    #[test]
    fn pointer_and_time_map_both_ways_inside_the_track() {
        for (x, left, width, expected) in [
            (150., 100., 200., 0.25),
            (100., 100., 200., 0.),
            (40., 100., 200., 0.),
            (500., 100., 200., 1.),
            (150., 100., 0., 0.),
        ] {
            assert_eq!(fraction(x, left, width), expected, "{x} in {left}+{width}");
        }
        let length = secs(80.);
        assert_eq!(time_at(0.25, length), secs(20.));
        assert_eq!(time_at(2., length), length);
        assert_eq!(fraction_of(secs(20.), length), 0.25);
        assert_eq!(fraction_of(secs(200.), length), 1.);
        assert_eq!(fraction_of(secs(5.), Duration::ZERO), 0.);
    }

    #[test]
    fn stepping_stays_inside_the_stream_and_text_follows_its_length() {
        let end = Some(secs(60.));
        for (from, by, duration, expected) in [
            (10., 5., end, 15.),
            (3., -5., end, 0.),
            (58., 5., end, 60.),
            (58., 5., None, 63.),
        ] {
            assert_eq!(
                skip(secs(from), by, duration),
                secs(expected),
                "{from} {by}"
            );
        }
        for (time, duration, expected) in [
            (0., end, "0:00"),
            (65., end, "1:05"),
            (3599., end, "59:59"),
            (3725., Some(secs(7200.)), "1:02:05"),
            (65., None, "1:05"),
        ] {
            assert_eq!(clock_text(secs(time), duration), expected, "{time}");
        }
    }
}
