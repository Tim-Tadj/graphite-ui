//! Table cells: plain aligned text in display mode, the shared input while a
//! cell is edited, and the always-live toggle, choice and path controls.
use super::column::{Align, CellValue, Column, Editor, Step};
use super::state::{TableState, Target};
use crate::button::{IconButton, tooltip};
use crate::icons::{Glyph, icon};
use crate::menu::MenuPopup;
use crate::row::{Check, revealed};
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::component::input::{Enter, Escape, IndentInline, Input, InputState, OutdentInline};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, BoxShadow, Div, Entity, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, TextRun, Window, anchored, deferred, div,
    point, px, transparent_black,
};

/// The inset of cell content: 8px of padding inside a 1px outline.
pub(crate) fn inset() -> f32 {
    theme::metrics().s8 + 1.
}

fn adornment_width() -> f32 {
    let m = theme::metrics();
    m.icon_sm + m.s4
}

fn browse_width() -> f32 {
    let m = theme::metrics();
    m.control_sm + m.s4
}

enum Content {
    Text(SharedString),
    Bool(bool),
    Element(AnyElement),
    Action(AnyElement),
}

/// What one cell of a row holds; its column decides how it is shown and edited.
pub struct Cell {
    content: Content,
    read_only: bool,
    editor: Option<Column>,
    tooltip: Option<SharedString>,
}

impl Cell {
    pub fn text(text: impl Into<SharedString>) -> Self {
        Self {
            content: Content::Text(text.into()),
            read_only: false,
            editor: None,
            tooltip: None,
        }
    }
    /// The value of a checkbox or switch column.
    pub fn toggle(on: bool) -> Self {
        Self {
            content: Content::Bool(on),
            read_only: false,
            editor: None,
            tooltip: None,
        }
    }
    /// Any element: a badge, an icon or a button.
    pub fn element(element: impl IntoElement) -> Self {
        Self {
            content: Content::Element(element.into_any_element()),
            read_only: false,
            editor: None,
            tooltip: None,
        }
    }
    /// A button shown only while its row is hovered, selected or under the
    /// cursor; its click does not reach the row.
    pub fn action(element: impl IntoElement) -> Self {
        Self {
            content: Content::Action(element.into_any_element()),
            read_only: false,
            editor: None,
            tooltip: None,
        }
    }
    /// Muted, with no editing affordance, whatever the column allows.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
    /// Hover text for a text cell, e.g. the full path its file name stands for.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
    /// Shows and edits this cell as `column` would rather than as its own
    /// column does, for grids whose rows differ, such as a property inspector.
    pub fn edit_as(mut self, column: Column) -> Self {
        self.editor = Some(column);
        self
    }
}

impl From<&'static str> for Cell {
    fn from(text: &'static str) -> Self {
        Self::text(text)
    }
}
impl From<String> for Cell {
    fn from(text: String) -> Self {
        Self::text(text)
    }
}
impl From<SharedString> for Cell {
    fn from(text: SharedString) -> Self {
        Self::text(text)
    }
}
impl From<bool> for Cell {
    fn from(on: bool) -> Self {
        Self::toggle(on)
    }
}

/// The cells of one row, in column order.
#[derive(Default)]
pub struct TableRow {
    pub(super) cells: Vec<Cell>,
    pub(super) disabled: bool,
    pub(super) strong_line: bool,
}

impl TableRow {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cell(mut self, cell: impl Into<Cell>) -> Self {
        self.cells.push(cell.into());
        self
    }
    /// Dimmed, with every cell inert.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// A heavier line above the row, where the application's own kind of block
    /// begins.
    pub fn strong_line(mut self, strong_line: bool) -> Self {
        self.strong_line = strong_line;
        self
    }
}

impl Cell {
    /// The column this cell is shown and edited as: its own editor under the
    /// identity of the column it sits in.
    fn spec(&self, column: &Column) -> Option<Column> {
        self.editor.as_ref().map(|editor| editor.within(column))
    }

    /// What a pending keyboard action finds in this cell.
    pub(crate) fn target(&self, column: &Column, locked: bool) -> Target {
        let own = self.spec(column);
        let column = own.as_ref().unwrap_or(column);
        match (&column.editor, &self.content) {
            _ if locked || self.read_only => Target::Locked,
            (Editor::Text | Editor::Number(_) | Editor::Path, Content::Text(text)) => {
                Target::Typed(text.clone(), column.clone())
            }
            (Editor::Choice(options), Content::Text(text)) => {
                Target::Choice(text.clone(), options.clone())
            }
            (Editor::Checkbox | Editor::Switch, Content::Bool(on)) => Target::Toggle(*on),
            _ => Target::Locked,
        }
    }

