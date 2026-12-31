//! A minimal Graphite UI application to copy: theme, title bar with menus from
//! one command registry, a shell with a panel and documents, saved and
//! restored layout, and a toast. `cargo run -p graphite-ui --example starter`.
use graphite_ui::gpui_kit::{
    self, AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, px,
};
use graphite_ui::prelude::*;
use graphite_ui::{
    AppState, Assets, Command, Commands, DockPlacement, Menu, MenuBar, MenuItem, Shell, ShellPanel,
    TitleBar, ask_before_close, command_scope, notify, page,
};
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// Where the layout is kept; an application would use its settings folder.
pub fn state_path() -> PathBuf {
    std::env::temp_dir().join("graphite-ui-starter.json")
}

/// The content of the panel and of every document.
struct Note(SharedString);

impl Render for Note {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .p(px(theme::metrics().s12))
            .child(text::body(self.0.clone()))
    }
}

/// The view behind a panel key, for building the shell and for restoring it.
fn view(key: &str, cx: &mut App) -> Option<AnyView> {
    let text = match key {
        "notes" => "Panels hold tools beside the documents.".to_string(),
        _ => format!("Document {}", key.strip_prefix("doc:")?),
    };
    Some(cx.new(|_| Note(text.into())).into())
}

fn save(path: &Path, shell: &Entity<Shell>, window: &Window, cx: &App) -> Result<(), String> {
    let json = shell
        .read(cx)
        .state(window, cx)
        .to_json()
        .map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

pub fn load(path: &Path) -> Option<AppState> {
    AppState::from_json(&std::fs::read_to_string(path).ok()?).ok()
}

pub struct Starter {
    shell: Entity<Shell>,
    menu_bar: Entity<MenuBar>,
    _commands: Subscription,
}

impl Starter {
    pub fn new(
        path: PathBuf,
        saved: Option<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shell = cx.new(|cx| Shell::new("main", window, cx));
        shell.update(cx, |shell, cx| match &saved {
            Some(state) => {
                shell
                    .restore(state, |key, _, cx| view(key, cx), window, cx)
                    .ok();
            }
            None => {
                let notes = ShellPanel::pinned("notes", "Notes", view("notes", cx).unwrap(), cx);
                shell.set_dock(DockPlacement::Left, [notes], px(220.), window, cx);
                let first = ShellPanel::new("doc:1", "Document 1", view("doc:1", cx).unwrap(), cx);
                shell.open_document(first, window, cx);
            }
        });

        let (saver, creator, closing) = (shell.clone(), shell.clone(), shell.clone());
        let (path, close_path) = (path.clone(), path);
        let documents = Cell::new(1);
        let mut commands = vec![
            Command::new("file.new", "New document")
                .icon(Glyph::File)
                .shortcut("ctrl-n")
                .on_run(move |window, cx| {
                    documents.set(documents.get() + 1);
                    let n = documents.get();
                    creator.update(cx, |shell, cx| {
                        let key = format!("doc:{n}");
                        let view = view(&key, cx).unwrap();
                        let panel = ShellPanel::new(key, format!("Document {n}"), view, cx);
                        shell.open_document(panel, window, cx);
                    });
                }),
            Command::new("file.save", "Save layout")
                .icon(Glyph::Save)
                .shortcut("ctrl-s")
                .on_run(move |window, cx| match save(&path, &saver, window, cx) {
                    Ok(()) => notify(Tone::Success, "Layout saved", window, cx),
                    Err(error) => notify(Tone::Danger, error, window, cx),
                }),
        ];
        commands.extend(Shell::commands(&shell));
        let commands = Commands::register_in(window, commands, cx);
        ask_before_close(window, cx, move |window, cx| {
            save(&close_path, &closing, window, cx).ok();
            true
        });

        let menu_bar = cx.new(|cx| {
            MenuBar::new(window, cx)
                .menu("File", |window, cx| {
                    Menu::new()
                        .item(MenuItem::command("file.new", window, cx))
                        .item(MenuItem::command("file.save", window, cx))
                })
                .menu("View", |window, cx| {
                    Menu::new().item(MenuItem::command("view.toggle_left_panel", window, cx))
                })
        });
        Self {
            shell,
            menu_bar,
            _commands: commands,
        }
    }
}

impl Render for Starter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        command_scope(page())
            .child(
                TitleBar::new()
                    .icon(Glyph::Folder)
                    .menu_bar(&self.menu_bar)
                    .title("Starter"),
            )
            .child(div().flex_1().min_h_0().child(self.shell.clone()))
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(Assets::default())
        .run(|cx| {
            graphite_ui::init(cx);
            let path = state_path();
            let saved = load(&path);
            let options = match &saved {
                Some(state) => state.window_options(TitleBar::window_options(), cx),
                None => TitleBar::window_options(),
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Starter::new(path, saved, window, cx))
            })
            .expect("failed to open the window");
        });
}
