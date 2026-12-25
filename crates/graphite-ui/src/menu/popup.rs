//! The popup a [`Menu`] opens in. Kit's popup menu keeps its scroll handle to
//! itself, so this one is drawn here, with Kit's look, keys, submenus and
//! dismissal, around the library's scroll frame.
use super::grid::{self, Cell, Grid};
use super::{Entry, Menu, MenuItem};
use crate::field;
use crate::icons::icon_at;
use crate::scroll::{self, Handle, ScrollbarStyle};
use crate::strings::Text;
use crate::swatch::{self, Step};
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use crate::typing::ContainerKeys;
use gpui_kit::base::actions::{
    Cancel, Confirm, SelectDown, SelectFirst, SelectLast, SelectLeft, SelectRight, SelectUp,
};
use gpui_kit::base::{ElementExt, POPUP_PRIORITY};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, ThemeStyled};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Axis, Bounds, ClickEvent, Context, DismissEvent, Edges, ElementId,
    Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point,
    Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Task, WeakEntity, Window, accesskit::Toggled, anchored, deferred, div, point, px, rems,
};
use std::time::Duration;

const CONTEXT: &str = "GraphiteMenu";

// Kit's popup menu measures, so a menu looks as it did on Kit's popup.
const ITEM_HEIGHT: Pixels = px(26.);
const MAX_WIDTH: Pixels = px(500.);
const EDGE: Pixels = px(4.);
/// A submenu overlaps its parent by this much on the right, twice it on the left.
const OVERLAP: Pixels = px(8.);
/// Longest a row crossed on the way to an open submenu waits to be lit.
const AIM_HOLD: Duration = Duration::from_millis(300);
/// How far the aim triangle's base reaches past each end of the submenu.
const AIM_SLACK: Pixels = px(4.);
/// How far behind the pointer the aim triangle's apex trails, so the 0 to 2 px
/// steps of a fast mouse still give a direction.
const AIM_TRAIL: Pixels = px(8.);

/// A row, and cell in it, entered while aiming at the open submenu.
struct Hold {
    target: Option<(usize, Option<usize>)>,
    _timer: Task<()>,
}

/// The apex after the pointer moved to `to`: kept while within [`AIM_TRAIL`] of it,
/// else drawn in along the line to it.
fn trailed(apex: Point<Pixels>, to: Point<Pixels>) -> Point<Pixels> {
    let behind = apex - to;
    let (dx, dy) = (f32::from(behind.x), f32::from(behind.y));
    let away = dx.hypot(dy);
    let trail = f32::from(AIM_TRAIL);
    if away <= trail {
        apex
    } else {
        to + behind * (trail / away)
    }
}

/// Whether the move `from` to `to` heads for the submenu's near edge: `to`
/// lies in the triangle from `from` to that edge, each end widened.
fn aimed(
    from: Point<Pixels>,
    to: Point<Pixels>,
    submenu: Bounds<Pixels>,
    opens_left: bool,
) -> bool {
    let edge = if opens_left {
        submenu.right()
    } else {
        submenu.left()
    };
    let (a, b) = (
        point(edge, submenu.top() - AIM_SLACK),
        point(edge, submenu.bottom() + AIM_SLACK),
    );
    let side = |p: Point<Pixels>, q: Point<Pixels>| {
        f32::from(q.x - p.x) * f32::from(to.y - p.y) - f32::from(q.y - p.y) * f32::from(to.x - p.x)
    };
    let sides = [side(from, a), side(a, b), side(b, from)];
    to != from && !(sides.iter().any(|d| *d < 0.) && sides.iter().any(|d| *d > 0.))
}

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("up", SelectUp, Some(CONTEXT)),
        KeyBinding::new("down", SelectDown, Some(CONTEXT)),
        KeyBinding::new("left", SelectLeft, Some(CONTEXT)),
        KeyBinding::new("right", SelectRight, Some(CONTEXT)),
        KeyBinding::new("home", SelectFirst, Some(CONTEXT)),
        KeyBinding::new("end", SelectLast, Some(CONTEXT)),
        KeyBinding::new("enter", Confirm { secondary: false }, Some(CONTEXT)),
        KeyBinding::new("escape", Cancel, Some(CONTEXT)),
    ]);
}

enum Row {
    Item(MenuItem),
    Separator,
    Label(SharedString),
    Submenu(MenuItem, Entity<MenuPopup>),
    Grid(Grid),
}

impl Row {
    fn enabled(&self) -> bool {
        match self {
            Row::Item(item) | Row::Submenu(item, _) => !item.disabled,
            Row::Grid(_) => true,
            _ => false,
        }
    }
}

/// An open [`Menu`]: emits [`DismissEvent`] when it closes, after handing
/// focus back.
pub(crate) struct MenuPopup {
    focus: FocusHandle,
    rows: Vec<Row>,
    highlighted: Option<usize>,
    /// The cell lit in a grid row, when that row is the lit one.
    cell: Option<usize>,
    scroll: ScrollHandle,
    scrollbar: ScrollbarStyle,
    max_height: Option<f32>,
    parent: Option<WeakEntity<Self>>,
    restore: Option<FocusHandle>,
    bounds: Bounds<Pixels>,
    /// The apex of the aim triangle: a point [`AIM_TRAIL`] behind the pointer.
    pointer: Option<Point<Pixels>>,
    hold: Option<Hold>,
    /// The corner submenus hang from and their offset from this menu.
    submenu_at: (gpui_kit::Anchor, Pixels),
    /// Each level paints over the one that opened it.
    priority: usize,
    /// Drawn once laid out, so a gutter that only an overflow needs is
    /// measured before the menu is seen.
    shown: bool,
    search: Option<Entity<InputState>>,
    query: String,
    _search: Option<Subscription>,
}

impl EventEmitter<DismissEvent> for MenuPopup {}

