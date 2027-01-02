//! A virtualised table: a sticky header over rows that share the list row
//! language, with selection, sorting, column resizing and in-place cell editors.
mod cell;
mod column;
mod drag;
mod group;
mod group_header;
mod header;
mod state;

pub use cell::{Cell, TableRow};
pub use column::{Align, CellValue, Column, Sort};
pub use drag::{RowDrag, RowDrop, RowTarget};
pub use group::Group;
pub use state::{TableEvent, TableState};

pub(crate) use cell::{RowCells, Slot};
pub(crate) use header::Header;
pub(crate) use state::{CopyRows, Target};

use crate::RunCommand;
use crate::clipboard::{is_copy_command, is_copy_key};
use crate::icons::Glyph;
use crate::menu::{Menu, MenuButton, context_menu};
use crate::row::{RowFrame, RowState};
use crate::scroll::{self, Handle, Markers, ScrollbarExt, ScrollbarStyle};
use crate::strings::Text;
use crate::theme::{self, Tone};
use crate::typing::ContainerKeys;
use drag::{DropFn, Preview, RunOf, Wire};
use gpui_kit::base::ElementExt;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Div, ElementId, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, div, px, uniform_list,
};
use group::{Item, Layout};
use group_header::GroupHeader;
use header::ResizeColumn;
use std::ops::Range;
use std::rc::Rc;

type HeaderMenu = Rc<dyn Fn(&mut Window, &mut App) -> Menu>;
type RowMenu<K> = Rc<dyn Fn(&K, &[K], &mut Window, &mut App) -> Menu>;
type RenderRows = Rc<dyn Fn(Range<usize>, &mut Window, &mut App) -> Vec<TableRow>>;

/// A table over the application's rows. `K` identifies a row across sorting
/// and filtering; everything that outlives a frame is in [`TableState`].
#[derive(IntoElement)]
pub struct Table<K: Ord + Clone + 'static> {
    id: ElementId,
    state: Entity<TableState<K>>,
    columns: Rc<[Column]>,
    keys: Rc<[K]>,
    render: Option<RenderRows>,
    striped: bool,
    grid: bool,
    separators: bool,
    empty: Option<AnyElement>,
    groups: Option<Rc<[Group]>>,
    levels: Option<Rc<[u8]>>,
    markers: Option<scroll::MarkerSource>,
    scrollbar: ScrollbarStyle,
    on_drop: Option<DropFn<K>>,
    runs: Option<RunOf<K>>,
    preview: Preview<K>,
    wires: Vec<Wire<K>>,
    row_menu: Option<RowMenu<K>>,
    header_menu: Option<HeaderMenu>,
}

