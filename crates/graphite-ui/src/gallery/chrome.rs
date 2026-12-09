//! A mock application window: title bar with menus, ribbon, workspace and
//! status bar, all reading one command registry.
use super::{FIELD_WIDTH, GalleryPage, command_items, said, sample, sample_group};
use crate::theme::{self, palette};
use crate::{
    self as ui, Command, CommandPalette, Commands, Glyph, Menu, MenuBar, MenuItem, PaletteCommand,
    Ribbon, RibbonGroup, RibbonTab, StatusBar, TextExt, Tone, Toolbar, text,
};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Styled,
    Subscription, Window, div, px,
};

const WINDOW_HEIGHT: f32 = 440.;
const UNITS: [&str; 3] = ["Millimetres", "Metres", "Inches"];
const TOGGLES: [&str; 3] = ["view.grid", "view.snap", "view.ortho"];

/// What the commands change; the page only reads it.
#[derive(Clone, Copy, Default)]
pub struct Drafting {
    grid: bool,
    snap: bool,
    ortho: bool,
    lineweights: bool,
    table_tools: bool,
    running: bool,
}

#[derive(Clone, Copy)]
enum Aid {
    Grid,
    Snap,
    Ortho,
    Lineweights,
}

impl Drafting {
    fn flag(&mut self, aid: Aid) -> &mut bool {
        match aid {
            Aid::Grid => &mut self.grid,
            Aid::Snap => &mut self.snap,
            Aid::Ortho => &mut self.ortho,
            Aid::Lineweights => &mut self.lineweights,
        }
    }
    fn is_on(&self, aid: Aid) -> bool {
        match aid {
            Aid::Grid => self.grid,
            Aid::Snap => self.snap,
            Aid::Ortho => self.ortho,
            Aid::Lineweights => self.lineweights,
        }
    }
}

pub struct Chrome {
    drafting: Entity<Drafting>,
    strip: Entity<MenuBar>,
    ribbon: Entity<Ribbon>,
    _commands: Subscription,
}

fn toggle(
    drafting: &Entity<Drafting>,
    aid: Aid,
) -> (
    impl Fn(&Window, &App) -> bool + 'static,
    impl Fn(&mut Window, &mut App) + 'static,
) {
    let (read, write) = (drafting.clone(), drafting.clone());
    (
        move |_: &Window, cx: &App| read.read(cx).is_on(aid),
        move |_: &mut Window, cx: &mut App| {
            write.update(cx, |drafting, cx| {
                let value = drafting.flag(aid);
                *value = !*value;
                cx.notify();
            })
        },
    )
}

