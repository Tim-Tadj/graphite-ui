//! The application shell: panels on three sides, tabbed documents, F6 regions
//! and a saved state that is read back.
use super::{GalleryPage, command_items, sample, sample_group};
use crate::theme::{self, palette};
use crate::{
    self as ui, AppState, Button, Command, Commands, DockPlacement, DockTabs, Glyph, IconButton,
    KeyValue, Menu, MenuBar, MenuItem, PanelFooter, PanelHeader, RailPanel, Region, Shell,
    ShellEvent, ShellPanel, StatusBar, TextExt, Tone, text,
};
use gpui_kit::{
    AnyView, App, AppContext, Context, ElementId, Entity, Focusable, IntoElement, ParentElement,
    Render, Styled, Subscription, Window, div, px,
};

const SAMPLE_HEIGHT: f32 = 500.;
const DRAWINGS: [&str; 3] = ["A-101 Ground floor", "A-102 First floor", "A-201 Sections"];
const DOCUMENTS: [&str; 9] = [
    "A-101 Ground floor plan",
    "A-102 First floor plan",
    "A-103 Roof plan",
    "A-201 Sections",
    "A-202 Elevations",
    "A-301 Door schedule",
    "A-302 Window schedule",
    "A-401 Details",
    "A-501 Title sheet",
];
const DIRTY: [usize; 2] = [1, 4];

pub struct Docks {
    shell: Entity<Shell>,
    menu_bar: Entity<MenuBar>,
    _commands: Subscription,
    _close: Subscription,
}

/// A document's view: the drawing itself, here only its name.
struct Canvas(&'static str);

impl Render for Canvas {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        text::column()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(theme::metrics().s8))
            .bg(palette().sunken)
            .child(ui::icon(Glyph::File, theme::metrics().icon_lg).faint())
            .child(text::body(self.0).muted())
    }
}

/// A panel in the three-band form: header with actions and a menu, body,
/// footer.
fn bands(title: &'static str, body: impl IntoElement, footer: &'static str) -> impl IntoElement {
    let header = PanelHeader::new(title)
        .actions(IconButton::new(
            ElementId::Name(format!("panel-action-{title}").into()),
            Glyph::Filter,
            "Filter",
        ))
        .overflow(|_, _| Menu::new().item(MenuItem::new("Refresh")));
    text::column()
        .size_full()
        .child(header)
        .child(div().flex_1().min_h_0().overflow_hidden().child(body))
        .child(PanelFooter::new(footer))
}

struct Drawings;

impl Render for Drawings {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = text::column()
            .p(px(theme::metrics().s8))
            .gap(px(theme::metrics().s4))
            .children(DRAWINGS.map(|name| {
                text::row()
                    .h(px(theme::metrics().row))
                    .child(ui::icon(Glyph::File, theme::metrics().icon).muted())
                    .child(text::body(name))
            }));
        bands("Drawings", rows, "3 drawings")
    }
}

struct Properties;

impl Render for Properties {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let facts = KeyValue::new()
            .label_width(72.)
            .item("Sheet", "A-101")
            .item("Scale", "1:100")
            .item("Paper", "A1")
            .item("Revision", "C");
        bands(
            "Properties",
            text::column().p(px(theme::metrics().s12)).child(facts),
            "Sheet A-101",
        )
    }
}

