//! What a tree keeps between renders: its nodes, which of them are open,
//! selected and checked, the filter, lazy loads in flight and the drop a drag
//! points at. Cell editing, column widths, focus and scroll live in the
//! [`TableState`] it owns, so a tree edits exactly as a table does.
use super::model::{
    DropPosition, Flat, Load, Model, Step, TreeItem, drop_position, drop_row, find_match, folded,
    type_ahead,
};
use crate::expansion::Expansion;
use crate::selection::Selection;
use crate::table::{CellValue, Column, Sort, TableEvent, TableState};
use crate::theme;
use gpui_kit::base::CheckboxState;
use gpui_kit::{
    App, AppContext, ClickEvent, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, Modifiers, ScrollStrategy, SharedString, Subscription, Window, point, px,
};
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A second click this long after the first renames instead of activating.
const SLOW_CLICK: Duration = Duration::from_millis(500);
/// Characters typed closer together than this extend one type-ahead search.
const TYPE_AHEAD: Duration = Duration::from_millis(900);

/// What a tree reports to the application that owns its data.
#[derive(Clone, Debug, PartialEq)]
pub enum TreeEvent<K> {
    SelectionChanged,
    /// Enter or a double-click on a leaf.
    Activated(K),
    /// A branch opened. `load` asks for the children of a lazy branch, which
    /// shows a spinner until [`TreeState::set_children`] supplies them.
    Expanded {
        key: K,
        load: bool,
    },
    Collapsed(K),
    CheckChanged,
    /// Nodes were dropped before, after or inside `target`; the application
    /// moves them in its data and calls [`TreeState::set_items`].
    Moved {
        keys: Vec<K>,
        target: K,
        position: DropPosition,
    },
    Renamed {
        key: K,
        label: SharedString,
    },
    /// A cell editor of a tree table committed a valid value.
    Commit {
        row: K,
        column: SharedString,
        value: CellValue,
    },
    /// The browse button of a path cell was pressed.
    Browse {
        row: K,
        column: SharedString,
    },
    /// A sortable header was clicked; the application reorders siblings.
    Sort(Sort),
}

/// What the element asks of the state each frame.
#[derive(Clone, Copy, Default)]
pub(super) struct Options {
    pub multi: bool,
    pub checkable: bool,
    pub renamable: bool,
    pub movable: bool,
}

/// What an icon toggle does when it is clicked or, from the keyboard, when
/// Space is pressed on its row.
pub(super) type Toggle = Rc<dyn Fn(Modifiers, &mut Window, &mut App)>;

/// The row a drag started on; the selection it belongs to moves with it.
pub(super) struct TreeDrag<K> {
    pub tree: EntityId,
    pub key: K,
}

/// What one frame is drawn from.
pub(super) struct Frame<K> {
    pub flat: Rc<Flat<K>>,
    pub widths: Rc<[f32]>,
    pub checks: Option<Rc<[CheckboxState]>>,
    /// The parent of the cursor's node, whose indent guide is drawn stronger.
    pub guide: Option<usize>,
}

pub struct TreeState<K> {
    pub(super) grid: Entity<TableState<K>>,
    pub(super) model: Model<K>,
    expanded: Expansion<K>,
    checked: BTreeSet<K>,
    query: SharedString,
    filter: String,
    /// Branches closed by hand while the filter holds everything else open.
    collapsed: BTreeSet<K>,
    flat: Option<Rc<Flat<K>>>,
    checks: Option<Rc<[CheckboxState]>>,
    options: Options,
    label_column: SharedString,
    typed: Option<(String, Instant)>,
    clicked: Option<(K, Instant)>,
    pub(super) drop: Option<(K, DropPosition)>,
    /// The first icon toggle of the cursor row, as last drawn.
    pub(super) primary: Option<(K, Toggle)>,
    host: Option<EntityId>,
    _grid: Subscription,
}

impl<K: 'static> EventEmitter<TreeEvent<K>> for TreeState<K> {}

impl<K: 'static> Focusable for TreeState<K> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.grid.read(cx).focus.clone()
    }
}

