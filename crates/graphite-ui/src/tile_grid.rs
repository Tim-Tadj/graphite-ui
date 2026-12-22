//! A virtualised, wrapping grid of tiles keyed by identity: picks like a list
//! (Ctrl toggles, Shift extends), moves its cursor through the 2D grid, and
//! reorders by drag with an insertion marker, edge auto-scroll and Escape to
//! cancel. Its tiles may be cut into headed sections, and run as one row that
//! scrolls sideways. Only the lines in view are built; the caller's `tile`
//! closure draws a placeholder until its picture is ready.
use crate::drop::FileDrop;
use crate::list::DragPreview;
use crate::menu::{Menu, context_menu};
use crate::paths::FileTypes;
use crate::scroll::{self, Handle, ScrollbarExt, ScrollbarStyle};
use crate::selection::Selection;
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::base::{VirtualListScrollHandle, h_virtual_list, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, ElementId, Empty, Entity, EventEmitter,
    FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, RenderOnce, Role,
    SharedString, Size, StatefulInteractiveElement, Styled, Window, canvas, div, point, px, size,
};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const DEFAULT_SIZE: f32 = 96.;
const BAR: f32 = 2.;
/// How far the pointer moves with the button down before a press becomes a drag.
const DRAG_START: f32 = 4.;
/// The band at either end of the grid where a drag scrolls it.
const EDGE: f32 = 40.;
/// Scroll speed at the very edge of the band, in pixels per second.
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

/// A gap between tiles: before the tile at `index` of `section`, or after its
/// last tile when `index` is the section's length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TilePlace {
    pub section: usize,
    pub index: usize,
}

type Move<K> = Rc<dyn Fn(&[K], TilePlace, &mut Window, &mut App)>;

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
    at: TilePlace,
    preview: Entity<DragPreview>,
}

/// Where the grid sits in the window, and the columns that fit it.
#[derive(Clone, Copy, Default)]
struct Metrics {
    origin: Point<Pixels>,
    width: f32,
    height: f32,
    columns: usize,
}

/// How tiles are cut into lines, which follow each other down the grid, or
/// along it in a strip, whose lines hold one tile each.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Cut {
    strip: bool,
    columns: usize,
    cell_w: f32,
    cell_h: f32,
    heading: Option<f32>,
}

impl Cut {
    /// The length of a line of tiles along the scroll.
    fn line(&self) -> f32 {
        if self.strip { self.cell_w } else { self.cell_h }
    }
}

/// A heading when `len` is 0, else that many tiles.
struct Line {
    section: usize,
    /// The position of its first tile among all tiles.
    first: usize,
    /// The position of its first tile in its section.
    index: usize,
    len: usize,
    start: f32,
}

#[derive(Default)]
struct Lines {
    cut: Cut,
    lines: Vec<Line>,
    sizes: Rc<Vec<Size<Pixels>>>,
    end: f32,
}

impl Lines {
    /// `starts` is the position of each section's first tile among all `count`.
    fn new(starts: &[usize], count: usize, cut: Cut) -> Self {
        let columns = cut.columns.max(1);
        let (mut lines, mut sizes, mut end) = (Vec::new(), Vec::new(), 0.);
        for (section, &first) in starts.iter().enumerate() {
            let tiles = starts.get(section + 1).copied().unwrap_or(count) - first;
            let rows = (0..tiles)
                .step_by(columns)
                .map(|index| (index, columns.min(tiles - index), cut.line()));
            for (index, len, extent) in cut.heading.map(|h| (0, 0, h)).into_iter().chain(rows) {
                lines.push(Line {
                    section,
                    first: first + index,
                    index,
                    len,
                    start: end,
                });
                sizes.push(size(px(extent), px(extent)));
                end += extent;
            }
        }
        Self {
            cut,
            lines,
            sizes: Rc::new(sizes),
            end,
        }
    }

    fn of_tile(&self, ix: usize) -> usize {
        self.lines.partition_point(|line| line.first <= ix).max(1) - 1
    }

    /// The gap nearest a point in content coordinates, `x` from the first column.
    fn place_at(&self, x: f32, y: f32) -> TilePlace {
        let along = if self.cut.strip { x } else { y };
        let at = self.lines.partition_point(|line| line.start <= along);
        let Some(line) = self.lines.get(at.max(1) - 1) else {
            return TilePlace::default();
        };
        let x = if self.cut.strip { x - line.start } else { x };
        let col = ((x / self.cut.cell_w).floor().max(0.) as usize).min(self.cut.columns - 1);
        let after = x - (col as f32 * self.cut.cell_w) > self.cut.cell_w / 2.;
        let into = if along >= self.end {
            line.len
        } else {
            (col + usize::from(after)).min(line.len)
        };
        TilePlace {
            section: line.section,
            index: line.index + into,
        }
    }

