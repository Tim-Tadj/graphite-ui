//! A classic ribbon: tabs of labelled groups of command buttons, read from the
//! command registry so checks and enabled states match every other opener.
//! Tabs are Kit's unstyled tabs; buttons are [`CommandButton`]s.
use super::command_button::{After, ButtonSize, CommandButton};
use super::commands::{DismissChrome, ToggleRibbon, on_window_action};
use super::display::key_label;
use super::menu::{Build, Menu, MenuButton, dropdown};
use super::text::{self, TextExt};
use crate::IconButton;
use crate::icons::Glyph;
use crate::motion;
use crate::strings::Text;
use crate::swatch::Swatch;
use crate::theme::{self, palette};
use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::base::{Tab as BaseTab, Tabs as BaseTabs};
use gpui_kit::component::IconNamed;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnchoredPositionMode, AnyElement, AnyView, App, AppContext, ClickEvent, Context, ElementId,
    Entity, FocusHandle, InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement,
    Pixels, Point, Render, RenderOnce, SharedString, StyleRefinement, Styled, Subscription,
    WeakEntity, Window, anchored, deferred, div, point, px,
};
use std::cell::RefCell;
use std::rc::Rc;

/// Small items stack this many to a column.
const STACK: usize = 3;
const TABS: &str = "GraphiteRibbonTabs";

/// The height of a stack of small items.
fn body() -> f32 {
    let m = theme::metrics();
    m.control_sm * STACK as f32 + m.s2 * (STACK - 1) as f32
}

pub(crate) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", SelectLeft, Some(TABS)),
        KeyBinding::new("right", SelectRight, Some(TABS)),
    ]);
}

type Element = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Visible = Rc<dyn Fn(&Window, &App) -> bool>;
type Face = Rc<dyn Fn(&App) -> Swatch>;

#[derive(Clone)]
enum Item {
    Large(SharedString, Option<Build>),
    Small(SharedString),
    SmallMenu(SharedString, Build),
    Split(SharedString, Build, Option<Face>),
    Icons(Vec<SharedString>),
    Control(Element),
    Rows(Vec<Vec<Item>>),
}

impl Item {
    /// Large buttons and stacks of rows take a column of their own; the rest
    /// stack three to a column.
    fn own_column(&self) -> bool {
        matches!(self, Item::Large(..) | Item::Rows(..))
    }
}

/// The small items a group, or a row of a group, takes.
macro_rules! small_items {
    () => {
        /// An icon and label; small items stack three high. A command with a
        /// checked state shows as a toggle.
        pub fn small(mut self, command: impl Into<SharedString>) -> Self {
            self.items.push(Item::Small(command.into()));
            self
        }
        /// A small button that opens a menu instead of running its command.
        pub fn small_menu(
            mut self,
            command: impl Into<SharedString>,
            build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
        ) -> Self {
            self.items
                .push(Item::SmallMenu(command.into(), Rc::new(build)));
            self
        }
        /// A small button that runs its command, joined to a chevron that
        /// opens the alternatives. The halves are separate tab stops.
        pub fn small_split(
            mut self,
            command: impl Into<SharedString>,
            build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
        ) -> Self {
            self.items
                .push(Item::Split(command.into(), Rc::new(build), None));
            self
        }
        /// A small split button with a bar of `swatch` under its icon: the
        /// last colour chosen, which one press applies again. The swatch is read
        /// each time the tab is built.
        pub fn split_swatch(
            mut self,
            command: impl Into<SharedString>,
            swatch: impl Fn(&App) -> Swatch + 'static,
            build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
        ) -> Self {
            let face: Face = Rc::new(swatch);
            self.items
                .push(Item::Split(command.into(), Rc::new(build), Some(face)));
            self
        }
        /// A row of icon-only toggles or actions in one small slot.
        pub fn icons<S: Into<SharedString>>(
            mut self,
            commands: impl IntoIterator<Item = S>,
        ) -> Self {
            let ids = commands.into_iter().map(Into::into);
            self.items.push(Item::Icons(ids.collect()));
            self
        }
        /// A small control, such as a `select` or `checkbox`, built each render.
        pub fn control(
            mut self,
            build: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
        ) -> Self {
            self.items.push(Item::Control(Rc::new(build)));
            self
        }
    };
}

/// Commands under a label, with an optional dialog launcher in the corner.
#[derive(Clone)]
pub struct RibbonGroup {
    label: SharedString,
    launcher: Option<Run>,
    visible: Option<Visible>,
    items: Vec<Item>,
}