impl<K: Ord + Clone + 'static> TreeState<K> {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let grid = cx.new(|cx| TableState::new(window, cx));
        let _grid = cx.subscribe(&grid, Self::grid_event);
        Self {
            grid,
            model: Model::default(),
            expanded: Expansion::default(),
            checked: BTreeSet::new(),
            query: SharedString::default(),
            filter: String::new(),
            collapsed: BTreeSet::new(),
            flat: None,
            checks: None,
            options: Options::default(),
            label_column: SharedString::default(),
            typed: None,
            clicked: None,
            drop: None,
            primary: None,
            host: None,
            _grid,
        }
    }

    /// Replaces the nodes. Expansion, selection and checks are kept by key,
    /// and a lazy branch that is still open asks for its children again.
    pub fn set_items(
        &mut self,
        items: impl IntoIterator<Item = TreeItem<K>>,
        cx: &mut Context<Self>,
    ) {
        self.model = Model::new(items.into_iter().collect());
        let model = &self.model;
        self.grid.update(cx, |grid, _| {
            grid.selection.retain(|key| model.get(key).is_some())
        });
        let reopened: Vec<usize> = self
            .expanded
            .keys()
            .iter()
            .filter_map(|key| self.model.get(key))
            .collect();
        for node in reopened {
            if self.request_load(node) {
                let key = self.model.key(node).clone();
                cx.emit(TreeEvent::Expanded { key, load: true });
            }
        }
        self.rebuilt(cx);
    }

    /// Supplies the children of a branch, as when a lazy one has loaded. A
    /// checked lazy branch passes its check on to them.
    pub fn set_children(
        &mut self,
        key: &K,
        items: impl IntoIterator<Item = TreeItem<K>>,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.model.set_children(key, items.into_iter().collect()) else {
            return;
        };
        if !self.model.nodes[node].children.is_empty() && self.checked.remove(key) {
            self.model.toggle_check(&mut self.checked, node);
        }
        self.rebuilt(cx);
    }

    /// Adds `items` after the children of `parent`, or after the roots. The
    /// first visible row stays where it is on screen, so rows that arrive
    /// above it, or far below, do not make the list jump.
    pub fn extend(
        &mut self,
        parent: Option<&K>,
        items: impl IntoIterator<Item = TreeItem<K>>,
        cx: &mut Context<Self>,
    ) {
        self.extend_at(parent, usize::MAX, items, cx);
    }

    /// Like [`Self::extend`], inserting from child index `at`, as when the
    /// results of a page arrive after those of a later one.
    pub fn extend_at(
        &mut self,
        parent: Option<&K>,
        at: usize,
        items: impl IntoIterator<Item = TreeItem<K>>,
        cx: &mut Context<Self>,
    ) {
        let node = match parent {
            Some(key) => match self.model.get(key) {
                Some(node) => Some(node),
                None => return,
            },
            None => None,
        };
        let anchor = self.anchor(cx);
        let added = self.model.extend(node, at, items.into_iter().collect());
        if let Some((node, key)) = node.zip(parent)
            && !self.model.nodes[node].children.is_empty()
            && self.checked.remove(key)
        {
            self.model.toggle_check(&mut self.checked, node);
        }
        let spliced = self.filter.is_empty()
            && self.flat.as_mut().is_some_and(|flat| {
                self.model
                    .splice(Rc::make_mut(flat), node, added, &self.expanded)
            });
        if spliced {
            self.checks = None;
            self.changed(cx);
        } else {
            self.rebuilt(cx);
        }
        if let Some((key, above)) = anchor {
            self.scroll_to_anchor(&key, above, cx);
        }
    }

    /// The first visible row of a scrolled tree and how far it is scrolled off.
    fn anchor(&mut self, cx: &App) -> Option<(K, f32)> {
        let row = theme::metrics().row;
        let scrolled = -f32::from(self.grid.read(cx).scroll.0.borrow().base_handle.offset().y);
        let first = (scrolled > 0.).then(|| (scrolled / row) as usize)?;
        let key = self.flat().keys.get(first)?.clone();
        Some((key, scrolled - first as f32 * row))
    }

    fn scroll_to_anchor(&mut self, key: &K, above: f32, cx: &App) {
        let Some(at) = self.position(key) else {
            return;
        };
        let scroll = self.grid.read(cx).scroll.0.borrow();
        let x = scroll.base_handle.offset().x;
        let y = at as f32 * theme::metrics().row + above;
        scroll.base_handle.set_offset(point(x, px(-y)));
    }

    pub fn is_loading(&self, key: &K) -> bool {
        self.model
            .get(key)
            .is_some_and(|node| self.model.nodes[node].load == Load::Loading)
    }

    pub fn expansion(&self) -> &Expansion<K> {
        &self.expanded
    }

    /// Replaces the open branches, e.g. with the set a project was saved with.
    pub fn set_expansion(&mut self, expansion: Expansion<K>, cx: &mut Context<Self>) {
        self.expanded = expansion;
        self.rebuilt(cx);
    }

    pub fn is_expanded(&self, key: &K) -> bool {
        self.expanded.is_open(key)
    }

    pub fn expand(&mut self, key: &K, cx: &mut Context<Self>) {
        if let Some(node) = self.model.get(key) {
            self.set_open(node, true, cx);
        }
    }

    pub fn collapse(&mut self, key: &K, cx: &mut Context<Self>) {
        if let Some(node) = self.model.get(key) {
            self.set_open(node, false, cx);
        }
    }

    pub fn toggle(&mut self, key: &K, cx: &mut Context<Self>) {
        if let Some(node) = self.model.get(key) {
            let open = !self.is_open(node);
            self.set_open(node, open, cx);
        }
    }

    fn branches(&self) -> impl Iterator<Item = K> + '_ {
        self.model
            .nodes
            .iter()
            .filter(|node| !node.children.is_empty())
            .map(|node| node.key.clone())
    }

    /// Opens every loaded branch, without reporting each one.
    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        if self.filter.is_empty() {
            let branches: Vec<K> = self.branches().collect();
            self.expanded.extend(branches);
        } else {
            self.collapsed.clear();
        }
        self.rebuilt(cx);
    }

    /// Closes every branch, without reporting each one.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        if self.filter.is_empty() {
            self.expanded.clear();
        } else {
            self.collapsed = self.branches().collect();
        }
        self.rebuilt(cx);
    }

    /// Opens the ancestors of `key` and scrolls it into view.
    pub fn reveal(&mut self, key: &K, cx: &mut Context<Self>) {
        let Some(node) = self.model.get(key) else {
            return;
        };
        let ancestors: Vec<K> = self
            .model
            .ancestors(node)
            .map(|above| self.model.key(above).clone())
            .collect();
        for ancestor in &ancestors {
            self.collapsed.remove(ancestor);
        }
        self.expanded.extend(ancestors);
        self.flat = None;
        if let Some(at) = self.position(key) {
            let scroll = &self.grid.read(cx).scroll;
            scroll.scroll_to_item(at, ScrollStrategy::Center);
        }
        self.changed(cx);
    }

    pub fn selection<'a>(&self, cx: &'a App) -> &'a Selection<K> {
        self.grid.read(cx).selection()
    }

    /// Changes the selection from the application.
    pub fn select(&mut self, update: impl FnOnce(&mut Selection<K>), cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| grid.select(update, cx));
        self.changed(cx);
    }

    /// The keys of the rows on display, in order.
    pub fn visible(&mut self) -> Rc<[K]> {
        self.flat().keys.clone()
    }

    /// The checked leaves; a branch is checked through the leaves under it.
    pub fn checked(&self) -> &BTreeSet<K> {
        &self.checked
    }

    pub fn set_checked(&mut self, keys: impl IntoIterator<Item = K>, cx: &mut Context<Self>) {
        self.checked = keys.into_iter().collect();
        self.checks = None;
        self.changed(cx);
    }

    /// The checkbox `key` shows: a branch is indeterminate while only some of
    /// its leaves are checked.
    pub fn check_state(&mut self, key: &K) -> CheckboxState {
        let checks = self.checks();
        self.model
            .get(key)
            .map_or(CheckboxState::Unchecked, |node| checks[node])
    }

    pub fn filter(&self) -> &SharedString {
        &self.query
    }

    /// Shows only the nodes whose label contains `query` and their ancestors,
    /// all open. An empty query brings the previous expansion back.
    pub fn set_filter(&mut self, query: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.query = query.into();
        let filter = folded(self.query.trim());
        if filter != self.filter {
            self.filter = filter;
            self.collapsed.clear();
            self.rebuilt(cx);
        }
    }

    /// Opens the label of `key` for renaming once its row is on screen.
    pub fn rename(&mut self, key: K, cx: &mut Context<Self>) {
        let column = self.label_column.clone();
        self.edit(key, column, cx);
    }

    /// Opens a cell editor of a tree table once its row is on screen.
    pub fn edit(&mut self, key: K, column: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| grid.edit(key, column, cx));
        self.changed(cx);
    }

    pub fn is_editing(&self, cx: &App) -> bool {
        self.grid.read(cx).is_editing()
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(host) = self.host {
            let app: &mut App = cx;
            app.notify(host);
        }
    }

    /// The nodes or what is open changed: the rows and checks are stale.
    fn rebuilt(&mut self, cx: &mut Context<Self>) {
        self.flat = None;
        self.checks = None;
        self.changed(cx);
    }

    fn flat(&mut self) -> Rc<Flat<K>> {
        if self.flat.is_none() {
            let flat = self
                .model
                .flatten(&self.expanded, &self.filter, &self.collapsed);
            self.flat = Some(Rc::new(flat));
        }
        self.flat.clone().expect("the rows were just built")
    }

    fn checks(&mut self) -> Rc<[CheckboxState]> {
        if self.checks.is_none() {
            self.checks = Some(self.model.check_states(&self.checked).into());
        }
        self.checks.clone().expect("the checks were just built")
    }

    fn position(&mut self, key: &K) -> Option<usize> {
        self.flat().keys.iter().position(|visible| visible == key)
    }

    fn is_open(&mut self, node: usize) -> bool {
        if self.filter.is_empty() {
            self.expanded.is_open(self.model.key(node))
        } else {
            let flat = self.flat();
            flat.rows.iter().any(|row| row.node == node && row.open)
        }
    }

    /// Marks a lazy node as loading; returns whether it has to be asked for.
    fn request_load(&mut self, node: usize) -> bool {
        let node = &mut self.model.nodes[node];
        let lazy = node.load == Load::Lazy;
        if lazy {
            node.load = Load::Loading;
        }
        lazy
    }

    /// Opens or closes one branch and reports it. Under a filter only the
    /// override changes, so the user's own expansion returns when it clears.
    fn set_open(&mut self, node: usize, open: bool, cx: &mut Context<Self>) {
        let key = self.model.key(node).clone();
        let changed = if self.filter.is_empty() {
            self.model.nodes[node].expandable() && self.expanded.set(key.clone(), open)
        } else if open {
            self.collapsed.remove(&key)
        } else {
            let flat = self.flat();
            flat.rows.iter().any(|row| row.node == node && row.open)
                && self.collapsed.insert(key.clone())
        };
        if !changed {
            return;
        }
        let event = if open {
            let load = self.request_load(node);
            TreeEvent::Expanded { key, load }
        } else {
            TreeEvent::Collapsed(key)
        };
        cx.emit(event);
        self.rebuilt(cx);
    }

    /// Opens or closes a branch with every loaded branch under it.
    fn set_subtree_open(&mut self, node: usize, open: bool, cx: &mut Context<Self>) {
        self.set_open(node, open, cx);
        for below in self.model.descendants(node) {
            if self.model.nodes[below].load == Load::Loaded {
                self.set_open(below, open, cx);
            }
        }
    }

    /// Takes this frame's options and columns; returns what to draw.
    pub(super) fn sync(
        &mut self,
        options: Options,
        columns: Rc<[Column]>,
        host: EntityId,
        cx: &mut Context<Self>,
    ) -> Frame<K> {
        self.options = options;
        self.host = Some(host);
        if let Some(label) = columns.first() {
            self.label_column = label.id.clone();
        }
        let flat = self.flat();
        let keys = flat.keys.clone();
        let widths = self
            .grid
            .update(cx, |grid, _| grid.sync(columns, keys, host));
        let selection = self.selection(cx);
        let guide = selection
            .cursor()
            .or_else(|| selection.rows().first())
            .and_then(|key| self.model.get(key))
            .and_then(|node| self.model.nodes[node].parent);
        Frame {
            flat,
            widths,
            checks: options.checkable.then(|| self.checks()),
            guide,
        }
    }

    pub(super) fn matched(&self, label: &str) -> Option<Range<usize>> {
        find_match(label, &self.filter)
    }

    fn grid_event(
        &mut self,
        _: Entity<TableState<K>>,
        event: &TableEvent<K>,
        cx: &mut Context<Self>,
    ) {
        let event = match event.clone() {
            TableEvent::Commit {
                row,
                column,
                value: CellValue::Text(label),
            } if column == self.label_column => TreeEvent::Renamed { key: row, label },
            TableEvent::Commit { row, column, value } => TreeEvent::Commit { row, column, value },
            TableEvent::Browse { row, column } => TreeEvent::Browse { row, column },
            TableEvent::Sort(sort) => TreeEvent::Sort(sort),
            TableEvent::SelectionChanged => TreeEvent::SelectionChanged,
            TableEvent::Activated(key) => TreeEvent::Activated(key),
            // A tree has no groups and keeps its own branches.
            TableEvent::GroupToggled { .. } | TableEvent::RowToggled { .. } => return,
        };
        cx.emit(event);
        self.changed(cx);
    }

    fn select_row(&mut self, key: K, extend: bool, additive: bool, cx: &mut Context<Self>) {
        let visible = self.visible();
        self.grid.update(cx, |grid, _| {
            grid.active_column = None;
            grid.selection.select(key, extend, additive, &visible);
        });
        cx.emit(TreeEvent::SelectionChanged);
        self.changed(cx);
    }

    /// A click on a row, or on its label: it selects, a double-click opens a
    /// branch or activates a leaf, and a slow second click on the label of
    /// the selected row renames it.
    pub(super) fn click_row(
        &mut self,
        key: K,
        event: &ClickEvent,
        on_label: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = self.model.get(&key) else {
            return;
        };
        let (branch, caption) = {
            let node = &self.model.nodes[node];
            (node.expandable(), node.caption)
        };
        let modifiers = event.modifiers();
        let extend = self.options.multi && modifiers.shift;
        let additive = self.options.multi && modifiers.secondary(cx);
        let plain = !extend && !additive;
        if plain && !caption && event.click_count() > 1 {
            self.clicked = None;
            if branch {
                let open = !self.is_open(node);
                self.set_open(node, open, cx);
            } else {
                cx.emit(TreeEvent::Activated(key));
            }
            return;
        }
        let now = Instant::now();
        let slow_second = plain
            && on_label
            && self.options.renamable
            && self.selection(cx).single().as_ref() == Some(&key)
            && self
                .clicked
                .as_ref()
                .is_some_and(|(last, at)| last == &key && now.duration_since(*at) >= SLOW_CLICK);
        self.clicked = Some((key.clone(), now));
        if slow_second {
            self.rename(key, cx);
            return;
        }
        if plain && caption {
            let open = !self.is_open(node);
            self.set_open(node, open, cx);
        }
        self.select_row(key, extend, additive, cx);
    }

    /// A chevron click never changes the selection; with Alt it takes the
    /// whole subtree along.
    pub(super) fn click_chevron(&mut self, key: &K, event: &ClickEvent, cx: &mut Context<Self>) {
        let Some(node) = self.model.get(key) else {
            return;
        };
        let open = !self.is_open(node);
        if event.modifiers().alt {
            self.set_subtree_open(node, open, cx);
        } else {
            self.set_open(node, open, cx);
        }
    }

    /// A right-click acts on the row under it unless that is already selected.
    pub(super) fn context_row(&mut self, key: K, cx: &mut Context<Self>) {
        if !self.selection(cx).contains(&key) {
            self.select_row(key, false, false, cx);
        }
    }

    pub(super) fn toggle_check(&mut self, key: &K, cx: &mut Context<Self>) {
        let Some(node) = self.model.get(key) else {
            return;
        };
        self.model.toggle_check(&mut self.checked, node);
        self.checks = None;
        cx.emit(TreeEvent::CheckChanged);
        self.changed(cx);
    }

    fn move_cursor(&mut self, to: usize, cx: &mut Context<Self>) {
        let flat = self.flat();
        let key = flat.keys[to].clone();
        self.grid.update(cx, |grid, _| {
            grid.active_column = None;
            grid.selection.select_only(key);
            grid.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        });
        cx.emit(TreeEvent::SelectionChanged);
    }

    /// Up, Down, Home, End, Space and Ctrl+A over the visible rows; Shift and
    /// Ctrl act only in a multi-select tree.
    fn selection_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let visible = self.visible();
        let multi = self.options.multi;
        let moved = self.grid.update(cx, |grid, cx| {
            let keystroke = &event.keystroke;
            let extend = multi && keystroke.modifiers.shift;
            let additive = multi && keystroke.modifiers.secondary(cx);
            let cursor = grid
                .selection
                .key(&keystroke.key, extend, additive, &visible)?;
            grid.active_column = None;
            if let Some(position) = cursor {
                grid.scroll
                    .scroll_to_item(position, ScrollStrategy::Nearest);
            }
            Some(())
        });
        if moved.is_some() {
            cx.emit(TreeEvent::SelectionChanged);
        }
        moved.is_some()
    }

    fn type_ahead(&mut self, text: &str, from: Option<usize>, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut query = match self.typed.take() {
            Some((query, last)) if now.duration_since(last) < TYPE_AHEAD => query,
            _ => String::new(),
        };
        query.push_str(text);
        let flat = self.flat();
        let label = |row: usize| self.model.nodes[flat.rows[row].node].label.as_ref();
        let found = type_ahead(label, flat.rows.len(), from, &query);
        self.typed = Some((query, now));
        if let Some(to) = found {
            self.move_cursor(to, cx);
        }
    }

    /// The toggle Space presses on the cursor row: plain Space checks a
    /// checkable tree's rows, and with a modifier it is the toggle's click.
    pub(super) fn space_toggle(
        &self,
        event: &KeyDownEvent,
        cx: &App,
    ) -> Option<(Toggle, Modifiers)> {
        let keystroke = &event.keystroke;
        let modified = keystroke.modifiers.modified();
        if keystroke.key != "space" || (self.options.checkable && !modified) {
            return None;
        }
        let selection = self.selection(cx);
        let cursor = selection.cursor().or_else(|| selection.rows().first())?;
        let (key, toggle) = self.primary.as_ref()?;
        (key == cursor).then(|| (toggle.clone(), keystroke.modifiers))
    }

    /// Alt+Up and Alt+Down move the cursor row, with the rest of the
    /// selection, one place among its siblings, as a drag onto the edge of
    /// the neighbour would.
    fn move_by_key(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(key) = self.selection(cx).cursor().cloned() else {
            return;
        };
        let moved = self.dragged(&key, cx);
        let (Some(&first), Some(&last)) = (moved.first(), moved.last()) else {
            return;
        };
        let siblings = self.model.siblings(first);
        let neighbour = if up {
            siblings
                .iter()
                .position(|at| *at == first)
                .and_then(|at| siblings[..at].iter().rev().find(|at| !moved.contains(at)))
        } else {
            siblings
                .iter()
                .position(|at| *at == last)
                .and_then(|at| siblings[at + 1..].iter().find(|at| !moved.contains(at)))
        };
        let Some(&neighbour) = neighbour else {
            return;
        };
        let parent = self.model.nodes[first].parent;
        let together = moved
            .iter()
            .all(|at| self.model.nodes[*at].parent == parent);
        if self.model.nodes[neighbour].disabled || !together {
            return;
        }
        let keys = moved
            .iter()
            .map(|node| self.model.key(*node).clone())
            .collect();
        let target = self.model.key(neighbour).clone();
        let position = if up {
            DropPosition::Before
        } else {
            DropPosition::After
        };
        cx.emit(TreeEvent::Moved {
            keys,
            target,
            position,
        });
    }

    /// Keys while the tree, not an editor, has focus: Right and Left open,
    /// close and step between parent and child, Enter activates, Space checks,
    /// F2 renames, `*` opens the siblings, a character jumps to the next label
    /// starting with what was typed, and the rest moves the selection.
    pub(super) fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let grid = self.grid.read(cx);
        if grid.is_editing() || grid.menu.is_some() {
            return;
        }
        let flat = self.flat();
        let selection = self.selection(cx);
        let at = selection
            .cursor()
            .or_else(|| selection.rows().first())
            .and_then(|key| flat.keys.iter().position(|visible| visible == key));
        let row = at.map(|at| flat.rows[at]);
        let key = at.map(|at| flat.keys[at].clone());
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let plain = !modifiers.modified();
        let typed = keystroke
            .key_char
            .as_deref()
            .filter(|_| !modifiers.control && !modifiers.alt && !modifiers.platform)
            .filter(|text| !text.trim().is_empty() && !text.chars().any(char::is_control));
        let handled = match (keystroke.key.as_str(), row, key) {
            ("left" | "right", Some(_), _) if plain => {
                let at = at.unwrap_or(0);
                match self.model.arrow(&flat.rows, at, keystroke.key == "right") {
                    Step::Cursor(to) => self.move_cursor(to, cx),
                    Step::Open(node) => self.set_open(node, true, cx),
                    Step::Close(node) => self.set_open(node, false, cx),
                    Step::Stay => {}
                }
                true
            }
            ("enter", Some(row), Some(key)) if plain => {
                if row.expandable {
                    self.set_open(row.node, !row.open, cx);
                } else {
                    cx.emit(TreeEvent::Activated(key));
                }
                true
            }
            ("space", Some(row), Some(key)) if plain && self.options.checkable => {
                if !self.model.nodes[row.node].disabled {
                    self.toggle_check(&key, cx);
                }
                true
            }
            ("f2", Some(_), Some(key)) if plain && self.options.renamable => {
                self.rename(key, cx);
                true
            }
            ("up" | "down", Some(_), _)
                if self.options.movable
                    && modifiers.alt
                    && !modifiers.shift
                    && !modifiers.control
                    && !modifiers.platform =>
            {
                self.move_by_key(keystroke.key == "up", cx);
                true
            }
            (_, Some(row), _) if typed == Some("*") => {
                for sibling in self.model.siblings(row.node).to_vec() {
                    self.set_open(sibling, true, cx);
                }
                true
            }
            _ => match typed {
                Some(text) => {
                    self.type_ahead(text, at, cx);
                    true
                }
                None => self.selection_key(event, cx),
            },
        };
        if handled {
            cx.stop_propagation();
            self.changed(cx);
        }
    }

    /// The nodes a drag that started on `key` moves, in display order: the
    /// selection when the row is part of it, without nodes inside others.
    fn dragged(&mut self, key: &K, cx: &App) -> Vec<usize> {
        let selection = self.selection(cx);
        if !selection.contains(key) {
            return self.model.get(key).into_iter().collect();
        }
        let flat = self.flat();
        let selected: Vec<usize> = flat
            .rows
            .iter()
            .zip(flat.keys.iter())
            .filter(|(_, key)| selection.contains(*key))
            .map(|(row, _)| row.node)
            .collect();
        self.model.outermost(&selected)
    }

    /// What the chip under the pointer says while `key` is dragged.
    pub(super) fn drag_label(&mut self, key: &K, cx: &App) -> SharedString {
        match self.dragged(key, cx)[..] {
            [node] => self.model.nodes[node].label.clone(),
            ref nodes => format!("{} items", nodes.len()).into(),
        }
    }

    /// Follows a drag `y` pixels into the rows, or off them.
    pub(super) fn drag_over(&mut self, key: &K, y: Option<f32>, cx: &mut Context<Self>) {
        let flat = self.flat();
        let over = y.and_then(|y| drop_row(y, theme::metrics().row, flat.rows.len()));
        let target = over.and_then(|(at, fraction)| {
            let row = flat.rows[at];
            let dragged = self.dragged(key, cx);
            let node = &self.model.nodes[row.node];
            let accepted = !node.disabled && self.model.accepts(&dragged, row.node);
            let container = node.container || node.expandable();
            accepted.then(|| {
                let position = drop_position(fraction, container, row.open);
                (node.key.clone(), position)
            })
        });
        if target != self.drop {
            self.drop = target;
            self.changed(cx);
        }
    }

    pub(super) fn drop_on(&mut self, key: &K, cx: &mut Context<Self>) {
        let Some((target, position)) = self.drop.take() else {
            return;
        };
        let keys = self
            .dragged(key, cx)
            .into_iter()
            .map(|node| self.model.key(node).clone())
            .collect();
        cx.emit(TreeEvent::Moved {
            keys,
            target,
            position,
        });
        self.changed(cx);
    }
}