    /// The line and the column edge a place is marked at; the end of a section
    /// is the right edge of its last tile, or its heading when it has none.
    fn marker(&self, place: TilePlace) -> Option<(usize, usize)> {
        let at = self
            .lines
            .partition_point(|line| (line.section, line.index) <= (place.section, place.index))
            .checked_sub(1)?;
        Some((at, place.index - self.lines[at].index))
    }

    /// Where an arrow, Home, End or page key takes the cursor from tile `at`,
    /// a page being `page` pixels; `None` for any other key. A row's ends wrap
    /// to the neighbouring row; Up and Down stop at the first and last row;
    /// with no cursor a movement key lands on the first tile.
    fn target(&self, key: &str, at: Option<usize>, page: f32) -> Option<usize> {
        let end = self.lines.last()?;
        let last = (end.first + end.len).checked_sub(1)?;
        let Some(at) = at else {
            return matches!(
                key,
                "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
            )
            .then_some(0);
        };
        let here = self.of_tile(at);
        let Line { first, start, .. } = self.lines[here];
        let on = |line: &Line| line.first + (at - first).min(line.len - 1);
        let before = || self.lines[..here].iter().rev().filter(|line| line.len > 0);
        let after = || self.lines[here + 1..].iter().filter(|line| line.len > 0);
        let row = self.cut.line();
        Some(match key {
            "left" => at.saturating_sub(1),
            "right" => (at + 1).min(last),
            "up" => before().next().map_or(0, on),
            "down" => after().next().map_or(at, on),
            "pageup" if start - page <= self.lines[self.of_tile(0)].start - row => 0,
            "pageup" => before()
                .take_while(|line| line.start >= start - page)
                .last()
                .or_else(|| before().next())
                .map_or(0, on),
            "pagedown" if after().next().is_none() => at,
            "pagedown" if start + page >= self.lines[self.of_tile(last)].start + row => last,
            "pagedown" => after()
                .take_while(|line| line.start <= start + page)
                .last()
                .or_else(|| after().next())
                .map_or(at, on),
            "home" => 0,
            "end" => last,
            _ => return None,
        })
    }
}

/// The view Kit's list calls back through: it updates that view while drawing,
/// and a heading that reads the grid's state then would panic.
struct Body;

