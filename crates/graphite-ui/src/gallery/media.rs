//! Pictures: fit modes and states, an animation, the viewer and the grid. The
//! sample pictures are drawn and encoded here, so nothing ships as a file.
use super::{GalleryPage, sample, sample_group};
use crate::theme;
use crate::{
    self as ui, Fit, Image, ImageSource, ImageViewer, ImageViewerState, ThumbnailGrid,
    ThumbnailGridState, ThumbnailItem, text,
};
use gpui_kit::{AnyElement, AppContext, Context, Entity, ParentElement, Styled, div, px};
use image::{Delay, Frame, ImageFormat, Rgba, RgbaImage, codecs::gif::GifEncoder};
use std::collections::BTreeSet;
use std::io::Cursor;

const THUMBNAILS: usize = 240;
const THUMB_EDGE: u32 = 48;
const FRAMES: u32 = 12;
const PICTURE_WIDTH: u32 = 96;
const PICTURE_HEIGHT: u32 = 64;

pub struct Media {
    viewer: Entity<ImageViewerState>,
    grid: Entity<ThumbnailGridState>,
    picture: ImageSource,
    animation: ImageSource,
    thumbnails: Vec<ImageSource>,
}

fn encode(image: &RgbaImage) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, ImageFormat::Png)
        .expect("a PNG encodes into memory");
    bytes.into_inner()
}

/// A drafting-grid picture with a gradient, so zooming in shows hard pixels.
fn picture() -> RgbaImage {
    RgbaImage::from_fn(PICTURE_WIDTH, PICTURE_HEIGHT, |x, y| {
        let line = x % 16 == 0 || y % 16 == 0;
        let border = x == 0 || y == 0 || x == PICTURE_WIDTH - 1 || y == PICTURE_HEIGHT - 1;
        if border {
            Rgba([32, 38, 48, 255])
        } else if line {
            Rgba([255, 255, 255, 255])
        } else {
            let (u, v) = (x * 255 / PICTURE_WIDTH, y * 255 / PICTURE_HEIGHT);
            Rgba([
                40 + (u / 2) as u8,
                110 + (v / 3) as u8,
                200 - (u / 3) as u8,
                255,
            ])
        }
    })
}

/// A square that travels once around a tile, in `FRAMES` frames.
fn animation() -> Vec<u8> {
    let frames = (0..FRAMES).map(|step| {
        let edge = 64u32;
        let at = step * (edge - 16) / (FRAMES - 1);
        let image = RgbaImage::from_fn(edge, edge, |x, y| {
            if (at..at + 16).contains(&x) && (at..at + 16).contains(&y) {
                Rgba([255, 255, 255, 255])
            } else {
                Rgba([42, 103, 173, 255])
            }
        });
        Frame::from_parts(image, 0, 0, Delay::from_numer_denom_ms(120, 1))
    });
    let mut bytes = Vec::new();
    GifEncoder::new(&mut bytes)
        .encode_frames(frames)
        .expect("a GIF encodes into memory");
    bytes
}

fn thumbnail(index: usize) -> ImageSource {
    let hue = (index * 37 % 360) as f32;
    let shade = |offset: f32| ((hue + offset).to_radians().sin() * 0.5 + 0.5) * 160. + 60.;
    let colour = Rgba([shade(0.) as u8, shade(120.) as u8, shade(240.) as u8, 255]);
    let ratio = [1., 0.75, 1.33][index % 3];
    let (width, height) = match ratio {
        r if r < 1. => ((THUMB_EDGE as f32 * r) as u32, THUMB_EDGE),
        r if r > 1. => (THUMB_EDGE, (THUMB_EDGE as f32 / r) as u32),
        _ => (THUMB_EDGE, THUMB_EDGE),
    };
    let image = RgbaImage::from_fn(width, height, |x, y| {
        if (x + y) % 12 < 2 {
            Rgba([255, 255, 255, 255])
        } else {
            colour
        }
    });
    ImageSource::bytes(encode(&image))
}