    pub(super) fn label(&self) -> Option<SharedString> {
        match &self.content {
            Content::Text(text) => Some(text.clone()),
            _ => None,
        }
    }

    /// What a copied row holds for this cell: its text, `true` or `false`
    /// for a toggle, and nothing for an element, which has no text.
    pub(crate) fn copy_text(&self) -> String {
        match &self.content {
            Content::Text(text) => text.to_string(),
            Content::Bool(on) => on.to_string(),
            Content::Element(_) | Content::Action(_) => String::new(),
        }
    }
}

/// What the table knows about one row this frame; its cells are drawn from it.
pub(crate) struct RowCells<K> {
    table: Entity<TableState<K>>,
    key: K,
    pub selected: bool,
    /// The table holds focus.
    pub focused: bool,
    cursor: bool,
    active: Option<usize>,
    editing: Option<(usize, Option<SharedString>)>,
    menu: Option<(usize, Entity<MenuPopup>)>,
    pending: Option<usize>,
    input: Entity<InputState>,
}

impl<K: Ord + Clone + 'static> RowCells<K> {
    pub fn new(table: &Entity<TableState<K>>, key: &K, window: &Window, cx: &App) -> Self {
        let state = table.read(cx);
        let focused = state.focus.contains_focused(window, cx);
        let cursor = focused && state.header_cursor.is_none() && state.selection.is_cursor(key);
        let on_row = |row: &K| row == key;
        Self {
            table: table.clone(),
            key: key.clone(),
            selected: state.selection.contains(key),
            focused,
            cursor,
            active: state.active_column.filter(|_| cursor),
            editing: state
                .editing
                .as_ref()
                .filter(|editing| on_row(&editing.row))
                .map(|editing| (editing.column, editing.error.clone())),
            menu: state
                .menu
                .as_ref()
                .filter(|menu| on_row(&menu.row))
                .map(|menu| (menu.column, menu.menu.clone())),
            pending: state
                .pending
                .as_ref()
                .filter(|pending| on_row(&pending.row))
                .map(|pending| pending.column),
            input: state.input.clone(),
        }
    }

    /// The keyboard cursor outlines the whole row rather than one of its cells.
    pub fn row_cursor(&self) -> bool {
        self.cursor && self.active.is_none()
    }

    pub fn editing(&self, column: usize) -> bool {
        matches!(self.editing, Some((at, _)) if at == column)
    }

    /// Acts on the cell a keyboard action waits for, now that the row knows
    /// through `target` what that cell holds.
    pub fn resolve(&self, target: impl FnOnce(usize) -> Target, window: &mut Window, cx: &mut App) {
        let Some(column) = self.pending else {
            return;
        };
        let target = target(column);
        let (table, key) = (self.table.clone(), self.key.clone());
        window.defer(cx, move |window, cx| {
            table.update(cx, |table, cx| {
                table.resolve(&key, column, target, window, cx)
            })
        });
    }

    pub fn slot<'a>(&'a self, index: usize, column: &'a Column, width: f32) -> Slot<'a, K> {
        let here = |at: &usize| *at == index;
        Slot {
            table: &self.table,
            key: &self.key,
            index,
            column,
            width,
            grid: false,
            indent: 0.,
            locked: false,
            marked: self.selected || self.cursor,
            active: self.active == Some(index),
            enter: Some(Step::Down),
            editing: self
                .editing
                .as_ref()
                .filter(|(at, _)| here(at))
                .map(|(_, error)| error.clone()),
            menu: self
                .menu
                .as_ref()
                .filter(|(at, _)| here(at))
                .map(|(_, menu)| menu.clone()),
            input: &self.input,
        }
    }
}

/// Where a cell sits and what the row knows about it this frame.
pub(crate) struct Slot<'a, K> {
    pub table: &'a Entity<TableState<K>>,
    pub key: &'a K,
    pub index: usize,
    pub column: &'a Column,
    pub width: f32,
    pub grid: bool,
    /// Extra space before the content, for the children of a nested row.
    pub indent: f32,
    /// The row is disabled.
    pub locked: bool,
    /// The row is hovered-equivalent: selected or under the cursor.
    pub marked: bool,
    /// The keyboard's cell.
    pub active: bool,
    /// Where Enter in the editor moves on to after a commit.
    pub enter: Option<Step>,
    /// The editor is open here, with the live validation error.
    pub editing: Option<Option<SharedString>>,
    pub menu: Option<Entity<MenuPopup>>,
    pub input: &'a Entity<InputState>,
}

