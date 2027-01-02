//! Tiles: a reorderable grid of drawing sheets with badges and a context menu,
//! a ten-thousand-tile grid that builds only the rows in view, and sets of
//! symbols under headings, as a grid and as a strip, and pages boxed by file.
use super::{GalleryPage, sample, sample_group};
use crate::theme::{self, Tone, palette};
use crate::{
    self as ui, Badge, Corner, FileTypes, Glyph, IconButton, Menu, MenuItem, PanelHeader,
    TileBacking, TileDrop, TileGrid, TileGridState, TilePlace, reorder, text, tile_placeholder,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, SharedString, Styled,
    div, px,
};
use std::collections::BTreeSet;

const SHEETS: u32 = 120;
const HUGE: u32 = 10_000;
/// Every this many sheets one has no picture yet.
const LOADING: u32 = 7;
/// Every this many sheets one is revised.
const REVISED: u32 = 5;

/// Each set's name and symbols; a symbol may be in two sets.
const SETS: [(&str, &[usize]); 6] = [
    ("Recent", &[4, 8, 0]),
    ("Markers", &[0, 1, 2, 3, 4, 5, 6]),
    ("Empty set", &[]),
    ("Openings", &[7, 8, 9]),
    ("Safety", &[10, 11]),
    ("Annotation", &[2, 5, 6, 0, 3]),
];
const SYMBOLS: [&str; 12] = [
    "Section marker",
    "Grid bubble",
    "North arrow",
    "Break line",
    "Revision cloud",
    "Elevation marker",
    "Match line",
    "Single swing door",
    "Double swing door with side lights",
    "Sliding window",
    "Fire extinguisher cabinet",
    "Exit sign",
];
/// The pages of each file; the second file is chosen, the third has no box.
const FILES: [usize; 4] = [5, 9, 4, 8];
const STRIP_HEADING: f32 = 96.;

/// A symbol in a set, so that one symbol in two sets is two tiles.
type Symbol = (usize, usize);

pub struct Tiles {
    sheets: Entity<TileGridState<u32>>,
    huge: Entity<TileGridState<u32>>,
    sets: Vec<Vec<usize>>,
    closed: BTreeSet<usize>,
    symbols: [Entity<TileGridState<Symbol>>; 2],
    pages: Entity<TileGridState<u32>>,
    /// The file each page is in.
    files: Vec<usize>,
}

impl Tiles {
    pub fn new(cx: &mut Context<GalleryPage>) -> Self {
        let sheets = cx.new(TileGridState::new);
        sheets.update(cx, |state, cx| {
            state.set_keys((0..SHEETS).collect(), cx);
            state.set_selection(BTreeSet::from([2, 3, 8]), cx);
        });
        let huge = cx.new(TileGridState::new);
        huge.update(cx, |state, cx| state.set_keys((0..HUGE).collect(), cx));
        cx.observe(&sheets, |_, _, cx| cx.notify()).detach();
        let files: Vec<usize> = (0..FILES.len())
            .flat_map(|file| vec![file; FILES[file]])
            .collect();
        let pages = cx.new(TileGridState::new);
        pages.update(cx, |state, cx| {
            state.set_keys((0..files.len() as u32).collect(), cx)
        });
        let tiles = Self {
            sheets,
            huge,
            sets: SETS.iter().map(|(_, symbols)| symbols.to_vec()).collect(),
            closed: BTreeSet::from([4]),
            symbols: [(); 2].map(|()| cx.new(TileGridState::new)),
            pages,
            files,
        };
        tiles.show_sets(cx);
        tiles
    }

    fn show_sets(&self, cx: &mut Context<GalleryPage>) {
        let shown = |(set, symbols): (usize, &Vec<usize>)| {
            let open = !self.closed.contains(&set);
            let symbols = symbols.iter().filter(|_| open);
            symbols.map(|symbol| (set, *symbol)).collect()
        };
        let sections: Vec<Vec<Symbol>> = self.sets.iter().enumerate().map(shown).collect();
        for state in &self.symbols {
            state.update(cx, |state, cx| state.set_sections(sections.clone(), cx));
        }
        cx.notify();
    }

