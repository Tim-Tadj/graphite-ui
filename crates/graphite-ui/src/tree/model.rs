//! The nodes of a tree and the pure maths over them: flattening the visible
//! rows under an expansion and a filter, tri-state checks, keyboard moves,
//! type-ahead and where a dragged node would drop.
use crate::expansion::Expansion;
use gpui_kit::SharedString;
use gpui_kit::base::CheckboxState;
use gpui_kit::component::IconNamed;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Load {
    #[default]
    Loaded,
    /// The children arrive once the node is first expanded.
    Lazy,
    Loading,
}

pub(super) struct Node<K> {
    pub key: K,
    pub label: SharedString,
    pub icon: Option<SharedString>,
    pub open_icon: Option<SharedString>,
    pub meta: Option<SharedString>,
    pub tag: Option<SharedString>,
    pub caption: bool,
    pub disabled: bool,
    pub container: bool,
    pub load: Load,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub depth: usize,
}

impl<K> Node<K> {
    /// Whether the node has, or may yet have, children to show.
    pub fn expandable(&self) -> bool {
        !self.children.is_empty() || self.load != Load::Loaded
    }
}

/// One node of a tree as the application describes it, keyed by `K`.
pub struct TreeItem<K> {
    node: Node<K>,
    children: Vec<TreeItem<K>>,
}

impl<K> TreeItem<K> {
    pub fn new(key: K, label: impl Into<SharedString>) -> Self {
        Self {
            node: Node {
                key,
                label: label.into(),
                icon: None,
                open_icon: None,
                meta: None,
                tag: None,
                caption: false,
                disabled: false,
                container: false,
                load: Load::Loaded,
                parent: None,
                children: Vec::new(),
                depth: 0,
            },
            children: Vec::new(),
        }
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.node.icon = Some(glyph.path());
        self
    }
    /// One icon while collapsed and another while expanded, as a folder has.
    pub fn icons(mut self, closed: impl IconNamed, open: impl IconNamed) -> Self {
        self.node.open_icon = Some(open.path());
        self.icon(closed)
    }
    /// Small muted text at the trailing edge, such as a count or a size.
    pub fn meta(mut self, text: impl Into<SharedString>) -> Self {
        self.node.meta = Some(text.into());
        self
    }
    pub fn tag(mut self, label: impl Into<SharedString>) -> Self {
        self.node.tag = Some(label.into());
        self
    }
    /// A quiet group heading that opens and closes on a single click.
    pub fn caption(mut self) -> Self {
        self.node.caption = true;
        self
    }
    /// Dimmed and inert, along with everything under it.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.node.disabled = disabled;
        self
    }
    /// Accepts dropped nodes even while it has no children, as an empty folder does.
    pub fn container(mut self) -> Self {
        self.node.container = true;
        self
    }
    /// The children are not known yet: the first expansion asks for them.
    pub fn lazy(mut self) -> Self {
        self.node.load = Load::Lazy;
        self
    }
    pub fn child(mut self, child: TreeItem<K>) -> Self {
        self.children.push(child);
        self
    }
    pub fn children(mut self, children: impl IntoIterator<Item = TreeItem<K>>) -> Self {
        self.children.extend(children);
        self
    }
}

/// Where a dragged node lands relative to the row it is dropped on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DropPosition {
    Before,
    After,
    Inside,
}

/// One visible row: its node and how its chevron stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Row {
    pub node: usize,
    /// The row of the parent, which always comes first.
    pub parent: Option<usize>,
    pub expandable: bool,
    pub open: bool,
}

/// The visible rows in display order, with their keys for the selection.
#[derive(Clone)]
pub(super) struct Flat<K> {
    pub rows: Vec<Row>,
    pub keys: Rc<[K]>,
}

/// The most levels of branch header that stay pinned above a scrolled tree.
pub(super) const STICKY_LEVELS: usize = 4;

