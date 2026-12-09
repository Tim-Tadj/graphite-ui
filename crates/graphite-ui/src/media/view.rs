//! The viewer's input bindings and its zoom and pan arithmetic, which stays
//! free of GPUI so that a 2D canvas can navigate the same way.
use gpui_kit::MouseButton;

pub type V2 = (f32, f32);

pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 64.;
/// Zoom factor of one key press or one wheel notch.
const STEP: f32 = 1.25;
/// Pixels of wheel travel that count as one notch.
pub const NOTCH_PIXELS: f32 = 40.;

/// A navigation command the keyboard and the toolbar both issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    ZoomIn,
    ZoomOut,
    Fit,
    Actual,
}

/// Every input the viewer reacts to. An application replaces it with
/// [`ImageViewer::bindings`](super::ImageViewer::bindings); nothing else in
/// the viewer reads a key or a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewerBindings {
    pub wheel_zooms: bool,
    /// Buttons whose drag pans.
    pub pan_buttons: &'static [MouseButton],
    pub zoom_in: &'static [&'static str],
    pub zoom_out: &'static [&'static str],
    /// Fit the picture to the window.
    pub fit: &'static [&'static str],
    /// One picture pixel per screen pixel.
    pub actual: &'static [&'static str],
}

impl ViewerBindings {
    pub const DEFAULT: Self = Self {
        wheel_zooms: true,
        pan_buttons: &[MouseButton::Middle, MouseButton::Left],
        zoom_in: &["+", "="],
        zoom_out: &["-"],
        fit: &["0"],
        actual: &["1"],
    };

    /// The command for a key, named as GPUI names keys or by its character.
    pub fn command(&self, key: &str, key_char: Option<&str>) -> Option<Nav> {
        let is = |keys: &[&str]| keys.iter().any(|k| *k == key || Some(*k) == key_char);
        [
            (self.zoom_in, Nav::ZoomIn),
            (self.zoom_out, Nav::ZoomOut),
            (self.fit, Nav::Fit),
            (self.actual, Nav::Actual),
        ]
        .into_iter()
        .find_map(|(keys, nav)| is(keys).then_some(nav))
    }
}

impl Default for ViewerBindings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The zoom and the picture point at the middle of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub zoom: f32,
    pub center: V2,
}

/// Fit to the window until the user zooms or pans, then `Free`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    Fit,
    Free(Placed),
}

impl View {
    pub fn placed(&self, image: V2, window: V2) -> Placed {
        match self {
            Self::Fit => Placed {
                zoom: fit_zoom(image, window),
                center: (image.0 / 2., image.1 / 2.),
            },
            Self::Free(placed) => constrain(*placed, image, window),
        }
    }

    pub fn is_fit(&self) -> bool {
        matches!(self, Self::Fit)
    }

    /// Zoom by `factor` keeping the picture point under `anchor`, which is
    /// relative to the window's top left, where it is.
    pub fn zoom_at(&mut self, factor: f32, anchor: V2, image: V2, window: V2) {
        let old = self.placed(image, window);
        let zoom = snap(old.zoom, (old.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM));
        let axis = |anchor: f32, window: f32, center: f32| {
            let point = (anchor - window / 2.) / old.zoom + center;
            point - (anchor - window / 2.) / zoom
        };
        let center = (
            axis(anchor.0, window.0, old.center.0),
            axis(anchor.1, window.1, old.center.1),
        );
        *self = Self::Free(constrain(Placed { zoom, center }, image, window));
    }

    pub fn nav(&mut self, nav: Nav, image: V2, window: V2) {
        let middle = (window.0 / 2., window.1 / 2.);
        match nav {
            Nav::ZoomIn => self.zoom_at(STEP, middle, image, window),
            Nav::ZoomOut => self.zoom_at(1. / STEP, middle, image, window),
            Nav::Fit => *self = Self::Fit,
            Nav::Actual => {
                let zoom = self.placed(image, window).zoom;
                self.zoom_at(1. / zoom, middle, image, window);
            }
        }
    }

    /// Moves the picture by `delta` screen pixels from where a drag began.
    pub fn pan_from(&mut self, start: Placed, delta: V2, image: V2, window: V2) {
        let center = (
            start.center.0 - delta.0 / start.zoom,
            start.center.1 - delta.1 / start.zoom,
        );
        *self = Self::Free(constrain(Placed { center, ..start }, image, window));
    }
}

/// The zoom at which the whole picture is on show.
pub fn fit_zoom(image: V2, window: V2) -> f32 {
    if image.0 <= 0. || image.1 <= 0. || window.0 <= 0. || window.1 <= 0. {
        return 1.;
    }
    (window.0 / image.0).min(window.1 / image.1)
}

/// Passing 100% stops at 100%, so that 1:1 is reachable by the wheel.
fn snap(old: f32, new: f32) -> f32 {
    if (old < 1. && new > 1.) || (old > 1. && new < 1.) {
        1.
    } else {
        new
    }
}

