//! A virtualised, wrapping grid of tiles keyed by identity: picks like a list
//! (Ctrl toggles, Shift extends), moves its cursor through the 2D grid, and
//! reorders by drag with an insertion marker, edge auto-scroll and Escape to
//! cancel. Its tiles may be cut into headed sections, and run as one row that
//! scrolls sideways. Only the lines in view are built; the caller's `tile`
//! closure draws a placeholder until its picture is ready.
mod drag;

use crate::drop::FileDrop;
use crate::menu::{Menu, context_menu};
use crate::paths::FileTypes;
use crate::scroll::{self, Handle, ScrollbarExt, ScrollbarStyle};
use crate::selection::Selection;
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
pub(crate) use drag::announced;
use drag::{Caption, RunOf, Runs, TilePreview};
pub use drag::{TileBacking, TileDrag, TileDrop, TileSide};
use gpui_kit::base::{TestSupportExt, VirtualListScrollHandle, h_virtual_list, v_virtual_list};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext, Bounds, Context, Div, ElementId, Empty, Entity,
    EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    Render, RenderOnce, Role, SharedString, Size, Stateful, StatefulInteractiveElement, Styled,
    Window, canvas, div, point, px, size,
};
use std::cell::{Cell, OnceCell};
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const DEFAULT_SIZE: f32 = 96.;
const BAR: f32 = 2.;
/// How far the pointer moves with the button down before a press becomes a box.
const DRAG_START: f32 = 4.;
/// The band at either end of the grid where a drag scrolls it.
const EDGE: f32 = 40.;
/// Scroll speed at the very edge of the band, in pixels per second.
const TOP_SPEED: f32 = 900.;
/// Longest step one frame may scroll, so a stalled frame does not leap.
pub(crate) const LONGEST_STEP: Duration = Duration::from_millis(50);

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

type DropFn<K> = Rc<dyn Fn(&[K], TileDrop, &mut Window, &mut App)>;

/// What a click on a selected tile does once the button is released without a
/// drag, so that a drag still takes the whole selection.
#[derive(Clone, Copy)]
enum Click {
    Done,
    Collapse,
    Toggle,
}

struct Press<K> {
    key: K,
    click: Click,
}

struct Drag<K> {
    moved: Rc<[K]>,
    set: BTreeSet<K>,
    /// Where the moved tiles are, ascending.
    positions: Vec<usize>,
    /// The run every moved tile is of.
    run: Option<usize>,
    pointer: Point<Pixels>,
    copy: bool,
    at: Option<TileDrop>,
    /// The window whose drag this is; none while a drag that something inside
    /// the tile started carries the tiles along.
    window: Option<AnyWindowHandle>,
}

/// A box pulled over the tiles, in content coordinates.
struct Marquee<K> {
    from: Point<f32>,
    /// Unset until the pointer has moved far enough.
    to: Option<Point<f32>>,
    added: BTreeSet<K>,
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
    /// Around a tile's picture and caption, within its cell.
    pad: f32,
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
    fn place_at(&self, x: f32, y: f32) -> TileDrop {
        let along = if self.cut.strip { x } else { y };
        let at = self.lines.partition_point(|line| line.start <= along);
        let Some(line) = self.lines.get(at.max(1) - 1) else {
            return TileDrop::default();
        };
        let x = if self.cut.strip { x - line.start } else { x };
        let col = ((x / self.cut.cell_w).floor().max(0.) as usize).min(self.cut.columns - 1);
        let after = x - (col as f32 * self.cut.cell_w) > self.cut.cell_w / 2.;
        let into = if along >= self.end {
            line.len
        } else {
            (col + usize::from(after)).min(line.len)
        };
        TileDrop {
            place: TilePlace {
                section: line.section,
                index: line.index + into,
            },
            side: if into > col.min(line.len.saturating_sub(1)) {
                TileSide::Previous
            } else {
                TileSide::Next
            },
            copy: false,
        }
    }

    /// The line and the column edge a place is marked at: the edge of the tile
    /// on its side, or the heading of a section without tiles.
    fn marker(&self, TileDrop { place, side, .. }: TileDrop) -> Option<(usize, usize)> {
        let back = usize::from(side == TileSide::Previous && place.index > 0);
        let tile = (place.section, place.index - back);
        let at = self
            .lines
            .partition_point(|line| (line.section, line.index) <= tile)
            .checked_sub(1)
            .filter(|at| self.lines[*at].section == place.section)?;
        Some((at, place.index - self.lines[at].index))
    }

