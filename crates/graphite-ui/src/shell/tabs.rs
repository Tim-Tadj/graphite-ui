//! The Graphite look of the dock: Kit's behaviour (drag, drop, resize,
//! persistence) with hairlines, a flat tab strip, a dirty marker, a close
//! button and an overflow menu.
use super::Shell;
use super::panel::ShellPanel;
use super::rail::{DockTabs, Shared, Strip, StripKey};
use crate::kept::KeptSlot;
use crate::strings::Text;
use crate::theme::{self, palette};
use crate::{Glyph, IconButton, Menu, MenuButton, MenuItem, context_menu, icon, text};
use gpui_kit::base::Button as BaseButton;
use gpui_kit::base::ResizeHandleContext;
use gpui_kit::base::dock::{
    AnyDrag, DockArea, DockAreaRenderer, DockContext, DockPlacement, DragPanel, DropIndicator,
    NodeId, PaneNode, PaneRef, PanelId, PanelState, PanelView, TabGroupContext, TabGroupRenderer,
};
use gpui_kit::component::dock::DockSkin;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Axis, Bounds, Context, Div, Empty, Entity,
    InteractiveElement, IntoElement, ParentElement, Pixels, Render, Role, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, WeakEntity,
    Window, div, point, px,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

const GROUP: &str = "graphite-tab";
fn page(scroll: &ScrollHandle, right: bool) {
    let width = scroll.bounds().size.width;
    let mut x = scroll.offset().x + if right { -width } else { width };
    if x < -scroll.max_offset().x {
        x = -scroll.max_offset().x;
    }
    if x > px(0.) {
        x = px(0.);
    }
    scroll.set_offset(point(x, px(0.)));
}

/// What follows the cursor while a tab is dragged.
fn preview() -> gpui_kit::Size<Pixels> {
    gpui_kit::size(px(theme::metrics().tab_drag), px(theme::metrics().row))
}

/// Kit's dock chrome (the resize handles, the collapsed strips) with
/// Graphite's tab groups.
pub(super) struct Skin {
    pub inner: Rc<DockSkin>,
    pub area: WeakEntity<DockArea>,
    pub shell: WeakEntity<Shell>,
    pub shared: Rc<Shared>,
}