impl Render for Body {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

pub struct TileGridState<K> {
    keys: Vec<K>,
    /// The position in `keys` of each section's first tile.
    starts: Vec<usize>,
    lines: Rc<Lines>,
    selection: Selection<K>,
    scroll: VirtualListScrollHandle,
    body: Entity<Body>,
    /// The tile to scroll to once the grid is measured.
    reveal: Option<K>,
    focus: FocusHandle,
    metrics: Metrics,
    multi: bool,
    press: Option<Press<K>>,
    drag: Option<Drag<K>>,
    on_move: Option<Move<K>>,
    tick: Option<Instant>,
    built: Rc<Cell<usize>>,
}

impl<K: 'static> EventEmitter<TileEvent<K>> for TileGridState<K> {}

impl<K: Ord + Clone + 'static> TileGridState<K> {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            keys: Vec::new(),
            starts: Vec::new(),
            lines: Rc::default(),
            selection: Selection::default(),
            scroll: VirtualListScrollHandle::new(),
            body: cx.new(|_| Body),
            reveal: None,
            focus: cx.focus_handle(),
            metrics: Metrics {
                columns: 1,
                ..Metrics::default()
            },
            multi: false,
            press: None,
            drag: None,
            on_move: None,
            tick: None,
            built: Rc::default(),
        }
    }

    /// The tiles in display order. Set it when the data changes, not per frame.
    pub fn set_keys(&mut self, keys: Vec<K>, cx: &mut Context<Self>) {
        self.set_sections(vec![keys], cx);
    }

    /// The tiles of each section in display order, for a grid with
    /// [`TileGrid::headings`]; a collapsed section is given no tiles. A key is
    /// one tile of the whole grid, so an item shown in two sections needs its
    /// section in the key, such as `(section, item)`.
    pub fn set_sections(&mut self, sections: Vec<Vec<K>>, cx: &mut Context<Self>) {
        let mut count = 0;
        self.starts = sections
            .iter()
            .map(|keys| {
                count += keys.len();
                count - keys.len()
            })
            .collect();
        let keys: Vec<K> = sections.into_iter().flatten().collect();
        let live: BTreeSet<&K> = keys.iter().collect();
        debug_assert_eq!(live.len(), keys.len(), "a key is one tile of the grid");
        let before = self.selection.len();
        self.selection.retain(|key| live.contains(key));
        let shrunk = self.selection.len() != before;
        self.keys = keys;
        self.lines = Rc::new(Lines::new(&self.starts, self.keys.len(), self.lines.cut));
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

    /// Scrolls the line of `key` into view.
    pub fn scroll_to(&mut self, key: &K, cx: &mut Context<Self>) {
        self.reveal = Some(key.clone());
        cx.notify();
    }

    /// Scrolls by `delta` pixels, positive downwards, or rightwards in a
    /// strip, within the content.
    pub fn scroll_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.scroll_offset(self.offset() + delta);
        cx.notify();
    }

    /// Whether a reorder drag is in progress.
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Ends a drag or a press without moving anything.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let (drag, press) = (self.drag.take(), self.press.take());
        if drag.is_some() || press.is_some() {
            cx.notify();
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TileEvent::SelectionChanged);
        cx.notify();
    }

    fn along(&self, x: f32, y: f32) -> f32 {
        if self.lines.cut.strip { x } else { y }
    }

    fn offset(&self) -> f32 {
        let offset = self.scroll.offset();
        -self.along(f32::from(offset.x), f32::from(offset.y))
    }

    fn viewport(&self) -> f32 {
        self.along(self.metrics.width, self.metrics.height)
    }

    fn scroll_offset(&mut self, to: f32) {
        let to = px(-to.min(self.lines.end - self.viewport()).max(0.));
        self.scroll.set_offset(if self.lines.cut.strip {
            point(to, px(0.))
        } else {
            point(px(0.), to)
        });
    }

    /// Takes the grid's bounds; whether they changed what fits, so that it is
    /// drawn again. Once they hold, a tile waiting to be shown is scrolled to,
    /// with the heading right above it.
    fn measure(&mut self, bounds: Bounds<Pixels>, side: f32) -> bool {
        let (cut, known) = (self.lines.cut, self.metrics);
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let fit = ((width - 2. * side) / cut.cell_w).floor() as usize;
        self.metrics = Metrics {
            origin: bounds.origin,
            width,
            height,
            columns: if cut.strip { 1 } else { fit.max(1) },
        };
        let changed = (known.width - width).abs() > 0.5
            || (known.height - height).abs() > 0.5
            || known.columns != self.metrics.columns;
        if !changed
            && let Some(key) = self.reveal.take()
            && let Some(ix) = self.keys.iter().position(|known| *known == key)
        {
            let lines = self.lines.clone();
            let at = lines.of_tile(ix);
            let heading = at
                .checked_sub(1)
                .filter(|above| lines.lines[*above].len == 0);
            let start = lines.lines[heading.unwrap_or(at)].start;
            let end = lines.lines[at].start + cut.line();
            self.scroll_offset(self.offset().min(start).max(end - self.viewport()));
        }
        changed
    }

    fn place_at(&self, pointer: Point<Pixels>) -> TilePlace {
        let at = pointer - self.metrics.origin;
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        if self.lines.cut.strip {
            self.lines.place_at(x + self.offset(), y)
        } else {
            self.lines
                .place_at(x - theme::metrics().s8, y + self.offset())
        }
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
            if self.on_move.is_none() || dx.hypot(dy) < DRAG_START {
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
                at: TilePlace::default(),
                preview: cx.new(|_| DragPreview(label)),
            });
        }
        let at = self.place_at(event.position);
        if let Some(drag) = &mut self.drag {
            drag.pointer = event.position;
            drag.at = at;
        }
        cx.notify();
    }

    /// The button went up: a click that collapses a multi-selection, or the end
    /// of a drag, whose move is returned to be called outside the update.
    fn release(&mut self, cx: &mut Context<Self>) -> Option<(Move<K>, Vec<K>, TilePlace)> {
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
        let start = self.starts[drag.at.section];
        let end = self.starts.get(drag.at.section + 1);
        let section = start..end.copied().unwrap_or(self.keys.len());
        if positions.iter().all(|at| section.contains(at))
            && no_move(&positions, start + drag.at.index)
        {
            return None;
        }
        Some((self.on_move.clone()?, drag.moved, drag.at))
    }

    /// Scrolls while a drag is held near either end; true while it should keep
    /// scrolling, so the caller asks for another frame.
    fn auto_scroll(&mut self, now: Instant) -> bool {
        let last = self.tick.replace(now);
        let Some(pointer) = self.drag.as_ref().map(|drag| drag.pointer) else {
            self.tick = None;
            return false;
        };
        let at = pointer - self.metrics.origin;
        let speed = edge_speed(
            self.along(f32::from(at.x), f32::from(at.y)),
            self.viewport(),
        );
        if let Some(last) = last.filter(|_| speed != 0.) {
            let dt = now.saturating_duration_since(last).min(LONGEST_STEP);
            self.scroll_offset(self.offset() + speed * dt.as_secs_f32());
            let at = self.place_at(pointer);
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
        let page = self.viewport();
        let scroll_to = if let Some(dest) = self.lines.target(key, cursor, page) {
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
            self.reveal = Some(self.keys[ix].clone());
        }
        self.changed(cx);
        cx.stop_propagation();
    }
}

