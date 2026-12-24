//! Grouping and nesting for a table: which of the flat rows are on show, with
//! a header before each group, and the tri-state of a group's checkbox.
use gpui_kit::base::CheckboxState;
use gpui_kit::{AnyElement, SharedString};
use std::cell::OnceCell;
use std::ops::Range;
use std::rc::Rc;

/// One group of a table: a sticky header over the next `len` rows of the
/// table's keys. Groups follow each other in the order given.
#[derive(Clone)]
pub struct Group {
    pub(crate) id: SharedString,
    pub(crate) label: SharedString,
    pub(crate) len: usize,
    pub(crate) count: Option<usize>,
    pub(crate) summary: Option<SharedString>,
    pub(crate) lead: Option<Rc<dyn Fn() -> AnyElement>>,
    pub(crate) check: bool,
}

impl Group {
    /// `id` names the group across renders, so its collapsed state stays
    /// while the rows change.
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>, len: usize) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            len,
            count: None,
            summary: None,
            lead: None,
            check: true,
        }
    }
    /// The number the header shows, when it is not the number of rows: a group
    /// of markups and their replies shows the markups only.
    pub fn count(mut self, count: usize) -> Self {
        self.count = Some(count);
        self
    }
    pub(crate) fn shown(&self) -> usize {
        self.count.unwrap_or(self.len)
    }
    /// The header's summary cell, at its end: sums, a total.
    pub fn summary(mut self, summary: impl Into<SharedString>) -> Self {
        self.summary = Some(summary.into());
        self
    }
    /// Whether the header draws its select-all checkbox, on by default. Turn
    /// it off for rows that have no checkboxes of their own.
    pub fn check(mut self, check: bool) -> Self {
        self.check = check;
        self
    }
    /// A glyph or colour chip between the checkbox and the label.
    pub fn lead(mut self, lead: impl Fn() -> AnyElement + 'static) -> Self {
        self.lead = Some(Rc::new(lead));
        self
    }
}

/// One line of a grouped table: a group's header, or a row by its position
/// in the table's keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Header(usize),
    Row(usize),
}

/// The lines on show, in order, once collapsed groups and rows are left out.
#[derive(Default)]
pub(crate) struct Layout {
    rows: usize,
    /// `None` while every row is on show with no header: a plain table.
    items: Option<Vec<Item>>,
    ranges: Vec<Range<usize>>,
    /// Where each group's header sits among the items.
    headers: Vec<usize>,
    /// The line of each row, `usize::MAX` while hidden, made when first asked.
    lines: OnceCell<Vec<usize>>,
}

impl Layout {
    pub fn flat(rows: usize) -> Self {
        Self {
            rows,
            ..Self::default()
        }
    }