    /// The pages join the file on the side they land on.
    fn drop_pages(&mut self, moved: &[u32], at: TileDrop, cx: &mut Context<GalleryPage>) {
        let pages = self.pages.read(cx);
        let Some(beside) = pages.tile_beside(at) else {
            return;
        };
        let file = self.files[pages.keys()[beside] as usize];
        for page in land(&self.pages, moved, at, cx) {
            self.files
                .resize(self.files.len().max(page as usize + 1), file);
            self.files[page as usize] = file;
        }
        cx.notify();
    }

    fn move_symbols(&mut self, moved: &[Symbol], to: TilePlace) {
        let mut symbols: Vec<usize> = Vec::new();
        for (_, symbol) in moved {
            if !symbols.contains(symbol) {
                symbols.push(*symbol);
            }
        }
        for (set, symbol) in moved.iter().filter(|(set, _)| *set != to.section) {
            self.sets[*set].retain(|known| known != symbol);
        }
        let set = &mut self.sets[to.section];
        let rest = set.split_off(to.index);
        set.retain(|known| !symbols.contains(known));
        set.extend(&symbols);
        set.extend(rest.iter().filter(|known| !symbols.contains(known)));
    }
}

/// Moves or copies the tiles, selects them and returns their keys.
fn land(tiles: &Entity<TileGridState<u32>>, moved: &[u32], at: TileDrop, cx: &mut App) -> Vec<u32> {
    tiles.update(cx, |state, cx| {
        let mut keys = state.keys().to_vec();
        let landed = if at.copy {
            let new: Vec<u32> = (keys.len() as u32..).take(moved.len()).collect();
            keys.extend(&new);
            new
        } else {
            moved.to_vec()
        };
        reorder(&mut keys, &landed, at.place.index);
        state.set_keys(keys, cx);
        state.set_selection(landed.iter().copied().collect(), cx);
        landed
    })
}

/// A sheet outline with a few drawn lines and, when it is `numbered`, a title block.
fn sheet(number: u32, numbered: bool) -> AnyElement {
    let p = palette();
    let line = |top: f32, width: f32| {
        div()
            .absolute()
            .left(px(10.))
            .top(px(top))
            .w(px(width))
            .h(px(2.))
            .bg(p.border_strong)
    };
    div()
        .relative()
        .size_full()
        .rounded(px(theme::metrics().radius))
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
        .child(line(14., 36.))
        .child(line(24., 22.))
        .child(line(34., 44.))
        .when(numbered, |sheet| {
            sheet.child(
                div()
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .px(px(theme::metrics().s4))
                    .border_l_1()
                    .border_t_1()
                    .border_color(p.border)
                    .child(text::small(format!("{:03}", number + 1))),
            )
        })
        .into_any_element()
}

fn tile(key: u32, numbered: bool) -> AnyElement {
    if key % LOADING == 3 {
        tile_placeholder()
    } else {
        sheet(key, numbered)
    }
}

impl GalleryPage {
    fn symbols(&self, strip: bool, cx: &mut Context<Self>) -> TileGrid<Symbol> {
        let page = cx.entity();
        let on_move = page.clone();
        let extent = if strip {
            STRIP_HEADING
        } else {
            theme::components().panel.header
        };
        TileGrid::new(
            ("symbols", usize::from(strip)),
            &self.tiles.symbols[usize::from(strip)],
        )
        .tile_size(48.)
        .tile(|(_, symbol), _| sheet(*symbol as u32, false))
        .label(|(_, symbol)| SYMBOLS[*symbol].into())
        .caption_lines(2)
        .headings(
            extent,
            |set| SETS[set].0.into(),
            move |set, _, cx| {
                let tiles = &page.read(cx).tiles;
                let (glyph, verb) = if tiles.closed.contains(&set) {
                    (Glyph::ChevronRight, "Show")
                } else {
                    (Glyph::ChevronDown, "Hide")
                };
                let (name, count) = (SETS[set].0, tiles.sets[set].len().to_string());
                let toggled = page.clone();
                let toggle = IconButton::new("toggle", glyph, format!("{verb} {name}"))
                    .small()
                    .on_click(move |_, _, cx| {
                        toggled.update(cx, |page, cx| {
                            if !page.tiles.closed.remove(&set) {
                                page.tiles.closed.insert(set);
                            }
                            page.tiles.show_sets(cx);
                        })
                    });
                if !strip {
                    return PanelHeader::new(name)
                        .count(count)
                        .actions(toggle)
                        .into_any_element();
                }
                text::column()
                    .size_full()
                    .p(px(theme::metrics().s8))
                    .when(set > 0, |heading| heading.border_l_1())
                    .border_color(palette().border)
                    .child(text::label(name).whitespace_normal().line_clamp(2))
                    .child(text::spacer())
                    .child(
                        text::row()
                            .child(text::small(count))
                            .child(text::spacer())
                            .child(toggle),
                    )
                    .into_any_element()
            },
        )
        .multi_select()
        .on_move(move |moved, to, _, cx| {
            on_move.update(cx, |page, cx| {
                page.tiles.move_symbols(moved, to);
                page.tiles.show_sets(cx);
            })
        })
        .when(strip, TileGrid::strip)
    }