impl<K: Ord + Clone + 'static> ScrollbarExt for Table<K> {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl<K: Ord + Clone + 'static> Table<K> {
    pub fn new(id: impl Into<ElementId>, state: &Entity<TableState<K>>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            columns: Rc::new([]),
            keys: Rc::new([]),
            render: None,
            striped: false,
            grid: false,
            separators: true,
            empty: None,
            groups: None,
            levels: None,
            markers: None,
            scrollbar: ScrollbarStyle::default(),
            on_drop: None,
            runs: None,
            preview: Preview {
                label: None,
                caption: None,
            },
            wires: Vec::new(),
            row_menu: None,
            header_menu: None,
        }
    }
    pub fn columns(mut self, columns: impl IntoIterator<Item = Column>) -> Self {
        self.columns = columns.into_iter().collect();
        self
    }
    /// The row keys in display order, and the cells of a visible range of them.
    pub fn rows(
        mut self,
        keys: impl Into<Rc<[K]>>,
        render: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<TableRow> + 'static,
    ) -> Self {
        self.keys = keys.into();
        self.render = Some(Rc::new(render));
        self
    }
    pub fn striped(mut self) -> Self {
        self.striped = true;
        self
    }
    /// Vertical lines between columns.
    pub fn grid(mut self) -> Self {
        self.grid = true;
        self
    }
    pub fn separators(mut self, separators: bool) -> Self {
        self.separators = separators;
        self
    }
    /// Splits the rows into groups, each under a sticky header with a
    /// checkbox, a count and a summary. The groups take the keys of
    /// [`Table::rows`] in order, `len` rows each; a collapsed group renders
    /// none of its rows.
    pub fn group_by(mut self, groups: impl IntoIterator<Item = Group>) -> Self {
        self.groups = Some(groups.into_iter().collect());
        self
    }
    /// The depth of each row, 0 for a top-level row: a row owns the deeper
    /// rows after it. Rows with children get a disclosure and start closed;
    /// children are indented. Depths count within a group.
    pub fn levels(mut self, levels: impl Into<Rc<[u8]>>) -> Self {
        self.levels = Some(levels.into());
        self
    }
    /// Ticks on the vertical bar, such as search hits, as fractions of the
    /// scrollable length, read on each render; [`TableState::marks`] gives
    /// them for a set of rows, after collapsing.
    pub fn markers(mut self, at: impl Fn(&App) -> Vec<f32> + 'static, tone: Tone) -> Self {
        self.markers = Some((Rc::new(at), tone));
        self
    }
    /// Shown under the header while there are no rows.
    pub fn empty(mut self, empty: impl IntoElement) -> Self {
        self.empty = Some(empty.into_any_element());
        self
    }
    /// Makes the rows draggable, the selected ones together, and reports where
    /// they are dropped. The application moves them, or copies them. Pass
    /// [`Table::rows`] the same `Rc` of keys until they change: a drag compares
    /// a new one key by key.
    pub fn on_drop(mut self, f: impl Fn(&[K], RowDrop, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Rc::new(f));
        self
    }
    /// The application's block of each row, neighbours of one block having the
    /// same number. A row beside the seam of two blocks can then be dropped just
    /// across it, which changes its block and not the order.
    pub fn runs(mut self, run: impl Fn(&K) -> usize + 'static) -> Self {
        self.runs = Some(Rc::new(run));
        self
    }
    /// What follows the pointer for the dragged rows; by default their number.
    pub fn drag_label(mut self, f: impl Fn(&[K], &App) -> SharedString + 'static) -> Self {
        self.preview.label = Some(Rc::new(f));
        self
    }
    /// The words under the dragged rows, such as the place they would land. No
    /// place means a release would change nothing.
    pub fn drop_caption(
        mut self,
        f: impl Fn(&[K], Option<RowDrop>, &App) -> SharedString + 'static,
    ) -> Self {
        self.preview.caption = Some(Rc::new(f));
        self
    }
    /// Takes values of type `T` dragged from elsewhere, such as
    /// `ExternalPaths` for files from the desktop, whose `copy` means nothing.
    ///
    /// `aim` is given the row or the gap under the pointer, the nearer first,
    /// and returns where the value would land: there, at another place such as
    /// the next boundary between two blocks, or nowhere. A value no place takes
    /// is refused, and its drop does not reach the elements around the table.
    pub fn drop_target<T: 'static>(
        mut self,
        aim: impl Fn(&T, &RowTarget<K>, &App) -> Option<RowTarget<K>> + 'static,
        on_drop: impl Fn(&T, &RowTarget<K>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.wires.push(drag::wire(aim, on_drop));
        self
    }
    /// The menu a right-click on a row opens, built for that row and the rows
    /// selected; a click on an unselected row selects it alone first.
    pub fn on_context_menu(
        mut self,
        f: impl Fn(&K, &[K], &mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.row_menu = Some(Rc::new(f));
        self
    }
    /// The menu of the header, such as the columns to show: a right-click on
    /// it opens the menu, and so does a button at its end.
    pub fn header_menu(mut self, f: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        self.header_menu = Some(Rc::new(f));
        self
    }
}

/// What every row of one frame is drawn with.
struct Rows<K> {
    table: Entity<TableState<K>>,
    columns: Rc<[Column]>,
    widths: Rc<[f32]>,
    keys: Rc<[K]>,
    layout: Rc<Layout>,
    groups: Option<Rc<[Group]>>,
    levels: Option<Rc<[u8]>>,
    striped: bool,
    grid: bool,
    separators: bool,
    /// Set while the rows can be dragged.
    preview: Option<Preview<K>>,
    menu: Option<RowMenu<K>>,
}

