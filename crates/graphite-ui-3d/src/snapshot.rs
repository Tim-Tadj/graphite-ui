//! Snapshots: a rested plan drawn at any size, in tiles the renderer can
//! hold, and optionally composited with the overlays drawn from their data,
//! since GPUI cannot render elements into an image.
use crate::camera::Camera;
use crate::cube::{self, Turned};
use crate::overlay::short;
use crate::plan::DrawList;
use crate::render::{Cancel, RenderRequest, RenderSettings, Renderer};
use crate::scene::{Legend, Rgb};
use glam::DVec2;
use graphite_ui_view::{Quality, RenderBackend};
use image::{Rgba, RgbaImage};
use std::sync::{Arc, Mutex, PoisonError};

/// The largest tile a snapshot asks a renderer for.
const TILE: u32 = 2048;
const GLYPH: [u32; 2] = [5, 7];

/// What a snapshot shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnapshotContent {
    /// The 3D frame alone.
    #[default]
    Frame,
    /// The frame with the legend, scale bar and view cube drawn in.
    Composited,
}

/// An image of a viewport, with what drew it and what it left out.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub image: RgbaImage,
    pub backend: RenderBackend,
    pub quality: Quality,
    /// Overlays and options it could not include.
    pub left_out: Vec<String>,
}

/// What composited overlays read, captured on the UI thread.
#[derive(Clone, Debug)]
pub(crate) struct Overlays {
    pub(crate) legend: Option<Legend>,
    /// The bar's length in world units and pixels, and its label.
    pub(crate) scale_bar: Option<(f64, String)>,
    pub(crate) cube: Option<CubeOverlay>,
    pub(crate) ink: Rgb,
    pub(crate) card: Rgb,
}

/// The view cube as the viewport shows it: turned with the camera, faces
/// shaded by how far they face the eye, labelled.
#[derive(Clone, Debug)]
pub(crate) struct CubeOverlay {
    pub(crate) camera: Camera,
    /// For +X, -X, +Y, -Y, +Z and -Z.
    pub(crate) labels: [String; 6],
    pub(crate) edge: Rgb,
}

/// Draws `list` tile by tile into one image.
pub(crate) fn render(
    renderer: &Mutex<Box<dyn Renderer>>,
    list: Arc<DrawList>,
    settings: RenderSettings,
    region: [u32; 4],
    cancel: &Cancel,
) -> Option<(RgbaImage, Quality, RenderBackend)> {
    tiled(renderer, list, settings, region, cancel, TILE)
}

/// As [`render`], in tiles at most `tile` a side. Each tile is drawn with
/// a margin as wide as the outline and eye-dome shading reach, inside the
/// frame, so that what they read across a tile's edge is there.
fn tiled(
    renderer: &Mutex<Box<dyn Renderer>>,
    list: Arc<DrawList>,
    settings: RenderSettings,
    [left, top, width, height]: [u32; 4],
    cancel: &Cancel,
    tile: u32,
) -> Option<(RgbaImage, Quality, RenderBackend)> {
    let mut renderer = renderer.lock().unwrap_or_else(PoisonError::into_inner);
    let mut image = RgbaImage::new(width, height);
    let mut quality = Quality::default();
    let scale = list.view.scale;
    let dome = (settings.eye_dome).map_or(0, |dome| (dome.radius * scale).max(1.).ceil() as u32);
    let margin = (settings.highlight.reach(scale) as u32 + dome).next_multiple_of(4);
    let step = tile.saturating_sub(2 * margin).max(1);
    let frame = [list.view.width, list.view.height];
    for y in (0..height).step_by(step as usize) {
        for x in (0..width).step_by(step as usize) {
            let inner = [left + x, top + y];
            let size = [step.min(width - x), step.min(height - y)];
            let from = inner.map(|at| at.saturating_sub(margin));
            let to: [u32; 2] = std::array::from_fn(|axis| {
                let end = inner[axis] + size[axis];
                (end + margin).min(frame[axis].max(end))
            });
            let request = RenderRequest {
                offset: from,
                width: to[0] - from[0],
                height: to[1] - from[1],
                ..RenderRequest::new(list.clone(), settings)
            };
            let frame = renderer.render(&request, cancel)?;
            let skip = [inner[0] - from[0], inner[1] - from[1]];
            for row in 0..size[1] {
                for column in 0..size[0] {
                    let at = ((row + skip[1]) * frame.width + column + skip[0]) as usize * 4;
                    let pixel = &frame.bgra[at..at + 4];
                    let rgba = Rgba([pixel[2], pixel[1], pixel[0], pixel[3]]);
                    image.put_pixel(x + column, y + row, rgba);
                }
            }
            for degradation in frame.quality.0 {
                if !quality.0.contains(&degradation) {
                    quality.0.push(degradation);
                }
            }
            renderer.recycle(frame.picks);
        }
    }
    Some((image, quality, renderer.backend()))
}

