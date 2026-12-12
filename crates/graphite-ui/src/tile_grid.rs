//! A virtualised, wrapping grid of tiles keyed by identity: picks like a list
//! (Ctrl toggles, Shift extends), moves its cursor through the 2D grid, and
//! reorders by drag with an insertion marker, edge auto-scroll and Escape to
//! cancel. Only the rows in view are built; the caller's `tile` closure draws
//! a placeholder until its picture is ready.
use crate::drop::FileDrop;
use crate::list::DragPreview;
use crate::menu::{Menu, context_menu};
use crate::paths::FileTypes;
use crate::scroll::{self, Handle, ScrollbarExt, ScrollbarStyle};
use crate::selection::Selection;
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, RenderOnce, Role, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, canvas, div, point, px,
    uniform_list,
};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const DEFAULT_SIZE: f32 = 96.;
const CAPTION: f32 = 16.;
const BAR: f32 = 2.;
/// How far the pointer moves with the button down before a press becomes a drag.
const DRAG_START: f32 = 4.;
/// The strip at the top and bottom of the grid where a drag scrolls it.
const EDGE: f32 = 40.;
/// Scroll speed at the very edge of the strip, in pixels per second.
const TOP_SPEED: f32 = 900.;
/// Longest step one frame may scroll, so a stalled frame does not leap.
const LONGEST_STEP: Duration = Duration::from_millis(50);

/// Which corner of a tile a badge sits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// What a tile is, for the `tile` closure to draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TileState {
    pub selected: bool,
    /// The tile [`TileGrid::current`] names, such as the page on show.
    pub current: bool,
    /// The keyboard cursor is on it and the grid has focus.
    pub focused: bool,
    /// It is part of the block being dragged.
    pub dragging: bool,
}

pub enum TileEvent<K> {
    SelectionChanged,
    /// Enter or a double click.
    Activated(K),
}

type Reorder<K> = Rc<dyn Fn(&[K], usize, &mut Window, &mut App)>;

struct Press<K> {
    key: K,
    from: Point<Pixels>,
    /// A click that lands on a selected tile keeps the selection until the
    /// button is released without a drag.
    collapse: bool,
}

struct Drag<K> {
    moved: Vec<K>,
    set: BTreeSet<K>,
    pointer: Point<Pixels>,
    at: usize,
    preview: Entity<DragPreview>,
}

/// Where the grid sits in the window and how it is cut into cells.
#[derive(Clone, Copy, Default)]
struct Metrics {
    origin: Point<Pixels>,
    width: f32,
    height: f32,
    cell_w: f32,
    cell_h: f32,
    columns: usize,
}

pub struct TileGridState<K> {
    keys: Vec<K>,
    selection: Selection<K>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    metrics: Metrics,
    multi: bool,
    press: Option<Press<K>>,
    drag: Option<Drag<K>>,
    reorder: Option<Reorder<K>>,
    tick: Option<Instant>,
    built: Rc<Cell<usize>>,
}

impl<K: 'static> EventEmitter<TileEvent<K>> for TileGridState<K> {}