/// Scroll speed in pixels per second, negative towards the start, for a pointer
/// `at` pixels into a viewport `length` long: zero outside the edge bands,
/// growing to [`TOP_SPEED`] at and beyond the edge.
fn edge_speed(at: f32, length: f32) -> f32 {
    let band = EDGE.min(length / 3.);
    let depth = |into: f32| (into / band).clamp(0., 1.) * TOP_SPEED;
    depth(at - (length - band)) - depth(band - at)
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
type Dropped = Rc<dyn Fn(Vec<PathBuf>, TilePlace, &mut Window, &mut App)>;
type Draw = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

struct Headings {
    extent: f32,
    name: Rc<dyn Fn(usize) -> SharedString>,
    draw: Draw,
}

/// The tiles of a [`TileGridState`], each drawn by the `tile` closure into a
/// square of [`Self::tile_size`] pixels; the closure's element fills the square.
#[derive(IntoElement)]
pub struct TileGrid<K: Ord + Clone + 'static> {
    id: ElementId,
    state: Entity<TileGridState<K>>,
    size: f32,
    tile: Option<Tile<K>>,
    label: Option<Label<K>>,
    caption_lines: usize,
    headings: Option<Headings>,
    strip: bool,
    badges: Vec<(Corner, BadgeFn<K>)>,
    current: Option<K>,
    multi: bool,
    on_move: Option<Move<K>>,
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
            caption_lines: 1,
            headings: None,
            strip: false,
            badges: Vec::new(),
            current: None,
            multi: false,
            on_move: None,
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

    /// How many lines a caption may wrap over before it is cut; one unless set.
    pub fn caption_lines(mut self, lines: usize) -> Self {
        self.caption_lines = lines.max(1);
        self
    }

    /// Draws a heading before each of [`TileGridState::set_sections`], by its
    /// index, `extent` pixels tall, or wide in a [`Self::strip`]; `name` is its
    /// accessible name.
    pub fn headings<E: IntoElement>(
        mut self,
        extent: f32,
        name: impl Fn(usize) -> SharedString + 'static,
        draw: impl Fn(usize, &mut Window, &mut App) -> E + 'static,
    ) -> Self {
        self.headings = Some(Headings {
            extent,
            name: Rc::new(name),
            draw: Rc::new(move |section, window, cx| draw(section, window, cx).into_any_element()),
        });
        self
    }

    /// Lays the tiles in one row that scrolls sideways, each section after its
    /// heading.
    pub fn strip(mut self) -> Self {
        self.strip = true;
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
    pub fn on_reorder(self, f: impl Fn(&[K], usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_move(move |moved, place, window, cx| f(moved, place.index, window, cx))
    }

    /// [`Self::on_reorder`] for a grid with sections, where tiles also move
    /// from one to another; an empty section takes them at index 0.
    pub fn on_move(mut self, f: impl Fn(&[K], TilePlace, &mut Window, &mut App) + 'static) -> Self {
        self.on_move = Some(Rc::new(f));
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
        self,
        types: FileTypes,
        f: impl Fn(Vec<PathBuf>, usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_drop_files_at(types, move |paths, place, window, cx| {
            f(paths, place.index, window, cx)
        })
    }

    /// [`Self::on_drop_files`] for a grid with sections.
    pub fn on_drop_files_at(
        mut self,
        types: FileTypes,
        f: impl Fn(Vec<PathBuf>, TilePlace, &mut Window, &mut App) + 'static,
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
            caption_lines,
            headings,
            strip,
            badges,
            current,
            multi,
            on_move,
            menu,
            files,
            scrollbar,
        } = self;
        let pad = theme::metrics().s6;
        let side = theme::metrics().s8;
        let lead = if strip { 0. } else { side };
        let cell_w = size + 2. * pad;
        let cell_h = cell_w
            + if label.is_some() {
                theme::typography().small_line * caption_lines as f32 + theme::metrics().s4
            } else {
                0.
            };
        let (lines, scroll, body, built) = state.update(cx, |state, _| {
            state.multi = multi;
            state.on_move = on_move;
            let cut = Cut {
                strip,
                columns: if strip { 1 } else { state.metrics.columns },
                cell_w,
                cell_h,
                heading: headings.as_ref().map(|headings| headings.extent),
            };
            if state.lines.cut != cut {
                state.lines = Rc::new(Lines::new(&state.starts, state.keys.len(), cut));
            }
            (
                state.lines.clone(),
                state.scroll.clone(),
                state.body.clone(),
                state.built.clone(),
            )
        });

        let measured = state.clone();
        let ticking = state.clone();
        let release = state.clone();
        let moving = state.clone();
        let sizer = canvas(
            move |bounds, window, cx| {
                let moved = measured.update(cx, |state, _| state.measure(bounds, side));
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
                    if let Some((on_move, moved, at)) = done {
                        on_move(&moved, at, window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let rows_state = state.clone();
        let menu_state = state.clone();
        let sizes = lines.sizes.clone();
        let draw = move |range: Range<usize>, window: &mut Window, cx: &mut App| {
            let (focused, end, marked) = {
                let state = rows_state.read(cx);
                (
                    state.focus.is_focused(window),
                    state.offset() + state.viewport(),
                    state.drag.as_ref().and_then(|drag| lines.marker(drag.at)),
                )
            };
            built.set(0);
            range
                .take_while(|at| lines.lines[*at].start < end)
                .map(|at| {
                    let line = &lines.lines[at];
                    let marker = marked.filter(|(marked, _)| *marked == at).map(|(_, edge)| {
                        let bar = div().absolute().rounded_full().bg(p.accent);
                        if line.len > 0 {
                            bar.left(px(lead + edge as f32 * cell_w - BAR))
                                .top(px(pad))
                                .w(px(2. * BAR))
                                .h(px(cell_h - 2. * pad))
                        } else if strip {
                            bar.right_0().top(px(pad)).bottom(px(pad)).w(px(2. * BAR))
                        } else {
                            bar.bottom_0()
                                .left(px(side))
                                .right(px(side))
                                .h(px(2. * BAR))
                        }
                    });
                    if let Some(headings) = headings.as_ref().filter(|_| line.len == 0) {
                        return div()
                            .id(("heading", line.section))
                            .relative()
                            .size_full()
                            .role(Role::Heading)
                            .aria_label((headings.name)(line.section))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child((headings.draw)(line.section, window, cx))
                            .children(marker)
                            .into_any_element();
                    }
                    let tiles = (line.first..line.first + line.len).filter_map(|ix| {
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
                            .when_some(name, |cell, name| {
                                let caption = text::small(name).w(px(size)).text_center();
                                cell.child(if caption_lines > 1 {
                                    caption.whitespace_normal().line_clamp(caption_lines)
                                } else {
                                    caption.truncate()
                                })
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
                    div()
                        .relative()
                        .flex()
                        .h(px(cell_h))
                        .px(px(lead))
                        .children(tiles)
                        .children(marker)
                        .into_any_element()
                })
                .collect::<Vec<AnyElement>>()
        };
        let rows = (id.clone(), "rows");
        let mut list = if strip {
            h_virtual_list(body, rows, sizes, move |_, range, window, cx| {
                draw(range, window, cx)
            })
            .overflow_y_hidden()
        } else {
            v_virtual_list(body, rows, sizes, move |_, range, window, cx| {
                draw(range, window, cx)
            })
        }
        .track_scroll(&scroll)
        .size_full();
        // Kit locks the wheel to its own axis, so a plain one would not move a strip.
        list.style().restrict_scroll_to_axis = Some(!strip);
        let bar = Some(Handle::new(&scroll));
        let (vertical, horizontal) = if strip { (None, bar) } else { (bar, None) };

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
            .on_key_down(move |event, window, cx| {
                if keys.read(cx).focus.is_focused(window) {
                    keys.update(cx, |state, cx| state.key(event, cx));
                }
            })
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
                    let at = dropped.read(cx).place_at(window.mouse_position());
                    f(paths, at, window, cx);
                })
            })
            .child(scroll::frame(
                "frame",
                scrollbar,
                div().relative().size_full().child(sizer).child(list),
                vertical,
                horizontal,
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
    use crate::{Button, InputState, text_field};
    use gpui_kit::{
        KeyUpEvent, Keystroke, Modifiers, ScrollDelta, ScrollEvent, TestAppContext,
        VisualTestContext,
    };
    use std::cell::RefCell;

    /// Cells 10 by 20 in sections of `tiles`, under headings 10 tall or 30 wide.
    fn lines(tiles: &[usize], columns: usize, strip: bool, headed: bool) -> Lines {
        let starts: Vec<usize> = (0..tiles.len())
            .map(|section| tiles[..section].iter().sum())
            .collect();
        let cut = Cut {
            strip,
            columns,
            cell_w: 10.,
            cell_h: 20.,
            heading: headed.then_some(if strip { 30. } else { 10. }),
        };
        Lines::new(&starts, tiles.iter().sum(), cut)
    }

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
            let plain = lines(&[10], 3, false, false);
            assert_eq!(plain.target(key, at, 40.), expected, "{key} from {at:?}");
        }
        let empty = lines(&[0], 3, false, false);
        assert_eq!(empty.target("down", Some(0), 40.), None, "no tiles");
        // Headed: [0 1 2] [3], none, [4 5], [6 7 8] [9 10].
        for (key, at, expected) in [
            ("right", 3, 4),
            ("left", 4, 3),
            ("down", 0, 3),
            ("down", 3, 4),
            ("down", 5, 7),
            ("up", 8, 5),
            ("up", 4, 3),
            ("pagedown", 4, 6),
            ("pageup", 9, 6),
            ("pageup", 6, 4),
            ("end", 0, 10),
        ] {
            let headed = lines(&[4, 0, 2, 5], 3, false, true);
            let to = headed.target(key, Some(at), 40.);
            assert_eq!(to, Some(expected), "headed: {key} from {at}");
        }
        // In a strip: 0 1, none, 2.
        for (key, at, expected) in [("down", 1, 2), ("up", 2, 1), ("pagedown", 0, 1)] {
            let to = lines(&[2, 0, 1], 1, true, true).target(key, Some(at), 40.);
            assert_eq!(to, Some(expected), "strip: {key} from {at}");
        }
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
            let place = lines(&[9], 4, false, false).place_at(x, y);
            assert_eq!((place.section, place.index), (0, expected), "({x}, {y})");
        }
        // Headed grid: a heading at 0, 50, 60 and 90. Strip: at 0, 50 and 80.
        for (strip, x, y, expected, marker) in [
            (false, 25., 5., (0, 0), (1, 0)),
            (false, 25., 35., (0, 4), (2, 1)),
            (false, 25., 55., (1, 0), (3, 0)),
            (false, 6., 75., (2, 1), (5, 1)),
            (false, 5., 900., (3, 5), (8, 2)),
            (true, 34., 99., (0, 0), (1, 0)),
            (true, 47., 5., (0, 2), (2, 1)),
            (true, 60., 5., (1, 0), (3, 0)),
            (true, 900., 5., (2, 1), (5, 1)),
        ] {
            let lines = if strip {
                lines(&[2, 0, 1], 1, true, true)
            } else {
                lines(&[4, 0, 2, 5], 3, false, true)
            };
            let place = lines.place_at(x, y);
            assert_eq!((place.section, place.index), expected, "({x}, {y})");
            assert_eq!(lines.marker(place), Some(marker), "({x}, {y})");
        }
        let marker =
            |count, index| lines(&[count], 4, false, false).marker(TilePlace { section: 0, index });
        for (at, expected) in [
            (0, (0, 0)),
            (3, (0, 3)),
            (4, (1, 0)),
            (8, (2, 0)),
            (9, (2, 1)),
        ] {
            assert_eq!(marker(9, at), Some(expected), "marker at {at}");
        }
        assert_eq!(marker(8, 8), Some((1, 4)), "the end of a full row");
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
            "bands shrink in a short grid"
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
        (
            width,
            width + theme::typography().small_line + theme::metrics().s4,
        )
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
        let state = host.read_with(cx, |host, _| host.state.clone());
        for count in [5, 40] {
            state.update(cx, |state, cx| state.set_keys((0..count).collect(), cx));
            assert!(picked(&host, cx).is_empty(), "5 was removed: {count} tiles");
        }
    }

    fn cx_page(host: &Entity<Host>, cx: &mut VisualTestContext) -> u32 {
        host.read_with(cx, |host, cx| {
            let state = host.state.read(cx);
            (state.viewport() / cell().1) as u32 * state.metrics.columns as u32
        })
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
        let state = host.read_with(cx, |host, _| host.state.clone());
        let release = |_: &mut VisualTestContext| {};
        let escape = |cx: &mut VisualTestContext| cx.simulate_keystrokes("escape");
        let new_keys = |cx: &mut VisualTestContext| {
            state.update(cx, |state, cx| state.set_keys((0..40).collect(), cx));
        };
        type End<'a> = &'a dyn Fn(&mut VisualTestContext);
        let drag = |cx: &mut VisualTestContext, from: usize, to: Point<Pixels>, end: End| {
            let at = centre(columns, from);
            cx.simulate_mouse_move(at, None, none);
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            cx.simulate_mouse_move(at + point(px(20.), px(0.)), Some(MouseButton::Left), none);
            cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
            draw(cx);
            let dragging = host.read_with(cx, |host, cx| host.state.read(cx).is_dragging());
            assert!(dragging, "a drag started");
            end(cx);
            cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            draw(cx);
        };
        drag(cx, 0, right_half(3), &release);
        assert_eq!(*reordered.borrow(), [(vec![0], 4)]);
        drag(cx, 1, right_half(3), &escape);
        drag(cx, 1, right_half(3), &new_keys);
        drag(cx, 5, right_half(5), &release);
        drag(cx, 5, right_half(4), &release);
        assert_eq!(
            reordered.borrow().len(),
            1,
            "cancelled and in-place drops move nothing"
        );
        cx.simulate_click(centre(columns, 1), Modifiers::shift());
        cx.simulate_click(centre(columns, 0), none);
        cx.simulate_click(centre(columns, 2), Modifiers::shift());
        drag(cx, 1, centre(columns, columns + 1), &release);
        assert_eq!(reordered.borrow()[1], (vec![0, 1, 2], columns + 1));
    }

    type Move = (Vec<(usize, usize)>, TilePlace);

    struct Sectioned {
        state: Entity<TileGridState<(usize, usize)>>,
        strip: bool,
        headings: Rc<Cell<usize>>,
        moves: Rc<RefCell<Vec<Move>>>,
        field: Entity<InputState>,
        renames: Rc<Cell<usize>>,
    }

    const HEADING: f32 = 100.;

    impl Render for Sectioned {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (state, built) = (self.state.clone(), self.headings.clone());
            built.set(0);
            let (moves, field) = (self.moves.clone(), self.field.clone());
            let renames = self.renames.clone();
            let grid = TileGrid::new("tiles", &self.state)
                .tile_size(SIZE)
                .multi_select()
                .label(|(_, item)| format!("Symbol {item}").into())
                .caption_lines(2)
                .headings(
                    HEADING,
                    |section| format!("Set {section}").into(),
                    move |section, _, cx| {
                        built.set(built.get() + 1);
                        let count = state.read(cx).keys().len();
                        let renames = renames.clone();
                        div().child(format!("Set {section} of {count}")).when(
                            section == 0,
                            |heading| {
                                heading.child(text_field(&field)).child(
                                    Button::new("rename", "Rename")
                                        .on_click(move |_, _, _| renames.set(renames.get() + 1)),
                                )
                            },
                        )
                    },
                )
                .on_move(move |moved, place, _, _| moves.borrow_mut().push((moved.to_vec(), place)))
                .when(self.strip, TileGrid::strip);
            div().size_full().flex().flex_col().child(grid)
        }
    }

    /// Fifty sections of two tiles; the second and those `closed` accepts are empty.
    fn sections(closed: impl Fn(usize) -> bool) -> Vec<Vec<(usize, usize)>> {
        let tiles = |section| {
            if section == 1 || closed(section) {
                0
            } else {
                2
            }
        };
        (0..50)
            .map(|section| (0..tiles(section)).map(|item| (section, item)).collect())
            .collect()
    }

    fn sectioned(
        cx: &mut TestAppContext,
        strip: bool,
    ) -> (Entity<Sectioned>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let (host, cx) = cx.add_window_view(|window, cx| {
            let state = cx.new(TileGridState::new);
            state.update(cx, |state, cx| state.set_sections(sections(|_| false), cx));
            Sectioned {
                state,
                strip,
                headings: Rc::default(),
                moves: Rc::default(),
                field: cx.new(|cx| InputState::new(window, cx)),
                renames: Rc::default(),
            }
        });
        draw(cx);
        draw(cx);
        (host, cx)
    }

    #[gpui_kit::test]
    fn sections_share_one_scroll_selection_and_drag(cx: &mut TestAppContext) {
        for strip in [false, true] {
            let (host, cx) = sectioned(cx, strip);
            let (state, headings, moves) = host.read_with(cx, |host, _| {
                (
                    host.state.clone(),
                    host.headings.clone(),
                    host.moves.clone(),
                )
            });
            let offset =
                |cx: &mut VisualTestContext| state.read_with(cx, |state, _| state.offset());
            assert!(
                (2..40).contains(&headings.get()),
                "{} headings",
                headings.get()
            );

            let (w, h) = (cell().0, cell().1 + theme::typography().small_line);
            // From the second tile to the far end of the empty section's heading.
            let (from, to) = if strip {
                let (x, y) = (HEADING + 1.5 * w, w / 2.);
                ((x, y), (2. * (HEADING + w) - 8., y))
            } else {
                let x = theme::metrics().s8 + 1.5 * w;
                ((x, HEADING + w / 2.), (x, 2. * HEADING + h - 8.))
            };
            let [from, to] = [from, to].map(|(x, y)| point(px(x), px(y)));
            let none = Modifiers::default();
            cx.simulate_mouse_move(from, None, none);
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
            draw(cx);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            draw(cx);
            let place = TilePlace {
                section: 1,
                index: 0,
            };
            assert_eq!(*moves.borrow(), [(vec![(0, 1)], place)], "strip: {strip}");

            let far = if strip {
                point(px(1.0e4), from.y)
            } else {
                point(from.x, px(1.0e4))
            };
            cx.simulate_mouse_down(from, MouseButton::Left, none);
            cx.simulate_mouse_move(far, Some(MouseButton::Left), none);
            let step = state.update(cx, |state, _| {
                let now = Instant::now();
                state.auto_scroll(now);
                let before = state.offset();
                state.auto_scroll(now + LONGEST_STEP);
                state.offset() - before
            });
            let expected = TOP_SPEED * LONGEST_STEP.as_secs_f32();
            assert!(
                (step - expected).abs() < 0.1,
                "scrolled {step}, strip: {strip}"
            );
            cx.simulate_keystrokes("escape");
            cx.simulate_mouse_up(far, MouseButton::Left, none);

            for (keys, expected) in [("right", (2, 0)), ("end", (49, 1))] {
                cx.simulate_keystrokes(keys);
                draw(cx);
                let selected = state.read_with(cx, |state, _| state.selected());
                assert_eq!(selected, [expected], "{keys}, strip: {strip}");
            }
            assert!(offset(cx) > 1000., "the last tile is shown");
            cx.simulate_keystrokes("home");
            draw(cx);
            assert_eq!(offset(cx), 0., "the first tile shows its heading");

            cx.simulate_event(ScrollEvent {
                position: from,
                delta: ScrollDelta::Pixels(point(px(0.), px(-60.))),
                ..Default::default()
            });
            draw(cx);
            assert_eq!(offset(cx), 60., "a plain wheel scrolls, strip: {strip}");

            state.update(cx, |state, cx| {
                state.scroll_to(&(40, 1), cx);
                state.set_sections(sections(|section| section < 30), cx);
            });
            draw(cx);
            draw(cx);
            let (at, shown) = state.read_with(cx, |state, _| {
                let ix = state.keys.iter().position(|key| *key == (40, 1)).unwrap();
                let start = state.lines.lines[state.lines.of_tile(ix)].start;
                (start, state.offset()..state.offset() + state.viewport())
            });
            assert!(shown.contains(&at), "{at} in {shown:?}, strip: {strip}");
        }
    }

    #[gpui_kit::test]
    fn a_heading_keeps_its_own_clicks_and_keys(cx: &mut TestAppContext) {
        let (host, cx) = sectioned(cx, false);
        let (state, field, renames) = host.read_with(cx, |host, _| {
            (host.state.clone(), host.field.clone(), host.renames.clone())
        });
        state.update(cx, |state, cx| state.set_selection([(0, 1)].into(), cx));
        let events = Rc::new(Cell::new(0));
        let seen = events.clone();
        cx.update(|_, cx| {
            cx.subscribe(&state, move |_, _: &TileEvent<_>, _| {
                seen.set(seen.get() + 1)
            })
            .detach();
        });

        cx.simulate_click(point(px(5.), px(5.)), Modifiers::default());
        assert_eq!(events.get(), 0, "a click on a heading");

        cx.update(|window, cx| field.update(cx, |field, cx| field.focus(window, cx)));
        cx.simulate_keystrokes("a b space left x");
        let typed = field.read_with(cx, |field, _| field.value().to_string());
        assert_eq!((typed.as_str(), events.get()), ("abx ", 0));

        cx.update(|window, cx| window.focus_next(cx));
        cx.simulate_keystrokes("enter");
        let keystroke = Keystroke::parse("enter").unwrap();
        cx.simulate_event(KeyUpEvent { keystroke });
        assert_eq!((renames.get(), events.get()), (1, 0), "Enter on a button");
    }
}
