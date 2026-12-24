//! Rows dragged out of a table, and dropped between its rows.
use super::group::Item;
use super::state::TableState;
use crate::list::drag_chip;
use crate::theme::{self, palette};
use crate::tile_grid::{TileSide, announced, no_move};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Div, Empty, Entity, IntoElement, Modifiers,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, size,
};
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::rc::Rc;

/// Where rows land, and how.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowDrop {
    /// The group they join, in a grouped table.
    pub group: Option<usize>,
    /// The row they land before, counted in the table's keys.
    pub place: usize,
    /// The row the gap belongs with. It tells which of two neighbouring blocks
    /// of [`Table::runs`](super::Table::runs) the rows join.
    pub side: TileSide,
    /// Ctrl is held: the rows stay and copies of them land.
    pub copy: bool,
}

/// The value of a row drag. Any element takes the rows with
/// `on_drop::<RowDrag<K>>`.
pub struct RowDrag<K>(OnceCell<Rc<[K]>>);

impl<K> RowDrag<K> {
    /// The dragged rows in display order.
    pub fn keys(&self) -> &[K] {
        self.0.get().map_or(&[], |keys| keys)
    }
}

pub(super) type DropFn<K> = Rc<dyn Fn(&[K], RowDrop, &mut Window, &mut App)>;
pub(super) type RunOf<K> = Rc<dyn Fn(&K) -> usize>;
type Dropped<K> = (Rc<[K]>, RowDrop);

struct At {
    drop: RowDrop,
    /// The line below the gap.
    line: usize,
}

/// The table's own rows on the move.
struct Own<K> {
    keys: Rc<[K]>,
    set: BTreeSet<K>,
    /// Where the rows are among the keys, ascending.
    positions: Vec<usize>,
    /// The run every dragged row is of.
    run: Option<usize>,
    window: AnyWindowHandle,
}

struct Held<K> {
    own: Own<K>,
    pointer: Point<Pixels>,
    at: Option<At>,
}

pub(super) struct Dragging<K> {
    pub(super) run: Option<RunOf<K>>,
    held: Option<Held<K>>,
    /// The button that began a row drag is still down, even if the drag ended.
    pressed: bool,
    rows: Bounds<Pixels>,
    /// The part of `rows` the window shows.
    shown: Bounds<Pixels>,
    /// How far the rows on screen are scrolled.
    offset: f32,
}

impl<K> Default for Dragging<K> {
    fn default() -> Self {
        Self {
            run: None,
            held: None,
            pressed: false,
            rows: Bounds::default(),
            shown: Bounds::default(),
            offset: 0.,
        }
    }
}

impl<K> Dragging<K> {
    fn own(&self) -> Option<&Own<K>> {
        self.held.as_ref().map(|held| &held.own)
    }
}

fn row_height() -> f32 {
    theme::components().table.row
}

