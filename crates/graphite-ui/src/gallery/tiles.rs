//! Tiles: a reorderable grid of drawing sheets with badges and a context menu,
//! and a ten-thousand-tile grid that builds only the rows in view.
use super::{GalleryPage, sample, sample_group};
use crate::theme::{self, Tone, palette};
use crate::{
    self as ui, Badge, Corner, FileTypes, Menu, MenuItem, TileGrid, TileGridState, reorder, text,
    tile_placeholder,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext, Context, Entity, IntoElement, ParentElement, Styled, div, px,
};
use std::collections::BTreeSet;

const SHEETS: u32 = 120;
const HUGE: u32 = 10_000;
/// Every this many sheets one has no picture yet.
const LOADING: u32 = 7;
/// Every this many sheets one is revised.
const REVISED: u32 = 5;

pub struct Tiles {
    sheets: Entity<TileGridState<u32>>,
    huge: Entity<TileGridState<u32>>,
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
        Self { sheets, huge }
    }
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
            .on_reorder(move |moved, at, _, cx| {
                order.update(cx, |state, cx| {
                    let mut keys = state.keys().to_vec();
                    reorder(&mut keys, moved, at);
                    let picked = moved.iter().copied().collect();
                    state.set_keys(keys, cx);
                    state.set_selection(picked, cx);
                })
            })
            .on_context_menu(|keys, _, _| {
                Menu::new().item(MenuItem::new(format!("Delete {} sheets", keys.len())))
            })
            .on_drop_files(FileTypes::new(["dwg", "pdf"]), |_, _, _, _| {});
        let huge = TileGrid::new("huge", &tiles.huge)
            .tile_size(40.)
            .tile(|key, _| tile(*key, false))
            .label(|key| format!("{:03}", key + 1).into());
        let first = sample_group("Drag to reorder, Ctrl and Shift click, arrow keys, right-click")
            .child(
                text::row()
                    .child(text::small(format!(
                        "{selected} selected, sheet 003 is open"
                    )))
                    .child(text::spacer())
                    .child(text::small("Drop .dwg or .pdf files to insert")),
            )
            .child(ui::panel().h(px(420.)).child(sheets));
        let second = sample_group("10,000 tiles, only the rows in view are built")
            .child(ui::panel().h(px(420.)).child(huge));
        (
            vec![sample("TileGrid", first)],
            vec![sample("TileGrid at 10,000 tiles", second)],
        )
    }
}