impl RibbonGroup {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            launcher: None,
            visible: None,
            items: Vec::new(),
        }
    }
    /// The corner button that opens the group's full dialog.
    pub fn launcher(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.launcher = Some(Rc::new(f));
        self
    }
    /// Shows the group only while `f` holds, read each time the tab is built.
    pub fn visible_when(mut self, f: impl Fn(&Window, &App) -> bool + 'static) -> Self {
        self.visible = Some(Rc::new(f));
        self
    }
    /// A large icon over the label, for the group's main command.
    pub fn large(mut self, command: impl Into<SharedString>) -> Self {
        self.items.push(Item::Large(command.into(), None));
        self
    }
    /// A large button that opens a menu instead of running its command.
    pub fn large_menu(
        mut self,
        command: impl Into<SharedString>,
        build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        let build: Build = Rc::new(build);
        self.items.push(Item::Large(command.into(), Some(build)));
        self
    }
    /// Rows of small items side by side, in a column of their own, as Office's
    /// Font group stacks a combo, toggles and split buttons.
    pub fn rows(mut self, build: impl FnOnce(RibbonRows) -> RibbonRows) -> Self {
        let RibbonRows(rows) = build(RibbonRows(Vec::new()));
        self.items.push(Item::Rows(rows));
        self
    }
    small_items!();
}

/// The rows of one [`RibbonGroup::rows`] column.
pub struct RibbonRows(Vec<Vec<Item>>);

impl RibbonRows {
    pub fn row(mut self, build: impl FnOnce(RibbonRow) -> RibbonRow) -> Self {
        self.0.push(build(RibbonRow { items: Vec::new() }).items);
        self
    }
}

/// Small items laid left to right in one row of [`RibbonRows`].
pub struct RibbonRow {
    items: Vec<Item>,
}

impl RibbonRow {
    small_items!();
}

/// One tab of groups; a contextual tab is accent-tinted and hidden until the
/// application shows it with [`Ribbon::show_contextual`].
#[derive(Clone)]
pub struct RibbonTab {
    id: SharedString,
    label: SharedString,
    contextual: bool,
    groups: Vec<RibbonGroup>,
}

impl RibbonTab {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            contextual: false,
            groups: Vec::new(),
        }
    }
    pub fn contextual(mut self) -> Self {
        self.contextual = true;
        self
    }
    pub fn group(mut self, group: RibbonGroup) -> Self {
        self.groups.push(group);
        self
    }
}

/// A press on a tab, seen before the click that ends it.
struct Press {
    tab: SharedString,
    was_open: bool,
    at: Point<Pixels>,
}

/// Tabs over the groups of the chosen one. Ctrl+F1 (with a
/// [`command_scope`](crate::command_scope) at the window root), a double-click
/// on a tab or the trailing chevron collapses it to the tab row; a tab clicked
/// while collapsed shows its groups over the page until a click outside them,
/// a command or Escape.
pub struct Ribbon {
    tabs: Vec<RibbonTab>,
    active: SharedString,
    before_contextual: Option<SharedString>,
    collapsed: bool,
    peeking: bool,
    /// Counts peeks, so each one plays its entrance.
    peek_count: usize,
    peek_shown: bool,
    shown: Vec<SharedString>,
    tabs_focus: FocusHandle,
    /// The tabs are drawn elsewhere, by [`Ribbon::tab_strip`].
    tabs_elsewhere: bool,
    pressed: Option<Press>,
    /// The tab of the last click, so a double-click across two tabs is two clicks.
    last_click: Option<SharedString>,
    body: Entity<RibbonBody>,
    slot: Slot,
    trailing: Entity<Trailing>,
    _keys: [Subscription; 2],
}

type Slot = Rc<RefCell<Option<Element>>>;

/// The element at the right of the tab row, a view of its own so that it
/// repaints without the body.
struct Trailing {
    slot: Slot,
}

impl Render for Trailing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        counts::bump(counts::Part::Trailing);
        let build = self.slot.borrow().clone();
        div()
            .flex_none()
            .children(build.map(|build| build(window, cx)))
    }
}

/// The groups of the tab on show, a view of its own so that the ribbon can
/// keep it across renders.
struct RibbonBody {
    ribbon: WeakEntity<Ribbon>,
    /// Notifying the ribbon builds the body again.
    _follow: Subscription,
}

#[cfg(test)]
mod counts {
    use std::cell::Cell;

    #[derive(Clone, Copy)]
    pub enum Part {
        Body,
        Trailing,
    }

    thread_local!(static BUILDS: Cell<[usize; 2]> = const { Cell::new([0; 2]) });

    pub fn bump(part: Part) {
        BUILDS.with(|builds| {
            let mut now = builds.get();
            now[part as usize] += 1;
            builds.set(now);
        });
    }