impl<K: Ord + Clone + 'static> Rows<K> {
    fn header(&self, at: usize, window: &Window, cx: &App) -> Option<AnyElement> {
        let group = self.groups.as_ref()?.get(at)?;
        let state = self.table.read(cx);
        let active = state.focus.contains_focused(window, cx);
        Some(
            GroupHeader {
                table: &self.table,
                group,
                index: at,
                collapsed: state.is_group_collapsed(&group.id),
                check: state.group_state(at),
                cursor: active && state.header_cursor == Some(at),
                active,
            }
            .render(),
        )
    }

    /// The row at `index` of the keys, drawn as the `position`th line.
    fn row(
        &self,
        index: usize,
        position: usize,
        row: TableRow,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let key = &self.keys[index];
        let state = RowCells::new(&self.table, key, window, cx);
        state.resolve(
            |column| match (row.cells.get(column), self.columns.get(column)) {
                (Some(cell), Some(spec)) => cell.target(spec, row.disabled),
                _ => Target::Locked,
            },
            window,
            cx,
        );
        let label = row.cells.iter().find_map(Cell::label);
        let (disabled, strong_line) = (row.disabled, row.strong_line);
        let mut cells = row.cells.into_iter();
        let level = self
            .levels
            .as_ref()
            .map(|levels| usize::from(levels.get(index).copied().unwrap_or(0)));
        let indent = level.map_or(0., |level| (level + 1) as f32 * theme::metrics().indent);
        let nests = self
            .levels
            .as_ref()
            .is_some_and(|levels| group::has_children(levels, index));
        let open = self.table.read(cx).is_row_expanded(key);
        let cells: Vec<AnyElement> = self
            .columns
            .iter()
            .enumerate()
            .map(|(column, spec)| {
                Slot {
                    grid: self.grid,
                    indent: if column == 0 { indent } else { 0. },
                    locked: disabled,
                    ..state.slot(column, spec, self.widths[column])
                }
                .render(cells.next(), window, cx)
            })
            .collect();

        let (table, clicked) = (self.table.clone(), key.clone());
        let height = crate::theme::components().table.row;
        let disclosure = nests.then(|| self.disclosure(index, level.unwrap_or(0), open));
        let frame = RowFrame::new(("row", index), height, Role::Row)
            .state(RowState {
                selected: state.selected,
                cursor: state.row_cursor(),
                active: state.focused,
                disabled,
                striped: self.striped && position % 2 == 1,
            })
            .when(self.layout.structured(), |this| {
                let depth = level.unwrap_or(0) + 1 + usize::from(self.groups.is_some());
                this.branch(nests.then_some(open), depth)
            })
            .separator(self.separators)
            .when_some(label, |this, label| this.label(label))
            .on_click(Some(Box::new(move |event, _, cx| {
                table.update(cx, |table, cx| table.click_row(clicked.clone(), event, cx))
            })))
            .children(cells)
            .children(disclosure)
            .when(strong_line, |this| {
                this.child(
                    div()
                        .absolute()
                        .top(px(-1.))
                        .left_0()
                        .right_0()
                        .h(px(1.))
                        .bg(theme::palette().border_strong),
                )
            });
        let menu = self.menu.clone().filter(|_| !disabled);
        if self.preview.is_none() && menu.is_none() {
            return frame.into_any_element();
        }
        let table = self.table.read(cx);
        let (dragged, editing) = (table.is_dragged(key), table.editing.as_ref());
        let fixed = disabled || editing.is_some_and(|editing| editing.row == *key);
        let preview = self.preview.clone().filter(|_| !fixed);
        let line = div()
            .id(("line", index))
            .w_full()
            .when(dragged, |this| this.opacity(0.4))
            .child(frame)
            .when_some(preview, |this, preview| {
                drag::draggable(this, &self.table, key.clone(), preview)
            });
        let Some(menu) = menu else {
            return line.into_any_element();
        };
        let (pressed, table) = (self.table.clone(), self.table.clone());
        let (pressed_key, key) = (key.clone(), key.clone());
        let line = line.on_mouse_down(MouseButton::Right, move |_, _, cx| {
            pressed.update(cx, |table, cx| table.select_for_menu(&pressed_key, cx));
        });
        context_menu(line, move |window, cx| {
            let rows = table.read(cx).selected_rows();
            menu(&key, &rows, window, cx)
        })
        .into_any_element()
    }

    /// The chevron in the gutter before a parent row's first cell.
    fn disclosure(&self, index: usize, level: usize, open: bool) -> AnyElement {
        let table = self.table.clone();
        let indent = theme::metrics().indent;
        div()
            .id(("disclosure", index))
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(level as f32 * indent))
            .w(px(indent))
            .flex()
            .items_center()
            .justify_center()
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                table.update(cx, |table, cx| table.toggle_row(index, cx));
            })
            .child(crate::row::chevron(open))
            .into_any_element()
    }
}

