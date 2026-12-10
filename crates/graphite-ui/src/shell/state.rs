//! The state an application saves between runs. It never names a file: the
//! application decides where the JSON goes.
use gpui_kit::base::dock::DockAreaState;
use gpui_kit::{App, Bounds, Pixels, Window, WindowBounds, WindowOptions, point, px, size};
use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;
/// A window restored smaller than this is hard to get back from.
const MIN_WIDTH: f32 = 480.;
const MIN_HEIGHT: f32 = 320.;

/// Window bounds, the maximised flag, the display and the dock layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub version: u32,
    pub window: WindowState,
    pub dock: Option<DockAreaState>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            version: VERSION,
            window: WindowState::default(),
            dock: None,
        }
    }
}

/// The restore bounds of the window (its size when not maximised) and the
/// display it was on, named by the platform's stable identifier.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximised: bool,
    pub display: Option<String>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: 0.,
            y: 0.,
            width: 1280.,
            height: 800.,
            maximised: false,
            display: None,
        }
    }
}

/// A display as the platform lists it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DisplayInfo {
    pub id: String,
    pub bounds: Bounds<Pixels>,
}

/// Where the window opens, after the saved display was checked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placement {
    pub bounds: WindowBounds,
    pub display: Option<String>,
}

impl AppState {
    /// The window as it is now and `dock`, which comes from [`Shell::dump`](super::Shell::dump).
    pub fn capture(window: &Window, dock: Option<DockAreaState>, cx: &App) -> Self {
        Self {
            version: VERSION,
            window: WindowState::capture(window, cx),
            dock,
        }
    }

    /// `base` with the saved bounds and display, to open the first window. A
    /// display that is gone, or a window that would be off screen, opens
    /// centred on the primary display instead.
    pub fn window_options(&self, base: WindowOptions, cx: &App) -> WindowOptions {
        let displays = displays(cx);
        let placement = self.window.place(&displays);
        let display_id = placement.display.and_then(|wanted| {
            cx.displays()
                .iter()
                .find(|d| d.uuid().is_ok_and(|uuid| uuid.to_string() == wanted))
                .map(|d| d.id())
        });
        WindowOptions {
            window_bounds: Some(placement.bounds),
            display_id,
            ..base
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// Reads saved state. State saved by another version, whose layout this
    /// one could misread, is an error that says so; start from
    /// [`AppState::default`] then.
    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        let state: Self = serde_json::from_str(json)?;
        if state.version != VERSION {
            return Err(serde::de::Error::custom(format!(
                "state version {} is not {VERSION}; using the defaults",
                state.version
            )));
        }
        Ok(state)
    }
}

fn displays(cx: &App) -> Vec<DisplayInfo> {
    let primary = cx.primary_display().map(|d| d.id());
    let mut all: Vec<_> = cx
        .displays()
        .iter()
        .filter_map(|d| {
            Some((
                Some(d.id()) == primary,
                DisplayInfo {
                    id: d.uuid().ok()?.to_string(),
                    bounds: d.bounds(),
                },
            ))
        })
        .collect();
    all.sort_by_key(|(is_primary, _)| !is_primary);
    all.into_iter().map(|(_, display)| display).collect()
}

impl WindowState {
    pub fn capture(window: &Window, cx: &App) -> Self {
        let bounds = window.window_bounds();
        let rect = bounds.get_bounds();
        Self {
            x: rect.origin.x.into(),
            y: rect.origin.y.into(),
            width: rect.size.width.into(),
            height: rect.size.height.into(),
            maximised: !matches!(bounds, WindowBounds::Windowed(_)),
            display: window
                .display(cx)
                .and_then(|d| d.uuid().ok())
                .map(|uuid| uuid.to_string()),
        }
    }