    /// How often the body and the trailing element have been built.
    pub fn builds() -> [usize; 2] {
        BUILDS.with(Cell::get)
    }
}

impl Ribbon {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (toggle, dismiss) = (cx.weak_entity(), cx.weak_entity());
        let keys = [
            on_window_action::<ToggleRibbon>(window, cx, move |_, cx| {
                toggle
                    .update(cx, |ribbon, cx| ribbon.set_collapsed(!ribbon.collapsed, cx))
                    .is_ok()
            }),
            on_window_action::<DismissChrome>(window, cx, move |_, cx| {
                dismiss
                    .update(cx, |ribbon, cx| ribbon.close_peek(cx))
                    .unwrap_or(false)
            }),
        ];
        let slot = Slot::default();
        let (ribbon, me) = (cx.weak_entity(), cx.entity());
        let body = cx.new(|cx| RibbonBody {
            ribbon,
            _follow: cx.observe(&me, |_, _, cx| cx.notify()),
        });
        let trailing = cx.new(|_| Trailing { slot: slot.clone() });
        Self {
            tabs: Vec::new(),
            active: SharedString::default(),
            before_contextual: None,
            collapsed: false,
            peeking: false,
            peek_count: 0,
            peek_shown: false,
            shown: Vec::new(),
            tabs_focus: cx.focus_handle(),
            tabs_elsewhere: false,
            pressed: None,
            last_click: None,
            body,
            slot,
            trailing,
            _keys: keys,
        }
    }
    /// An element at the right end of the tab row, built by `f` and kept when
    /// the ribbon is collapsed. [`Ribbon::repaint_trailing`] draws it again.
    /// With a trailing element the tab on show is built again only when the
    /// ribbon is notified or the tab changes, not on every draw of its parent.
    pub fn trailing(self, f: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        *self.slot.borrow_mut() = Some(Rc::new(f));
        self
    }
    /// Builds the trailing element again without building the tab on show.
    pub fn repaint_trailing(&mut self, cx: &mut Context<Self>) {
        self.trailing.update(cx, |_, cx| cx.notify());
    }
    /// Draws no tab row of its own: show [`Ribbon::tab_strip`] elsewhere, such
    /// as in a [`TitleBar`](crate::TitleBar). The trailing element and the
    /// collapse chevron move to the end of the body.
    pub fn without_tab_row(mut self) -> Self {
        self.tabs_elsewhere = true;
        self
    }
    /// The ribbon's tabs as an element of their own, for a title bar. They
    /// fold into one dropdown when the window is narrow.
    pub fn tab_strip(ribbon: &Entity<Ribbon>) -> RibbonTabStrip {
        RibbonTabStrip {
            ribbon: ribbon.clone(),
            folded: None,
            inactive: None,
        }
    }
    pub fn tab(mut self, tab: RibbonTab) -> Self {
        if self.tabs.is_empty() {
            self.active = tab.id.clone();
        }
        self.tabs.push(tab);
        self
    }

    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }
    /// The tab whose groups show.
    pub fn active(&self) -> &SharedString {
        &self.active
    }
    pub fn set_collapsed(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        self.collapsed = collapsed;
        self.peeking = false;
        cx.notify();
    }
    /// Shows or hides contextual tab `id`. Showing selects it; hiding it while
    /// selected goes back to the tab chosen before.
    pub fn show_contextual(&mut self, id: &str, shown: bool, cx: &mut Context<Self>) {
        let was = self.shown.iter().any(|known| known == id);
        if shown && !was {
            self.shown.push(id.to_string().into());
            self.before_contextual = Some(self.active.clone());
            self.active = id.to_string().into();
        } else if !shown && was {
            self.shown.retain(|known| known != id);
            if self.active == id {
                let before = self.before_contextual.take();
                let back = before.filter(|tab| self.visible().any(|t| &t.id == tab));
                let first = self.visible().next().map(|tab| tab.id.clone());
                self.active = back.or(first).unwrap_or_default();
            }
        }
        cx.notify();
    }
    /// Selects tab `id`; while collapsed, shows its groups over the page.
    /// An id that is not a shown tab is ignored.
    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.visible().find(|tab| tab.id == id) else {
            return;
        };
        self.active = tab.id.clone();
        self.peeking = self.collapsed;
        cx.notify();
    }

    fn close_peek(&mut self, cx: &mut Context<Self>) -> bool {
        let was = std::mem::take(&mut self.peeking);
        if was {
            cx.notify();
        }
        was
    }

    fn visible(&self) -> impl Iterator<Item = &RibbonTab> {
        self.tabs
            .iter()
            .filter(|tab| !tab.contextual || self.shown.contains(&tab.id))
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let ids: Vec<SharedString> = self.visible().map(|tab| tab.id.clone()).collect();
        let Some(at) = ids.iter().position(|id| *id == self.active) else {
            return;
        };
        let next = if forward { at + 1 } else { at + ids.len() - 1 } % ids.len();
        self.select(&ids[next].clone(), cx);
    }

    fn clicked(&mut self, id: &SharedString, count: usize, cx: &mut Context<Self>) {
        let was_open = self
            .pressed
            .take()
            .is_some_and(|press| press.tab == *id && press.was_open);
        let again = self.last_click.replace(id.clone()).as_ref() == Some(id);
        if count >= 2 && again {
            self.active = id.clone();
            self.set_collapsed(!self.collapsed, cx);
        } else if self.collapsed && was_open {
            self.close_peek(cx);
        } else {
            self.select(id, cx);
        }
    }

    fn tab_button(
        &self,
        tab: &RibbonTab,
        position: (usize, usize),
        focused: bool,
        ribbon: &Entity<Self>,
        dim: bool,
        window: &Window,
    ) -> BaseTab {
        let p = palette();
        let active = tab.id == self.active;
        let showing = active && (!self.collapsed || self.peeking);
        let (pressed, clicked) = (tab.id.clone(), tab.id.clone());
        BaseTab::new(ElementId::Name(format!("ribbon-tab-{}", tab.id).into()))
            .selected(active)
            .accessibility_label(tab.label.clone())
            .set_position(position.0 + 1, position.1)
            .relative()
            .h_full()
            .px(px(theme::metrics().s8))
            .rounded_t(px(theme::metrics().radius))
            .text_color(match (dim, tab.contextual) {
                (true, _) => p.faint,
                (_, true) => p.accent,
                _ => p.muted,
            })
            .when(tab.contextual, |this| this.bg(p.selected))
            .when(focused && active, |this| this.bg(p.hover))
            .hover(|style| style.bg(p.hover).text_color(p.text))
            .child(text::body(tab.label.clone()).when(showing, |this| {
                this.font_weight(text::MEDIUM)
                    .text_color(if dim { p.faint } else { p.text })
            }))
            .when(showing, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(theme::metrics().s8))
                        .right(px(theme::metrics().s8))
                        .h(px(theme::metrics().s2))
                        .bg(if dim { p.border_strong } else { p.accent }),
                )
            })
            // Seen in the capture phase, before the overlay's backdrop closes
            // it, so the click can tell a second press on the open tab.
            .capture_any_mouse_down(window.listener_for(
                ribbon,
                move |ribbon, event: &gpui_kit::MouseDownEvent, _, _| {
                    ribbon.pressed = Some(Press {
                        was_open: ribbon.peeking && ribbon.active == pressed,
                        tab: pressed.clone(),
                        at: event.position,
                    });
                },
            ))
            .on_click(
                window.listener_for(ribbon, move |ribbon, event: &ClickEvent, _, cx| {
                    ribbon.clicked(&clicked, event.click_count(), cx)
                }),
            )
    }

    /// The tabs in a row, as the tab row and a title bar draw them.
    fn tab_list(&self, ribbon: &Entity<Self>, dim: bool, window: &Window) -> impl IntoElement {
        let focused = self.tabs_focus.is_focused(window);
        let count = self.visible().count();
        BaseTabs::new("ribbon-tabs")
            .key_context(TABS)
            .track_focus(&self.tabs_focus.clone().tab_stop(true))
            .flex()
            .items_center()
            .h_full()
            .gap(px(theme::metrics().s2))
            .on_action(
                window.listener_for(ribbon, |ribbon, _: &SelectLeft, _, cx| {
                    ribbon.step(false, cx)
                }),
            )
            .on_action(
                window.listener_for(ribbon, |ribbon, _: &SelectRight, _, cx| {
                    ribbon.step(true, cx)
                }),
            )
            .children(
                self.visible()
                    .enumerate()
                    .map(|(at, tab)| {
                        self.tab_button(tab, (at, count), focused, ribbon, dim, window)
                    })
                    .collect::<Vec<_>>(),
            )
    }

    fn collapse_button(&self, cx: &mut Context<Self>) -> IconButton {
        let (glyph, label) = if self.collapsed {
            (Glyph::ChevronDown, Text::PinRibbon.get())
        } else {
            (Glyph::ChevronUp, Text::CollapseRibbon.get())
        };
        IconButton::new(
            "ribbon-collapse",
            glyph,
            format!("{label} ({})", key_label("ctrl-f1")),
        )
        .small()
        .on_click(cx.listener(|ribbon, _, _, cx| ribbon.set_collapsed(!ribbon.collapsed, cx)))
    }

    fn active_groups(&self) -> Vec<RibbonGroup> {
        self.visible()
            .find(|tab| tab.id == self.active)
            .or_else(|| self.visible().next())
            .map(|tab| tab.groups.clone())
            .unwrap_or_default()
    }
}