impl<K: Ord + Clone + 'static> RenderOnce for Table<K> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let host = window.current_view();
        let (columns, keys) = (self.columns.clone(), self.keys.clone());
        let (groups, levels) = (self.groups.clone(), self.levels.clone());
        let widths = self.state.update(cx, |state, cx| {
            state.follow_drag(&keys, cx);
            state.drag.run = self.runs;
            state.set_structure(groups, levels);
            state.sync(columns, keys, host)
        });
        let state = self.state.read(cx);
        let layout = state.layout.clone();
        let markers = self.markers.map(|(at, tone)| Markers::new(at(cx), tone));
        let scroll = state.scroll.clone();
        let row_height = theme::components().table.row;
        let header = Header {
            table: &self.state,
            columns: &self.columns,
            widths: &widths,
            sort: state.sort.as_ref(),
            grid: self.grid,
            end: self
                .header_menu
                .as_ref()
                .map_or(0., |_| row_height + theme::metrics().resize_handle / 2.),
        }
        .render();
        let menu = self.header_menu.map(|menu| {
            let built = menu.clone();
            let button = MenuButton::icon_only("header-menu", Glyph::Columns, Text::Columns.get())
                .small()
                .align_end()
                .menu(move |window, cx| built(window, cx));
            (menu, header_corner(button))
        });
        let (header, corner) = match menu {
            Some((menu, corner)) => {
                let header = div().id("header-line").flex_none().w_full().child(header);
                let header = context_menu(header, move |window, cx| menu(window, cx));
                (header.into_any_element(), Some(corner))
            }
            None => (header, None),
        };
        let total = widths.iter().sum::<f32>();
        let count = layout.len();
        let shown = self.columns.len();
        let sticky = self
            .groups
            .is_some()
            .then(|| self.state.read(cx).top_line());
        let rows = Rows {
            table: self.state.clone(),
            columns: self.columns,
            widths,
            keys: self.keys,
            layout: layout.clone(),
            groups: self.groups,
            levels: self.levels,
            striped: self.striped,
            grid: self.grid,
            separators: self.separators,
            preview: self.on_drop.is_some().then_some(self.preview),
            menu: self.row_menu,
        };
        let render = self.render;
        let copy = render.clone().map(|render| -> CopyRows {
            Rc::new(move |rows, window, cx| {
                rows.iter()
                    .map(|row| {
                        let built = render(*row..*row + 1, window, cx).pop();
                        built.map_or_else(Vec::new, |row| {
                            row.cells.iter().take(shown).map(Cell::copy_text).collect()
                        })
                    })
                    .collect()
            })
        });
        self.state.update(cx, |state, _| state.copy = copy);
        let pinned = sticky.and_then(|top| {
            let (group, next) = layout.sticky(top)?;
            let row = crate::theme::components().table.row;
            let scrolled = -f32::from(scroll.0.borrow().base_handle.offset().y).min(0.);
            let push = ((next as f32 * row - scrolled) - row).min(0.);
            let header = rows.header(group, window, cx)?;
            Some(
                div()
                    .absolute()
                    .top(px(push))
                    .left_0()
                    .w(px(total))
                    .child(header),
            )
        });
        let mut body = uniform_list("rows", count, move |range, window, cx| {
            let mut lines = Vec::with_capacity(range.len());
            let mut at = range.start;
            while at < range.end {
                match rows.layout.at(at) {
                    Item::Header(group) => {
                        lines.extend(rows.header(group, window, cx));
                        at += 1;
                    }
                    Item::Row(first) => {
                        let run = (at + 1..range.end)
                            .take_while(|next| {
                                rows.layout.at(*next) == Item::Row(first + next - at)
                            })
                            .count()
                            + 1;
                        let built = match &render {
                            Some(render) => render(first..first + run, window, cx),
                            None => Vec::new(),
                        };
                        for (offset, row) in built.into_iter().enumerate() {
                            lines.push(rows.row(first + offset, at + offset, row, window, cx));
                        }
                        at += run;
                    }
                }
            }
            lines
        })
        .track_scroll(&scroll)
        .flex_1()
        .min_h_0();
        let (cleared, keyed) = (self.state.clone(), self.state.clone());
        body.interactivity()
            .on_click(move |_, _, cx| cleared.update(cx, |table, cx| table.click_empty(cx)));
        let nested = layout.structured();
        let drags = self.on_drop.is_some() || !self.wires.is_empty();
        let overlay = drags.then(|| drag::overlay(&self.state, self.on_drop));
        let body = if pinned.is_some() || drags {
            let over = self.state.clone();
            let body = div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(body)
                .children(overlay)
                .children(pinned)
                .can_drop(move |_, _, cx| over.read(cx).drop_target().is_some());
            let wired = self.wires.iter();
            wired
                .fold(body, |body, wire| wire(body, &self.state))
                .into_any_element()
        } else {
            body.into_any_element()
        };
        let modified = self.state.clone();
        Shell {
            id: self.id,
            state: self.state,
            role: if nested { Role::TreeGrid } else { Role::Grid },
            header: Some(header),
            body,
            width: total,
            empty: self.empty.filter(|_| count == 0),
            on_key: Box::new(move |event, _, cx| {
                keyed.update(cx, |table, cx| table.key_down(event, cx))
            }),
            markers,
            scrollbar: self.scrollbar,
        }
        .render(cx)
        .on_modifiers_changed(move |event, _, cx| {
            modified.update(cx, |table, cx| table.modify(event.modifiers, cx));
        })
        .children(corner)
    }
}

