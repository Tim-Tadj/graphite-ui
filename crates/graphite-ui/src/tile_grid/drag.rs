//! What a tile drag carries and reports, the pictures that follow the pointer,
//! and the boxes behind runs of tiles.
use super::{BAR, Cut, Tile, TileGridState, TilePlace, TileState};
use crate::list::drag_chip;
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Context, Div, Empty, Entity, InteractiveElement, IntoElement, ParentElement, Pixels,
    Point, Render, Role, SharedString, Size, StatefulInteractiveElement, Styled, Window, div, px,
};
use std::cell::OnceCell;
use std::ops::Range;
use std::rc::Rc;

const PREVIEW_SIZE: f32 = 84.;
const PREVIEW_TILES: usize = 3;

/// The tile a gap belongs with. At a boundary between two runs of
/// [`TileGrid::runs`](super::TileGrid::runs) it says which run a drop joins.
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

pub(crate) fn announced(count: usize) -> SharedString {
    match count {
        1 => Text::TileItem.get(),
        _ => Text::TileItems.fill(&[("count", &count)]),
    }
}

/// The box behind a run of tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileBacking {
    /// A grey box, such as one behind the tiles of one file.
    Plain,
    /// An accent box, for the run that is chosen elsewhere.
    Accent,
}

pub(super) type RunOf<K> = Rc<dyn Fn(&K) -> usize>;

pub(super) struct Runs<K> {
    pub of: RunOf<K>,
    pub backing: Rc<dyn Fn(usize) -> Option<TileBacking>>,
}

/// The part of a run's box on one line, in columns of that line.
#[derive(Debug, PartialEq)]
pub(super) struct Stretch {
    pub columns: Range<usize>,
    pub backing: TileBacking,
    /// The run starts here, else it continues from the line before.
    pub starts: bool,
    pub ends: bool,
    /// The end a drop would join, which grows to take in the marker.
    pub joined: Option<TileSide>,
}

impl<K> Runs<K> {
    /// `line` and `section` are positions in `keys`, and so is the tile `joined`
    /// that a drop lands beside.
    pub fn stretches(
        &self,
        keys: &[K],
        section: Range<usize>,
        line: Range<usize>,
        joined: Option<(usize, TileSide)>,
    ) -> Vec<Stretch> {
        let run = |at: usize| (self.of)(&keys[at]);
        let (mut stretches, mut from) = (Vec::new(), line.start);
        while from < line.end {
            let id = run(from);
            let to = (from + 1..line.end)
                .find(|at| run(*at) != id)
                .unwrap_or(line.end);
            if let Some(backing) = (self.backing)(id) {
                let starts = from == section.start || run(from - 1) != id;
                let ends = to == section.end || run(to) != id;
                stretches.push(Stretch {
                    columns: from - line.start..to - line.start,
                    backing,
                    starts,
                    ends,
                    joined: match joined {
                        Some((at, side @ TileSide::Previous)) if ends && at == to - 1 => Some(side),
                        Some((at, side @ TileSide::Next)) if starts && at == from => Some(side),
                        _ => None,
                    },
                });
            }
            from = to;
        }
        stretches
    }
}

impl Stretch {
    pub fn draw(&self, cut: Cut, lead: f32) -> Div {
        let p = palette();
        let radius = px(theme::metrics().radius);
        let bleed = if cut.strip { 0. } else { cut.pad };
        // How far an end reaches past its column edge.
        let reach = |bounded: bool, side: TileSide| match (bounded, self.joined == Some(side)) {
            (false, _) => bleed,
            (true, true) => 2. * BAR,
            (true, false) => -BAR,
        };
        let left = self.columns.start as f32 * cut.cell_w - reach(self.starts, TileSide::Next);
        let right = self.columns.end as f32 * cut.cell_w + reach(self.ends, TileSide::Previous);
        let back = div()
            .absolute()
            .top(px(1.))
            .h(px(cut.cell_h - 2.))
            .left(px(lead + left))
            .w(px(right - left))
            .when(self.starts, |back| back.rounded_l(radius))
            .when(self.ends, |back| back.rounded_r(radius));
        match self.backing {
            TileBacking::Plain => back
                .bg(p.hover)
                .border_color(p.faint)
                .border_t_1()
                .border_b_1()
                .when(self.starts, |back| back.border_l_1())
                .when(self.ends, |back| back.border_r_1()),
            TileBacking::Accent => back
                .bg(p.selected)
                .border_color(p.accent)
                .border_t_2()
                .border_b_2()
                .when(self.starts, |back| back.border_l_2())
                .when(self.ends, |back| back.border_r_2()),
        }
    }
}

pub(super) type Caption<K> = Rc<dyn Fn(&[K], Option<TileDrop>, &App) -> SharedString>;

/// The first dragged tiles as a stack that follows the pointer.
pub(super) struct TilePreview<K> {
    pub state: Entity<TileGridState<K>>,
    pub keys: Rc<[K]>,
    /// From the corner of the tile the drag started on to the pointer.
    pub grip: Point<Pixels>,
    pub face: Size<Pixels>,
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
        let longest = f32::from(self.face.width.max(self.face.height));
        let shrink = (PREVIEW_SIZE / longest).min(1.);
        let card = self.face.map(|side| side * shrink);
        let shown = self.keys.len().min(PREVIEW_TILES);
        let fan = px(step * shown.saturating_sub(1) as f32);
        let cards = (0..shown).rev().map(|at| {
            let offset = px(step * at as f32);
            div()
                .absolute()
                .left(offset)
                .top(offset)
                .w(card.width)
                .h(card.height)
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
                    .w(card.width + fan)
                    .h(card.height + fan)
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