fn aligned(element: Div, align: Align) -> Div {
    match align {
        Align::Start => element,
        Align::Center => element.justify_center(),
        Align::End => element.justify_end(),
    }
}

fn overflows(text: &SharedString, width: f32, window: &Window) -> bool {
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line =
        window
            .text_system()
            .shape_line(text.clone(), px(theme::typography().body), &[run], None);
    line.width > px(width)
}

fn inset_ring(color: gpui_kit::Hsla) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color.opacity(theme::palette().alpha.focus_ring),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: true,
    }]
}

impl<K: Ord + Clone + 'static> Slot<'_, K> {
    fn frame(&self, content: impl IntoElement) -> AnyElement {
        div()
            .flex()
            .flex_none()
            .w(px(self.width))
            .h_full()
            .when(self.grid, |this| {
                this.border_r_1().border_color(palette().border)
            })
            .child(content)
            .into_any_element()
    }

    fn body(&self) -> Div {
        aligned(
            div()
                .relative()
                .flex()
                .items_center()
                .size_full()
                .px(px(theme::metrics().s8))
                .when(self.indent > 0., |this| {
                    this.pl(px(theme::metrics().s8 + self.indent))
                })
                .gap(px(theme::metrics().s4))
                .border_1()
                .border_color(if self.active {
                    palette().accent
                } else {
                    transparent_black()
                }),
            self.column.align,
        )
    }

    pub(crate) fn render(
        self,
        cell: Option<Cell>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let Some(cell) = cell else {
            return self.frame(self.body());
        };
        let own = cell.spec(self.column);
        match &own {
            Some(column) => Slot { column, ..self }.cell(cell, window, cx),
            None => self.cell(cell, window, cx),
        }
    }