/// Holds `button` at the end of the header, over the columns scrolled there
/// but beside the divider of the last one.
fn header_corner(button: MenuButton) -> Div {
    let (p, row) = (theme::palette(), theme::components().table.row);
    div()
        .absolute()
        .top_0()
        .right(px(theme::metrics().resize_handle / 2.))
        .size(px(row))
        .flex()
        .items_center()
        .justify_center()
        .bg(p.sunken)
        .border_b_1()
        .border_color(p.border)
        .occlude()
        .child(button)
}

/// The frame a table and a tree share around their rows: focus, keys, the
/// measured viewport, column resizing, both scrollbars and the empty state.
pub(crate) struct Shell<K> {
    pub id: ElementId,
    pub state: Entity<TableState<K>>,
    pub role: Role,
    pub header: Option<AnyElement>,
    pub body: AnyElement,
    /// The width of all columns, past which the rows scroll sideways.
    pub width: f32,
    pub empty: Option<AnyElement>,
    pub on_key: crate::list::KeyAction,
    pub markers: Option<Markers>,
    pub scrollbar: ScrollbarStyle,
}

impl<K: Ord + Clone + 'static> Shell<K> {
    pub fn render(self, cx: &App) -> Stateful<Div> {
        let state = self.state.read(cx);
        let (focus, scroll, h_scroll) = (
            state.focus.clone(),
            state.scroll.clone(),
            state.h_scroll.clone(),
        );
        let row = crate::theme::components().table.row;
        let top = if self.header.is_some() { row } else { 0. };
        let fit = state.fit_width().min(self.width);
        let (measured, dragged) = (self.state.clone(), self.state.clone());
        let (copied_by_key, copied_by_command) = (self.state.clone(), self.state);
        div()
            .id(self.id)
            .role(self.role)
            .track_focus(&focus)
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .on_container_key(self.on_key)
            .on_container_key(move |event, window, cx| {
                if is_copy_key(event, cx) && TableState::copy_selection(&copied_by_key, window, cx)
                {
                    cx.stop_propagation();
                }
            })
            .on_action(move |action: &RunCommand, window, cx| {
                let copied = is_copy_command(action)
                    && TableState::copy_selection(&copied_by_command, window, cx);
                if !copied {
                    cx.propagate();
                }
            })
            .on_drag_move::<ResizeColumn>(move |event, _, cx| {
                let column = event.drag(cx).0;
                let x = event.event.position.x;
                dragged.update(cx, |table, cx| table.drag_resize(column, x, cx));
            })
            .when(top > 0., |shell| {
                let p = crate::theme::palette();
                shell.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(top))
                        .bg(p.sunken)
                        .border_b_1()
                        .border_color(p.border),
                )
            })
            .child(scroll::frame(
                "frame",
                self.scrollbar,
                div()
                    .relative()
                    .size_full()
                    .on_prepaint(move |bounds, window, cx| {
                        let width = f32::from(bounds.size.width);
                        if (measured.read(cx).viewport() - width).abs() > 0.5 {
                            window.defer(cx, move |_, cx| {
                                measured.update(cx, |table, cx| table.set_viewport(width, cx))
                            });
                        }
                    })
                    .child(
                        div()
                            .id("columns")
                            .flex()
                            .size_full()
                            .overflow_x_scroll()
                            .track_scroll(&h_scroll)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_none()
                                    .h_full()
                                    .w(px(self.width))
                                    .min_w_full()
                                    .children(self.header)
                                    .child(self.body),
                            ),
                    )
                    .when_some(self.empty, |this, empty| {
                        this.child(
                            div()
                                .absolute()
                                .top(px(top))
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .flex()
                                .flex_col()
                                .child(empty),
                        )
                    }),
                Some(
                    Handle::new(&scroll)
                        .below(px(top))
                        .step(px(row))
                        .markers(self.markers),
                ),
                Some(Handle::new(&h_scroll).content_width(px(fit)).step(px(row))),
            ))
    }
}

