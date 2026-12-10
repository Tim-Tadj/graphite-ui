//! A navigation sidebar on Kit's, with hairlines instead of boxes, labelled
//! groups that become a hairline in the icon-only rail, and a label tooltip on
//! each icon there.
use crate::command_button::{ButtonSize, CommandButton};
use crate::commands::Commands;
use crate::icons::icon_at;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::component::Collapsible;
use gpui_kit::component::IconNamed;
use gpui_kit::component::sidebar::{
    Sidebar as KitSidebar, SidebarItem as KitItem, SidebarMenuItem,
};
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, IntoElement, ParentElement, RenderOnce, SharedString,
    Styled, Window, px,
};
use std::rc::Rc;

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// One destination or action of a [`Sidebar`].
#[derive(Clone)]
pub struct SidebarItem {
    glyph: SharedString,
    label: SharedString,
    active: bool,
    enabled: bool,
    on_click: Option<Click>,
}

impl SidebarItem {
    pub fn new(glyph: impl IconNamed, label: impl Into<SharedString>) -> Self {
        Self {
            glyph: glyph.path(),
            label: label.into(),
            active: false,
            enabled: true,
            on_click: None,
        }
    }
    /// The registered command `id`: its icon and label, checked as active and
    /// disabled as the command is now; a click sends it. An unknown id shows
    /// disabled, as in menus.
    pub fn command(id: &str, window: &Window, cx: &App) -> Self {
        let found = Commands::get(id, window, cx).zip(Commands::state(id, None, window, cx));
        let Some((command, state)) = found else {
            let unknown = Self::new(crate::Glyph::More, id.to_string());
            return Self {
                enabled: false,
                ..unknown
            };
        };
        let id = command.id().clone();
        Self {
            glyph: command.glyph().unwrap_or_else(|| crate::Glyph::More.path()),
            label: command.label().clone(),
            active: state.checked.unwrap_or(false),
            enabled: state.enabled,
            on_click: Some(Rc::new(move |_, window, cx| {
                Commands::dispatch(id.clone(), window, cx)
            })),
        }
    }
    /// The page or view shown now.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(f));
        self
    }

    fn into_kit(self) -> SidebarMenuItem {
        let (m, p) = (theme::metrics(), palette());
        let item = SidebarMenuItem::new(self.label)
            .icon(icon_at(self.glyph, m.icon))
            .active(self.active)
            .disable(!self.enabled)
            .text_size(px(theme::typography().body))
            .rounded(px(m.radius));
        let item = match self.on_click {
            Some(click) => item.on_click(move |event, window, cx| click(event, window, cx)),
            None => item,
        };
        match self.active {
            true => item.border_l(px(m.row_bar)).border_color(p.accent),
            false => item,
        }
    }
}

/// Items under an optional caption.
#[derive(Clone)]
pub struct SidebarGroup {
    label: Option<SharedString>,
    items: Vec<SidebarItem>,
    rail: bool,
}

impl SidebarGroup {
    pub fn new(items: impl IntoIterator<Item = SidebarItem>) -> Self {
        Self {
            label: None,
            items: items.into_iter().collect(),
            rail: false,
        }
    }
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
}

impl Collapsible for SidebarGroup {
    fn is_collapsed(&self) -> bool {
        self.rail
    }
    fn collapsed(mut self, collapsed: bool) -> Self {
        self.rail = collapsed;
        self
    }
}

impl KitItem for SidebarGroup {
    fn render(
        self,
        id: impl Into<ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let (id, rail) = (id.into(), self.rail);
        let caption = match (&self.label, rail) {
            (Some(label), false) => Some(
                text::section_label(label.clone())
                    .pt(px(theme::metrics().s6))
                    .into_any_element(),
            ),
            (Some(_), true) => Some(text::divider().into_any_element()),
            (None, _) => None,
        };
        let items = self.items.into_iter().enumerate().map(|(at, item)| {
            let item = item.into_kit().collapsed(rail);
            item.render(format!("{id}-{at}"), window, cx)
                .into_any_element()
        });
        text::column()
            .gap(px(theme::metrics().s2))
            .children(caption)
            .children(items)
    }
}

/// Navigation down the side of a page. It collapses to a rail of icons whose
/// tooltips are the labels; the application owns whether it is collapsed.
#[derive(IntoElement)]
pub struct Sidebar {
    id: ElementId,
    groups: Vec<SidebarGroup>,
    collapsed: bool,
    width: Option<f32>,
    toggle: Option<SharedString>,
    header: Option<AnyElement>,
}

impl Sidebar {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            groups: Vec::new(),
            collapsed: false,
            width: None,
            toggle: None,
            header: None,
        }
    }
    pub fn group(mut self, group: SidebarGroup) -> Self {
        self.groups.push(group);
        self
    }
    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }
    /// The expanded width; the default is the theme's `sidebar` metric.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
    /// Adds a button for the registered command `id` at the foot, such as
    /// one that flips `collapsed`.
    pub fn toggle(mut self, id: impl Into<SharedString>) -> Self {
        self.toggle = Some(id.into());
        self
    }
    pub fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }
}

impl RenderOnce for Sidebar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let width = self.width.unwrap_or(theme::metrics().sidebar);
        let sidebar = KitSidebar::<SidebarGroup>::new(self.id)
            .collapsed(self.collapsed)
            .w(px(width))
            .children(self.groups);
        let sidebar = match self.header {
            Some(header) => sidebar.header(header),
            None => sidebar,
        };
        match self.toggle {
            Some(id) => {
                let element = ElementId::Name(format!("sidebar-{id}").into());
                let button =
                    CommandButton::command(element, &id, ButtonSize::Icon, None, window, cx);
                sidebar.footer(button)
            }
            None => sidebar,
        }
    }
}