impl Render for RibbonBody {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(test)]
        counts::bump(counts::Part::Body);
        let p = palette();
        let groups = self
            .ribbon
            .upgrade()
            .map(|ribbon| ribbon.read(cx).active_groups())
            .unwrap_or_default();
        let groups: Vec<_> = groups
            .into_iter()
            .enumerate()
            .filter(|(_, group)| group.visible.as_ref().is_none_or(|f| f(window, cx)))
            .collect();
        let count = groups.len();
        let ribbon = self.ribbon.clone();
        let end = self
            .ribbon
            .upgrade()
            .filter(|ribbon| ribbon.read(cx).tabs_elsewhere)
            .map(|state| {
                let (trailing, collapsed) = {
                    let state = state.read(cx);
                    let trailing = state
                        .slot
                        .borrow()
                        .is_some()
                        .then(|| state.trailing.clone());
                    (trailing, state.collapsed)
                };
                let (glyph, label) = if collapsed {
                    (Glyph::ChevronDown, Text::PinRibbon.get())
                } else {
                    (Glyph::ChevronUp, Text::CollapseRibbon.get())
                };
                text::row()
                    .items_start()
                    .flex_1()
                    .child(text::spacer())
                    .children(trailing)
                    .child(
                        IconButton::new(
                            "ribbon-collapse",
                            glyph,
                            format!("{label} ({})", key_label("ctrl-f1")),
                        )
                        .small()
                        .on_click(move |_, _, cx| {
                            state.update(cx, |ribbon, cx| {
                                ribbon.set_collapsed(!ribbon.collapsed, cx)
                            })
                        }),
                    )
            });
        text::row()
            .size_full()
            .items_stretch()
            .gap_0()
            .px(px(theme::metrics().s4))
            .py(px(theme::metrics().s4))
            .bg(p.surface)
            .children(
                groups
                    .into_iter()
                    .enumerate()
                    .flat_map(|(shown, (index, group))| {
                        // Full height between groups, not the icon-high default.
                        let divider = (shown + 1 < count).then(|| {
                            text::v_divider()
                                .h_auto()
                                .mx_0()
                                .my(px(theme::metrics().s2))
                                .into_any_element()
                        });
                        [
                            Some(render_group(index, group, &ribbon, window, cx)),
                            divider,
                        ]
                        .into_iter()
                        .flatten()
                    }),
            )
            .children(end)
    }
}