impl Focusable for MenuPopup {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl MenuPopup {
    /// Closing hands focus to `restore`, or else to what has it now.
    pub(crate) fn build(
        menu: Menu,
        restore: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let restore = restore.or_else(|| window.focused(cx));
        let filter = menu.filter;
        let popup = cx.new(|cx| Self::new(menu, restore, None, POPUP_PRIORITY, cx));
        if filter {
            let search = cx.new(|cx| InputState::new(window, cx).placeholder(Text::Search.get()));
            let focus = search.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            popup.update(cx, |this, cx| {
                let watch = cx.subscribe(&search, |this, state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.query = state.read(cx).value().to_string();
                        this.highlighted = this.enabled().first().copied();
                        cx.notify();
                    }
                });
                this._search = Some(watch);
                this.search = Some(search);
            });
        }
        popup
    }

    fn new(
        menu: Menu,
        restore: Option<FocusHandle>,
        parent: Option<WeakEntity<Self>>,
        priority: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let mut rows: Vec<Row> = Vec::new();
        for entry in menu.entries {
            rows.push(match entry {
                Entry::Separator if matches!(rows.last(), None | Some(Row::Separator)) => continue,
                Entry::Separator => Row::Separator,
                Entry::Item(item) => Row::Item(item),
                Entry::Label(label) => Row::Label(label),
                Entry::Grid(grid) => Row::Grid(grid),
                Entry::Submenu(head, mut sub) => {
                    if sub.scrollbar == ScrollbarStyle::default() {
                        sub.scrollbar = menu.scrollbar;
                    }
                    let (restore, this) = (restore.clone(), Some(this.clone()));
                    let sub = cx.new(|cx| Self::new(sub, restore, this, priority + 1, cx));
                    Row::Submenu(head, sub)
                }
            });
        }
        if matches!(rows.last(), Some(Row::Separator)) {
            rows.pop();
        }
        Self {
            focus: cx.focus_handle(),
            rows,
            highlighted: None,
            cell: None,
            scroll: ScrollHandle::new(),
            scrollbar: menu.scrollbar,
            max_height: menu.max_height,
            parent,
            restore,
            bounds: Bounds::default(),
            pointer: None,
            hold: None,
            submenu_at: (gpui_kit::Anchor::TopLeft, px(0.)),
            priority,
            shown: false,
            search: None,
            query: String::new(),
            _search: None,
        }
    }

    /// A menu with no entries, which openers leave closed.
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub(crate) fn searching(&self) -> bool {
        self.search.is_some()
    }

    fn kept(&self, at: usize) -> bool {
        if self.query.is_empty() {
            return true;
        }
        let query = self.query.to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&query);
        matches!(&self.rows[at], Row::Item(item)
            if has(&item.label) || item.detail.as_ref().is_some_and(|detail| has(detail)))
    }

    fn enabled(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(at, row)| self.kept(*at) && row.enabled())
            .map(|(at, _)| at)
            .collect()
    }

    /// Lights row `at` from the keyboard and scrolls it into view.
    fn highlight(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        if let Some(row) = at
            && self.highlighted != at
        {
            self.highlighted = at;
            self.cell = matches!(self.rows[row], Row::Grid(_)).then_some(0);
            let kept = (0..row).filter(|at| self.kept(*at)).count();
            self.scroll.scroll_to_item(kept);
            cx.notify();
        }
    }

    /// The next enabled row down or up, wrapping round.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.release(cx);
        if self.step_in_grid(if down { "down" } else { "up" }, cx) {
            return;
        }
        let enabled = self.enabled();
        let next = match (down, self.highlighted) {
            (true, at) => enabled.iter().find(|row| at.is_none_or(|at| **row > at)),
            (false, at) => enabled
                .iter()
                .rev()
                .find(|row| at.is_some_and(|at| **row < at)),
        };
        let wrapped = if down {
            enabled.first()
        } else {
            enabled.last()
        };
        self.highlight(next.or(wrapped).copied(), cx);
        // Coming up into a grid lands on its last row.
        if !down && let Some(Row::Grid(grid)) = self.highlighted.and_then(|at| self.rows.get(at)) {
            self.cell = Some((grid.cells.len() - 1) / grid.columns * grid.columns);
        }
    }

    /// Moves the cell light inside the lit grid row; false at its edge.
    fn step_in_grid(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(Row::Grid(grid)) = self.highlighted.and_then(|at| self.rows.get(at)) else {
            return false;
        };
        let step = swatch::step(key, self.cell, grid.columns, grid.cells.len());
        let Some(Step::To(to)) = step else {
            return false;
        };
        self.cell = Some(to);
        cx.notify();
        true
    }

    /// A key hint picks its swatch whatever is lit.
    fn hint(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let found =
            self.rows
                .iter()
                .enumerate()
                .find_map(|(at, row)| match row {
                    Row::Grid(grid) => swatch::hinted(key, grid.cells.iter().map(Cell::hint))
                        .map(|cell| (at, cell)),
                    _ => None,
                });
        if let Some((at, cell)) = found {
            cx.stop_propagation();
            (self.highlighted, self.cell) = (Some(at), Some(cell));
            self.activate(&ClickEvent::default(), window, cx);
        }
    }

    fn end(&mut self, last: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.release(cx);
        let enabled = self.enabled();
        let at = if last {
            enabled.last()
        } else {
            enabled.first()
        };
        self.highlight(at.copied(), cx);
    }

    fn submenu(&self) -> Option<Entity<Self>> {
        match self.highlighted.and_then(|at| self.rows.get(at)) {
            Some(Row::Submenu(_, menu)) => Some(menu.clone()),
            _ => None,
        }
    }

    /// Moves focus into the lit submenu with its first entry lit.
    fn enter_submenu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(submenu) = self.submenu() else {
            return false;
        };
        submenu.update(cx, |submenu, cx| {
            submenu.highlighted = None;
            let first = submenu.enabled().first().copied();
            submenu.highlight(first, cx);
            submenu.focus.focus(window, cx);
        });
        cx.notify();
        true
    }

    fn opens_left(&self) -> bool {
        use gpui_kit::Anchor::{BottomRight, TopRight};
        matches!(self.submenu_at.0, TopRight | BottomRight)
    }

    /// Left and Right: into a submenu, back to the parent, or on to a menu
    /// bar when this is a top-level menu.
    fn sideways(&mut self, right: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.release(cx);
        if self.step_in_grid(if right { "right" } else { "left" }, cx) {
            return cx.stop_propagation();
        }
        if right != self.opens_left() && self.enter_submenu(window, cx) {
            return;
        }
        match self.parent.as_ref().and_then(WeakEntity::upgrade) {
            Some(parent) => {
                if right == parent.read(cx).opens_left() {
                    self.highlighted = None;
                    parent.update(cx, |parent, cx| {
                        parent.focus.focus(window, cx);
                        cx.notify();
                    });
                    cx.notify();
                }
            }
            None => cx.propagate(),
        }
    }

    fn activate(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.release(cx);
        match self.highlighted.and_then(|at| self.rows.get(at)) {
            Some(Row::Item(item)) if !item.disabled => {
                if let Some(on_click) = item.on_click.clone() {
                    on_click(event, window, cx);
                }
                self.dismiss(window, cx);
            }
            Some(Row::Submenu(item, _)) if !item.disabled => {
                self.enter_submenu(window, cx);
            }
            Some(Row::Grid(grid)) => {
                let click = self.cell.and_then(|at| grid.cells.get(at));
                if let Some(click) = click.and_then(Cell::on_click) {
                    click(event, window, cx);
                    self.dismiss(window, cx);
                }
            }
            _ => {}
        }
    }

    /// Closes this menu and every menu that opened it.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.highlighted = None;
        self.hold = None;
        cx.emit(DismissEvent);
        // A click handler that moved focus on, such as into a dialog, keeps it.
        let moved_on = window.focused(cx).is_some() && !self.focus.contains_focused(window, cx);
        if !moved_on && let Some(restore) = &self.restore {
            restore.focus(window, cx);
        }
        if let Some(parent) = self.parent.clone() {
            parent
                .update(cx, |parent, cx| parent.dismiss(window, cx))
                .ok();
        }
    }

    fn mouse_down_out(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parent = self.parent.as_ref().and_then(WeakEntity::upgrade);
        let in_parent =
            parent.is_some_and(|parent| parent.read(cx).bounds.contains(&event.position));
        // An open submenu handles the press, or its own entry would close first.
        if !in_parent && self.submenu().is_none() {
            self.dismiss(window, cx);
        }
    }

    fn hovered(&mut self, at: usize, hovered: bool, window: &mut Window, cx: &mut Context<Self>) {
        if hovered {
            self.enter(at, None, window, cx);
        } else {
            self.leave((at, None));
            if self.highlighted == Some(at)
                && !matches!(self.rows[at], Row::Submenu(..))
                // A key press ends hover under a still pointer; keep the light so
                // the next arrow moves on from it.
                && !window.last_input_was_keyboard()
            {
                self.highlighted = None;
            }
        }
        cx.notify();
    }

    fn hovered_cell(
        &mut self,
        at: usize,
        cell: usize,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if hovered {
            self.enter(at, Some(cell), window, cx);
        } else {
            self.leave((at, Some(cell)));
            if (self.highlighted, self.cell) == (Some(at), Some(cell))
                && !window.last_input_was_keyboard()
            {
                (self.highlighted, self.cell) = (None, None);
            }
        }
        cx.notify();
    }

    /// The pointer entered a row or cell: light it, unless it is on its way
    /// to the open submenu, which then waits [`AIM_HOLD`] at most.
    fn enter(
        &mut self,
        at: usize,
        cell: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let aiming = self.highlighted != Some(at)
            && self
                .submenu()
                .zip(self.pointer)
                .is_some_and(|(submenu, from)| {
                    let bounds = submenu.read(cx).bounds;
                    aimed(from, window.mouse_position(), bounds, self.opens_left())
                });
        if !aiming {
            self.hold = None;
            return self.light(at, cell, window, cx);
        }
        match &mut self.hold {
            Some(hold) => hold.target = Some((at, cell)),
            None => {
                let timer = cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(AIM_HOLD).await;
                    this.update_in(cx, |menu, window, cx| {
                        if let Some(Hold {
                            target: Some((at, cell)),
                            ..
                        }) = menu.hold.take()
                        {
                            menu.light(at, cell, window, cx);
                        }
                        cx.notify();
                    })
                    .ok();
                });
                self.hold = Some(Hold {
                    target: Some((at, cell)),
                    _timer: timer,
                });
            }
        }
    }

    fn light(
        &mut self,
        at: usize,
        cell: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Pointing elsewhere closes the open submenu; take back the focus
        // the keyboard may have moved into it.
        if self.highlighted != Some(at)
            && self
                .submenu()
                .is_some_and(|submenu| submenu.focus_handle(cx).contains_focused(window, cx))
        {
            self.focus.focus(window, cx);
        }
        self.highlighted = Some(at);
        self.cell = cell.or(self.cell);
    }

    /// The pointer left a held row or cell: nothing is left to light.
    fn leave(&mut self, target: (usize, Option<usize>)) {
        if let Some(hold) = &mut self.hold
            && hold.target == Some(target)
        {
            hold.target = None;
        }
    }

    /// Ends the hold here and in every menu that opened this one: the pointer
    /// reached the submenu or a key took over.
    fn release(&mut self, cx: &mut Context<Self>) {
        if self.hold.take().is_some() {
            cx.notify();
        }
        if let Some(parent) = self.parent.as_ref().and_then(WeakEntity::upgrade) {
            parent.update(cx, |parent, cx| parent.release(cx));
        }
    }

    /// Opens submenus to the right unless they would run past the window.
    fn place_submenus(&mut self, window: &Window, cx: &App) {
        use gpui_kit::Anchor::{TopLeft, TopRight};
        let bounds = self.bounds;
        let width = self
            .submenu()
            .map(|submenu| submenu.read(cx).bounds.size.width)
            .filter(|width| *width > px(0.))
            .unwrap_or(bounds.size.width);
        let (anchor, left) = if bounds.right() + width > window.viewport_size().width {
            (TopRight, -OVERLAP * 2.)
        } else {
            (TopLeft, bounds.size.width - OVERLAP)
        };
        let low = bounds.bottom() > window.bounds().size.height;
        let anchor = if low {
            anchor.other_side_along(Axis::Vertical)
        } else {
            anchor
        };
        self.submenu_at = (anchor, left);
    }

    fn grid_row(&self, at: usize, grid: &Grid, cx: &mut Context<Self>) -> AnyElement {
        let lit = (self.highlighted == Some(at))
            .then_some(self.cell)
            .flatten();
        let mut rows = Vec::new();
        for (r, cells) in grid.cells.chunks(grid.columns).enumerate() {
            let mut row = text::row().flex_none().gap(px(0.));
            for (c, cell) in cells.iter().enumerate() {
                let at_cell = r * grid.columns + c;
                let id = ElementId::from((ElementId::from(at), format!("cell-{at_cell}")));
                let click = cx.listener(move |menu, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    window.prevent_default();
                    (menu.highlighted, menu.cell) = (Some(at), Some(at_cell));
                    menu.activate(event, window, cx);
                });
                let hover = cx.listener(move |menu, hovered: &bool, window, cx| {
                    menu.hovered_cell(at, at_cell, *hovered, window, cx)
                });
                let cursor = lit == Some(at_cell);
                row = row.child(match cell {
                    Cell::Swatch(swatch, _) => swatch
                        .clone()
                        .id(id)
                        .lit(cursor)
                        .on_click(click)
                        .on_hover(hover)
                        .into_any_element(),
                    Cell::Tile(item) => grid::tile(ElementId::from(at), item, cursor, click, hover),
                });
            }
            rows.push(row);
        }
        text::column().flex_none().children(rows).into_any_element()
    }

    fn row(&self, at: usize, icons: bool, marked_any: bool, cx: &mut Context<Self>) -> AnyElement {
        let (p, m) = (palette(), theme::metrics());
        let row = &self.rows[at];
        if let Row::Separator = row {
            return div()
                .flex_none()
                .my_0p5()
                .mx_neg_1()
                .border_b(px(2.))
                .border_color(p.border)
                .into_any_element();
        }
        if let Row::Grid(grid) = row {
            return self.grid_row(at, grid, cx);
        }
        let lit = self.highlighted == Some(at);
        let enabled = row.enabled();
        // The row crossed on the way to a submenu is not lit by the pointer.
        let held = self.hold.is_some();
        let slot = |glyph: Option<SharedString>, checked: bool, marked: bool, color| {
            icons.then(|| {
                let icon = match glyph {
                    Some(path) => {
                        icon_at(path, m.icon_sm).when_some(color, |icon, c| icon.text_color(c))
                    }
                    None if checked => Icon::new(IconName::Check),
                    None => Icon::empty(),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(m.s8))
                    .child(icon.xsmall())
                    .children(marked_any.then(|| {
                        div().w(px(m.icon_sm)).flex().justify_center().children(
                            marked.then(|| div().size(px(m.s8)).rounded_full().bg(p.accent)),
                        )
                    }))
            })
        };
        let base = div()
            .id(at)
            .role(Role::MenuItem)
            .aria_selected(lit)
            .relative()
            // Full height even where the menu is capped and scrolls.
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap_x_1()
            .px_2()
            .text_sm()
            .text_color(p.text)
            .rounded(cx.theme().radius.min(px(8.)))
            .when(enabled, |this| {
                this.hover(|style| if held { style } else { style.bg(p.hover) })
                    .when(lit, |this| this.bg(p.hover))
                    .on_hover(cx.listener(move |menu, hovered: &bool, window, cx| {
                        menu.hovered(at, *hovered, window, cx)
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |menu, event, window, cx| {
                        cx.stop_propagation();
                        window.prevent_default();
                        menu.highlighted = Some(at);
                        menu.activate(event, window, cx);
                    }))
            })
            .when(!enabled, |this| this.text_color(p.muted));
        match row {
            Row::Separator | Row::Grid(_) => unreachable!(),
            Row::Label(label) => base
                .aria_label(label.clone())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_x_1()
                        .children(slot(None, false, false, None))
                        .child(div().flex_1().child(label.clone())),
                )
                .into_any_element(),
            Row::Item(item) => {
                let color = item.danger.then_some(p.danger.text);
                let line = text::row()
                    .flex_1()
                    .justify_between()
                    .gap(px(m.s16))
                    .child(
                        text::body(item.label.clone())
                            .when_some(color, |this, c| this.text_color(c)),
                    )
                    .children(item.shortcut.clone().map(|keys| text::small(keys).faint()));
                let label = text::column().flex_1().gap(px(m.s2)).child(line).children(
                    item.detail.clone().map(|detail| {
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(text::small(detail).faint())
                    }),
                );
                base.aria_label(item.label.clone())
                    .when(item.checked, |this| this.aria_toggled(Toggled::True))
                    .when(item.detail.is_none(), |this| this.h(ITEM_HEIGHT))
                    .children(slot(item.glyph.clone(), item.checked, item.marked, color))
                    .child(label)
                    .into_any_element()
            }
            Row::Submenu(head, submenu) => base
                .aria_label(head.label.clone())
                .aria_expanded(lit)
                .h(ITEM_HEIGHT)
                .children(slot(head.glyph.clone(), false, false, None))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(head.label.clone())
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .xsmall()
                                .text_color(p.muted),
                        ),
                )
                .when(lit, |this| {
                    let (anchor, left) = self.submenu_at;
                    let low = matches!(
                        anchor,
                        gpui_kit::Anchor::BottomLeft | gpui_kit::Anchor::BottomRight
                    );
                    this.child(
                        deferred(
                            anchored()
                                .anchor(anchor)
                                .child(
                                    div()
                                        .id("submenu")
                                        .occlude()
                                        .when(low, |this| this.bottom_0())
                                        .when(!low, |this| this.top_neg_1())
                                        .left(left)
                                        .child(submenu.clone()),
                                )
                                .snap_to_window_with_margin(Edges::all(EDGE)),
                        )
                        .with_priority(self.priority + 1),
                    )
                })
                .into_any_element(),
        }
    }
}