/// A picture smaller than the window stays centred; a larger one cannot be
/// dragged past the window's edges.
fn constrain(placed: Placed, image: V2, window: V2) -> Placed {
    let axis = |center: f32, image: f32, window: f32| {
        let half = window / (2. * placed.zoom);
        if image <= 2. * half {
            image / 2.
        } else {
            center.clamp(half, image - half)
        }
    };
    Placed {
        zoom: placed.zoom.clamp(MIN_ZOOM, MAX_ZOOM),
        center: (
            axis(placed.center.0, image.0, window.0),
            axis(placed.center.1, image.1, window.1),
        ),
    }
}

/// The zoom factor of a wheel or trackpad scroll of `delta_y` pixels; up zooms in.
pub fn wheel_factor(delta_y: f32) -> f32 {
    STEP.powf(delta_y / NOTCH_PIXELS)
}

/// Where the picture's top left lies, relative to the window's top left.
pub fn origin(placed: Placed, window: V2) -> V2 {
    (
        window.0 / 2. - placed.center.0 * placed.zoom,
        window.1 / 2. - placed.center.1 * placed.zoom,
    )
}

/// `1.25` as `125%`; below 10% one decimal is kept.
pub fn percent(zoom: f32) -> String {
    let percent = zoom * 100.;
    if percent < 10. {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.0}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: V2 = (400., 200.);
    const WINDOW: V2 = (200., 200.);

    #[test]
    fn fit_is_the_smaller_ratio() {
        for (image, window, expected) in [
            (IMAGE, WINDOW, 0.5),
            ((100., 400.), WINDOW, 0.5),
            ((50., 50.), WINDOW, 4.),
            ((0., 50.), WINDOW, 1.),
            (IMAGE, (0., 100.), 1.),
        ] {
            assert_eq!(fit_zoom(image, window), expected, "{image:?} in {window:?}");
        }
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut view = View::Free(Placed {
            zoom: 1.,
            center: (200., 100.),
        });
        let anchor = (150., 60.);
        let point = |view: &View| {
            let placed = view.placed(IMAGE, WINDOW);
            let origin = origin(placed, WINDOW);
            (
                (anchor.0 - origin.0) / placed.zoom,
                (anchor.1 - origin.1) / placed.zoom,
            )
        };
        let before = point(&view);
        view.zoom_at(2., anchor, IMAGE, WINDOW);
        let after = point(&view);
        assert!((before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3);
        assert_eq!(view.placed(IMAGE, WINDOW).zoom, 2.);
    }

    #[test]
    fn commands_move_between_fit_and_actual() {
        let mut view = View::Fit;
        for (nav, zoom, fit) in [
            (Nav::Fit, 0.5, true),
            (Nav::Actual, 1., false),
            (Nav::ZoomIn, 1.25, false),
            (Nav::Fit, 0.5, true),
        ] {
            view.nav(nav, IMAGE, WINDOW);
            assert_eq!(view.placed(IMAGE, WINDOW).zoom, zoom, "{nav:?}");
            assert_eq!(view.is_fit(), fit, "{nav:?}");
        }
    }

    #[test]
    fn zoom_stops_at_the_limits_and_at_actual_size() {
        let mut view = View::Fit;
        for _ in 0..40 {
            view.zoom_at(2., (100., 100.), IMAGE, WINDOW);
        }
        assert_eq!(view.placed(IMAGE, WINDOW).zoom, MAX_ZOOM);
        for _ in 0..40 {
            view.zoom_at(0.5, (100., 100.), IMAGE, WINDOW);
        }
        assert_eq!(view.placed(IMAGE, WINDOW).zoom, MIN_ZOOM);
        view.zoom_at(40., (100., 100.), IMAGE, WINDOW);
        assert_eq!(view.placed(IMAGE, WINDOW).zoom, 1., "snaps at 100%");
    }

    #[test]
    fn panning_stays_inside_the_picture() {
        let start = Placed {
            zoom: 2.,
            center: (200., 100.),
        };
        for (delta, center) in [
            ((0., 0.), (200., 100.)),
            ((-40., 0.), (220., 100.)),
            ((10_000., 0.), (50., 100.)),
            ((-10_000., 0.), (350., 100.)),
        ] {
            let mut view = View::Fit;
            view.pan_from(start, delta, IMAGE, WINDOW);
            assert_eq!(view.placed(IMAGE, WINDOW).center, center, "{delta:?}");
        }
    }

    #[test]
    fn readouts_and_wheel_steps() {
        for (zoom, text) in [(1., "100%"), (0.375, "38%"), (0.05, "5.0%"), (16., "1600%")] {
            assert_eq!(percent(zoom), text);
        }
        assert_eq!(wheel_factor(0.), 1.);
        assert!(wheel_factor(40.) > 1.2 && wheel_factor(-40.) < 0.9);
    }

    #[test]
    fn default_bindings_name_the_commands() {
        let keys = ViewerBindings::DEFAULT;
        for (key, key_char, nav) in [
            ("=", Some("+"), Some(Nav::ZoomIn)),
            ("+", None, Some(Nav::ZoomIn)),
            ("-", Some("-"), Some(Nav::ZoomOut)),
            ("0", Some("0"), Some(Nav::Fit)),
            ("1", None, Some(Nav::Actual)),
            ("a", Some("a"), None),
        ] {
            assert_eq!(keys.command(key, key_char), nav, "{key}");
        }
    }
}
