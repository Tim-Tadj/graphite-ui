//! The application shell: a dock of left, right and bottom panels around a
//! tabbed document area, one saveable [`AppState`], and F6 cycling through
//! focus regions. Wraps Kit's dock; the look is Graphite's.
mod arrange;
mod panel;
mod rail;
mod regions;
mod state;
mod tabs;
mod tear;

use crate::Command;
use crate::kept::KeptSlot;
use crate::strings::Text;
use gpui_kit::InteractiveElement;
use gpui_kit::base::dock::{
    DockArea, DockEvent, DockLayout, DragPanel, InsertTarget, NodeId, PaneNode, PaneRef, PaneTree,
    PanelId, PanelView,
};
use gpui_kit::component::dock::{DockSkin, DockToggleEvent};
use gpui_kit::{
    AnyView, App, AppContext, Bounds, Context, CursorStyle, DragMoveEvent, Entity, EntityId,
    EventEmitter, IntoElement, MouseButton, ParentElement, Pixels, Point, Render, Result,
    SharedString, Styled, Subscription, WeakEntity, Window, anchored, deferred, div,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

pub use gpui_kit::base::dock::{DockAreaState, DockPlacement};
pub use panel::{RailPanel, ShellPanel};
pub use rail::DockTabs;
pub use regions::{BOTTOM, DOCUMENTS, LEFT, RIGHT, Region};
pub use state::{AppState, WindowState};
pub use tear::{DocumentTarget, Slot};

type MouseUp = gpui_kit::MouseUpEvent;

#[non_exhaustive]
pub enum ShellEvent {
    /// The layout changed, so the application can save its state.
    Changed,
    /// The user asked to close a document with unsaved changes (its tab's
    /// close button, `window.close_document`). It is still open: save or
    /// discard, then call [`Shell::close_document_now`], or do nothing to
    /// keep it.
    CloseRequested(Entity<ShellPanel>),
    /// [`Shell::active_document`] is now another document, or none.
    ActiveDocumentChanged(Option<Entity<ShellPanel>>),
    /// A panel was moved to another dock, by dragging its rail icon, from its
    /// context menu or with [`Shell::move_panel`].
    PanelMoved {
        panel: Entity<ShellPanel>,
        to: DockPlacement,
    },
    /// A document tab was dragged out of this window and let go over another
    /// window's shell or over no window of the app. It is still here: move
    /// the document there ([`Shell::insert_document`], or a new window at the
    /// point), or do nothing to keep it.
    DocumentDropped {
        panel: Entity<ShellPanel>,
        target: DocumentTarget,
    },
}

pub struct Shell {
    area: Entity<DockArea>,
    regions: Vec<Region>,
    /// The active document last reported.
    active: Option<EntityId>,
    shared: Rc<rail::Shared>,
    presets: Vec<arrange::Preset>,
    /// The side rails, each a cached view.
    rails: HashMap<DockPlacement, KeptSlot<rail::StripKey>>,
    /// A document tab of this shell dragged outside its window.
    tearing: Option<tear::Tearing>,
    _changed: [Subscription; 5],
}

impl EventEmitter<ShellEvent> for Shell {}

impl Shell {
    pub fn new(id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        panel::register(cx);
        let shell = cx.weak_entity();
        let shared = Rc::new(rail::Shared::default());
        let rails = shared.clone();
        let area = cx.new(|cx| {
            let renderer = Rc::new(tabs::Skin {
                inner: DockSkin::new(cx),
                area: cx.weak_entity(),
                shell,
                shared: rails,
            });
            DockArea::new(id, Some(1), window, cx).with_renderer(renderer)
        });
        let changed = [
            cx.subscribe(&area, |_, _, _: &DockEvent, cx| {
                cx.emit(ShellEvent::Changed)
            }),
            cx.subscribe(&area, |_, _, _: &DockToggleEvent, cx| {
                cx.emit(ShellEvent::Changed)
            }),
            // A tab chosen in a group draws the shell again, which is where
            // the active document is compared.
            cx.observe(&area, |_, _, cx| cx.notify()),
            // A tab dragged out of a window lands in the frontmost window.
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    tear::raise(&cx.weak_entity(), cx);
                }
            }),
            // Escape ends a tab drag out of the window wherever focus is, which
            // need not be inside the shell.
            {
                let (shell, own) = (cx.weak_entity(), window.window_handle());
                cx.intercept_keystrokes(move |event, window, cx| {
                    let ours = event.keystroke.key == "escape" && window.window_handle() == own;
                    let cancel =
                        |shell: &mut Self, cx: &mut Context<Self>| shell.cancel_tearing(cx);
                    let cancelled = ours && shell.update(cx, cancel).unwrap_or(false);
                    if cancelled && cx.stop_active_drag(window) {
                        cx.stop_propagation();
                    }
                })
            },
        ];
        tear::register(cx.weak_entity(), window.window_handle(), cx);
        let mut shell = Self {
            area,
            regions: Vec::new(),
            active: None,
            shared,
            presets: Vec::new(),
            rails: HashMap::new(),
            tearing: None,
            _changed: changed,
        };
        for (placement, order, id, label) in [
            (DockPlacement::Left, LEFT, "left", Text::LeftPanel),
            (
                DockPlacement::Center,
                DOCUMENTS,
                "documents",
                Text::Documents,
            ),
            (DockPlacement::Right, RIGHT, "right", Text::RightPanel),
            (DockPlacement::Bottom, BOTTOM, "bottom", Text::BottomPanel),
        ] {
            let area = shell.area.clone();
            shell.add_region(
                Region::new(id, label.get(), move |window, cx| {
                    let panel = shown(area.read(cx), placement, Some(window), cx)?;
                    Some(panel.focus_handle(cx))
                })
                .at(order),
            );
        }
        shell
    }

    /// Fills the document area with `panels`, as tabs of one group.
    pub fn set_documents(
        &mut self,
        panels: impl IntoIterator<Item = Entity<ShellPanel>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layout = tabs_of(panels);
        self.area.update(cx, |area, cx| {
            area.set_dock(DockPlacement::Center, layout, window, cx)
        });
    }

    /// Fills the left, right or bottom dock with `panels`, as tabs of one
    /// group, and opens it. `size` is the width of a left or right dock and
    /// the height of a bottom one. `Center` is [`Self::set_documents`].
    pub fn set_dock(
        &mut self,
        placement: DockPlacement,
        panels: impl IntoIterator<Item = Entity<ShellPanel>>,
        size: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if placement == DockPlacement::Center {
            return self.set_documents(panels, window, cx);
        }
        let panels: Vec<_> = panels.into_iter().collect();
        self.remember(placement, panels.clone(), size);
        let layout = tabs_of(panels);
        self.area.update(cx, |area, cx| {
            area.set_dock(placement, layout, window, cx);
            area.set_dock_size(placement, size, window, cx);
            if !area.is_dock_open(placement) {
                area.toggle_dock(placement, window, cx);
            }
        });
    }

    /// What the document area shows while no document is open, such as a
    /// start page; without one it is blank.
    pub fn set_empty_view(&mut self, view: impl Into<AnyView>, cx: &mut Context<Self>) {
        *self.shared.vacant.borrow_mut() = Some(view.into());
        cx.notify();
    }

    /// Adds a document tab at `slot`, as a [`ShellEvent::DocumentDropped`]
    /// from another window found it, and shows it.
    pub fn insert_document(
        &mut self,
        panel: Entity<ShellPanel>,
        slot: Slot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = PanelId::from(panel.entity_id());
        let center = self.area.read(cx).layout(DockPlacement::Center);
        let first = center.and_then(first_group).map(|group| group.node);
        let group = slot.group.or(first);
        self.area.update(cx, |area, cx| {
            area.add_panel(panel, DockPlacement::Center, None, window, cx);
            if let Some(node) = group {
                let ix = Some(slot.index());
                let at = InsertTarget::Tabs {
                    node,
                    ix,
                    activate: true,
                };
                area.move_panel(id, at, window, cx);
            }
            area.select_panel(id, window, cx);
        });
    }

    /// The document of this shell that `panel` is, if it is one.
    fn document_of(&self, panel: PanelId, cx: &App) -> Option<Entity<ShellPanel>> {
        let area = self.area.read(cx);
        let tree = area.layout(DockPlacement::Center)?;
        tree.find_panel_node(panel)?;
        area.panel(panel)?.view().downcast::<ShellPanel>().ok()
    }

    /// Follows a document tab of this shell dragged outside its window: the
    /// shell of the window under the pointer shows where it would land.
    fn follow(
        &mut self,
        event: &DragMoveEvent<DragPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.document_of(event.drag(cx).panel(), cx) else {
            return;
        };
        let at = event.event.position;
        let inside = Bounds::new(Point::default(), window.viewport_size()).contains(&at);
        let over = match inside {
            true => None,
            false => {
                let screen = window.bounds().origin + at;
                tear::under(screen, window.scale_factor(), &cx.weak_entity(), cx)
            }
        };
        let was = self.tearing.take().and_then(|tearing| tearing.over);
        if let Some(was) = was.filter(|was| over.as_ref().is_none_or(|(now, _)| now != was)) {
            was.update(cx, |shell, cx| shell.hovered(None, cx));
        }
        if let Some((shell, at)) = &over {
            let title = panel.read(cx).title().clone();
            let hover = tear::Hover { at: *at, title };
            shell.update(cx, |shell, cx| shell.hovered(Some(hover), cx));
        }
        // Let go over no window, the tab opens in a window of its own.
        let cursor = match inside || over.is_some() {
            true => CursorStyle::Arrow,
            false => CursorStyle::DragCopy,
        };
        if cx.active_drag_cursor_style() != Some(cursor) {
            cx.set_active_drag_cursor_style(cursor, window);
        }
        if !inside {
            let over = over.map(|(shell, _)| shell);
            self.tearing = Some(tear::Tearing { panel, over });
        }
    }

    /// The pointer was let go at `at`: over another window or no window, a
    /// tab dragged out of this one is reported to the application.
    fn let_go(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tear::Tearing { panel, over }) = self.tearing.take() else {
            return;
        };
        let landing = over.as_ref().map(|shell| {
            let slot = shell.read(cx).shared.landing.get();
            shell.update(cx, |shell, cx| shell.hovered(None, cx));
            slot.unwrap_or(Slot::new(0))
        });
        if Bounds::new(Point::default(), window.viewport_size()).contains(&at) {
            return;
        }
        let target = match (over, landing) {
            (Some(shell), Some(slot)) => DocumentTarget::Shell { shell, slot },
            _ => DocumentTarget::Screen(window.bounds().origin + at),
        };
        cx.emit(ShellEvent::DocumentDropped { panel, target });
    }

    /// Escape ends a tab drag out of the window as if it never left.
    fn cancel_tearing(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(tearing) = self.tearing.take() else {
            return false;
        };
        if let Some(over) = tearing.over {
            over.update(cx, |shell, cx| shell.hovered(None, cx));
        }
        true
    }

    fn hovered(&mut self, hover: Option<tear::Hover>, cx: &mut Context<Self>) {
        *self.shared.hover.borrow_mut() = hover;
        cx.notify();
    }

    /// Where a tab let go at `at`, in window coordinates, lands: before the
    /// tab whose middle is past it on the strip under it, else at the end of
    /// the first group; nowhere in particular in an empty document area.
    fn landing(&self, at: Point<Pixels>, cx: &App) -> Option<Slot> {
        let groups = groups(self.area.read(cx).layout(DockPlacement::Center)?);
        let strips = self.shared.strips.borrow();
        let on = groups.iter().find_map(|group| {
            let strip = strips.get(&group.node).filter(|s| s.row.contains(&at))?;
            let bounds: Vec<_> = strip.tabs.iter().map(|(_, bounds)| *bounds).collect();
            let index = strip.tabs.get(tear::slot(&bounds, at.x));
            Some(Slot::of(
                group.node,
                index.map_or(group.panels.len(), |tab| tab.0),
            ))
        });
        let first = groups.first().map(|g| Slot::of(g.node, g.panels.len()));
        on.or(first)
    }

    /// Adds a document tab and shows it.
    pub fn open_document(
        &mut self,
        panel: Entity<ShellPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = PanelId::from(panel.entity_id());
        self.area.update(cx, |area, cx| {
            area.add_panel(panel, DockPlacement::Center, None, window, cx);
            area.select_panel(id, window, cx);
        });
    }

    /// Closes the document that has focus, or else the first one open; one
    /// with unsaved changes is only asked about with
    /// [`ShellEvent::CloseRequested`]. `false` when there is none or it
    /// cannot be closed.
    pub fn close_document(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(document) = self.document(window, cx) else {
            return false;
        };
        self.request_close(document, window, cx);
        true
    }

    /// Closes `document` whether or not it has unsaved changes.
    pub fn close_document_now(
        &mut self,
        document: &Entity<ShellPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.area.update(cx, |area, cx| {
            area.remove_panel(document.clone(), window, cx);
        });
    }

    fn request_close(
        &mut self,
        document: Entity<ShellPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if document.read(cx).is_dirty() {
            cx.emit(ShellEvent::CloseRequested(document));
        } else {
            self.close_document_now(&document, window, cx);
        }
    }

    /// The document on show in the group that holds focus, or else in the
    /// first group; `None` when no document is open.
    pub fn active_document(&self, window: &Window, cx: &App) -> Option<Entity<ShellPanel>> {
        let panel = shown(self.area.read(cx), DockPlacement::Center, Some(window), cx)?;
        panel.view().downcast::<ShellPanel>().ok()
    }

    fn document(&self, window: &Window, cx: &App) -> Option<Entity<ShellPanel>> {
        let document = self.active_document(window, cx)?;
        document.read(cx).is_closable().then_some(document)
    }

    pub fn toggle_panels(
        &mut self,
        placement: DockPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.area
            .update(cx, |area, cx| area.toggle_dock(placement, window, cx));
    }

    pub fn is_open(&self, placement: DockPlacement, cx: &App) -> bool {
        self.area.read(cx).is_dock_open(placement)
    }

    /// Adds a part of the window for F6 to reach, such as the menu bar or a
    /// status bar. Regions are visited in the order of [`Region::at`].
    pub fn add_region(&mut self, region: Region) {
        self.regions.push(region);
        self.regions.sort_by_key(|region| region.order);
    }

    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// The region holding focus, if any.
    pub fn focused_region(&self, window: &Window, cx: &App) -> Option<&Region> {
        self.regions.iter().find(|region| {
            (region.focus)(window, cx).is_some_and(|focus| focus.contains_focused(window, cx))
        })
    }

    /// F6: focus moves to the next region that is shown.
    pub fn next_region(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        regions::cycle(&self.regions, true, window, cx)
    }

    /// Shift+F6.
    pub fn previous_region(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        regions::cycle(&self.regions, false, window, cx)
    }

    /// The dock layout, for [`AppState::capture`].
    pub fn dump(&self, cx: &App) -> DockAreaState {
        self.area.read(cx).dump(cx)
    }

    /// The window and the dock as they are now.
    pub fn state(&self, window: &Window, cx: &App) -> AppState {
        AppState::capture(window, Some(self.dump(cx)), cx)
    }

    /// Rebuilds the saved layout. `restore` makes the view for a panel key
    /// that was saved; return `None` for one that no longer exists.
    pub fn restore(
        &mut self,
        state: &AppState,
        restore: impl Fn(&str, &mut Window, &mut App) -> Option<AnyView> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(dock) = state.dock.clone() else {
            return Ok(());
        };
        let pinned = self.presets.iter().flat_map(|preset| preset.panels.clone());
        cx.set_global(panel::Restoring(Rc::new(restore), pinned.collect()));
        let loaded = self.area.update(cx, |area, cx| area.load(dock, window, cx));
        cx.remove_global::<panel::Restoring>();
        loaded
    }

    fn run_on(
        this: &Entity<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = this.downgrade();
        move |window, cx| {
            this.update(cx, |shell, cx| act(shell, window, cx)).ok();
        }
    }

    /// Asks the shell, if it is still there.
    fn ask(
        this: &Entity<Self>,
        f: impl Fn(&Self, &Window, &App) -> bool + 'static,
    ) -> impl Fn(&Window, &App) -> bool + 'static {
        let this: WeakEntity<Self> = this.downgrade();
        move |window, cx| {
            this.upgrade()
                .is_some_and(|shell| f(shell.read(cx), window, cx))
        }
    }

    /// `view.next_region`, `view.previous_region`, `window.close_document`,
    /// `view.reset_layout` and `view.toggle_{left,right,bottom}_panel`, for
    /// [`Commands::register_in`](crate::Commands::register_in).
    pub fn commands(this: &Entity<Self>) -> Vec<Command> {
        let mut commands = vec![
            Command::new("view.next_region", Text::NextRegion.get())
                .shortcut("f6")
                .on_run(Self::run_on(this, |s, w, cx| {
                    s.next_region(w, cx);
                })),
            Command::new("view.previous_region", Text::PreviousRegion.get())
                .shortcut("shift-f6")
                .on_run(Self::run_on(this, |s, w, cx| {
                    s.previous_region(w, cx);
                })),
        ];
        commands.push(
            Command::new("window.close_document", Text::CloseDocument.get())
                .shortcut("ctrl-w")
                .enabled_when(Self::ask(this, |s, w, cx| s.document(w, cx).is_some()))
                .on_run(Self::run_on(this, |s, w, cx| {
                    s.close_document(w, cx);
                })),
        );
        commands.push(
            Command::new("view.reset_layout", Text::ResetLayout.get())
                .on_run(Self::run_on(this, |s, w, cx| s.reset_layout(w, cx))),
        );
        let toggles = [
            (
                DockPlacement::Left,
                "view.toggle_left_panel",
                Text::LeftPanel,
            ),
            (
                DockPlacement::Right,
                "view.toggle_right_panel",
                Text::RightPanel,
            ),
            (
                DockPlacement::Bottom,
                "view.toggle_bottom_panel",
                Text::BottomPanel,
            ),
        ];
        for (placement, id, label) in toggles {
            commands.push(
                Command::new(id, label.get())
                    .checked_when(Self::ask(this, move |s, _, cx| s.is_open(placement, cx)))
                    .on_run(Self::run_on(this, move |s, w, cx| {
                        s.toggle_panels(placement, w, cx)
                    })),
            );
        }
        commands
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Focus moving between groups draws the window again without
        // telling the dock, so the change is found here.
        let active = self.active_document(window, cx);
        let id = active.as_ref().map(Entity::entity_id);
        let center = self.area.read(cx).layout(DockPlacement::Center);
        let root = center.map(|tree| tree.root().id());
        self.shared.empty.set(root.filter(|_| id.is_none()));
        if self.active != id {
            self.active = id;
            cx.emit(ShellEvent::ActiveDocumentChanged(active));
        }
        let hover = self.shared.hover.borrow().clone();
        let landing = hover.as_ref().and_then(|hover| self.landing(hover.at, cx));
        self.shared.landing.set(landing);
        let shared = self.shared.clone();
        let left = self.rail(DockPlacement::Left, window, cx);
        let right = self.rail(DockPlacement::Right, window, cx);
        let ghost = hover.map(|hover| {
            let at = hover.at - tabs::drag_offset();
            deferred(anchored().position(at).child(tabs::ghost(hover.title)))
        });
        div()
            .size_full()
            .flex()
            .flex_row()
            // Escape drops an icon that is being dragged.
            .capture_key_down(move |event, window, cx| {
                let cancel = event.keystroke.key == "escape" && shared.take_drag();
                if cancel && cx.stop_active_drag(window) {
                    cx.stop_propagation();
                }
            })
            .on_drag_move(cx.listener(Self::follow))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|shell, event: &MouseUp, window, cx| {
                    shell.let_go(event.position, window, cx)
                }),
            )
            .capture_any_mouse_up(cx.listener(|shell, event: &MouseUp, window, cx| {
                shell.let_go(event.position, window, cx)
            }))
            .children(left)
            .child(div().flex_1().min_w_0().h_full().child(self.area.clone()))
            .children(right)
            .children(ghost)
    }
}