impl<K: Ord + Clone + 'static> TileGridState<K> {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            keys: Vec::new(),
            selection: Selection::default(),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            metrics: Metrics {
                columns: 1,
                ..Metrics::default()
            },
            multi: false,
            press: None,
            drag: None,
            reorder: None,
            tick: None,
            built: Rc::default(),
        }
    }

    /// The tiles in display order. Set it when the data changes, not per frame.
    pub fn set_keys(&mut self, keys: Vec<K>, cx: &mut Context<Self>) {
        let live: BTreeSet<&K> = keys.iter().collect();
        let before = self.selection.len();
        self.selection.retain(|key| live.contains(key));
        let shrunk = self.selection.len() != before;
        self.keys = keys;
        self.cancel(cx);
        if shrunk {
            cx.emit(TileEvent::SelectionChanged);
        }
        cx.notify();
    }

    pub fn keys(&self) -> &[K] {
        &self.keys
    }

    pub fn selection(&self) -> &Selection<K> {
        &self.selection
    }

    /// The selected tiles in display order.
    pub fn selected(&self) -> Vec<K> {
        self.keys
            .iter()
            .filter(|key| self.selection.contains(*key))
            .cloned()
            .collect()
    }

    pub fn set_selection(&mut self, keys: BTreeSet<K>, cx: &mut Context<Self>) {
        self.selection.set(keys);
        self.changed(cx);
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// How many tiles the last frame built: the rows in view, not the data.
    pub fn tiles_built(&self) -> usize {
        self.built.get()
    }

    /// Scrolls the row of `key` into view.
    pub fn scroll_to(&mut self, key: &K, cx: &mut Context<Self>) {
        if let Some(ix) = self.keys.iter().position(|known| known == key) {
            self.scroll
                .scroll_to_item(ix / self.metrics.columns, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Scrolls by `dy` pixels, positive downwards, within the content.
    pub fn scroll_by(&mut self, dy: f32, cx: &mut Context<Self>) {
        self.shift_offset(dy);
        cx.notify();
    }

    /// Whether a reorder drag is in progress.
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Ends a drag or a press without moving anything.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() || self.press.take().is_some() {
            cx.notify();
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TileEvent::SelectionChanged);
        cx.notify();
    }

    fn offset(&self) -> f32 {
        -f32::from(self.scroll.0.borrow().base_handle.offset().y)
    }

    fn shift_offset(&mut self, dy: f32) {
        let m = self.metrics;
        let rows = self.keys.len().div_ceil(m.columns.max(1));
        let longest = (rows as f32 * m.cell_h - m.height).max(0.);
        let to = (self.offset() + dy).clamp(0., longest);
        self.scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), px(-to)));
    }

    fn insertion_at(&self, pointer: Point<Pixels>) -> usize {
        let m = self.metrics;
        let x = f32::from(pointer.x - m.origin.x) - theme::metrics().s8;
        let y = f32::from(pointer.y - m.origin.y) + self.offset();
        insert_at(x, y, (m.cell_w, m.cell_h), m.columns, self.keys.len())
    }

    fn page(&self) -> usize {
        let m = self.metrics;
        ((m.height / m.cell_h.max(1.)).floor() as usize).max(1) * m.columns
    }

    fn press(&mut self, ix: usize, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(key) = self.keys.get(ix).cloned() else {
            return;
        };
        let modifiers = event.modifiers;
        let (shift, secondary) = (modifiers.shift, modifiers.secondary(cx));
        let plain = !shift && !secondary;
        let selected = self.selection.contains(&key);
        if !(plain && selected) {
            let (shift, secondary) = (shift && self.multi, secondary && self.multi);
            self.selection
                .select(key.clone(), shift, secondary, &self.keys);
            self.changed(cx);
        }
        self.press = Some(Press {
            key: key.clone(),
            from: event.position,
            collapse: plain && selected && self.selection.len() > 1,
        });
        if event.click_count == 2 && plain {
            cx.emit(TileEvent::Activated(key));
        }
    }

    /// Follows the pointer: starts a drag once it has moved far enough.
    fn track(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(press) = &self.press else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            return self.cancel(cx);
        }
        if self.drag.is_none() {
            let (dx, dy) = (
                f32::from(event.position.x - press.from.x),
                f32::from(event.position.y - press.from.y),
            );
            if self.reorder.is_none() || dx.hypot(dy) < DRAG_START {
                return;
            }
            let moved = if self.selection.contains(&press.key) {
                self.selected()
            } else {
                vec![press.key.clone()]
            };
            let label: SharedString = match moved.as_slice() {
                [_] => SharedString::default(),
                _ => Text::TileItems.fill(&[("count", &moved.len())]),
            };
            self.drag = Some(Drag {
                set: moved.iter().cloned().collect(),
                moved,
                pointer: event.position,
                at: 0,
                preview: cx.new(|_| DragPreview(label)),
            });
        }
        let at = self.insertion_at(event.position);
        if let Some(drag) = &mut self.drag {
            drag.pointer = event.position;
            drag.at = at;
        }
        cx.notify();
    }

    /// The button went up: a click that collapses a multi-selection, or the end
    /// of a drag, whose reorder is returned to be called outside the update.
    fn release(&mut self, cx: &mut Context<Self>) -> Option<(Reorder<K>, Vec<K>, usize)> {
        let press = self.press.take()?;
        let Some(drag) = self.drag.take() else {
            if press.collapse {
                self.selection.select_only(press.key);
                self.changed(cx);
            }
            return None;
        };
        cx.notify();
        let positions: Vec<usize> = self
            .keys
            .iter()
            .enumerate()
            .filter(|(_, key)| drag.set.contains(*key))
            .map(|(ix, _)| ix)
            .collect();
        if no_move(&positions, drag.at) {
            return None;
        }
        Some((self.reorder.clone()?, drag.moved, drag.at))
    }

    /// Scrolls while a drag is held near the top or bottom edge; true while
    /// it should keep scrolling, so the caller asks for another frame.
    fn auto_scroll(&mut self, now: Instant) -> bool {
        let last = self.tick.replace(now);
        let Some(pointer) = self.drag.as_ref().map(|drag| drag.pointer) else {
            self.tick = None;
            return false;
        };
        let speed = edge_speed(
            f32::from(pointer.y - self.metrics.origin.y),
            self.metrics.height,
        );
        if let Some(last) = last.filter(|_| speed != 0.) {
            let dt = now.saturating_duration_since(last).min(LONGEST_STEP);
            self.shift_offset(speed * dt.as_secs_f32());
            let at = self.insertion_at(pointer);
            if let Some(drag) = &mut self.drag {
                drag.at = at;
            }
        }
        speed != 0.
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let (shift, secondary) = (modifiers.shift, modifiers.secondary(cx));
        if key == "escape" && (self.drag.is_some() || self.press.is_some()) {
            self.cancel(cx);
            cx.stop_propagation();
            return;
        }
        let cursor = self
            .selection
            .cursor()
            .or(self.selection.rows().first())
            .and_then(|key| self.keys.iter().position(|known| known == key));
        if key == "enter" {
            if let Some(key) = cursor.map(|ix| self.keys[ix].clone()) {
                cx.emit(TileEvent::Activated(key));
                cx.stop_propagation();
            }
            return;
        }
        let scroll_to = if let Some(dest) = target(
            key,
            cursor,
            self.metrics.columns,
            self.keys.len(),
            self.page(),
        ) {
            let to = self.keys[dest].clone();
            match (shift && self.multi, secondary && self.multi) {
                (true, additive) => {
                    if self.selection.is_empty() {
                        self.selection
                            .select_only(self.keys[cursor.unwrap_or(0)].clone());
                    }
                    self.selection.select(to, true, additive, &self.keys);
                }
                (false, true) => self.selection.move_cursor(to),
                (false, false) => self.selection.select_only(to),
            }
            Some(dest)
        } else if self.multi || key == "escape" {
            self.selection
                .key(key, false, secondary, &self.keys)
                .flatten()
        } else {
            return;
        };
        if let Some(ix) = scroll_to {
            self.scroll
                .scroll_to_item(ix / self.metrics.columns, ScrollStrategy::Nearest);
        }
        self.changed(cx);
        cx.stop_propagation();
    }
}