/// Draws the overlays over `image` at `scale` image pixels per logical
/// pixel, in the corners the viewport shows them in.
pub(crate) fn composite(image: &mut RgbaImage, overlays: &Overlays, scale: f32) {
    let mut canvas = Canvas { image, scale };
    let (width, height) = (canvas.width(), canvas.height());
    let margin = 8.;
    if let Some(legend) = &overlays.legend {
        let (bar, low, high) = (144., short(legend.range[0]), short(legend.range[1]));
        let card = [margin, height - margin - 50., bar + 16., 50.];
        canvas.fill(card, overlays.card, 0.9);
        canvas.text(&legend.title, card[0] + 8., card[1] + 6., overlays.ink);
        for step in 0..bar as u32 {
            let color = legend.ramp.color(step as f32 / (bar - 1.));
            canvas.fill(
                [card[0] + 8. + step as f32, card[1] + 20., 1., 8.],
                color,
                1.,
            );
        }
        canvas.text(&low, card[0] + 8., card[1] + 34., overlays.ink);
        let right = card[0] + 8. + bar - canvas.text_width(&high);
        canvas.text(&high, right, card[1] + 34., overlays.ink);
    }
    if let Some((pixels, label)) = &overlays.scale_bar {
        let pixels = *pixels as f32;
        let card = [
            width - margin - pixels - 16.,
            height - margin - 34.,
            pixels + 16.,
            34.,
        ];
        canvas.fill(card, overlays.card, 0.9);
        canvas.fill([card[0] + 8., card[1] + 24., pixels, 2.], overlays.ink, 1.);
        for end in [card[0] + 8., card[0] + 6. + pixels] {
            canvas.fill([end, card[1] + 18., 2., 8.], overlays.ink, 1.);
        }
        let x = card[0] + 8. + (pixels - canvas.text_width(label)) / 2.;
        canvas.text(label, x, card[1] + 6., overlays.ink);
    }
    if let Some(cube) = &overlays.cube {
        let turned = Turned::new(&cube.camera);
        let corner = [width - margin - cube::SIZE, margin];
        let to = |v: DVec2| [corner[0] + v.x as f32, corner[1] + v.y as f32];
        for (_, n, a, b) in turned.faces() {
            let shade = 0.4 + 0.6 * n.dot(turned.toward) as f32;
            let face = mix(overlays.card, cube.edge, 1. - shade);
            let whole = turned.quad((n, a, b), [-1., 1.], [-1., 1.]).map(to);
            canvas.polygon(&whole, cube.edge);
            let inner = turned.quad((n, a, b), [-0.96, 0.96], [-0.96, 0.96]).map(to);
            canvas.polygon(&inner, face);
        }
        for (i, n, ..) in turned.faces() {
            if n.dot(turned.toward) > 0.35 {
                let [x, y] = to(turned.screen(n));
                let label = &cube.labels[i];
                let left = x - canvas.text_width(label) / 2.;
                canvas.text(label, left, y - 3.5, overlays.ink);
            }
        }
    }
}

