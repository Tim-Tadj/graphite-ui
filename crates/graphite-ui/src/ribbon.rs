//! A classic ribbon: tabs of labelled groups of command buttons, read from the
//! command registry so checks and enabled states match every other opener.
//! Tabs are Kit's unstyled tabs; buttons are [`CommandButton`]s.
use super::command_button::{After, ButtonSize, CommandButton};
use super::commands::{DismissChrome, ToggleRibbon, on_window_action};
use super::display::key_label;
use super::menu::{Build, Menu, dropdown};
use super::text::{self, TextExt};
use crate::IconButton;
use crate::icons::Glyph;
use crate::motion;
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::actions::{SelectLeft, SelectRight};
use gpui_kit::base::{Tab as BaseTab, Tabs as BaseTabs};
use gpui_kit::component::IconNamed;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnchoredPositionMode, AnyElement, App, ClickEvent, Context, ElementId, FocusHandle,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Pixels, Point, Render,
    SharedString, Styled, Subscription, WeakEntity, Window, anchored, deferred, div, point, px,
};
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

#[derive(Clone)]
enum Item {
    Large(SharedString, Option<Build>),
    Small(SharedString),
    Split(SharedString, Build),
    Icons(Vec<SharedString>),
    Control(Element),
}

impl Item {
    fn is_large(&self) -> bool {
        matches!(self, Item::Large(..))
    }
}

/// Commands under a label, with an optional dialog launcher in the corner.
#[derive(Clone)]
pub struct RibbonGroup {
    label: SharedString,
    launcher: Option<Run>,
    items: Vec<Item>,
}

impl RibbonGroup {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            launcher: None,
            items: Vec::new(),
        }
    }
    /// The corner button that opens the group's full dialog.
    pub fn launcher(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.launcher = Some(Rc::new(f));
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
    /// An icon and label; small items stack three high. A command with a
    /// checked state shows as a toggle.
    pub fn small(mut self, command: impl Into<SharedString>) -> Self {
        self.items.push(Item::Small(command.into()));
        self
    }
    /// A small button that runs its command, joined to a chevron that opens
    /// the alternatives.
    pub fn split(
        mut self,
        command: impl Into<SharedString>,
        build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
    ) -> Self {
        self.items.push(Item::Split(command.into(), Rc::new(build)));
        self
    }
    /// A row of icon-only toggles or actions in one small slot.
    pub fn icons<S: Into<SharedString>>(mut self, commands: impl IntoIterator<Item = S>) -> Self {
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
    pressed: Option<Press>,
    /// The tab of the last click, so a double-click across two tabs is two clicks.
    last_click: Option<SharedString>,
    _keys: [Subscription; 2],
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
            pressed: None,
            last_click: None,
            _keys: keys,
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
        cx: &mut Context<Self>,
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
            .text_color(if tab.contextual { p.accent } else { p.muted })
            .when(tab.contextual, |this| this.bg(p.selected))
            .when(focused && active, |this| this.bg(p.hover))
            .hover(|style| style.bg(p.hover).text_color(p.text))
            .child(text::body(tab.label.clone()).when(showing, |this| {
                this.font_weight(text::MEDIUM).text_color(p.text)
            }))
            .when(showing, |this| {
                this.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left(px(theme::metrics().s8))
                        .right(px(theme::metrics().s8))
                        .h(px(theme::metrics().s2))
                        .bg(p.accent),
                )
            })
            // Seen in the capture phase, before the overlay's backdrop closes
            // it, so the click can tell a second press on the open tab.
            .capture_any_mouse_down(cx.listener(
                move |ribbon, event: &gpui_kit::MouseDownEvent, _, _| {
                    ribbon.pressed = Some(Press {
                        was_open: ribbon.peeking && ribbon.active == pressed,
                        tab: pressed.clone(),
                        at: event.position,
                    });
                },
            ))
            .on_click(cx.listener(move |ribbon, event: &ClickEvent, _, cx| {
                ribbon.clicked(&clicked, event.click_count(), cx)
            }))
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let p = palette();
        let tab = self
            .visible()
            .find(|tab| tab.id == self.active)
            .or_else(|| self.visible().next());
        let ribbon = cx.weak_entity();
        let groups = tab.map(|tab| tab.groups.clone()).unwrap_or_default();
        let count = groups.len();
        text::row()
            .items_stretch()
            .gap_0()
            .px(px(theme::metrics().s4))
            .py(px(theme::metrics().s4))
            .bg(p.surface)
            .children(groups.into_iter().enumerate().flat_map(|(index, group)| {
                // Full height between groups, not the icon-high default.
                let divider = (index + 1 < count).then(|| {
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
            }))
    }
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
        let focused = self.tabs_focus.is_focused(window);
        let count = self.visible().count();
        let tab_list = BaseTabs::new("ribbon-tabs")
            .key_context(TABS)
            .track_focus(&self.tabs_focus.clone().tab_stop(true))
            .flex()
            .items_center()
            .h_full()
            .gap(px(theme::metrics().s2))
            .on_action(cx.listener(|ribbon, _: &SelectLeft, _, cx| ribbon.step(false, cx)))
            .on_action(cx.listener(|ribbon, _: &SelectRight, _, cx| ribbon.step(true, cx)))
            .children(
                self.visible()
                    .enumerate()
                    .map(|(at, tab)| self.tab_button(tab, (at, count), focused, cx))
                    .collect::<Vec<_>>(),
            );
        let (glyph, label) = if self.collapsed {
            (Glyph::ChevronDown, Text::PinRibbon.get())
        } else {
            (Glyph::ChevronUp, Text::CollapseRibbon.get())
        };
        let tab_row = text::row()
            .h(px(theme::metrics().control))
            .px(px(theme::metrics().s4))
            .child(tab_list)
            .child(text::spacer())
            .child(
                IconButton::new(
                    "ribbon-collapse",
                    glyph,
                    format!("{label} ({})", key_label("ctrl-f1")),
                )
                .small()
                .on_click(
                    cx.listener(|ribbon, _, _, cx| ribbon.set_collapsed(!ribbon.collapsed, cx)),
                ),
            );
        let body = (!self.collapsed || self.peeking).then(|| self.body(window, cx));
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
            .child(tab_row)
            .when_some(body, |this, body| {
                if !peeking {
                    return this.child(body.border_t_1().border_color(p.border));
                }
                let peek = body
                    .id("ribbon-peek")
                    .absolute()
                    .top(px(theme::metrics().control))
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
        if item.is_large() {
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
        Item::Split(command, build) => {
            let action = button(command, ButtonSize::Small, window, cx);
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
}
