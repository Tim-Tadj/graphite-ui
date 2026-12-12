//! A scroll frame over 10,000 tiles: `cargo bench -p graphite-ui --bench tile_grid
//! --features test-support`. Prints the p50, p99 and max of the CPU time to lay
//! out, prepaint and paint one frame (no GPU), and the tiles and quads per frame,
//! beside the same frames of `ThumbnailGrid` as a reference. The wall clock is
//! shared with other builds, so rounds of both are interleaved and the quietest
//! round of each is reported.
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    Window, div, px,
};
use graphite_ui::testing::open_view;
use graphite_ui::{
    ThumbnailGrid, ThumbnailGridState, ThumbnailItem, TileGrid, TileGridState, text, theme,
};
use std::time::{Duration, Instant};

const TILES: u32 = 10_000;
const FRAMES: usize = 400;
/// Frames drawn first and not counted, while glyphs and text layouts are cold.
const WARM_UP: usize = 60;
const ROUNDS: usize = 5;
/// One wheel notch.
const STEP: f32 = 120.;

#[derive(Clone, Copy)]
struct Variant {
    name: &'static str,
    /// A panel this wide, or the whole window.
    width: Option<f32>,
    captions: bool,
    /// Draw `ThumbnailGrid` instead.
    reference: bool,
}

struct Host {
    tiles: Entity<TileGridState<u32>>,
    thumbs: Entity<ThumbnailGridState>,
    variant: Variant,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let Variant {
            width,
            captions,
            reference,
            ..
        } = self.variant;
        let grid = if reference {
            ThumbnailGrid::new("thumbs", &self.thumbs, TILES as usize, |ix| {
                ThumbnailItem::pending().caption(format!("Sheet {}", ix + 1))
            })
            .size(72.)
            .captions()
            .into_any_element()
        } else {
            let grid = TileGrid::new("tiles", &self.tiles)
                .tile_size(72.)
                .multi_select()
                .tile(move |key, _| {
                    div()
                        .size_full()
                        .border_1()
                        .border_color(p.border)
                        .bg(p.surface)
                        .child(div().m(px(8.)).h(px(2.)).bg(p.border_strong))
                        .child(text::small(format!("{:04}", key + 1)))
                        .into_any_element()
                });
            if captions {
                grid.label(|key| format!("Sheet {}", key + 1).into())
            } else {
                grid
            }
            .into_any_element()
        };
        div()
            .h_full()
            .when_some(width, |root, width| root.w(px(width)))
            .when(width.is_none(), |root| root.w_full())
            .flex()
            .flex_col()
            .child(grid)
    }
}

struct Frames {
    times: Vec<Duration>,
    tiles: usize,
    quads: usize,
}

impl Frames {
    fn at(&self, p: f64) -> f64 {
        self.times[((self.times.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1e3
    }
}

fn run(variant: Variant) -> Frames {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, move |_, cx| {
        let tiles = cx.new(TileGridState::new);
        tiles.update(cx, |state, cx| state.set_keys((0..TILES).collect(), cx));
        Host {
            tiles,
            thumbs: cx.new(ThumbnailGridState::new),
            variant,
        }
    });
    let host = win.view().clone();
    let (tiles, thumbs) =
        win.update(|_, cx| (host.read(cx).tiles.clone(), host.read(cx).thumbs.clone()));
    win.draw();
    win.draw();
    let mut frames = Frames {
        times: Vec::with_capacity(FRAMES),
        tiles: 0,
        quads: 0,
    };
    for frame in 0..WARM_UP + FRAMES {
        win.update(|_, cx| {
            if variant.reference {
                thumbs.update(cx, |state, cx| state.scroll_to(frame * 12 + 60, cx));
            } else {
                tiles.update(cx, |state, cx| state.scroll_by(STEP, cx));
            }
        });
        let start = Instant::now();
        win.draw();
        if frame < WARM_UP {
            continue;
        }
        frames.times.push(start.elapsed());
        frames.tiles = frames
            .tiles
            .max(tiles.read_with(win.app(), |state, _| state.tiles_built()));
        frames.quads = frames.quads.max(win.painted_quads());
    }
    frames.times.sort();
    frames
}

fn main() {
    let variants = [
        Variant {
            name: "TileGrid, 300 px panel, captions",
            width: Some(300.),
            captions: true,
            reference: false,
        },
        Variant {
            name: "TileGrid, 300 px panel, no captions",
            width: Some(300.),
            captions: false,
            reference: false,
        },
        Variant {
            name: "ThumbnailGrid, 300 px panel, captions (reference)",
            width: Some(300.),
            captions: true,
            reference: true,
        },
        Variant {
            name: "TileGrid, full 1920x1080 window, captions",
            width: None,
            captions: true,
            reference: false,
        },
    ];
    let mut best: Vec<Option<Frames>> = variants.iter().map(|_| None).collect();
    for _ in 0..ROUNDS {
        for (variant, best) in variants.iter().zip(&mut best) {
            let round = run(*variant);
            if best
                .as_ref()
                .is_none_or(|known| round.at(0.5) < known.at(0.5))
            {
                *best = Some(round);
            }
        }
    }
    println!("{TILES} tiles, {FRAMES} scroll frames, quietest of {ROUNDS} rounds");
    for (variant, frames) in variants.iter().zip(best.iter().flatten()) {
        let tiles = if variant.reference {
            String::new()
        } else {
            format!("{} tiles and ", frames.tiles)
        };
        println!(
            "{}: p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms; up to {tiles}{} quads per frame",
            variant.name,
            frames.at(0.5),
            frames.at(0.99),
            frames.at(1.),
            frames.quads,
        );
    }
}
