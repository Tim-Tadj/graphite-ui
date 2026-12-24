//! What a table keeps between renders: selection, sort, column widths, scroll
//! positions, and the one cell being edited through a shared input.
use super::column::{CellValue, Column, Sort, Step, column_widths, resized_width, step_cell};
use super::drag::Dragging;
use super::group::{self, Group, Item, Layout};
use crate::clipboard::{self, COPY};
use crate::commands::{CommandState, Commands};
use crate::menu::{Menu, MenuPopup};
use crate::selection::Selection;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, ClickEvent, Context, DismissEvent, Entity, EntityId, EventEmitter,
    FocusHandle, Focusable, KeyDownEvent, Pixels, ScrollHandle, ScrollStrategy, SharedString,
    Subscription, UniformListScrollHandle, Window, point, px,
};
use std::cell::{Ref, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

mod grouped;

/// What a table reports to the application that owns its data.
#[derive(Clone, Debug, PartialEq)]
pub enum TableEvent<K> {
    /// A cell editor committed a valid value.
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
    /// A sortable header was clicked; the application reorders its rows.
    Sort(Sort),
    SelectionChanged,
    /// A group header was collapsed or expanded.
    GroupToggled {
        group: SharedString,
        collapsed: bool,
    },
    /// A row with children was expanded or collapsed.
    RowToggled {
        row: K,
        expanded: bool,
    },
    /// A double-click on a row, or Enter in a table without editors.
    Activated(K),
}

pub(crate) struct Editing<K> {
    pub row: K,
    pub column: usize,
    /// The column the cell is edited as, which its own editor may override.
    spec: Column,
    original: SharedString,
    pub error: Option<SharedString>,
}

/// A cell waiting for its row to render, which knows its value.
#[derive(Clone)]
pub(crate) struct Pending<K> {
    pub row: K,
    pub column: usize,
    seed: Option<SharedString>,
    step: Step,
}

/// What the row being rendered knows about a pending cell.
pub(crate) enum Target {
    /// The text and the column it is edited as.
    Typed(SharedString, Column),
    Toggle(bool),
    /// The current option and all of them.
    Choice(SharedString, Rc<[SharedString]>),
    Locked,
}

/// A rejected value kept on show until it is corrected or cancelled.
struct Draft<K> {
    row: K,
    column: SharedString,
    text: SharedString,
}

pub(crate) struct OpenMenu<K> {
    pub row: K,
    pub column: usize,
    pub menu: Entity<MenuPopup>,
    _dismissed: Subscription,
}

pub struct TableState<K> {
    pub(crate) focus: FocusHandle,
    pub(crate) input: Entity<InputState>,
    pub(crate) selection: Selection<K>,
    pub(super) sort: Option<Sort>,
    pub(crate) scroll: UniformListScrollHandle,
    pub(crate) h_scroll: ScrollHandle,
    pub(crate) active_column: Option<usize>,
    pub(crate) editing: Option<Editing<K>>,
    pub(crate) pending: Option<Pending<K>>,
    pub(crate) menu: Option<OpenMenu<K>>,
    resized: HashMap<SharedString, f32>,
    viewport: f32,
    host: Option<EntityId>,
    columns: Rc<[Column]>,
    pub(super) keys: Rc<[K]>,
    pub(super) widths: Rc<[f32]>,
    requested: Option<(K, SharedString)>,
    /// A row to scroll into view once this frame's rows are known.
    reveal: Option<K>,
    pub(super) groups: Option<Rc<[Group]>>,
    levels: Option<Rc<[u8]>>,
    collapsed: HashSet<SharedString>,
    expanded: BTreeSet<K>,
    pub(crate) layout: Rc<Layout>,
    built: Option<Built<K>>,
    /// Counts changes to `collapsed` and `expanded`.
    structure: u64,
    /// The keys in order with their positions, made when first looked up.
    index: RefCell<Option<Vec<(K, usize)>>>,
    /// The group whose header holds the keyboard cursor.
    pub(crate) header_cursor: Option<usize>,
    drafts: Vec<Draft<K>>,
    resize: Option<(Pixels, f32)>,
    pub(super) drag: Dragging<K>,
    /// The cells of the rows at the given positions, as text, for `edit.copy`.
    pub(crate) copy: Option<CopyRows>,
    _input: Subscription,
    _copy: Subscription,
}

pub(crate) type CopyRows = Rc<dyn Fn(&[usize], &mut Window, &mut App) -> Vec<Vec<String>>>;

/// What a layout was built from, so that a frame that changes none of it keeps it.
struct Built<K> {
    keys: Rc<[K]>,
    groups: Option<Vec<(SharedString, usize)>>,
    levels: Option<Rc<[u8]>>,
    structure: u64,
}

impl<K: 'static> EventEmitter<TableEvent<K>> for TableState<K> {}

impl<K: 'static> Focusable for TableState<K> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<K: Ord + Clone + 'static> TableState<K> {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let _input = cx.subscribe_in(&input, window, Self::input_event);
        let focus = cx.focus_handle();
        let this = cx.weak_entity();
        let _copy = Commands::provide(&focus, cx, move |id, _, cx| {
            let ready = |table: &Self, _: &App| table.copy.is_some() && !table.selection.is_empty();
            (id == COPY).then(|| CommandState {
                enabled: this.read_with(cx, ready).unwrap_or(false),
                checked: None,
            })
        });
        Self {
            focus,
            input,
            selection: Selection::default(),
            sort: None,
            scroll: UniformListScrollHandle::new(),
            h_scroll: ScrollHandle::new(),
            active_column: None,
            editing: None,
            pending: None,
            menu: None,
            resized: HashMap::new(),
            viewport: 0.,
            host: None,
            columns: Rc::new([]),
            keys: Rc::new([]),
            widths: Rc::new([]),
            requested: None,
            reveal: None,
            groups: None,
            levels: None,
            collapsed: HashSet::new(),
            expanded: BTreeSet::new(),
            layout: Rc::new(Layout::default()),
            built: None,
            structure: 0,
            index: RefCell::new(None),
            header_cursor: None,
            drafts: Vec::new(),
            resize: None,
            drag: Dragging::default(),
            copy: None,
            _input,
            _copy,
        }
    }

    pub fn selection(&self) -> &Selection<K> {
        &self.selection
    }

    /// Writes the selected rows to the clipboard as tab-separated values;
    /// `false` when nothing was selected or the editor or a menu is open.
    pub(crate) fn copy_selection(state: &Entity<Self>, window: &mut Window, cx: &mut App) -> bool {
        let this = state.read(cx);
        let Some(copy) = this
            .copy
            .clone()
            .filter(|_| this.editing.is_none() && this.menu.is_none())
        else {
            return false;
        };
        let rows: Vec<usize> = (0..this.keys.len())
            .filter(|row| this.selection.contains(&this.keys[*row]))
            .collect();
        if rows.is_empty() {
            return false;
        }
        let text = clipboard::tsv(copy(&rows, window, cx));
        clipboard::write(text, cx);
        true
    }

    /// Changes the selection from the application, e.g. a preset or Clear.
    pub fn select(&mut self, update: impl FnOnce(&mut Selection<K>), cx: &mut Context<Self>) {
        update(&mut self.selection);
        self.changed(cx);
    }

    pub fn sort(&self) -> Option<&Sort> {
        self.sort.as_ref()
    }

    pub fn set_sort(&mut self, sort: Option<Sort>, cx: &mut Context<Self>) {
        self.sort = sort;
        self.changed(cx);
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Closes an open editor as a loss of focus would, before the application
    /// reads the rows it edits; the commit arrives as an event.
    pub fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish(None, window, cx);
    }

    /// Opens the editor of a cell once its row is on screen.
    pub fn edit(&mut self, row: K, column: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.requested = Some((row, column.into()));
        self.changed(cx);
    }

    /// Scrolls a row into view at the next render, as after [`Self::select`].
    pub fn scroll_to(&mut self, row: K, cx: &mut Context<Self>) {
        self.reveal = Some(row);
        self.changed(cx);
    }

    /// Re-renders the view that hosts the table along with any observer.
    pub(super) fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(host) = self.host {
            let app: &mut App = cx;
            app.notify(host);
        }
    }

    pub(super) fn selected(&mut self, cx: &mut Context<Self>) {
        cx.emit(TableEvent::SelectionChanged);
        self.changed(cx);
    }

    fn index(&self) -> Ref<'_, [(K, usize)]> {
        if self.index.borrow().is_none() {
            let mut index: Vec<(K, usize)> = self.keys.iter().cloned().zip(0..).collect();
            index.sort_unstable();
            *self.index.borrow_mut() = Some(index);
        }
        Ref::map(self.index.borrow(), |index| {
            index.as_deref().unwrap_or_default()
        })
    }

    /// Calls `found` with each position of `key` among the keys, first to last.
    pub(crate) fn each_row(&self, key: &K, mut found: impl FnMut(usize)) {
        let index = self.index();
        let start = index.partition_point(|(at, _)| at < key);
        for (_, row) in index[start..].iter().take_while(|(at, _)| at == key) {
            found(*row);
        }
    }

    pub(crate) fn position(&self, row: &K) -> Option<usize> {
        let mut first = None;
        self.each_row(row, |at| _ = first.get_or_insert(at));
        first
    }

    /// Where a row is among the lines on show, `None` while it is hidden.
    fn line_of(&self, row: &K) -> Option<usize> {
        self.layout.position(Item::Row(self.position(row)?))
    }

    /// Takes this frame's columns and row order; returns the column widths.
    pub(crate) fn sync(
        &mut self,
        columns: Rc<[Column]>,
        keys: Rc<[K]>,
        host: EntityId,
    ) -> Rc<[f32]> {
        self.host = Some(host);
        self.columns = columns;
        if !Rc::ptr_eq(&self.keys, &keys) {
            self.index.take();
        }
        self.keys = keys;
        if let Some(index) = self.reveal.as_ref().and_then(|row| self.position(row)) {
            self.unhide(index);
        }
        if !self.built.as_ref().is_some_and(|built| self.builds(built)) {
            self.layout = Rc::new(self.build_layout());
            self.built = Some(Built {
                keys: self.keys.clone(),
                groups: self.group_lens(),
                levels: self.levels.clone(),
                structure: self.structure,
            });
        }
        self.widths = column_widths(&self.columns, &self.resized(), self.viewport).into();
        if let Some((row, id)) = self.requested.take()
            && let Some(column) = self.columns.iter().position(|column| column.id == id)
        {
            self.pending = Some(Pending {
                row,
                column,
                seed: None,
                step: Step::Stay,
            });
        }
        match self
            .pending
            .as_ref()
            .map(|pending| self.position(&pending.row))
        {
            Some(Some(index)) => {
                if let Some(line) = self.layout.position(Item::Row(index)) {
                    self.scroll.scroll_to_item(line, ScrollStrategy::Nearest)
                }
            }
            Some(None) => self.pending = None,
            None => {}
        }
        if let Some(line) = self.reveal.take().and_then(|row| self.line_of(&row)) {
            self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
        }
        self.widths.clone()
    }

    fn resized(&self) -> Vec<Option<f32>> {
        self.columns
            .iter()
            .map(|column| self.resized.get(&column.id).copied())
            .collect()
    }

    /// The columns' width before flexible ones stretch to fill the viewport.
    pub(super) fn fit_width(&self) -> f32 {
        column_widths(&self.columns, &self.resized(), 0.)
            .iter()
            .sum()
    }

    pub(super) fn viewport(&self) -> f32 {
        self.viewport
    }

    pub(super) fn set_viewport(&mut self, width: f32, cx: &mut Context<Self>) {
        self.viewport = width;
        self.changed(cx);
    }

    pub(super) fn click_row(&mut self, row: K, event: &ClickEvent, cx: &mut Context<Self>) {
        let keys = self.visible_keys();
        self.header_cursor = None;
        self.active_column = None;
        let modifiers = event.modifiers();
        let activated = event.click_count() > 1 && !modifiers.shift && !modifiers.secondary(cx);
        self.selection.click(row.clone(), event, &keys, cx);
        self.selected(cx);
        if activated {
            cx.emit(TableEvent::Activated(row));
        }
    }

    /// A right-click takes the row's selection, or else the row alone.
    pub(super) fn select_for_menu(&mut self, row: &K, cx: &mut Context<Self>) {
        if !self.selection.contains(row) {
            self.header_cursor = None;
            self.active_column = None;
            self.selection.select_only(row.clone());
            self.selected(cx);
        }
    }

    pub(super) fn selected_rows(&self) -> Vec<K> {
        let rows = self.keys.iter();
        rows.filter(|row| self.selection.contains(*row))
            .cloned()
            .collect()
    }

    /// A click below the last row.
    pub(super) fn click_empty(&mut self, cx: &mut Context<Self>) {
        if !self.selection.is_empty() {
            self.selection.clear();
            self.selected(cx);
        }
    }

    pub(super) fn click_header(&mut self, column: usize, cx: &mut Context<Self>) {
        let Some(id) = self.columns.get(column).map(|column| column.id.clone()) else {
            return;
        };
        let descending = self
            .sort
            .as_ref()
            .is_some_and(|sort| sort.column == id && !sort.descending);
        let sort = Sort {
            column: id,
            descending,
        };
        self.sort = Some(sort.clone());
        cx.emit(TableEvent::Sort(sort));
        self.changed(cx);
    }

    /// The press on a divider that a drag is measured from.
    pub(super) fn start_resize(&mut self, column: usize, x: Pixels) {
        self.resize = self.widths.get(column).map(|width| (x, *width));
    }

    pub(super) fn drag_resize(&mut self, column: usize, x: Pixels, cx: &mut Context<Self>) {
        let (Some(spec), Some((origin, start))) = (self.columns.get(column), self.resize) else {
            return;
        };
        let width = resized_width(start, f32::from(x - origin), spec.min);
        self.resized.insert(spec.id.clone(), width);
        self.changed(cx);
    }

    pub(super) fn browse(&mut self, row: K, column: usize, cx: &mut Context<Self>) {
        if let Some(column) = self.columns.get(column) {
            cx.emit(TableEvent::Browse {
                row,
                column: column.id.clone(),
            });
        }
    }

    /// Commits a value an always-live cell or a menu produced.
    pub(super) fn commit(
        &mut self,
        row: K,
        column: usize,
        value: CellValue,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.columns.get(column).map(|column| column.id.clone()) {
            self.active_column = Some(column);
            cx.emit(TableEvent::Commit {
                row,
                column: id,
                value,
            });
            self.changed(cx);
        }
    }

    /// The text a typed cell shows: a rejected draft wins over the model value.
    pub(crate) fn shown(&self, row: &K, column: &Column, value: &SharedString) -> SharedString {
        self.drafts
            .iter()
            .find(|draft| &draft.row == row && draft.column == column.id)
            .map_or_else(|| value.clone(), |draft| draft.text.clone())
    }

    /// Makes a cell the keyboard's cell, selecting its row if it is not the cursor.
    fn activate(&mut self, row: K, column: usize, cx: &mut Context<Self>) {
        self.active_column = Some(column);
        self.reveal_column(column);
        if !self.selection.is_cursor(&row) {
            self.selection.select_only(row);
            cx.emit(TableEvent::SelectionChanged);
        }
        self.changed(cx);
    }

    fn reveal_column(&self, column: usize) {
        let left = self.widths.iter().take(column).sum::<f32>();
        let right = left + self.widths.get(column).copied().unwrap_or(0.);
        let mut offset = self.h_scroll.offset();
        let scrolled = -f32::from(offset.x);
        if left < scrolled {
            offset.x = px(-left);
        } else if right > scrolled + self.viewport {
            offset.x = px(self.viewport - right);
        } else {
            return;
        }
        self.h_scroll
            .set_offset(point(offset.x.min(px(0.)), offset.y));
    }

    fn request(&mut self, row: K, column: usize, seed: Option<SharedString>, step: Step) {
        self.pending = Some(Pending {
            row,
            column,
            seed,
            step,
        });
    }

    /// A click on an editable cell: the value is at hand, so it opens at once.
    pub(super) fn open(
        &mut self,
        row: K,
        column: usize,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request(row.clone(), column, None, Step::Stay);
        self.resolve(&row, column, target, window, cx);
    }

    /// Acts on the pending cell now that its row has rendered and reported
    /// what the cell holds.
    pub(crate) fn resolve(
        &mut self,
        row: &K,
        column: usize,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Pending {
            row,
            column,
            seed,
            step,
        }) = self
            .pending
            .take_if(|pending| &pending.row == row && pending.column == column)
        else {
            return;
        };
        let direct = step == Step::Stay && seed.is_none();
        match target {
            Target::Locked => {
                let editable: Vec<bool> = self.columns.iter().map(Column::editable).collect();
                let next = self
                    .position(&row)
                    .and_then(|index| step_cell((index, column), step, self.keys.len(), &editable));
                if let Some((index, column)) = next.filter(|_| step != Step::Stay) {
                    self.request(self.keys[index].clone(), column, None, step);
                    self.changed(cx);
                }
            }
            Target::Typed(text, spec) => self.begin_edit(row, column, spec, text, seed, window, cx),
            Target::Toggle(on) if direct => self.commit(row, column, CellValue::Bool(!on), cx),
            Target::Choice(current, options) if direct => {
                self.open_menu(row, column, current, options, window, cx)
            }
            Target::Toggle(_) | Target::Choice(..) => self.activate(row, column, cx),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_edit(
        &mut self,
        row: K,
        column: usize,
        spec: Column,
        value: SharedString,
        seed: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.finish(None, window, cx);
        self.activate(row.clone(), column, cx);
        let typed = seed.is_some();
        let text = seed.unwrap_or_else(|| self.shown(&row, &spec, &value));
        self.input.update(cx, |input, cx| {
            input.set_value(text.clone(), window, cx);
            if !typed {
                input.select_all(window, cx);
            }
            input.focus(window, cx);
        });
        self.editing = Some(Editing {
            row,
            column,
            error: spec.parse(&text).err(),
            spec,
            original: value,
        });
    }

    /// Closes the editor: a valid changed value is committed, an invalid one
    /// stays on the cell as a draft. A commit then moves on by `step`.
    pub(super) fn finish(
        &mut self,
        step: Option<Step>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        let spec = &editing.spec;
        let text = self.input.read(cx).value();
        self.discard_draft(&editing.row, &spec.id);
        let mut valid = true;
        if text != editing.original && self.position(&editing.row).is_some() {
            match spec.parse(&text) {
                Ok(value) => cx.emit(TableEvent::Commit {
                    row: editing.row.clone(),
                    column: spec.id.clone(),
                    value,
                }),
                Err(_) => {
                    valid = false;
                    self.drafts.push(Draft {
                        row: editing.row.clone(),
                        column: spec.id.clone(),
                        text,
                    });
                }
            }
        }
        self.leave_input(window, cx);
        let editable: Vec<bool> = self.columns.iter().map(Column::editable).collect();
        let next = step.filter(|_| valid).and_then(|step| {
            let from = (self.position(&editing.row)?, editing.column);
            Some((step_cell(from, step, self.keys.len(), &editable)?, step))
        });
        if let Some(((index, column), step)) = next {
            self.request(self.keys[index].clone(), column, None, step);
        }
        self.changed(cx);
    }

    /// Closes the editor and drops what was typed, including a rejected draft.
    pub(super) fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.take() {
            self.discard_draft(&editing.row, &editing.spec.id);
            self.leave_input(window, cx);
            self.changed(cx);
        }
    }

    fn discard_draft(&mut self, row: &K, column: &SharedString) {
        self.drafts
            .retain(|draft| &draft.row != row || &draft.column != column);
    }

    fn leave_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.focus_handle(cx).is_focused(window) {
            window.focus(&self.focus, cx);
        }
    }

    fn input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            // A blur left over from the previous cell arrives after the next
            // editor has focus again; only a real loss of focus commits.
            InputEvent::Blur if !input.focus_handle(cx).is_focused(window) => {
                self.finish(None, window, cx)
            }
            InputEvent::Change => {
                let text = input.read(cx).value();
                if let Some(editing) = &mut self.editing {
                    editing.error = editing.spec.parse(&text).err();
                    self.changed(cx);
                }
            }
            _ => {}
        }
    }

    fn open_menu(
        &mut self,
        row: K,
        column: usize,
        current: SharedString,
        options: Rc<[SharedString]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(row.clone(), column, cx);
        if options.is_empty() {
            return;
        }
        let table = cx.weak_entity();
        let focus = self.focus.clone();
        let chosen = row.clone();
        let selected = options.iter().position(|option| *option == current);
        let choices = Menu::new().choice(options.iter().cloned(), selected, move |index, _, cx| {
            table
                .update(cx, |table, cx| {
                    table.commit(chosen.clone(), column, CellValue::Choice(*index), cx)
                })
                .ok();
        });
        let menu = MenuPopup::build(choices, Some(focus), window, cx);
        let _dismissed = cx.subscribe(&menu, |table, _, _: &DismissEvent, cx| {
            table.menu = None;
            table.changed(cx);
        });
        menu.focus_handle(cx).focus(window, cx);
        self.menu = Some(OpenMenu {
            row,
            column,
            menu,
            _dismissed,
        });
        self.changed(cx);
    }

    /// Keys while the grid, not an editor, has focus: the selection keys, then
    /// Left/Right between editable columns, Enter, F2, Space and typing to
    /// start on the keyboard's cell.
    pub(super) fn key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.is_dragging() && event.keystroke.key == "escape" {
            self.cancel_drag(cx);
            cx.stop_propagation();
            return;
        }
        if self.editing.is_some() || self.menu.is_some() {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let plain = !modifiers.modified();
        let editable: Vec<usize> = (0..self.columns.len())
            .filter(|index| self.columns[*index].editable())
            .collect();
        let active = self
            .active_column
            .filter(|column| editable.contains(column));
        let cursor = self
            .selection
            .cursor()
            .cloned()
            .or_else(|| self.keys.first().cloned());
        let sideways = |forward: bool| match active
            .and_then(|column| editable.iter().position(|index| *index == column))
        {
            Some(at) if forward => editable.get(at + 1).copied().or(active),
            Some(at) => at.checked_sub(1).map(|at| editable[at]).or(active),
            None => editable.first().copied(),
        };
        let typed = active.is_some_and(|column| self.columns[column].typed());
        let seed = keystroke
            .key_char
            .clone()
            .filter(|_| !modifiers.control && !modifiers.platform)
            .filter(|text| !text.is_empty() && !text.chars().any(char::is_control));
        let handled = match (keystroke.key.as_str(), cursor) {
            _ if active.is_none() && self.grouped_key(event, !editable.is_empty(), cx) => true,
            ("left" | "right", _) if plain && !editable.is_empty() => {
                self.active_column = sideways(keystroke.key == "right");
                if let Some(column) = self.active_column {
                    self.reveal_column(column);
                }
                true
            }
            ("enter" | "f2", Some(row)) if plain && !editable.is_empty() => {
                self.request(row, active.unwrap_or(editable[0]), None, Step::Stay);
                true
            }
            ("enter", Some(row)) if plain => {
                cx.emit(TableEvent::Activated(row));
                true
            }
            ("space", Some(row)) if plain && active.is_some() && !typed => {
                self.request(row, active.unwrap_or(editable[0]), None, Step::Stay);
                true
            }
            _ => {
                let keys = self.visible_keys();
                match (self.selection.key_down(event, &keys, cx), seed, active) {
                    (Some(cursor), _, _) => {
                        self.header_cursor = None;
                        if let Some(position) = cursor {
                            self.scroll.scroll_to_item(
                                self.line_of_visible(position),
                                ScrollStrategy::Nearest,
                            );
                        }
                        cx.emit(TableEvent::SelectionChanged);
                        true
                    }
                    (None, Some(seed), Some(column)) if typed => {
                        let row = self.selection.cursor().cloned();
                        row.is_some_and(|row| {
                            self.request(row, column, Some(seed.into()), Step::Stay);
                            true
                        })
                    }
                    _ => false,
                }
            }
        };
        if handled {
            cx.stop_propagation();
            self.changed(cx);
        }
    }
}