/// `a` with `t` of `b` mixed in.
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (f32::from(a[i]) * (1. - t) + f32::from(b[i]) * t).round() as u8)
}

/// Drawing in logical pixels onto an image.
struct Canvas<'a> {
    image: &'a mut RgbaImage,
    scale: f32,
}

impl Canvas<'_> {
    fn width(&self) -> f32 {
        self.image.width() as f32 / self.scale
    }
    fn height(&self) -> f32 {
        self.image.height() as f32 / self.scale
    }
    fn blend(&mut self, x: i64, y: i64, color: Rgb, alpha: f32) {
        let inside =
            x >= 0 && y >= 0 && x < self.image.width().into() && y < self.image.height().into();
        if !inside {
            return;
        }
        // Straight alpha: over a clear pixel the colour is the overlay's own.
        let pixel = self.image.get_pixel_mut(x as u32, y as u32);
        let below = f32::from(pixel[3]) / 255. * (1. - alpha);
        let total = alpha + below;
        for channel in 0..3 {
            let (under, over) = (f32::from(pixel[channel]), f32::from(color[channel]));
            pixel[channel] = ((over * alpha + under * below) / total.max(1e-6)).round() as u8;
        }
        pixel[3] = (total * 255.).round() as u8;
    }
    fn fill(&mut self, [x, y, width, height]: [f32; 4], color: Rgb, alpha: f32) {
        let s = self.scale;
        let (left, top) = ((x * s).round() as i64, (y * s).round() as i64);
        let (right, bottom) = (
            ((x + width) * s).round() as i64,
            ((y + height) * s).round() as i64,
        );
        for row in top..bottom.max(top + 1) {
            for column in left..right.max(left + 1) {
                self.blend(column, row, color, alpha);
            }
        }
    }
    /// Fills a convex polygon, sampling each pixel's centre.
    fn polygon(&mut self, corners: &[[f32; 2]], color: Rgb) {
        let s = self.scale;
        let corners: Vec<[f32; 2]> = corners.iter().map(|[x, y]| [x * s, y * s]).collect();
        let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
        for c in &corners {
            for axis in 0..2 {
                low[axis] = low[axis].min(c[axis]);
                high[axis] = high[axis].max(c[axis]);
            }
        }
        let n = corners.len();
        let inside = |x: f32, y: f32| {
            let sides = (0..n).map(|i| {
                let (a, b) = (corners[i], corners[(i + 1) % n]);
                (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
            });
            let (mut positive, mut negative) = (false, false);
            for side in sides {
                positive |= side > 0.;
                negative |= side < 0.;
            }
            !(positive && negative)
        };
        for y in low[1].floor() as i64..high[1].ceil() as i64 {
            for x in low[0].floor() as i64..high[0].ceil() as i64 {
                if inside(x as f32 + 0.5, y as f32 + 0.5) {
                    self.blend(x, y, color, 1.);
                }
            }
        }
    }
    fn text_width(&self, text: &str) -> f32 {
        text.chars().count() as f32 * (GLYPH[0] + 1) as f32
    }
    /// Text in a 5 by 7 pixel font, scaled with the image.
    fn text(&mut self, text: &str, x: f32, y: f32, color: Rgb) {
        for (index, letter) in text.chars().enumerate() {
            let rows = glyph(letter);
            let left = x + index as f32 * (GLYPH[0] + 1) as f32;
            for (row, bits) in rows.iter().enumerate() {
                for column in 0..GLYPH[0] {
                    if bits >> (GLYPH[0] - 1 - column) & 1 == 1 {
                        let cell = [left + column as f32, y + row as f32, 1., 1.];
                        self.fill(cell, color, 1.);
                    }
                }
            }
        }
    }
}

