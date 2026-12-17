//! Icon rails: a dock whose panels are chosen by one icon each, on a rail
//! beside the side docks or as a strip along the bottom one. The icon opens
//! its panel, a second click collapses the dock, a drag moves the panel to
//! another rail, and the context menu moves, hides or resets.
use super::Shell;
use super::panel::ShellPanel;
use crate::button::{Join, Variant, control, tooltip};
use crate::display::key_label;
use crate::kept::KeptSlot;
use crate::strings::Text;
use crate::theme::{self, palette};
use crate::{Commands, Glyph, Menu, MenuItem, context_menu, icon};
use gpui_kit::base::dock::{DockPlacement, PanelId, PanelView, TabGroupContext};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, ElementId, Entity, FocusHandle, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, WeakEntity, Window, div, px, relative,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

/// How the panels of one dock are chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockTabs {
    /// A tab strip over the dock, with the title of each panel.
    #[default]
    Tabs,
    /// One icon per panel on a rail, which stays when the dock is collapsed.
    Rail,
    /// No rail and no tab strip: the dock is closed away, as in full screen.
    Hidden,
}

/// State shared by the shell and the dock it draws.
#[derive(Default)]
pub(super) struct Shared {
    modes: RefCell<HashMap<DockPlacement, DockTabs>>,
    /// What the document area shows while no document is open.
    pub vacant: RefCell<Option<gpui_kit::AnyView>>,
    /// The root of the document area while no document is open in it.
    pub empty: Cell<Option<gpui_kit::base::dock::NodeId>>,
    /// Another window's document tab dragged over this shell.
    pub hover: RefCell<Option<super::tear::Hover>>,
    /// Where it would land, as the shell last found.
    pub landing: Cell<Option<super::tear::Slot>>,
    /// Where each document group's strip was last drawn.
    pub strips: RefCell<HashMap<gpui_kit::base::dock::NodeId, super::tear::Strip>>,
    /// A rail icon is being dragged, so Escape may cancel it.
    dragging: Cell<bool>,
}

impl Shared {
    pub fn set_mode(&self, placement: DockPlacement, tabs: DockTabs) {
        self.modes.borrow_mut().insert(placement, tabs);
    }

    /// Whether a rail icon was being dragged, which ends that.
    pub fn take_drag(&self) -> bool {
        self.dragging.replace(false)
    }

    pub fn mode(&self, placement: DockPlacement) -> DockTabs {
        self.modes
            .borrow()
            .get(&placement)
            .copied()
            .unwrap_or_default()
    }
}

/// What a dragged rail icon carries.
#[derive(Clone)]
struct Drag(PanelId);

struct Ghost(Glyph);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui_kit::IntoElement {
        let (p, m) = (palette(), theme::metrics());
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(m.control + m.s4))
            .rounded(px(m.radius))
            .bg(p.surface)
            .border_1()
            .border_color(p.border_strong)
            .opacity(0.9)
            .child(icon(self.0, m.icon_md))
    }
}

pub(super) struct Entry {
    /// Its place in the group, which a drop onto the icon takes.
    pub at: usize,
    pub id: PanelId,
    pub panel: Entity<ShellPanel>,
}

impl Entry {
    /// The visible panels of a group, in order.
    pub fn of(panels: &[Arc<dyn PanelView>], cx: &App) -> Vec<Self> {
        let visible = panels
            .iter()
            .enumerate()
            .filter(|(_, view)| view.visible(cx));
        visible
            .filter_map(|(at, view)| {
                let panel = view.view().downcast::<ShellPanel>().ok()?;
                Some(Self {
                    at,
                    id: view.panel_id(cx),
                    panel,
                })
            })
            .collect()
    }
}

/// What a strip draws: its entries (place, id, key, title, glyph, count,
/// shortcut), the one on show, whether the dock is open, its label and the theme.
#[derive(PartialEq)]
pub(super) struct StripKey {
    placement: DockPlacement,
    #[allow(clippy::type_complexity)]
    entries: Vec<(
        usize,
        PanelId,
        SharedString,
        SharedString,
        Glyph,
        Option<usize>,
        Option<SharedString>,
    )>,
    active: Option<PanelId>,
    open: bool,
    label: SharedString,
    theme: (theme::Palette, theme::Metrics, theme::Typography),
}

/// One rail or strip, ready to draw.
pub(super) struct Strip {
    pub shell: WeakEntity<Shell>,
    pub shared: Rc<Shared>,
    pub placement: DockPlacement,
    pub entries: Vec<Entry>,
    pub active: Option<PanelId>,
    pub open: bool,
}

fn name(placement: DockPlacement) -> &'static str {
    match placement {
        DockPlacement::Left => "left",
        DockPlacement::Right => "right",
        DockPlacement::Bottom => "bottom",
        DockPlacement::Center => "center",
    }
}