/// The height of the body: padding, a stack of small items and a group label.
fn body_height() -> f32 {
    let m = theme::metrics();
    2. * m.s4 + body() + m.s2 + theme::typography().label_line
}

/// The tab strip takes focus, so a focus region (F6) can reach the ribbon.
impl gpui_kit::Focusable for Ribbon {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.tabs_focus.clone()
    }
}

impl Render for Ribbon {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        let tab_row = (!self.tabs_elsewhere).then(|| {
            let ribbon = cx.entity();
            text::row()
                .h(px(theme::metrics().control))
                .px(px(theme::metrics().s4))
                .child(self.tab_list(&ribbon, !window.is_window_active(), window))
                .child(text::spacer())
                .children(self.slot.borrow().is_some().then(|| self.trailing.clone()))
                .child(self.collapse_button(cx))
        });
        let showing = !self.collapsed || self.peeking;
        let view = AnyView::from(self.body.clone());
        let view = if self.slot.borrow().is_some() {
            view.cached(StyleRefinement::default().size_full())
                .into_any_element()
        } else {
            view.into_any_element()
        };
        let body = showing.then_some(view);
        let peeking = self.collapsed && self.peeking;
        if peeking && !self.peek_shown {
            self.peek_count += 1;
        }
        self.peek_shown = peeking;
        let peek_count = self.peek_count;
        let viewport = window.viewport_size();
        // Under the overlay and over everything else, without occluding: a
        // press anywhere but the overlay or a menu it opened closes it, and
        // still reaches what is under it.
        let backdrop = anchored()
            .position_mode(AnchoredPositionMode::Window)
            .position(point(px(0.), px(0.)))
            .child(
                div()
                    .id("ribbon-backdrop")
                    .w(viewport.width)
                    .h(viewport.height)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|ribbon, event: &gpui_kit::MouseDownEvent, _, cx| {
                            let on_tab = ribbon
                                .pressed
                                .as_ref()
                                .is_some_and(|press| press.at == event.position);
                            if !on_tab {
                                ribbon.close_peek(cx);
                            }
                        }),
                    ),
            );
        text::column()
            .id("ribbon")
            .relative()
            .flex_none()
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .children(tab_row)
            .when_some(body, |this, body| {
                if !peeking {
                    return this
                        .child(text::divider())
                        .child(div().w_full().h(px(body_height())).flex_none().child(body));
                }
                let peek = div()
                    .id("ribbon-peek")
                    .h(px(body_height() + 2.))
                    .bg(p.surface)
                    .child(body)
                    .absolute()
                    .top(px(if self.tabs_elsewhere {
                        0.
                    } else {
                        theme::metrics().control
                    }))
                    .left_0()
                    .right_0()
                    .occlude()
                    .border_1()
                    .border_color(p.border_strong)
                    .rounded_b(px(theme::metrics().panel_radius))
                    .shadow_md();
                this.child(deferred(backdrop))
                    .child(deferred(motion::present(
                        peek,
                        ("ribbon-peek-in", peek_count),
                        -theme::metrics().s4,
                        cx,
                    )))
            })
    }
}