    /// The tiles whose picture or caption `area` touches.
    fn touched(&self, area: Bounds<f32>) -> Vec<usize> {
        let Cut {
            strip,
            cell_w,
            cell_h,
            pad,
            ..
        } = self.cut;
        let end = area.bottom_right();
        let (from, to) = if strip {
            (area.origin.x, end.x)
        } else {
            (area.origin.y, end.y)
        };
        let first = self.lines.partition_point(|line| line.start <= from);
        let touches = |line: &Line, column: usize| {
            let (x, y) = if strip {
                (line.start, 0.)
            } else {
                (column as f32 * cell_w, line.start)
            };
            let face = size(cell_w - 2. * pad, cell_h - 2. * pad);
            Bounds::new(point(x + pad, y + pad), face).intersects(&area)
        };
        let shown = self.lines[first.max(1) - 1..]
            .iter()
            .take_while(|line| line.start < to);
        shown
            .flat_map(|line| (0..line.len).map(move |column| (line, column)))
            .filter(|(line, column)| touches(line, *column))
            .map(|(line, column)| line.first + column)
            .collect()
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
    keeps: bool,
    press: Option<Press<K>>,
    drag: Option<Drag<K>>,
    marquee: Option<Marquee<K>>,
    marker: Option<TileDrop>,
    on_drop: Option<DropFn<K>>,
    /// Whether [`TileGrid::on_drop`] takes the drop, not an older callback.
    copies: bool,
    boxes: bool,
    run: Option<RunOf<K>>,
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
            keeps: false,
            press: None,
            drag: None,
            marquee: None,
            marker: None,
            on_drop: None,
            copies: false,
            boxes: false,
            run: None,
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
        self.marker = self.marker.filter(|at| self.has(at.place));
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

    /// Puts the keyboard cursor on a tile without changing what is selected;
    /// [`Self::set_selection`] leaves it on the smallest key.
    pub fn move_cursor(&mut self, key: K, cx: &mut Context<Self>) {
        self.selection.move_cursor(key);
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// How many tiles fit side by side as last drawn; 1 in a strip.
    pub fn columns(&self) -> usize {
        self.metrics.columns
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

    /// Where a release would land the dragged tiles; none when it would change
    /// nothing. Observe the state to follow it.
    pub fn drop_target(&self) -> Option<TileDrop> {
        let drag = self.drag.as_ref()?;
        drag.at.filter(|at| at.copy || !self.stays(drag, *at))
    }

    /// The place under a pointer in window coordinates, such as that of a drag
    /// from outside the grid.
    pub fn place_at(&self, pointer: Point<Pixels>) -> TileDrop {
        let at = self.content(pointer);
        self.lines.place_at(at.x, at.y)
    }

    /// The position in `keys` of the tile that a drop joins, so that an app can
    /// tell which run it lands in; none in an empty section.
    pub fn tile_beside(&self, TileDrop { place, side, .. }: TileDrop) -> Option<usize> {
        let section = self.section(place.section);
        let at = section.start + place.index;
        let at = match side {
            TileSide::Previous => at.checked_sub(1)?,
            TileSide::Next => at,
        };
        section.contains(&at).then_some(at)
    }

    /// Marks where a drag from outside the grid would land. Clear it when the
    /// drag leaves the grid or the window, and when it drops.
    pub fn set_marker(&mut self, marker: Option<TileDrop>, cx: &mut Context<Self>) {
        let marker = marker.filter(|at| self.has(at.place));
        if self.marker != marker {
            self.marker = marker;
            cx.notify();
        }
    }

    /// Ends a drag, a box or a press without moving anything.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.is_held() {
            let window = self.drag.take().and_then(|drag| drag.window);
            if let Some(window) = window {
                cx.defer(move |cx| {
                    let stop = window.update(cx, |_, window, cx| cx.stop_active_drag(window));
                    stop.ok();
                });
            }
            (self.press, self.marquee) = (None, None);
            cx.notify();
        }
    }

    fn is_held(&self) -> bool {
        self.drag.is_some() || self.press.is_some() || self.marquee.is_some()
    }

    fn section(&self, section: usize) -> Range<usize> {
        let at = |section: usize| self.starts.get(section).copied();
        at(section).unwrap_or(self.keys.len())..at(section + 1).unwrap_or(self.keys.len())
    }

    fn has(&self, place: TilePlace) -> bool {
        place.section < self.starts.len() && place.index <= self.section(place.section).len()
    }

    /// Whether a move would leave the order and the runs as they are.
    fn stays(&self, drag: &Drag<K>, at: TileDrop) -> bool {
        let section = self.section(at.place.section);
        let run = || Some((self.run.as_ref()?)(&self.keys[self.tile_beside(at)?]));
        let ends = [drag.positions.first(), drag.positions.last()];
        ends.into_iter().flatten().all(|at| section.contains(at))
            && no_move(&drag.positions, section.start + at.place.index)
            && run().is_none_or(|run| drag.run == Some(run))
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

    /// A pointer in content coordinates, `x` from the first column.
    fn content(&self, pointer: Point<Pixels>) -> Point<f32> {
        let at = (pointer - self.metrics.origin).map(f32::from);
        if self.lines.cut.strip {
            point(at.x + self.offset(), at.y)
        } else {
            point(at.x - theme::metrics().s8, at.y + self.offset())
        }
    }

    fn press(&mut self, ix: usize, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(key) = self.keys.get(ix).cloned() else {
            return;
        };
        let modifiers = event.modifiers;
        let (shift, secondary) = (modifiers.shift, modifiers.secondary(cx));
        let plain = !shift && !secondary;
        let single = plain || !self.multi;
        let click = match self.selection.contains(&key) {
            true if single && self.selection.len() > 1 => Click::Collapse,
            true if single => Click::Done,
            true if secondary && !shift => Click::Toggle,
            _ => {
                let (shift, secondary) = (shift && self.multi, secondary && self.multi);
                self.selection
                    .select(key.clone(), shift, secondary, &self.keys);
                self.changed(cx);
                Click::Done
            }
        };
        self.press = Some(Press {
            key: key.clone(),
            click,
        });
        if event.click_count == 2 && plain {
            cx.emit(TileEvent::Activated(key));
        }
    }

    /// A press on no tile clears the selection, unless it is kept or a box adds to it.
    fn press_empty(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let adds = event.modifiers.shift || event.modifiers.secondary(cx);
        if !(self.selection.is_empty() || self.keeps || self.boxes && adds) {
            self.selection.clear();
            self.changed(cx);
        }
        if self.boxes {
            self.marquee = Some(Marquee {
                from: self.content(event.position),
                to: None,
                added: BTreeSet::new(),
            });
        }
    }

    /// Starts a drag of the pressed tile, with the selection it belongs to.
    fn begin(
        &mut self,
        pointer: Point<Pixels>,
        copy: bool,
        window: Option<AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) -> Option<Rc<[K]>> {
        let press = self.press.take()?;
        let block = self.selection.contains(&press.key);
        let positions: Vec<usize> = (0..self.keys.len())
            .filter(|ix| {
                let key = &self.keys[*ix];
                *key == press.key || block && self.selection.contains(key)
            })
            .collect();
        let moved: Rc<[K]> = positions.iter().map(|ix| self.keys[*ix].clone()).collect();
        let run = self.run.as_ref().and_then(|run| {
            let first = run(moved.first()?);
            moved.iter().all(|key| run(key) == first).then_some(first)
        });
        self.drag = Some(Drag {
            set: moved.iter().cloned().collect(),
            moved: moved.clone(),
            positions,
            run,
            pointer,
            copy,
            at: None,
            window,
        });
        self.aim(pointer, copy);
        cx.notify();
        Some(moved)
    }

    /// Moves the pressed tile along with a drag that its content or badge started.
    fn join(&mut self, pointer: Point<Pixels>, copy: bool, cx: &mut Context<Self>) {
        if self.press.is_some() && self.on_drop.is_some() && cx.has_active_drag() {
            self.begin(pointer, copy, None, cx);
        }
    }

    /// Points the drag at the gap under `pointer`; whether its target changed.
    fn aim(&mut self, pointer: Point<Pixels>, copy: bool) -> bool {
        let before = self.drop_target();
        let known = self.metrics;
        let grid = Bounds::new(known.origin, size(px(known.width), px(known.height)));
        let at = (!self.copies || grid.contains(&pointer)).then(|| TileDrop {
            copy: copy && self.copies,
            ..self.place_at(pointer)
        });
        if let Some(drag) = &mut self.drag {
            (drag.pointer, drag.copy, drag.at) = (pointer, copy, at);
        }
        self.drop_target() != before
    }

    fn track(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.is_held() {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            return self.cancel(cx);
        }
        let copy = event.modifiers.secondary(cx);
        self.join(event.position, copy, cx);
        if self.marquee.is_some() {
            self.stretch(event.position, cx);
        } else if self.aim(event.position, copy) {
            cx.notify();
        }
    }

    /// Ctrl went down or up, maybe while the pointer rests.
    fn modify(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        if let Some(pointer) = self.drag.as_ref().map(|drag| drag.pointer)
            && self.aim(pointer, modifiers.secondary(cx))
        {
            cx.notify();
        }
    }

    /// Whether a scroll left the box behind the pointer.
    fn trails(&self, pointer: Point<Pixels>) -> bool {
        let to = Some(self.content(pointer));
        self.marquee.as_ref().is_some_and(|area| area.to != to)
    }

    /// Pulls the box to `pointer` and selects the tiles it touches.
    fn stretch(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let to = self.content(pointer);
        let Some(marquee) = &mut self.marquee else {
            return;
        };
        let from = marquee.from;
        if marquee.to.is_none() && (to.x - from.x).hypot(to.y - from.y) < DRAG_START {
            return;
        }
        marquee.to = Some(to);
        let touched = self
            .lines
            .touched(Bounds::from_corners(from.min(&to), from.max(&to)));
        let mut touched: BTreeSet<K> = touched.iter().map(|ix| self.keys[*ix].clone()).collect();
        let left: Vec<K> = marquee.added.difference(&touched).cloned().collect();
        touched.retain(|key| !self.selection.contains(key));
        for key in &left {
            marquee.added.remove(key);
        }
        marquee.added.extend(touched.iter().cloned());
        if !left.is_empty() || !touched.is_empty() {
            self.selection.remove(&left);
            self.selection.add(touched);
            cx.emit(TileEvent::SelectionChanged);
        }
        cx.notify();
    }

    /// The box being pulled, from the grid's corner.
    fn marquee(&self) -> Option<Bounds<Pixels>> {
        let marquee = self.marquee.as_ref()?;
        let (from, to) = (marquee.from, marquee.to?);
        let shift = self.content(self.metrics.origin);
        let local = |at: Point<f32>| point(px(at.x - shift.x), px(at.y - shift.y));
        Some(Bounds::from_corners(
            local(from.min(&to)),
            local(from.max(&to)),
        ))
    }

    /// The button went up: the end of a click, a box or a drag, whose drop is
    /// returned to be called outside the update.
    fn release(
        &mut self,
        event: &MouseUpEvent,
        cx: &mut Context<Self>,
    ) -> Option<(DropFn<K>, Rc<[K]>, TileDrop)> {
        let copy = event.modifiers.secondary(cx);
        self.join(event.position, copy, cx);
        self.stretch(event.position, cx);
        self.aim(event.position, copy);
        let target = self.drop_target();
        let (press, drag) = (self.press.take(), self.drag.take());
        if self.marquee.take().is_some() || drag.is_some() {
            cx.notify();
        }
        if let Some(Press { key, click }) = press {
            match click {
                Click::Done => return None,
                Click::Collapse => self.selection.select_only(key),
                Click::Toggle => self.selection.select(key, false, true, &self.keys),
            }
            self.changed(cx);
        }
        Some((self.on_drop.clone()?, drag?.moved, target?))
    }

    /// Keeps a held drag aimed at what the pointer is over after any scroll, and
    /// scrolls while it is near either end; true while it should keep
    /// scrolling, so the caller asks for another frame.
    fn auto_scroll(&mut self, now: Instant) -> bool {
        let last = self.tick.replace(now);
        let held = self.drag.as_ref().filter(|drag| drag.at.is_some());
        let Some((pointer, copy)) = held.map(|drag| (drag.pointer, drag.copy)) else {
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
        }
        self.aim(pointer, copy);
        speed != 0.
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        let (shift, secondary) = (modifiers.shift, modifiers.secondary(cx));
        if key == "escape" && self.is_held() {
            self.cancel(cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.keeps {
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
pub(crate) fn edge_speed(at: f32, length: f32) -> f32 {
    let band = EDGE.min(length / 3.);
    let depth = |into: f32| (into / band).clamp(0., 1.) * TOP_SPEED;
    depth(at - (length - band)) - depth(band - at)
}

/// Whether dropping the tiles at `positions` (ascending) before index `at`
/// leaves the order as it was: one run of neighbours dropped on or beside itself.
pub(crate) fn no_move(positions: &[usize], at: usize) -> bool {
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
/// square of [`Self::tile_size`] pixels, or a box [`Self::tile_height`] tall;
/// the closure's element fills it.
#[derive(IntoElement)]
pub struct TileGrid<K: Ord + Clone + 'static> {
    id: ElementId,
    state: Entity<TileGridState<K>>,
    size: f32,
    height: Option<f32>,
    tile: Option<Tile<K>>,
    label: Option<Label<K>>,
    name: Option<Label<K>>,
    caption_lines: usize,
    headings: Option<Headings>,
    strip: bool,
    badges: Vec<(Corner, BadgeFn<K>)>,
    current: Option<K>,
    multi: bool,
    keeps: bool,
    on_drop: Option<DropFn<K>>,
    copies: bool,
    drop_caption: Option<Caption<K>>,
    boxes: bool,
    runs: Option<Runs<K>>,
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
            height: None,
            tile: None,
            label: None,
            name: None,
            caption_lines: 1,
            headings: None,
            strip: false,
            badges: Vec::new(),
            current: None,
            multi: false,
            keeps: false,
            on_drop: None,
            copies: false,
            drop_caption: None,
            boxes: false,
            runs: None,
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

    /// The height of each tile where it is not a square, [`Self::tile_size`]
    /// being its width.
    pub fn tile_height(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    /// Draws a tile. Return a placeholder while its picture loads; the grid
    /// calls this only for tiles in view.
    pub fn tile(mut self, tile: impl Fn(&K, TileState) -> AnyElement + 'static) -> Self {
        self.tile = Some(Rc::new(tile));
        self
    }

    /// The caption under each tile and, without [`Self::name`], its accessible name.
    pub fn label(mut self, label: impl Fn(&K) -> SharedString + 'static) -> Self {
        self.label = Some(Rc::new(label));
        self
    }

    /// Each tile's accessible name, where its caption does not say enough or
    /// it has none.
    pub fn name(mut self, name: impl Fn(&K) -> SharedString + 'static) -> Self {
        self.name = Some(Rc::new(name));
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

    /// Keeps the selection on a press beside the tiles and on Escape, which
    /// clear it otherwise. A [`Self::box_select`] box then always adds to it.
    pub fn keep_selection(mut self) -> Self {
        self.keeps = true;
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
        self.on_drop = Some(Rc::new(move |moved, at, window, cx| {
            f(moved, at.place, window, cx)
        }));
        self.copies = false;
        self
    }

    /// [`Self::on_move`] with the side of the gap and whether Ctrl asks for a
    /// copy. A release outside the grid drops nothing here, so that another
    /// element can take the [`TileDrag`].
    pub fn on_drop(mut self, f: impl Fn(&[K], TileDrop, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Rc::new(f));
        self.copies = true;
        self
    }

    /// A line under the dragged pictures that says what a release would do;
    /// there is no [`TileDrop`] when it would change nothing here.
    pub fn drop_caption(
        mut self,
        f: impl Fn(&[K], Option<TileDrop>, &App) -> SharedString + 'static,
    ) -> Self {
        self.drop_caption = Some(Rc::new(f));
        self
    }

    /// With [`Self::multi_select`], a drag from beside the tiles pulls a box
    /// that selects what it touches; Ctrl or Shift adds to the selection.
    pub fn box_select(mut self) -> Self {
        self.boxes = true;
        self
    }

    /// Lays a box behind each run of neighbouring tiles that `run` gives the
    /// same number, in the style `backing` names for it.
    pub fn runs(
        mut self,
        run: impl Fn(&K) -> usize + 'static,
        backing: impl Fn(usize) -> Option<TileBacking> + 'static,
    ) -> Self {
        self.runs = Some(Runs {
            of: Rc::new(run),
            backing: Rc::new(backing),
        });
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
            size: width,
            height,
            tile,
            label,
            name,
            caption_lines,
            headings,
            strip,
            badges,
            current,
            multi,
            keeps,
            on_drop,
            copies,
            drop_caption,
            boxes,
            runs,
            menu,
            files,
            scrollbar,
        } = self;
        let pad = theme::metrics().s6;
        let side = theme::metrics().s8;
        let lead = if strip { 0. } else { side };
        let face = size(px(width), px(height.unwrap_or(width)));
        let cell_w = width + 2. * pad;
        let cell_h = f32::from(face.height)
            + 2. * pad
            + if label.is_some() {
                theme::typography().small_line * caption_lines as f32 + theme::metrics().s4
            } else {
                0.
            };
        let draggable = on_drop.is_some();
        let boxes = boxes && multi;
        let (lines, scroll, body, built) = state.update(cx, |state, _| {
            (state.multi, state.keeps) = (multi, keeps);
            (state.copies, state.boxes) = (copies, boxes);
            state.on_drop = on_drop;
            state.run = runs.as_ref().map(|runs| runs.of.clone());
            let cut = Cut {
                strip,
                columns: if strip { 1 } else { state.metrics.columns },
                cell_w,
                cell_h,
                pad,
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
                let (scrolls, aimed) = ticking.update(cx, |state, _| {
                    let before = state.drop_target();
                    let scrolls = state.auto_scroll(Instant::now());
                    (scrolls, state.drop_target() != before)
                });
                if scrolls {
                    window.request_animation_frame();
                }
                let pointer = window.mouse_position();
                if ticking.read(cx).trails(pointer) {
                    let state = ticking.clone();
                    window.defer(cx, move |_, cx| {
                        state.update(cx, |state, cx| state.stretch(pointer, cx));
                    });
                }
                if moved || aimed {
                    let state = measured.clone();
                    window.defer(cx, move |_, cx| state.update(cx, |_, cx| cx.notify()));
                }
            },
            move |_, (), window, _| {
                let state = moving.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        state.update(cx, |state, cx| state.track(event, cx));
                    }
                });
                let state = release.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, _, window, cx| {
                    let done = state.update(cx, |state, cx| state.release(event, cx));
                    if let Some((on_drop, moved, at)) = done {
                        on_drop(&moved, at, window, cx);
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
            let (focused, end, marked, joined) = {
                let state = rows_state.read(cx);
                let target = state.drop_target().or(state.marker);
                (
                    state.focus.is_focused(window),
                    state.offset() + state.viewport(),
                    target.and_then(|at| lines.marker(at)),
                    target.and_then(|at| Some((state.tile_beside(at)?, at.side))),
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
                    let backs = runs.iter().flat_map(|runs| {
                        let state = rows_state.read(cx);
                        let tiles = line.first..line.first + line.len;
                        runs.stretches(&state.keys, state.section(line.section), tiles, joined)
                    });
                    let backs: Vec<_> = backs.map(|back| back.draw(lines.cut, lead)).collect();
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
                        let caption = label.as_ref().map(|label| label(&key));
                        let name = name.as_ref().map(|name| name(&key));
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
                        let preview = (tile.clone(), drop_caption.clone());
                        let grab = move |handle: Stateful<Div>| {
                            let dragged = select.clone();
                            handle
                                .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                                    cx.stop_propagation();
                                    window.focus(&focus, cx);
                                    select.update(cx, |state, cx| state.press(ix, event, cx));
                                })
                                .when(draggable, |handle| {
                                    let value = TileDrag(OnceCell::new());
                                    handle.on_drag(value, move |drag, grip, window, cx| {
                                        let copy = window.modifiers().secondary(cx);
                                        let pointer = window.mouse_position();
                                        let own = Some(window.window_handle());
                                        let keys = dragged.update(cx, |state, cx| {
                                            state.begin(pointer, copy, own, cx)
                                        });
                                        if keys.is_none() {
                                            window.defer(cx, |window, cx| {
                                                cx.stop_active_drag(window);
                                            });
                                        }
                                        let keys = keys.unwrap_or_default();
                                        let (tile, caption) = preview.clone();
                                        cx.new(|_| TilePreview {
                                            state: dragged.clone(),
                                            keys: drag.0.get_or_init(|| keys).clone(),
                                            grip,
                                            face,
                                            tile,
                                            caption,
                                        })
                                    })
                                })
                        };
                        let cell = div().id(("tile", ix));
                        let cell = if boxes {
                            cell.child(grab(div().id("face").absolute().inset(px(pad))))
                        } else {
                            grab(cell)
                        };
                        let cell = cell
                            .test_support()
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
                            .when_some(name.or_else(|| caption.clone()), |cell, name| {
                                cell.aria_label(name)
                            })
                            .when_some(fill, |cell, fill| cell.bg(fill))
                            .when(!selected, |cell| cell.hover(|style| style.bg(p.hover)))
                            .child(
                                div()
                                    .relative()
                                    .w(face.width)
                                    .h(face.height)
                                    .flex_none()
                                    .overflow_hidden()
                                    .when(dragging, |picture| picture.opacity(0.4))
                                    .child(picture),
                            )
                            .when(ts.current || !corners.is_empty(), |cell| {
                                cell.child(overlay(face, pad, ts.current, corners))
                            })
                            .when_some(caption, |cell, caption| {
                                let caption = text::small(caption).w(face.width).text_center();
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
                        .children(backs)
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
        let modified = state.clone();
        let read = state.read(cx);
        let focus = read.focus.clone();
        let marquee = read.marquee().map(|area| {
            div()
                .absolute()
                .left(area.origin.x)
                .top(area.origin.y)
                .w(area.size.width)
                .h(area.size.height)
                .border_1()
                .border_color(p.accent)
                .bg(p.accent.opacity(p.alpha.drop))
        });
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
            .on_modifiers_changed(move |event, _, cx| {
                modified.update(cx, |state, cx| state.modify(event.modifiers, cx));
            })
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let focus = clear.read(cx).focus.clone();
                window.focus(&focus, cx);
                clear.update(cx, |state, cx| state.press_empty(event, cx));
            })
            .when_some(files, |grid, (types, f)| {
                grid.on_file_drop(types, move |paths, window, cx| {
                    let at = dropped.read(cx).place_at(window.mouse_position()).place;
                    f(paths, at, window, cx);
                })
            })
            .child(scroll::frame(
                "frame",
                scrollbar,
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .child(sizer)
                    .child(list)
                    .children(marquee),
                vertical,
                horizontal,
            ))
    }
}

/// Badges and the ring of the current tile, over the picture.
fn overlay(
    face: Size<Pixels>,
    pad: f32,
    current: bool,
    badges: Vec<(Corner, AnyElement)>,
) -> impl IntoElement {
    let inset = theme::metrics().s4;
    div()
        .absolute()
        .left(px(pad))
        .top(px(pad))
        .w(face.width)
        .h(face.height)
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
        KeyUpEvent, Keystroke, PlatformInput, ScrollDelta, ScrollEvent, TestAppContext,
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
            pad: 1.,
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
        use TileSide::{Next, Previous};
        let drop = |section, index, side| TileDrop {
            place: TilePlace { section, index },
            side,
            copy: false,
        };
        for (x, y, expected, side) in [
            (2., 5., 0, Next),
            (7., 5., 1, Previous),
            (14., 5., 1, Next),
            (16., 25., 6, Previous),
            (-30., 5., 0, Next),
            (38., 5., 4, Previous),
            (99., 5., 4, Previous),
            (99., 45., 9, Previous),
            (5., 500., 9, Previous),
            (5., -50., 0, Next),
        ] {
            let at = lines(&[9], 4, false, false).place_at(x, y);
            assert_eq!(at, drop(0, expected, side), "({x}, {y})");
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
            let at = lines.place_at(x, y);
            assert_eq!((at.place.section, at.place.index), expected, "({x}, {y})");
            assert_eq!(lines.marker(at), Some(marker), "({x}, {y})");
        }
        for (count, at, side, expected) in [
            (9, 0, Next, (0, 0)),
            (9, 3, Next, (0, 3)),
            (9, 4, Next, (1, 0)),
            (9, 4, Previous, (0, 4)),
            (9, 8, Next, (2, 0)),
            (9, 9, Next, (2, 1)),
            (8, 8, Next, (1, 4)),
        ] {
            let marker = lines(&[count], 4, false, false).marker(drop(0, at, side));
            assert_eq!(marker, Some(expected), "{side:?} of {at} in {count}");
        }
    }

    #[test]
    fn a_box_touches_pictures_and_not_the_gaps_between_them() {
        // Cells 10 by 20 with 1 around each tile. Grid: rows at 10 and 30.
        for (strip, (x, y), (to_x, to_y), expected) in [
            (false, (0., 0.), (99., 99.), vec![0, 1, 2, 3]),
            (false, (12., 12.), (13., 13.), vec![1]),
            (false, (9.5, 12.), (10.5, 40.), vec![]),
            (false, (0., 0.), (99., 10.5), vec![]),
            (false, (5., 25.), (15., 35.), vec![0, 1, 3]),
            (true, (35., 5.), (45., 6.), vec![0, 1]),
            (true, (52., 5.), (999., 6.), vec![2]),
        ] {
            let lines = if strip {
                lines(&[2, 0, 1], 1, true, true)
            } else {
                lines(&[4], 3, false, true)
            };
            let touched = lines.touched(Bounds::from_corners(point(x, y), point(to_x, to_y)));
            assert_eq!(touched, expected, "({x}, {y}) to ({to_x}, {to_y})");
        }
    }

    #[test]
    fn a_run_is_boxed_line_by_line_and_opens_where_a_drop_joins() {
        use TileSide::{Next, Previous};
        // Runs of 2, 3 and 1 tiles; the last has no box.
        let keys = [0, 0, 1, 1, 1, 2];
        let runs = Runs {
            of: Rc::new(|key: &usize| *key),
            backing: Rc::new(|run| {
                [Some(TileBacking::Plain), Some(TileBacking::Accent), None][run]
            }),
        };
        for (section, line, joined, expected) in [
            (
                0..6,
                0..6,
                None,
                vec![(0..2, true, true, None), (2..5, true, true, None)],
            ),
            (
                0..6,
                0..4,
                None,
                vec![(0..2, true, true, None), (2..4, true, false, None)],
            ),
            (0..6, 4..6, None, vec![(0..1, false, true, None)]),
            (3..6, 3..6, None, vec![(0..2, true, true, None)]),
            (
                0..6,
                0..6,
                Some((1, Previous)),
                vec![(0..2, true, true, Some(Previous)), (2..5, true, true, None)],
            ),
            (
                0..6,
                0..6,
                Some((2, Next)),
                vec![(0..2, true, true, None), (2..5, true, true, Some(Next))],
            ),
            (0..6, 2..5, Some((3, Next)), vec![(0..3, true, true, None)]),
            (0..6, 5..6, Some((5, Next)), vec![]),
        ] {
            let found: Vec<_> = runs
                .stretches(&keys, section.clone(), line.clone(), joined)
                .into_iter()
                .map(|at| (at.columns, at.starts, at.ends, at.joined))
                .collect();
            assert_eq!(found, expected, "{line:?} of {section:?}, {joined:?}");
        }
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
    type Setup = fn(TileGrid<u32>) -> TileGrid<u32>;

    struct Host {
        state: Entity<TileGridState<u32>>,
        drawn: Rc<RefCell<Vec<(u32, TileState)>>>,
        reordered: Rc<RefCell<Vec<Moved>>>,
        activated: Rc<RefCell<Vec<u32>>>,
        setup: Setup,
    }

    const SIZE: f32 = 72.;

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (reordered, drawn) = (self.reordered.clone(), self.drawn.clone());
            let grid = TileGrid::new("tiles", &self.state)
                .tile_size(SIZE)
                .tile(move |key, ts| {
                    drawn.borrow_mut().push((*key, ts));
                    tile_placeholder()
                })
                .label(|key| format!("Sheet {key}").into())
                .current(Some(2))
                .map(self.setup)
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
                drawn: Rc::default(),
                reordered: Rc::default(),
                activated: Rc::default(),
                setup: TileGrid::multi_select,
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
        let columns = host.read_with(cx, |host, cx| host.state.read(cx).columns());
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

        host.update(cx, |host, _| host.setup = TileGrid::keep_selection);
        state.update(cx, |state, cx| {
            state.set_selection([1, 3].into(), cx);
            state.move_cursor(3, cx);
        });
        draw(cx);
        cx.simulate_click(point(px(3.), centre(columns, 0).y), Modifiers::default());
        for (keys, expected) in [("escape", vec![1, 3]), ("right", vec![4])] {
            assert_eq!(picked(&host, cx).len(), 2, "kept before {keys}");
            cx.simulate_keystrokes(keys);
            assert_eq!(picked(&host, cx), expected, "{keys} in a grid that keeps");
        }

        host.update(cx, |host, cx| {
            host.setup = |grid| {
                let grid = grid.tile_height(2. * SIZE);
                grid.name(|key| format!("Sheet {key}, issued").into())
            };
            cx.notify();
        });
        draw(cx);
        cx.simulate_click(
            centre(columns, 1) + point(px(0.), px(SIZE)),
            Modifiers::default(),
        );
        assert_eq!(picked(&host, cx), [1], "the lower half of a tall tile");
        let named = cx.update(|window, _| {
            let shown = gpui_base::test_support::snapshots(window);
            let mut tiles = shown
                .iter()
                .filter(|e| e.role() == Some(Role::ListBoxOption));
            tiles.any(|tile| tile.label() == Some("Sheet 1, issued"))
        });
        assert!(named, "a name of its own goes before the caption");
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
        let columns = host.read_with(cx, |host, cx| host.state.read(cx).columns());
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
            hold(cx, centre(columns, from), to, none);
            let dragging = host.read_with(cx, |host, cx| host.state.read(cx).is_dragging());
            assert!(dragging, "a drag started");
            let marked = state.read_with(cx, |state, _| state.drop_target().is_some());
            end(cx);
            cx.simulate_mouse_move(to, Some(MouseButton::Left), none);
            cx.simulate_mouse_up(to, MouseButton::Left, none);
            draw(cx);
            marked
        };
        assert!(drag(cx, 0, right_half(3), &release));
        assert_eq!(*reordered.borrow(), [(vec![0], 4)]);
        drag(cx, 1, right_half(3), &escape);
        drag(cx, 1, right_half(3), &new_keys);
        for at in [right_half(5), right_half(4)] {
            assert!(!drag(cx, 5, at, &release), "no marker where nothing moves");
        }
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

    #[gpui_kit::test]
    fn a_press_becomes_a_drag_after_two_pixels_and_a_click_selects(cx: &mut TestAppContext) {
        let (host, cx) = rig(cx, 40);
        let (state, drawn) = host.read_with(cx, |host, _| (host.state.clone(), host.drawn.clone()));
        let columns = state.read_with(cx, |state, _| state.metrics.columns);
        let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let none = Modifiers::default();
        // With 0 and 1 selected: how many pictures follow the pointer, and what is
        // selected while the button is down and once it is up.
        let (multi, single): (Setup, Setup) = (TileGrid::multi_select, |grid| grid);
        for (setup, at, held, moved, pictures, during, after) in [
            (multi, 1, none, 2., 0, vec![0, 1], vec![1]),
            (multi, 1, none, 3., 2, vec![0, 1], vec![0, 1]),
            (multi, 1, ctrl, 2., 0, vec![0, 1], vec![0]),
            (multi, 1, ctrl, 3., 2, vec![0, 1], vec![0, 1]),
            (multi, 2, none, 3., 1, vec![2], vec![2]),
            (multi, 2, ctrl, 0., 0, vec![0, 1, 2], vec![0, 1, 2]),
            (multi, 2, ctrl, 3., 3, vec![0, 1, 2], vec![0, 1, 2]),
            (single, 1, ctrl, 2., 0, vec![0, 1], vec![1]),
            (single, 1, ctrl, 3., 2, vec![0, 1], vec![0, 1]),
        ] {
            host.update(cx, |host, _| host.setup = setup);
            state.update(cx, |state, cx| state.set_selection([0, 1].into(), cx));
            draw(cx);
            let (from, to) = (
                centre(columns, at),
                centre(columns, at) + point(px(moved), px(0.)),
            );
            cx.simulate_mouse_move(from, None, held);
            cx.simulate_mouse_down(from, MouseButton::Left, held);
            cx.simulate_mouse_move(to, Some(MouseButton::Left), held);
            drawn.borrow_mut().clear();
            draw(cx);
            // The grid draws these tiles as selected, the preview does not.
            let followed = drawn
                .borrow()
                .iter()
                .filter(|(key, ts)| during.contains(key) && !ts.selected)
                .count();
            let dragging = state.read_with(cx, |state, _| state.is_dragging());
            let row = format!("tile {at}, {held:?}, {moved} px");
            assert_eq!((followed, dragging), (pictures, pictures > 0), "{row}");
            assert_eq!(picked(&host, cx), during, "during: {row}");
            cx.simulate_mouse_up(to, MouseButton::Left, held);
            draw(cx);
            assert_eq!(picked(&host, cx), after, "after: {row}");
        }
    }

    type Drops = Rc<RefCell<Vec<(Vec<u32>, TileDrop)>>>;

    struct Combined {
        state: Entity<TileGridState<u32>>,
        drops: Drops,
        taken: Rc<RefCell<Vec<u32>>>,
        captioned: Rc<Cell<Option<TileDrop>>>,
        /// Every tile has a badge over it with a drag of its own.
        covered: bool,
    }

    impl Render for Combined {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (drops, taken) = (self.drops.clone(), self.taken.clone());
            let (covers, captioned) = (self.taken.clone(), self.captioned.clone());
            let cover = |key: &u32| {
                let cover = div().id("cover").size(px(SIZE));
                let cover = cover.on_drag(*key, |_, _, _, cx| cx.new(|_| Body));
                Some(cover.into_any_element())
            };
            let grid = TileGrid::new("tiles", &self.state)
                .tile_size(SIZE)
                .tile(|_, _| tile_placeholder())
                .when(self.covered, |grid| grid.badge(Corner::TopLeft, cover))
                .multi_select()
                .box_select()
                .runs(|key| *key as usize / 3, |_| Some(TileBacking::Plain))
                .drop_caption(move |keys, at, _| {
                    captioned.set(at);
                    format!("{} pages", keys.len()).into()
                })
                .on_drop(move |moved, at, _, _| drops.borrow_mut().push((moved.to_vec(), at)));
            let bin = div()
                .id("bin")
                .h(px(40.))
                .on_drop::<TileDrag<u32>>(move |drag, _, _| taken.borrow_mut().extend(drag.keys()))
                .on_drop::<u32>(move |cover, _, _| covers.borrow_mut().push(*cover));
            div().size_full().flex().flex_col().child(grid).child(bin)
        }
    }

    fn combined(cx: &mut TestAppContext) -> (Entity<Combined>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let (host, cx) = cx.add_window_view(|_, cx| {
            let state = cx.new(TileGridState::new);
            state.update(cx, |state, cx| state.set_keys((0..9).collect(), cx));
            Combined {
                state,
                drops: Rc::default(),
                taken: Rc::default(),
                captioned: Rc::default(),
                covered: false,
            }
        });
        draw(cx);
        draw(cx);
        (host, cx)
    }

    /// Drags from one point to another and keeps the button down.
    fn hold(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>, keys: Modifiers) {
        cx.simulate_mouse_move(from, None, keys);
        cx.simulate_mouse_down(from, MouseButton::Left, keys);
        for at in [from + point(px(5.), px(0.)), to] {
            cx.simulate_mouse_move(at, Some(MouseButton::Left), keys);
            draw(cx);
        }
    }

    #[gpui_kit::test]
    fn a_drop_names_its_side_and_ctrl_makes_it_a_copy(cx: &mut TestAppContext) {
        use TileSide::{Next as N, Previous as P};
        let (host, cx) = combined(cx);
        let (state, drops, taken) = host.read_with(cx, |host, _| {
            (host.state.clone(), host.drops.clone(), host.taken.clone())
        });
        let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let off = Modifiers::default();
        let bottom = cx.update(|window, _| window.viewport_size().height) - px(10.);
        let half = |ix: usize, side| {
            let by = if side == P { 20. } else { -20. };
            centre(9, ix) + point(px(by), px(0.))
        };
        let bin = point(centre(9, 0).x, bottom);
        let to = |index, side, copy| {
            let place = TilePlace { section: 0, index };
            Some(TileDrop { place, side, copy })
        };
        // The tiles are in runs of three. `held` is at the press, `then` at the release.
        let rows = [
            (vec![0], 0, half(4, P), off, off, to(5, P, false)),
            (vec![2], 2, half(2, P), off, off, None),
            (vec![2], 2, half(1, P), off, off, None),
            (vec![2], 2, half(3, N), off, off, to(3, N, false)),
            (vec![2], 2, half(2, P), ctrl, ctrl, to(3, P, true)),
            (vec![0], 0, half(4, P), off, ctrl, to(5, P, true)),
            (vec![0], 0, half(4, P), ctrl, off, to(5, P, false)),
            (vec![1, 2, 7], 2, half(5, N), ctrl, ctrl, to(5, N, true)),
            (vec![1, 2, 7], 2, half(5, N), off, off, to(5, N, false)),
            (vec![1, 2], 1, bin, off, off, None),
        ];
        let runs = [false, true].map(|covered| rows.clone().map(|row| (covered, row)));
        for (covered, (picked, from, at, held, then, expected)) in runs.into_iter().flatten() {
            host.update(cx, |host, _| host.covered = covered);
            state.update(cx, |state, cx| {
                state.set_selection(picked.iter().copied().collect(), cx)
            });
            draw(cx);
            hold(cx, centre(9, from), at, held);
            cx.simulate_modifiers_change(then);
            draw(cx);
            let target = state.read_with(cx, |state, _| state.drop_target());
            cx.simulate_mouse_up(at, MouseButton::Left, then);
            draw(cx);
            assert_eq!(target, expected, "{picked:?} to {at:?}, {covered}");
            let dropped: Vec<_> = drops.borrow_mut().drain(..).collect();
            let expected: Vec<_> = expected.map(|drop| (picked, drop)).into_iter().collect();
            assert_eq!(dropped, expected, "to {at:?}, {covered}");
        }
        // The grid's two tiles, then the cover's own value.
        assert_eq!(*taken.borrow(), [1, 2, 1], "only the bin takes a drop");
    }

    #[gpui_kit::test]
    fn a_wheel_under_a_resting_pointer_moves_the_place_it_shows(cx: &mut TestAppContext) {
        let (host, cx) = combined(cx);
        let state = host.read_with(cx, |host, _| host.state.clone());
        state.update(cx, |state, cx| state.set_keys((0..2000).collect(), cx));
        draw(cx);
        let (from, at) = (centre(9, 0), centre(9, 20));
        hold(cx, from, at, Modifiers::default());
        let target =
            |cx: &mut VisualTestContext| state.read_with(cx, |state, _| state.drop_target());
        for lines in [3., 1.0e4] {
            let before = target(cx);
            cx.simulate_event(ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), px(-lines * cell().1))),
                ..Default::default()
            });
            draw(cx);
            let captioned = host.read_with(cx, |host, _| host.captioned.get());
            assert_ne!(target(cx), before, "{lines} lines");
            assert_eq!(captioned, target(cx), "{lines} lines");
        }
        let shown = target(cx);
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        let dropped = host.read_with(cx, |host, _| host.drops.borrow()[0].1);
        assert_eq!(Some(dropped), shown);
    }

    #[gpui_kit::test]
    fn a_marker_goes_with_its_place(cx: &mut TestAppContext) {
        let (host, cx) = combined(cx);
        let state = host.read_with(cx, |host, _| host.state.clone());
        // Three sections of 100 tiles become 50 and none.
        for (section, index, kept) in [(2, 1, false), (0, 51, false), (0, 50, true), (1, 0, true)] {
            let marker = Some(TileDrop {
                place: TilePlace { section, index },
                ..TileDrop::default()
            });
            let marked = state.update(cx, |state, cx| {
                state.set_sections([0, 100, 200].map(|n| (n..n + 100).collect()).into(), cx);
                state.set_marker(marker, cx);
                state.set_sections(vec![(0..50).collect(), Vec::new()], cx);
                state.marker
            });
            draw(cx);
            assert_eq!(marked, marker.filter(|_| kept), "{index} of {section}");
        }
    }

    #[gpui_kit::test]
    fn a_cancelled_drag_reaches_nothing_else(cx: &mut TestAppContext) {
        let (host, cx) = combined(cx);
        let (state, taken) = host.read_with(cx, |host, _| (host.state.clone(), host.taken.clone()));
        let none = Modifiers::default();
        let bottom = cx.update(|window, _| window.viewport_size().height) - px(10.);
        let bin = point(centre(9, 0).x, bottom);
        for (end, expected) in [("", 1), ("cancel", 0), ("set_keys", 0), ("escape", 0)] {
            hold(cx, centre(9, 1), bin, none);
            state.update(cx, |state, cx| match end {
                "cancel" => state.cancel(cx),
                "set_keys" => state.set_keys((0..9).collect(), cx),
                _ => {}
            });
            if end == "escape" {
                cx.simulate_keystrokes(end);
            }
            cx.simulate_mouse_up(bin, MouseButton::Left, none);
            draw(cx);
            assert_eq!(taken.borrow_mut().drain(..).count(), expected, "{end}");
        }
    }

    #[gpui_kit::test]
    fn a_box_from_beside_the_tiles_selects_what_it_touches(cx: &mut TestAppContext) {
        let (host, cx) = combined(cx);
        let state = host.read_with(cx, |host, _| host.state.clone());
        let ctrl = cx.update(|_, cx| Modifiers::secondary_key(cx));
        let none = Modifiers::default();
        let below = |ix| point(centre(9, ix).x, px(cell().1 + 30.));
        let shift = Modifiers::shift();
        let between = centre(9, 1) - point(px(cell().0 / 2.), px(0.));
        let near = below(8) + point(px(2.), px(0.));
        for (from, path, held, escape, expected) in [
            (below(0), vec![centre(9, 2)], none, false, vec![0, 1, 2]),
            (
                below(4),
                vec![centre(9, 7), centre(9, 5)],
                ctrl,
                false,
                vec![0, 1, 2, 4, 5],
            ),
            (
                below(1),
                vec![centre(9, 0), below(0)],
                ctrl,
                false,
                vec![0, 1, 2, 4, 5],
            ),
            (below(8), vec![near], ctrl, false, vec![0, 1, 2, 4, 5]),
            (between, vec![centre(9, 2)], none, false, vec![1, 2]),
            (below(8), vec![centre(9, 7)], shift, false, vec![1, 2, 7, 8]),
            (below(6), vec![centre(9, 7)], none, true, vec![6, 7]),
            (below(6), vec![], none, false, vec![]),
        ] {
            cx.simulate_mouse_move(from, None, held);
            cx.simulate_mouse_down(from, MouseButton::Left, held);
            for to in &path {
                cx.simulate_mouse_move(*to, Some(MouseButton::Left), held);
                draw(cx);
            }
            if escape {
                cx.simulate_keystrokes("escape");
                cx.simulate_mouse_move(centre(9, 0), Some(MouseButton::Left), held);
            }
            let end = *path.last().unwrap_or(&from);
            cx.simulate_mouse_up(end, MouseButton::Left, held);
            draw(cx);
            let (selected, held) =
                state.read_with(cx, |state, _| (state.selected(), state.is_held()));
            assert_eq!((selected, held), (expected, false), "{from:?} by {path:?}");
        }
    }

    #[gpui_kit::test]
    fn a_wheel_extends_a_held_box(cx: &mut TestAppContext) {
        let (host, cx) = combined(cx);
        let state = host.read_with(cx, |host, _| host.state.clone());
        state.update(cx, |state, cx| state.set_keys((0..2000).collect(), cx));
        draw(cx);
        let (none, at) = (Modifiers::default(), centre(9, 2));
        hold(
            cx,
            centre(9, 1) - point(px(cell().0 / 2.), px(0.)),
            at,
            none,
        );
        let wheel = ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-cell().1))),
            ..Default::default()
        };
        let up = MouseUpEvent {
            position: at,
            ..Default::default()
        };
        cx.simulate_event(wheel.clone());
        draw(cx);
        let selected =
            |cx: &mut VisualTestContext| state.read_with(cx, |state, _| state.selected());
        let next = state.read_with(cx, |state, _| state.metrics.columns as u32);
        assert_eq!(selected(cx), [1, 2, next + 1, next + 2]);
        // No frame is drawn between the two.
        cx.update(|window, cx| {
            window.dispatch_event(PlatformInput::Scroll(wheel), cx);
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
        });
        assert_eq!(selected(cx).len(), 6);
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
