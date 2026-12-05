//! A command palette on Kit's command list, which owns the search field,
//! filtering and keyboard movement, shown in a modal without chrome.
use super::display::key_label;
use super::text::{self, TextExt};
use crate::icons::icon_at;
use crate::theme::{self, palette};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::{IconNamed, WindowExt};
use gpui_kit::{App, AppContext, ParentElement, SharedString, Styled, Window, div, px};
use std::rc::Rc;

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

const WIDTH: f32 = 520.;
const TOP: f32 = 96.;

/// One entry of a [`CommandPalette`].
#[derive(Clone)]
pub struct PaletteCommand {
    label: SharedString,
    glyph: Option<SharedString>,
    shortcut: Option<SharedString>,
    keywords: Vec<SharedString>,
    run: Option<Run>,
}

impl PaletteCommand {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            glyph: None,
            shortcut: None,
            keywords: Vec::new(),
            run: None,
        }
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    /// A hint in keystroke syntax, such as `ctrl-d`; it binds no key.
    pub fn shortcut(mut self, keys: &'static str) -> Self {
        self.shortcut = Some(key_label(keys));
        self
    }
    /// Other words a search should find this command by.
    pub fn keywords<S: Into<SharedString>>(mut self, words: impl IntoIterator<Item = S>) -> Self {
        self.keywords = words.into_iter().map(Into::into).collect();
        self
    }
    pub fn on_run(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.run = Some(Rc::new(f));
        self
    }

    fn kit(&self) -> CommandItem {
        let (label, glyph, shortcut) = (
            self.label.clone(),
            self.glyph.clone(),
            self.shortcut.clone(),
        );
        CommandItem::new()
            .label(self.label.clone())
            .keywords(self.keywords.iter().cloned())
            .child(move |_, _| {
                text::row()
                    .flex_1()
                    .gap(px(theme::S8))
                    .child(
                        div()
                            .flex_none()
                            .w(px(theme::ICON_SM))
                            .text_color(palette().muted)
                            .children(glyph.clone().map(|path| icon_at(path, theme::ICON_SM))),
                    )
                    .child(text::body(label.clone()).flex_1())
                    .children(shortcut.clone().map(|keys| text::small(keys).faint()))
            })
    }
}

/// Searchable commands in headed groups; the chosen one runs after the
/// palette closes.
#[derive(Clone)]
pub struct CommandPalette {
    placeholder: SharedString,
    groups: Vec<(SharedString, Vec<PaletteCommand>)>,
}

impl CommandPalette {
    pub fn new(placeholder: impl Into<SharedString>) -> Self {
        Self {
            placeholder: placeholder.into(),
            groups: Vec::new(),
        }
    }
    pub fn group(
        mut self,
        label: impl Into<SharedString>,
        commands: impl IntoIterator<Item = PaletteCommand>,
    ) -> Self {
        self.groups
            .push((label.into(), commands.into_iter().collect()));
        self
    }

    pub fn open(self, window: &mut Window, cx: &mut App) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        let focus = state.clone();
        let spec = Rc::new(self);
        window.open_dialog(cx, move |kit, _, _| {
            let chosen = spec.clone();
            let groups = spec.groups.iter().map(|(label, commands)| {
                CommandGroup::new()
                    .label(label.clone())
                    .items(commands.iter().map(PaletteCommand::kit))
            });
            let p = palette();
            kit.w(px(WIDTH))
                .margin_top(px(TOP))
                .p_0()
                .bg(p.surface)
                .border_color(p.border)
                .rounded(px(theme::PANEL_RADIUS))
                .text_color(p.text)
                .text_size(px(theme::BODY))
                .close_button(false)
                .child(
                    groups
                        .fold(Command::new(&state), Command::group)
                        .placeholder(spec.placeholder.clone())
                        .bordered(false)
                        .on_confirm(move |index, window, cx| {
                            let run = chosen
                                .groups
                                .get(index.section)
                                .and_then(|(_, commands)| commands.get(index.row))
                                .and_then(|command| command.run.clone());
                            window.close_dialog(cx);
                            if let Some(run) = run {
                                run(window, cx)
                            }
                        }),
                )
        });
        focus.update(cx, |state, cx| state.focus(window, cx));
    }
}