/// A panel that is a list of lines.
struct Lines(&'static str, &'static [&'static str]);

impl Render for Lines {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let lines = text::column()
            .p(px(theme::metrics().s8))
            .children(self.1.iter().map(|line| text::mono(*line).muted()));
        bands(self.0, lines, "Updated just now")
    }
}

/// The view behind a panel key, for building the shell and for restoring it.
fn view(key: &str, cx: &mut App) -> Option<AnyView> {
    Some(match key {
        "drawings" => cx.new(|_| Drawings).into(),
        "properties" => cx.new(|_| Properties).into(),
        "output" => cx
            .new(|_| {
                Lines(
                    "Output",
                    &[
                        "Opened A-101 Ground floor plan",
                        "Plotted 3 sheets",
                        "Layout restored",
                    ],
                )
            })
            .into(),
        "search" => cx
            .new(|_| {
                Lines(
                    "Search",
                    &["A-101  door", "A-201  door", "A-301  door schedule"],
                )
            })
            .into(),
        "layers" => cx
            .new(|_| Lines("Layers", &["Walls", "Doors", "Dimensions", "Furniture"]))
            .into(),
        "messages" => cx.new(|_| Lines("Messages", &["No problems found"])).into(),
        _ => {
            let name = DOCUMENTS.iter().find(|name| key == document_key(name))?;
            cx.new(|_| Canvas(name)).into()
        }
    })
}

fn document_key(name: &str) -> String {
    format!("doc:{}", name.split(' ').next().unwrap_or(name))
}

/// A panel on a rail, opened by `Alt+<digit>`.
fn pinned(
    (key, title, glyph, _): (&'static str, &'static str, Glyph, u8),
    cx: &mut App,
) -> Entity<ShellPanel> {
    let content = view(key, cx).expect("a known panel key");
    let panel = ShellPanel::pinned(key, title, content, cx)
        .icon(glyph, cx)
        .shortcut_of(format!("gallery.show_{key}"), cx);
    match key {
        "search" => panel.badge(|_| Some(12), cx),
        _ => panel,
    }
}

const PANELS: [(&str, &str, Glyph, u8); 6] = [
    ("drawings", "Drawings", Glyph::Folder, 1),
    ("search", "Search", Glyph::Search, 2),
    ("properties", "Properties", Glyph::Settings, 3),
    ("layers", "Layers", Glyph::Layers, 4),
    ("output", "Output", Glyph::Terminal, 5),
    ("messages", "Messages", Glyph::Info, 6),
];

/// One command per panel that shows it, so the rail tooltips name a shortcut.
fn show_commands(shell: &Entity<Shell>) -> Vec<Command> {
    PANELS
        .map(|(key, title, _, digit)| {
            let shell = shell.downgrade();
            Command::new(format!("gallery.show_{key}"), title)
                .shortcut(format!("alt-{digit}"))
                .on_run(move |window, cx| {
                    shell
                        .update(cx, |shell, cx| {
                            shell.set_panel_hidden(key, false, window, cx)
                        })
                        .ok();
                })
        })
        .into()
}

impl Docks {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let shell = cx.new(|cx| Shell::new("gallery-shell", window, cx));
        let menu_bar = cx.new(|cx| {
            MenuBar::new(window, cx).menu("View", |window, cx| {
                command_items(
                    Menu::new(),
                    [
                        "view.toggle_left_panel",
                        "view.toggle_right_panel",
                        "view.toggle_bottom_panel",
                        "view.reset_layout",
                        "-",
                        "view.next_region",
                        "view.previous_region",
                        "-",
                        "window.close_document",
                    ],
                    window,
                    cx,
                )
            })
        });
        let bar = menu_bar.clone();
        shell.update(cx, |shell, cx| {
            shell.add_region(
                Region::new("menu", "Menu bar", move |_, cx| {
                    Some(bar.read(cx).focus_handle(cx))
                })
                .at(Region::TITLE_BAR),
            );
            let documents = DOCUMENTS.map(|name| {
                let key = document_key(name);
                let content = view(&key, cx).expect("a known document key");
                ShellPanel::new(key, name, content, cx)
            });
            for ix in DIRTY {
                documents[ix].update(cx, |panel, cx| panel.set_dirty(true, cx));
            }
            let [drawings, search, properties, layers, output, messages] =
                PANELS.map(|p| pinned(p, cx));
            shell.set_dock(
                DockPlacement::Left,
                [drawings, search],
                px(190.),
                window,
                cx,
            );
            shell.set_dock(
                DockPlacement::Right,
                [properties, layers],
                px(200.),
                window,
                cx,
            );
            shell.set_dock(
                DockPlacement::Bottom,
                [output, messages],
                px(130.),
                window,
                cx,
            );
            for placement in [
                DockPlacement::Left,
                DockPlacement::Right,
                DockPlacement::Bottom,
            ] {
                shell.set_dock_tabs(placement, DockTabs::Rail, window, cx);
            }
            shell.set_documents(documents, window, cx);
        });
        let mut all = Shell::commands(&shell);
        all.extend(show_commands(&shell));
        let commands = Commands::register_in(window, all, cx);
        let close = cx.subscribe_in(&shell, window, |_, shell, event, window, cx| {
            if let ShellEvent::CloseRequested(document) = event {
                ask_to_discard(shell, document, window, cx);
            }
        });
        Self {
            shell,
            menu_bar,
            _commands: commands,
            _close: close,
        }
    }
}

/// A document with unsaved changes closes only once the user agrees.
fn ask_to_discard(
    shell: &Entity<Shell>,
    document: &Entity<ShellPanel>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = document.read(cx).title().clone();
    let (shell, document) = (shell.downgrade(), document.clone());
    ui::confirm("Discard changes?", format!("{title} has unsaved changes."))
        .tone(Tone::Danger)
        .confirm_label("Discard")
        .on_result(move |result, window, cx| {
            if result.confirmed {
                shell
                    .update(cx, |shell, cx| {
                        shell.close_document_now(&document, window, cx)
                    })
                    .ok();
            }
        })
        .open(window, cx);
}