fn register(
    drafting: &Entity<Drafting>,
    ribbon: &Entity<Ribbon>,
    window: &Window,
    cx: &mut App,
) -> Subscription {
    let checked = |aid: Aid, command: Command| {
        let (is_on, flip) = toggle(drafting, aid);
        command.checked_when(is_on).on_run(flip)
    };
    let (running, start, stop) = (drafting.clone(), drafting.clone(), drafting.clone());
    let (tools, ribbon) = (drafting.clone(), ribbon.clone());
    Commands::register_in(
        window,
        [
            Command::new("file.new", "New")
                .icon(Glyph::File)
                .shortcut("ctrl-n")
                .on_run(said("New drawing")),
            Command::new("file.open", "Open…")
                .icon(Glyph::FolderOpen)
                .shortcut("ctrl-o")
                .on_run(said("Open")),
            Command::new("file.save", "Save")
                .icon(Glyph::Save)
                .shortcut("ctrl-s")
                .on_run(said("Saved")),
            Command::new("edit.copy", "Copy")
                .icon(Glyph::Copy)
                .shortcut("ctrl-c")
                .on_run(said("Copied")),
            Command::new("edit.paste", "Paste")
                .icon(Glyph::Paste)
                .shortcut("ctrl-v")
                .enabled_when(|_, _| false),
            Command::new("edit.delete", "Delete")
                .icon(Glyph::Remove)
                .shortcut("delete")
                .on_run(said("Deleted")),
            checked(Aid::Grid, Command::new("view.grid", "Grid"))
                .icon(Glyph::Grid)
                .shortcut("f7"),
            checked(Aid::Snap, Command::new("view.snap", "Snap"))
                .icon(Glyph::Snap)
                .shortcut("f9"),
            checked(Aid::Ortho, Command::new("view.ortho", "Ortho"))
                .icon(Glyph::Ruler)
                .shortcut("f8"),
            checked(
                Aid::Lineweights,
                Command::new("view.lineweights", "Lineweights"),
            )
            .icon(Glyph::Layers),
            Command::new("view.table-tools", "Table tools")
                .icon(Glyph::Table)
                .checked_when({
                    let tools = tools.clone();
                    move |_, cx| tools.read(cx).table_tools
                })
                .on_run(move |_, cx| {
                    let shown = tools.update(cx, |drafting, cx| {
                        drafting.table_tools = !drafting.table_tools;
                        cx.notify();
                        drafting.table_tools
                    });
                    ribbon.update(cx, |ribbon, cx| ribbon.show_contextual("table", shown, cx));
                }),
            Command::new("view.zoom", "Zoom").icon(Glyph::ZoomFit),
            Command::new("view.palette", "Command palette…")
                .icon(Glyph::Search)
                .on_run(open_palette),
            Command::new("run.batch", "Run batch")
                .icon(Glyph::Run)
                .shortcut("f5")
                .enabled_when(move |_, cx| !running.read(cx).running)
                .on_run(move |_, cx| start.update(cx, |d, cx| set_running(d, true, cx))),
            Command::new("run.stop", "Stop")
                .icon(Glyph::Stop)
                .shortcut("shift-f5")
                .enabled_when({
                    let stop = stop.clone();
                    move |_, cx| stop.read(cx).running
                })
                .on_run(move |_, cx| stop.update(cx, |d, cx| set_running(d, false, cx))),
            Command::new("table.insert-row", "Insert row")
                .icon(Glyph::Add)
                .on_run(said("Row inserted")),
            Command::new("table.delete-row", "Delete row")
                .icon(Glyph::Remove)
                .on_run(said("Row deleted")),
            Command::new("help.about", "About")
                .icon(Glyph::Info)
                .on_run(said("Component gallery")),
        ],
        cx,
    )
}

fn set_running(drafting: &mut Drafting, running: bool, cx: &mut Context<Drafting>) {
    drafting.running = running;
    cx.notify();
}

fn file_menu(window: &mut Window, cx: &mut App) -> Menu {
    command_items(
        Menu::new(),
        ["file.new", "file.open", "file.save"],
        window,
        cx,
    )
    .separator()
    .submenu(
        MenuItem::new("Export").icon(Glyph::Export),
        Menu::new()
            .item(MenuItem::new("PDF"))
            .item(MenuItem::new("DXF")),
    )
}

fn edit_menu(window: &mut Window, cx: &mut App) -> Menu {
    command_items(
        Menu::new(),
        ["edit.copy", "edit.paste", "-", "edit.delete"],
        window,
        cx,
    )
}

fn view_menu(window: &mut Window, cx: &mut App) -> Menu {
    let ids = TOGGLES.into_iter().chain([
        "view.lineweights",
        "-",
        "view.table-tools",
        "-",
        "view.palette",
    ]);
    command_items(Menu::new().label("Drafting aids"), ids, window, cx)
}

fn run_menu(window: &mut Window, cx: &mut App) -> Menu {
    command_items(Menu::new(), ["run.batch", "run.stop"], window, cx)
}

fn help_menu(window: &mut Window, cx: &mut App) -> Menu {
    command_items(Menu::new(), ["help.about"], window, cx)
}

fn zoom_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new().choice(["Extents", "Window", "Previous"], Some(0), |_, _, _| {})
}

fn save_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new()
        .item(MenuItem::new("Save as…"))
        .item(MenuItem::new("Save all"))
}

fn menu_bar(window: &mut Window, cx: &mut App) -> Entity<MenuBar> {
    cx.new(|cx| {
        MenuBar::new(window, cx)
            .menu("File", file_menu)
            .menu("Edit", edit_menu)
            .menu("View", view_menu)
            .menu("Run", run_menu)
            .menu("Help", help_menu)
    })
}

