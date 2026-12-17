//! What the shell does to its docks: pressing a rail icon, moving a panel,
//! hiding one, and putting the layout back as the application first set it.
use super::panel::ShellPanel;
use super::rail::{DockTabs, Entry, Strip};
use super::{Shell, ShellEvent, first_group, groups};
use gpui_kit::base::dock::{
    DockLayout, DockPlacement, InsertTarget, NodeId, PaneNode, PaneRef, PanelId, PanelView,
};
use gpui_kit::{AnyElement, App, Axis, Context, Entity, Pixels, Window, px};
use std::sync::Arc;

/// The default width, or height for the bottom dock, of a dock that a panel
/// is moved to before the application has sized it.
const DEFAULT_SIZE: [(DockPlacement, f32); 3] = [
    (DockPlacement::Left, 240.),
    (DockPlacement::Right, 300.),
    (DockPlacement::Bottom, 260.),
];

/// The panels a dock was filled with, which Reset layout puts back.
pub(super) struct Preset {
    pub placement: DockPlacement,
    pub panels: Vec<Entity<ShellPanel>>,
    pub size: Pixels,
}

/// A dock taken away while hidden, put back as it was when it is shown again.
pub(super) struct HiddenDock {
    pub layout: HiddenLayout,
    pub size: Pixels,
    pub open: bool,
}

pub(super) enum HiddenLayout {
    Split {
        axis: Axis,
        children: Vec<(HiddenLayout, Option<Pixels>)>,
    },
    Tabs {
        panels: Vec<Entity<ShellPanel>>,
        active: usize,
    },
}

impl HiddenLayout {
    fn into_layout(self) -> DockLayout {
        match self {
            Self::Split { axis, children } => {
                let split = match axis {
                    Axis::Horizontal => DockLayout::h_split(),
                    Axis::Vertical => DockLayout::v_split(),
                };
                children.into_iter().fold(split, |split, (child, size)| {
                    split.child(child.into_layout(), size)
                })
            }
            Self::Tabs { panels, active } => panels
                .into_iter()
                .fold(DockLayout::tabs(), |layout, panel| layout.panel(panel))
                .active_index(active),
        }
    }
}

impl Shell {
    /// Chooses how the panels of a side or bottom dock are picked. A hidden
    /// dock is taken away, so it keeps no layout size in any placement; the
    /// mode that shows it again puts it back at its old size.
    pub fn set_dock_tabs(
        &mut self,
        placement: DockPlacement,
        tabs: DockTabs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.shared.mode(placement);
        if tabs == DockTabs::Hidden && previous != DockTabs::Hidden {
            self.hide_dock(placement, window, cx);
        } else if tabs != DockTabs::Hidden && previous == DockTabs::Hidden {
            self.show_dock(placement, window, cx);
        }
        self.shared.set_mode(placement, tabs);
        cx.notify();
    }

    fn hide_dock(&mut self, placement: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        let area = self.area.read(cx);
        let Some(size) = area.dock_size(placement) else {
            return;
        };
        let open = area.is_dock_open(placement);
        let Some(layout) = area
            .layout(placement)
            .and_then(|tree| self.hidden_layout(tree.root(), cx))
        else {
            return;
        };
        self.hidden_docks
            .insert(placement, HiddenDock { layout, size, open });
        self.area.update(cx, |area, cx| {
            area.remove_dock(placement, window, cx);
        });
    }

    fn hidden_layout(&self, node: &PaneNode, cx: &App) -> Option<HiddenLayout> {
        match node.kind() {
            PaneRef::Split {
                axis,
                children,
                sizes,
            } => {
                let children: Vec<_> = children
                    .iter()
                    .zip(sizes.iter())
                    .filter_map(|(child, size)| {
                        self.hidden_layout(child, cx).map(|child| (child, *size))
                    })
                    .collect();
                (!children.is_empty()).then_some(HiddenLayout::Split { axis, children })
            }
            PaneRef::Tabs { panels, active_ix } => {
                let active_id = panels.get(active_ix).copied();
                let panels: Vec<_> = panels
                    .iter()
                    .filter_map(|id| self.panel_entity(*id, cx).map(|panel| (*id, panel)))
                    .collect();
                let active = panels
                    .iter()
                    .position(|(id, _)| Some(*id) == active_id)
                    .unwrap_or(0);
                Some(HiddenLayout::Tabs {
                    panels: panels.into_iter().map(|(_, panel)| panel).collect(),
                    active,
                })
            }
        }
    }

