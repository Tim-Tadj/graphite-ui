//! The sticky header row: quiet labels, the sort glyph and the dividers that
//! resize a column when dragged.
use super::cell::inset;
use super::column::{Align, Column, Sort};
use super::state::TableState;
use crate::icons::{Glyph, icon};
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext, EmptyView, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, StatefulInteractiveElement, Styled, div, px,
};

const HANDLE_GROUP: &str = "graphite-column-divider";

/// The column whose divider is being dragged.
pub(super) struct ResizeColumn(pub usize);

pub(crate) struct Header<'a, K> {
    pub table: &'a Entity<TableState<K>>,
    pub columns: &'a [Column],
    pub widths: &'a [f32],
    pub sort: Option<&'a Sort>,
    pub grid: bool,
    /// Kept clear at the end of the last column, for a button over it.
    pub end: f32,
}

impl<K: Ord + Clone + 'static> Header<'_, K> {
    fn label(&self, index: usize, column: &Column) -> impl IntoElement {
        let p = palette();
        let sorted = self.sort.filter(|sort| sort.column == column.id);
        let table = self.table.clone();
        div()
            .id(("header", index))
            .role(Role::ColumnHeader)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(theme::metrics().s4))
            .w(px(self.widths[index]))
            .h_full()
            .px(px(inset()))
            .when(index + 1 == self.columns.len(), |this| {
                this.pr(px(inset() + self.end))
            })
            .map(|this| match column.align {
                Align::Start => this,
                Align::Center => this.justify_center(),
                Align::End => this.justify_end(),
            })
            .when(self.grid, |this| this.border_r_1().border_color(p.border))
            .child(
                text::section_label(column.label.clone())
                    .when(sorted.is_some(), |this| this.text_color(p.text)),
            )
            .when_some(sorted, |this, sort| {
                let glyph = if sort.descending {
                    Glyph::MoveDown
                } else {
                    Glyph::MoveUp
                };
                this.child(
                    icon(glyph, crate::theme::metrics().sort_icon)
                        .flex_none()
                        .muted(),
                )
            })
            .when(column.sortable, |this| {
                this.hover(|style| style.bg(p.hover))
                    .on_click(move |_, _, cx| {
                        table.update(cx, |table, cx| table.click_header(index, cx))
                    })
            })
    }

    fn divider(&self, index: usize, right: f32) -> impl IntoElement {
        let p = palette();
        let table = self.table.clone();
        div()
            .id(("divider", index))
            .group(HANDLE_GROUP)
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(right - crate::theme::metrics().resize_handle / 2.))
            .w(px(crate::theme::metrics().resize_handle))
            .flex()
            .items_center()
            .justify_center()
            .cursor_col_resize()
            .occlude()
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                table.update(cx, |table, _| table.start_resize(index, event.position.x))
            })
            .on_drag(ResizeColumn(index), |_, _, _, cx| cx.new(|_| EmptyView))
            .child(
                div()
                    .w(px(1.))
                    .h(px(crate::theme::metrics().header_divider))
                    .bg(p.border_strong)
                    .group_hover(HANDLE_GROUP, |style| style.h_full().bg(p.accent)),
            )
    }

    pub(crate) fn render(self) -> AnyElement {
        let p = palette();
        let mut right = 0.;
        let mut dividers = Vec::new();
        for (index, column) in self.columns.iter().enumerate() {
            right += self.widths[index];
            if column.resizable {
                dividers.push(self.divider(index, right).into_any_element());
            }
        }
        div()
            .id("header")
            .role(Role::Row)
            .relative()
            .flex()
            .flex_none()
            .w_full()
            .h(px(crate::theme::components().table.row))
            .bg(p.sunken)
            .border_b_1()
            .border_color(p.border)
            .children(
                self.columns
                    .iter()
                    .enumerate()
                    .map(|(index, column)| self.label(index, column).into_any_element()),
            )
            .children(dividers)
            .into_any_element()
    }
}