/// The palette lists every command with its state as of opening.
pub(super) fn open_palette(window: &mut Window, cx: &mut App) {
    let group = |ids: &[&str], window: &Window, cx: &App| -> Vec<PaletteCommand> {
        ids.iter()
            .map(|id| PaletteCommand::command(id, window, cx))
            .collect()
    };
    let file = group(
        &[
            "file.new",
            "file.open",
            "file.save",
            "edit.copy",
            "edit.paste",
        ],
        window,
        cx,
    );
    let view = group(
        &["view.grid", "view.snap", "view.ortho", "view.table-tools"],
        window,
        cx,
    );
    let run = group(&["run.batch", "run.stop"], window, cx);
    CommandPalette::new("Run a command")
        .group("File and edit", file)
        .group("View", view)
        .group("Run", run)
        .open(window, cx);
}

impl Chrome {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let drafting = cx.new(|_| Drafting {
            grid: true,
            snap: true,
            table_tools: true,
            ..Drafting::default()
        });
        let units = ui::select_state(&UNITS, 0, window, cx);
        let (select, lineweights) = (units.clone(), drafting.clone());
        let ribbon = cx.new(|cx| {
            Ribbon::new(window, cx)
                .tab(
                    RibbonTab::new("home", "Home")
                        .group(
                            RibbonGroup::new("Drawing")
                                .large("file.new")
                                .small("file.open")
                                .split("file.save", save_menu),
                        )
                        .group(
                            RibbonGroup::new("Clipboard")
                                .launcher(said("Clipboard options"))
                                .large("edit.paste")
                                .small("edit.copy")
                                .small("edit.delete"),
                        )
                        .group(
                            RibbonGroup::new("Drafting aids")
                                .launcher(said("Drafting settings"))
                                .icons(TOGGLES)
                                .control(move |_, _| {
                                    ui::select(&select, "Units", FIELD_WIDTH / 2.)
                                        .into_any_element()
                                })
                                .control(move |_, cx| {
                                    let on = lineweights.read(cx).lineweights;
                                    ui::checkbox("ribbon-lineweights", "Lineweights", on)
                                        .on_click(|_, window, cx| {
                                            Commands::dispatch("view.lineweights", window, cx)
                                        })
                                        .into_any_element()
                                }),
                        )
                        .group(
                            RibbonGroup::new("Batch")
                                .large("run.batch")
                                .small("run.stop"),
                        ),
                )
                .tab(
                    RibbonTab::new("view", "View")
                        .group(
                            RibbonGroup::new("Show")
                                .small("view.grid")
                                .small("view.snap")
                                .small("view.ortho")
                                .small("view.lineweights")
                                .small("view.table-tools"),
                        )
                        .group(
                            RibbonGroup::new("Navigate")
                                .large_menu("view.zoom", zoom_menu)
                                .large("view.palette"),
                        ),
                )
                .tab(
                    RibbonTab::new("table", "Table tools").contextual().group(
                        RibbonGroup::new("Rows")
                            .large("table.insert-row")
                            .small("table.delete-row"),
                    ),
                )
        });
        let commands = register(&drafting, &ribbon, window, cx);
        ribbon.update(cx, |ribbon, cx| {
            ribbon.show_contextual("table", true, cx);
            ribbon.select("home", cx);
        });
        Self {
            drafting,
            strip: menu_bar(window, cx),
            ribbon,
            _commands: commands,
        }
    }

    pub fn ribbon(&self) -> Entity<Ribbon> {
        self.ribbon.clone()
    }
}

