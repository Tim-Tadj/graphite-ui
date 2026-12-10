//! The width class of a window, from the thresholds in [`theme::metrics`].
use crate::theme::{self, Metrics};
use gpui_kit::{Window, px};

/// Ordered, so `Breakpoint::of(window) >= Breakpoint::Medium` reads naturally.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Breakpoint {
    /// Narrower than `compact_width`: stack panes and form rows.
    Compact,
    Medium,
    /// From `wide_width`: room for a second side panel.
    Wide,
}

impl Breakpoint {
    /// The class of a window `width` pixels wide under `metrics`.
    pub fn from_width(width: f32, metrics: &Metrics) -> Self {
        if width < metrics.compact_width {
            Self::Compact
        } else if width < metrics.wide_width {
            Self::Medium
        } else {
            Self::Wide
        }
    }

    /// The class of `window` under the active theme; change the thresholds
    /// through `ThemeSpec::metrics`.
    pub fn of(window: &Window) -> Self {
        let width = window.viewport_size().width;
        Self::from_width(width / px(1.), &theme::metrics())
    }
}

#[cfg(test)]
mod tests {
    use super::Breakpoint::{self, *};
    use crate::theme::Metrics;

    #[test]
    fn width_selects_the_class_and_the_thresholds_are_the_themes() {
        let custom = Metrics {
            compact_width: 500.,
            wide_width: 900.,
            ..Metrics::DEFAULT
        };
        let table = [
            (Metrics::DEFAULT, 0., Compact),
            (Metrics::DEFAULT, 719.9, Compact),
            (Metrics::DEFAULT, 720., Medium),
            (Metrics::DEFAULT, 1199.9, Medium),
            (Metrics::DEFAULT, 1200., Wide),
            (custom, 600., Medium),
            (custom, 899., Medium),
            (custom, 900., Wide),
        ];
        for (metrics, width, expected) in table {
            assert_eq!(Breakpoint::from_width(width, &metrics), expected, "{width}");
        }
        assert!(Compact < Medium && Medium < Wide);
    }
}
