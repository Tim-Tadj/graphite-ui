//! Rows dragged out of a table, and values dropped on or between its rows.
use super::group::Item;
use super::state::TableState;
use crate::list::drag_chip;
use crate::theme::{self, palette};
use crate::tile_grid::{LONGEST_STEP, TileSide, announced, edge_speed, no_move};
use gpui_kit::{
    AnyWindowHandle, App, AppContext, BorderStyle, Bounds, Context, Div, Empty, Entity,
    InteractiveElement, IntoElement, Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, PlatformInput, Point, Render, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, div, fill, outline, point, px, size,
};
use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Instant;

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

/// What a value dragged over a table points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowTarget<K> {
    On(K),
    Between(RowDrop),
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
pub(super) type Label<K> = Rc<dyn Fn(&[K], &App) -> SharedString>;
pub(super) type Caption<K> = Rc<dyn Fn(&[K], Option<RowDrop>, &App) -> SharedString>;
/// Makes the rows' container take one type of dragged value.
pub(super) type Wire<K> = Box<dyn Fn(Div, &Entity<TableState<K>>) -> Div>;

type Dropped<K> = (Rc<[K]>, RowDrop);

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
    own: Option<Own<K>>,
    pointer: Point<Pixels>,
    /// What was under it when it was last aimed.
    spot: Spot,
    at: Option<RowTarget<K>>,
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
    tick: Option<Instant>,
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
            tick: None,
        }
    }
}

impl<K> Dragging<K> {
    fn own(&self) -> Option<&Own<K>> {
        self.held.as_ref()?.own.as_ref()
    }
}

#[derive(PartialEq)]
struct Spot {
    drop: RowDrop,
    /// The row under the pointer, and whether it is near its middle.
    on: Option<(usize, bool)>,
}

fn row_height() -> f32 {
    theme::components().table.row
}

