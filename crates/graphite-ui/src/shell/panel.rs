//! The one dockable panel type: a titled view, a document or a side panel.
use crate::strings::Text;
use crate::{Glyph, Menu, text};
use gpui_kit::base::dock::{
    Panel, PanelEvent, PanelInfo, PanelState, PanelView, TabGroup, register_panel,
};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString, Styled, WeakEntity,
    Window, div,
};
use serde::{Deserialize, Serialize};
use std::rc::Rc;
use std::sync::Arc;

const NAME: &str = "GraphitePanel";

/// Builds the view for a panel `key` when a saved layout is loaded.
pub(super) type Restore = Rc<dyn Fn(&str, &mut Window, &mut App) -> Option<AnyView>>;

/// The restore function, and the pinned panels the application built, which
/// a saved layout reuses so that they keep their icon, badge and content.
pub(super) struct Restoring(pub Restore, pub Vec<Entity<ShellPanel>>);
impl Global for Restoring {}

#[derive(Serialize, Deserialize)]
struct Saved {
    key: String,
    title: String,
    closable: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    subtitle: Option<String>,
}

type Badge = Rc<dyn Fn(&App) -> Option<usize>>;

/// The menu a right-click on this panel's tab opens.
pub type TabMenu = Rc<dyn Fn(Entity<ShellPanel>, &mut Window, &mut App) -> Menu>;

/// A view in the dock. `key` names it in saved layouts, so keep it stable; the
/// application's `restore` function turns the key back into the view.
pub struct ShellPanel {
    key: SharedString,
    title: SharedString,
    subtitle: Option<SharedString>,
    closable: bool,
    dirty: bool,
    selected: bool,
    tab_menu: Option<TabMenu>,
    hidden: bool,
    icon: Option<Glyph>,
    shortcut: Option<SharedString>,
    badge: Option<Badge>,
    content: AnyView,
    focus: FocusHandle,
    group: Option<WeakEntity<TabGroup>>,
}

/// Rail settings of a pinned panel, chained on the entity `pinned` returns.
pub trait RailPanel {
    /// The glyph of its rail icon; a panel without one shows a generic glyph.
    fn icon(self, glyph: Glyph, cx: &mut App) -> Self;
    /// The command whose current shortcut the rail icon's tooltip shows.
    fn shortcut_of(self, command: impl Into<SharedString>, cx: &mut App) -> Self;
    /// A count over the rail icon, drawn while it is `Some` and above zero.
    fn badge(self, count: impl Fn(&App) -> Option<usize> + 'static, cx: &mut App) -> Self;
}

impl RailPanel for Entity<ShellPanel> {
    fn icon(self, glyph: Glyph, cx: &mut App) -> Self {
        self.update(cx, |panel, _| panel.icon = Some(glyph));
        self
    }
    fn shortcut_of(self, command: impl Into<SharedString>, cx: &mut App) -> Self {
        self.update(cx, |panel, _| panel.shortcut = Some(command.into()));
        self
    }
    fn badge(self, count: impl Fn(&App) -> Option<usize> + 'static, cx: &mut App) -> Self {
        self.update(cx, |panel, _| panel.badge = Some(Rc::new(count)));
        self
    }
}

impl ShellPanel {
    /// A document: its tab can be closed.
    pub fn new(
        key: impl Into<SharedString>,
        title: impl Into<SharedString>,
        content: impl Into<AnyView>,
        cx: &mut App,
    ) -> Entity<Self> {
        Self::build(key.into(), title.into(), true, content.into(), cx)
    }

    /// A side or bottom panel: it stays until the application removes it.
    pub fn pinned(
        key: impl Into<SharedString>,
        title: impl Into<SharedString>,
        content: impl Into<AnyView>,
        cx: &mut App,
    ) -> Entity<Self> {
        Self::build(key.into(), title.into(), false, content.into(), cx)
    }

    fn build(
        key: SharedString,
        title: SharedString,
        closable: bool,
        content: AnyView,
        cx: &mut App,
    ) -> Entity<Self> {
        cx.new(|cx| Self {
            key,
            title,
            subtitle: None,
            closable,
            dirty: false,
            selected: false,
            tab_menu: None,
            hidden: false,
            icon: None,
            shortcut: None,
            badge: None,
            content,
            focus: cx.focus_handle(),
            group: None,
        })
    }

    pub fn key(&self) -> &SharedString {
        &self.key
    }

    pub fn title(&self) -> &SharedString {
        &self.title
    }

    pub fn subtitle(&self) -> Option<&SharedString> {
        self.subtitle.as_ref()
    }

