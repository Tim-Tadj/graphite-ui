//! A mock application window: title bar with menus, ribbon, workspace and
//! status bar, all reading one command registry.
use super::{FIELD_WIDTH, GalleryPage, command_items, said, sample, sample_group};
use crate::theme::{self, palette};
use crate::{
    self as ui, Chip, ChipPart, Command, CommandPalette, Commands, Dash, Focus, Glyph, Menu,
    MenuBar, MenuItem, PaletteCommand, Ribbon, RibbonGroup, RibbonTab, StatusBar, Swatch, TextExt,
    TitleBar, Tone, Toolbar, text,
};
use crate::{AppMenuButton, CommandBox, QuickAccess};
use crate::{Edit, HistoryList, UndoStack};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement,
    ParentElement, Styled, Subscription, WeakEntity, Window, div, px,
};

const WINDOW_HEIGHT: f32 = 440.;
const HISTORY_HEIGHT: f32 = 160.;
/// The widths the collapsing ribbon is drawn at: every group full, some as
/// icons, and some as dropdowns.
const RIBBON_WIDTHS: [f32; 3] = [900., 560., 320.];
const UNITS: [&str; 3] = ["Millimetres", "Metres", "Inches"];
const TOGGLES: [&str; 3] = ["view.grid", "view.snap", "view.ortho"];
const DASHES: [(&str, Dash); 3] = [
    ("Solid", Dash::Solid),
    ("Dashed", Dash::Dashed),
    ("Dotted", Dash::Dotted),
];
const WEIGHTS: [f32; 3] = [1., 2., 4.];
const OPACITIES: [f32; 3] = [1., 0.6, 0.3];

/// What the commands change; the page only reads it.
#[derive(Clone, Copy, Default)]
pub struct Drafting {
    grid: bool,
    snap: bool,
    ortho: bool,
    lineweights: bool,
    table_tools: bool,
    running: bool,
    moved: i32,
    typed: i32,
    /// Palette index of the line and fill colour, 0 for none.
    line: usize,
    fill: usize,
    dash: usize,
    weight: usize,
    opacity: usize,
}

fn colour(at: usize) -> Swatch {
    match at {
        0 => Swatch::none(),
        at => Swatch::new(theme::palette().categorical[at - 1]),
    }
}

/// Which part of the style chip a menu changes.
#[derive(Clone, Copy)]
enum Part {
    Line,
    Fill,
    Dash,
    Weight,
    Opacity,
}

impl Drafting {
    fn set(&mut self, part: Part, at: usize) {
        *match part {
            Part::Line => &mut self.line,
            Part::Fill => &mut self.fill,
            Part::Dash => &mut self.dash,
            Part::Weight => &mut self.weight,
            Part::Opacity => &mut self.opacity,
        } = at;
    }
}

/// Changes `part`, then repaints what shows it: the ribbon's split bars for a
/// colour, and for the rest only the chip, which flashes.
fn style(
    drafting: &Entity<Drafting>,
    ribbon: &WeakEntity<Ribbon>,
    part: Part,
    at: usize,
    cx: &mut App,
) {
    drafting.update(cx, |drafting, cx| {
        drafting.set(part, at);
        cx.notify();
    });
    let flash = match part {
        Part::Line | Part::Fill => 1,
        Part::Dash | Part::Weight => 2,
        Part::Opacity => 3,
    };
    ribbon
        .update(cx, |ribbon, cx| match part {
            Part::Line | Part::Fill => cx.notify(),
            _ => ribbon.repaint_trailing(cx),
        })
        .ok();
    Chip::flash("ribbon-chip", flash, cx);
}

fn colour_menu(
    drafting: &Entity<Drafting>,
    ribbon: &WeakEntity<Ribbon>,
    part: Part,
) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
    let (drafting, ribbon) = (drafting.clone(), ribbon.clone());
    move |_, _| {
        let swatches = std::iter::once(Swatch::none().key_hint("0"))
            .chain(Swatch::categorical())
            .collect::<Vec<_>>();
        let (drafting, ribbon) = (drafting.clone(), ribbon.clone());
        Menu::new().swatches(swatches, move |at, _, cx| {
            style(&drafting, &ribbon, part, *at, cx)
        })
    }
}