/// Reports each branch header pinned over a tree scrolled `top` rows: its
/// level, which is also its slot from the top, and its row. A header is
/// pinned once its own row has scrolled above that slot. The stack is as
/// tall as the headers of the first row left uncovered under it need.
pub(super) fn sticky(
    rows: &[Row],
    depth: impl Fn(usize) -> usize,
    top: usize,
    mut pin: impl FnMut(usize, usize),
) {
    if rows.is_empty() {
        return;
    }
    let last = rows.len() - 1;
    let needed = |under: usize| {
        let mut at = under;
        while let Some(parent) = rows[at].parent {
            let level = depth(rows[parent].node);
            if parent < top + level {
                return level + 1;
            }
            at = parent;
        }
        0
    };
    let height = (0..STICKY_LEVELS)
        .find(|height| needed((top + height).min(last)) <= *height)
        .unwrap_or(STICKY_LEVELS);
    let mut at = (top + height).min(last);
    while let Some(parent) = rows[at].parent {
        let level = depth(rows[parent].node);
        if level < STICKY_LEVELS && parent < top + level {
            pin(level, parent);
        }
        at = parent;
    }
}

/// What an arrow key does from a row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Step {
    Stay,
    Cursor(usize),
    Open(usize),
    Close(usize),
}

fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// Text in the form labels are compared with.
pub(super) fn folded(text: &str) -> String {
    text.chars().map(fold).collect()
}

/// The bytes of `label` that match the folded `query`, ignoring case.
pub(super) fn find_match(label: &str, query: &str) -> Option<Range<usize>> {
    if query.is_empty() {
        return None;
    }
    label.char_indices().find_map(|(start, _)| {
        let mut rest = label[start..].char_indices();
        let mut end = start;
        for wanted in query.chars() {
            let (at, c) = rest.next()?;
            if fold(c) != wanted {
                return None;
            }
            end = start + at + c.len_utf8();
        }
        Some(start..end)
    })
}

/// The next of `count` labels after `from` that starts with the typed
/// `query`; one repeated character keeps cycling, a longer run refines in place.
pub(super) fn type_ahead<'a>(
    label: impl Fn(usize) -> &'a str,
    count: usize,
    from: Option<usize>,
    query: &str,
) -> Option<usize> {
    let query = folded(query);
    let mut typed = query.chars();
    let first = typed.next()?;
    let cycling = typed.all(|c| c == first);
    let needle = if cycling {
        &query[..first.len_utf8()]
    } else {
        &query[..]
    };
    let start = match from {
        Some(from) if cycling => from + 1,
        Some(from) => from,
        None => 0,
    };
    (0..count)
        .map(|offset| (start + offset) % count)
        .find(|index| find_match(label(*index), needle).is_some_and(|found| found.start == 0))
}

/// The row under a pointer `y` pixels into the rows, and how far down that
/// row the pointer is, from 0 to 1.
pub(super) fn drop_row(y: f32, row_height: f32, rows: usize) -> Option<(usize, f32)> {
    if y < 0. || rows == 0 {
        return None;
    }
    let row = (y / row_height) as usize;
    (row < rows).then(|| (row, y / row_height - row as f32))
}

/// Where a drop lands in a row: its edges insert before or after, and the
/// middle of a container drops inside. An open container takes the node as
/// its first child rather than after itself.
pub(super) fn drop_position(fraction: f32, container: bool, open: bool) -> DropPosition {
    const EDGE: f32 = 0.25;
    match (container, fraction) {
        (true, f) if f < EDGE => DropPosition::Before,
        (true, f) if f > 1. - EDGE && !open => DropPosition::After,
        (true, _) => DropPosition::Inside,
        (false, f) if f < 0.5 => DropPosition::Before,
        (false, _) => DropPosition::After,
    }
}

pub(super) struct Model<K> {
    pub nodes: Vec<Node<K>>,
    pub roots: Vec<usize>,
    index: BTreeMap<K, usize>,
}

