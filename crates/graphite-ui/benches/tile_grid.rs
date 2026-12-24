//! A scroll frame over 10,000 tiles: `cargo bench -p graphite-ui --bench tile_grid
//! --features test-support`. Prints the p50, p99 and max of the CPU time to lay
//! out, prepaint and paint one frame (no GPU), and the tiles and quads per frame,
//! beside the same frames of `ThumbnailGrid` as a reference. The wall clock is
//! shared with other builds, so rounds of both are interleaved and the quietest
//! round of each is reported.
//!
//! Then a panel of 50 headed sections of 40 tiles: opening it, from no state to
//! its settled second layout, and scrolling through it, as one sectioned grid
//! and as 50 grids in a scroll area.
//!
//! Last a held drag: picking the tiles up, and each move over another gap with
//! the frame it draws, for a few tiles and for 15,000; then with a box behind
//! every run of tiles, and a box pulled over the tiles.
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    ScrollHandle, StatefulInteractiveElement, Styled, TestAppContext, Window, div, point, px,
};
use graphite_ui::testing::{TestWindow, open_view};
use graphite_ui::{
    PanelHeader, ThumbnailGrid, ThumbnailGridState, ThumbnailItem, TileBacking, TileGrid,
    TileGridState, text, theme,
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
    boxed: bool,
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
                .on_reorder(|_, _, _, _| {})
                .when(self.boxed, |grid| {
                    grid.box_select()
                        .runs(|key| *key as usize / 7, |_| Some(TileBacking::Plain))
                })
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

#[derive(Default)]
struct Frames {
    times: Vec<Duration>,
    tiles: usize,
    quads: usize,
}

impl Frames {
    fn at(&self, p: f64) -> f64 {
        self.times[((self.times.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1e3
    }

    fn count(&mut self, host: &Entity<Sections>, win: &mut TestWindow<Sections>) {
        let tiles = host.read_with(win.app(), |host, cx| {
            host.grids
                .iter()
                .map(|grid| grid.read(cx).tiles_built())
                .sum()
        });
        self.tiles = self.tiles.max(tiles);
        self.quads = self.quads.max(win.painted_quads());
    }

    fn print(&self, name: &str) {
        println!(
            "{name}: p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms; up to {} tiles and {} quads",
            self.at(0.5),
            self.at(0.99),
            self.at(1.),
            self.tiles,
            self.quads,
        );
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
            boxed: false,
        }
    });
    let host = win.view().clone();
    let (tiles, thumbs) =
        win.update(|_, cx| (host.read(cx).tiles.clone(), host.read(cx).thumbs.clone()));
    win.draw();
    win.draw();
    let mut frames = Frames::default();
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

const SECTIONS: u32 = 50;
const SECTION_TILES: u32 = 40;
const OPENS: usize = 40;
const SECTION_ROUNDS: usize = 3;
const HEADING: f32 = 28.;
/// The height of a separate grid's eight rows of five captioned tiles.
const SECTION_ROWS: f32 = 8. * 72.;

type Key = (u32, u32);

struct Sections {
    /// One sectioned grid, or one plain grid per section.
    one: bool,
    grids: Vec<Entity<TileGridState<Key>>>,
    scroll: ScrollHandle,
}

impl Sections {
    fn open(&mut self, cx: &mut Context<Self>) {
        let keys = |section| (0..SECTION_TILES).map(|tile| (section, tile)).collect();
        let mut sections: Vec<Vec<Vec<Key>>> = (0..SECTIONS).map(|s| vec![keys(s)]).collect();
        if self.one {
            sections = vec![sections.concat()];
        }
        self.grids = sections
            .into_iter()
            .map(|sections| {
                let grid = cx.new(TileGridState::new);
                grid.update(cx, |state, cx| state.set_sections(sections, cx));
                grid
            })
            .collect();
        cx.notify();
    }
}

fn section_grid(id: impl Into<ElementId>, state: &Entity<TileGridState<Key>>) -> TileGrid<Key> {
    let p = theme::palette();
    TileGrid::new(id, state)
        .tile_size(40.)
        .multi_select()
        .tile(move |_, _| {
            div()
                .size_full()
                .border_1()
                .border_color(p.border)
                .into_any_element()
        })
        .label(|(_, tile)| format!("Symbol {}", tile + 1).into())
}

fn heading(section: u32) -> PanelHeader {
    PanelHeader::new(format!("Section {}", section + 1)).count(SECTION_TILES.to_string())
}

impl Render for Sections {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let panel = div().id("sections").w(px(300.)).h_full();
        if self.one {
            return panel
                .flex()
                .flex_col()
                .children(self.grids.first().map(|grid| {
                    section_grid("tiles", grid).headings(
                        HEADING,
                        |section| format!("Section {}", section + 1).into(),
                        |section, _, _| heading(section as u32),
                    )
                }));
        }
        panel
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(self.grids.iter().zip(0..).map(|(grid, section)| {
                div()
                    .flex()
                    .flex_col()
                    .h(px(HEADING + SECTION_ROWS))
                    .child(heading(section))
                    .child(section_grid(("section", section), grid))
            }))
    }
}

/// The times to open the panel, and to draw each frame of a scroll through it.
fn run_sections(one: bool) -> [Frames; 2] {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, move |_, _| Sections {
        one,
        grids: Vec::new(),
        scroll: ScrollHandle::new(),
    });
    let host = win.view().clone();
    let mut opening = Frames::default();
    let mut scrolling = Frames::default();
    for open in 0..OPENS + 2 {
        win.update(|_, cx| {
            host.update(cx, |host, cx| {
                host.grids.clear();
                cx.notify();
            })
        });
        win.draw();
        // A test window draws inside `update` until it settles: first layout, then the measured one.
        let start = Instant::now();
        win.update(|_, cx| host.update(cx, |host, cx| host.open(cx)));
        if open >= 2 {
            opening.times.push(start.elapsed());
            opening.count(&host, &mut win);
        }
    }
    for frame in 0..WARM_UP + FRAMES {
        win.update(|_, cx| {
            host.update(cx, |host, cx| {
                if one {
                    host.grids[0].update(cx, |state, cx| state.scroll_by(STEP, cx));
                } else {
                    let y = -STEP * frame as f32 % 20_000.;
                    host.scroll.set_offset(point(px(0.), px(y)));
                }
                cx.notify();
            })
        });
        let start = Instant::now();
        win.draw();
        if frame >= WARM_UP {
            scrolling.times.push(start.elapsed());
            scrolling.count(&host, &mut win);
        }
    }
    opening.times.sort();
    scrolling.times.sort();
    [opening, scrolling]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    One,
    All,
    OneOfRuns,
    Box,
}

/// The time the first move of a drag takes, and each move after it.
fn run_drag(variant: Variant, count: u32, held: Held) -> (Duration, Frames) {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, move |_, cx| {
        let tiles = cx.new(TileGridState::new);
        tiles.update(cx, |state, cx| {
            state.set_keys((0..count).collect(), cx);
            if held == Held::All {
                state.set_selection((0..count).collect(), cx);
            }
        });
        Host {
            tiles,
            thumbs: cx.new(ThumbnailGridState::new),
            variant,
            boxed: matches!(held, Held::OneOfRuns | Held::Box),
        }
    });
    let host = win.view().clone();
    let tiles = host.read_with(win.app(), |host, _| host.tiles.clone());
    win.draw();
    let gap = |at: usize| point(px(60. + 84. * (at % 12) as f32), px(300.));
    // Left of the first tile, or on it.
    let from = if held == Held::Box { 2. } else { 50. };
    win.pointer_down(point(px(from), px(50.)));
    let start = Instant::now();
    win.pointer_move_held(point(px(60.), px(50.)));
    let picked_up = start.elapsed();
    let selected = tiles.read_with(win.app(), |state, _| state.selected().len());
    assert_eq!((win.dragging(), selected > 0), (held != Held::Box, true));
    let mut frames = Frames::default();
    for frame in 0..WARM_UP + FRAMES {
        let start = Instant::now();
        win.pointer_move_held(gap(frame));
        if frame >= WARM_UP {
            frames.times.push(start.elapsed());
        }
    }
    frames.tiles = tiles.read_with(win.app(), |state, _| state.tiles_built());
    frames.quads = win.painted_quads();
    frames.times.sort();
    (picked_up, frames)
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
    println!(
        "{SECTIONS} sections of {SECTION_TILES} tiles, 300 px panel, T 4.2 ms, \
         quietest of {SECTION_ROUNDS} rounds"
    );
    let rounds: Vec<_> = (0..SECTION_ROUNDS)
        .map(|_| [false, true].map(run_sections))
        .collect();
    for (one, grids) in ["50 grids", "one sectioned grid"].iter().enumerate() {
        for (part, name) in ["open", "scroll"].iter().enumerate() {
            let quietest = rounds
                .iter()
                .map(|round| &round[one][part])
                .min_by(|a, b| a.at(0.5).total_cmp(&b.at(0.5)));
            quietest.unwrap().print(&format!("{name}, {grids}"));
        }
    }
    println!("a drag held over the full window, quietest of {ROUNDS} rounds");
    let drags = [
        (300, Held::One),
        (15_000, Held::One),
        (15_000, Held::All),
        (300, Held::OneOfRuns),
        (15_000, Held::OneOfRuns),
        (300, Held::Box),
        (15_000, Held::Box),
    ];
    let rounds: Vec<_> = (0..ROUNDS)
        .map(|_| drags.map(|(count, held)| run_drag(variants[3], count, held)))
        .collect();
    for (at, (count, held)) in drags.iter().enumerate() {
        let rounds = rounds.iter().map(|round| &round[at]);
        let picked_up = rounds.clone().map(|(time, _)| time).min().unwrap();
        let (_, frames) = rounds
            .min_by(|a, b| a.1.at(0.5).total_cmp(&b.1.at(0.5)))
            .unwrap();
        frames.print(&format!(
            "{held:?} of {count} tiles: picked up in {:.2} ms, each move",
            picked_up.as_secs_f64() * 1e3
        ));
    }
}