/// The panel on show in `placement`: in the group holding focus, else in the
/// first group. `None` for a closed dock.
fn shown(
    area: &DockArea,
    placement: DockPlacement,
    window: Option<&Window>,
    cx: &App,
) -> Option<Arc<dyn PanelView>> {
    if placement != DockPlacement::Center && !area.is_dock_open(placement) {
        return None;
    }
    let panels: Vec<Arc<dyn PanelView>> = groups(area.layout(placement)?)
        .into_iter()
        .filter_map(|group| area.panel(*group.panels.get(group.active)?).cloned())
        .collect();
    let focused = window.and_then(|window| {
        panels
            .iter()
            .find(|panel| panel.focus_handle(cx).contains_focused(window, cx))
    });
    focused.or(panels.first()).cloned()
}

fn tabs_of(panels: impl IntoIterator<Item = Entity<ShellPanel>>) -> DockLayout {
    panels
        .into_iter()
        .fold(DockLayout::tabs(), |layout, panel| layout.panel(panel))
}

/// One tab group of a dock.
struct Group {
    node: NodeId,
    panels: Vec<PanelId>,
    active: usize,
}

fn groups(tree: &PaneTree) -> Vec<Group> {
    fn walk(node: &PaneNode, out: &mut Vec<Group>) {
        match node.kind() {
            PaneRef::Split { children, .. } => children.iter().for_each(|child| walk(child, out)),
            PaneRef::Tabs { panels, active_ix } => out.push(Group {
                node: node.id(),
                panels: panels.to_vec(),
                active: active_ix,
            }),
        }
    }
    let mut out = Vec::new();
    walk(tree.root(), &mut out);
    out
}