impl<K> Default for Model<K> {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            roots: Vec::new(),
            index: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Clone> Model<K> {
    pub fn new(items: Vec<TreeItem<K>>) -> Self {
        let mut model = Self::default();
        model.roots = model.insert(None, items);
        model
    }

    /// Adds `items` under `parent`; a parent always precedes its children.
    fn insert(&mut self, parent: Option<usize>, items: Vec<TreeItem<K>>) -> Vec<usize> {
        let (depth, disabled) = parent.map_or((0, false), |parent| {
            let parent = &self.nodes[parent];
            (parent.depth + 1, parent.disabled)
        });
        items
            .into_iter()
            .map(|item| {
                let at = self.nodes.len();
                self.index.insert(item.node.key.clone(), at);
                self.nodes.push(Node {
                    parent,
                    depth,
                    disabled: disabled || item.node.disabled,
                    ..item.node
                });
                self.nodes[at].children = self.insert(Some(at), item.children);
                at
            })
            .collect()
    }

    pub fn label(&self, node: usize) -> String {
        self.nodes[node].label.to_string()
    }

    pub fn get(&self, key: &K) -> Option<usize> {
        self.index.get(key).copied()
    }

    pub fn key(&self, node: usize) -> &K {
        &self.nodes[node].key
    }

    /// Replaces the children of `key`, as when a lazy node has loaded.
    pub fn set_children(&mut self, key: &K, items: Vec<TreeItem<K>>) -> Option<usize> {
        let node = self.get(key)?;
        for old in self.descendants(node) {
            self.index.remove(&self.nodes[old].key);
            self.nodes[old].parent = None;
        }
        self.nodes[node].children = self.insert(Some(node), items);
        self.nodes[node].load = Load::Loaded;
        Some(node)
    }

    /// Adds `items` as children of `parent`, or as roots, from child index `at`.
    pub fn extend(
        &mut self,
        parent: Option<usize>,
        at: usize,
        items: Vec<TreeItem<K>>,
    ) -> Range<usize> {
        let added = self.insert(parent, items);
        let list = match parent {
            Some(parent) => &mut self.nodes[parent].children,
            None => &mut self.roots,
        };
        let at = at.min(list.len());
        let count = added.len();
        list.splice(at..at, added);
        if let Some(parent) = parent {
            self.nodes[parent].load = Load::Loaded;
        }
        at..at + count
    }

    /// Splices the rows of the children `added` of an unfiltered tree's `parent`
    /// into `flat` in place, as a full flatten would have placed them. Returns
    /// false, leaving `flat` alone, when `parent` shows no children.
    pub fn splice(
        &self,
        flat: &mut Flat<K>,
        parent: Option<usize>,
        added: Range<usize>,
        expanded: &Expansion<K>,
    ) -> bool {
        let siblings = parent.map_or(&self.roots, |parent| &self.nodes[parent].children);
        let (first, after) = match parent {
            Some(parent) => match flat.rows.iter().position(|row| row.node == parent) {
                Some(at) if flat.rows[at].open => (at + 1, Some(at)),
                _ => return false,
            },
            None => (0, None),
        };
        let depth = |row: &Row| self.nodes[row.node].depth;
        let at = match siblings.get(added.end) {
            Some(next) => flat.rows[first..].iter().position(|row| row.node == *next),
            None => {
                let level = parent.map_or(0, |parent| self.nodes[parent].depth + 1);
                let tail = flat.rows[first..].iter();
                Some(tail.take_while(|row| depth(row) >= level).count())
            }
        };
        let Some(at) = at.map(|at| first + at) else {
            return false;
        };
        let mut row_of = vec![0; self.nodes.len()];
        if let Some((parent, row)) = parent.zip(after) {
            row_of[parent] = row;
        }
        let rows = self.walk(
            &siblings[added],
            at,
            None,
            expanded,
            &BTreeSet::new(),
            &mut row_of,
        );
        let count = rows.len();
        for row in &mut flat.rows[at..] {
            if let Some(parent) = row.parent.as_mut().filter(|parent| **parent >= at) {
                *parent += count;
            }
        }
        let mut keys = Vec::with_capacity(flat.keys.len() + count);
        keys.extend_from_slice(&flat.keys[..at]);
        keys.extend(rows.iter().map(|row| self.key(row.node).clone()));
        keys.extend_from_slice(&flat.keys[at..]);
        flat.keys = keys.into();
        flat.rows.splice(at..at, rows);
        true
    }

    /// Every node under `node`, parents before their children.
    pub fn descendants(&self, node: usize) -> Vec<usize> {
        let mut found = Vec::new();
        let mut stack: Vec<usize> = self.nodes[node].children.iter().rev().copied().collect();
        while let Some(next) = stack.pop() {
            found.push(next);
            stack.extend(self.nodes[next].children.iter().rev());
        }
        found
    }

    /// The parent of `node`, then its parent, up to a root.
    pub fn ancestors(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.nodes[node].parent, |at| self.nodes[*at].parent)
    }