impl DockAreaRenderer for Skin {
    fn frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.frame(window, cx).bg(palette().background)
    }

    fn center_frame(&self, window: &mut Window, cx: &mut App) -> Stateful<Div> {
        self.inner.center_frame(window, cx)
    }

    fn split_frame(
        &self,
        node: NodeId,
        axis: Axis,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let frame = self
            .inner
            .split_frame(node, axis, window, cx)
            .bg(palette().surface);
        // The document area's root stays when its last tab closes, so the
        // empty view goes in it, above the bottom dock.
        let vacant = self.shared.vacant.borrow().clone();
        match vacant.filter(|_| self.shared.empty.get() == Some(node)) {
            Some(view) => frame
                .relative()
                .child(div().absolute().inset_0().child(view)),
            None => frame,
        }
    }

    fn render_split_handle(
        &self,
        handle: &ResizeHandleContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<AnyElement> {
        let p = palette();
        let line = if handle.is_active() {
            p.accent
        } else {
            p.border
        };
        // The hit area is Kit's; this paints one hairline in it.
        let bar = div().bg(line);
        Some(
            match (handle.axis(), handle.edge()) {
                (Axis::Horizontal, _) => bar.h_full().w(px(1.)).mx_auto(),
                (Axis::Vertical, _) => bar.w_full().h(px(1.)).my_auto(),
            }
            .into_any_element(),
        )
    }

    fn render_dock(
        &self,
        dock: &DockContext,
        content: AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        self.inner.render_dock(dock, content, window, cx)
    }

    fn build_placeholder(
        &self,
        state: &PanelState,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Arc<dyn PanelView>> {
        self.inner.build_placeholder(state, window, cx)
    }

    fn tab_group_renderer(&self) -> Rc<dyn TabGroupRenderer> {
        Rc::new(Tabs {
            area: self.area.clone(),
            shell: self.shell.clone(),
            shared: self.shared.clone(),
            scroll: ScrollHandle::default(),
            overflowing: Cell::new(false),
            shown: Cell::new(None),
            bar: RefCell::default(),
        })
    }
}

struct Tabs {
    area: WeakEntity<DockArea>,
    shell: WeakEntity<Shell>,
    shared: Rc<Shared>,
    scroll: ScrollHandle,
    overflowing: Cell<bool>,
    /// The displayed tab last frame, so a newly selected one is scrolled in.
    shown: Cell<Option<usize>>,
    /// The tab bar or the bottom rail, as a cached view.
    bar: RefCell<KeptSlot<BarKey>>,
}

type Entry = (
    usize,
    SharedString,
    Option<SharedString>,
    bool,
    Option<Entity<ShellPanel>>,
);

type TabKey = (
    usize,
    PanelId,
    SharedString,
    Option<SharedString>,
    bool,
    bool,
    bool,
    bool,
);

/// Everything a tab bar's drawing depends on.
#[derive(PartialEq)]
enum BarKey {
    Rail(StripKey),
    Tabs {
        node: NodeId,
        tabs: Vec<TabKey>,
        /// Every panel, hidden ones too: a drop on the spare space counts them.
        count: usize,
        /// The close and overflow labels, which follow the locale.
        texts: (SharedString, SharedString),
        displayed: Option<PanelId>,
        active: usize,
        collapsed: bool,
        droppable: bool,
        overflow: bool,
        landing: Option<usize>,
        theme: (theme::Palette, theme::Metrics, theme::Typography),
    },
}

/// A tab bar ready to draw, with what its tabs act on.
struct Bar {
    area: WeakEntity<DockArea>,
    shell: WeakEntity<Shell>,
    scroll: ScrollHandle,
    group: TabGroupContext,
    visible: Vec<usize>,
    overflow: bool,
    /// A group of the document area, which may be emptied.
    loose: bool,
    /// Where a tab dragged in from another window would land, as a panel index.
    landing: Option<usize>,
    shared: Rc<Shared>,
}

/// Whether `panel`'s tab has a close button. The document area may be
/// emptied, so its last tab closes like any other; a dock's last panel stays.
fn closable(group: &TabGroupContext, panel: &Arc<dyn PanelView>, loose: bool, cx: &App) -> bool {
    let document = panel.view().downcast::<ShellPanel>().ok();
    group.is_panel_closable(panel.panel_id(cx), cx)
        || loose && document.is_some_and(|d| d.read(cx).is_closable())
}

/// What a tab shows, read from the panel.
struct Label {
    title: SharedString,
    subtitle: Option<SharedString>,
    dirty: bool,
    selected: bool,
}

fn label(panel: &Arc<dyn PanelView>, cx: &App) -> Label {
    match panel.view().downcast::<ShellPanel>() {
        Ok(panel) => {
            let panel = panel.read(cx);
            Label {
                title: panel.title().clone(),
                subtitle: panel.subtitle().cloned(),
                dirty: panel.is_dirty(),
                selected: panel.is_selected(),
            }
        }
        Err(_) => Label {
            title: panel_name(panel, cx),
            subtitle: None,
            dirty: false,
            selected: false,
        },
    }
}

fn panel_name(panel: &Arc<dyn PanelView>, cx: &App) -> SharedString {
    panel.panel_name(cx).into()
}

fn holds(node: &PaneNode, id: NodeId) -> bool {
    node.id() == id
        || match node.kind() {
            PaneRef::Split { children, .. } => children.iter().any(|child| holds(child, id)),
            PaneRef::Tabs { .. } => false,
        }
}

struct DragLabel(SharedString);

impl Render for DragLabel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        ghost(self.0.clone())
    }
}