impl<K: Ord + Clone + 'static> TableState<K> {
    /// Whether rows of this table are being dragged.
    pub fn is_dragging(&self) -> bool {
        self.drag.own().is_some()
    }

    /// What a release would drop on; none when it would change nothing.
    /// Observe the state to follow it.
    pub fn drop_target(&self) -> Option<RowTarget<K>> {
        self.aimed().cloned()
    }

    /// The gap nearest to a pointer in window coordinates, in a table with
    /// [`Table::on_drop`](super::Table::on_drop) or
    /// [`Table::drop_target`](super::Table::drop_target).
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
        let own = self.drag.held.take().and_then(|held| held.own);
        if let Some(Own { window, .. }) = own.filter(|_| cx.has_active_drag()) {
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

    fn aimed(&self) -> Option<&RowTarget<K>> {
        let held = self.drag.held.as_ref()?;
        let at = held.at.as_ref()?;
        let stays = match (&held.own, at) {
            (Some(own), RowTarget::Between(drop)) => self.stays(own, *drop),
            _ => false,
        };
        (!stays).then_some(at)
    }

    fn stays(&self, own: &Own<K>, drop: RowDrop) -> bool {
        let ends = [own.positions.first(), own.positions.last()];
        let group = drop.group.map(|group| self.layout.group_rows(group));
        let run = || self.run_beside(drop);
        !drop.copy
            && group.is_none_or(|rows| ends.into_iter().flatten().all(|row| rows.contains(row)))
            && no_move(&own.positions, drop.place)
            && run().is_none_or(|run| own.run == Some(run))
    }

    fn run_beside(&self, drop: RowDrop) -> Option<usize> {
        let run = self.drag.run.as_ref()?;
        let row = match drop.side {
            TileSide::Previous => drop.place.checked_sub(1)?,
            TileSide::Next => drop.place,
        };
        self.keys.get(row).map(|key| run(key))
    }

    fn furthest(&self) -> f32 {
        let length = self.layout.len() as f32 * row_height();
        (length - self.drag.rows.size.height.as_f32()).max(0.)
    }

    fn scrolled(&self) -> f32 {
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        (-offset.as_f32()).clamp(0., self.furthest())
    }

    fn spot(&self, pointer: Point<Pixels>) -> Spot {
        use TileSide::{Next, Previous};
        let count = self.layout.len();
        if count == 0 {
            return Spot {
                drop: RowDrop::default(),
                on: None,
            };
        }
        let y = (pointer.y - self.drag.rows.origin.y).as_f32() + self.drag.offset;
        let at = (y / row_height()).max(0.);
        let below = at >= count as f32;
        let line = (at as usize).min(count - 1);
        let part = if below { 1. } else { at.fract() };
        let first = |group: usize| self.layout.group_rows(group).start;
        let end = |group: usize| self.layout.group_rows(group).end;
        let (place, side, group) = match self.layout.at(line) {
            Item::Row(row) if part < 0.5 => (row, Next, self.layout.group_of(row)),
            Item::Row(row) => {
                let next = (line + 1 < count).then(|| self.layout.at(line + 1));
                let group = self.layout.group_of(row);
                let place = match next {
                    Some(Item::Row(next)) => next,
                    _ => group.map_or(self.keys.len(), end),
                };
                (place, Previous, group)
            }
            Item::Header(group) if part < 0.5 && group > 0 => {
                (first(group), Previous, Some(group - 1))
            }
            Item::Header(group) if part >= 1. => (end(group), Previous, Some(group)),
            Item::Header(group) => (first(group), Next, Some(group)),
        };
        Spot {
            drop: RowDrop {
                group: group.filter(|_| self.groups.is_some()),
                place,
                side,
                copy: false,
            },
            on: match self.layout.at(line) {
                Item::Row(row) if !below => Some((row, (0.25..0.75).contains(&part))),
                _ => None,
            },
        }
    }

    /// What `aim` makes of the nearer of the row and the gap under `pointer`,
    /// or else of the other.
    fn offer(
        &self,
        pointer: Point<Pixels>,
        copy: bool,
        aim: impl Fn(&RowTarget<K>) -> Option<RowTarget<K>>,
    ) -> Option<RowTarget<K>> {
        if !self.drag.shown.contains(&pointer) {
            return None;
        }
        let Spot { drop, on } = self.spot(pointer);
        let between = Some(RowTarget::Between(RowDrop { copy, ..drop }));
        let near_middle = on.is_some_and(|(_, near)| near);
        let on = on.map(|(row, _)| RowTarget::On(self.keys[row].clone()));
        let (near, far) = match near_middle {
            true => (on, between),
            false => (between, on),
        };
        let aim = |target: RowTarget<K>| aim(&target);
        near.and_then(aim).or_else(|| far.and_then(aim))
    }

    /// The line `at` is on, or the one below its gap.
    fn line_at(&self, at: &RowTarget<K>) -> Option<usize> {
        match at {
            RowTarget::On(key) => {
                let under = self.drag.held.as_ref()?.spot.on.map(|(row, _)| row);
                let row = under
                    .filter(|row| self.keys.get(*row) == Some(key))
                    .or_else(|| self.position(key))?;
                self.layout.position(Item::Row(row))
            }
            RowTarget::Between(drop) => Some(self.layout.gap(drop.place, drop.group)),
        }
    }

    fn aim(&mut self, pointer: Point<Pixels>, at: Option<RowTarget<K>>, cx: &mut Context<Self>) {
        let before = self.drop_target();
        let spot = self.spot(pointer);
        let own = self.drag.held.take().and_then(|held| held.own);
        self.drag.held = Some(Held {
            own,
            pointer,
            spot,
            at,
        });
        if self.drop_target() != before {
            self.changed(cx);
        }
    }

    fn aim_own(&mut self, pointer: Point<Pixels>, copy: bool, cx: &mut Context<Self>) {
        let gaps = |target: &RowTarget<K>| {
            let gap = matches!(target, RowTarget::Between(_));
            gap.then(|| target.clone())
        };
        let at = self.offer(pointer, copy, gaps);
        self.aim(pointer, at, cx);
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
            own: Some(Own {
                keys: keys.clone(),
                set: keys.iter().cloned().collect(),
                positions,
                run,
                window: window.window_handle(),
            }),
            pointer: window.mouse_position(),
            spot: self.spot(window.mouse_position()),
            at: None,
        });
        self.aim_own(window.mouse_position(), copy, cx);
        self.changed(cx);
        keys
    }

    fn track(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag.pressed = false;
            self.cancel_drag(cx);
        } else if self.is_dragging() {
            self.aim_own(event.position, event.modifiers.secondary(cx), cx);
        }
    }

    /// Ctrl went down or up, maybe while the pointer rests.
    pub(super) fn modify(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        if let Some(pointer) = self.drag.held.as_ref().map(|held| held.pointer)
            && self.is_dragging()
        {
            self.aim_own(pointer, modifiers.secondary(cx), cx);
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
        self.aim_own(event.position, event.modifiers.secondary(cx), cx);
        let target = self.drop_target();
        let own = self.drag.held.take().and_then(|held| held.own);
        self.changed(cx);
        let drop = own.zip(target).and_then(|(own, target)| match target {
            RowTarget::Between(drop) => Some((own.keys, drop)),
            RowTarget::On(_) => None,
        });
        (inside, drop)
    }

    /// Takes the frame's bounds and scroll offset. Returns whether a drag waits
    /// near an edge, and whether it has something else under it than when it
    /// was aimed.
    fn settle(&mut self, rows: Bounds<Pixels>, shown: Bounds<Pixels>) -> (bool, bool) {
        (self.drag.rows, self.drag.shown) = (rows, shown);
        self.drag.offset = self.scrolled();
        let waits = self.edge_speed() != 0.;
        if !waits {
            self.drag.tick = None;
        }
        let held = self.drag.held.as_ref();
        let moved = held.is_some_and(|held| held.spot != self.spot(held.pointer));
        (waits, moved)
    }

    /// Zero once the rows are scrolled as far as they go.
    pub(super) fn edge_speed(&self) -> f32 {
        let held = self.drag.held.as_ref().filter(|held| held.at.is_some());
        held.map_or(0., |held| {
            let at = held.pointer.y - self.drag.shown.origin.y;
            let speed = edge_speed(at.as_f32(), self.drag.shown.size.height.as_f32());
            let left = match speed < 0. {
                true => self.scrolled(),
                false => self.furthest() - self.scrolled(),
            };
            if left < 0.5 { 0. } else { speed }
        })
    }

    /// Scrolls towards the edge a drag waits at.
    pub(super) fn step(&mut self, now: Instant, cx: &mut Context<Self>) {
        let last = self.drag.tick.replace(now).unwrap_or(now);
        let dt = now.saturating_duration_since(last).min(LONGEST_STEP);
        let scroll = self.scroll.0.borrow().base_handle.clone();
        let to = self.scrolled() + self.edge_speed() * dt.as_secs_f32();
        scroll.set_offset(point(scroll.offset().x, px(-to)));
        scroll.set_offset(point(scroll.offset().x, px(-self.scrolled())));
        cx.notify();
    }

    fn mark(&self, window: &mut Window) {
        let Some((at, line)) = self.aimed().and_then(|at| Some((at, self.line_at(at)?))) else {
            return;
        };
        let p = palette();
        let rows = self.drag.rows;
        let top = rows.origin.y + px(line as f32 * row_height() - self.drag.offset);
        let place = |y: Pixels, height: f32| {
            Bounds::new(point(rows.origin.x, y), size(rows.size.width, px(height)))
        };
        match at {
            RowTarget::On(_) => {
                let row = place(top, row_height());
                window.paint_quad(fill(row, p.accent.opacity(p.alpha.drop)));
                window.paint_quad(outline(row, p.accent, BorderStyle::Solid));
            }
            RowTarget::Between(_) => {
                let bar = theme::metrics().drop_line;
                let y = (top - px(bar / 2.)).max(top.min(rows.origin.y));
                window.paint_quad(fill(place(y, bar), p.accent));
            }
        }
    }
}