    pub(super) fn tiles(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let tiles = &self.tiles;
        let order = tiles.sheets.clone();
        let selected = tiles.sheets.read(cx).selection().len();
        let sheets = TileGrid::new("sheets", &tiles.sheets)
            .tile_size(72.)
            .tile(|key, _| tile(*key, true))
            .label(|key| format!("Sheet {:03}", key + 1).into())
            .badge(Corner::TopRight, |key| {
                (key % REVISED == 1).then(|| Badge::new("B", Tone::Warning).into_any_element())
            })
            .badge(Corner::TopLeft, |key| {
                (key % 11 == 4)
                    .then(|| Badge::new("Issued", Tone::Success).dot().into_any_element())
            })
            .current(2)
            .multi_select()
            .drop_caption(|keys, at, _| match at {
                Some(at) if at.copy => format!("Copy {} sheets", keys.len()).into(),
                Some(_) => format!("Move {} sheets", keys.len()).into(),
                None => SharedString::default(),
            })
            .on_drop(move |moved, at, _, cx| {
                land(&order, moved, at, cx);
            })
            .on_context_menu(|keys, _, _| {
                Menu::new().item(MenuItem::new(format!("Delete {} sheets", keys.len())))
            })
            .on_drop_files(FileTypes::new(["dwg", "pdf"]), |_, _, _, _| {});
        let huge = TileGrid::new("huge", &tiles.huge)
            .tile_size(40.)
            .tile(|key, _| tile(*key, false))
            .label(|key| format!("{:03}", key + 1).into())
            .name(|key| format!("Sheet {:03}", key + 1).into())
            .keep_selection();
        let (files, page) = (tiles.files.clone(), cx.entity());
        let boxed = TileGrid::new("boxed", &tiles.pages)
            .tile_size(48.)
            .tile_height(64.)
            .tile(|key, _| tile(*key, false))
            .label(|key| format!("Page {}", key + 1).into())
            .multi_select()
            .box_select()
            .runs(
                move |key| files[*key as usize],
                |file| match file {
                    1 => Some(TileBacking::Accent),
                    2 => None,
                    _ => Some(TileBacking::Plain),
                },
            )
            .on_drop(move |moved, at, _, cx| {
                page.update(cx, |page, cx| page.tiles.drop_pages(moved, at, cx))
            });
        let hint = "Drag to move, Ctrl+drag to copy, Ctrl and Shift click, arrow keys";
        let first = sample_group(hint)
            .child(
                text::row()
                    .child(text::small(format!(
                        "{selected} selected, sheet 003 is open"
                    )))
                    .child(text::spacer())
                    .child(text::small("Drop .dwg or .pdf files to insert")),
            )
            .child(self.trigger("tile-drag", ui::panel().h(px(420.)).child(sheets)));
        let second = sample_group("10,000 tiles, only the rows in view are built")
            .child(ui::panel().h(px(420.)).child(huge));
        let sections = sample_group("Headed sections in one scroll; tiles drag between them")
            .child(ui::panel().h(px(420.)).child(self.symbols(false, cx)));
        let strip = sample_group("The same sections in one row that scrolls sideways")
            .child(ui::panel().h(px(100.)).child(self.symbols(true, cx)));
        let boxes = sample_group("One box per file; drag from beside the tiles to select")
            .child(self.trigger("tile-box", ui::panel().h(px(300.)).child(boxed)));
        (
            vec![
                sample("TileGrid", first),
                sample("TileGrid with sections", sections),
            ],
            vec![
                sample("TileGrid at 10,000 tiles", second),
                sample("TileGrid as a strip", strip),
                sample("TileGrid with boxes", boxes),
            ],
        )
    }
}