/// Where an arrow, Home, End or page key takes the cursor from `at`, over
/// `count` tiles in rows of `columns`, a page being `page` tiles; `None` for
/// any other key. A row's ends wrap to the neighbouring row; Up and Down stop
/// at the first and last row; with no cursor a movement key lands on the first tile.
fn target(
    key: &str,
    at: Option<usize>,
    columns: usize,
    count: usize,
    page: usize,
) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let Some(at) = at else {
        return matches!(
            key,
            "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
        )
        .then_some(0);
    };
    let down = |by: usize| {
        if at / columns == last / columns {
            at
        } else {
            (at + by).min(last)
        }
    };
    Some(match key {
        "left" => at.saturating_sub(1),
        "right" => (at + 1).min(last),
        "up" => at.saturating_sub(columns),
        "down" => down(columns),
        "pageup" => at.saturating_sub(page),
        "pagedown" => down(page),
        "home" => 0,
        "end" => last,
        _ => return None,
    })
}

/// The insertion index, between tiles, nearest `(x, y)` in content coordinates
/// (`x` from the first column); tiles are `cell` wide and tall, in rows of `columns`.
fn insert_at(x: f32, y: f32, cell: (f32, f32), columns: usize, count: usize) -> usize {
    let row = (y / cell.1).floor().max(0.) as usize;
    let col = ((x / cell.0).floor().max(0.) as usize).min(columns - 1);
    let after = x - (col as f32 * cell.0) > cell.0 / 2.;
    (row * columns + col + usize::from(after)).min(count)
}

/// The row and the column edge an insertion index is drawn at; the end of the
/// list sits on the right edge of the last tile.
fn marker_cell(at: usize, count: usize, columns: usize) -> (usize, usize) {
    match at.checked_sub(1).filter(|_| at >= count) {
        Some(last) => (last / columns, last % columns + 1),
        None => (at / columns, at % columns),
    }
}

/// Scroll speed in pixels per second, negative upwards, for a pointer `y`
/// pixels from the top of a viewport `height` tall: zero outside the edge
/// strips, growing to [`TOP_SPEED`] at and beyond the edge.
fn edge_speed(y: f32, height: f32) -> f32 {
    let strip = EDGE.min(height / 3.);
    let depth = |into: f32| (into / strip).clamp(0., 1.) * TOP_SPEED;
    depth(y - (height - strip)) - depth(strip - y)
}

/// Whether dropping the tiles at `positions` (ascending) before index `at`
/// leaves the order as it was: one run of neighbours dropped on or beside itself.
fn no_move(positions: &[usize], at: usize) -> bool {
    match (positions.first(), positions.last()) {
        (Some(first), Some(last)) => {
            last - first + 1 == positions.len() && (*first..=last + 1).contains(&at)
        }
        _ => true,
    }
}

/// Moves `moved` in `keys` to sit before the tile that was at index `at`
/// (`keys.len()` for the end), keeping their relative order; the callback of
/// [`TileGrid::on_reorder`] reports exactly these arguments.
pub fn reorder<K: Ord + Clone>(keys: &mut Vec<K>, moved: &[K], at: usize) {
    let set: BTreeSet<&K> = moved.iter().collect();
    let before = keys[..at.min(keys.len())]
        .iter()
        .filter(|key| set.contains(key))
        .count();
    let block: Vec<K> = keys
        .iter()
        .filter(|key| set.contains(key))
        .cloned()
        .collect();
    keys.retain(|key| !set.contains(key));
    let to = at - before.min(at);
    keys.splice(to..to, block);
}

