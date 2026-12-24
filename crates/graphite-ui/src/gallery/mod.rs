//! Component gallery: every component in every variant and state, for visual
//! review in both themes.
mod backstage;
mod categorical;
mod charts;
mod chrome;
mod controls;
mod docks;
mod facts;
mod forms;
mod frame;
mod icons;
mod inputs;
mod layout;
mod lists;
mod markups;
mod media;
mod menus;
mod more;
mod overlays;
mod panes;
mod picks;
mod platform;
mod rulers;
mod scrollbars;
mod settings;
mod status;
mod steps;
mod surfaces;
mod swatches;
mod tables;
mod tasks;
mod tiles;
mod trees;

#[cfg(test)]
mod a11y;

pub use overlays::show_sample_toast;

use crate::theme;
use crate::{
    self as ui, Breadcrumb, EditorState, InputState, Menu, MenuItem, PageBar, PanelHeader,
    ResizableState, SelectModel, TitleBar, Tone, Tree, TreeEvent, TreeItem, TreeState, Variant,
    text,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, ExternalPaths, FileDropEvent, IntoElement,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    PlatformInput, Point, Render, Styled, Window, div, point, px,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

const TONES: [(Tone, &str); 5] = [
    (Tone::Neutral, "Neutral"),
    (Tone::Info, "Info"),
    (Tone::Success, "Success"),
    (Tone::Warning, "Warning"),
    (Tone::Danger, "Danger"),
];
const VARIANTS: [(Variant, &str); 4] = [
    (Variant::Primary, "Primary"),
    (Variant::Secondary, "Secondary"),
    (Variant::Ghost, "Ghost"),
    (Variant::Danger, "Danger"),
];
/// The navigation: categories of pages. A page keeps its number for good, so
/// `GalleryPage::new` and `GRAPHITE_UI_TAB` keep opening the same page.
const CATEGORIES: [(&str, &[(usize, &str)]); 7] = [
    (
        "Inputs",
        &[
            (0, "Controls"),
            (INPUTS, "Numbers, choices and text"),
            (PICKS, "Dates and tags"),
            (SWATCHES, "Swatches and galleries"),
            (PLATFORM, "Files and clipboard"),
        ],
    ),
    (
        "Navigation",
        &[
            (MENUS, "Menus and toolbars"),
            (STEPS, "Breadcrumbs and steps"),
            (FINDERS, "Palette and pagination"),
            (CHROME, "Application chrome"),
            (DOCKS, "Dock and documents"),
            (BACKSTAGE, "Backstage"),
        ],
    ),
    (
        "Overlays",
        &[(3, "Dialogs and toasts"), (SURFACES, "Popovers and sheets")],
    ),
    ("Feedback", &[(1, "Status")]),
    (
        "Data display",
        &[
            (LISTS, "Lists"),
            (TABLES, "Tables"),
            (MARKUPS, "Markups list"),
            (TREES, "Trees"),
            (FACTS, "Facts and placeholders"),
            (CHARTS, "Stats and charts"),
            (RULERS, "Rulers"),
            (MEDIA, "Media"),
            (TILES, "Tiles"),
            (MORE, "More components"),
            (TOOLS, "Viewers and editors"),
        ],
    ),
    (
        "Layout",
        &[
            (2, "Forms and layout"),
            (SETTINGS, "Settings and shortcuts"),
            (PANES, "Panes and sidebars"),
            (SCROLLBARS, "Scrollbars"),
        ],
    ),
    (
        "Theming",
        &[(ICONS, "Icons"), (CATEGORICAL, "Categorical colours")],
    ),
];
const LISTS: usize = 4;
const TABLES: usize = 5;
const TREES: usize = 6;
const MENUS: usize = 7;
const INPUTS: usize = 8;
const SURFACES: usize = 9;
const STEPS: usize = 10;
const FACTS: usize = 11;
const PICKS: usize = 12;
const CHARTS: usize = 13;
const FINDERS: usize = 14;
const CHROME: usize = 15;
const ICONS: usize = 16;
const CATEGORICAL: usize = 25;
const DOCKS: usize = 17;
const MEDIA: usize = 18;
const PANES: usize = 19;
const PLATFORM: usize = 20;
const MORE: usize = 21;
const TOOLS: usize = 22;
const RULERS: usize = 23;
const SCROLLBARS: usize = 24;
const SWATCHES: usize = 26;
const TILES: usize = 27;
const MARKUPS: usize = 28;
const SETTINGS: usize = 29;
const BACKSTAGE: usize = 30;
const PAGES: usize = 31;
/// The overlays [`GalleryPage::open`] shows, each with the page it is on.
pub const OVERLAYS: [(&str, usize); 35] = [
    ("select", 0),
    ("dialog", 3),
    ("toast", 3),
    ("notice", 3),
    ("toast-stack", 3),
    ("message-prompt", 3),
    ("message-danger", 3),
    ("wizard", 3),
    ("tool-window", 3),
    ("notification-center", 3),
    ("tasks", 3),
    ("dialog-nested", 3),
    ("menu", MENUS),
    ("context-menu", MENUS),
    ("combobox", INPUTS),
    ("color-picker", INPUTS),
    ("date-picker", PICKS),
    ("swatch-menu", SWATCHES),
    ("style-gallery", SWATCHES),
    ("popover", SURFACES),
    ("confirm", SURFACES),
    ("sheet", SURFACES),
    ("command-palette", FINDERS),
    ("menu-bar", CHROME),
    ("app-menu", CHROME),
    ("key-tips", CHROME),
    ("key-tips-ribbon", CHROME),
    ("ribbon-collapsed", CHROME),
    ("hover-card", MORE),
    ("classic-select", SCROLLBARS),
    ("tile-drag", TILES),
    ("tile-box", TILES),
    ("table-drag", TABLES),
    ("table-drop", TABLES),
    ("table-columns", TABLES),
];
/// Tree keys from here up are categories; below are page numbers.
const CATEGORY: usize = 1000;
const NAV_WIDTH: f32 = 208.;
const FIELD_WIDTH: f32 = 240.;
const SAMPLE_HEIGHT: f32 = 190.;
pub const SAMPLE_CODE: &str = "(defun c:LAYERREPORT (/ layers)
  ;; Write every layer name to the command line.
  (setq layers (tblnext \"LAYER\" T))
  (while layers
    (princ (strcat \"\\n\" (cdr (assoc 2 layers))))
    (setq layers (tblnext \"LAYER\")))
  (princ)
)
";

/// State of one page, built on its first visit and kept after.
struct Lazy<T>(Option<T>);

impl<T> Default for Lazy<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Lazy<T> {
    fn get_or_insert_with(&mut self, make: impl FnOnce() -> T) -> &mut T {
        self.0.get_or_insert_with(make)
    }
}

impl<T> std::ops::Deref for Lazy<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
            .as_ref()
            .expect("the page's state is built before it draws")
    }
}

impl<T> std::ops::DerefMut for Lazy<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.0
            .as_mut()
            .expect("the page's state is built before it draws")
    }
}

pub struct GalleryPage {
    tab: usize,
    frame: frame::Frame,
    opening: Rc<Cell<Option<&'static str>>>,
    nav: Entity<TreeState<usize>>,
    choice: usize,
    checked: bool,
    switched: bool,
    empty_text: Entity<InputState>,
    filled_text: Entity<InputState>,
    disabled_text: Entity<InputState>,
    search: Entity<InputState>,
    icon_search: Entity<InputState>,
    filled_search: Entity<InputState>,
    select: Entity<SelectModel>,
    split: Entity<ResizableState>,
    editor: Entity<EditorState>,
    lists: Lazy<lists::Lists>,
    tables: Lazy<tables::Tables>,
    markups: Lazy<markups::Markups>,
    trees: Lazy<trees::Trees>,
    menus: Lazy<menus::Menus>,
    inputs: Lazy<inputs::Inputs>,
    forms: Lazy<forms::Forms>,
    steps: steps::Steps,
    picks: Lazy<picks::Picks>,
    swatches: Lazy<swatches::Swatches>,
    chrome: Lazy<chrome::Chrome>,
    media: Lazy<media::Media>,
    tiles: Lazy<tiles::Tiles>,
    settings: Lazy<settings::Settings>,
    docks: Lazy<docks::Docks>,
    backstage: Lazy<backstage::BackstageSample>,
    panes: panes::Panes,
    platform: Lazy<platform::Platform>,
    more: Lazy<more::More>,
    scrollbars: Lazy<scrollbars::Scrollbars>,
    task_status: Entity<ui::TaskStatus>,
}

fn navigation(
    tab: usize,
    window: &mut Window,
    cx: &mut Context<GalleryPage>,
) -> Entity<TreeState<usize>> {
    let nav = cx.new(|cx| TreeState::new(window, cx));
    nav.update(cx, |tree, cx| {
        let items = CATEGORIES.iter().enumerate().map(|(at, (name, pages))| {
            let pages = pages
                .iter()
                .map(|(page, title)| TreeItem::new(*page, *title));
            TreeItem::new(CATEGORY + at, *name)
                .caption()
                .children(pages)
        });
        tree.set_items(items, cx);
        tree.set_expansion((CATEGORY..CATEGORY + CATEGORIES.len()).collect(), cx);
        tree.select(|selection| selection.select_only(tab), cx);
    });
    cx.subscribe(&nav, |page, nav, event, cx| {
        let chosen = nav.read(cx).selection(cx).single();
        if let (TreeEvent::SelectionChanged, Some(tab)) = (event, chosen)
            && tab < CATEGORY
        {
            page.tab = tab;
            cx.notify();
        }
    })
    .detach();
    nav
}

fn page_path(tab: usize) -> Breadcrumb {
    let found = CATEGORIES.iter().find_map(|(category, pages)| {
        let page = pages.iter().find(|(page, _)| *page == tab)?;
        Some((*category, page.1))
    });
    let (category, title) = found.unwrap_or_default();
    Breadcrumb::new().child(category).child(title)
}

impl GalleryPage {
    /// `tab` is the page shown first: controls, status, forms and layout,
    /// dialogs and toasts, lists, tables, trees, then the pages added since
    /// in the order of their numbers.
    pub fn new(tab: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filled = |text: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            let state = ui::input_state("Placeholder", window, cx);
            state.update(cx, |state, cx| state.set_value(text, window, cx));
            state
        };
        let tab = tab.min(PAGES - 1);
        // First, so the window's F10, Alt and Ctrl+F1 reach the frame.
        let frame = frame::Frame::new(window, cx);
        let mut page = Self {
            tab,
            frame,
            opening: Rc::default(),
            nav: navigation(tab, window, cx),
            choice: 0,
            checked: true,
            switched: true,
            empty_text: ui::input_state("Enter a CAD command or response", window, cx),
            filled_text: filled("-PURGE  _ALL  *  _NO", window, cx),
            disabled_text: filled("Disabled value", window, cx),
            search: ui::input_state("Find drawings in this batch", window, cx),
            icon_search: {
                let state = ui::input_state("Find an icon", window, cx);
                cx.observe(&state, |_, _, cx| cx.notify()).detach();
                state
            },
            filled_search: filled("floor plan", window, cx),
            select: ui::select_state(&["Headless console", "Desktop application"], 0, window, cx),
            split: cx.new(|_| ResizableState::default()),
            editor: ui::code_editor_state(SAMPLE_CODE, || None, window, cx),
            lists: Lazy::default(),
            tables: Lazy::default(),
            markups: Lazy::default(),
            trees: Lazy::default(),
            menus: Lazy::default(),
            inputs: Lazy::default(),
            forms: Lazy::default(),
            steps: steps::Steps::default(),
            picks: Lazy::default(),
            swatches: Lazy::default(),
            chrome: Lazy::default(),
            media: Lazy::default(),
            tiles: Lazy::default(),
            settings: Lazy::default(),
            docks: Lazy::default(),
            backstage: Lazy::default(),
            panes: panes::Panes::new(cx),
            platform: Lazy::default(),
            more: Lazy::default(),
            scrollbars: Lazy::default(),
            task_status: ui::task_status(cx),
        };
        page.build(tab, window, cx);
        page
    }

    /// Builds the state of page `tab` on its first visit, so the gallery
    /// opens with one page's state and not all of them.
    fn build(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        match tab {
            LISTS if self.lists.0.is_none() => {
                let lists = self.lists.get_or_insert_with(|| lists::Lists::new(cx));
                lists.focus(window, cx);
            }
            TREES if self.trees.0.is_none() => {
                let trees = self
                    .trees
                    .get_or_insert_with(|| trees::Trees::new(window, cx));
                trees.focus(window, cx);
            }
            MEDIA => {
                self.media.get_or_insert_with(|| media::Media::new(cx));
            }
            SETTINGS => {
                self.settings
                    .get_or_insert_with(|| settings::Settings::new(window, cx));
            }
            TILES => {
                self.tiles.get_or_insert_with(|| tiles::Tiles::new(cx));
            }
            2 => {
                self.forms
                    .get_or_insert_with(|| forms::Forms::new(window, cx));
            }
            TABLES => {
                self.tables
                    .get_or_insert_with(|| tables::Tables::new(window, cx));
            }
            MARKUPS => {
                self.markups
                    .get_or_insert_with(|| markups::Markups::new(window, cx));
            }
            MENUS => {
                self.menus
                    .get_or_insert_with(|| menus::Menus::new(window, cx));
            }
            INPUTS => {
                self.inputs
                    .get_or_insert_with(|| inputs::Inputs::new(window, cx));
            }
            PICKS | FINDERS => {
                self.picks
                    .get_or_insert_with(|| picks::Picks::new(window, cx));
            }
            SWATCHES => {
                self.swatches
                    .get_or_insert_with(|| swatches::Swatches::new(window, cx));
            }
            CHROME => {
                self.chrome
                    .get_or_insert_with(|| chrome::Chrome::new(window, cx));
            }
            DOCKS => {
                self.docks
                    .get_or_insert_with(|| docks::Docks::new(window, cx));
            }
            BACKSTAGE => {
                self.backstage
                    .get_or_insert_with(|| backstage::BackstageSample::new(window, cx));
            }
            PLATFORM => {
                self.platform
                    .get_or_insert_with(|| platform::Platform::new(window, cx));
            }
            MORE | TOOLS => {
                self.more.get_or_insert_with(|| more::More::new(window, cx));
            }
            SCROLLBARS => {
                self.scrollbars
                    .get_or_insert_with(|| scrollbars::Scrollbars::new(window, cx));
            }
            _ => {}
        }
    }

    /// Shows page `tab` and selects it in the navigation.
    fn go(&mut self, tab: usize, cx: &mut Context<Self>) {
        self.tab = tab.min(PAGES - 1);
        let tab = self.tab;
        self.nav.update(cx, |tree, cx| {
            tree.select(|selection| selection.select_only(tab), cx)
        });
        cx.notify();
    }

    /// Show `editor` in the code editor sample, e.g. one with a highlighter.
    pub fn editor(mut self, editor: Entity<EditorState>) -> Self {
        self.editor = editor;
        self
    }

    /// Open the overlay `name` of [`OVERLAYS`] once its page is drawn, as a
    /// click on its trigger would; any other name does nothing.
    pub fn open(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = overlay_page(name) {
            self.build(tab, window, cx);
        }
        let show: fn(&mut Window, &mut App) = match name {
            "dialog" => overlays::sample_dialog,
            "toast" => overlays::sample_toast,
            "notice" => overlays::sample_notice,
            "toast-stack" => overlays::sample_stack,
            "message-prompt" => overlays::sample_prompt,
            "message-danger" => overlays::sample_danger,
            "wizard" => overlays::sample_wizard,
            "tool-window" => overlays::sample_tool_window,
            "notification-center" => overlays::sample_notification_center,
            "tasks" => {
                tasks::sample_tasks(window, cx);
                return self.opening.set(Some("tasks"));
            }
            "dialog-nested" => |window, cx| {
                overlays::sample_dialog(window, cx);
                overlays::sample_danger(window, cx);
            },
            "confirm" => |window, cx| surfaces::delete_layer().open(window, cx),
            "sheet" => |window, cx| ui::open_sheet(surfaces::properties, window, cx),
            "command-palette" => picks::palette,
            "menu-bar" => {
                let bar = self.frame.menu_bar.clone();
                return window.defer(cx, move |window, cx| {
                    bar.update(cx, |bar, cx| bar.open_menu(2, window, cx))
                });
            }
            "app-menu" => {
                let button = self.frame.app_menu.clone();
                return window.defer(cx, move |window, cx| {
                    button.update(cx, |button, cx| button.open(window, cx));
                });
            }
            "key-tips" | "key-tips-ribbon" => {
                let tips = self.frame.key_tips.clone();
                let tab = name == "key-tips-ribbon";
                return window.defer(cx, move |window, cx| {
                    tips.update(cx, |tips, cx| {
                        tips.show(window, cx);
                        if tab {
                            tips.type_key("h", window, cx);
                        }
                    })
                });
            }
            "ribbon-collapsed" => {
                let ribbon = self.chrome.ribbon();
                return ribbon.update(cx, |ribbon, cx| ribbon.set_collapsed(true, cx));
            }
            _ => {
                let known = OVERLAYS.iter().find(|(known, _)| *known == name);
                return self.opening.set(known.map(|(name, _)| *name));
            }
        };
        window.defer(cx, show);
    }

    /// Marks the trigger of overlay `name`, which [`Self::open`] clicks.
    fn trigger(&self, name: &'static str, trigger: impl IntoElement) -> Div {
        let opening = self.opening.clone();
        div()
            .child(trigger)
            .on_children_prepainted(move |bounds, window, cx| {
                if opening.get() == Some(name)
                    && let Some(bounds) = bounds.first()
                {
                    opening.set(None);
                    let (mut at, right) = (bounds.center(), name == "context-menu");
                    if name == "table-columns" {
                        at = bounds.top_right() + point(px(-14.), px(42.));
                    }
                    let from = bounds.origin;
                    if matches!(
                        name,
                        "hover-card" | "tile-drag" | "tile-box" | "table-drag" | "table-drop"
                    ) {
                        window
                            .spawn(cx, async move |cx| {
                                // After the capture script has parked the window, whose move
                                // would otherwise end the hover or the drag before the shot.
                                cx.background_executor()
                                    .timer(Duration::from_millis(600))
                                    .await;
                                cx.update(|window, cx| match name {
                                    // The third tile, over a gap in the second row of tiles.
                                    "tile-drag" => {
                                        drag(from, (218., 42.), (330., 150.), window, cx);
                                    }
                                    "tile-box" => {
                                        drag(from, (440., 285.), (160., 130.), window, cx);
                                    }
                                    "table-drag" => {
                                        drag(from, (40., 104.), (40., 288.), window, cx);
                                    }
                                    "table-drop" => drop_files(at, window, cx),
                                    _ => hover(at, None, window, cx),
                                })
                                .ok();
                            })
                            .detach();
                    } else {
                        window.defer(cx, move |window, cx| click(at, right, window, cx));
                    }
                }
            })
    }
}

/// The page overlay `name` is on, if it is one of [`OVERLAYS`].
pub fn overlay_page(name: &str) -> Option<usize> {
    let known = OVERLAYS.iter().find(|(known, _)| *known == name);
    known.map(|(_, page)| *page)
}

/// Files from the desktop held over `position`.
fn drop_files(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let paths = ExternalPaths::default();
    let entered = FileDropEvent::Entered { position, paths };
    window.dispatch_event(PlatformInput::FileDrop(entered), cx);
}

/// What is at `from` held over `to`, both from the corner of its container.
fn drag(
    corner: Point<Pixels>,
    from: (f32, f32),
    to: (f32, f32),
    window: &mut Window,
    cx: &mut App,
) {
    let [from, to] = [from, to].map(|(x, y)| corner + point(px(x), px(y)));
    let down = MouseDownEvent {
        position: from,
        click_count: 1,
        ..MouseDownEvent::default()
    };
    window.dispatch_event(PlatformInput::MouseDown(down), cx);
    for to in [from + point(px(8.), px(0.)), to] {
        hover(to, Some(MouseButton::Left), window, cx);
    }
}

/// The pointer moved onto `at`, which is all a hover card waits for.
fn hover(
    at: Point<Pixels>,
    pressed_button: Option<MouseButton>,
    window: &mut Window,
    cx: &mut App,
) {
    let moved = MouseMoveEvent {
        position: at,
        pressed_button,
        modifiers: Modifiers::default(),
    };
    window.dispatch_event(PlatformInput::MouseMove(moved), cx);
}

/// A press and release at `at`, sent to the window as the platform sends them.
fn click(at: Point<Pixels>, right: bool, window: &mut Window, cx: &mut App) {
    let (position, modifiers, click_count) = (at, Modifiers::default(), 1);
    let button = if right {
        MouseButton::Right
    } else {
        MouseButton::Left
    };
    let down = MouseDownEvent {
        button,
        position,
        modifiers,
        click_count,
        first_mouse: false,
    };
    let up = MouseUpEvent {
        button,
        position,
        modifiers,
        click_count,
    };
    window.dispatch_event(PlatformInput::MouseDown(down), cx);
    window.dispatch_event(PlatformInput::MouseUp(up), cx);
}

/// A neutral toast naming what a command or menu entry would do.
fn said(what: &'static str) -> impl Fn(&mut Window, &mut App) {
    move |window, cx| ui::notify(Tone::Neutral, what, window, cx)
}

/// `menu` followed by one entry per command id; `"-"` is a separator.
fn command_items<'a>(
    menu: Menu,
    ids: impl IntoIterator<Item = &'a str>,
    window: &Window,
    cx: &App,
) -> Menu {
    ids.into_iter().fold(menu, |menu, id| match id {
        "-" => menu.separator(),
        id => menu.item(MenuItem::command(id, window, cx)),
    })
}

fn wrap() -> Div {
    text::row().flex_wrap().gap(px(theme::metrics().s8))
}

fn field(input: impl IntoElement) -> Div {
    div().w(px(FIELD_WIDTH)).child(input)
}

fn sample_group(label: &'static str) -> Div {
    text::column()
        .gap(px(theme::metrics().s8))
        .child(text::section_label(label))
}

fn sample(title: &'static str, content: impl IntoElement) -> AnyElement {
    ui::panel()
        .flex_none()
        .child(PanelHeader::new(title))
        .child(ui::panel_body().child(content))
        .into_any_element()
}

/// Two columns of panels, stacked in a narrow window.
fn columns((first, second): (Vec<AnyElement>, Vec<AnyElement>), window: &Window) -> Div {
    let column = |panels: Vec<AnyElement>| {
        text::column()
            .flex_1()
            .gap(px(theme::metrics().s8))
            .children(panels)
    };
    if ui::is_compact(window) {
        text::column().gap(px(theme::metrics().s8))
    } else {
        div().flex().items_start().gap(px(theme::metrics().s8))
    }
    .child(column(first))
    .child(column(second))
}

impl Render for GalleryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.build(self.tab, window, cx);
        let content = match self.tab {
            0 => columns(self.controls(cx), window),
            1 => columns(self.status(), window),
            2 => columns(self.layout(window, cx), window),
            3 => columns(self.overlays(window, cx), window),
            LISTS => columns(self.lists(window, cx), window),
            TABLES => self.tables(window, cx),
            MARKUPS => self.markups(cx),
            TREES => self.trees(window, cx),
            MENUS => columns(self.menus(cx), window),
            INPUTS => columns(self.inputs(window, cx), window),
            SURFACES => columns(self.surfaces(cx), window),
            STEPS => columns(self.steps(cx), window),
            FACTS => columns(self.facts(), window),
            PICKS => columns(self.picks(window, cx), window),
            SWATCHES => columns(self.swatches(cx), window),
            CHARTS => columns(self.charts(), window),
            RULERS => columns(self.rulers(), window),
            SCROLLBARS => columns(self.scrollbars(), window),
            CHROME => self.chrome(window, cx),
            MEDIA => columns(self.media(cx), window),
            TILES => columns(self.tiles(cx), window),
            SETTINGS => self.settings(cx),
            PLATFORM => columns(self.platform(window, cx), window),
            MORE => columns(self.more(), window),
            TOOLS => columns(self.tools(cx), window),
            DOCKS => self.docks(window, cx),
            BACKSTAGE => self.backstage_page(window, cx),
            PANES => self.panes(window, cx),
            ICONS => div().child(self.icons(cx)),
            CATEGORICAL => div().child(categorical::categorical()),
            _ => columns(self.finders(cx), window),
        };
        let p = theme::palette();
        let nav = text::column()
            .flex_none()
            .w(px(NAV_WIDTH))
            .py(px(theme::metrics().s8))
            .border_r_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(Tree::new("gallery-nav", &self.nav).guides(false));
        let title = frame::title(self.tab);
        window.set_window_title(&title);
        crate::command_scope(ui::page())
            .child(
                TitleBar::new()
                    .key_tips(&self.frame.key_tips)
                    .app_menu(self.frame.app_menu.clone())
                    .menu_bar(&self.frame.menu_bar)
                    .leading(self.frame.quick.clone())
                    .leading(ui::Ribbon::tab_strip(&self.frame.ribbon))
                    .title(title)
                    .trailing(
                        ui::CommandBox::new(frame::palette)
                            .shortcut("ctrl-shift-p")
                            .key_tips(&self.frame.key_tips),
                    ),
            )
            .child(self.frame.ribbon.clone())
            .child(PageBar::new("Component gallery").leading(page_path(self.tab)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(nav)
                    .child(ui::scroll_area("gallery", ui::workspace().child(content))),
            )
    }
}
