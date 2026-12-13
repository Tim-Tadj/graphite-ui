//! The gallery's own window chrome: a title bar with menus, a ribbon and a
//! command palette, all on one registry, around the sidebar and pages.
use super::{CATEGORIES, GalleryPage, command_items, said};
use crate::theme;
use crate::{
    AppMenuButton, Command, CommandPalette, Commands, Glyph, KeyTips, Menu, MenuBar, MenuItem,
    PaletteCommand, QuickAccess, Ribbon, RibbonGroup, RibbonTab,
};
use gpui_kit::{App, AppContext, Context, Entity, SharedString, Subscription, WeakEntity, Window};

const PALETTE: &str = "gallery.palette";
const DARK: &str = "gallery.dark";
pub(super) const SIDEBAR: &str = "gallery.sidebar";
const EDIT: [&str; 3] = ["gallery.cut", "gallery.copy", "gallery.paste"];

pub(super) struct Frame {
    pub(super) menu_bar: Entity<MenuBar>,
    pub(super) app_menu: Entity<AppMenuButton>,
    pub(super) quick: Entity<QuickAccess>,
    pub(super) ribbon: Entity<Ribbon>,
    pub(super) key_tips: Entity<KeyTips>,
    _commands: Subscription,
}

fn page_id(page: usize) -> String {
    format!("gallery.page.{page}")
}

fn category_glyph(category: &str) -> Glyph {
    match category {
        "Inputs" => Glyph::Edit,
        "Navigation" => Glyph::Sidebar,
        "Overlays" => Glyph::Window,
        "Feedback" => Glyph::Bell,
        "Data display" => Glyph::Table,
        "Layout" => Glyph::Grid,
        _ => Glyph::Star,
    }
}

fn register(page: WeakEntity<GalleryPage>, window: &Window, cx: &mut App) -> Subscription {
    let pages = CATEGORIES.iter().flat_map(|(category, pages)| {
        let page = page.clone();
        pages.iter().map(move |(index, title)| {
            let (page, index) = (page.clone(), *index);
            Command::new(page_id(index), *title)
                .icon(category_glyph(category))
                .checked_when({
                    let page = page.clone();
                    move |_, cx| page.upgrade().is_some_and(|p| p.read(cx).tab == index)
                })
                .on_run(move |_, cx| {
                    page.update(cx, |page, cx| page.go(index, cx)).ok();
                })
        })
    });
    let frame = [
        Command::new(EDIT[0], "Cut")
            .icon(Glyph::Cut)
            .on_run(said("Nothing to cut here")),
        Command::new(EDIT[1], "Copy")
            .icon(Glyph::Copy)
            .on_run(said("Nothing to copy here")),
        Command::new(EDIT[2], "Paste")
            .icon(Glyph::Paste)
            .on_run(said("Nothing to paste here")),
        Command::new(DARK, "Dark theme")
            .icon(Glyph::Moon)
            .checked_when(|_, _| theme::is_dark())
            .on_run(|window, cx| {
                let dark = !theme::is_dark();
                theme::set_appearance(theme::Appearance::from_dark(dark), cx);
                window.refresh();
            }),
        Command::new(SIDEBAR, "Toggle sidebar")
            .icon(Glyph::Sidebar)
            .checked_when({
                let page = page.clone();
                move |_, cx| {
                    page.upgrade()
                        .is_some_and(|p| p.read(cx).panes.sidebar_collapsed)
                }
            })
            .on_run({
                let page = page.clone();
                move |_, cx| {
                    page.update(cx, |page, cx| {
                        page.panes.sidebar_collapsed = !page.panes.sidebar_collapsed;
                        cx.notify();
                    })
                    .ok();
                }
            }),
        Command::new(PALETTE, "Command palette…")
            .icon(Glyph::Search)
            .shortcut("ctrl-shift-p")
            .on_run(open_palette),
        Command::new("gallery.close", "Close window")
            .icon(Glyph::Close)
            .on_run(|window, _| window.remove_window()),
        Command::new("gallery.about", "About the gallery")
            .icon(Glyph::Info)
            .on_run(said("Every Graphite UI component, in both themes")),
    ];
    Commands::register_in(window, frame.into_iter().chain(pages), cx)
}

fn view_menu(window: &mut Window, cx: &mut App) -> Menu {
    let menu = command_items(Menu::new(), [DARK, PALETTE], window, cx)
        .separator()
        .label("Pages");
    page_submenus(menu, window, cx)
}