/// Saves the state, reads it back through JSON and rebuilds the layout from it.
fn reload(shell: &Entity<Shell>, window: &mut Window, cx: &mut App) {
    shell.update(cx, |shell, cx| {
        let saved = shell.state(window, cx);
        let Ok(json) = saved.to_json() else { return };
        let Ok(state) = AppState::from_json(&json) else {
            return;
        };
        let loaded = shell.restore(&state, |key, _, cx| view(key, cx), window, cx);
        if let Err(error) = loaded {
            ui::notify(Tone::Danger, error.to_string(), window, cx);
        }
    });
}

impl GalleryPage {
    pub(super) fn docks(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::Div {
        let p = palette();
        let m = theme::metrics();
        let docks = &self.docks;
        let state = docks.shell.read(cx).state(window, cx);
        let panels = state.dock.as_ref().map_or(0, |dock| {
            [&dock.left_dock, &dock.right_dock, &dock.bottom_dock]
                .into_iter()
                .flatten()
                .count()
        });
        let shell = docks.shell.clone();
        let app = text::column()
            .flex_none()
            .h(px(SAMPLE_HEIGHT))
            .rounded(px(m.panel_radius))
            .border_1()
            .border_color(p.border_strong)
            .overflow_hidden()
            .bg(p.surface)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(px(m.control))
                    .px(px(m.s4))
                    .border_b_1()
                    .border_color(p.border)
                    .child(docks.menu_bar.clone()),
            )
            .child(div().flex_1().min_h_0().child(docks.shell.clone()))
            .child(
                StatusBar::new(Tone::Neutral, "Ready")
                    .note("F6 and Shift+F6 move between the menu bar, panels and documents"),
            );
        let save = Button::new("docks-reload", "Save and reload layout")
            .small()
            .on_click(move |_, window, cx| reload(&shell, window, cx));
        let facts = KeyValue::new()
            .label_width(120.)
            .item(
                "Window",
                format!("{:.0} × {:.0}", state.window.width, state.window.height),
            )
            .item(
                "Maximised",
                if state.window.maximised { "Yes" } else { "No" },
            )
            .item(
                "Display",
                state
                    .window
                    .display
                    .clone()
                    .unwrap_or_else(|| "None".into()),
            )
            .item("Panel areas", panels.to_string());
        text::column()
            .gap(px(m.s8))
            .child(app)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(m.s8))
                    .child(div().flex_1().child(sample(
                        "Application state",
                        sample_group("Saved as JSON by the application, which picks the file")
                            .child(facts)
                            .child(save),
                    )))
                    .child(div().flex_1().child(sample(
                        "Documents",
                        sample_group("Tabs close, reorder by dragging and list in the overflow menu; a dot marks unsaved changes, and closing one asks first")
                            .child(text::hint("Press Ctrl+W to close the shown document.")),
                    ))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::super::DOCKS;
    use super::*;
    use crate::testing::{self, TestWindow};
    use gpui_kit::TestAppContext;

    /// F6 walks the regions, Ctrl+W closes a document, and a saved layout
    /// comes back with every panel.
    #[gpui_kit::test]
    fn the_shell_cycles_closes_and_reloads(cx: &mut TestAppContext) {
        let mut window = testing::open_view(cx, |window, cx| GalleryPage::new(DOCKS, window, cx));
        let shell = window.update_view(|page, _, _| page.docks.shell.clone());
        let region = |window: &mut TestWindow<GalleryPage>| {
            window.update(|window, cx| {
                shell
                    .read(cx)
                    .focused_region(window, cx)
                    .map(|region| region.id().to_string())
            })
        };
        let panels = |window: &mut TestWindow<GalleryPage>| {
            window.update(|_, cx| {
                let json = serde_json::to_string(&shell.read(cx).dump(cx)).unwrap();
                json.matches("GraphitePanel").count()
            })
        };
        // (keys, region in focus afterwards)
        let steps = [
            ("f6", "menu"),
            ("f6", "left"),
            ("f6", "documents"),
            ("f6", "right"),
            ("f6", "bottom"),
            ("f6", "menu"),
            ("shift-f6", "bottom"),
        ];
        // Nothing has focus yet, so the first F6 has no key context to reach.
        window.update(|window, cx| Commands::run("view.next_region", window, cx));
        assert_eq!(region(&mut window).as_deref(), Some("menu"));
        for (keys, want) in steps.into_iter().skip(1) {
            window.press(keys);
            assert_eq!(region(&mut window).as_deref(), Some(want), "after {keys}");
        }
        assert_eq!(panels(&mut window), DOCUMENTS.len() + 6);
        window.update(|window, cx| reload(&shell, window, cx));
        window.settle();
        assert_eq!(panels(&mut window), DOCUMENTS.len() + 6);
        window.update(|window, cx| Commands::run("window.close_document", window, cx));
        window.settle();
        assert_eq!(panels(&mut window), DOCUMENTS.len() + 5);
    }
}