    /// `displays` lists the primary display first. With none (a headless run)
    /// the saved bounds stand.
    pub(crate) fn place(&self, displays: &[DisplayInfo]) -> Placement {
        let rect =
            |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let wrap = |bounds| match self.maximised {
            true => WindowBounds::Maximized(bounds),
            false => WindowBounds::Windowed(bounds),
        };
        let Some(primary) = displays.first() else {
            let saved = rect(self.x, self.y, self.width, self.height);
            return Placement {
                bounds: wrap(saved),
                display: self.display.clone(),
            };
        };
        let home = self
            .display
            .as_ref()
            .and_then(|id| displays.iter().find(|d| &d.id == id));
        let target = home.unwrap_or(primary);
        let (left, top) = (
            f32::from(target.bounds.origin.x),
            f32::from(target.bounds.origin.y),
        );
        let (full_w, full_h) = (
            f32::from(target.bounds.size.width),
            f32::from(target.bounds.size.height),
        );
        let width = self.width.max(MIN_WIDTH).min(full_w);
        let height = self.height.max(MIN_HEIGHT).min(full_h);
        // A display that is still there keeps the position, pulled back in
        // if it is now off screen; one that is gone centres on the primary.
        let (x, y) = match home {
            Some(_) => (
                self.x.max(left).min(left + full_w - width),
                self.y.max(top).min(top + full_h - height),
            ),
            None => (left + (full_w - width) / 2., top + (full_h - height) / 2.),
        };
        Placement {
            bounds: wrap(rect(x, y, width, height)),
            display: Some(target.id.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: &str, x: f32, y: f32, w: f32, h: f32) -> DisplayInfo {
        DisplayInfo {
            id: id.into(),
            bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
        }
    }

    fn window(display: &str, x: f32, y: f32, w: f32, h: f32) -> WindowState {
        WindowState {
            x,
            y,
            width: w,
            height: h,
            maximised: false,
            display: Some(display.into()),
        }
    }

    #[test]
    fn state_survives_json() {
        let state = AppState {
            window: WindowState {
                maximised: true,
                ..window("a", 40., 30., 900., 600.)
            },
            dock: Some(DockAreaState::default()),
            ..AppState::default()
        };
        let back = AppState::from_json(&state.to_json().unwrap()).unwrap();
        assert_eq!(back, state);
        for (version, read) in [(VERSION, true), (VERSION + 1, false), (0, false)] {
            let json = AppState {
                version,
                ..AppState::default()
            }
            .to_json()
            .unwrap();
            assert_eq!(
                AppState::from_json(&json).is_ok(),
                read,
                "version {version}"
            );
        }
    }

    #[test]
    fn a_window_is_placed_on_a_display_that_exists() {
        let main = display("main", 0., 0., 1920., 1080.);
        let side = display("side", 1920., 0., 1280., 1024.);
        // (saved window, displays primary first, expected x, y, width, height, display)
        let cases = [
            (
                window("side", 2000., 100., 800., 600.),
                vec![main.clone(), side.clone()],
                (2000., 100., 800., 600., "side"),
            ),
            // The display is gone: centred on the primary.
            (
                window("side", 2000., 100., 800., 600.),
                vec![main.clone()],
                (560., 240., 800., 600., "main"),
            ),
            // The display shrank and the window is now off it: pulled back in.
            (
                window("side", 3000., 900., 800., 600.),
                vec![main.clone(), side.clone()],
                (2400., 424., 800., 600., "side"),
            ),
            // Larger than the only display: shrunk to fit.
            (
                window("main", 0., 0., 5000., 4000.),
                vec![main.clone()],
                (0., 0., 1920., 1080., "main"),
            ),
            // Never saved on a display: the primary.
            (
                WindowState::default(),
                vec![main.clone()],
                (320., 140., 1280., 800., "main"),
            ),
        ];
        for (saved, displays, (x, y, w, h, on)) in cases {
            let placed = saved.place(&displays);
            let want = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
            assert_eq!(placed.bounds, WindowBounds::Windowed(want), "{saved:?}");
            assert_eq!(placed.display.as_deref(), Some(on));
        }
    }

    #[test]
    fn without_displays_the_saved_bounds_stand() {
        let saved = window("gone", 10., 20., 700., 500.);
        let placed = saved.place(&[]);
        let want = Bounds::new(point(px(10.), px(20.)), size(px(700.), px(500.)));
        assert_eq!(placed.bounds, WindowBounds::Windowed(want));
    }

    #[test]
    fn maximised_keeps_its_restore_bounds() {
        let saved = WindowState {
            maximised: true,
            ..window("main", 100., 100., 800., 600.)
        };
        let placed = saved.place(&[display("main", 0., 0., 1920., 1080.)]);
        assert!(matches!(placed.bounds, WindowBounds::Maximized(_)));
    }
}