    pub fn siblings(&self, node: usize) -> &[usize] {
        match self.nodes[node].parent {
            Some(parent) => &self.nodes[parent].children,
            None => &self.roots,
        }
    }

    /// The rows on display. Without a filter a branch shows its children
    /// while `expanded` holds it. With one, only matching nodes and their
    /// ancestors show, every ancestor open unless `collapsed` holds it.
    pub fn flatten(
        &self,
        expanded: &Expansion<K>,
        filter: &str,
        collapsed: &BTreeSet<K>,
    ) -> Flat<K> {
        let kept = (!filter.is_empty()).then(|| {
            let mut kept: Vec<bool> = self
                .nodes
                .iter()
                .map(|node| find_match(&node.label, filter).is_some())
                .collect();
            for at in (0..self.nodes.len()).rev() {
                if let (true, Some(parent)) = (kept[at], self.nodes[at].parent) {
                    kept[parent] = true;
                }
            }
            kept
        });
        let mut row_of = vec![0; self.nodes.len()];
        let rows = self.walk(
            &self.roots,
            0,
            kept.as_deref(),
            expanded,
            collapsed,
            &mut row_of,
        );
        let keys = rows.iter().map(|row| self.key(row.node).clone()).collect();
        Flat { rows, keys }
    }

    /// The rows of `roots` and everything open under them, numbered from `base`;
    /// `row_of` holds the row of each node placed so far.
    fn walk(
        &self,
        roots: &[usize],
        base: usize,
        kept: Option<&[bool]>,
        expanded: &Expansion<K>,
        collapsed: &BTreeSet<K>,
        row_of: &mut [usize],
    ) -> Vec<Row> {
        let shown = |at: &usize| kept.is_none_or(|kept| kept[*at]);
        let mut rows: Vec<Row> = Vec::new();
        let mut stack: Vec<usize> = roots.iter().rev().copied().filter(&shown).collect();
        while let Some(at) = stack.pop() {
            let node = &self.nodes[at];
            let (expandable, open) = match kept {
                Some(_) => {
                    let expandable = node.children.iter().any(&shown);
                    (expandable, expandable && !collapsed.contains(&node.key))
                }
                None => (node.expandable(), expanded.is_open(&node.key)),
            };
            let open = expandable && open;
            row_of[at] = base + rows.len();
            rows.push(Row {
                node: at,
                parent: node.parent.map(|parent| row_of[parent]),
                expandable,
                open,
            });
            if open {
                stack.extend(node.children.iter().rev().copied().filter(&shown));
            }
        }
        rows
    }

    /// The checkbox every node shows: a leaf is checked when `checked` holds
    /// it, and a branch reflects the leaves under it.
    pub fn check_states(&self, checked: &BTreeSet<K>) -> Vec<CheckboxState> {
        let mut counts: Vec<(usize, usize)> = self
            .nodes
            .iter()
            .map(|node| match node.children.is_empty() {
                true => (usize::from(checked.contains(&node.key)), 1),
                false => (0, 0),
            })
            .collect();
        for at in (0..self.nodes.len()).rev() {
            if let Some(parent) = self.nodes[at].parent {
                counts[parent].0 += counts[at].0;
                counts[parent].1 += counts[at].1;
            }
        }
        counts
            .into_iter()
            .map(|count| match count {
                (0, _) => CheckboxState::Unchecked,
                (on, total) if on == total => CheckboxState::Checked,
                _ => CheckboxState::Indeterminate,
            })
            .collect()
    }

    /// The leaves a click on the checkbox of `node` changes: the node itself
    /// or every enabled leaf under it.
    fn checkable_leaves(&self, node: usize) -> Vec<usize> {
        std::iter::once(node)
            .chain(self.descendants(node))
            .filter(|at| self.nodes[*at].children.is_empty() && !self.nodes[*at].disabled)
            .collect()
    }

    /// Checks every enabled leaf of `node`, or clears them if all were checked.
    pub fn toggle_check(&self, checked: &mut BTreeSet<K>, node: usize) {
        let leaves = self.checkable_leaves(node);
        let on = !leaves.iter().all(|leaf| checked.contains(self.key(*leaf)));
        for leaf in leaves {
            if on {
                checked.insert(self.key(leaf).clone());
            } else {
                checked.remove(self.key(leaf));
            }
        }
    }

