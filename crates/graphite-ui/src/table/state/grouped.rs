//! What a grouped or nested table adds to its state: collapsed groups and
//! expanded rows, the checkbox of a group, and the keys of the tree grid.
use super::{
    BTreeSet, Built, Context, Group, Item, KeyDownEvent, Layout, Rc, ScrollStrategy, SharedString,
    TableEvent, TableState, group,
};
use gpui_kit::base::CheckboxState;
use gpui_kit::px;

impl<K: Ord + Clone + 'static> TableState<K> {
    /// This frame's groups and row depths; called before the rows are synced.
    pub(crate) fn set_structure(&mut self, groups: Option<Rc<[Group]>>, levels: Option<Rc<[u8]>>) {
        self.groups = groups;
        self.levels = levels;
    }

    pub(super) fn group_lens(&self) -> Vec<(SharedString, usize)> {
        let groups = self.groups.iter().flat_map(|groups| groups.iter());
        groups.map(|group| (group.id.clone(), group.len)).collect()
    }

    /// Whether `built` is what this frame's layout would be built from:
    /// nested rows open by key, so then the keys must be the same too.
    pub(super) fn builds(&self, built: &Built<K>) -> bool {
        let keys = match &self.levels {
            Some(_) => Rc::ptr_eq(&built.keys, &self.keys),
            None => built.keys.len() == self.keys.len(),
        };
        let levels = match (&built.levels, &self.levels) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b) || a == b,
            (a, b) => a.is_none() && b.is_none(),
        };
        keys && levels && built.structure == self.structure && built.groups == self.group_lens()
    }

    pub(crate) fn build_layout(&self) -> Layout {
        Layout::build(
            self.keys.len(),
            self.groups.as_deref(),
            self.levels.as_deref(),
            |id| self.collapsed.contains(id),
            |row| self.expanded.contains(&self.keys[row]),
        )
    }

    /// Opens the group and the ancestors that hide a row.
    pub(super) fn unhide(&mut self, row: usize) {
        if let Some(group) = self.layout_group(row) {
            self.structure += u64::from(self.collapsed.remove(&group));
        }
        if let Some(levels) = &self.levels {
            let mut at = row;
            while let Some(parent) = group::parent(levels, at) {
                self.structure += u64::from(self.expanded.insert(self.keys[parent].clone()));
                at = parent;
            }
        }
    }

    fn layout_group(&self, row: usize) -> Option<SharedString> {
        let groups = self.groups.as_ref()?;
        let mut start = 0;
        groups.iter().find_map(|group| {
            let range = start..start + group.len;
            start = range.end;
            range.contains(&row).then(|| group.id.clone())
        })
    }

    /// The rows on show, in order, which range selection and the cursor walk.
    pub(crate) fn visible_keys(&self) -> Rc<[K]> {
        if !self.layout.structured() {
            return self.keys.clone();
        }
        self.layout
            .visible_rows()
            .into_iter()
            .map(|row| self.keys[row].clone())
            .collect()
    }

    /// The line of the `position`th row on show.
    pub(super) fn line_of_visible(&self, position: usize) -> usize {
        if !self.layout.structured() {
            return position;
        }
        let rows = self.layout.visible_rows();
        rows.get(position)
            .and_then(|row| self.layout.position(Item::Row(*row)))
            .unwrap_or(position)
    }

    pub fn is_group_collapsed(&self, group: &str) -> bool {
        self.collapsed.contains(group)
    }

    pub fn set_group_collapsed(
        &mut self,
        group: impl Into<SharedString>,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) {
        let group = group.into();
        let changed = if collapsed {
            self.collapsed.insert(group.clone())
        } else {
            self.collapsed.remove(&group)
        };
        if changed {
            self.structure += 1;
            cx.emit(TableEvent::GroupToggled { group, collapsed });
            self.changed(cx);
        }
    }

    pub fn is_row_expanded(&self, row: &K) -> bool {
        self.expanded.contains(row)
    }

    pub fn set_row_expanded(&mut self, row: K, expanded: bool, cx: &mut Context<Self>) {
        let changed = if expanded {
            self.expanded.insert(row.clone())
        } else {
            self.expanded.remove(&row)
        };
        if changed {
            self.structure += 1;
            cx.emit(TableEvent::RowToggled { row, expanded });
            self.changed(cx);
        }
    }

    pub(crate) fn toggle_group(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(id) = self.groups.as_ref().and_then(|groups| groups.get(at)) else {
            return;
        };
        let (id, collapsed) = (id.id.clone(), self.collapsed.contains(&id.id));
        self.header_cursor = Some(at);
        self.set_group_collapsed(id, !collapsed, cx);
    }

    pub(crate) fn toggle_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(key) = self.keys.get(row).cloned() {
            let open = self.expanded.contains(&key);
            self.set_row_expanded(key, !open, cx);
        }
    }

    /// The group's checkbox from how many of its rows are selected,
    /// counted over the selection or the group, whichever is smaller.
    pub(crate) fn group_state(&self, at: usize) -> CheckboxState {
        let range = self.layout.group_rows(at);
        let mut selected = 0;
        if self.selection.len() < range.len() {
            for key in self.selection.rows() {
                self.each_row(key, |row| selected += usize::from(range.contains(&row)));
            }
        } else {
            let rows = &self.keys[range.clone()];
            selected = rows
                .iter()
                .filter(|key| self.selection.contains(*key))
                .count();
        }
        group::check_state(selected, range.len())
    }

    /// A click or Space on a group's checkbox: fills the group unless it is
    /// full, when it empties it.
    pub(crate) fn toggle_group_check(&mut self, at: usize, cx: &mut Context<Self>) {
        let range = self.layout.group_rows(at);
        let rows = &self.keys[range];
        if group::selects(self.group_state(at)) {
            self.selection.add(rows.iter().cloned());
        } else {
            self.selection.remove(rows);
        }
        self.header_cursor = Some(at);
        self.selected(cx);
    }

    /// Where `hits` sit along the scrollable length, 0 to 1, among the lines
    /// on show; a hit in a collapsed group has no line and is left out.
    pub fn marks(&self, hits: &BTreeSet<K>) -> Vec<f32> {
        let lines = self.layout.len().max(1) as f32;
        let mut marked = Vec::with_capacity(hits.len());
        for hit in hits {
            self.each_row(hit, |row| {
                marked.extend(self.layout.position(Item::Row(row)))
            });
        }
        marked.sort_unstable();
        marked.into_iter().map(|line| line as f32 / lines).collect()
    }

    /// The first line on show, from the scroll position.
    pub(crate) fn top_line(&self) -> usize {
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let row = crate::theme::components().table.row;
        (f32::from(-offset.min(px(0.))) / row) as usize
    }

    fn focus_line(&mut self, line: usize, cx: &mut Context<Self>) {
        match self.layout.at(line) {
            Item::Header(group) => self.header_cursor = Some(group),
            Item::Row(row) => {
                self.header_cursor = None;
                self.selection.select_only(self.keys[row].clone());
                cx.emit(TableEvent::SelectionChanged);
            }
        }
        self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
    }

    /// The tree grid's keys: Up and Down through headers and rows, Left and
    /// Right to collapse, expand and climb, Enter and Space on a header.
    /// `sideways` leaves Left and Right to a row's editable cells.
    pub(super) fn grouped_key(
        &mut self,
        event: &KeyDownEvent,
        sideways: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.layout.structured() || event.keystroke.modifiers.modified() {
            return false;
        }
        let here = match self.header_cursor {
            Some(group) => self.layout.position(Item::Header(group)),
            None => self
                .selection
                .cursor()
                .and_then(|key| self.position(key))
                .and_then(|row| self.layout.position(Item::Row(row))),
        };
        let at = here.map(|line| self.layout.at(line));
        let key = event.keystroke.key.as_str();
        match (key, at) {
            ("down" | "up", _) => {
                let line = self.layout.step(here, key == "down");
                self.focus_line(line, cx);
            }
            ("enter", Some(Item::Header(group))) => self.toggle_group(group, cx),
            ("space", Some(Item::Header(group))) => self.toggle_group_check(group, cx),
            ("left" | "right", Some(Item::Header(group))) => {
                let collapsed = self.collapsed.contains(
                    &self
                        .groups
                        .as_ref()
                        .map_or(SharedString::default(), |groups| groups[group].id.clone()),
                );
                match (key, collapsed) {
                    ("left", false) | ("right", true) => self.toggle_group(group, cx),
                    ("right", false) => {
                        let line = self.layout.step(here, true);
                        self.focus_line(line, cx);
                    }
                    _ => return false,
                }
            }
            ("left" | "right", Some(Item::Row(row))) if !sideways || self.row_nests(row) => {
                let nests = self.row_nests(row);
                let open = self.expanded.contains(&self.keys[row]);
                match (key, nests, open) {
                    ("left", true, true) | ("right", true, false) => self.toggle_row(row, cx),
                    ("left", ..) => {
                        let parent = self
                            .levels
                            .as_deref()
                            .and_then(|levels| group::parent(levels, row));
                        let target = match parent {
                            Some(parent) => self.layout.position(Item::Row(parent)),
                            None => self
                                .layout
                                .group_of(row)
                                .and_then(|group| self.layout.position(Item::Header(group))),
                        };
                        match target {
                            Some(line) => self.focus_line(line, cx),
                            None => return false,
                        }
                    }
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }

    fn row_nests(&self, row: usize) -> bool {
        self.levels
            .as_deref()
            .is_some_and(|levels| group::has_children(levels, row))
    }
}
