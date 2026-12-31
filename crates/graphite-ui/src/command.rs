//! A command palette on Kit's command list, which owns the search field,
//! filtering and keyboard movement, shown in a modal without chrome.
use super::display::key_label;
use super::text::{self, TextExt};
use crate::commands::Commands;
use crate::icons::{Glyph, icon, icon_at};
use crate::theme::{self, palette};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::{Disableable, IconNamed};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Bounds, ParentElement, Pixels, SharedString, Styled, Window, div, px,
};
use std::rc::Rc;

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// One entry of a [`CommandPalette`].
#[derive(Clone)]
pub struct PaletteCommand {
    label: SharedString,
    glyph: Option<SharedString>,
    shortcut: Option<SharedString>,
    keywords: Vec<SharedString>,
    checked: bool,
    disabled: bool,
    run: Option<Run>,
}

impl PaletteCommand {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            glyph: None,
            shortcut: None,
            keywords: Vec::new(),
            checked: false,
            disabled: false,
            run: None,
        }
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
    /// A hint in keystroke syntax, such as `ctrl-d`; it binds no key.
    pub fn shortcut(mut self, keys: &str) -> Self {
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
    /// A check mark at the trailing edge, for a toggle that is on.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    /// Shown dimmed; the palette skips it and Enter does not run it.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// The registered command `id`, with its state as of now for the element
    /// focused now; running it sends [`RunCommand`](crate::RunCommand) there.
    pub fn command(id: &str, window: &Window, cx: &App) -> Self {
        let target = window.focused(cx);
        let (Some(command), Some(state)) = (
            Commands::get(id, window, cx),
            Commands::state(id, target.as_ref(), window, cx),
        ) else {
            return Self::new(SharedString::from(id.to_string())).disabled(true);
        };
        let run_id = command.id().clone();
        let mut entry = Self::new(command.label().clone())
            .checked(state.checked.unwrap_or(false))
            .disabled(!state.enabled)
            .on_run(move |window, cx| {
                Commands::dispatch_to(run_id.clone(), target.clone(), window, cx)
            });
        entry.glyph = command.glyph();
        let labels: Vec<_> = command
            .all_shortcut_keys()
            .iter()
            .map(|k| key_label(k))
            .collect();
        entry.shortcut = (!labels.is_empty()).then(|| labels.join(", ").into());
        entry
    }

    fn kit(&self) -> CommandItem {
        let (label, glyph, shortcut, checked, disabled) = (
            self.label.clone(),
            self.glyph.clone(),
            self.shortcut.clone(),
            self.checked,
            self.disabled,
        );
        CommandItem::new()
            .label(self.label.clone())
            .disabled(disabled)
            .keywords(self.keywords.iter().cloned())
            .child(move |_, _| {
                text::row()
                    .flex_1()
                    .gap(px(theme::metrics().s8))
                    .child(
                        div()
                            .flex_none()
                            .w(px(theme::metrics().icon_sm))
                            .text_color(palette().muted)
                            .children(
                                glyph
                                    .clone()
                                    .map(|path| icon_at(path, theme::metrics().icon_sm)),
                            ),
                    )
                    .child(text::body(label.clone()).flex_1().when(disabled, |this| {
                        this.opacity(theme::palette().alpha.disabled)
                    }))
                    .children(checked.then(|| icon(Glyph::Check, theme::metrics().icon_sm).muted()))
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
        self.open_at(theme::metrics().palette_top, window, cx)
    }

    /// Opens it with its top edge just under `anchor`, such as the title
    /// bar's [`CommandBox`](crate::CommandBox); it stays centred across.
    pub fn open_below(self, anchor: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let top = anchor.bottom() / px(1.) + theme::metrics().s4;
        self.open_at(top, window, cx)
    }

    fn open_at(self, top: f32, window: &mut Window, cx: &mut App) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        let focus = state.clone();
        let state_id = state.entity_id();
        let spec = Rc::new(self);
        crate::overlay::open_tracked(
            state_id,
            Rc::new(|_, _| {}),
            move |kit, _, _| {
                let chosen = spec.clone();
                let groups = spec.groups.iter().map(|(label, commands)| {
                    CommandGroup::new()
                        .label(label.clone())
                        .items(commands.iter().map(PaletteCommand::kit))
                });
                let p = palette();
                kit.w(px(theme::metrics().palette_width))
                    .margin_top(px(top))
                    .p_0()
                    .bg(p.surface)
                    .border_color(p.border)
                    .rounded(px(theme::metrics().panel_radius))
                    .text_color(p.text)
                    .text_size(px(theme::typography().body))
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
                                    .filter(|command| !command.disabled)
                                    .and_then(|command| command.run.clone());
                                crate::overlay::close_dialog(state_id, window, cx);
                                if let Some(run) = run {
                                    run(window, cx)
                                }
                            }),
                    )
            },
            window,
            cx,
        );
        focus.update(cx, |state, cx| state.focus(window, cx));
    }
}