/// Where the pointer holds a tab dragged in from another window.
pub(super) fn drag_offset() -> gpui_kit::Point<Pixels> {
    let m = theme::metrics();
    gpui_kit::point(px(m.s12), px(m.row / 2.))
}

/// What follows the pointer while a tab is dragged, here or in another window.
pub(super) fn ghost(title: SharedString) -> Div {
    let p = palette();
    text::row()
        .h(px(theme::metrics().row))
        .px(px(theme::metrics().s12))
        .bg(p.surface)
        .border_1()
        .border_color(p.border_strong)
        .rounded(px(theme::metrics().radius))
        .opacity(0.9)
        .text_size(px(theme::typography().body))
        .child(title)
}

/// Opens the dock holding group `node` when its strip was clicked while the
/// dock was collapsed to that strip.
fn reopen(area: &WeakEntity<DockArea>, node: NodeId, window: &mut Window, cx: &mut App) {
    let Some(area) = area.upgrade() else {
        return;
    };
    area.update(cx, |area, cx| {
        let home = [
            DockPlacement::Bottom,
            DockPlacement::Left,
            DockPlacement::Right,
        ]
        .into_iter()
        .find(|placement| {
            area.layout(*placement)
                .is_some_and(|tree| holds(tree.root(), node))
        });
        if let Some(placement) = home.filter(|p| !area.is_dock_open(*p)) {
            area.toggle_dock(placement, window, cx);
        }
    });
}

impl Tabs {
    /// The empty view, when `group` is the document area emptied of its tabs.
    fn vacant(&self, group: &TabGroupContext) -> Option<AnyView> {
        let empty = group.panels().is_empty() && self.shared.empty.get() == Some(group.node());
        empty.then(|| self.shared.vacant.borrow().clone()).flatten()
    }

    /// Whether group `node` is in the document area.
    fn holds_documents(&self, node: NodeId, cx: &App) -> bool {
        let Some(area) = self.area.upgrade() else {
            return false;
        };
        let tree = area.read(cx).layout(DockPlacement::Center);
        tree.is_some_and(|tree| holds(tree.root(), node))
    }

    fn placement_of(&self, node: NodeId, cx: &App) -> Option<DockPlacement> {
        let area = self.area.upgrade()?;
        let area = area.read(cx);
        [
            DockPlacement::Left,
            DockPlacement::Right,
            DockPlacement::Bottom,
        ]
        .into_iter()
        .find(|placement| {
            area.layout(*placement)
                .is_some_and(|tree| holds(tree.root(), node))
        })
    }

    /// The dock of `node` when that dock is drawn as a rail.
    fn rail_of(&self, node: NodeId, cx: &App) -> Option<DockPlacement> {
        self.placement_of(node, cx)
            .filter(|placement| self.shared.mode(*placement) == DockTabs::Rail)
    }

    fn is_hidden(&self, node: NodeId, cx: &App) -> bool {
        self.placement_of(node, cx)
            .is_some_and(|placement| self.shared.mode(placement) == DockTabs::Hidden)
    }
}