/// The tabs of a [`Ribbon`], drawn where the application puts them; see
/// [`Ribbon::tab_strip`].
#[derive(IntoElement)]
pub struct RibbonTabStrip {
    ribbon: Entity<Ribbon>,
    folded: Option<bool>,
    inactive: Option<bool>,
}

impl RibbonTabStrip {
    /// Forces the inactive look (tabs `faint`); by default the window decides.
    pub fn inactive(mut self, inactive: bool) -> Self {
        self.inactive = Some(inactive);
        self
    }
    /// Forces the dropdown (true) or the row of tabs (false); by default the
    /// window's width decides, see [`Fold`](crate::Fold).
    pub fn folded(mut self, folded: bool) -> Self {
        self.folded = Some(folded);
        self
    }
}

impl RenderOnce for RibbonTabStrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let folded = self.folded.unwrap_or_else(|| crate::Fold::of(window).tabs);
        let ribbon = self.ribbon.clone();
        let strip = div().occlude().h_full().flex_none();
        if !folded {
            let dim = self.inactive.unwrap_or(!window.is_window_active());
            return strip.child(self.ribbon.read(cx).tab_list(&ribbon, dim, window));
        }
        let active = {
            let state = self.ribbon.read(cx);
            state
                .visible()
                .find(|tab| tab.id == state.active)
                .map(|tab| tab.label.clone())
                .unwrap_or_default()
        };
        strip.flex().items_center().child(
            MenuButton::new("ribbon-tabs-menu", active)
                .ghost()
                .small()
                .menu(move |_, cx| {
                    let state = ribbon.read(cx);
                    let ids: Vec<SharedString> =
                        state.visible().map(|tab| tab.id.clone()).collect();
                    let labels = state.visible().map(|tab| tab.label.clone());
                    let at = ids.iter().position(|id| *id == state.active);
                    let ribbon = ribbon.clone();
                    Menu::new().choice(labels, at, move |index, _, cx| {
                        ribbon.update(cx, |ribbon, cx| ribbon.select(&ids[*index], cx))
                    })
                }),
        )
    }
}

fn render_group(
    index: usize,
    group: RibbonGroup,
    ribbon: &WeakEntity<Ribbon>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let mut columns: Vec<AnyElement> = Vec::new();
    let mut stack: Vec<AnyElement> = Vec::new();
    let flush = |stack: &mut Vec<AnyElement>, columns: &mut Vec<AnyElement>| {
        if !stack.is_empty() {
            columns.push(
                text::column()
                    .items_start()
                    .gap(px(theme::metrics().s2))
                    .children(std::mem::take(stack))
                    .into_any_element(),
            );
        }
    };
    let weak = ribbon.clone();
    let after: After = Rc::new(move |cx| {
        weak.update(cx, |ribbon, cx| ribbon.close_peek(cx)).ok();
    });
    for (at, item) in group.items.iter().enumerate() {
        let id = |part: &str| ElementId::Name(format!("ribbon-{index}-{at}-{part}").into());
        let element = render_item(item, &id, &after, window, cx);
        if item.own_column() {
            flush(&mut stack, &mut columns);
            columns.push(element);
        } else {
            stack.push(element);
            if stack.len() == STACK {
                flush(&mut stack, &mut columns);
            }
        }
    }
    flush(&mut stack, &mut columns);
    let launcher = group.launcher.map(|run| {
        IconButton::new(
            ElementId::Name(format!("ribbon-{index}-launcher").into()),
            Glyph::External,
            format!("{} options", group.label),
        )
        .small()
        .on_click(move |_, window, cx| run(window, cx))
    });
    text::column()
        .flex_none()
        .px(px(theme::metrics().s4))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(theme::metrics().s2))
                .h(px(body()))
                .children(columns),
        )
        .child(
            text::row()
                .justify_center()
                .h(px(theme::typography().label_line))
                .mt(px(theme::metrics().s2))
                .child(text::small(group.label).faint())
                .children(launcher.map(|launcher| {
                    div()
                        .size(px(theme::typography().label_line))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(launcher)
                })),
        )
        .into_any_element()
}