#[cfg(test)]
mod drag_tests;
#[cfg(test)]
mod grouped_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::COPY;
    use crate::selection::walk;
    use gpui_kit::{
        AppContext, ClipboardItem, Context, Focusable, Modifiers, MouseButton, MouseDownEvent,
        MouseUpEvent, Render, SharedString, TestAppContext, VisualTestContext, point,
    };
    use std::cell::{Cell as Counter, RefCell};

    type Commits = Rc<RefCell<Vec<(usize, SharedString, CellValue)>>>;

    struct Layers {
        table: Entity<TableState<usize>>,
        count: usize,
        /// Also show the always-live choice and checkbox columns.
        live: bool,
        built: Rc<Counter<usize>>,
        commits: Commits,
    }

    impl Layers {
        fn new(count: usize, live: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
            let table = cx.new(|cx| TableState::new(window, cx));
            let commits = Commits::default();
            let seen = commits.clone();
            cx.subscribe(&table, move |_, _, event, _| {
                if let TableEvent::Commit { row, column, value } = event {
                    seen.borrow_mut()
                        .push((*row, column.clone(), value.clone()));
                }
            })
            .detach();
            Self {
                table,
                count,
                live,
                built: Rc::default(),
                commits,
            }
        }
    }

    fn weight() -> Column {
        Column::new("weight", "Lineweight")
            .number(crate::NumberText::point())
            .validate(|text| match text.trim().parse::<f64>() {
                Ok(weight) if weight <= 2.11 => Ok(()),
                _ => Err("At most 2.11 mm".into()),
            })
    }

    impl Render for Layers {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let built = self.built.clone();
            let keys: Vec<usize> = (0..self.count).collect();
            let live = [
                Column::new("colour", "Colour").choice(["Red", "Green"]),
                Column::new("plot", "Plot").checkbox(),
            ];
            div().size_full().flex().flex_col().child(
                Table::new("layers", &self.table)
                    .columns(
                        [
                            Column::new("name", "Layer").text().flex(),
                            Column::new("state", "State").sortable(),
                            weight(),
                        ]
                        .into_iter()
                        .chain(live.into_iter().filter(|_| self.live)),
                    )
                    .rows(keys, move |range, _, _| {
                        built.set(built.get() + range.len());
                        range
                            .map(|row| {
                                let name = Cell::text(format!("A-WALL-{row}"));
                                TableRow::new()
                                    .cell(if row == 2 { name.read_only() } else { name })
                                    .cell("Thawed")
                                    .cell("0.25")
                                    .cell("Red")
                                    .cell(false)
                            })
                            .collect()
                    }),
            )
        }
    }

    fn layers(
        count: usize,
        live: bool,
        cx: &mut TestAppContext,
    ) -> (Entity<Layers>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::menu::init(cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| Layers::new(count, live, window, cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui_kit::test]
    fn the_key_and_the_command_copy_the_selected_rows_as_tsv(cx: &mut TestAppContext) {
        let (view, cx) = layers(3, true, cx);
        let table = view.read_with(cx, |view, _| view.table.clone());
        table.update(cx, |table, cx| {
            let keys = [0, 1, 2];
            table.select(
                |selection| {
                    selection.select(0, false, false, &keys);
                    selection.select(2, false, true, &keys);
                },
                cx,
            );
        });
        cx.update(|window, cx| table.focus_handle(cx).focus(window, cx));
        cx.run_until_parked();
        let expected = "A-WALL-0\tThawed\t0.25\tRed\tfalse\nA-WALL-2\tThawed\t0.25\tRed\tfalse";
        for copy in [
            |cx: &mut VisualTestContext| cx.simulate_keystrokes("ctrl-c"),
            |cx: &mut VisualTestContext| cx.dispatch_action(RunCommand::new(COPY)),
        ] {
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            copy(cx);
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some(expected));
        }
    }

    #[gpui_kit::test]
    fn a_five_thousand_row_table_builds_only_visible_rows(cx: &mut TestAppContext) {
        let (view, cx) = layers(5_000, false, cx);
        let built = view.read_with(cx, |view, _| view.built.get());
        assert!(built > 0 && built < 200, "{built} of 5,000 rows built");
        let table = view.read_with(cx, |view, _| view.table.clone());
        table.update(cx, |table, cx| table.scroll_to(4_000, cx));
        for _ in 0..2 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        let scrolled = table.read_with(cx, |table, _| {
            -f32::from(table.scroll.0.borrow().base_handle.offset().y)
        });
        assert!(scrolled > 1_000., "row 4,000 was scrolled to: {scrolled}");
    }

    #[gpui_kit::test]
    fn editors_commit_cancel_move_between_cells_and_keep_rejected_values(cx: &mut TestAppContext) {
        let (view, cx) = layers(3, false, cx);
        let (table, commits) =
            view.read_with(cx, |view, _| (view.table.clone(), view.commits.clone()));
        let editing = |cx: &mut VisualTestContext| {
            table.read_with(cx, |table, _| {
                table
                    .editing
                    .as_ref()
                    .map(|editing| (editing.row, editing.column))
            })
        };
        let typed = |cx: &mut VisualTestContext| {
            table.read_with(cx, |table, cx| table.input.read(cx).value().to_string())
        };
        let shown = |cx: &mut VisualTestContext| {
            table.read_with(cx, |table, _| table.shown(&1, &weight(), &"0.25".into()))
        };
        let committed = || std::mem::take(&mut *commits.borrow_mut());

        table.update(cx, |table, cx| table.edit(0, "name", cx));
        cx.run_until_parked();
        assert_eq!(editing(cx), Some((0, 0)));
        assert_eq!(typed(cx), "A-WALL-0");

        cx.simulate_input("A-DOOR");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            committed(),
            [(0, "name".into(), CellValue::Text("A-DOOR".into()))]
        );
        assert_eq!(editing(cx), Some((1, 0)), "Enter moves down");

        cx.simulate_keystrokes("tab");
        assert_eq!(editing(cx), Some((1, 2)), "Tab skips the read-only column");
        assert_eq!(committed(), [], "an unchanged value is not committed");

        cx.simulate_input("9");
        cx.simulate_keystrokes("tab");
        assert_eq!(editing(cx), None, "a rejected value does not move on");
        assert_eq!(committed(), []);
        assert_eq!(shown(cx), "9", "the rejected value stays on the cell");

        cx.simulate_keystrokes("f2");
        assert_eq!((editing(cx), typed(cx).as_str()), (Some((1, 2)), "9"));
        cx.simulate_keystrokes("escape");
        assert_eq!((editing(cx), shown(cx).as_ref()), (None, "0.25"));
        assert_eq!(committed(), [], "Escape commits nothing");

        cx.simulate_keystrokes("1");
        assert_eq!((editing(cx), typed(cx).as_str()), (Some((1, 2)), "1"));
        cx.simulate_keystrokes("tab");
        assert_eq!(committed(), [(1, "weight".into(), CellValue::Number(1.))]);
        assert_eq!(editing(cx), Some((2, 2)), "Tab wraps past a read-only cell");

        cx.simulate_keystrokes("shift-tab");
        assert_eq!(editing(cx), Some((1, 2)), "Shift+Tab wraps back");
        cx.simulate_keystrokes("escape");
        assert_eq!(editing(cx), None);
    }

    struct Register {
        table: Entity<TableState<usize>>,
        activated: Rc<RefCell<Vec<usize>>>,
    }

    impl Render for Register {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().flex_col().child(
                Table::new("register", &self.table)
                    .columns([Column::new("sheet", "Sheet").flex()])
                    .rows((0..walk::ROWS).collect::<Vec<_>>(), |range, _, _| {
                        range
                            .map(|row| TableRow::new().cell(format!("A-10{row}")))
                            .collect()
                    }),
            )
        }
    }

    fn register(cx: &mut TestAppContext) -> (Entity<Register>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|window, cx| {
            let table = cx.new(|cx| TableState::new(window, cx));
            let activated = Rc::new(RefCell::new(Vec::new()));
            let seen = activated.clone();
            cx.subscribe(&table, move |_, _, event, _| {
                if let TableEvent::Activated(row) = event {
                    seen.borrow_mut().push(*row);
                }
            })
            .detach();
            Register { table, activated }
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        (view, cx)
    }

    #[gpui_kit::test]
    fn clicks_and_keys_select_rows_through_the_window(cx: &mut TestAppContext) {
        let (view, cx) = register(cx);
        walk::run(
            cx,
            |row| {
                let row = row.unwrap_or(walk::ROWS + 1);
                point(
                    px(40.),
                    px(crate::theme::metrics().row
                        + crate::theme::metrics().row * (row as f32 + 0.5)),
                )
            },
            |cx| {
                view.read_with(cx, |view, cx| {
                    let selection = &view.table.read(cx).selection;
                    selection.rows().iter().copied().collect()
                })
            },
        );
    }

    #[gpui_kit::test]
    fn enter_and_a_double_click_activate_a_row_without_editors(cx: &mut TestAppContext) {
        let (view, cx) = register(cx);
        view.update_in(cx, |view, window, cx| {
            view.table.focus_handle(cx).focus(window, cx)
        });
        let activated = view.read_with(cx, |view, _| view.activated.clone());

        cx.simulate_keystrokes("down enter");
        assert_eq!(*activated.borrow(), [1]);

        let position = point(
            px(40.),
            px(crate::theme::metrics().row + crate::theme::metrics().row * 2.5),
        );
        let (button, modifiers, click_count) = (MouseButton::Left, Modifiers::default(), 2);
        cx.simulate_event(MouseDownEvent {
            position,
            modifiers,
            button,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position,
            modifiers,
            button,
            click_count,
        });
        assert_eq!(*activated.borrow(), [1, 2]);
        let selected = view.read_with(cx, |view, cx| view.table.read(cx).selection.single());
        assert_eq!(selected, Some(2));
    }

    #[gpui_kit::test]
    fn the_mouse_reaches_cells_headers_and_dividers(cx: &mut TestAppContext) {
        let (view, cx) = layers(3, true, cx);
        let (table, commits) =
            view.read_with(cx, |view, _| (view.table.clone(), view.commits.clone()));
        let widths =
            |cx: &mut VisualTestContext| table.read_with(cx, |table, _| table.widths.to_vec());
        let selected = |cx: &mut VisualTestContext| {
            table.read_with(cx, |table, _| {
                let rows: Vec<usize> = table.selection.rows().iter().copied().collect();
                (rows, table.is_editing())
            })
        };
        let (name, state) = (widths(cx)[0], widths(cx)[1]);
        let at = |x: f32, row: Option<usize>| {
            let y = row.map_or(crate::theme::metrics().row / 2., |row| {
                crate::theme::metrics().row + crate::theme::metrics().row * (row as f32 + 0.5)
            });
            point(px(x), px(y))
        };
        let read_only = name + 40.;
        let none = Modifiers::default();

        cx.simulate_click(at(40., Some(1)), none);
        assert_eq!(selected(cx), (vec![1], true), "a click opens the editor");
        cx.simulate_keystrokes("escape");

        cx.simulate_click(at(read_only, Some(2)), none);
        assert_eq!(selected(cx), (vec![2], false), "a row click replaces");

        cx.simulate_click(at(read_only, None), none);
        cx.simulate_click(at(read_only, None), none);
        let sort = table.read_with(cx, |table, _| table.sort().cloned());
        let descending = Sort {
            column: "state".into(),
            descending: true,
        };
        assert_eq!(sort, Some(descending), "a second header click reverses");

        let live = name + state + 120.;
        cx.simulate_click(at(live + 40., Some(0)), none);
        assert!(
            table.read_with(cx, |table, _| table.menu.is_some()),
            "a choice cell opens its menu"
        );
        cx.simulate_keystrokes("escape");
        assert!(table.read_with(cx, |table, _| table.menu.is_none()));
        cx.simulate_click(at(live + 180., Some(1)), none);
        assert_eq!(
            *commits.borrow(),
            [(1, "plot".into(), CellValue::Bool(true))],
            "a checkbox cell commits at once"
        );
        assert_eq!(selected(cx), (vec![0], false), "and leaves the selection");

        let divider = name + state;
        cx.simulate_mouse_down(at(divider, None), MouseButton::Left, none);
        for moved in [10., 40.] {
            cx.simulate_mouse_move(at(divider - moved, None), MouseButton::Left, none);
        }
        cx.simulate_mouse_up(at(divider - 40., None), MouseButton::Left, none);
        assert_eq!(
            widths(cx)[..3],
            [name + 40., state - 40., 120.],
            "flex takes the spare"
        );
    }
}