impl Bar {
    /// Keeps where a document strip's tabs and its spare space were drawn, for
    /// a tab dragged in from another window to find its slot.
    fn record(&self) -> impl Fn(Vec<Bounds<Pixels>>, &mut Window, &mut App) + 'static {
        let (shared, node, visible) =
            (self.shared.clone(), self.group.node(), self.visible.clone());
        let (documents, scroll) = (self.loose, self.scroll.clone());
        move |_, _, _| {
            if !documents {
                return;
            }
            let shift = scroll.offset();
            let drawn: Vec<_> = (0..=visible.len())
                .map_while(|ix| scroll.bounds_for_item(ix))
                .map(|b| Bounds::new(b.origin + shift, b.size))
                .collect();
            let (Some(first), Some(spare)) = (drawn.first(), drawn.last()) else {
                return;
            };
            let row = Bounds::from_corners(first.origin, spare.bottom_right());
            let tabs = visible.iter().copied().zip(drawn.iter().copied()).collect();
            let strip = super::tear::Strip { tabs, row };
            shared.strips.borrow_mut().insert(node, strip);
        }
    }

    fn tab(
        &self,
        group: &TabGroupContext,
        ix: usize,
        panel: &Arc<dyn PanelView>,
        selected: bool,
        several: bool,
        cx: &mut App,
    ) -> AnyElement {
        let p = palette();
        let Label {
            title,
            dirty,
            selected: marked,
            ..
        } = label(panel, cx);
        let id = panel.panel_id(cx);
        let collapsed = group.is_collapsed();
        let node = group.node();
        let document = panel.view().downcast::<ShellPanel>().ok();
        let multi = document
            .as_ref()
            .is_some_and(|document| document.read(cx).is_closable());
        let close_document = document.clone();
        let closable = !collapsed && closable(group, panel, self.loose, cx);
        let drag = (!collapsed && (group.is_draggable() || self.loose))
            .then(|| group.drag_panel(ix, cx))
            .flatten();
        let marker = text::row()
            .flex_none()
            .relative()
            .justify_center()
            .size(px(theme::metrics().icon))
            .child(match (dirty, closable) {
                (true, true) => div()
                    .size(px(theme::metrics().s8))
                    .rounded_full()
                    .bg(p.accent)
                    .group_hover(GROUP, |style| style.invisible())
                    .into_any_element(),
                (true, false) => div()
                    .size(px(theme::metrics().s8))
                    .rounded_full()
                    .bg(p.accent)
                    .into_any_element(),
                _ => Empty.into_any_element(),
            })
            .when(closable, |this| {
                let group = group.clone();
                let shell = self.shell.clone();
                let document = close_document.clone();
                let hidden = !selected && !dirty;
                this.child(
                    BaseButton::new(("close-tab", ix))
                        .absolute()
                        .justify_center()
                        .items_center()
                        .flex()
                        .size(px(theme::metrics().icon))
                        .rounded(px(theme::metrics().radius))
                        .text_color(p.muted)
                        .accessibility_label(Text::CloseTab.fill(&[("title", &title)]))
                        .when(dirty, |this| this.invisible())
                        .when(hidden, |this| this.invisible())
                        .group_hover(GROUP, |style| style.visible())
                        .hover(|style| style.bg(p.hover).text_color(p.text))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            match document.clone() {
                                Some(document) => {
                                    let close = |shell: &mut Shell, cx: &mut Context<Shell>| {
                                        shell.request_close(document, window, cx)
                                    };
                                    shell.update(cx, close).ok();
                                }
                                None => group.close(id, window, cx),
                            }
                        })
                        .child(icon(Glyph::Close, theme::metrics().icon_sm)),
                )
            });
        let select = {
            let group = group.clone();
            let area = self.area.clone();
            move |window: &mut Window, cx: &mut App| {
                group.select_tab(ix, window, cx);
                if group.is_collapsed() {
                    reopen(&area, node, window, cx);
                }
            }
        };
        let (clicked, onto, tab_shell, reopen_area) = (
            document.clone(),
            group.clone(),
            self.shell.clone(),
            self.area.clone(),
        );
        let tab = BaseButton::new(("tab", ix))
            .group(GROUP)
            .relative()
            .flex()
            .flex_initial()
            .min_w(px(theme::metrics().tab_min))
            .items_center()
            .gap(px(theme::metrics().s6))
            .h_full()
            .max_w(px(theme::metrics().tab_max))
            .pl(px(theme::metrics().s12))
            .pr(px(theme::metrics().s6))
            .border_r_1()
            .border_color(p.border)
            .text_size(px(theme::typography().body))
            .text_color(if selected || marked { p.text } else { p.muted })
            .bg(if selected {
                p.surface
            } else if marked {
                p.selected
            } else {
                p.sunken
            })
            .when(!selected && !marked, |this| {
                this.hover(|style| style.bg(p.hover))
            })
            .accessibility_label(title.clone())
            .selected(selected)
            .on_click(move |event, window, cx| {
                if multi && let Some(panel) = clicked.clone() {
                    let panels: Vec<PanelId> = onto
                        .panels()
                        .iter()
                        .map(|panel| panel.panel_id(cx))
                        .collect();
                    let (secondary, shift) =
                        (event.modifiers().secondary(cx), event.modifiers().shift);
                    let plain = !secondary && !shift;
                    if plain && onto.is_collapsed() {
                        reopen(&reopen_area, node, window, cx);
                    }
                    let pick = move |shell: &mut Shell, cx: &mut Context<Shell>| {
                        shell.tab_clicked(panel, panels, secondary, shift, window, cx)
                    };
                    tab_shell.update(cx, pick).ok();
                    return;
                }
                select(window, cx)
            })
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .line_height(px(theme::typography().body_line))
                    .child(title.clone()),
            )
            .when(closable || dirty, |this| this.child(marker))
            .when((selected || marked) && several, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top_0()
                        .h(px(theme::metrics().s2))
                        .bg(p.accent),
                )
            })
            .when_some(drag, |this, drag| {
                this.on_drag(drag, move |drag, offset, _, cx| {
                    cx.stop_propagation();
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(preview());
                    cx.new(|_| DragLabel(title.clone()))
                })
            })
            .when(self.landing == Some(ix), |this| {
                this.border_l_2().border_color(p.accent)
            })
            .when(!collapsed && group.is_droppable(), |this| {
                let (onto, other) = (group.clone(), group.clone());
                this.drag_over::<DragPanel>(|style, _, _, _| {
                    style.border_l_2().border_color(palette().accent)
                })
                .on_drop(move |drag: &DragPanel, window, cx| {
                    onto.drop_panel(drag.clone(), Some(ix), true, window, cx);
                })
                .on_drop(move |item: &AnyDrag, window, cx| {
                    other.drop_item(item.clone(), None, window, cx);
                })
            });
        let menu = document
            .as_ref()
            .and_then(|document| document.read(cx).tab_menu());
        match (menu, document) {
            (Some(build), Some(panel)) => {
                context_menu(tab, move |window, cx| build(panel.clone(), window, cx))
                    .into_any_element()
            }
            _ => tab.into_any_element(),
        }
    }

    fn render(&self, _: &mut Window, cx: &mut App) -> AnyElement {
        let p = palette();
        let (group, visible, overflow) = (&self.group, &self.visible, self.overflow);
        let tabs_count = group.panels().len();
        let displayed = group.active_panel().map(|panel| panel.panel_id(cx));
        let strip: Vec<AnyElement> = visible
            .iter()
            .map(|&ix| {
                let panel = &group.panels()[ix];
                let selected = !group.is_collapsed() && Some(panel.panel_id(cx)) == displayed;
                self.tab(group, ix, panel, selected, visible.len() > 1, cx)
            })
            .collect();
        let entries: Vec<Entry> = visible
            .iter()
            .map(|&ix| {
                let panel = &group.panels()[ix];
                let shown = label(panel, cx);
                let document = panel.view().downcast::<ShellPanel>().ok();
                (ix, shown.title, shown.subtitle, shown.dirty, document)
            })
            .collect();
        let open = group.clone();
        let tab_shell = self.shell.clone();
        let spare = div()
            .id("graphite-tab-spare")
            .flex_1()
            .h_full()
            .min_w(px(theme::metrics().s16))
            .when(self.landing == Some(tabs_count), |this| {
                this.bg(palette().selected)
            })
            .when(group.is_droppable(), |this| {
                let (onto, other) = (group.clone(), group.clone());
                this.drag_over::<DragPanel>(|style, _, _, _| style.bg(palette().selected))
                    .on_drop(move |drag: &DragPanel, window, cx| {
                        let last =
                            (drag.source() == onto.node()).then(|| tabs_count.saturating_sub(1));
                        onto.drop_panel(drag.clone(), last, false, window, cx);
                    })
                    .on_drop(move |item: &AnyDrag, window, cx| {
                        other.drop_item(item.clone(), None, window, cx);
                    })
            });
        text::row()
            .flex_none()
            .w_full()
            .h(px(theme::metrics().row))
            .gap_0()
            .border_b_1()
            .border_color(p.border)
            .bg(p.sunken)
            .when(overflow, |this| {
                let scroll = self.scroll.clone();
                this.child(
                    IconButton::new(
                        "graphite-tab-scroll-left",
                        Glyph::ChevronLeft,
                        Text::ScrollTabsLeft.get(),
                    )
                    .small()
                    .on_click(move |_, _, _| page(&scroll, false)),
                )
            })
            .child(
                div()
                    .on_children_prepainted(self.record())
                    .id("graphite-tab-scroll")
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .children(strip)
                    .child(spare),
            )
            .when(overflow, |this| {
                let scroll = self.scroll.clone();
                this.child(
                    IconButton::new(
                        "graphite-tab-scroll-right",
                        Glyph::ChevronRight,
                        Text::ScrollTabsRight.get(),
                    )
                    .small()
                    .on_click(move |_, _, _| page(&scroll, true)),
                )
                .child(
                    MenuButton::icon_only(
                        "graphite-tab-overflow",
                        Glyph::ChevronDown,
                        Text::AllTabs.get(),
                    )
                    .ghost()
                    .small()
                    .align_end()
                    .menu(move |_, _| {
                        entries.iter().fold(
                            Menu::new().filterable().max_height(400.),
                            |menu, (ix, title, subtitle, dirty, document)| {
                                let (open, ix) = (open.clone(), *ix);
                                let (shell, document) = (tab_shell.clone(), document.clone());
                                let current = ix == open.active_ix();
                                let mut item = MenuItem::new(title.clone())
                                    .checked(current)
                                    .marked(*dirty)
                                    .on_click(move |_, window, cx| {
                                        let picked = document
                                            .clone()
                                            .filter(|panel| panel.read(cx).is_closable());
                                        match picked {
                                            Some(panel) => {
                                                let panels: Vec<PanelId> = open
                                                    .panels()
                                                    .iter()
                                                    .map(|panel| panel.panel_id(cx))
                                                    .collect();
                                                let pick =
                                                    move |shell: &mut Shell,
                                                          cx: &mut Context<Shell>| {
                                                        shell.tab_clicked(
                                                            panel,
                                                            panels,
                                                            false,
                                                            false,
                                                            window,
                                                            cx,
                                                        )
                                                    };
                                                shell.update(cx, pick).ok();
                                            }
                                            None => open.select_tab(ix, window, cx),
                                        }
                                    });
                                if let Some(subtitle) = subtitle {
                                    item = item.detail(subtitle.clone());
                                }
                                menu.item(item)
                            },
                        )
                    }),
                )
            })
            .into_any_element()
    }
}