pub(super) fn wire<K: Ord + Clone + 'static, T: 'static>(
    aim: impl Fn(&T, &RowTarget<K>, &App) -> Option<RowTarget<K>> + 'static,
    on_drop: impl Fn(&T, &RowTarget<K>, &mut Window, &mut App) + 'static,
) -> Wire<K> {
    let (aim, on_drop) = (Rc::new(aim), Rc::new(on_drop));
    Box::new(move |rows, state| {
        let (over, dropped) = (state.clone(), state.clone());
        let (aim, aim_again, on_drop) = (aim.clone(), aim.clone(), on_drop.clone());
        rows.on_drag_move::<T>(move |event, _, cx| {
            let table = over.read(cx);
            if table.is_dragging() {
                return;
            }
            let (pointer, copy) = (event.event.position, event.event.modifiers.secondary(cx));
            let at = table.offer(pointer, copy, |target| aim(event.drag(cx), target, cx));
            over.update(cx, |table, cx| table.aim(pointer, at, cx));
        })
        .on_drop::<T>(move |value, window, cx| {
            let (pointer, copy) = (window.mouse_position(), window.modifiers().secondary(cx));
            let again = |target: &RowTarget<K>| aim_again(value, target, cx);
            let target = dropped.read(cx).offer(pointer, copy, again);
            dropped.update(cx, |table, cx| {
                table.drag.held = None;
                table.changed(cx);
            });
            if let Some(target) = target {
                on_drop(value, &target, window, cx);
            }
        })
    })
}

