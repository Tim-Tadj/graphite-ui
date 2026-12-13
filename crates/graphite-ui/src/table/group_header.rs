//! The header line of a group: disclosure, tri-state checkbox, label, count
//! and summary, sticky at the top of the body while its rows scroll.
use super::group::Group;
use super::state::TableState;
use crate::row::{Check, RowFrame, RowState, chevron};
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::base::CheckboxState;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{AnyElement, Entity, IntoElement, ParentElement, Role, Styled, div, px};

pub(super) struct GroupHeader<'a, K> {
    pub table: &'a Entity<TableState<K>>,
    pub group: &'a Group,
    pub index: usize,
    pub collapsed: bool,
    pub check: CheckboxState,
    pub cursor: bool,
    pub active: bool,
}

impl<K: Ord + Clone + 'static> GroupHeader<'_, K> {
    pub fn render(self) -> AnyElement {
        let p = palette();
        let m = theme::metrics();
        let (index, group) = (self.index, self.group);
        let (toggled, checked) = (self.table.clone(), self.table.clone());
        let label = Text::GroupSummary.fill(&[
            ("group", &group.label),
            ("count", &group.shown().to_string()),
        ]);
        RowFrame::new(("group", index), theme::components().table.row, Role::Row)
            .state(RowState {
                cursor: self.cursor,
                active: self.active,
                ..RowState::default()
            })
            .branch(Some(!self.collapsed), 1)
            .label(label)
            .on_click(Some(Box::new(move |_, _, cx| {
                toggled.update(cx, |table, cx| table.toggle_group(index, cx))
            })))
            .bg(p.sunken)
            .gap(px(m.s6))
            .px(px(m.s8))
            .child(chevron(!self.collapsed))
            .when(group.check, |this| {
                this.child(
                    Check::new(
                        ("group-check", index),
                        self.check,
                        Text::SelectGroup.fill(&[("group", &group.label)]),
                    )
                    .tab_stop(false)
                    .on_change(move |_, _, cx| {
                        checked.update(cx, |table, cx| table.toggle_group_check(index, cx))
                    }),
                )
            })
            .children(group.lead.as_ref().map(|lead| lead()))
            .child(text::label(group.label.clone()).truncate())
            .child(text::small(group.shown().to_string()))
            .child(div().flex_1())
            .when_some(group.summary.clone(), |this, summary| {
                this.child(text::small(summary))
            })
            .into_any_element()
    }
}