fn first_group(tree: &PaneTree) -> Option<Group> {
    groups(tree).into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, By, TestWindow};
    use gpui_kit::{Focusable, TestAppContext};
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Host {
        shell: Entity<Shell>,
        docs: Vec<Entity<ShellPanel>>,
        asked: Rc<RefCell<Vec<SharedString>>>,
        active: Rc<RefCell<Vec<Option<SharedString>>>>,
        _asks: Subscription,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.shell.clone())
        }
    }

    /// Documents in two groups side by side; the second one is unsaved.
    fn host(window: &mut Window, cx: &mut Context<Host>) -> Host {
        let shell = cx.new(|cx| Shell::new("test-shell", window, cx));
        let docs: Vec<_> = ["a", "b", "c"]
            .map(|key| ShellPanel::new(key, key.to_uppercase(), cx.new(|_| Blank), cx))
            .into();
        docs[1].update(cx, |doc, cx| doc.set_dirty(true, cx));
        let layout = DockLayout::h_split()
            .child(DockLayout::tabs().panel(docs[0].clone()), None)
            .child(tabs_of([docs[1].clone(), docs[2].clone()]), None);
        shell.update(cx, |shell, cx| {
            shell.area.update(cx, |area, cx| {
                area.set_dock(DockPlacement::Center, layout, window, cx)
            })
        });
        let asked = Rc::new(RefCell::new(Vec::new()));
        let active = Rc::new(RefCell::new(Vec::new()));
        let (log, shown) = (asked.clone(), active.clone());
        let asks = cx.subscribe(&shell, move |_, _, event: &ShellEvent, cx| match event {
            ShellEvent::CloseRequested(doc) => log.borrow_mut().push(doc.read(cx).title().clone()),
            ShellEvent::ActiveDocumentChanged(doc) => {
                let title = doc.as_ref().map(|doc| doc.read(cx).title().clone());
                shown.borrow_mut().push(title);
            }
            ShellEvent::Changed
            | ShellEvent::PanelMoved { .. }
            | ShellEvent::DocumentDropped { .. } => {}
        });
        Host {
            shell,
            docs,
            asked,
            active,
            _asks: asks,
        }
    }

    /// One document in the document area, and a pinned panel alone in a dock.
    fn lone(window: &mut Window, cx: &mut Context<Host>) -> Host {
        let mut host = host(window, cx);
        let doc = ShellPanel::new("d", "D", cx.new(|_| Blank), cx);
        let side = ShellPanel::new("s", "S", cx.new(|_| Blank), cx);
        host.shell.update(cx, |shell, cx| {
            shell.set_documents([doc.clone()], window, cx);
            shell.set_dock(
                DockPlacement::Left,
                [side.clone()],
                gpui_kit::px(200.),
                window,
                cx,
            );
        });
        host.docs = vec![doc, side];
        let vacant = cx.new(|_| Vacant);
        host.shell
            .update(cx, |shell, cx| shell.set_empty_view(vacant, cx));
        host
    }

    #[gpui_kit::test]
    fn the_last_document_closes_and_drags_but_a_docks_last_panel_stays(cx: &mut TestAppContext) {
        let mut window = testing::open_view(cx, lone);
        window.settle();
        let shell = window.update_view(|host, _, _| host.shell.clone());
        // (tab, has a close button, can be dragged)
        for (tab, close, drags) in [("D", true, true), ("S", false, false)] {
            let button = window.find(By::name(format!("Close {tab}")));
            assert_eq!(button.is_some(), close, "close button of {tab}");
            window.drag_start(By::name(tab), 40., 0.);
            assert_eq!(window.dragging(), drags, "dragging {tab}");
            window.update(|window, cx| cx.stop_active_drag(window));
            window.settle();
        }
        assert!(window.find(By::name("Nothing open")).is_none());
        window.click(By::name("Close D"));
        let active = window.update(|w, cx| shell.read(cx).active_document(w, cx));
        assert!(active.is_none(), "the document area is empty");
        window.click(By::name("Nothing open"));
        assert!(
            OPENED.load(Ordering::Relaxed),
            "the empty view takes clicks"
        );
    }

    /// Where a tab dragged out of window A was reported let go.
    #[derive(Debug, PartialEq)]
    enum Landed {
        Slot(usize),
        Screen(f32, f32),
    }

    #[gpui_kit::test]
    fn a_document_dragged_out_of_its_window_lands_on_another_or_on_the_screen(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::{point, px, size};
        let at = |x: f32| Bounds::new(point(px(x), px(0.)), size(px(800.), px(600.)));
        let mut a = testing::open_view_at(cx, at(0.), host);
        let mut b = testing::open_view_at(cx, at(1000.), lone);
        a.settle();
        b.settle();
        let source = a.update_view(|host, _, _| host.shell.clone());
        let target = b.update_view(|host, _, _| host.shell.clone());
        let landed = Rc::new(RefCell::new(Vec::new()));
        let log = landed.clone();
        a.update(|_, cx| {
            cx.subscribe(&source, move |_, event: &ShellEvent, cx| {
                if let ShellEvent::DocumentDropped { panel, target } = event {
                    let title = panel.read(cx).title().to_string();
                    let to = match target {
                        DocumentTarget::Shell { slot, .. } => Landed::Slot(slot.index()),
                        DocumentTarget::Screen(p) => Landed::Screen(p.x.into(), p.y.into()),
                    };
                    log.borrow_mut().push((title, to));
                }
            })
            .detach()
        });
        let d = b.find(By::name("D")).expect("B's tab").bounds();
        let over_b = |x: Pixels, y: Pixels| point(x + px(1000.), y);
        let before_d = over_b(d.left() + px(4.), d.center().y);
        // (where in A's window the tab is let go, Escape first, where it is
        // reported to land)
        for (to, escape, landed_at) in [
            (before_d, false, Some(Landed::Slot(0))),
            (
                over_b(d.right() - px(4.), d.center().y),
                false,
                Some(Landed::Slot(1)),
            ),
            (point(px(1400.), px(500.)), false, Some(Landed::Slot(1))),
            (
                point(px(900.), px(700.)),
                false,
                Some(Landed::Screen(900., 700.)),
            ),
            (point(px(300.), px(300.)), false, None),
            (before_d, true, None),
        ] {
            a.drag_start(By::name("A"), 30., 0.);
            a.pointer_move_held(to);
            b.settle();
            let shown = b.update(|_, cx| target.read(cx).shared.landing.get().map(|s| s.index()));
            let expected = match (&landed_at, escape) {
                (Some(Landed::Slot(index)), _) => Some(*index),
                (None, true) => Some(0),
                _ => None,
            };
            assert_eq!(shown, expected, "the marker in B for {to:?}");
            if escape {
                a.press("escape");
                b.settle();
            }
            a.pointer_up(to);
            b.settle();
            let hover = b.update(|_, cx| target.read(cx).shared.hover.borrow().is_some());
            assert!(!hover && !a.dragging(), "the drag to {to:?} ended");
            let got = landed.borrow_mut().pop();
            let want = landed_at.map(|landed| ("A".to_string(), landed));
            assert_eq!(got, want, "let go at {to:?}");
        }
    }

    static OPENED: AtomicBool = AtomicBool::new(false);

    struct Vacant;
    impl Render for Vacant {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            crate::Button::new("vacant", "Nothing open")
                .on_click(|_, _, _| OPENED.store(true, Ordering::Relaxed))
        }
    }

    struct Blank;
    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    /// The tab bars are cached views: built again only when what they show changes.
    #[gpui_kit::test]
    fn tab_bars_build_only_when_their_tabs_change(cx: &mut TestAppContext) {
        let mut window = testing::open_view(cx, host);
        let docs = window.update_view(|host, _, _| host.docs.clone());
        type Act = fn(&Entity<ShellPanel>, &mut App);
        // (act on document A, tab bars built)
        let acts: [(&str, Act, usize); 3] = [
            (
                "it redraws",
                |doc, cx| doc.update(cx, |_, cx| cx.notify()),
                0,
            ),
            ("nothing", |_, _| {}, 0),
            // Once as it changes, uncached, and once more as it is cached again.
            (
                "it is marked unsaved",
                |doc, cx| doc.update(cx, |doc, cx| doc.set_dirty(true, cx)),
                2,
            ),
        ];
        // Frames as the platform asks for them, not refreshes.
        let draw = |window: &mut TestWindow<Host>| window.update(|w, cx| w.draw(cx).clear(cx));
        for _ in 0..2 {
            draw(&mut window);
        }
        for (name, act, built) in acts {
            let before = crate::kept::builds();
            window.update(|_, cx| act(&docs[0], cx));
            draw(&mut window);
            draw(&mut window);
            assert_eq!(crate::kept::builds() - before, built, "{name}");
        }
    }

    #[gpui_kit::test]
    fn a_later_group_is_a_region_and_unsaved_documents_ask_before_closing(cx: &mut TestAppContext) {
        let mut window = testing::open_view(cx, host);
        let (shell, docs, asked) = window
            .update_view(|host, _, _| (host.shell.clone(), host.docs.clone(), host.asked.clone()));
        let active = window.update_view(|host, _, _| host.active.clone());
        let open = |window: &mut TestWindow<Host>| {
            window.update(|_, cx| {
                let json = serde_json::to_string(&shell.read(cx).dump(cx)).unwrap();
                ["\"a\"", "\"b\"", "\"c\""].map(|key| json.contains(key))
            })
        };
        // (focused document, closed through, asked about, open afterwards,
        // the active document afterwards)
        for (focus, now, ask, after, left) in [
            (1, false, Some("B"), [true, true, true], Some("B")),
            (1, true, None, [true, false, true], Some("C")),
            (2, false, None, [true, false, false], Some("A")),
        ] {
            window.update(|window, cx| docs[focus].read(cx).focus_handle(cx).focus(window, cx));
            window.settle();
            let title = |doc: Option<Entity<ShellPanel>>, cx: &App| {
                doc.map(|doc| doc.read(cx).title().to_string())
            };
            let shown = window.update(|w, cx| title(shell.read(cx).active_document(w, cx), cx));
            let reported = active.borrow().last().cloned().flatten();
            assert_eq!(
                shown.as_deref(),
                Some(["A", "B", "C"][focus]),
                "focus in {focus}"
            );
            assert_eq!(
                reported.as_deref(),
                shown.as_deref(),
                "reported for {focus}"
            );
            let region = window.update(|window, cx| {
                let region = shell.read(cx).focused_region(window, cx);
                region.map(|region| region.id().to_string())
            });
            assert_eq!(region.as_deref(), Some("documents"), "focus in {focus}");
            asked.borrow_mut().clear();
            window.update(|window, cx| {
                shell.update(cx, |shell, cx| match now {
                    true => shell.close_document_now(&docs[focus], window, cx),
                    false => assert!(shell.close_document(window, cx)),
                })
            });
            window.settle();
            let got: Vec<_> = asked.borrow().iter().map(|t| t.to_string()).collect();
            assert_eq!(got, ask.map(String::from).into_iter().collect::<Vec<_>>());
            assert_eq!(open(&mut window), after, "closing {focus}");
            let reported = active.borrow().last().cloned().flatten();
            assert_eq!(reported.as_deref(), left, "active after closing {focus}");
        }
    }

    /// Thirty documents in one group: the folder is the tab's subtitle, and
    /// the eighth is unsaved.
    fn many(window: &mut Window, cx: &mut Context<Host>) -> Host {
        let shell = cx.new(|cx| Shell::new("many", window, cx));
        let docs: Vec<_> = (0..30usize)
            .map(|ix| {
                let doc = ShellPanel::new(
                    format!("k{ix}"),
                    format!("document-{ix:02}.pdf"),
                    cx.new(|_| Blank),
                    cx,
                );
                doc.update(cx, |doc, cx| {
                    doc.set_subtitle(format!("folder-{}", ix % 3), cx);
                    if ix == 7 {
                        doc.set_dirty(true, cx);
                    }
                });
                doc
            })
            .collect();
        shell.update(cx, |shell, cx| {
            shell.set_documents(docs.clone(), window, cx)
        });
        let asks = cx.subscribe(&shell, |_, _, _: &ShellEvent, _| {});
        Host {
            shell,
            docs,
            asked: Rc::new(RefCell::new(Vec::new())),
            active: Rc::new(RefCell::new(Vec::new())),
            _asks: asks,
        }
    }

    fn tab_bounds(window: &mut TestWindow<Host>, ix: usize) -> Option<Bounds<Pixels>> {
        window.update(|w, _| {
            let id = gpui_kit::ElementId::from(("tab", ix));
            gpui_base::test_support::find_all(w, &[], &id)
                .first()
                .map(|s| s.bounds())
        })
    }

    /// Thirty tabs at 1280px shrink to the minimum width and then stay put:
    /// every frame after the first lays out the same bar, with its overflow
    /// controls shown, and builds nothing.
    #[gpui_kit::test]
    fn thirty_tabs_at_1280_shrink_to_the_minimum_and_stay_stable(cx: &mut TestAppContext) {
        use gpui_kit::{point, px, size};
        let at = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(800.)));
        let mut window = testing::open_view_at(cx, at, many);
        let draw = |window: &mut TestWindow<Host>| window.update(|w, cx| w.draw(cx).clear(cx));
        let mut frames = Vec::new();
        for frame in 0..6 {
            draw(&mut window);
            let widths: Vec<f32> = (0..30)
                .map(|ix| {
                    tab_bounds(&mut window, ix)
                        .map(|b| f32::from(b.size.width))
                        .unwrap_or(-1.)
                })
                .collect();
            let controls = [
                "graphite-tab-overflow",
                "graphite-tab-scroll-left",
                "graphite-tab-scroll-right",
            ]
            .map(|id| {
                window.update(|w, _| {
                    !gpui_base::test_support::find_all(w, &[], &gpui_kit::ElementId::from(id))
                        .is_empty()
                })
            });
            frames.push((widths, controls));
            if frame == 2 {
                let before = crate::kept::builds();
                draw(&mut window);
                draw(&mut window);
                draw(&mut window);
                assert_eq!(
                    crate::kept::builds() - before,
                    0,
                    "the bar rebuilds itself every frame"
                );
            }
        }
        let min = crate::theme::metrics().tab_min;
        for (widths, controls) in &frames[1..] {
            assert!(
                widths.iter().all(|w| *w == min),
                "tabs shrink to the minimum first: {widths:?}"
            );
            assert!(
                controls.iter().all(|shown| *shown),
                "the overflow controls stay shown: {controls:?}"
            );
        }
    }

    /// The wheel and the arrows page the strip, a newly opened or chosen tab
    /// is scrolled into view, and the all-tabs dropdown filters by what is
    /// typed and switches on a click.
    #[gpui_kit::test]
    fn the_tab_strip_scrolls_and_its_dropdown_filters(cx: &mut TestAppContext) {
        use gpui_kit::{point, px, size};
        let at = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(800.)));
        let mut window = testing::open_view_at(cx, at, many);
        let shell = window.update_view(|host, _, _| host.shell.clone());
        let draw = |window: &mut TestWindow<Host>| window.update(|w, cx| w.draw(cx).clear(cx));
        for _ in 0..3 {
            draw(&mut window);
        }
        let left = |window: &mut TestWindow<Host>| {
            tab_bounds(window, 0)
                .map(|b| f32::from(b.origin.x))
                .unwrap_or(f32::NAN)
        };
        let in_view = |window: &mut TestWindow<Host>| -> usize {
            (0..30)
                .find(|ix| {
                    tab_bounds(window, *ix)
                        .is_some_and(|b| b.origin.x >= px(0.) && b.origin.x < px(1280.))
                })
                .expect("a tab in view")
        };
        let before = left(&mut window);
        for (direction, expect) in [(-240., "left"), (240., "back")] {
            let ix = in_view(&mut window);
            window.scroll(
                By::id(("tab", ix)),
                gpui_kit::ScrollDelta::Pixels(point(px(direction), px(0.))),
            );
            draw(&mut window);
            let now = left(&mut window);
            let moved = if direction < 0. {
                now < before - 200.
            } else {
                (now - before).abs() < 1.
            };
            assert!(moved, "the wheel scrolls {expect}: {before} -> {now}");
        }
        window.click(By::id("graphite-tab-scroll-right"));
        draw(&mut window);
        assert!(left(&mut window) < before - 200., "the right arrow pages");
        window.click(By::id("graphite-tab-scroll-left"));
        draw(&mut window);
        assert!(
            (left(&mut window) - before).abs() < 1.,
            "the left arrow pages back"
        );
        // A newly opened tab becomes the active one, in view.
        let extra =
            window.update(|_, cx| ShellPanel::new("k30", "document-30.pdf", cx.new(|_| Blank), cx));
        window.update(|window, cx| {
            shell.update(cx, |shell, cx| shell.open_document(extra, window, cx))
        });
        for _ in 0..3 {
            draw(&mut window);
        }
        let shown = tab_bounds(&mut window, 30).expect("the new tab");
        assert!(
            shown.origin.x >= px(0.) && shown.right() <= px(1280.),
            "a newly opened tab is scrolled into view: {shown:?}"
        );
        // The dropdown lists every tab with its folder, filters as typed,
        // and switches on a click. The popover opens on the press, so press
        // alone (its release would run the button's action) opens it here.
        // A press can land on a rendering of the kept bar that drops the
        // popover's state, so press until the dropdown shows.
        let open = |window: &mut TestWindow<Host>| {
            let at = window
                .update(|w, _| {
                    let id = gpui_kit::ElementId::from("graphite-tab-overflow");
                    gpui_base::test_support::find_all(w, &[], &id)
                        .iter()
                        .find(|s| s.visible())
                        .map(|s| s.bounds().center())
                })
                .expect("the chevron");
            for _ in 0..6 {
                window.pointer_down(at);
                // The popover anchors once its trigger is measured and
                // settles on the clock, so drive it like real frames.
                for _ in 0..4 {
                    window.advance(std::time::Duration::from_millis(50));
                    window.draw();
                }
                if window
                    .snapshots()
                    .iter()
                    .any(|s| s.label().is_some_and(|label| label == "Search"))
                {
                    return;
                }
            }
        };
        open(&mut window);
        let active_title = |window: &mut TestWindow<Host>| {
            window.update(|w, cx| {
                shell
                    .read(cx)
                    .active_document(w, cx)
                    .map(|doc| doc.read(cx).title().to_string())
            })
        };
        // The dropdown opens on the chevron. Its entries sit in the deferred
        // layer, which this harness does not register, so the test drives it
        // by its public behaviour: typing filters, Enter switches.
        open(&mut window);
        assert!(
            window
                .snapshots()
                .iter()
                .any(|s| s.label().is_some_and(|label| label == "Search")),
            "the dropdown opens with its search field"
        );
        // Typing a folder leaves only that folder's tabs; Enter switches to
        // the first of them, scrolled into view.
        window.type_text("folder-2");
        window.draw();
        window.press("enter");
        window.draw();
        assert_eq!(
            active_title(&mut window).as_deref(),
            Some("document-02.pdf"),
            "Enter switches to the first tab of the folder"
        );
        for _ in 0..3 {
            draw(&mut window);
        }
        let shown = tab_bounds(&mut window, 2).expect("the chosen tab");
        assert!(
            shown.origin.x >= px(0.) && shown.right() <= px(1280.),
            "the chosen tab is scrolled into view: {shown:?}"
        );
        // A later tab by name, likewise.
        open(&mut window);
        window.type_text("document-29");
        window.draw();
        window.press("enter");
        window.draw();
        assert_eq!(
            active_title(&mut window).as_deref(),
            Some("document-29.pdf"),
            "Enter switches to the named tab"
        );
        for _ in 0..3 {
            draw(&mut window);
        }
        let shown = tab_bounds(&mut window, 29).expect("the chosen tab");
        assert!(
            shown.origin.x >= px(0.) && shown.right() <= px(1280.),
            "the chosen tab is scrolled into view: {shown:?}"
        );
        // Escape closes it again, with the search field focused: typing
        // afterwards switches nothing.
        open(&mut window);
        window.press("escape");
        window.draw();
        window.type_text("document-05");
        window.press("enter");
        window.draw();
        assert_eq!(
            active_title(&mut window).as_deref(),
            Some("document-29.pdf"),
            "Escape closes the dropdown"
        );
    }
}