impl<K: Ord + Clone + 'static> TableState<K> {
    /// Whether rows of this table are being dragged.
    pub fn is_dragging(&self) -> bool {
        self.drag.own().is_some()
    }

    /// Where a release would drop the rows; none when it would change nothing.
    /// Observe the state to follow it.
    pub fn drop_target(&self) -> Option<RowDrop> {
        self.aimed().map(|at| at.drop)
    }

    /// The gap nearest to a pointer in window coordinates, in a table with
    /// [`Table::on_drop`](super::Table::on_drop).
    pub fn place_at(&self, pointer: Point<Pixels>) -> RowDrop {
        self.spot(pointer).drop
    }

    /// Ends a drag of this table's rows without moving anything.
    pub fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        if self.is_dragging() {
            self.end_drag(cx);
            self.changed(cx);
        }
    }

    pub(super) fn is_dragged(&self, row: &K) -> bool {
        self.drag.own().is_some_and(|own| own.set.contains(row))
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let held = self.drag.held.take().filter(|_| cx.has_active_drag());
        if let Some(window) = held.map(|held| held.own.window) {
            cx.defer(move |cx| {
                let stop = window.update(cx, |_, window, cx| cx.stop_active_drag(window));
                stop.ok();
            });
        }
    }

    /// Lets go of a drag that is over, or whose rows changed under it.
    pub(super) fn follow_drag(&mut self, keys: &Rc<[K]>, cx: &mut Context<Self>) {
        let same = || Rc::ptr_eq(&self.keys, keys) || self.keys == *keys;
        if self.drag.held.is_some() && !(cx.has_active_drag() && same()) {
            self.end_drag(cx);
        }
    }

    fn aimed(&self) -> Option<&At> {
        let Held { own, at, .. } = self.drag.held.as_ref()?;
        let at = at.as_ref()?;
        let group = at.drop.group.map(|group| self.layout.group_rows(group));
        let mut ends = [own.positions.first(), own.positions.last()]
            .into_iter()
            .flatten();
        let stays = !at.drop.copy
            && group.is_none_or(|rows| ends.all(|row| rows.contains(row)))
            && no_move(&own.positions, at.drop.place)
            && self
                .run_beside(at.drop)
                .is_none_or(|run| own.run == Some(run));
        (!stays).then_some(at)
    }

    fn run_beside(&self, drop: RowDrop) -> Option<usize> {
        let run = self.drag.run.as_ref()?;
        let row = match drop.side {
            TileSide::Previous => drop.place.checked_sub(1)?,
            TileSide::Next => drop.place,
        };
        self.keys.get(row).map(|key| run(key))
    }

    fn scrolled(&self) -> f32 {
        let furthest =
            self.layout.len() as f32 * row_height() - self.drag.rows.size.height.as_f32();
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        (-offset.as_f32()).min(furthest).max(0.)
    }

    fn spot(&self, pointer: Point<Pixels>) -> At {
        use TileSide::{Next, Previous};
        let count = self.layout.len();
        if count == 0 {
            return At {
                drop: RowDrop::default(),
                line: 0,
            };
        }
        let y = (pointer.y - self.drag.rows.origin.y).as_f32() + self.drag.offset;
        let at = (y / row_height()).max(0.);
        let line = (at as usize).min(count - 1);
        let part = at - line as f32;
        let first = |group: usize| self.layout.group_rows(group).start;
        let end = |group: usize| self.layout.group_rows(group).end;
        let (place, side, gap, group) = match self.layout.at(line) {
            Item::Row(row) if part < 0.5 => (row, Next, line, self.layout.group_of(row)),
            Item::Row(row) => {
                let next = (line + 1 < count).then(|| self.layout.at(line + 1));
                let group = self.layout.group_of(row);
                let place = match next {
                    Some(Item::Row(next)) => next,
                    _ => group.map_or(self.keys.len(), end),
                };
                (place, Previous, line + 1, group)
            }
            Item::Header(group) if part < 0.5 && group > 0 => {
                (first(group), Previous, line, Some(group - 1))
            }
            Item::Header(group) if part >= 1. => (end(group), Previous, line + 1, Some(group)),
            Item::Header(group) => (first(group), Next, line + 1, Some(group)),
        };
        At {
            drop: RowDrop {
                group: group.filter(|_| self.groups.is_some()),
                place,
                side,
                copy: false,
            },
            line: gap,
        }
    }

    fn aim(&mut self, pointer: Point<Pixels>, copy: bool, cx: &mut Context<Self>) {
        let before = self.drop_target();
        let mut at = self.spot(pointer);
        at.drop.copy = copy;
        let inside = self.drag.shown.contains(&pointer);
        if let Some(held) = &mut self.drag.held {
            (held.pointer, held.at) = (pointer, inside.then_some(at));
        }
        if self.drop_target() != before {
            self.changed(cx);
        }
    }

    /// Picks up `row` with the selection it belongs to.
    fn begin(&mut self, row: &K, window: &Window, cx: &mut Context<Self>) -> Rc<[K]> {
        let Modifiers { shift, .. } = window.modifiers();
        let copy = window.modifiers().secondary(cx);
        if !self.selection.contains(row) {
            let visible = self.visible_keys();
            self.selection.select(row.clone(), shift, copy, &visible);
            self.selected(cx);
        }
        let positions: Vec<usize> = (0..self.keys.len())
            .filter(|at| self.selection.contains(&self.keys[*at]))
            .collect();
        let keys: Rc<[K]> = positions.iter().map(|at| self.keys[*at].clone()).collect();
        let run = self.drag.run.as_ref().and_then(|run| {
            let first = run(keys.first()?);
            keys.iter().all(|key| run(key) == first).then_some(first)
        });
        self.drag.pressed = true;
        self.drag.held = Some(Held {
            own: Own {
                keys: keys.clone(),
                set: keys.iter().cloned().collect(),
                positions,
                run,
                window: window.window_handle(),
            },
            pointer: window.mouse_position(),
            at: None,
        });
        self.aim(window.mouse_position(), copy, cx);
        self.changed(cx);
        keys
    }

    fn track(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag.pressed = false;
            self.cancel_drag(cx);
        } else if self.is_dragging() {
            self.aim(event.position, event.modifiers.secondary(cx), cx);
        }
    }

    /// Ctrl went down or up, maybe while the pointer rests.
    pub(super) fn modify(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        if let Some(pointer) = self.drag.held.as_ref().map(|held| held.pointer) {
            self.aim(pointer, modifiers.secondary(cx), cx);
        }
    }

    /// The button that began a drag went up: whether the release is over the
    /// rows, which must not take it as a click, and the drop to report.
    fn release(
        &mut self,
        event: &MouseUpEvent,
        cx: &mut Context<Self>,
    ) -> (bool, Option<Dropped<K>>) {
        if event.button != MouseButton::Left || !std::mem::take(&mut self.drag.pressed) {
            return (false, None);
        }
        let inside = self.drag.shown.contains(&event.position);
        if !self.is_dragging() {
            return (inside, None);
        }
        self.aim(event.position, event.modifiers.secondary(cx), cx);
        let target = self.drop_target();
        let held = self.drag.held.take();
        self.changed(cx);
        (inside, held.map(|held| held.own.keys).zip(target))
    }

    fn settle(&mut self, rows: Bounds<Pixels>, shown: Bounds<Pixels>) {
        (self.drag.rows, self.drag.shown) = (rows, shown);
        self.drag.offset = self.scrolled();
    }

    fn mark(&self, window: &mut Window) {
        let Some(at) = self.aimed() else {
            return;
        };
        let rows = self.drag.rows;
        let line = theme::metrics().drop_line;
        let top = rows.origin.y + px(at.line as f32 * row_height() - self.drag.offset - line / 2.);
        let gap = Bounds::new(
            point(rows.origin.x, top.max(rows.origin.y)),
            size(rows.size.width, px(line)),
        );
        window.paint_quad(fill(gap, palette().accent));
    }
}