    /// `levels` gives each row's depth; a row is hidden while an ancestor is
    /// not `expanded`. Without groups the rows have no header.
    pub fn build(
        rows: usize,
        groups: Option<&[Group]>,
        levels: Option<&[u8]>,
        collapsed: impl Fn(&str) -> bool,
        expanded: impl Fn(usize) -> bool,
    ) -> Self {
        if groups.is_none() && levels.is_none() {
            return Self::flat(rows);
        }
        let mut start = 0;
        let ranges: Vec<Range<usize>> = match groups {
            Some(groups) => groups
                .iter()
                .map(|group| {
                    let range = start.min(rows)..(start + group.len).min(rows);
                    start += group.len;
                    range
                })
                .collect(),
            None => std::iter::once(0..rows).collect(),
        };
        let mut items = Vec::with_capacity(rows + ranges.len());
        let mut headers = Vec::new();
        for (at, range) in ranges.iter().enumerate() {
            let hidden = groups.is_some_and(|groups| collapsed(&groups[at].id));
            if groups.is_some() {
                headers.push(items.len());
                items.push(Item::Header(at));
            }
            if hidden {
                continue;
            }
            let mut skipping: Option<u8> = None;
            for row in range.clone() {
                let level = levels.and_then(|levels| levels.get(row)).copied();
                let level = level.unwrap_or(0);
                if skipping.is_some_and(|skipped| level > skipped) {
                    continue;
                }
                skipping = None;
                items.push(Item::Row(row));
                let parent = levels
                    .and_then(|levels| levels.get(row + 1))
                    .is_some_and(|next| *next > level)
                    && row + 1 < range.end;
                if parent && !expanded(row) {
                    skipping = Some(level);
                }
            }
        }
        Self {
            rows,
            items: Some(items),
            ranges,
            headers,
            lines: OnceCell::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.items.as_ref().map_or(self.rows, Vec::len)
    }

    pub fn at(&self, position: usize) -> Item {
        match &self.items {
            Some(items) => items[position],
            None => Item::Row(position),
        }
    }

    /// Whether any header or nesting is in play, so lines are not rows.
    pub fn structured(&self) -> bool {
        self.items.is_some()
    }

    pub fn position(&self, item: Item) -> Option<usize> {
        match (&self.items, item) {
            (Some(items), Item::Row(row)) => {
                let lines = self.lines.get_or_init(|| {
                    let mut lines = vec![usize::MAX; self.rows];
                    for (line, item) in items.iter().enumerate() {
                        if let Item::Row(row) = item {
                            lines[*row] = line;
                        }
                    }
                    lines
                });
                lines.get(row).copied().filter(|line| *line != usize::MAX)
            }
            (Some(_), Item::Header(group)) => self.headers.get(group).copied(),
            (None, Item::Row(row)) => Some(row).filter(|row| *row < self.rows),
            (None, Item::Header(_)) => None,
        }
    }

    /// The line below a gap before `place`, which is in `group` or, without
    /// one, in the group of that row.
    pub fn gap(&self, place: usize, group: Option<usize>) -> usize {
        let Some(items) = &self.items else {
            return place.min(self.rows);
        };
        let group = group.or_else(|| self.group_of(place));
        items.partition_point(|item| match item {
            Item::Row(row) => *row < place,
            Item::Header(at) => group.is_none_or(|group| *at <= group),
        })
    }

    /// The flat rows on show, in order.
    pub fn visible_rows(&self) -> Vec<usize> {
        (0..self.len())
            .filter_map(|at| match self.at(at) {
                Item::Row(row) => Some(row),
                Item::Header(_) => None,
            })
            .collect()
    }

    pub fn group_rows(&self, group: usize) -> Range<usize> {
        self.ranges.get(group).cloned().unwrap_or_default()
    }

    pub fn group_of(&self, row: usize) -> Option<usize> {
        let at = self.ranges.partition_point(|range| range.end <= row);
        self.ranges.get(at).filter(|range| range.contains(&row))?;
        Some(at)
    }

    /// The group whose header sticks at the top when `top` is the first line
    /// on show, and how far the next header has pushed it up, in lines.
    pub fn sticky(&self, top: usize) -> Option<(usize, usize)> {
        let group = self
            .headers
            .partition_point(|header| *header <= top)
            .checked_sub(1)?;
        let next = self.headers.get(group + 1).copied();
        Some((group, next.unwrap_or(usize::MAX)))
    }

    /// The line before or after `from` on show, within the lines there are.
    pub fn step(&self, from: Option<usize>, forward: bool) -> usize {
        let last = self.len().saturating_sub(1);
        match (from, forward) {
            (Some(at), true) => (at + 1).min(last),
            (Some(at), false) => at.saturating_sub(1),
            (None, _) => 0,
        }
    }
}

/// The group's checkbox from how many of its rows are selected.
pub(crate) fn check_state(selected: usize, total: usize) -> CheckboxState {
    match selected {
        0 => CheckboxState::Unchecked,
        n if n >= total => CheckboxState::Checked,
        _ => CheckboxState::Indeterminate,
    }
}

/// Whether a click on a checkbox in `state` selects the rows: it clears only
/// a full group, so a mixed one fills.
pub(crate) fn selects(state: CheckboxState) -> bool {
    state != CheckboxState::Checked
}

/// The row that holds `row` as a child: the last earlier row one level up.
pub(crate) fn parent(levels: &[u8], row: usize) -> Option<usize> {
    let level = *levels.get(row)?;
    (0..row).rev().find(|at| levels[*at] < level)
}

pub(crate) fn has_children(levels: &[u8], row: usize) -> bool {
    matches!((levels.get(row), levels.get(row + 1)), (Some(a), Some(b)) if b > a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use CheckboxState::{Checked, Indeterminate, Unchecked};

    fn groups(lens: &[usize]) -> Vec<Group> {
        lens.iter()
            .enumerate()
            .map(|(at, len)| Group::new(format!("g{at}"), format!("Group {at}"), *len))
            .collect()
    }

    #[test]
    fn the_header_count_is_the_rows_unless_the_app_gives_one() {
        let group = Group::new("g", "Group", 5);
        for (group, shown) in [
            (group.clone(), 5),
            (group.clone().count(2), 2),
            (group.count(0), 0),
        ] {
            assert_eq!(group.shown(), shown);
        }
    }

    fn lines(layout: &Layout) -> Vec<String> {
        (0..layout.len())
            .map(|at| match layout.at(at) {
                Item::Header(group) => format!("H{group}"),
                Item::Row(row) => format!("{row}"),
            })
            .collect()
    }

    #[test]
    fn headers_lead_their_rows_and_collapsing_hides_only_those() {
        let groups = groups(&[2, 0, 3]);
        for (collapsed, expected) in [
            (&[][..], "H0 0 1 H1 H2 2 3 4"),
            (&["g0"], "H0 H1 H2 2 3 4"),
            (&["g2", "g0"], "H0 H1 H2"),
            (&["nope"], "H0 0 1 H1 H2 2 3 4"),
        ] {
            let layout = Layout::build(
                5,
                Some(&groups),
                None,
                |id| collapsed.contains(&id),
                |_| true,
            );
            assert_eq!(lines(&layout).join(" "), expected, "{collapsed:?}");
        }
    }

    #[test]
    fn a_gap_is_below_the_rows_before_it_and_the_header_of_its_group() {
        let groups = groups(&[2, 0, 2]);
        for (collapsed, place, group, expected) in [
            ("", 2, Some(0), 3),
            ("", 2, Some(1), 4),
            ("", 2, Some(2), 5),
            ("", 2, None, 5),
            ("", 4, Some(2), 7),
            ("g0", 1, Some(0), 1),
            ("g2", 4, Some(2), 5),
        ] {
            let layout = Layout::build(4, Some(&groups), None, |id| id == collapsed, |_| true);
            let row = format!("{place} in {group:?}, {collapsed:?} closed");
            assert_eq!(layout.gap(place, group), expected, "{row}");
        }
    }

    #[test]
    fn collapsed_rows_hide_their_descendants_and_a_group_keeps_its_own_levels() {
        let levels = [0, 1, 2, 1, 0, 0, 1];
        let groups = groups(&[5, 2]);
        for (open, expected) in [
            (&[][..], "H0 0 4 H1 5"),
            (&[0], "H0 0 1 3 4 H1 5"),
            (&[0, 1], "H0 0 1 2 3 4 H1 5"),
            (&[1], "H0 0 4 H1 5"),
            (&[5], "H0 0 4 H1 5 6"),
        ] {
            let layout = Layout::build(
                7,
                Some(&groups),
                Some(&levels),
                |_| false,
                |row| open.contains(&row),
            );
            assert_eq!(lines(&layout).join(" "), expected, "{open:?}");
        }
    }

    #[test]
    fn a_plain_table_is_the_identity_and_headers_are_not_rows() {
        let plain = Layout::build(4, None, None, |_| false, |_| true);
        assert!(!plain.structured());
        assert_eq!((plain.len(), plain.at(3)), (4, Item::Row(3)));
        let grouped = Layout::build(4, Some(&groups(&[1, 3])), None, |_| false, |_| true);
        assert_eq!(grouped.visible_rows(), [0, 1, 2, 3]);
        assert_eq!(grouped.position(Item::Row(1)), Some(3));
        assert_eq!(grouped.position(Item::Header(1)), Some(2));
        assert_eq!(
            (
                grouped.group_of(0),
                grouped.group_of(1),
                grouped.group_of(4)
            ),
            (Some(0), Some(1), None)
        );
    }

    #[test]
    fn the_sticky_header_is_the_group_at_the_top_and_the_next_one_pushes_it() {
        let layout = Layout::build(5, Some(&groups(&[2, 3])), None, |_| false, |_| true);
        // Lines: H0 0 1 H1 2 3 4.
        for (top, expected) in [
            (0, Some((0, 3))),
            (2, Some((0, 3))),
            (3, Some((1, usize::MAX))),
            (6, Some((1, usize::MAX))),
        ] {
            assert_eq!(layout.sticky(top), expected, "top {top}");
        }
        assert_eq!(Layout::flat(3).sticky(1), None);
    }

    #[test]
    fn arrows_walk_headers_and_rows_and_stop_at_the_ends() {
        let layout = Layout::build(2, Some(&groups(&[1, 1])), None, |_| false, |_| true);
        // Lines: H0 0 H1 1.
        for (from, forward, expected) in [
            (None, true, 0),
            (Some(0), true, 1),
            (Some(1), true, 2),
            (Some(3), true, 3),
            (Some(2), false, 1),
            (Some(0), false, 0),
        ] {
            assert_eq!(layout.step(from, forward), expected, "{from:?} {forward}");
        }
    }

    #[test]
    fn a_group_checkbox_is_mixed_between_none_and_all_and_a_click_fills_unless_full() {
        for (selected, total, state, selects_all) in [
            (0, 5, Unchecked, true),
            (2, 5, Indeterminate, true),
            (5, 5, Checked, false),
            (0, 0, Unchecked, true),
        ] {
            assert_eq!(check_state(selected, total), state, "{selected}/{total}");
            assert_eq!(selects(state), selects_all, "{state:?}");
        }
    }

    #[test]
    fn a_row_finds_its_parent_and_whether_it_has_children() {
        let levels = [0, 1, 2, 1, 0];
        for (row, parent_row, children) in [
            (0, None, true),
            (1, Some(0), true),
            (2, Some(1), false),
            (3, Some(0), false),
            (4, None, false),
        ] {
            assert_eq!(parent(&levels, row), parent_row, "row {row}");
            assert_eq!(has_children(&levels, row), children, "row {row}");
        }
    }
}