impl Render for MenuPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.place_submenus(window, cx);
        let icons = self.rows.iter().any(|row| match row {
            Row::Item(item) => item.glyph.is_some() || item.checked || item.marked,
            Row::Submenu(head, _) => head.glyph.is_some(),
            _ => false,
        });
        let marked = self
            .rows
            .iter()
            .any(|row| matches!(row, Row::Item(item) if item.marked));
        let room = window.viewport_size().height - EDGE * 2.;
        let max_height = self
            .max_height
            .map_or(room, |height| px(height * theme::spec().ui_scale).min(room));
        let mut rows: Vec<AnyElement> = (0..self.rows.len())
            .filter(|at| self.kept(*at))
            .map(|at| self.row(at, icons, marked, cx))
            .collect();
        if rows.is_empty() && !self.query.is_empty() {
            rows.push(
                div()
                    .h(ITEM_HEIGHT)
                    .flex()
                    .items_center()
                    .px_2()
                    .text_sm()
                    .text_color(palette().muted)
                    .child(Text::NoMatches.get())
                    .into_any_element(),
            );
        }
        let items = div()
            .id("items")
            .flex()
            .flex_col()
            .p_1()
            .gap_y_0p5()
            .min_w(rems(8.))
            .max_w(MAX_WIDTH)
            .max_h(max_height)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        let view = cx.entity();
        div()
            .id("popup-menu")
            .role(Role::Menu)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|menu, _: &SelectUp, _, cx| menu.step(false, cx)))
            .on_action(cx.listener(|menu, _: &SelectDown, _, cx| menu.step(true, cx)))
            .on_action(cx.listener(|menu, _: &SelectFirst, _, cx| menu.end(false, cx)))
            .on_action(cx.listener(|menu, _: &SelectLast, _, cx| menu.end(true, cx)))
            .on_action(
                cx.listener(|menu, _: &SelectLeft, window, cx| menu.sideways(false, window, cx)),
            )
            .on_action(
                cx.listener(|menu, _: &SelectRight, window, cx| menu.sideways(true, window, cx)),
            )
            .on_action(cx.listener(|menu, _: &Confirm, window, cx| {
                menu.activate(&ClickEvent::default(), window, cx)
            }))
            .on_action(cx.listener(|menu, _: &Cancel, window, cx| menu.dismiss(window, cx)))
            .on_container_key(
                cx.listener(|menu, event: &KeyDownEvent, window, cx| menu.hint(event, window, cx)),
            )
            .on_mouse_down_out(cx.listener(Self::mouse_down_out))
            .on_mouse_move(cx.listener(|menu, event: &MouseMoveEvent, _, _| {
                let at = event.position;
                menu.pointer = Some(menu.pointer.map_or(at, |apex| trailed(apex, at)));
            }))
            .on_hover(cx.listener(|menu, hovered: &bool, _, cx| {
                // Moves outside the menu are not tracked, so the apex would go stale.
                if !*hovered {
                    menu.pointer = None;
                }
                let parent = menu.parent.as_ref().and_then(WeakEntity::upgrade);
                if *hovered && let Some(parent) = parent {
                    parent.update(cx, |parent, cx| parent.release(cx));
                }
            }))
            .flex()
            .flex_col()
            .popover_style(cx)
            .relative()
            .occlude()
            .when(!self.shown, |this| this.opacity(0.))
            .children(
                self.search
                    .as_ref()
                    .map(|state| div().flex_none().p_1().child(field::search_field(state))),
            )
            .child(scroll::frame(
                "menu-scroll",
                self.scrollbar,
                items,
                Some(Handle::new(&self.scroll)),
                None,
            ))
            .on_prepaint(move |bounds, _, cx| {
                view.update(cx, |menu, cx| {
                    let resized = menu.bounds.size.width != bounds.size.width;
                    menu.bounds = bounds;
                    if !std::mem::replace(&mut menu.shown, true) {
                        cx.notify();
                    }
                    // The parent places this submenu by its width.
                    if resized
                        && let Some(parent) = menu.parent.as_ref().and_then(WeakEntity::upgrade)
                    {
                        parent.update(cx, |_, cx| cx.notify());
                    }
                });
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::cell::Cell;
    use std::rc::Rc;

    #[derive(Clone, Copy)]
    enum Goal {
        Entry,
        Below,
        Paste,
        Other,
    }

    /// Lays a popup out at its own size, as the anchored layer does.
    struct Host(Entity<MenuPopup>);

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().items_start().child(self.0.clone())
        }
    }

    /// `menu` open, focused and drawn.
    fn open(menu: Menu, cx: &mut TestAppContext) -> (Entity<MenuPopup>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let (host, cx) = cx.add_window_view(|_, cx| {
            Host(cx.new(|cx| MenuPopup::new(menu, None, None, POPUP_PRIORITY, cx)))
        });
        let popup = host.read_with(cx, |host, _| host.0.clone());
        cx.update(|window, cx| popup.read(cx).focus.clone().focus(window, cx));
        // An `Auto` gutter follows the overflow the frame before measured.
        for _ in 0..2 {
            popup.update(cx, |_, cx| cx.notify());
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
        (popup, cx)
    }

    /// `count` entries, the second disabled.
    fn rows(count: usize) -> Menu {
        (0..count).fold(Menu::new(), |menu, at| {
            menu.item(MenuItem::new(format!("Sheet {at}")).disabled(at == 1))
        })
    }

    #[gpui_kit::test]
    fn keys_move_the_light_and_keep_it_in_view(cx: &mut TestAppContext) {
        let down = |times| vec!["down"; times];
        for (name, keys, expected) in [
            ("down lights the first", down(1), 0),
            ("a disabled entry is skipped", down(2), 2),
            ("down far scrolls", down(30), 30),
            ("up from nothing wraps to the last", vec!["up"], 39),
            (
                "down from the last wraps to the first",
                vec!["end", "down"],
                0,
            ),
            ("end then home", vec!["end", "home"], 0),
        ] {
            let (popup, cx) = open(rows(40).max_height(120.), cx);
            for key in keys {
                cx.simulate_keystrokes(key);
            }
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let (lit, viewport, row) = popup.read_with(cx, |popup, _| {
                let lit = popup.highlighted;
                // Laid out unscrolled; the offset moves it.
                let row = lit
                    .and_then(|at| popup.scroll.bounds_for_item(at))
                    .map(|row| Bounds::new(row.origin + popup.scroll.offset(), row.size));
                (lit, popup.scroll.bounds(), row)
            });
            assert_eq!(lit, Some(expected), "{name}");
            let row = row.expect("the lit row is laid out");
            assert!(
                row.top() >= viewport.top() && row.bottom() <= viewport.bottom(),
                "{name}: {row:?} lies in {viewport:?}"
            );
        }
    }

    #[gpui_kit::test]
    fn hovering_a_submenu_entry_opens_it_for_a_click(cx: &mut TestAppContext) {
        use gpui_kit::Modifiers;
        let picked = Rc::new(Cell::new(false));
        let paste = {
            let picked = picked.clone();
            MenuItem::new("Paste").on_click(move |_, _, _| picked.set(true))
        };
        let menu = Menu::new()
            .item(MenuItem::new("Copy"))
            .submenu(MenuItem::new("More"), Menu::new().item(paste));
        let (popup, cx) = open(menu, cx);
        let middle = |menu: &MenuPopup, at| {
            let row = menu
                .scroll
                .bounds_for_item(at)
                .expect("the row is laid out");
            row.center() + menu.scroll.offset()
        };
        let at = popup.read_with(cx, |popup, _| middle(popup, 1));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let submenu = popup.read_with(cx, |popup, _| match &popup.rows[1] {
            Row::Submenu(_, submenu) => submenu.clone(),
            _ => unreachable!("the second row opens the submenu"),
        });
        assert_eq!(popup.read_with(cx, |popup, _| popup.highlighted), Some(1));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let at = submenu.read_with(cx, |submenu, _| middle(submenu, 0));
        cx.simulate_click(at, Modifiers::default());
        assert!(picked.get(), "a click in the submenu runs its entry");
    }

    #[test]
    fn aim_is_a_triangle_from_the_last_point_to_the_near_edge() {
        let at = |x, y| point(px(x), px(y));
        // A submenu 80 wide and 100 tall, its near edge at x = 120.
        let submenu = Bounds::new(at(120., 40.), gpui_kit::size(px(80.), px(100.)));
        let from = at(100., 50.);
        for (name, to, aimed_at) in [
            ("diagonal to the lower near corner", at(110., 90.), true),
            ("diagonal to the upper near corner", at(110., 45.), true),
            ("straight down", at(100., 70.), false),
            ("away from the submenu", at(90., 50.), false),
            ("no movement", from, false),
        ] {
            for opens_left in [false, true] {
                // The mirror about x = 110 puts the submenu on the left.
                let flip = |p: Point<Pixels>| {
                    if opens_left {
                        at(220. - f32::from(p.x), f32::from(p.y))
                    } else {
                        p
                    }
                };
                let bounds = if opens_left {
                    Bounds::new(at(20., 40.), submenu.size)
                } else {
                    submenu
                };
                assert_eq!(
                    aimed(flip(from), flip(to), bounds, opens_left),
                    aimed_at,
                    "{name}, opens left: {opens_left}"
                );
            }
        }
    }

    #[test]
    fn a_fast_mouse_in_one_pixel_steps_still_aims() {
        let at = |x, y| point(px(x), px(y));
        let submenu = Bounds::new(at(120., 40.), gpui_kit::size(px(80.), px(100.)));
        // The apex is read before the move that follows, as a row's hover is.
        for (name, steps, aimed_at) in [
            (
                "steep diagonal to the lower near corner",
                &[(0., 1.), (0., 1.), (1., 1.)][..],
                true,
            ),
            (
                "shallow diagonal to the upper near corner",
                &[(1., 0.), (1., 0.), (1., -1.)],
                true,
            ),
            ("straight down", &[(0., 1.)], false),
            ("away from the submenu", &[(-1., 0.)], false),
        ] {
            let (mut now, mut apex) = (at(100., 50.), None);
            for (count, (dx, dy)) in steps.iter().cycle().take(18).enumerate() {
                now = at(f32::from(now.x) + dx, f32::from(now.y) + dy);
                if count >= 8 {
                    let hit = apex.is_some_and(|apex| aimed(apex, now, submenu, false));
                    assert_eq!(hit, aimed_at, "{name}, step {count}");
                }
                apex = Some(apex.map_or(now, |apex| trailed(apex, now)));
            }
        }
    }

    #[gpui_kit::test]
    fn crossing_a_row_on_the_way_to_a_submenu_holds_it_open(cx: &mut TestAppContext) {
        use gpui_kit::Modifiers;
        let picked = Rc::new(Cell::new(false));
        let third = {
            let picked = picked.clone();
            MenuItem::new("Three").on_click(move |_, _, _| picked.set(true))
        };
        let more = Menu::new()
            .item(MenuItem::new("One"))
            .item(MenuItem::new("Two"))
            .item(third);
        // Copy, More >, Paste, Other >: rows 0 to 3.
        let menu = || {
            Menu::new()
                .item(MenuItem::new("Copy"))
                .submenu(MenuItem::new("More"), more.clone())
                .item(MenuItem::new("Paste"))
                .submenu(
                    MenuItem::new("Other"),
                    Menu::new().item(MenuItem::new("Four")),
                )
        };
        let middle = |menu: &MenuPopup, at| {
            let row = menu
                .scroll
                .bounds_for_item(at)
                .expect("the row is laid out");
            row.center() + menu.scroll.offset()
        };
        let draw = |cx: &mut VisualTestContext| cx.update(|window, cx| window.draw(cx).clear(cx));
        // (name, where the pointer walks to, key, lit after the walk, lit after 300 ms)
        for (name, goal, key, walked, rested) in [
            (
                "diagonal across Paste to the third entry",
                Goal::Entry,
                None,
                Some(1),
                Some(1),
            ),
            (
                "straight down onto Paste",
                Goal::Below,
                None,
                Some(2),
                Some(2),
            ),
            ("resting on Paste", Goal::Paste, None, Some(1), Some(2)),
            ("resting on Other", Goal::Other, None, Some(1), Some(3)),
            (
                "a key during the hold",
                Goal::Other,
                Some("down"),
                Some(2),
                Some(2),
            ),
        ] {
            picked.set(false);
            let (popup, cx) = open(menu(), cx);
            let head = popup.read_with(cx, |popup, _| middle(popup, 1));
            cx.simulate_mouse_move(head, None, Modifiers::default());
            draw(cx);
            draw(cx);
            let (submenu, left) = popup.read_with(cx, |popup, cx| match &popup.rows[1] {
                Row::Submenu(_, submenu) => (submenu.clone(), submenu.read(cx).bounds.left()),
                _ => unreachable!("the second row opens a submenu"),
            });
            let row =
                |at| popup.read_with(cx, |popup, _| popup.scroll.bounds_for_item(at).unwrap());
            let (paste, other) = (row(2), row(3));
            let near = left - px(14.);
            // The last leg is a long flat run into Other's top edge, so it still
            // heads for the submenu's near edge, which ends just below it.
            let route = match goal {
                Goal::Entry => vec![submenu.read_with(cx, |submenu, _| middle(submenu, 2))],
                Goal::Below => vec![point(head.x, paste.center().y)],
                Goal::Paste => vec![point(near, paste.center().y)],
                Goal::Other => vec![
                    point(near, paste.center().y),
                    point(paste.left() + px(6.), other.top() - px(0.5)),
                    point(near + px(5.), other.top() + px(0.75)),
                ],
            };
            let mut from = head;
            for to in route.iter().copied() {
                for step in 1..=8 {
                    let at = from + (to - from) * (step as f32 / 8.);
                    cx.simulate_mouse_move(at, None, Modifiers::default());
                    draw(cx);
                }
                from = to;
            }
            if let Some(key) = key {
                cx.simulate_keystrokes(key);
            }
            assert_eq!(
                popup.read_with(cx, |popup, _| popup.highlighted),
                walked,
                "{name}: walking"
            );
            cx.executor().advance_clock(AIM_HOLD);
            cx.run_until_parked();
            assert_eq!(
                popup.read_with(cx, |popup, _| popup.highlighted),
                rested,
                "{name}: resting"
            );
            if matches!(goal, Goal::Entry) {
                cx.simulate_click(from, Modifiers::default());
                assert!(picked.get(), "{name}: the click runs the entry");
            }
        }
    }

    #[gpui_kit::test]
    fn coming_back_from_a_submenu_lights_the_row_at_once(cx: &mut TestAppContext) {
        use gpui_kit::Modifiers;
        let menu = Menu::new()
            .item(MenuItem::new("Copy"))
            .submenu(
                MenuItem::new("More"),
                Menu::new()
                    .item(MenuItem::new("One"))
                    .item(MenuItem::new("Two")),
            )
            .item(MenuItem::new("Paste"));
        let (popup, cx) = open(menu, cx);
        let middle = |menu: &MenuPopup, at| {
            let row = menu
                .scroll
                .bounds_for_item(at)
                .expect("the row is laid out");
            row.center() + menu.scroll.offset()
        };
        let draw = |cx: &mut VisualTestContext| cx.update(|window, cx| window.draw(cx).clear(cx));
        let go = |cx: &mut VisualTestContext, to| {
            cx.simulate_mouse_move(to, None, Modifiers::default());
            draw(cx);
        };
        let head = popup.read_with(cx, |popup, _| middle(popup, 1));
        go(cx, head);
        draw(cx);
        let (submenu, left) = popup.read_with(cx, |popup, cx| match &popup.rows[1] {
            Row::Submenu(_, submenu) => (submenu.clone(), submenu.read(cx).bounds.left()),
            _ => unreachable!("the second row opens a submenu"),
        });
        let paste = popup.read_with(cx, |popup, _| middle(popup, 2));
        // Ends the walk in the parent low and close to the submenu, then goes in.
        for at in [
            point(left - px(14.), paste.y),
            point(left - px(4.), paste.y),
        ] {
            go(cx, at);
        }
        let inside = submenu.read_with(cx, |submenu, _| middle(submenu, 1));
        go(cx, inside);
        go(cx, point(left - px(9.), paste.y));
        assert_eq!(popup.read_with(cx, |popup, _| popup.highlighted), Some(2));
        assert!(popup.read_with(cx, |popup, _| popup.hold.is_none()));
        assert!(popup.read_with(cx, |popup, _| popup.submenu().is_none()));
    }

    #[gpui_kit::test]
    fn a_classic_bar_takes_a_gutter_beside_the_entries(cx: &mut TestAppContext) {
        use crate::ScrollbarExt;
        for (name, menu, gutter) in [
            ("overlaid", rows(40).max_height(120.), 0.),
            (
                "classic",
                rows(40).max_height(120.).classic_scrollbar(),
                12.,
            ),
            (
                "classic but short",
                rows(3).max_height(120.).classic_scrollbar(),
                0.,
            ),
        ] {
            let (popup, cx) = open(menu, cx);
            let (outer, entries) = popup.read_with(cx, |popup, _| {
                (popup.bounds.size.width, popup.scroll.bounds().size.width)
            });
            assert_eq!(f32::from(outer - entries), gutter, "{name}");
        }
    }

    #[gpui_kit::test]
    fn grids_take_arrows_enter_and_key_hints(cx: &mut TestAppContext) {
        use crate::{GalleryItem, Swatch};
        use std::cell::RefCell;
        let colours = || {
            (1..=3).map(|at| {
                Swatch::new(gpui_kit::hsla(at as f32 / 4., 0.6, 0.5, 1.)).key_hint(at.to_string())
            })
        };
        // A plain entry, three swatches in a row, then four tiles in two rows.
        for (name, keys, picked) in [
            (
                "down enters the swatches; enter picks the first",
                &["down", "down", "enter"][..],
                &["swatch 0"][..],
            ),
            (
                "right moves along",
                &["down", "down", "right", "enter"],
                &["swatch 1"],
            ),
            ("a key hint picks directly", &["3"], &["swatch 2"]),
            (
                "down leaves the swatches for the tiles",
                &["down", "down", "down", "enter"],
                &["tile a"],
            ),
            (
                "down walks a tile row",
                &["down", "down", "down", "down", "enter"],
                &["tile c"],
            ),
            (
                "up from the tiles lands on the swatches",
                &["down", "down", "down", "up", "enter"],
                &["swatch 0"],
            ),
            (
                "up from the first entry wraps to the last tile row",
                &["up", "enter"],
                &["tile c"],
            ),
        ] {
            let log = Rc::new(RefCell::new(Vec::<String>::new()));
            let tiles = ["a", "b", "c", "d"].map(|id| {
                let log = log.clone();
                GalleryItem::new(id, id)
                    .on_click(move |_, _, _| log.borrow_mut().push(format!("tile {id}")))
            });
            let picks = log.clone();
            let menu = Menu::new()
                .item(MenuItem::new("Copy"))
                .swatches(colours(), move |at, _, _| {
                    picks.borrow_mut().push(format!("swatch {at}"))
                })
                .gallery(2, tiles);
            let (_, cx) = open(menu, cx);
            for key in keys {
                cx.simulate_keystrokes(key);
            }
            assert_eq!(*log.borrow(), picked, "{name}");
        }
    }

    #[gpui_kit::test]
    fn a_menu_bar_search_takes_spaces_and_hinted_letters(cx: &mut TestAppContext) {
        use crate::testing::open_view;
        use crate::{MenuBar, Swatch};
        use std::cell::RefCell;
        let picked = Rc::new(RefCell::new(Vec::new()));
        let log = picked.clone();
        let mut window = open_view(cx, move |window, cx| {
            MenuBar::new(window, cx).menu("View", move |_, _| {
                let entry = |name: &'static str| {
                    let log = log.clone();
                    MenuItem::new(name).on_click(move |_, _, _| log.borrow_mut().push(name))
                };
                let hinted = Swatch::new(gpui_kit::hsla(0., 0.6, 0.5, 1.)).key_hint("p");
                let log = log.clone();
                Menu::new()
                    .filterable()
                    .item(entry("Page up"))
                    .item(entry("Page 2 up"))
                    .swatches([hinted], move |_, _, _| log.borrow_mut().push("swatch"))
            })
        });
        window.update_view(|bar, window, cx| bar.open_menu(0, window, cx));
        window.settle();
        window.press("p a g e space 2");
        assert!(picked.borrow().is_empty(), "typing ran {picked:?}");
        window.press("enter");
        assert_eq!(*picked.borrow(), ["Page 2 up"]);
    }

    #[gpui_kit::test]
    fn typing_in_a_filterable_menu_shows_only_matches(cx: &mut TestAppContext) {
        let picked = Rc::new(Cell::new(None::<String>));
        let menu = (0..5).fold(Menu::new().filterable(), |menu, at| {
            let picked = picked.clone();
            menu.item(
                MenuItem::new(format!("Sheet {at}"))
                    .detail(format!("folder {at}"))
                    .on_click(move |_, _, _| picked.set(Some(format!("Sheet {at}")))),
            )
        });
        cx.update(|cx| {
            gpui_kit::init(cx);
            init(cx);
        });
        let (host, cx) =
            cx.add_window_view(|window, cx| Host(MenuPopup::build(menu, None, window, cx)));
        let popup = host.read_with(cx, |host, _| host.0.clone());
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_input("folder 3");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            popup.read_with(cx, |popup, _| popup.enabled()),
            [3],
            "only the matching entry is left"
        );
        assert_eq!(
            popup.read_with(cx, |popup, _| popup.highlighted),
            Some(3),
            "the match is lit"
        );
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("9");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            popup.read_with(cx, |popup, _| popup.enabled()),
            Vec::<usize>::new(),
            "no entry passes"
        );
        assert_eq!(
            popup.read_with(cx, |popup, _| popup.highlighted),
            None,
            "nothing is lit"
        );
        cx.simulate_keystrokes("backspace");
        cx.simulate_input("3");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(
            popup.read_with(cx, |popup, _| popup.enabled()),
            [3],
            "the match is back"
        );
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(picked.take(), Some("Sheet 3".to_string()), "Enter runs it");
    }
}