/// Lies over the rows without taking the pointer: follows a drag and
/// paints the mark. It goes after the rows, whose scroll offset is settled by
/// then.
pub(super) fn overlay<K: Ord + Clone + 'static>(
    state: &Entity<TableState<K>>,
    on_drop: DropFn<K>,
) -> impl IntoElement + use<K> {
    let (measured, state) = (state.clone(), state.clone());
    canvas(
        move |bounds, window, cx| {
            let shown = bounds.intersect(&window.content_mask().bounds);
            measured.update(cx, |table, _| table.settle(bounds, shown));
        },
        move |_, (), window, cx| {
            state.read(cx).mark(window);
            let moving = state.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.capture() {
                    moving.update(cx, |table, cx| table.track(event, cx));
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if !phase.capture() {
                    return;
                }
                let (inside, drop) = state.update(cx, |table, cx| table.release(event, cx));
                if inside {
                    cx.stop_propagation();
                }
                if let Some((keys, at)) = drop {
                    on_drop(&keys, at, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

pub(super) fn draggable<K: Ord + Clone + 'static>(
    row: Stateful<Div>,
    state: &Entity<TableState<K>>,
    key: K,
) -> Stateful<Div> {
    let state = state.clone();
    row.on_drag(RowDrag(OnceCell::new()), move |drag, grip, window, cx| {
        let keys = state.update(cx, |table, cx| table.begin(&key, window, cx));
        let state = state.clone();
        cx.new(|_| RowPreview {
            state,
            count: drag.0.get_or_init(|| keys).len(),
            grip,
        })
    })
}

struct RowPreview<K> {
    state: Entity<TableState<K>>,
    count: usize,
    /// From the corner of the row the drag started on to the pointer.
    grip: Point<Pixels>,
}

impl<K: Ord + Clone + 'static> Render for RowPreview<K> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.state.read(cx).is_dragging() {
            return Empty.into_any_element();
        }
        div()
            .pl(self.grip.x + px(theme::metrics().s12))
            .pt(self.grip.y + px(theme::metrics().s12))
            .child(drag_chip(announced(self.count)))
            .into_any_element()
    }
}