    /// Right opens a closed branch, then steps to its first child; Left closes
    /// an open branch, then steps to the parent.
    pub fn arrow(&self, rows: &[Row], at: usize, right: bool) -> Step {
        let row = rows[at];
        match (right, row.expandable, row.open) {
            (true, true, false) => Step::Open(row.node),
            (true, true, true) => Step::Cursor(at + 1),
            (false, true, true) => Step::Close(row.node),
            (false, ..) => {
                let parent = self.nodes[row.node].parent;
                rows[..at]
                    .iter()
                    .rposition(|above| Some(above.node) == parent)
                    .map_or(Step::Stay, Step::Cursor)
            }
            (true, false, _) => Step::Stay,
        }
    }

    /// Whether `dragged` nodes may drop on `target`: never on themselves or
    /// inside their own subtrees.
    pub fn accepts(&self, dragged: &[usize], target: usize) -> bool {
        !std::iter::once(target)
            .chain(self.ancestors(target))
            .any(|at| dragged.contains(&at))
    }

    /// `nodes` without those that have an ancestor among them.
    pub fn outermost(&self, nodes: &[usize]) -> Vec<usize> {
        nodes
            .iter()
            .copied()
            .filter(|node| !self.ancestors(*node).any(|above| nodes.contains(&above)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CheckboxState::{Checked, Indeterminate, Unchecked};

    type Item = TreeItem<&'static str>;

    fn leaf(key: &'static str) -> Item {
        TreeItem::new(key, key)
    }

    fn branch(key: &'static str, children: impl IntoIterator<Item = Item>) -> Item {
        leaf(key).children(children)
    }

    /// Project
    /// ├ Sheets ─ A-101 Plan, A-201 Elevations, Details ─ A-501 Wall, A-502 Roof
    /// ├ Xrefs (lazy)
    /// └ Standards ─ Layers.dws, Plot.ctb (disabled)
    fn project() -> Model<&'static str> {
        Model::new(vec![branch(
            "Project",
            [
                branch(
                    "Sheets",
                    [
                        leaf("A-101 Plan"),
                        leaf("A-201 Elevations"),
                        branch("Details", [leaf("A-501 Wall"), leaf("A-502 Roof")]),
                    ],
                ),
                leaf("Xrefs").lazy(),
                branch(
                    "Standards",
                    [leaf("Layers.dws"), leaf("Plot.ctb").disabled(true)],
                ),
            ],
        )])
    }

    fn shown(
        model: &Model<&'static str>,
        open: &[&'static str],
        filter: &str,
        collapsed: &[&'static str],
    ) -> Vec<String> {
        let expanded: Expansion<&str> = open.iter().copied().collect();
        let collapsed = collapsed.iter().copied().collect();
        let flat = model.flatten(&expanded, &folded(filter.trim()), &collapsed);
        assert_eq!(flat.rows.len(), flat.keys.len());
        flat.rows
            .iter()
            .map(|row| {
                let node = &model.nodes[row.node];
                let mark = match (row.expandable, row.open) {
                    (true, true) => "v ",
                    (true, false) => "> ",
                    _ => "",
                };
                format!("{}{mark}{}", ". ".repeat(node.depth), node.key)
            })
            .collect()
    }

    #[test]
    fn flattening_follows_the_expansion_and_the_filter_then_restores() {
        let model = project();
        let open = ["Project", "Sheets"];
        let expanded = [
            "v Project",
            ". v Sheets",
            ". . A-101 Plan",
            ". . A-201 Elevations",
            ". . > Details",
            ". > Xrefs",
            ". > Standards",
        ];
        for (open, filter, collapsed, expected) in [
            (&[][..], "", &[][..], &["> Project"][..]),
            (&["Sheets"], "", &[], &["> Project"]),
            (&open, "", &[], &expanded),
            (
                &open,
                " ROOF ",
                &[],
                &[
                    "v Project",
                    ". v Sheets",
                    ". . v Details",
                    ". . . A-502 Roof",
                ],
            ),
            (
                &[],
                "a-",
                &["Details"],
                &[
                    "v Project",
                    ". v Sheets",
                    ". . A-101 Plan",
                    ". . A-201 Elevations",
                    ". . > Details",
                ],
            ),
            (
                &open,
                "s",
                &["Sheets"],
                &[
                    "v Project",
                    ". > Sheets",
                    ". Xrefs",
                    ". v Standards",
                    ". . Layers.dws",
                ],
            ),
            (&open, "nothing", &[], &[]),
            (&open, "", &["Sheets"], &expanded),
        ] {
            assert_eq!(
                shown(&model, open, filter, collapsed),
                expected,
                "{filter:?}"
            );
        }
    }

    #[test]
    fn matches_ignore_case_and_report_the_bytes_to_highlight() {
        for (label, query, expected) in [
            ("A-501 Wall Details", "wall", Some(6..10)),
            ("A-501 Wall Details", "DETAILS", Some(11..18)),
            ("Élévations Nord", "nord", Some(13..17)),
            ("Élévations", "élé", Some(0..5)),
            ("Roof", "roofs", None),
            ("Roof", "", None),
        ] {
            assert_eq!(
                find_match(label, &folded(query)),
                expected,
                "{label} {query}"
            );
        }
    }

    #[test]
    fn a_parent_checks_its_enabled_leaves_and_shows_a_partial_state() {
        let model = project();
        let mut checked = BTreeSet::new();
        let state = |checked: &BTreeSet<&str>, key: &str| {
            model.check_states(checked)[model.get(&key).unwrap()]
        };
        for (toggled, expected) in [
            (
                "A-501 Wall",
                [Indeterminate, Indeterminate, Indeterminate, Unchecked],
            ),
            (
                "Details",
                [Indeterminate, Indeterminate, Checked, Unchecked],
            ),
            ("Sheets", [Indeterminate, Checked, Checked, Unchecked]),
            (
                "Standards",
                [Indeterminate, Checked, Checked, Indeterminate],
            ),
            ("Standards", [Indeterminate, Checked, Checked, Unchecked]),
            ("Project", [Indeterminate, Checked, Checked, Indeterminate]),
            ("Project", [Unchecked, Unchecked, Unchecked, Unchecked]),
            ("Xrefs", [Indeterminate, Unchecked, Unchecked, Unchecked]),
        ] {
            model.toggle_check(&mut checked, model.get(&toggled).unwrap());
            let states =
                ["Project", "Sheets", "Details", "Standards"].map(|key| state(&checked, key));
            assert_eq!(states, expected, "{toggled}");
        }
        assert_eq!(
            checked,
            BTreeSet::from(["Xrefs"]),
            "an unloaded branch is a leaf"
        );
        assert!(
            !checked.contains("Plot.ctb"),
            "a disabled leaf keeps its state"
        );
    }

    #[test]
    fn arrows_open_close_and_step_between_parent_and_child() {
        let model = project();
        let expanded: Expansion<&str> = ["Project", "Sheets"].into_iter().collect();
        let flat = model.flatten(&expanded, "", &BTreeSet::new());
        let node = |key: &'static str| model.get(&key).unwrap();
        for (at, right, expected) in [
            (0, true, Step::Cursor(1)),
            (1, true, Step::Cursor(2)),
            (2, true, Step::Stay),
            (4, true, Step::Open(node("Details"))),
            (5, true, Step::Open(node("Xrefs"))),
            (0, false, Step::Close(node("Project"))),
            (1, false, Step::Close(node("Sheets"))),
            (3, false, Step::Cursor(1)),
            (4, false, Step::Cursor(1)),
            (6, false, Step::Cursor(0)),
        ] {
            assert_eq!(model.arrow(&flat.rows, at, right), expected, "{at} {right}");
        }
        let closed = model.flatten(&Expansion::default(), "", &BTreeSet::new());
        assert_eq!(model.arrow(&closed.rows, 0, false), Step::Stay);
        let siblings: Vec<&str> = model
            .siblings(node("Xrefs"))
            .iter()
            .map(|at| *model.key(*at))
            .collect();
        assert_eq!(siblings, ["Sheets", "Xrefs", "Standards"], "what * expands");
        assert_eq!(model.siblings(node("Project")), [node("Project")]);
    }

    #[test]
    fn type_ahead_cycles_one_letter_and_refines_a_longer_run() {
        let labels = [
            "Project",
            "Sheets",
            "A-101 Plan",
            "Standards",
            "sheet index",
        ];
        let label = |index: usize| labels[index];
        for (from, query, expected) in [
            (None, "s", Some(1)),
            (Some(1), "s", Some(3)),
            (Some(3), "S", Some(4)),
            (Some(4), "s", Some(1)),
            (Some(1), "ss", Some(3)),
            (Some(1), "st", Some(3)),
            (Some(1), "sh", Some(1)),
            (Some(1), "shee", Some(1)),
            (Some(1), "sheet ", Some(4)),
            (Some(0), "a-1", Some(2)),
            (Some(0), "x", None),
            (Some(0), "", None),
        ] {
            assert_eq!(
                type_ahead(label, labels.len(), from, query),
                expected,
                "{from:?} {query:?}"
            );
        }
        assert_eq!(type_ahead(label, 0, None, "s"), None);
    }

    #[test]
    fn a_drop_lands_before_after_or_inside_but_never_in_its_own_subtree() {
        use DropPosition::{After, Before, Inside};
        for (y, rows, expected) in [
            (0., 3, Some((0, 0.))),
            (41.9, 3, Some((1, 0.5))),
            (83.9, 3, Some((2, 1.))),
            (84., 3, None),
            (-1., 3, None),
            (10., 0, None),
        ] {
            let found = drop_row(y, 28., rows).map(|(row, part)| (row, (part * 2.).round() / 2.));
            assert_eq!(found, expected, "{y}");
        }
        for (fraction, container, open, expected) in [
            (0.1, false, false, Before),
            (0.49, false, false, Before),
            (0.5, false, false, After),
            (0.1, true, false, Before),
            (0.5, true, false, Inside),
            (0.9, true, false, After),
            (0.9, true, true, Inside),
            (0.1, true, true, Before),
        ] {
            assert_eq!(
                drop_position(fraction, container, open),
                expected,
                "{fraction} {container} {open}"
            );
        }
        let model = project();
        let node = |key: &'static str| model.get(&key).unwrap();
        for (dragged, target, expected) in [
            (&["Details"][..], "Standards", true),
            (&["Details"], "Details", false),
            (&["Details"], "A-501 Wall", false),
            (&["Details"], "Sheets", true),
            (&["Sheets", "Xrefs"], "A-502 Roof", false),
            (&["A-101 Plan", "Xrefs"], "Details", true),
        ] {
            let dragged: Vec<usize> = dragged.iter().map(|key| node(key)).collect();
            assert_eq!(model.accepts(&dragged, node(target)), expected, "{target}");
        }
        let moved = [node("Sheets"), node("A-501 Wall"), node("Xrefs")];
        assert_eq!(model.outermost(&moved), [node("Sheets"), node("Xrefs")]);
    }

    #[test]
    fn loaded_children_replace_the_old_ones_and_inherit_a_disabled_parent() {
        let mut model = project();
        assert_eq!(model.nodes[model.get(&"Xrefs").unwrap()].load, Load::Lazy);
        let xrefs = model
            .set_children(&"Xrefs", vec![leaf("Site.dwg"), leaf("Grid.dwg")])
            .unwrap();
        assert_eq!(model.nodes[xrefs].load, Load::Loaded);
        assert_eq!(model.nodes[model.get(&"Grid.dwg").unwrap()].depth, 2);
        model.set_children(&"Xrefs", vec![leaf("Survey.dwg")]);
        assert_eq!(model.get(&"Site.dwg"), None);
        assert_eq!(
            model.descendants(xrefs),
            [model.get(&"Survey.dwg").unwrap()]
        );
        assert_eq!(model.set_children(&"Missing", Vec::new()), None);

        let model = Model::new(vec![
            branch("Frozen", [branch("Group", [leaf("Layer")])]).disabled(true),
        ]);
        assert!(model.nodes.iter().all(|node| node.disabled));
    }

    #[test]
    fn extending_inserts_children_in_order_and_resolves_a_lazy_parent() {
        let mut model = project();
        let xrefs = model.get(&"Xrefs").unwrap();
        model.extend(Some(xrefs), 0, vec![leaf("b"), leaf("d")]);
        model.extend(Some(xrefs), 1, vec![leaf("c")]);
        model.extend(Some(xrefs), usize::MAX, vec![leaf("e")]);
        model.extend(None, 0, vec![leaf("First")]);
        let keys = |nodes: &[usize]| nodes.iter().map(|at| *model.key(*at)).collect::<Vec<_>>();
        assert_eq!(keys(&model.nodes[xrefs].children), ["b", "c", "d", "e"]);
        assert_eq!(keys(&model.roots), ["First", "Project"]);
        assert_eq!(model.nodes[xrefs].load, Load::Loaded);
        assert_eq!(model.nodes[model.get(&"c").unwrap()].depth, 2);
    }

    #[test]
    fn splicing_rows_in_matches_flattening_again() {
        let open: Expansion<&str> = ["Project", "Sheets", "Details", "Xrefs", "New"]
            .into_iter()
            .collect();
        let new = || branch("New", [leaf("n1"), leaf("n2")]);
        let cases = [
            (Some("Sheets"), 0, vec![leaf("x")], true),
            (Some("Sheets"), usize::MAX, vec![new(), leaf("y")], true),
            (Some("Details"), 1, vec![leaf("x"), new()], true),
            (Some("Xrefs"), 0, vec![leaf("x")], true),
            (Some("Project"), 1, vec![leaf("x")], true),
            (None, 0, vec![new()], true),
            (None, usize::MAX, vec![leaf("x")], true),
            (Some("Standards"), 0, vec![leaf("x")], false),
        ];
        for (parent, at, items, spliced) in cases {
            let mut model = project();
            let mut flat = model.flatten(&open, "", &BTreeSet::new());
            let parent = parent.map(|key| model.get(&key).unwrap());
            let added = model.extend(parent, at, items);
            let done = model.splice(&mut flat, parent, added, &open);
            assert_eq!(done, spliced, "{parent:?} {at}");
            if done {
                let fresh = model.flatten(&open, "", &BTreeSet::new());
                assert_eq!(flat.rows, fresh.rows, "{parent:?} {at}");
                assert_eq!(flat.keys, fresh.keys, "{parent:?} {at}");
            }
        }
    }

    #[test]
    fn at_most_four_levels_of_headers_pin() {
        let levels = ["b0", "b1", "b2", "b3", "b4", "b5"];
        let chain = levels
            .iter()
            .rev()
            .fold(leaf("leaf"), |inner, key| branch(key, [inner]));
        let model = Model::new(vec![chain]);
        let all: Expansion<&str> = levels.into_iter().collect();
        let flat = model.flatten(&all, "", &BTreeSet::new());
        let depth = |node: usize| model.nodes[node].depth;
        let mut pins = Vec::new();
        sticky(&flat.rows, depth, 6, |slot, _| pins.push(slot));
        pins.sort();
        assert_eq!(pins, [0, 1, 2, 3]);
    }

    #[test]
    fn headers_pin_once_their_rows_scroll_above_their_slot() {
        let all: Expansion<&str> = ["Project", "Sheets", "Details", "Standards"]
            .into_iter()
            .collect();
        let model = project();
        let flat = model.flatten(&all, "", &BTreeSet::new());
        let depth = |node: usize| model.nodes[node].depth;
        let pinned = |top: usize| {
            let mut pins = Vec::new();
            sticky(&flat.rows, depth, top, |slot, row| pins.push((slot, row)));
            pins.sort();
            pins.iter()
                .map(|(slot, row)| (*slot, *model.key(flat.rows[*row].node)))
                .collect::<Vec<_>>()
        };
        // Project, Sheets, A-101, A-201, Details, A-501, A-502, Xrefs, Standards, Layers, Plot
        for (top, expected) in [
            (0, vec![]),
            (1, vec![(0, "Project"), (1, "Sheets")]),
            (3, vec![(0, "Project"), (1, "Sheets"), (2, "Details")]),
            (5, vec![(0, "Project")]),
            (7, vec![(0, "Project")]),
            (9, vec![(0, "Project"), (1, "Standards")]),
            (99, vec![(0, "Project"), (1, "Standards")]),
        ] {
            assert_eq!(pinned(top), expected, "top {top}");
        }
        sticky(&[], depth, 3, |_, _| unreachable!());
    }
}