type Tile<K> = Rc<dyn Fn(&K, TileState) -> AnyElement>;
type Label<K> = Rc<dyn Fn(&K) -> SharedString>;
type BadgeFn<K> = Rc<dyn Fn(&K) -> Option<AnyElement>>;
type MenuFn<K> = Rc<dyn Fn(&[K], &mut Window, &mut App) -> Menu>;
type Dropped = Rc<dyn Fn(Vec<PathBuf>, usize, &mut Window, &mut App)>;

/// The tiles of a [`TileGridState`], each drawn by the `tile` closure into a
/// square of [`Self::tile_size`] pixels; the closure's element fills the square.
#[derive(IntoElement)]
pub struct TileGrid<K: Ord + Clone + 'static> {
    id: ElementId,
    state: Entity<TileGridState<K>>,
    size: f32,
    tile: Option<Tile<K>>,
    label: Option<Label<K>>,
    badges: Vec<(Corner, BadgeFn<K>)>,
    current: Option<K>,
    multi: bool,
    reorder: Option<Reorder<K>>,
    menu: Option<MenuFn<K>>,
    files: Option<(FileTypes, Dropped)>,
    scrollbar: ScrollbarStyle,
}

impl<K: Ord + Clone + 'static> ScrollbarExt for TileGrid<K> {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl<K: Ord + Clone + 'static> TileGrid<K> {
    pub fn new(id: impl Into<ElementId>, state: &Entity<TileGridState<K>>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            size: DEFAULT_SIZE,
            tile: None,
            label: None,
            badges: Vec::new(),
            current: None,
            multi: false,
            reorder: None,
            menu: None,
            files: None,
            scrollbar: ScrollbarStyle::default(),
        }
    }

    /// The edge of each tile's square, in pixels.
    pub fn tile_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Draws a tile. Return a placeholder while its picture loads; the grid
    /// calls this only for tiles in view.
    pub fn tile(mut self, tile: impl Fn(&K, TileState) -> AnyElement + 'static) -> Self {
        self.tile = Some(Rc::new(tile));
        self
    }

    /// The caption under each tile and its accessible name.
    pub fn label(mut self, label: impl Fn(&K) -> SharedString + 'static) -> Self {
        self.label = Some(Rc::new(label));
        self
    }

    /// A badge laid over a corner of each tile, painted apart from the tile so
    /// that changing it does not redraw the picture.
    pub fn badge(
        mut self,
        corner: Corner,
        badge: impl Fn(&K) -> Option<AnyElement> + 'static,
    ) -> Self {
        self.badges.push((corner, Rc::new(badge)));
        self
    }

    /// The tile that is on show elsewhere, ringed apart from the selection.
    pub fn current(mut self, key: impl Into<Option<K>>) -> Self {
        self.current = key.into();
        self
    }

    /// Ctrl toggles and Shift extends a range; without it a click selects one.
    pub fn multi_select(mut self) -> Self {
        self.multi = true;
        self
    }

    /// Makes tiles draggable. Called with the moved tiles in display order and
    /// the index they land before in the current order, so [`reorder`] applies it.
    pub fn on_reorder(mut self, f: impl Fn(&[K], usize, &mut Window, &mut App) + 'static) -> Self {
        self.reorder = Some(Rc::new(f));
        self
    }

    /// The menu a right-click opens, built for the selected tiles; a click on
    /// an unselected tile selects it first.
    pub fn on_context_menu(
        mut self,
        f: impl Fn(&[K], &mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.menu = Some(Rc::new(f));
        self
    }

    /// Takes files dropped from the desktop, with the index they were dropped before.
    pub fn on_drop_files(
        mut self,
        types: FileTypes,
        f: impl Fn(Vec<PathBuf>, usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.files = Some((types, Rc::new(f)));
        self
    }
}

/// A grey square for a tile whose picture is not ready.
pub fn tile_placeholder() -> AnyElement {
    div()
        .size_full()
        .rounded(px(theme::metrics().radius))
        .bg(palette().hover)
        .into_any_element()
}

impl<K: Ord + Clone + 'static> RenderOnce for TileGrid<K> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let Self {
            id,
            state,
            size,
            tile,
            label,
            badges,
            current,
            multi,
            reorder,
            menu,
            files,
            scrollbar,
        } = self;
        let pad = theme::metrics().s6;
        let side = theme::metrics().s8;
        let cell_w = size + 2. * pad;
        let cell_h = cell_w
            + if label.is_some() {
                CAPTION + theme::metrics().s4
            } else {
                0.
            };
        let (columns, scroll, built) = {
            let state = state.read(cx);
            (
                state.metrics.columns,
                state.scroll.clone(),
                state.built.clone(),
            )
        };
        let count = state.update(cx, |state, _| {
            state.multi = multi;
            state.reorder = reorder.clone();
            state.metrics.cell_w = cell_w;
            state.metrics.cell_h = cell_h;
            state.keys.len()
        });
        let rows = count.div_ceil(columns);

        let measured = state.clone();
        let ticking = state.clone();
        let release = state.clone();
        let moving = state.clone();
        let sizer = canvas(
            move |bounds, window, cx| {
                let width = f32::from(bounds.size.width) - 2. * side;
                let height = f32::from(bounds.size.height);
                let moved = measured.update(cx, |state, _| {
                    state.metrics.origin = bounds.origin;
                    let m = &mut state.metrics;
                    let columns = ((width / cell_w).floor() as usize).max(1);
                    let changed = (m.width - width).abs() > 0.5
                        || (m.height - height).abs() > 0.5
                        || m.columns != columns;
                    (m.width, m.height, m.columns) = (width, height, columns);
                    changed
                });
                if moved {
                    let state = measured.clone();
                    window.defer(cx, move |_, cx| state.update(cx, |_, cx| cx.notify()));
                }
                if ticking.update(cx, |state, _| state.auto_scroll(Instant::now())) {
                    window.request_animation_frame();
                }
            },
            move |_, (), window, _| {
                let state = moving.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                    state.update(cx, |state, cx| state.track(event, cx));
                });
                let state = release.clone();
                window.on_mouse_event(move |_: &MouseUpEvent, _, window, cx| {
                    let done = state.update(cx, |state, cx| state.release(cx));
                    if let Some((reorder, moved, at)) = done {
                        reorder(&moved, at, window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let rows_state = state.clone();
        let menu_state = state.clone();
        let list = uniform_list((id.clone(), "rows"), rows, move |range, window, cx| {
            let focused = rows_state.read(cx).focus.is_focused(window);
            built.set(0);
            range
                .map(|row| {
                    let first = row * columns;
                    let tiles = (first..(first + columns).min(count)).filter_map(|ix| {
                        let state = rows_state.read(cx);
                        let key = state.keys.get(ix)?.clone();
                        let selected = state.selection.contains(&key);
                        let cursor = state.selection.is_cursor(&key);
                        let dragging = state.drag.as_ref().is_some_and(|d| d.set.contains(&key));
                        let focus = state.focus.clone();
                        built.set(built.get() + 1);
                        let ts = TileState {
                            selected,
                            current: current.as_ref() == Some(&key),
                            focused: cursor && focused,
                            dragging,
                        };
                        let picture = match &tile {
                            Some(tile) => tile(&key, ts),
                            None => tile_placeholder(),
                        };
                        let name = label.as_ref().map(|label| label(&key));
                        let corners: Vec<_> = badges
                            .iter()
                            .filter_map(|(corner, badge)| Some((*corner, badge(&key)?)))
                            .collect();
                        let fill = match (selected, focused) {
                            (true, true) => Some(p.row_selected),
                            (true, false) => Some(p.row_inactive),
                            _ => None,
                        };
                        let select = rows_state.clone();
                        let secondary = rows_state.clone();
                        let cell = div()
                            .id(("tile", ix))
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .w(px(cell_w))
                            .h(px(cell_h))
                            .p(px(pad))
                            .gap(px(theme::metrics().s4))
                            .rounded(px(theme::metrics().radius))
                            .role(Role::ListBoxOption)
                            .aria_selected(selected)
                            .when_some(name.clone(), |cell, name| cell.aria_label(name))
                            .when_some(fill, |cell, fill| cell.bg(fill))
                            .when(!selected, |cell| cell.hover(|style| style.bg(p.hover)))
                            .child(
                                div()
                                    .relative()
                                    .size(px(size))
                                    .flex_none()
                                    .overflow_hidden()
                                    .when(dragging, |picture| picture.opacity(0.4))
                                    .child(picture),
                            )
                            .when(ts.current || !corners.is_empty(), |cell| {
                                cell.child(overlay(size, pad, ts.current, corners))
                            })
                            .when_some(name.filter(|_| label.is_some()), |cell, name| {
                                cell.child(text::small(name).w(px(size)).truncate().text_center())
                            })
                            .when(selected, |cell| {
                                cell.child(
                                    div()
                                        .absolute()
                                        .left(px(pad))
                                        .right(px(pad))
                                        .bottom_0()
                                        .h(px(BAR))
                                        .bg(if focused { p.accent } else { p.faint }),
                                )
                            })
                            .when(ts.focused, |cell| {
                                cell.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(theme::metrics().radius))
                                        .border_1()
                                        .border_color(p.accent),
                                )
                            })
                            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                                cx.stop_propagation();
                                window.focus(&focus, cx);
                                select.update(cx, |state, cx| state.press(ix, event, cx));
                            })
                            .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                secondary.update(cx, |state, cx| {
                                    if let Some(key) = state.keys.get(ix).cloned()
                                        && !state.selection.contains(&key)
                                    {
                                        state.selection.select_only(key);
                                        state.changed(cx);
                                    }
                                });
                            });
                        Some(match &menu {
                            Some(menu) => {
                                let (menu, state) = (menu.clone(), menu_state.clone());
                                context_menu(cell, move |window, cx| {
                                    let keys = state.read(cx).selected();
                                    menu(&keys, window, cx)
                                })
                                .into_any_element()
                            }
                            None => cell.into_any_element(),
                        })
                    });
                    let marker = rows_state.read(cx).drag.as_ref().and_then(|drag| {
                        let (at_row, edge) = marker_cell(drag.at, count, columns);
                        (at_row == row).then(|| {
                            div()
                                .absolute()
                                .left(px(side + edge as f32 * cell_w - BAR))
                                .top(px(pad))
                                .w(px(2. * BAR))
                                .h(px(cell_h - 2. * pad))
                                .rounded_full()
                                .bg(p.accent)
                        })
                    });
                    div()
                        .relative()
                        .flex()
                        .h(px(cell_h))
                        .px(px(side))
                        .children(tiles)
                        .children(marker)
                        .into_any_element()
                })
                .collect::<Vec<AnyElement>>()
        })
        .track_scroll(&scroll)
        .size_full();

        let keys = state.clone();
        let clear = state.clone();
        let dropped = state.clone();
        let (focus, ghost) = {
            let read = state.read(cx);
            let ghost = read.drag.as_ref().map(|drag| {
                let at = drag.pointer - read.metrics.origin;
                div()
                    .absolute()
                    .left(at.x + px(12.))
                    .top(at.y + px(12.))
                    .child(drag.preview.clone())
            });
            (read.focus.clone(), ghost)
        };
        div()
            .id(id)
            .relative()
            .flex_1()
            .min_h_0()
            .role(Role::ListBox)
            .aria_label(Text::TileGrid.get())
            .track_focus(&focus)
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .on_key_down(move |event, _, cx| keys.update(cx, |state, cx| state.key(event, cx)))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                let focus = clear.read(cx).focus.clone();
                window.focus(&focus, cx);
                clear.update(cx, |state, cx| {
                    if !state.selection.is_empty() {
                        state.selection.clear();
                        state.changed(cx);
                    }
                })
            })
            .when_some(files, |grid, (types, f)| {
                grid.on_file_drop(types, move |paths, window, cx| {
                    let at = dropped.read(cx).insertion_at(window.mouse_position());
                    f(paths, at, window, cx);
                })
            })
            .child(scroll::frame(
                "frame",
                scrollbar,
                div().relative().size_full().child(sizer).child(list),
                Some(Handle::new(&scroll)),
                None,
            ))
            .children(ghost)
    }
}

