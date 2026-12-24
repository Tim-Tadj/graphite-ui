//! What a tile drag carries and reports, and the pictures that follow the pointer.
use super::{Tile, TileGridState, TilePlace, TileState};
use crate::list::drag_chip;
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Context, Empty, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use std::cell::OnceCell;
use std::rc::Rc;

const PREVIEW_SIZE: f32 = 84.;
const PREVIEW_TILES: usize = 3;

/// The tile a gap belongs with, such as to tell which of two neighbouring groups
/// a drop between them joins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TileSide {
    /// The tile before the gap: the pointer is on its right half, or past it.
    Previous,
    /// The tile after the gap: the pointer is on its left half.
    #[default]
    Next,
}

/// Where tiles land, and how.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileDrop {
    pub place: TilePlace,
    pub side: TileSide,
    /// Ctrl is held: the tiles stay and copies of them land.
    pub copy: bool,
}

/// The value of a tile drag. Any element takes the tiles with
/// `on_drop::<TileDrag<K>>`.
pub struct TileDrag<K>(pub(super) OnceCell<Rc<[K]>>);

impl<K> TileDrag<K> {
    /// The dragged tiles in display order.
    pub fn keys(&self) -> &[K] {
        self.0.get().map_or(&[], |keys| keys)
    }
}

fn announced(count: usize) -> SharedString {
    match count {
        1 => Text::TileItem.get(),
        _ => Text::TileItems.fill(&[("count", &count)]),
    }
}

pub(super) type Caption<K> = Rc<dyn Fn(&[K], Option<TileDrop>, &App) -> SharedString>;

/// The first dragged tiles as a stack that follows the pointer.
pub(super) struct TilePreview<K> {
    pub state: Entity<TileGridState<K>>,
    pub keys: Rc<[K]>,
    /// From the corner of the tile the drag started on to the pointer.
    pub grip: Point<Pixels>,
    pub size: f32,
    pub tile: Option<Tile<K>>,
    pub caption: Option<Caption<K>>,
}

impl<K: Ord + Clone + 'static> Render for TilePreview<K> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        if !state.is_dragging() {
            return Empty.into_any_element();
        }
        let p = palette();
        let step = theme::metrics().s4;
        let caption = self
            .caption
            .as_ref()
            .map(|caption| caption(&self.keys, state.drop_target(), cx))
            .filter(|caption| !caption.is_empty());
        let size = self.size.min(PREVIEW_SIZE);
        let shown = self.keys.len().min(PREVIEW_TILES);
        let stack = size + step * shown.saturating_sub(1) as f32;
        let cards = (0..shown).rev().map(|at| {
            let offset = px(step * at as f32);
            div()
                .absolute()
                .left(offset)
                .top(offset)
                .size(px(size))
                .rounded(px(theme::metrics().radius))
                .overflow_hidden()
                .border_1()
                .border_color(p.border_strong)
                .bg(p.surface)
                .shadow_md()
                .children(
                    self.tile
                        .as_ref()
                        .map(|tile| tile(&self.keys[at], TileState::default())),
                )
        });
        let count = self.keys.len();
        let pill = text::row()
            .absolute()
            .top(px(-theme::metrics().s8))
            .right(px(-theme::metrics().s8))
            .justify_center()
            .h(px(theme::metrics().status_chip))
            .min_w(px(theme::metrics().status_chip))
            .px(px(theme::metrics().s6))
            .rounded_full()
            .border_1()
            .border_color(p.surface)
            .bg(p.accent)
            .child(
                text::small(count.to_string())
                    .font_weight(text::MEDIUM)
                    .tabular()
                    .text_color(p.on_accent),
            );
        div()
            .id("tile-drag")
            .role(Role::Image)
            .aria_label(announced(count))
            .pl(self.grip.x + px(theme::metrics().s12))
            .pt(self.grip.y + px(theme::metrics().s12))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(theme::metrics().s6))
            .child(
                div()
                    .relative()
                    .size(px(stack))
                    .children(cards)
                    .when(count > 1, |stack| stack.child(pill)),
            )
            .children(caption.map(drag_chip))
            .into_any_element()
    }
}

#[test]
fn one_dragged_tile_is_one_item() {
    assert_eq!(announced(1), "1 item");
}