fn choice_menu(
    drafting: &Entity<Drafting>,
    ribbon: &WeakEntity<Ribbon>,
    part: Part,
    labels: &'static [&'static str],
) -> impl Fn(&mut Window, &mut App) -> Menu + 'static {
    let (drafting, ribbon) = (drafting.clone(), ribbon.clone());
    move |_, cx| {
        let now = drafting.read(cx);
        let current = match part {
            Part::Dash => now.dash,
            Part::Weight => now.weight,
            _ => now.opacity,
        };
        let (drafting, ribbon) = (drafting.clone(), ribbon.clone());
        Menu::new().choice(labels.iter().copied(), Some(current), move |at, _, cx| {
            style(&drafting, &ribbon, part, *at, cx)
        })
    }
}

/// The style chip at the right of the tab row.
fn chip(drafting: &Entity<Drafting>, cx: &App) -> Chip {
    let now = *drafting.read(cx);
    Chip::new("ribbon-chip")
        .name("Style")
        .part(ChipPart::glyph(Glyph::Edit).tooltip("Pen tool"))
        .part(ChipPart::swatch(colour(now.line), colour(now.fill)).tooltip("Line and fill"))
        .part(ChipPart::stroke(WEIGHTS[now.weight], DASHES[now.dash].1).tooltip("Line style"))
        .part(ChipPart::opacity(theme::palette().text, OPACITIES[now.opacity]).tooltip("Opacity"))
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

#[derive(Clone, Copy)]
enum Change {
    Moved,
    Typed,
}

fn apply(drafting: &Entity<Drafting>, change: Change, by: i32, cx: &mut App) {
    drafting.update(cx, |drafting, cx| {
        match change {
            Change::Moved => drafting.moved += by,
            Change::Typed => drafting.typed += by,
        }
        cx.notify();
    });
}

/// The application changes its own data, then tells the stack how to reverse it.
fn record(
    stack: &mut UndoStack,
    drafting: &Entity<Drafting>,
    (label, change, by): (&'static str, Change, i32),
    cx: &mut Context<UndoStack>,
) {
    apply(drafting, change, by, cx);
    let (undo, redo) = (drafting.clone(), drafting.clone());
    let edit = Edit::new(
        label,
        move |_, cx| apply(&undo, change, -by, cx),
        move |_, cx| apply(&redo, change, by, cx),
    );
    let typing = matches!(change, Change::Typed);
    stack.push(
        if typing {
            edit.merge_key("typing")
        } else {
            edit
        },
        cx,
    );
}

const MOVE: (&str, Change, i32) = ("Move", Change::Moved, 10);
const TYPE: (&str, Change, i32) = ("Type text", Change::Typed, 1);

pub struct Chrome {
    drafting: Entity<Drafting>,
    history: Entity<UndoStack>,
    _edit: Subscription,
    strip: Entity<MenuBar>,
    ribbon: Entity<Ribbon>,
    /// Tabs only, for the title bar samples.
    tabs: Entity<Ribbon>,
    /// One ribbon per width in [`RIBBON_WIDTHS`].
    narrow: [Entity<Ribbon>; 3],
    /// One app-menu button for each title bar sample.
    app_menus: [Entity<AppMenuButton>; 3],
    /// Likewise a quick-access toolbar, the last one folded.
    quick: [Entity<QuickAccess>; 3],
    _commands: Subscription,
}

/// A ribbon whose groups collapse, with a tinted contextual tab shown beside
/// the tab on show.
fn collapsing_ribbon(window: &mut Window, cx: &mut App) -> Entity<Ribbon> {
    cx.new(|cx| {
        let mut ribbon = Ribbon::new(window, cx)
            .tab(
                RibbonTab::new("home", "Home")
                    .key_tip("H")
                    .group(
                        RibbonGroup::new("Drawing")
                            .large("file.new")
                            .small("file.open")
                            .small_split("file.save", save_menu),
                    )
                    .group(
                        RibbonGroup::new("Clipboard")
                            .collapse_order(2)
                            .collapsed_icon(Glyph::Paste)
                            .large("edit.paste")
                            .small("edit.undo")
                            .small("edit.redo")
                            .small("edit.copy")
                            .small("edit.delete"),
                    )
                    .group(
                        RibbonGroup::new("Show")
                            .collapse_order(1)
                            .small("view.grid")
                            .small("view.snap")
                            .small("view.ortho")
                            .small("view.lineweights")
                            .small("view.table-tools")
                            .small("view.zoom")
                            .small("view.palette"),
                    )
                    .group(
                        RibbonGroup::new("Batch")
                            .collapse_order(3)
                            .large("run.batch")
                            .small("run.stop"),
                    ),
            )
            .tab(RibbonTab::new("view", "View").key_tip("W"))
            .tab(
                RibbonTab::new("format", "Format")
                    .contextual()
                    .glyph(|_| Some(Glyph::Edit))
                    .tinted(|_| true),
            );
        ribbon.show_contextual("format", true, Focus::Keep, cx);
        ribbon
    })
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
    history: &Entity<UndoStack>,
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
    let (dirty, saved) = (history.clone(), history.clone());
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
                .enabled_when(move |_, cx| dirty.read(cx).is_dirty())
                .on_run(move |window, cx| {
                    saved.update(cx, |history, cx| history.mark_clean(cx));
                    said("Saved")(window, cx);
                }),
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
                    ribbon.update(cx, |ribbon, cx| {
                        ribbon.show_contextual("table", shown, Focus::Select, cx)
                    });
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
            Command::new("format.line", "Line colour")
                .icon(Glyph::Edit)
                .on_run(said("Line colour applied")),
            Command::new("format.fill", "Fill colour")
                .icon(Glyph::Layers)
                .on_run(said("Fill colour applied")),
            Command::new("format.style", "Line style")
                .icon(Glyph::Ruler)
                .on_run(said("Line style")),
            Command::new("format.weight", "Line weight")
                .icon(Glyph::Table)
                .on_run(said("Line weight")),
            Command::new("format.opacity", "Opacity")
                .icon(Glyph::Grid)
                .on_run(said("Opacity")),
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
        [
            "edit.undo",
            "edit.redo",
            "-",
            "edit.copy",
            "edit.paste",
            "-",
            "edit.delete",
        ],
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

fn mock_app_menu(window: &mut Window, cx: &mut Context<AppMenuButton>) -> AppMenuButton {
    AppMenuButton::new(Glyph::Layers, window, cx).menu(|window, cx| {
        let ids = [
            "file.new",
            "file.open",
            "file.save",
            "-",
            "view.palette",
            "-",
        ];
        command_items(
            Menu::new(),
            ids.into_iter().chain(["help.about"]),
            window,
            cx,
        )
    })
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

fn paste_menu(_: &mut Window, _: &mut App) -> Menu {
    Menu::new()
        .item(MenuItem::new("Paste special…"))
        .item(MenuItem::new("Paste in place"))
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
fn open_palette(window: &mut Window, cx: &mut App) {
    palette_of(window, cx).open(window, cx)
}

fn palette_of(window: &Window, cx: &App) -> CommandPalette {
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
            "edit.undo",
            "edit.redo",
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
}

impl Chrome {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let drafting = cx.new(|_| Drafting {
            grid: true,
            snap: true,
            line: 1,
            fill: 2,
            opacity: 1,
            table_tools: true,
            ..Drafting::default()
        });
        let units = ui::select_state(&UNITS, 0, window, cx);
        let (select, lineweights) = (units.clone(), drafting.clone());
        let quick = [false, false, true].map(|folded| {
            let ids = ["file.save", "edit.undo", "edit.redo"];
            cx.new(|_| QuickAccess::new(ids).folded(folded))
        });
        let first = quick[0].clone();
        let ribbon = cx.new(|cx| {
            let me = cx.weak_entity();
            let (shown, repaint) = (drafting.clone(), drafting.clone());
            Ribbon::new(window, cx)
                .quick_access(&first)
                .trailing(move |_, cx| chip(&repaint, cx).into_any_element())
                .pinned_group(
                    RibbonGroup::new("Clipboard")
                        .launcher(said("Clipboard options"))
                        .large_split("edit.paste", paste_menu)
                        .small("edit.undo")
                        .small("edit.redo")
                        .small("edit.copy")
                        .small("edit.delete"),
                )
                .tab(
                    RibbonTab::new("home", "Home")
                        .group(
                            RibbonGroup::new("Drawing")
                                .large("file.new")
                                .small("file.open")
                                .small_split("file.save", save_menu),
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
                        .group(RibbonGroup::new("Show").rows(|rows| {
                            rows.row(|row| row.check("view.grid").check("view.snap"))
                                .row(|row| row.check("view.ortho").check("view.lineweights"))
                                .row(|row| row.check("view.table-tools"))
                        }))
                        .group(
                            RibbonGroup::new("Navigate")
                                .large_menu("view.zoom", zoom_menu)
                                .large("view.palette"),
                        ),
                )
                .tab(
                    RibbonTab::new("format", "Format")
                        .group(
                            RibbonGroup::new("Colour")
                                .split_swatch(
                                    "format.line",
                                    {
                                        let read = shown.clone();
                                        move |cx| colour(read.read(cx).line)
                                    },
                                    colour_menu(&shown, &me, Part::Line),
                                )
                                .split_swatch(
                                    "format.fill",
                                    {
                                        let read = shown.clone();
                                        move |cx| colour(read.read(cx).fill)
                                    },
                                    colour_menu(&shown, &me, Part::Fill),
                                )
                                .small_menu(
                                    "format.opacity",
                                    choice_menu(
                                        &shown,
                                        &me,
                                        Part::Opacity,
                                        &["100%", "60%", "30%"],
                                    ),
                                ),
                        )
                        .group(RibbonGroup::new("Stroke").rows(|rows| {
                            rows.row(|row| {
                                row.small_menu(
                                    "format.style",
                                    choice_menu(
                                        &shown,
                                        &me,
                                        Part::Dash,
                                        &["Solid", "Dashed", "Dotted"],
                                    ),
                                )
                                .small_menu(
                                    "format.weight",
                                    choice_menu(
                                        &shown,
                                        &me,
                                        Part::Weight,
                                        &["1 pt", "2 pt", "4 pt"],
                                    ),
                                )
                            })
                            .row(|row| {
                                row.check("view.grid")
                                    .check("view.snap")
                                    .check("view.ortho")
                            })
                        }))
                        .group(
                            RibbonGroup::new("Selection")
                                .visible_when({
                                    let on = shown.clone();
                                    move |_, cx| on.read(cx).table_tools
                                })
                                .small("edit.copy")
                                .small("edit.delete"),
                        ),
                )
                .tab(
                    RibbonTab::new("table", "Table tools")
                        .contextual()
                        .glyph(|_| Some(Glyph::Table))
                        .group(
                            RibbonGroup::new("Rows")
                                .large("table.insert-row")
                                .small("table.delete-row"),
                        ),
                )
        });
        let history = cx.new(|_| UndoStack::new());
        let commands = register(&drafting, &history, &ribbon, window, cx);
        // A document a little way into its life: saved after the typing, one
        // step done since and one undone, so every state of the list shows.
        history.update(cx, |history, cx| {
            for step in [MOVE, TYPE, TYPE, TYPE] {
                record(history, &drafting, step, cx);
            }
            history.mark_clean(cx);
            for step in [MOVE, TYPE] {
                record(history, &drafting, step, cx);
            }
        });
        UndoStack::undo(&history, window, cx);
        let edit_commands = {
            let history = history.clone();
            let commands = UndoStack::commands(move |_, _| Some(history.clone()));
            Commands::register_in(window, commands, cx)
        };
        ribbon.update(cx, |ribbon, cx| {
            ribbon.show_contextual("table", true, Focus::Select, cx);
            ribbon.select("format", cx);
        });
        Self {
            drafting,
            history,
            _edit: edit_commands,
            strip: menu_bar(window, cx),
            ribbon,
            tabs: cx.new(|cx| {
                ["Home", "Markup", "Measure", "View"]
                    .into_iter()
                    .fold(Ribbon::new(window, cx).without_tab_row(), |ribbon, name| {
                        ribbon.tab(RibbonTab::new(name.to_lowercase(), name))
                    })
            }),
            narrow: [(); 3].map(|_| collapsing_ribbon(window, cx)),
            quick,
            app_menus: [(); 3].map(|()| cx.new(|cx| mock_app_menu(window, cx))),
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
        let dirty = chrome.history.read(cx).is_dirty();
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
            .command("edit.undo", window, cx)
            .command("edit.redo", window, cx)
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
                .child(text::small(format!("Moved {} mm · {} characters typed", drafting.moved, drafting.typed)).faint())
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
                .note(format!(
                    "{}{}",
                    if on.is_empty() {
                        "No drafting aids"
                    } else {
                        &on
                    },
                    if dirty { " · Unsaved changes" } else { "" }
                )),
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
        let (stack, doc) = (chrome.history.clone(), chrome.drafting.clone());
        let edit_button =
            |id: &'static str,
             label: &'static str,
             edits: &'static [(&'static str, Change, i32)]| {
                let (stack, doc) = (stack.clone(), doc.clone());
                ui::Button::new(id, label)
                    .small()
                    .on_click(move |_, _, cx| {
                        let doc = &doc;
                        stack.update(cx, |stack, cx| match edits {
                            [one] => record(stack, doc, *one, cx),
                            _ => stack.transaction("Move and type", cx, |stack, cx| {
                                edits.iter().for_each(|edit| record(stack, doc, *edit, cx))
                            }),
                        })
                    })
            };
        let undo = sample(
            "Undo and history",
            sample_group("Each button is an edit the application made; undo, redo and a click on a step go through the same stack")
                .child(
                    text::row()
                        .child(edit_button("undo-move", "Move 10 mm", &[MOVE]))
                        .child(edit_button("undo-type", "Type a character", &[TYPE]))
                        .child(edit_button("undo-both", "Move and type", &[MOVE, TYPE]))
                        .child(ui::Button::new("undo-undo", "Undo").small().on_click(|_, window, cx| Commands::dispatch("edit.undo", window, cx)))
                        .child(ui::Button::new("undo-redo", "Redo").small().on_click(|_, window, cx| Commands::dispatch("edit.redo", window, cx)))
                        .child(ui::Button::new("undo-save", "Save").small().on_click(|_, window, cx| Commands::dispatch("file.save", window, cx))),
                )
                .child(
                    div()
                        .h(px(HISTORY_HEIGHT))
                        .flex()
                        .flex_col()
                        .border_1()
                        .border_color(p.border)
                        .rounded(px(theme::metrics().radius))
                        .child(HistoryList::new("chrome-history", &chrome.history)),
                ),
        );
        let narrow = sample(
            "Contextual tab and collapse",
            sample_group("Format is a tinted contextual tab shown beside Home; as the ribbon narrows its groups step down in their collapse order, to icons and then to dropdowns")
                .children(chrome.narrow.iter().zip(RIBBON_WIDTHS).map(|(ribbon, width)| {
                    div()
                        .w(px(width))
                        .border_1()
                        .border_color(p.border)
                        .rounded(px(theme::metrics().radius))
                        .overflow_hidden()
                        .child(ribbon.clone())
                })),
        );
        text::column()
            .gap(px(theme::metrics().s8))
            .child(app)
            .child(narrow)
            .child(title_bars(&chrome.tabs, &chrome.app_menus, &chrome.quick, window))
            .child(key_tips(&self.frame.key_tips))
            .child(undo)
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

/// A title bar as a window draws it, active and then inactive, with a
/// quick-access strip and tabs on the left, the title, and a command box.
fn title_bars(
    tabs: &Entity<Ribbon>,
    app_menus: &[Entity<AppMenuButton>; 3],
    quick: &[Entity<QuickAccess>; 3],
    window: &Window,
) -> AnyElement {
    let p = palette();
    let narrow = crate::Fold::of(window).command_icon;
    let bar = |at: usize, active: bool, folded: bool| {
        let command = CommandBox::new(palette_of)
            .shortcut("ctrl-shift-p")
            .folded(narrow || at == 2);
        let strip = Ribbon::tab_strip(tabs).folded(folded).inactive(!active);
        let bar = TitleBar::new()
            .embedded()
            .active(active)
            .app_menu(app_menus[at].clone())
            .leading(quick[at].clone())
            .leading(strip)
            .title("A-101 Plan.pdf")
            .center(text::dot(Tone::Warning))
            .trailing(command);
        div()
            .border_1()
            .border_color(p.border)
            .rounded(px(theme::metrics().radius))
            .overflow_hidden()
            .child(bar)
    };
    sample(
        "Title bar and tab strip",
        sample_group("The window's own bar is the one above this page; these are embedded copies: active, inactive, narrow with the tabs folded into a dropdown, and one unpainted over its backdrop")
            .child(bar(0, true, false))
            .child(bar(1, false, false))
            .child(bar(2, true, true))
            .child(
                div()
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(theme::metrics().radius))
                    .overflow_hidden()
                    .bg(p.sunken)
                    .child(
                        TitleBar::new()
                            .embedded()
                            .active(true)
                            .transparent(true)
                            .title("A-101 Plan.pdf"),
                    ),
            ),
    )
}

/// Buttons that show the window bar's key tips, as Alt or F10 would.
fn key_tips(tips: &Entity<crate::KeyTips>) -> AnyElement {
    let button = |id: &'static str, label: &'static str, tab: bool| {
        let tips = tips.clone();
        ui::Button::new(id, label)
            .small()
            .on_click(move |_, window, cx| {
                tips.update(cx, |tips, cx| {
                    tips.show(window, cx);
                    if tab {
                        tips.type_key("h", window, cx);
                    }
                })
            })
    };
    sample(
        "Key tips",
        sample_group("Alt or F10 letters the window's own bar: F the app menu, digits quick access, a letter per tab, Q the command box; a tab's letter then letters its commands, and Esc steps back")
            .child(
                text::row()
                    .child(button("chrome-key-tips", "Show key tips", false))
                    .child(button("chrome-key-tips-tab", "Show the Home tab's key tips", true)),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::super::CHROME;
    use super::*;
    use crate::testing;
    use gpui_kit::TestAppContext;

    /// The page draws with each menu open and the ribbon in each state.
    #[gpui_kit::test]
    fn every_state_of_the_chrome_page_draws(cx: &mut TestAppContext) {
        let mut window = testing::open_view(cx, |window, cx| GalleryPage::new(CHROME, window, cx));
        let (bar, ribbon) = window.update_view(|page, _, _| {
            let chrome = &page.chrome;
            (page.frame.menu_bar.clone(), chrome.ribbon())
        });
        window.settle();
        for menu in 0..5 {
            window.update(|window, cx| bar.update(cx, |bar, cx| bar.open_menu(menu, window, cx)));
            window.settle();
        }
        window.press("escape escape");
        let steps: [fn(&mut Ribbon, &mut Context<Ribbon>); 5] = [
            |ribbon, cx| ribbon.select("view", cx),
            |ribbon, cx| ribbon.show_contextual("table", false, Focus::Keep, cx),
            |ribbon, cx| ribbon.show_contextual("table", true, Focus::Select, cx),
            |ribbon, cx| ribbon.set_collapsed(true, cx),
            |ribbon, cx| ribbon.select("home", cx),
        ];
        for step in steps {
            window.update(|_, cx| ribbon.update(cx, step));
            window.settle();
        }
        window.update(|_, cx| assert!(ribbon.read(cx).is_collapsed()));
    }
}