fn render_item(
    item: &Item,
    id: &dyn Fn(&str) -> ElementId,
    after: &After,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let button = |command: &SharedString, size, window: &mut Window, cx: &mut App| {
        CommandButton::command(id(command), command, size, Some(after.clone()), window, cx)
    };
    match item {
        Item::Large(command, None) => {
            button(command, ButtonSize::Large, window, cx).into_any_element()
        }
        Item::Large(command, Some(build)) => {
            let face = button(command, ButtonSize::Large, window, cx).menu();
            dropdown(id("menu"), face, false, Some(build.clone())).into_any_element()
        }
        Item::Small(command) => button(command, ButtonSize::Small, window, cx).into_any_element(),
        Item::SmallMenu(command, build) => {
            let face = button(command, ButtonSize::Small, window, cx).menu();
            dropdown(id("menu"), face, false, Some(build.clone())).into_any_element()
        }
        Item::Split(command, build, swatch) => {
            let action = button(command, ButtonSize::Small, window, cx);
            let action = match swatch {
                Some(swatch) => action.bar(&swatch(cx)),
                None => action,
            };
            let label = Text::MoreOptions.fill(&[("label", &action.label)]);
            let chevron = CommandButton::new(
                id("more"),
                ButtonSize::Chevron,
                Glyph::ChevronDown.path(),
                label,
            )
            .disabled(action.disabled);
            text::row()
                .gap_0()
                .child(action)
                .child(dropdown(id("more"), chevron, false, Some(build.clone())))
                .into_any_element()
        }
        Item::Icons(commands) => text::row()
            .gap_0()
            .children(
                commands
                    .iter()
                    .map(|command| button(command, ButtonSize::Icon, window, cx)),
            )
            .into_any_element(),
        Item::Rows(rows) => text::column()
            .items_start()
            .gap(px(theme::metrics().s2))
            .children(rows.iter().enumerate().map(|(row, items)| {
                text::row()
                    .gap_0()
                    .children(items.iter().enumerate().map(|(at, item)| {
                        let id = |part: &str| id(&format!("r{row}-{at}-{part}"));
                        render_item(item, &id, after, window, cx)
                    }))
            }))
            .into_any_element(),
        Item::Control(build) => div()
            .flex()
            .items_center()
            .min_h(px(theme::metrics().control_sm))
            .child(build(window, cx))
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, By};
    use gpui_kit::{AppContext, TestAppContext};

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Show(bool),
        Select(&'static str),
        Collapse(bool),
        Click(&'static str, usize),
    }

    #[gpui_kit::test]
    fn contextual_tabs_and_collapse_keep_a_sensible_tab(cx: &mut TestAppContext) {
        let tabs = |window: &mut Window, cx: &mut Context<Ribbon>| {
            Ribbon::new(window, cx)
                .tab(RibbonTab::new("home", "Home"))
                .tab(RibbonTab::new("view", "View"))
                .tab(RibbonTab::new("table", "Table").contextual())
        };
        use Step::*;
        for (steps, active, collapsed, peeking) in [
            (&[Show(true)][..], "table", false, false),
            (
                &[Select("view"), Show(true), Show(false)][..],
                "view",
                false,
                false,
            ),
            (
                &[Show(true), Select("home"), Show(true)][..],
                "home",
                false,
                false,
            ),
            (
                &[Show(true), Select("home"), Show(false)][..],
                "home",
                false,
                false,
            ),
            (&[Select("table")][..], "home", false, false),
            (&[Select("missing")][..], "home", false, false),
            (&[Collapse(true), Click("view", 1)][..], "view", true, true),
            (
                &[Collapse(true), Click("view", 1), Click("view", 1)][..],
                "view",
                true,
                false,
            ),
            (
                &[Click("home", 1), Click("view", 2)][..],
                "view",
                false,
                false,
            ),
            (
                &[Click("view", 1), Click("view", 2)][..],
                "view",
                true,
                false,
            ),
            (
                &[Collapse(true), Click("home", 1), Click("home", 2)][..],
                "home",
                false,
                false,
            ),
        ] {
            let (ribbon, window) = cx.add_window_view(tabs);
            window.update(|_, cx| {
                ribbon.update(cx, |ribbon, cx| {
                    for step in steps {
                        match *step {
                            Show(shown) => ribbon.show_contextual("table", shown, cx),
                            Select(id) => ribbon.select(id, cx),
                            Collapse(collapsed) => ribbon.set_collapsed(collapsed, cx),
                            Click(id, count) => {
                                let id = SharedString::from(id);
                                ribbon.pressed = Some(Press {
                                    was_open: ribbon.peeking && ribbon.active == id,
                                    tab: id.clone(),
                                    at: point(px(0.), px(0.)),
                                });
                                ribbon.clicked(&id, count, cx);
                            }
                        }
                    }
                    let got = (ribbon.active.as_ref(), ribbon.collapsed, ribbon.peeking);
                    assert_eq!(got, (active, collapsed, peeking), "{steps:?}");
                });
            });
            let _ = cx.new(|_| ());
        }
    }

    /// What each step builds again: the body, and whether the trailing element.
    #[gpui_kit::test]
    fn the_trailing_element_repaints_without_the_body(cx: &mut TestAppContext) {
        #[derive(Clone, Copy)]
        enum Act {
            Draw,
            Repaint,
            Notify,
            Collapse,
        }
        use Act::*;
        for (name, trailing, act, body, repainted) in [
            ("a draw keeps the body", true, Draw, 0, true),
            ("a trailing repaint keeps the body", true, Repaint, 0, true),
            ("a ribbon notify builds the body", true, Notify, 1, true),
            (
                "collapsing leaves only the trailing element",
                true,
                Collapse,
                0,
                true,
            ),
            (
                "without a trailing element every draw builds the body",
                false,
                Draw,
                1,
                false,
            ),
        ] {
            let (ribbon, window) = cx.add_window_view(|window, cx| {
                let ribbon = Ribbon::new(window, cx)
                    .tab(RibbonTab::new("home", "Home").group(RibbonGroup::new("One")));
                if trailing {
                    ribbon.trailing(|_, _| div().into_any_element())
                } else {
                    ribbon
                }
            });
            window.update(|window, cx| window.draw(cx).clear(cx));
            let before = counts::builds();
            window.update(|_, cx| {
                ribbon.update(cx, |ribbon, cx| match act {
                    Draw => {}
                    Repaint => ribbon.repaint_trailing(cx),
                    Notify => cx.notify(),
                    Collapse => ribbon.set_collapsed(true, cx),
                })
            });
            window.update(|window, cx| window.draw(cx).clear(cx));
            let now = counts::builds();
            let seen = (now[0] - before[0], now[1] > before[1]);
            assert_eq!(seen, (body, repainted), "{name}");
        }
    }

    struct Host {
        ribbon: Entity<Ribbon>,
        folded: bool,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let strip = Ribbon::tab_strip(&self.ribbon).folded(self.folded);
            div()
                .child(div().h(px(32.)).child(strip))
                .child(self.ribbon.clone())
        }
    }

    /// With the tabs in a title bar: a tab, or the folded dropdown's entry,
    /// selects, and the chevron at the end of the body collapses.
    #[gpui_kit::test]
    fn the_tab_strip_selects_folds_and_leaves_the_body_without_a_tab_row(cx: &mut TestAppContext) {
        for folded in [false, true] {
            let mut window = testing::open_view(cx, move |window, cx| Host {
                ribbon: cx.new(|cx| {
                    Ribbon::new(window, cx)
                        .without_tab_row()
                        .tab(RibbonTab::new("home", "Home"))
                        .tab(RibbonTab::new("view", "View"))
                }),
                folded,
            });
            let ribbon = window.update_view(|host, _, _| host.ribbon.clone());
            let row = window.find(By::id("ribbon-tab-home")).is_some();
            assert_eq!(row, !folded, "tabs show as a row unless folded");
            if folded {
                window.click("ribbon-tabs-menu");
                window.press("down down");
                window.activate();
            } else {
                window.click("ribbon-tab-view");
            }
            window.update(|_, cx| assert_eq!(ribbon.read(cx).active(), "view", "{folded}"));
            window.click("ribbon-collapse");
            window.update(|_, cx| assert!(ribbon.read(cx).is_collapsed(), "{folded}"));
        }
    }
}