/// Badges and the ring of the current tile, over the picture's square.
fn overlay(
    size: f32,
    pad: f32,
    current: bool,
    badges: Vec<(Corner, AnyElement)>,
) -> impl IntoElement {
    let inset = theme::metrics().s4;
    div()
        .absolute()
        .left(px(pad))
        .top(px(pad))
        .size(px(size))
        .when(current, |layer| {
            layer.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(theme::metrics().radius))
                    .border_2()
                    .border_color(palette().accent),
            )
        })
        .children(badges.into_iter().map(|(corner, badge)| {
            let slot = div().absolute();
            let slot = match corner {
                Corner::TopLeft | Corner::BottomLeft => slot.left(px(inset)),
                _ => slot.right(px(inset)),
            };
            match corner {
                Corner::TopLeft | Corner::TopRight => slot.top(px(inset)),
                _ => slot.bottom(px(inset)),
            }
            .child(badge)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Modifiers, Render, TestAppContext, VisualTestContext};
    use std::cell::RefCell;

    #[test]
    fn keys_move_the_cursor_across_the_grid_and_its_wrap_boundaries() {
        // 10 tiles in rows of 3: [0 1 2] [3 4 5] [6 7 8] [9], a page of two rows.
        for (key, at, expected) in [
            ("right", Some(2), Some(3)),
            ("right", Some(9), Some(9)),
            ("left", Some(3), Some(2)),
            ("left", Some(0), Some(0)),
            ("down", Some(2), Some(5)),
            ("down", Some(7), Some(9)),
            ("down", Some(9), Some(9)),
            ("down", Some(8), Some(9)),
            ("up", Some(4), Some(1)),
            ("up", Some(1), Some(0)),
            ("pagedown", Some(1), Some(7)),
            ("pagedown", Some(5), Some(9)),
            ("pagedown", Some(9), Some(9)),
            ("pageup", Some(7), Some(1)),
            ("pageup", Some(2), Some(0)),
            ("home", Some(8), Some(0)),
            ("end", Some(0), Some(9)),
            ("down", None, Some(0)),
            ("end", None, Some(0)),
            ("x", Some(1), None),
            ("x", None, None),
        ] {
            assert_eq!(target(key, at, 3, 10, 6), expected, "{key} from {at:?}");
        }
        assert_eq!(target("down", Some(0), 3, 0, 6), None, "no tiles");
    }

    #[test]
    fn the_pointer_picks_the_gap_between_tiles() {
        // Cells 10 by 20, four to a row, nine tiles.
        for (x, y, expected) in [
            (2., 5., 0),
            (7., 5., 1),
            (14., 5., 1),
            (16., 25., 6),
            (-30., 5., 0),
            (99., 5., 4),
            (99., 45., 9),
            (5., 500., 9),
            (5., -50., 0),
        ] {
            assert_eq!(insert_at(x, y, (10., 20.), 4, 9), expected, "({x}, {y})");
        }
        for (at, expected) in [
            (0, (0, 0)),
            (3, (0, 3)),
            (4, (1, 0)),
            (8, (2, 0)),
            (9, (2, 1)),
        ] {
            assert_eq!(marker_cell(at, 9, 4), expected, "marker at {at}");
        }
        assert_eq!(marker_cell(8, 8, 4), (1, 4), "the end of a full row");
    }

    #[test]
    fn dragging_near_an_edge_scrolls_towards_it() {
        for (y, expected) in [
            (-10., -TOP_SPEED),
            (0., -TOP_SPEED),
            (EDGE / 2., -TOP_SPEED / 2.),
            (EDGE, 0.),
            (200., 0.),
            (400. - EDGE / 2., TOP_SPEED / 2.),
            (450., TOP_SPEED),
        ] {
            assert_eq!(edge_speed(y, 400.), expected, "y {y}");
        }
        assert_eq!(
            edge_speed(10., 60.),
            -TOP_SPEED / 2.,
            "strips shrink in a short grid"
        );
    }

    #[test]
    fn a_reorder_lands_before_the_tile_it_names() {
        let keys = [0, 1, 2, 3, 4, 5];
        for (moved, at, expected, stays) in [
            (&[1][..], 4, [0, 2, 3, 1, 4, 5], false),
            (&[4][..], 1, [0, 4, 1, 2, 3, 5], false),
            (&[1, 2][..], 6, [0, 3, 4, 5, 1, 2], false),
            (&[3, 5][..], 0, [3, 5, 0, 1, 2, 4], false),
            (&[1, 3][..], 2, [0, 1, 3, 2, 4, 5], false),
            (&[2, 3][..], 2, keys, true),
            (&[2, 3][..], 3, keys, true),
            (&[2, 3][..], 4, keys, true),
            (&[2, 3][..], 5, [0, 1, 4, 2, 3, 5], false),
            (&[0][..], 0, keys, true),
            (&[5][..], 6, keys, true),
        ] {
            let mut moved_keys = keys.to_vec();
            reorder(&mut moved_keys, moved, at);
            assert_eq!(moved_keys, expected, "{moved:?} before {at}");
            let positions: Vec<usize> = moved
                .iter()
                .map(|key| keys.iter().position(|k| k == key).unwrap())
                .collect();
            assert_eq!(no_move(&positions, at), stays, "{moved:?} before {at}");
        }
    }

    type Moved = (Vec<u32>, usize);

    struct Host {
        state: Entity<TileGridState<u32>>,
        reordered: Rc<RefCell<Vec<Moved>>>,
        activated: Rc<RefCell<Vec<u32>>>,
    }

    const SIZE: f32 = 72.;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let reordered = self.reordered.clone();
            let grid = TileGrid::new("tiles", &self.state)
                .tile_size(SIZE)
                .tile(|_, _| tile_placeholder())
                .label(|key| format!("Sheet {key}").into())
                .current(Some(2))
                .multi_select()
                .on_reorder(move |moved, at, _, _| {
                    reordered.borrow_mut().push((moved.to_vec(), at))
                });
            div().size_full().flex().flex_col().child(grid)
        }
    }

    fn cell() -> (f32, f32) {
        let width = SIZE + 2. * theme::metrics().s6;
        (width, width + CAPTION + theme::metrics().s4)
    }

    fn rig(cx: &mut TestAppContext, count: u32) -> (Entity<Host>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let (host, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(TileGridState::new);
            state.update(cx, |state, cx| state.set_keys((0..count).collect(), cx));
            Host {
                state,
                reordered: Rc::default(),
                activated: Rc::default(),
            }
        });
        let state = host.read_with(cx, |host, _| host.state.clone());
        let activated = host.read_with(cx, |host, _| host.activated.clone());
        cx.update(|_, cx| {
            cx.subscribe(&state, move |_, event: &TileEvent<u32>, _| {
                if let TileEvent::Activated(key) = event {
                    activated.borrow_mut().push(*key);
                }
            })
            .detach();
        });
        draw(cx);
        draw(cx);
        (host, cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn centre(columns: usize, ix: usize) -> Point<Pixels> {
        let (w, h) = cell();
        point(
            px(theme::metrics().s8 + w * (ix % columns) as f32 + w / 2.),
            px(h * (ix / columns) as f32 + w / 2.),
        )
    }

    fn picked(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<u32> {
        host.read_with(cx, |host, cx| host.state.read(cx).selected())
    }

    #[gpui_kit::test]
    fn clicks_and_keys_select_by_platform_convention(cx: &mut TestAppContext) {
        let (host, cx) = rig(cx, 40);
        let columns = host.read_with(cx, |host, cx| host.state.read(cx).metrics.columns);
        assert!(columns > 3, "the width was measured: {columns}");
        let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let shift = Modifiers::shift();
        for (ix, modifiers, expected) in [
            (0, Modifiers::default(), vec![0]),
            (2, ctrl, vec![0, 2]),
            (4, shift, vec![2, 3, 4]),
            (2, ctrl, vec![3, 4]),
            (6, Modifiers::default(), vec![6]),
        ] {
            cx.simulate_click(centre(columns, ix), modifiers);
            assert_eq!(picked(&host, cx), expected, "click {ix}");
        }
        for (keys, expected) in [
            ("right", vec![7]),
            ("down", vec![7 + columns as u32]),
            ("shift-right", vec![7 + columns as u32, 8 + columns as u32]),
            ("home", vec![0]),
            ("end", vec![39]),
            ("pageup", vec![39u32.saturating_sub(cx_page(&host, cx))]),
            ("escape", vec![]),
        ] {
            cx.simulate_keystrokes(keys);
            assert_eq!(picked(&host, cx), expected, "{keys}");
        }
        cx.simulate_click(centre(columns, 5), Modifiers::default());
        cx.simulate_keystrokes("enter");
        let activated = host.read_with(cx, |host, _| host.activated.borrow().clone());
        assert_eq!(activated, [5], "Enter activates the cursor tile");
    }

    fn cx_page(host: &Entity<Host>, cx: &mut VisualTestContext) -> u32 {
        host.read_with(cx, |host, cx| host.state.read(cx).page() as u32)
    }

    #[gpui_kit::test]
    fn only_the_rows_in_view_are_built(cx: &mut TestAppContext) {
        let (host, cx) = rig(cx, 10_000);
        let state = host.read_with(cx, |host, _| host.state.clone());
        let built =
            |cx: &mut VisualTestContext| state.read_with(cx, |state, _| state.tiles_built());
        let first = built(cx);
        assert!(first > 0 && first < 300, "{first} tiles of 10,000");
        state.update(cx, |state, cx| state.scroll_by(1.0e6, cx));
        draw(cx);
        draw(cx);
        let offset = state.read_with(cx, |state, _| state.offset());
        assert!(offset > 10_000., "scrolled far: {offset}");
        assert!(
            built(cx) > 0 && built(cx) < 300,
            "still {} tiles",
            built(cx)
        );
    }

    #[gpui_kit::test]
    fn a_drag_reorders_and_escape_or_a_drop_in_place_does_not(cx: &mut TestAppContext) {
        let (host, cx) = rig(cx, 40);
        let columns = host.read_with(cx, |host, cx| host.state.read(cx).metrics.columns);
        let reordered = host.read_with(cx, |host, _| host.reordered.clone());
        let none = Modifiers::default();
        let right_half = |ix: usize| centre(columns, ix) + point(px(cell().0 / 2. - 4.), px(0.));
        let drag = |cx: &mut VisualTestContext, from: usize, to: Point<Pixels>, cancel: bool| {
            let at = centre(columns, from);
            cx.simulate_mouse_move(at, None, none);
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            cx.simulate_mouse_move(at + point(px(20.), px(0.)), Some(MouseButton::Left), none);
            cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
            draw(cx);
            let dragging = host.read_with(cx, |host, cx| host.state.read(cx).is_dragging());
            assert!(dragging, "a drag started");
            if cancel {
                cx.simulate_keystrokes("escape");
            }
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            draw(cx);
        };
        drag(cx, 0, right_half(3), false);
        assert_eq!(*reordered.borrow(), [(vec![0], 4)]);
        drag(cx, 1, right_half(3), true);
        drag(cx, 5, right_half(5), false);
        drag(cx, 5, right_half(4), false);
        assert_eq!(
            reordered.borrow().len(),
            1,
            "cancelled and in-place drops move nothing"
        );
        cx.simulate_click(centre(columns, 1), Modifiers::shift());
        cx.simulate_click(centre(columns, 0), none);
        cx.simulate_click(centre(columns, 2), Modifiers::shift());
        drag(cx, 1, centre(columns, columns + 1), false);
        assert_eq!(reordered.borrow()[1], (vec![0, 1, 2], columns + 1));
    }
}