    fn show_dock(&mut self, placement: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dock) = self.hidden_docks.remove(&placement) else {
            return;
        };
        self.area.update(cx, |area, cx| {
            area.set_dock(placement, dock.layout.into_layout(), window, cx);
            area.set_dock_size(placement, dock.size, window, cx);
            if !dock.open {
                area.toggle_dock(placement, window, cx);
            }
        });
    }

    pub fn dock_tabs(&self, placement: DockPlacement) -> DockTabs {
        self.shared.mode(placement)
    }

    /// The dock holding the panel with `key`, or `None` for a document or an
    /// unknown key.
    pub fn panel_placement(&self, key: &str, cx: &App) -> Option<DockPlacement> {
        let id = self.pinned(key, cx)?.entity_id().into();
        self.placement_of(id, cx)
            .filter(|p| *p != DockPlacement::Center)
    }

    /// Moves the pinned panel `key` to a dock and opens it there.
    pub fn move_panel(
        &mut self,
        key: &str,
        to: DockPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.pinned(key, cx) else {
            return false;
        };
        self.move_to(panel.entity_id().into(), to, None, window, cx);
        true
    }

    /// Hides or shows the pinned panel `key`; showing it opens its dock on it.
    pub fn set_panel_hidden(
        &mut self,
        key: &str,
        hidden: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.pinned(key, cx) else {
            return;
        };
        let id: PanelId = panel.entity_id().into();
        if hidden {
            return self.hide(id, window, cx);
        }
        panel.update(cx, |panel, cx| panel.set_hidden(false, cx));
        if let Some(placement) = self.placement_of(id, cx) {
            self.area
                .update(cx, |area, cx| area.select_panel(id, window, cx));
            self.open_dock(placement, window, cx);
        }
        cx.emit(ShellEvent::Changed);
    }

    /// Puts every pinned panel back where `set_dock` placed it, shown, with
    /// the docks open at their first sizes.
    pub fn reset_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let presets: Vec<_> = self
            .presets
            .iter()
            .map(|preset| (preset.placement, preset.panels.clone(), preset.size))
            .collect();
        for (_, panels, _) in &presets {
            for panel in panels {
                panel.update(cx, |panel, cx| panel.set_hidden(false, cx));
            }
        }
        self.area.update(cx, |area, cx| {
            for (placement, ..) in &presets {
                area.remove_dock(*placement, window, cx);
            }
        });
        for (placement, panels, size) in presets {
            self.set_dock(placement, panels, size, window, cx);
        }
        cx.emit(ShellEvent::Changed);
    }

    pub(super) fn remember(
        &mut self,
        placement: DockPlacement,
        panels: Vec<Entity<ShellPanel>>,
        size: Pixels,
    ) {
        self.presets.retain(|preset| preset.placement != placement);
        self.presets.push(Preset {
            placement,
            panels,
            size,
        });
    }

    fn pinned(&self, key: &str, cx: &App) -> Option<Entity<ShellPanel>> {
        let mut panels = self.presets.iter().flat_map(|preset| &preset.panels);
        panels
            .find(|panel| panel.read(cx).key().as_ref() == key)
            .cloned()
    }

    fn placement_of(&self, id: PanelId, cx: &App) -> Option<DockPlacement> {
        let area = self.area.read(cx);
        [
            DockPlacement::Left,
            DockPlacement::Right,
            DockPlacement::Bottom,
            DockPlacement::Center,
        ]
        .into_iter()
        .find(|placement| {
            area.layout(*placement)
                .is_some_and(|tree| tree.find_panel_node(id).is_some())
        })
    }

    fn open_dock(&mut self, placement: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        self.area.update(cx, |area, cx| {
            if !area.is_dock_open(placement) {
                area.toggle_dock(placement, window, cx);
            }
        });
    }

    /// A click on a rail icon: it opens its panel, or collapses the dock when
    /// its panel is the one on show.
    pub(super) fn press(
        &mut self,
        placement: DockPlacement,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let area = self.area.read(cx);
        let open = area.is_dock_open(placement);
        let shown = area
            .layout(placement)
            .and_then(first_group)
            .is_some_and(|group| group.panels.get(group.active) == Some(&id));
        self.area.update(cx, |area, cx| match (open, shown) {
            (true, true) => area.toggle_dock(placement, window, cx),
            _ => {
                area.select_panel(id, window, cx);
                if !open {
                    area.toggle_dock(placement, window, cx);
                }
            }
        });
    }

    /// Moves a panel to `to` at `index` (the end for `None`), opens that dock
    /// on it and collapses the dock it left when nothing is left to show.
    pub(super) fn move_to(
        &mut self,
        id: PanelId,
        to: DockPlacement,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.placement_of(id, cx) else {
            return;
        };
        let Some(panel) = self.panel_entity(id, cx) else {
            return;
        };
        if from == to && index.is_none() || to == DockPlacement::Center {
            return;
        }
        let Some(node) = self.group_node(to, &panel, window, cx) else {
            return;
        };
        self.area.update(cx, |area, cx| {
            let target = InsertTarget::Tabs {
                node,
                ix: index,
                activate: true,
            };
            area.move_panel(id, target, window, cx);
            area.select_panel(id, window, cx);
        });
        self.open_dock(to, window, cx);
        self.settle(from, window, cx);
        if from != to {
            cx.emit(ShellEvent::PanelMoved { panel, to });
        }
    }

    /// The group that a moved panel joins; a dock without one is made.
    fn group_node(
        &mut self,
        to: DockPlacement,
        panel: &Entity<ShellPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<NodeId> {
        let existing = |shell: &Self, cx: &App| {
            let tree = shell.area.read(cx).layout(to)?;
            first_group(tree).map(|group| group.node)
        };
        if let Some(node) = existing(self, cx) {
            return Some(node);
        }
        self.hidden_docks.remove(&to);
        let size = self.size_of(to);
        let layout = DockLayout::tabs().panel(panel.clone());
        self.area.update(cx, |area, cx| {
            area.set_dock(to, layout, window, cx);
            area.set_dock_size(to, size, window, cx);
        });
        existing(self, cx)
    }

    fn size_of(&self, placement: DockPlacement) -> Pixels {
        let preset = self
            .presets
            .iter()
            .find(|preset| preset.placement == placement);
        let fallback = DEFAULT_SIZE.iter().find(|(p, _)| *p == placement);
        preset
            .map(|preset| preset.size)
            .unwrap_or_else(|| px(fallback.map_or(240., |(_, size)| *size)))
    }

    fn panel_entity(&self, id: PanelId, cx: &App) -> Option<Entity<ShellPanel>> {
        self.area
            .read(cx)
            .panel(id)?
            .view()
            .downcast::<ShellPanel>()
            .ok()
    }

    /// After a panel left `from`: closes it when it has nothing to show.
    fn settle(&mut self, from: DockPlacement, window: &mut Window, cx: &mut Context<Self>) {
        let area = self.area.read(cx);
        let empty = area.layout(from).is_none_or(|tree| {
            groups(tree)
                .iter()
                .all(|group| Entry::of(&self.views(&group.panels, cx), cx).is_empty())
        });
        if empty && area.is_dock_open(from) {
            self.area
                .update(cx, |area, cx| area.toggle_dock(from, window, cx));
        }
    }

    fn views(&self, ids: &[PanelId], cx: &App) -> Vec<Arc<dyn PanelView>> {
        let area = self.area.read(cx);
        ids.iter()
            .filter_map(|id| area.panel(*id).cloned())
            .collect()
    }

    /// Hides a panel; another one of its dock takes its place, or the dock
    /// collapses.
    pub(super) fn hide(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(placement), Some(panel)) = (self.placement_of(id, cx), self.panel_entity(id, cx))
        else {
            return;
        };
        let shown = |shell: &Self, cx: &App| {
            let group = shell
                .area
                .read(cx)
                .layout(placement)
                .and_then(first_group)?;
            Some((group.panels.get(group.active).copied(), group.panels))
        };
        let was_shown = shown(self, cx).is_some_and(|(active, _)| active == Some(id));
        panel.update(cx, |panel, cx| panel.set_hidden(true, cx));
        let next = shown(self, cx).and_then(|(_, panels)| {
            let views = self.views(&panels, cx);
            Entry::of(&views, cx).first().map(|entry| entry.id)
        });
        match next {
            Some(next) if was_shown => self
                .area
                .update(cx, |area, cx| area.select_panel(next, window, cx)),
            Some(_) => {}
            None => self.settle(placement, window, cx),
        }
        cx.emit(ShellEvent::Changed);
    }

    /// The rail of a side dock, drawn beside the dock area.
    pub(super) fn rail(
        &mut self,
        placement: DockPlacement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.shared.mode(placement) != DockTabs::Rail {
            return None;
        }
        let area = self.area.read(cx);
        let group = area.layout(placement).and_then(first_group);
        let views = group.as_ref().map(|group| self.views(&group.panels, cx));
        let views = views.unwrap_or_default();
        let strip = Strip {
            shell: cx.weak_entity(),
            shared: self.shared.clone(),
            placement,
            entries: Entry::of(&views, cx),
            active: group.and_then(|group| group.panels.get(group.active).copied()),
            open: area.is_dock_open(placement),
        };
        let slot = self.rails.entry(placement).or_default();
        Some(strip.kept(slot, window, cx))
    }
}

#[cfg(test)]
mod tests;