fn page_submenus(menu: Menu, window: &Window, cx: &App) -> Menu {
    CATEGORIES.iter().fold(menu, |menu, (category, pages)| {
        let ids: Vec<String> = pages.iter().map(|(page, _)| page_id(*page)).collect();
        let list = command_items(Menu::new(), ids.iter().map(String::as_str), window, cx);
        menu.submenu(
            MenuItem::new(*category).icon(category_glyph(category)),
            list,
        )
    })
}

fn app_menu(window: &mut Window, cx: &mut Context<AppMenuButton>) -> AppMenuButton {
    AppMenuButton::new(Glyph::Layers, window, cx).menu(|window, cx| {
        let menu = command_items(Menu::new(), [PALETTE, DARK, SIDEBAR], window, cx).separator();
        let menu = page_submenus(menu, window, cx).separator();
        command_items(menu, ["gallery.about", "gallery.close"], window, cx)
    })
}

fn open_palette(window: &mut Window, cx: &mut App) {
    palette(window, cx).open(window, cx)
}

pub(super) fn palette(window: &Window, cx: &App) -> CommandPalette {
    let commands = |ids: &mut dyn Iterator<Item = String>, window: &Window, cx: &App| {
        ids.map(|id| PaletteCommand::command(&id, window, cx))
            .collect::<Vec<_>>()
    };
    let pages = commands(
        &mut CATEGORIES
            .iter()
            .flat_map(|(_, pages)| pages.iter().map(|(page, _)| page_id(*page))),
        window,
        cx,
    );
    let view = commands(
        &mut [DARK, "gallery.about", "gallery.close"]
            .into_iter()
            .chain(EDIT)
            .map(String::from),
        window,
        cx,
    );
    CommandPalette::new("Go to a page or run a command")
        .group("Pages", pages)
        .group("Commands", view)
}

fn ribbon(quick: &Entity<QuickAccess>, window: &mut Window, cx: &mut Context<Ribbon>) -> Ribbon {
    let home = RibbonTab::new("home", "Home")
        .group(
            RibbonGroup::new("Clipboard")
                .large_split(EDIT[2], |_, _| {
                    Menu::new().item(MenuItem::new("Paste special…"))
                })
                .small(EDIT[0])
                .small(EDIT[1]),
        )
        .group(RibbonGroup::new("View").large(PALETTE).small(DARK))
        .group(
            RibbonGroup::new("Window")
                .large("gallery.about")
                .small("gallery.close"),
        );
    let pages = CATEGORIES.iter().fold(
        RibbonTab::new("pages", "Pages"),
        |tab, (category, pages)| {
            let group = pages
                .iter()
                .fold(RibbonGroup::new(*category), |group, (page, _)| {
                    group.small(page_id(*page))
                });
            tab.group(group)
        },
    );
    Ribbon::new(window, cx)
        .without_tab_row()
        .quick_access(quick)
        .tab(home)
        .tab(pages)
}

impl Frame {
    /// Made before any other menu bar or ribbon of the window, so F10, Alt and
    /// Ctrl+F1 reach these; the key tips before the menu bar, so Alt and F10
    /// show them.
    pub(super) fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let commands = register(cx.weak_entity(), window, cx);
        let app_menu = cx.new(|cx| app_menu(window, cx));
        let quick = cx.new(|_| QuickAccess::new([SIDEBAR, DARK, PALETTE]));
        let ribbon = cx.new(|cx| ribbon(&quick, window, cx));
        let key_tips = cx.new(|cx| {
            KeyTips::new(window, cx)
                .app_menu(&app_menu)
                .quick_access(&quick)
                .ribbon(&ribbon)
        });
        let menu_bar = cx.new(|cx| {
            MenuBar::new(window, cx)
                .menu("File", |window, cx| {
                    command_items(Menu::new(), [PALETTE, "gallery.close"], window, cx)
                })
                .menu("Edit", |window, cx| {
                    command_items(Menu::new(), EDIT, window, cx)
                })
                .menu("View", view_menu)
                .menu("Help", |window, cx| {
                    command_items(Menu::new(), ["gallery.about"], window, cx)
                })
        });
        Self {
            menu_bar,
            app_menu,
            quick,
            ribbon,
            key_tips,
            _commands: commands,
        }
    }
}

/// The title the window and its title bar show for page `tab`.
pub(super) fn title(tab: usize) -> SharedString {
    let title = CATEGORIES
        .iter()
        .flat_map(|(_, pages)| pages.iter())
        .find(|(page, _)| *page == tab)
        .map_or("Component gallery", |(_, title)| title);
    format!("{title} · Component gallery").into()
}
