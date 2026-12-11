//! A scrolling column of rows of any height, with section headers that stay
//! at the top while their section is on screen.
use crate::scroll::{self, Handle, ScrollbarExt, ScrollbarStyle};
use crate::theme::palette;
use gpui_kit::base::{VirtualListScrollHandle, v_virtual_list};
use gpui_kit::{
    AnyElement, App, Context, ElementId, IntoElement, ParentElement, Pixels, Render,
    ScrollStrategy, Size, Styled, Window, div, px, size,
};
use std::rc::Rc;

type Build = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One row. Its height is declared because only the visible rows are built,
/// so the list cannot measure the others to place its scroll bar.
#[derive(Clone)]
pub struct VirtualRow {
    height: f32,
    header: bool,
    build: Build,
}

impl VirtualRow {
    pub fn new<E: IntoElement>(
        height: f32,
        build: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            height,
            header: false,
            build: Rc::new(move |window, cx| build(window, cx).into_any_element()),
        }
    }
    /// A section header: the last one scrolled past stays at the top, until
    /// the next one pushes it off.
    pub fn header<E: IntoElement>(
        height: f32,
        build: impl Fn(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            header: true,
            ..Self::new(height, build)
        }
    }
}

/// Where the pinned header sits for a list scrolled by `scrolled` pixels:
/// the row index of the header and how far the next header has pushed it up.
fn pinned(tops: &[f32], rows: &[VirtualRow], scrolled: f32) -> Option<(usize, f32)> {
    let mut headers = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.header)
        .map(|(at, _)| at);
    let current = headers
        .clone()
        .take_while(|at| tops[*at] < scrolled)
        .last()?;
    let height = rows[current].height;
    let push = headers.find(|at| *at > current).map_or(0., |next| {
        (scrolled + height - tops[next]).clamp(0., height)
    });
    Some((current, push))
}

/// The retained state of a [`VirtualRow`] list; render it by adding the entity
/// as a child, in a parent with a height.
pub struct VirtualListState {
    id: ElementId,
    rows: Vec<VirtualRow>,
    sizes: Rc<Vec<Size<Pixels>>>,
    tops: Vec<f32>,
    pub(crate) scroll: VirtualListScrollHandle,
    scrollbar: ScrollbarStyle,
}

impl ScrollbarExt for VirtualListState {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl VirtualListState {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            rows: Vec::new(),
            sizes: Rc::default(),
            tops: Vec::new(),
            scroll: VirtualListScrollHandle::new(),
            scrollbar: ScrollbarStyle::default(),
        }
    }

    /// Replaces the rows; the scroll position is kept.
    pub fn set_rows(&mut self, rows: Vec<VirtualRow>, cx: &mut Context<Self>) {
        let mut top = 0.;
        self.tops = rows
            .iter()
            .map(|row| {
                top += row.height;
                top - row.height
            })
            .collect();
        self.sizes = Rc::new(rows.iter().map(|r| size(px(0.), px(r.height))).collect());
        self.rows = rows;
        cx.notify();
    }

    /// Brings `row` to the top of the list.
    pub fn scroll_to(&self, row: usize) {
        self.scroll.scroll_to_item(row, ScrollStrategy::Top);
    }

    fn pinned_header(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let scrolled = -self.scroll.offset().y.as_f32();
        let (at, push) = pinned(&self.tops, &self.rows, scrolled)?;
        let row = &self.rows[at];
        Some(
            div()
                .absolute()
                .top(px(-push))
                .left_0()
                .right_0()
                .h(px(row.height))
                .overflow_hidden()
                .bg(palette().surface)
                .child((row.build)(window, cx))
                .into_any_element(),
        )
    }
}

impl Render for VirtualListState {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pinned = self.pinned_header(window, cx);
        let list = v_virtual_list(
            cx.entity(),
            self.id.clone(),
            self.sizes.clone(),
            |this, range, window, cx| {
                range
                    .map(|at| {
                        let row = &this.rows[at];
                        div()
                            .w_full()
                            .h(px(row.height))
                            .child((row.build)(window, cx))
                    })
                    .collect()
            },
        )
        .track_scroll(&self.scroll)
        .size_full();
        scroll::frame(
            (self.id.clone(), "frame"),
            self.scrollbar,
            div().relative().size_full().child(list).children(pinned),
            Some(Handle::new(&self.scroll)),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{VirtualRow, pinned};
    use gpui_kit::div;

    #[test]
    fn the_last_header_scrolled_past_is_pinned_until_the_next_pushes_it_off() {
        let row = |header, height| match header {
            true => VirtualRow::header(20., |_, _| div()),
            false => VirtualRow::new(height, |_, _| div()),
        };
        // Headers at 0 and 100; rows of 40 and 40 between them.
        let rows = [
            row(true, 20.),
            row(false, 40.),
            row(false, 40.),
            row(true, 20.),
            row(false, 30.),
        ];
        let tops = [0., 20., 60., 100., 120.];
        let table = [
            (0., None),
            (1., Some((0, 0.))),
            (79., Some((0, 0.))),
            (90., Some((0, 10.))),
            (100., Some((0, 20.))),
            (101., Some((3, 0.))),
            (500., Some((3, 0.))),
        ];
        for (scrolled, expected) in table {
            assert_eq!(pinned(&tops, &rows, scrolled), expected, "{scrolled}");
        }
    }
}