    fn cell(self, cell: Cell, window: &mut Window, cx: &mut App) -> AnyElement {
        let locked = self.locked || cell.read_only;
        let column = self.column;
        match (cell.content, &column.editor) {
            (Content::Element(element), _) => self.frame(self.body().child(element)),
            (Content::Action(element), _) => self.frame(
                self.body().child(revealed(
                    div().flex_none().child(
                        div()
                            .id(("action", self.index))
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(element),
                    ),
                    self.marked,
                )),
            ),
            (Content::Bool(on), editor) => {
                let live = matches!(editor, Editor::Checkbox | Editor::Switch) && !locked;
                self.toggle(on, matches!(editor, Editor::Switch), !live)
            }
            (Content::Text(_), _) if self.editing.is_some() && !locked => self.frame(self.editor()),
            (Content::Text(value), editor) => {
                let shown = if column.typed() {
                    self.table.read(cx).shown(self.key, column, &value)
                } else {
                    value.clone()
                };
                let editable = column.editable() && !locked;
                let error = (editable && column.typed())
                    .then(|| column.parse(&shown).err())
                    .flatten();
                let choice = matches!(editor, Editor::Choice(_));
                let browse = matches!(editor, Editor::Path) && editable;
                let adornments = if error.is_some() {
                    adornment_width()
                } else {
                    0.
                } + if choice { adornment_width() } else { 0. }
                    + if browse { browse_width() } else { 0. };
                let clipped = overflows(&shown, self.width - 2. * inset() - adornments, window);
                let p = palette();
                let line = text::body(shown.clone())
                    .flex_1()
                    .when(column.numeric, |this| this.tabular())
                    .when(cell.read_only, |this| this.muted())
                    .map(|this| match column.align {
                        Align::Start => this,
                        Align::Center => this.text_center(),
                        Align::End => this.text_right(),
                    });
                let (table, key, index) = (self.table.clone(), self.key.clone(), self.index);
                let spec = column.clone();
                let target = move |value: SharedString| match &spec.editor {
                    Editor::Choice(options) => Target::Choice(value, options.clone()),
                    _ => Target::Typed(value, spec.clone()),
                };
                let body = self
                    .body()
                    .id(("cell", index))
                    .role(Role::Cell)
                    .child(line)
                    .when_some(error.clone(), |this, _| {
                        this.border_color(p.danger.solid).child(
                            icon(Glyph::Alert, theme::metrics().icon_sm)
                                .flex_none()
                                .text_color(p.danger.solid),
                        )
                    })
                    .when(choice && editable, |this| {
                        this.child(revealed(
                            div()
                                .flex_none()
                                .child(icon(Glyph::ChevronDown, theme::metrics().icon_sm).muted()),
                            self.marked || self.menu.is_some(),
                        ))
                    })
                    .when(browse, |this| {
                        let (table, key) = (table.clone(), key.clone());
                        this.child(revealed(
                            div().flex_none().child(
                                IconButton::new("browse", Glyph::FolderOpen, Text::Browse.get())
                                    .small()
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        table.update(cx, |table, cx| {
                                            table.browse(key.clone(), index, cx)
                                        });
                                    }),
                            ),
                            self.marked,
                        ))
                    })
                    .when(editable, |this| {
                        this.when(error.is_none() && !self.active, |this| {
                            this.hover(|style| style.border_color(p.border_strong))
                        })
                        .when(!choice, |this| this.cursor_text())
                        .on_click(move |event, window, cx| {
                            let modifiers = event.modifiers();
                            if modifiers.shift || modifiers.secondary(cx) {
                                return;
                            }
                            cx.stop_propagation();
                            let target = target(value.clone());
                            table.update(cx, |table, cx| {
                                table.open(key.clone(), index, target, window, cx)
                            });
                        })
                    })
                    .when_some(self.menu.clone(), |this, menu| {
                        this.border_color(p.accent).child(
                            div().absolute().left_0().top_full().child(
                                deferred(
                                    anchored()
                                        .snap_to_window_with_margin(px(theme::metrics().s8))
                                        .child(div().occlude().child(menu)),
                                )
                                .with_priority(gpui_kit::base::POPUP_PRIORITY),
                            ),
                        )
                    });
                let hint = error.or(cell.tooltip).or_else(|| clipped.then_some(shown));
                self.frame(tooltip(body, hint))
            }
        }
    }

    fn toggle(&self, on: bool, switch: bool, disabled: bool) -> AnyElement {
        let (table, key, index) = (self.table.clone(), self.key.clone(), self.index);
        let commit = move |cx: &mut App| {
            table.update(cx, |table, cx| {
                table.commit(key.clone(), index, CellValue::Bool(!on), cx)
            })
        };
        let label = self.column.label.clone();
        let control = if switch {
            div()
                .id(("cell", index))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    Switch::new("switch")
                        .accessibility_label(label)
                        .checked(on)
                        .disabled(disabled)
                        .tab_stop(false)
                        .small()
                        .on_click(move |_, _, cx| commit(cx)),
                )
                .into_any_element()
        } else {
            Check::new(("cell", index), on, label)
                .disabled(disabled)
                .tab_stop(false)
                .on_change(move |_, _, cx| commit(cx))
                .into_any_element()
        };
        self.frame(self.body().child(control))
    }

    /// The shared input in place of the cell, filling whatever holds it.
    pub(crate) fn editor(&self) -> impl IntoElement + use<K> {
        let p = palette();
        let error = self.editing.clone().flatten();
        let ring = if error.is_some() {
            p.danger.solid
        } else {
            p.accent
        };
        let finish = |step: Option<Step>| {
            let table = self.table.clone();
            move |window: &mut Window, cx: &mut App| {
                table.update(cx, |table, cx| table.finish(step, window, cx))
            }
        };
        let (enter, next, previous) = (
            finish(self.enter),
            finish(Some(Step::Next)),
            finish(Some(Step::Previous)),
        );
        let table = self.table.clone();
        let input = Styled::h(
            Input::new(self.input)
                .aria_label(self.column.label.clone())
                .appearance(false),
            px(theme::components().table.row - 2.),
        )
        .px(px(theme::metrics().s8))
        .pt(px(0.))
        .pb(px(theme::metrics().s2))
        .map(|this| match self.column.align {
            Align::Start => this,
            Align::Center => this.text_center(),
            Align::End => this.text_right(),
        })
        .when(self.column.numeric, |this| this.tabular())
        .when_some(error, |this, _| {
            this.suffix(icon(Glyph::Alert, theme::metrics().icon_sm).text_color(p.danger.solid))
        });
        div()
            .id(("editor", self.index))
            .size_full()
            .bg(p.surface)
            .border_1()
            .border_color(ring)
            .shadow(inset_ring(ring))
            .on_click(|_, _, cx| cx.stop_propagation())
            .on_action(move |_: &Enter, window, cx| enter(window, cx))
            .on_action(move |_: &IndentInline, window, cx| next(window, cx))
            .on_action(move |_: &OutdentInline, window, cx| previous(window, cx))
            .on_action(move |_: &Escape, window, cx| {
                table.update(cx, |table, cx| table.cancel(window, cx))
            })
            .child(input)
    }
}