    pub fn set_subtitle(&mut self, subtitle: impl Into<SharedString>, cx: &mut Context<Self>) {
        let subtitle = subtitle.into();
        self.subtitle = (!subtitle.is_empty()).then_some(subtitle);
        self.changed(cx);
    }

    pub fn is_closable(&self) -> bool {
        self.closable
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    pub(super) fn glyph(&self) -> Glyph {
        self.icon.unwrap_or(Glyph::Sidebar)
    }

    pub(super) fn command(&self) -> Option<&SharedString> {
        self.shortcut.as_ref()
    }

    pub(super) fn count(&self, cx: &App) -> Option<usize> {
        self.badge.as_ref()?(cx).filter(|count| *count > 0)
    }

    pub(super) fn set_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if self.hidden != hidden {
            self.hidden = hidden;
            self.changed(cx);
        }
    }

    pub fn set_title(&mut self, title: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.title = title.into();
        self.changed(cx);
    }

    /// Shows an unsaved-changes marker on the tab.
    pub fn set_dirty(&mut self, dirty: bool, cx: &mut Context<Self>) {
        if self.dirty != dirty {
            self.dirty = dirty;
            self.changed(cx);
        }
    }

    pub fn is_selected(&self) -> bool {
        self.selected
    }

    pub(super) fn set_selected(&mut self, selected: bool, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            self.changed(cx);
        }
    }

    /// The menu a right-click on this panel's tab opens.
    pub fn set_tab_menu(&mut self, menu: TabMenu) {
        self.tab_menu = Some(menu);
    }

    pub(super) fn tab_menu(&self) -> Option<TabMenu> {
        self.tab_menu.clone()
    }

    /// The tab bar is drawn by the group, which only redraws when told.
    fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(group) = &self.group {
            group.update(cx, |_, cx| cx.notify()).ok();
        }
    }
}

impl EventEmitter<PanelEvent> for ShellPanel {}

impl Focusable for ShellPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Panel for ShellPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }

    fn closable(&self, _: &App) -> bool {
        self.closable
    }

    fn visible(&self, _: &App) -> bool {
        !self.hidden
    }

    fn zoomable(&self, _: &App) -> bool {
        false
    }

    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, _: &mut Context<Self>) {
        self.group = Some(group);
    }

    fn dump(&self, _: &App) -> PanelState {
        let saved = Saved {
            key: self.key.to_string(),
            title: self.title.to_string(),
            closable: self.closable,
            hidden: self.hidden,
            subtitle: self.subtitle.as_ref().map(ToString::to_string),
        };
        PanelState {
            info: PanelInfo::panel(serde_json::to_value(saved).unwrap_or_default()),
            ..PanelState::new(NAME)
        }
    }
}

impl Render for ShellPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("shell-panel")
            .size_full()
            .track_focus(&self.focus)
            .child(self.content.clone())
    }
}

/// Shown where a saved panel's view is no longer provided.
struct Unavailable;

impl Render for Unavailable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        text::column()
            .size_full()
            .p(gpui_kit::px(crate::theme::metrics().s12))
            .child(text::hint(Text::ViewUnavailable.get()))
    }
}

pub(super) fn register(cx: &mut App) {
    register_panel(cx, NAME, |context, window, cx| {
        let saved = match context.info() {
            PanelInfo::Panel(value) => serde_json::from_value::<Saved>(value.clone()).ok(),
            _ => None,
        };
        let saved = saved.unwrap_or(Saved {
            key: String::new(),
            title: String::new(),
            closable: true,
            hidden: false,
            subtitle: None,
        });
        let known = cx.try_global::<Restoring>().and_then(|restoring| {
            let mut known = restoring.1.iter();
            known
                .find(|panel| panel.read(cx).key.as_ref() == saved.key)
                .cloned()
        });
        if let Some(panel) = known {
            panel.update(cx, |panel, _| panel.hidden = saved.hidden);
            return Arc::new(panel) as Arc<dyn PanelView>;
        }
        let restore = cx.try_global::<Restoring>().map(|r| r.0.clone());
        let content = restore
            .and_then(|restore| restore(&saved.key, window, cx))
            .unwrap_or_else(|| cx.new(|_| Unavailable).into());
        let panel = ShellPanel::build(
            saved.key.into(),
            saved.title.into(),
            saved.closable,
            content,
            cx,
        );
        if let Some(subtitle) = &saved.subtitle {
            let subtitle = subtitle.clone();
            panel.update(cx, |panel, _| panel.subtitle = Some(subtitle.into()));
        }
        Arc::new(panel) as Arc<dyn PanelView>
    });
}