impl Strip {
    /// The strip of a tab group, as the bottom dock draws it in its tab bar.
    pub fn of_group(
        group: &TabGroupContext,
        shell: WeakEntity<Shell>,
        shared: Rc<Shared>,
        placement: DockPlacement,
        cx: &App,
    ) -> Self {
        Self {
            shell,
            shared,
            placement,
            entries: Entry::of(group.panels(), cx),
            active: group.active_panel().map(|panel| panel.panel_id(cx)),
            open: !group.is_collapsed(),
        }
    }

    fn vertical(&self) -> bool {
        self.placement != DockPlacement::Bottom
    }

    fn label(&self) -> SharedString {
        match self.placement {
            DockPlacement::Left => Text::LeftPanel.get(),
            DockPlacement::Right => Text::RightPanel.get(),
            _ => Text::BottomPanel.get(),
        }
    }

    /// Where a drop on the strip itself puts the panel: at the end.
    fn drop_target(&self, frame: Stateful<Div>) -> Stateful<Div> {
        let (shell, shared, placement) = (self.shell.clone(), self.shared.clone(), self.placement);
        frame
            .drag_over::<Drag>(|style, _, _, _| style.bg(palette().selected))
            .on_drop(move |drag: &Drag, window, cx| {
                shared.dragging.set(false);
                let drag = drag.clone();
                shell
                    .update(cx, |shell, cx| {
                        shell.move_to(drag.0, placement, None, window, cx)
                    })
                    .ok();
            })
    }

    /// Everything the strip's drawing depends on.
    pub fn key(&self, window: &Window, cx: &App) -> StripKey {
        let entries = self.entries.iter().map(|entry| {
            let panel = entry.panel.read(cx);
            let keys = (panel.command())
                .and_then(|id| Commands::get(id, window, cx))
                .and_then(|command| command.shortcut_keys().map(SharedString::from));
            (
                entry.at,
                entry.id,
                panel.key().clone(),
                panel.title().clone(),
                panel.glyph(),
                panel.count(cx),
                keys,
            )
        });
        StripKey {
            placement: self.placement,
            entries: entries.collect(),
            active: self.active,
            open: self.open,
            label: self.label(),
            theme: (palette(), theme::metrics(), theme::typography()),
        }
    }

    /// The size the strip takes, for drawing it as a cached view.
    pub fn style(&self) -> StyleRefinement {
        let m = theme::metrics();
        let style = StyleRefinement::default().flex_none();
        match self.vertical() {
            true => style.w(px(m.control + 2. * m.s4)).h_full(),
            false => style.w_full().h(px(m.control)),
        }
    }

    /// The strip as a cached view in `slot`, built again when its key changes.
    pub fn kept(self, slot: &mut KeptSlot<StripKey>, window: &Window, cx: &mut App) -> AnyElement {
        let (key, style) = (self.key(window, cx), self.style());
        slot.element(key, style, move |window, cx| self.render(window, cx), cx)
    }

