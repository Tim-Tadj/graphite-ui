//! The application shell: a dock of left, right and bottom panels around a
//! tabbed document area, one saveable [`AppState`], and F6 cycling through
//! focus regions. Wraps Kit's dock; the look is Graphite's.
mod panel;
mod regions;
mod state;
mod tabs;

use crate::Command;
use crate::strings::Text;
use gpui_kit::base::dock::{
    DockArea, DockEvent, DockLayout, PaneNode, PaneRef, PaneTree, PanelId, PanelView,
};
use gpui_kit::component::dock::{DockSkin, DockToggleEvent};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Pixels,
    Render, Result, SharedString, Styled, Subscription, Window, div,
};
use std::rc::Rc;
use std::sync::Arc;

pub use gpui_kit::base::dock::{DockAreaState, DockPlacement};
pub use panel::ShellPanel;
pub use regions::{BOTTOM, DOCUMENTS, LEFT, RIGHT, Region};
pub use state::{AppState, WindowState};

/// Sent when the layout changed, so the application can save its state.
pub enum ShellEvent {
    Changed,
}

pub struct Shell {
    area: Entity<DockArea>,
    regions: Vec<Region>,
    _changed: [Subscription; 2],
}

impl EventEmitter<ShellEvent> for Shell {}

impl Shell {
    pub fn new(id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        panel::register(cx);
        let area = cx.new(|cx| {
            let renderer = Rc::new(tabs::Skin {
                inner: DockSkin::new(cx),
                area: cx.weak_entity(),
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
        ];
        let mut shell = Self {
            area,
            regions: Vec::new(),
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
                Region::new(id, label.get(), move |cx| {
                    shown(area.read(cx), placement, None, cx)?.focus(cx)
                })
                .at(order),
            );
        }
        shell
    }

    /// Fills a panel area with `panels`, as tabs of one group. `size` is the
    /// width of a left or right panel and the height of a bottom one.
    pub fn set_panels(
        &mut self,
        placement: DockPlacement,
        panels: impl IntoIterator<Item = Entity<ShellPanel>>,
        size: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layout = panels
            .into_iter()
            .fold(DockLayout::tabs(), |layout, panel| layout.panel(panel));
        self.area.update(cx, |area, cx| {
            area.set_dock(placement, layout, window, cx);
            if placement != DockPlacement::Center {
                area.set_dock_size(placement, size, window, cx);
                if !area.is_dock_open(placement) {
                    area.toggle_dock(placement, window, cx);
                }
            }
        });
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

    /// Closes the document that has focus, or else the first one open;
    /// `false` when there is none or it cannot be closed.
    pub fn close_document(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(document) = self.document(window, cx) else {
            return false;
        };
        self.area.update(cx, |area, cx| {
            area.remove_panel(document, window, cx);
        });
        true
    }

    fn document(&self, window: &Window, cx: &App) -> Option<Entity<ShellPanel>> {
        let panel = shown(self.area.read(cx), DockPlacement::Center, Some(window), cx)?;
        let document = panel.view().downcast::<ShellPanel>().ok()?;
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
            (region.focus)(cx).is_some_and(|focus| focus.contains_focused(window, cx))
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
        cx.set_global(panel::Restoring(Rc::new(restore)));
        let loaded = self.area.update(cx, |area, cx| area.load(dock, window, cx));
        cx.remove_global::<panel::Restoring>();
        loaded
    }

    fn run_on(
        this: &Entity<Self>,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = this.clone();
        move |window, cx| this.update(cx, |shell, cx| act(shell, window, cx))
    }

    /// `view.next_region`, `view.previous_region`, `window.close_document` and
    /// `view.toggle_{left,right,bottom}_panel`, for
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
        let doc = this.clone();
        commands.push(
            Command::new("window.close_document", Text::CloseDocument.get())
                .shortcut("ctrl-w")
                .enabled_when(move |window, cx| doc.read(cx).document(window, cx).is_some())
                .on_run(Self::run_on(this, |s, w, cx| {
                    s.close_document(w, cx);
                })),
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
            let state = this.clone();
            commands.push(
                Command::new(id, label.get())
                    .checked_when(move |_, cx| state.read(cx).is_open(placement, cx))
                    .on_run(Self::run_on(this, move |s, w, cx| {
                        s.toggle_panels(placement, w, cx)
                    })),
            );
        }
        commands
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.area.clone())
    }
}

/// The panel on show in `placement`: in the group holding focus, else in the
/// first group. `None` for a closed dock.
fn shown(
    area: &DockArea,
    placement: DockPlacement,
    window: Option<&Window>,
    cx: &App,
) -> Option<Shown> {
    if placement != DockPlacement::Center && !area.is_dock_open(placement) {
        return None;
    }
    let mut groups = Vec::new();
    collect(area.layout(placement)?, &mut groups);
    let panels: Vec<Arc<dyn PanelView>> = groups
        .into_iter()
        .filter_map(|(panels, at)| area.panel(*panels.get(at)?).cloned())
        .collect();
    let focused = window.and_then(|window| {
        panels
            .iter()
            .find(|panel| panel.focus_handle(cx).contains_focused(window, cx))
    });
    focused.or(panels.first()).cloned().map(Shown)
}

struct Shown(Arc<dyn PanelView>);

impl Shown {
    fn focus(&self, cx: &App) -> Option<gpui_kit::FocusHandle> {
        Some(self.0.focus_handle(cx))
    }

    fn view(&self) -> AnyView {
        self.0.view()
    }
}

fn collect(tree: &PaneTree, out: &mut Vec<(Vec<PanelId>, usize)>) {
    fn walk(node: &PaneNode, out: &mut Vec<(Vec<PanelId>, usize)>) {
        match node.kind() {
            PaneRef::Split { children, .. } => children.iter().for_each(|child| walk(child, out)),
            PaneRef::Tabs { panels, active_ix } => out.push((panels.to_vec(), active_ix)),
        }
    }
    walk(tree.root(), out);
}