impl TabGroupRenderer for Tabs {
    fn frame(&self, _: &TabGroupContext, _: &mut Window, _: &mut App) -> Stateful<Div> {
        div()
            .id("graphite-tab-group")
            .role(Role::Group)
            .bg(palette().surface)
    }

    fn content_frame(&self, _: &TabGroupContext, _: &mut Window, _: &mut App) -> Stateful<Div> {
        div().id("graphite-tab-content")
    }

    fn render_tab_bar(
        &self,
        group: &TabGroupContext,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if self.is_hidden(group.node(), cx) {
            return Empty.into_any_element();
        }
        if let Some(placement) = self.rail_of(group.node(), cx) {
            if placement != DockPlacement::Bottom {
                return Empty.into_any_element();
            }
            let strip = Strip::of_group(
                group,
                self.shell.clone(),
                self.shared.clone(),
                placement,
                cx,
            );
            let (key, style) = (BarKey::Rail(strip.key(window, cx)), strip.style());
            let build = move |window: &mut Window, cx: &mut App| strip.render(window, cx);
            return self.bar.borrow_mut().element(key, style, build, cx);
        }
        if self.vacant(group).is_some() {
            return Empty.into_any_element();
        }
        let tabs_count = group.panels().len();
        let displayed = group.active_panel().map(|panel| panel.panel_id(cx));
        let visible: Vec<usize> = (0..tabs_count)
            .filter(|ix| group.panels()[*ix].visible(cx))
            .collect();
        let active_ix = group.active_ix();
        if self.shown.replace(Some(active_ix)) != Some(active_ix)
            && let Some(at) = visible.iter().position(|ix| *ix == active_ix)
        {
            self.scroll.scroll_to_item(at);
        }
        let overflow = self.scroll.max_offset().x > px(1.);
        if self.overflowing.replace(overflow) != overflow {
            window.on_next_frame(|window, _| window.refresh());
        }
        let collapsed = group.is_collapsed();
        let loose = !collapsed && !group.is_locked() && self.holds_documents(group.node(), cx);
        let landing = self.shared.landing.get();
        let landing = landing.filter(|slot| slot.group == Some(group.node()));
        let landing = landing.map(|slot| slot.index());
        let tabs = visible.iter().map(|&ix| {
            let panel = &group.panels()[ix];
            let Label {
                title,
                subtitle,
                dirty,
                selected: marked,
            } = label(panel, cx);
            (
                ix,
                panel.panel_id(cx),
                title,
                subtitle,
                dirty,
                !collapsed && closable(group, panel, loose, cx),
                !collapsed && (group.is_draggable() || loose),
                marked,
            )
        });
        let key = BarKey::Tabs {
            node: group.node(),
            tabs: tabs.collect(),
            count: tabs_count,
            texts: (Text::CloseTab.get(), Text::AllTabs.get()),
            displayed,
            active: active_ix,
            collapsed,
            droppable: group.is_droppable(),
            landing,
            overflow,
            theme: (palette(), theme::metrics(), theme::typography()),
        };
        let bar = Bar {
            area: self.area.clone(),
            shell: self.shell.clone(),
            scroll: self.scroll.clone(),
            group: group.clone(),
            visible,
            overflow,
            loose,
            landing,
            shared: self.shared.clone(),
        };
        let style = StyleRefinement::default()
            .flex_none()
            .w_full()
            .h(px(theme::metrics().row));
        let build = move |window: &mut Window, cx: &mut App| bar.render(window, cx);
        self.bar.borrow_mut().element(key, style, build, cx)
    }

    fn render_active_panel(
        &self,
        panel: AnyView,
        group: &TabGroupContext,
        _: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if group.is_collapsed() || self.is_hidden(group.node(), cx) {
            return Empty.into_any_element();
        }
        div()
            .id("graphite-tab-view")
            .flex_1()
            .overflow_hidden()
            .child(panel.cached(StyleRefinement::default().absolute().size_full()))
            .into_any_element()
    }

    fn render_empty(
        &self,
        group: &TabGroupContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<AnyElement> {
        let view = self.vacant(group)?;
        Some(div().flex_1().size_full().child(view).into_any_element())
    }

    fn render_drop_indicator(
        &self,
        indicator: DropIndicator,
        _: &mut Window,
        _: &mut App,
    ) -> Option<AnyElement> {
        let p = palette();
        let to = indicator.to();
        Some(
            div()
                .absolute()
                .left(to.origin().x)
                .top(to.origin().y)
                .w(to.size().width)
                .h(to.size().height)
                .bg(p.accent.opacity(0.12))
                .border_1()
                .border_color(p.accent)
                .into_any_element(),
        )
    }
}