    pub fn render(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        let (p, m) = (palette(), theme::metrics());
        let place = name(self.placement);
        let handles: Rc<Vec<FocusHandle>> = Rc::new(
            self.entries
                .iter()
                .map(|entry| {
                    let key = entry.panel.read(cx).key().clone();
                    let id = ElementId::Name(format!("rail-focus-{place}-{key}").into());
                    window
                        .use_keyed_state(id, cx, |_, cx| cx.focus_handle())
                        .read(cx)
                        .clone()
                })
                .collect(),
        );
        let stop = self
            .entries
            .iter()
            .position(|entry| self.open && Some(entry.id) == self.active)
            .unwrap_or(0);
        let buttons: Vec<AnyElement> = (0..self.entries.len())
            .map(|at| self.button(at, stop == at, &handles, window, cx))
            .collect();
        let frame = div()
            .id(ElementId::Name(format!("rail-{place}").into()))
            .role(Role::TabList)
            .aria_label(self.label())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(m.s2))
            .bg(p.sunken)
            .border_color(p.border)
            .map(|this| match self.placement {
                DockPlacement::Left => this.border_r_1(),
                DockPlacement::Right => this.border_l_1(),
                _ => this.border_b_1(),
            })
            .map(|this| match self.vertical() {
                true => this
                    .flex_col()
                    .w(px(m.control + 2. * m.s4))
                    .h_full()
                    .py(px(m.s4)),
                false => this.w_full().h(px(m.control)).px(px(m.s4)),
            })
            .children(buttons);
        self.drop_target(frame).into_any_element()
    }

    fn button(
        &self,
        at: usize,
        stop: bool,
        handles: &Rc<Vec<FocusHandle>>,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let (p, m) = (palette(), theme::metrics());
        let entry = &self.entries[at];
        let (key, title, glyph, count, command) = {
            let panel = entry.panel.read(cx);
            (
                panel.key().clone(),
                panel.title().clone(),
                panel.glyph(),
                panel.count(cx),
                panel.command().cloned(),
            )
        };
        let keys = command
            .and_then(|id| Commands::get(&id, window, cx))
            .and_then(|command| command.shortcut_keys().map(key_label));
        let tip: SharedString = match keys {
            Some(keys) => format!("{title} ({keys})").into(),
            None => title.clone(),
        };
        let label: SharedString = match count {
            Some(count) => format!("{title} ({count})").into(),
            None => title,
        };
        let selected = self.open && Some(entry.id) == self.active;
        let (shell, placement, id, entry_at) =
            (self.shell.clone(), self.placement, entry.id, entry.at);
        let vertical = self.vertical();
        let hit = px(m.control + m.s4);
        let button = control(
            ElementId::Name(format!("rail-{}-{key}", name(placement)).into()),
            Variant::Ghost,
            false,
            selected,
            false,
            Join::None,
        )
        .track_focus(&handles[at])
        .tab_stop(stop)
        .role(Role::Tab)
        .accessibility_label(label)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .text_color(if selected { p.text } else { p.muted })
        .map(|this| match vertical {
            true => this.w_full().h(hit),
            false => this.h_full().w(hit),
        })
        .child(icon(glyph, m.icon_md))
        .when(selected, |this| {
            let bar = div().absolute().bg(p.accent);
            this.child(match placement {
                DockPlacement::Left => bar.left_0().top_0().bottom_0().w(px(m.s2)),
                DockPlacement::Right => bar.right_0().top_0().bottom_0().w(px(m.s2)),
                _ => bar.top_0().left_0().right_0().h(px(m.s2)),
            })
        })
        .when_some(count, |this, count| {
            let shown = if count > 99 {
                "99+".into()
            } else {
                count.to_string()
            };
            let chip = px(m.status_chip - m.s6);
            this.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(chip)
                    .min_w(chip)
                    .px(px(m.s2))
                    .rounded_full()
                    .bg(p.accent)
                    .text_color(p.on_accent)
                    .text_size(px(theme::typography().small))
                    .line_height(relative(1.))
                    .child(shown),
            )
        })
        .on_click({
            let shell = shell.clone();
            move |_, window, cx| {
                shell
                    .update(cx, |shell, cx| shell.press(placement, id, window, cx))
                    .ok();
            }
        })
        .on_key_down({
            let handles = handles.clone();
            move |event: &KeyDownEvent, window, cx| {
                let (before, after) = if vertical {
                    ("up", "down")
                } else {
                    ("left", "right")
                };
                let last = handles.len() - 1;
                let key = event.keystroke.key.as_str();
                let to = match key {
                    k if k == before => at.saturating_sub(1),
                    k if k == after => (at + 1).min(last),
                    "home" => 0,
                    "end" => last,
                    _ => return,
                };
                handles[to].focus(window, cx);
                cx.stop_propagation();
            }
        })
        .on_drag(Drag(id), {
            let shared = self.shared.clone();
            move |_, _, _, cx| {
                shared.dragging.set(true);
                cx.new(|_| Ghost(glyph))
            }
        })
        .drag_over::<Drag>(|style, _, _, _| style.bg(palette().selected))
        .on_drop({
            let (shell, shared) = (shell.clone(), self.shared.clone());
            move |drag: &Drag, window, cx| {
                shared.dragging.set(false);
                let drag = drag.clone();
                shell
                    .update(cx, |shell, cx| {
                        shell.move_to(drag.0, placement, Some(entry_at), window, cx)
                    })
                    .ok();
                cx.stop_propagation();
            }
        });
        let button = tooltip(button, Some(tip));
        context_menu(button, move |_, _| menu(&shell, placement, id)).into_any_element()
    }
}

fn menu(shell: &WeakEntity<Shell>, from: DockPlacement, id: PanelId) -> Menu {
    let go = |to: DockPlacement, label: Text| {
        let shell = shell.clone();
        MenuItem::new(label.get())
            .disabled(from == to)
            .on_click(move |_, window, cx| {
                shell
                    .update(cx, |shell, cx| shell.move_to(id, to, None, window, cx))
                    .ok();
            })
    };
    let (hide, reset) = (shell.clone(), shell.clone());
    Menu::new()
        .item(go(DockPlacement::Left, Text::PanelMoveLeft))
        .item(go(DockPlacement::Right, Text::PanelMoveRight))
        .item(go(DockPlacement::Bottom, Text::PanelMoveBottom))
        .separator()
        .item(
            MenuItem::new(Text::PanelHide.get()).on_click(move |_, window, cx| {
                hide.update(cx, |shell, cx| shell.hide(id, window, cx)).ok();
            }),
        )
        .item(
            MenuItem::new(Text::ResetLayout.get()).on_click(move |_, window, cx| {
                reset
                    .update(cx, |shell, cx| shell.reset_layout(window, cx))
                    .ok();
            }),
        )
}