impl Media {
    pub fn new(cx: &mut Context<GalleryPage>) -> Self {
        let grid = cx.new(ThumbnailGridState::new);
        grid.update(cx, |grid, cx| {
            grid.set_selection(BTreeSet::from([1, 2, 7]), cx)
        });
        cx.observe(&grid, |_, _, cx| cx.notify()).detach();
        Self {
            viewer: cx.new(ImageViewerState::new),
            grid,
            picture: ImageSource::bytes(encode(&picture())),
            animation: ImageSource::bytes(animation()),
            thumbnails: (0..THUMBNAILS).map(thumbnail).collect(),
        }
    }
}

impl GalleryPage {
    pub(super) fn media(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let media = &self.media;
        let (box_width, box_height) = (px(96.), px(96.));
        let captioned = |caption: &'static str, image: Image| {
            text::column()
                .gap(px(theme::metrics().s4))
                .child(image.w(box_width).h(box_height).bg(theme::palette().sunken))
                .child(text::small(caption))
        };
        let fits =
            sample_group("A 96 by 64 picture in a square box").child(super::wrap().children([
                captioned("Contain", Image::new("fit-contain", media.picture.clone())),
                captioned(
                    "Cover",
                    Image::new("fit-cover", media.picture.clone()).fit(Fit::Cover),
                ),
                captioned(
                    "Fill",
                    Image::new("fit-fill", media.picture.clone()).fit(Fit::Fill),
                ),
                captioned(
                    "Actual",
                    Image::new("fit-actual", media.picture.clone()).fit(Fit::Actual),
                ),
            ]));
        let states =
            sample_group("Loading, failed and nothing to show").child(super::wrap().children([
                captioned("Loading", Image::loading("state-loading")),
                captioned(
                    "Failed",
                    Image::new("state-failed", ImageSource::path("missing/sheet-a101.png")),
                ),
                captioned("Placeholder", Image::placeholder("state-none")),
            ]));
        let animated = sample_group("Animated GIF with its play and pause button")
            .child(
                super::wrap().children([
                    text::column()
                        .gap(px(theme::metrics().s4))
                        .child(
                            Image::new("anim-playing", media.animation.clone())
                                .controls()
                                .size(px(112.)),
                        )
                        .child(text::small("Plays")),
                    text::column()
                        .gap(px(theme::metrics().s4))
                        .child(
                            Image::new("anim-paused", media.animation.clone())
                                .controls()
                                .paused()
                                .size(px(112.)),
                        )
                        .child(text::small("Starts paused")),
                ]),
            )
            .child(text::hint(
                "Reduced motion starts every animation paused; pressing play is the user's choice.",
            ));

        let selected = self.media.grid.read(cx).selection().len();
        let items = media.thumbnails.clone();
        // The part of the first sheet on show elsewhere; the fourth is not drawn yet.
        let shown = || {
            let inset = px(theme::metrics().s12);
            div()
                .absolute()
                .left(inset)
                .top(inset)
                .right(inset)
                .bottom(inset * 2.)
                .border_1()
                .border_color(theme::palette().accent)
        };
        let grid = ThumbnailGrid::new("thumbnails", &media.grid, THUMBNAILS, move |ix| {
            let item = match ix {
                0 => ThumbnailItem::new(items[ix].clone()).overlay(shown()),
                3 => ThumbnailItem::pending(),
                _ => ThumbnailItem::new(items[ix].clone()),
            };
            item.caption(format!("Sheet {:03}", ix + 1))
        })
        .size(72.)
        .captions();
        let viewer = ImageViewer::new("viewer", &media.viewer, media.picture.clone()).h(px(300.));
        let grid = sample_group("240 thumbnails, decoded as they scroll into view")
            .child(
                text::row()
                    .child(text::small(format!("{selected} selected")))
                    .child(text::spacer())
                    .child(text::small("Click, Ctrl and Shift click, arrow keys")),
            )
            .child(ui::panel().h(px(280.)).child(grid));

        (
            vec![
                sample("Image: fit modes", fits),
                sample("Image: states", states),
                sample("Image: animation", animated),
            ],
            vec![
                sample(
                    "ImageViewer",
                    sample_group("Wheel zooms, drag pans, + - 0 1 on the keyboard")
                        .child(ui::panel().child(viewer)),
                ),
                sample("ThumbnailGrid", grid),
            ],
        )
    }
}