/// Lies over the rows without taking the pointer: follows a drag, scrolls near
/// an edge and paints the mark. It goes after the rows, whose scroll offset is
/// settled by then.
pub(super) fn overlay<K: Ord + Clone + 'static>(
    state: &Entity<TableState<K>>,
    on_drop: Option<DropFn<K>>,
) -> impl IntoElement + use<K> {
    let (measured, state) = (state.clone(), state.clone());
    canvas(
        move |bounds, window, cx| {
            let shown = bounds.intersect(&window.content_mask().bounds);
            let (waits, moved) = measured.update(cx, |table, _| table.settle(bounds, shown));
            if waits {
                window.on_next_frame(move |_, cx| {
                    measured.update(cx, |table, cx| table.step(Instant::now(), cx));
                });
            }
            if moved {
                window.defer(cx, |window, cx| {
                    let still = MouseMoveEvent {
                        position: window.mouse_position(),
                        pressed_button: Some(MouseButton::Left),
                        modifiers: window.modifiers(),
                    };
                    if cx.has_active_drag() {
                        window.dispatch_event(PlatformInput::MouseMove(still), cx);
                    }
                });
            }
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
                if let Some(((keys, at), on_drop)) = drop.zip(on_drop.as_ref()) {
                    on_drop(&keys, at, window, cx);
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// What a dragged row shows at the pointer.
#[derive(Clone)]
pub(super) struct Preview<K> {
    pub label: Option<Label<K>>,
    pub caption: Option<Caption<K>>,
}

pub(super) fn draggable<K: Ord + Clone + 'static>(
    row: Stateful<Div>,
    state: &Entity<TableState<K>>,
    key: K,
    preview: Preview<K>,
) -> Stateful<Div> {
    let state = state.clone();
    row.on_drag(RowDrag(OnceCell::new()), move |drag, grip, window, cx| {
        let keys = state.update(cx, |table, cx| table.begin(&key, window, cx));
        let (state, preview) = (state.clone(), preview.clone());
        cx.new(|_| RowPreview {
            state,
            keys: drag.0.get_or_init(|| keys).clone(),
            grip,
            preview,
        })
    })
}

struct RowPreview<K> {
    state: Entity<TableState<K>>,
    keys: Rc<[K]>,
    /// From the corner of the row the drag started on to the pointer.
    grip: Point<Pixels>,
    preview: Preview<K>,
}

impl<K: Ord + Clone + 'static> Render for RowPreview<K> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        if !state.is_dragging() {
            return Empty.into_any_element();
        }
        let at = match state.drop_target() {
            Some(RowTarget::Between(at)) => Some(at),
            _ => None,
        };
        let label = match &self.preview.label {
            Some(label) => label(&self.keys, cx),
            None => announced(self.keys.len()),
        };
        let caption = self.preview.caption.as_ref();
        let caption = caption.map(|caption| caption(&self.keys, at, cx));
        div()
            .id("row-drag")
            .pl(self.grip.x + px(theme::metrics().s12))
            .pt(self.grip.y + px(theme::metrics().s12))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(theme::metrics().s4))
            .child(drag_chip(label))
            .children(caption.filter(|caption| !caption.is_empty()).map(drag_chip))
            .into_any_element()
    }
}