impl GalleryPage {
    pub(super) fn chrome(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = palette();
        let chrome = &self.chrome;
        let drafting = *chrome.drafting.read(cx);
        let on = TOGGLES
            .iter()
            .zip(["Grid", "Snap", "Ortho"])
            .filter(|(id, _)| {
                Commands::state(id, None, window, cx).and_then(|state| state.checked) == Some(true)
            })
            .map(|(_, name)| name)
            .collect::<Vec<_>>()
            .join(" · ");
        let toolbar = Toolbar::new("chrome-tools", "Drawing tools")
            .command("file.save", window, cx)
            .command("edit.copy", window, cx)
            .separator()
            .command("view.grid", window, cx)
            .command("view.snap", window, cx)
            .command("view.ortho", window, cx)
            .separator()
            .command("run.batch", window, cx)
            .command("run.stop", window, cx);
        let canvas = ui::context_menu(
            text::column()
                .id("chrome-canvas")
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(theme::metrics().s8))
                .bg(p.sunken)
                .child(ui::icon(Glyph::File, theme::metrics().icon_lg).faint())
                .child(text::body("A-101 Ground Floor Plan").muted())
                .child(text::small("Right-click for the same commands; the ribbon, toolbar, menus and palette share one registry.").faint()),
            |window, cx| {
                command_items(Menu::new(), ["edit.copy", "edit.paste", "-"], window, cx)
                    .item(MenuItem::command("view.grid", window, cx))
                    .item(MenuItem::command("view.snap", window, cx))
            },
        );
        let app = text::column()
            .flex_none()
            .h(px(WINDOW_HEIGHT))
            .rounded(px(theme::metrics().panel_radius))
            .border_1()
            .border_color(p.border_strong)
            .overflow_hidden()
            .bg(p.surface)
            .child(chrome.ribbon.clone())
            .child(ui::panel_toolbar().child(toolbar))
            .child(canvas)
            .child(
                StatusBar::new(
                    if drafting.running {
                        Tone::Info
                    } else {
                        Tone::Success
                    },
                    if drafting.running {
                        "Running batch"
                    } else {
                        "Ready"
                    },
                )
                .note(if on.is_empty() {
                    "No drafting aids".to_string()
                } else {
                    on
                }),
            );
        let strip = div()
            .h(px(theme::metrics().control))
            .flex()
            .items_center()
            .px(px(theme::metrics().s4))
            .border_1()
            .border_color(p.border)
            .rounded(px(theme::metrics().radius))
            .bg(p.surface)
            .child(chrome.strip.clone());
        let tools = drafting.table_tools;
        text::column()
            .gap(px(theme::metrics().s8))
            .child(app)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(theme::metrics().s8))
                    .child(div().flex_1().child(sample(
                        "Menu bar on its own",
                        sample_group("The same menus in a strip of their own").child(strip),
                    )))
                    .child(div().flex_1().child(sample(
                        "One registry",
                        sample_group("Each command once: the menu check, ribbon toggle, toolbar and palette follow it")
                            .child(
                                text::row()
                                    .child(
                                        ui::Button::new("chrome-grid", "Toggle grid")
                                            .small()
                                            .on_click(|_, window, cx| Commands::dispatch("view.grid", window, cx)),
                                    )
                                    .child(
                                        ui::Button::new("chrome-table", if tools { "Hide table tools" } else { "Show table tools" })
                                            .small()
                                            .on_click(|_, window, cx| Commands::dispatch("view.table-tools", window, cx)),
                                    )
                                    .child(
                                        ui::Button::new("chrome-open-palette", "Open palette")
                                            .small()
                                            .on_click(|_, window, cx| Commands::dispatch("view.palette", window, cx)),
                                    ),
                            ),
                    ))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::CHROME;
    use super::*;
    use gpui_kit::TestAppContext;

    /// The page draws with each menu open and the ribbon in each state.
    #[gpui_kit::test]
    fn every_state_of_the_chrome_page_draws(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let (page, window) = cx.add_window_view(|window, cx| GalleryPage::new(CHROME, window, cx));
        let (bar, ribbon) = window.update(|_, cx| {
            let chrome = &page.read(cx).chrome;
            (page.read(cx).frame.menu_bar.clone(), chrome.ribbon())
        });
        window.run_until_parked();
        for menu in 0..5 {
            window.update(|window, cx| bar.update(cx, |bar, cx| bar.open_menu(menu, window, cx)));
            window.run_until_parked();
        }
        window.simulate_keystrokes("escape escape");
        let steps: [fn(&mut Ribbon, &mut Context<Ribbon>); 5] = [
            |ribbon, cx| ribbon.select("view", cx),
            |ribbon, cx| ribbon.show_contextual("table", false, cx),
            |ribbon, cx| ribbon.show_contextual("table", true, cx),
            |ribbon, cx| ribbon.set_collapsed(true, cx),
            |ribbon, cx| ribbon.select("home", cx),
        ];
        for step in steps {
            window.update(|_, cx| ribbon.update(cx, step));
            window.run_until_parked();
        }
        window.update(|_, cx| assert!(ribbon.read(cx).is_collapsed()));
    }
}