/// The rows of a letter, its leftmost pixel in the fifth bit; lower case is
/// drawn as upper case and anything unknown as a box.
fn glyph(letter: char) -> [u8; 7] {
    match letter.to_ascii_uppercase() {
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [31, 2, 4, 2, 1, 17, 14],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 30, 1, 1, 17, 14],
        '6' => [6, 8, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 2, 12],
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [28, 18, 17, 17, 17, 18, 28],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [14, 17, 16, 23, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 17, 25, 21, 19, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 17, 10, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        ',' => [0, 0, 0, 0, 12, 4, 8],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        ':' => [0, 12, 12, 0, 12, 12, 0],
        '%' => [24, 25, 2, 4, 8, 19, 3],
        '/' => [0, 1, 2, 4, 8, 16, 0],
        '(' => [2, 4, 8, 8, 8, 4, 2],
        ')' => [8, 4, 2, 2, 2, 4, 8],
        '_' => [0, 0, 0, 0, 0, 0, 31],
        ' ' => [0; 7],
        _ => [31, 17, 17, 17, 17, 17, 31],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{Camera, Projection};
    use crate::scene::{ColorBy, Layer, PointStyle, Ramp, Scene};
    use crate::software::SoftwareRenderer;
    use glam::DVec3;

    #[test]
    fn tiles_join_into_the_frame_a_single_render_draws_and_overlays_land_on_it() {
        let points: Vec<DVec3> = (0..400)
            .map(|i| DVec3::new((i % 20) as f64, (i / 20) as f64, (i % 7) as f64))
            .collect();
        let style = PointStyle {
            color: ColorBy::Height {
                ramp: Ramp::Turbo,
                range: None,
            },
            size: 6.,
        };
        let mut scene = Scene::new().with(Layer::points(
            "p",
            crate::PointCloud::from_world(&points),
            style,
        ));
        // Selected points are outlined, which tiles must not cut.
        let mut selection = crate::SelectionSet::new();
        selection.insert(crate::LayerId(1), (0..400).step_by(3));
        scene.set_selection(selection);
        let mut camera = Camera {
            projection: Projection::Orthographic,
            ..Camera::default()
        };
        let bounds = scene.bounds();
        let size = (TILE + 300, 500);
        camera.fit(
            bounds.center(),
            bounds.radius(),
            glam::DVec2::new(size.0.into(), size.1.into()),
        );
        let list = crate::plan::rested(&scene, camera, size);
        let renderer: Mutex<Box<dyn Renderer>> =
            Mutex::new(Box::new(SoftwareRenderer::with_threads(2)));
        let settings = RenderSettings::new([250, 250, 250], Some(crate::EyeDome::default()));
        let cancel = Cancel::default();
        let whole = renderer
            .lock()
            .unwrap()
            .render(&RenderRequest::new(list.clone(), settings), &cancel)
            .unwrap();
        let region = [0, 0, size.0, size.1];
        let mut tiled = None;
        for side in [TILE, 61] {
            let (image, ..) =
                super::tiled(&renderer, list.clone(), settings, region, &cancel, side).unwrap();
            let differ = image
                .pixels()
                .zip(whole.bgra.chunks_exact(4))
                .filter(|(a, b)| [a[0], a[1], a[2]] != [b[2], b[1], b[0]])
                .count();
            assert_eq!(differ, 0, "tiles of {side} agree with one frame");
            tiled = Some(image);
        }
        let tiled = tiled.expect("tiled");
        let (part, ..) = render(&renderer, list, settings, [100, 50, 40, 30], &cancel).unwrap();
        assert_eq!(part.get_pixel(5, 5), tiled.get_pixel(105, 55));

        let mut image = tiled.clone();
        let overlays = Overlays {
            legend: scene.legend(),
            scale_bar: Some((80., "20 m".into())),
            cube: Some(CubeOverlay {
                camera,
                labels: ["Right", "Left", "Back", "Front", "Top", "Bottom"].map(String::from),
                edge: [120, 120, 120],
            }),
            ink: [0, 0, 0],
            card: [255, 255, 255],
        };
        composite(&mut image, &overlays, 2.);
        let changed = image
            .pixels()
            .zip(tiled.pixels())
            .filter(|(a, b)| a != b)
            .count();
        assert!(changed > 1000, "{changed} pixels changed");
    }
}
