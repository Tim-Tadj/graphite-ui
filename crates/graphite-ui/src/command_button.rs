//! The flat button the ribbon and `Toolbar::command` draw a registered command
//! with. It stays a focusable tab stop; a mouse press hands focus back to the
//! element that had it, and the command is sent there.
use super::button::{Join, Variant, control, tooltip};
use super::commands::Commands;
use super::display::key_label;
use super::text::{self, TextExt};
use crate::icons::{Glyph, icon, icon_at};
use crate::swatch::{Paint, Swatch};
use crate::theme::{self, palette};
use gpui_kit::base::Selectable;
use gpui_kit::component::IconNamed;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, Styled, Window, div, px,
};
use std::rc::Rc;

type Press = Rc<dyn Fn(Option<FocusHandle>, &mut Window, &mut App)>;
pub(crate) type After = Rc<dyn Fn(&mut App)>;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ButtonSize {
    /// A 32px icon over the label.
    Large,
    /// An icon beside the label.
    Small,
    /// A square icon.
    Icon,
    /// A square icon as big as a title bar's quick-access button.
    Bar,
    /// The narrow chevron of a split button.
    Chevron,
    /// The arrow bar under a large split button, as wide as the button.
    LargeChevron,
}

#[derive(IntoElement)]
pub(crate) struct CommandButton {
    id: ElementId,
    size: ButtonSize,
    glyph: SharedString,
    pub(crate) label: SharedString,
    /// What a screen reader says when it is more than the label.
    spoken: Option<SharedString>,
    tooltip: SharedString,
    selected: bool,
    pub(crate) disabled: bool,
    caret: bool,
    tick: bool,
    bar: Option<Paint>,
    on_press: Option<Press>,
}

impl CommandButton {
    pub(crate) fn new(
        id: ElementId,
        size: ButtonSize,
        glyph: SharedString,
        label: SharedString,
    ) -> Self {
        Self {
            id,
            size,
            glyph,
            tooltip: label.clone(),
            spoken: None,
            label,
            selected: false,
            disabled: false,
            caret: false,
            tick: false,
            bar: None,
            on_press: None,
        }
    }

    /// The registered command `id`; an unknown id shows disabled, as in menus.
    /// `after` runs on every press, before the command is sent.
    pub(crate) fn command(
        element: ElementId,
        id: &str,
        size: ButtonSize,
        after: Option<After>,
        window: &Window,
        cx: &App,
    ) -> Self {
        let (Some(command), Some(state)) = (
            Commands::get(id, window, cx),
            Commands::state(id, None, window, cx),
        ) else {
            let label = SharedString::from(id.to_string());
            return Self::new(element, size, Glyph::More.path(), label).disabled(true);
        };
        let glyph = command.glyph().unwrap_or_else(|| Glyph::More.path());
        let mut button = Self::new(element, size, glyph, command.label().clone());
        if let Some(keys) = command.shortcut_keys() {
            button.tooltip = format!("{} ({})", command.label(), key_label(keys)).into();
        }
        button.selected = state.checked.unwrap_or(false);
        button.disabled = !state.enabled;
        let id = command.id().clone();
        button.on_press = Some(Rc::new(move |target, window, cx| {
            if let Some(after) = &after {
                after(cx);
            }
            Commands::dispatch_to(id.clone(), target, window, cx);
        }));
        button
    }

    /// A tick slot before a small button's icon, ticked while selected, so
    /// a list of them lines up.
    pub(crate) fn check(mut self) -> Self {
        self.tick = true;
        self
    }

    /// Opens a menu instead of running the command.
    pub(crate) fn menu(mut self) -> Self {
        self.caret = true;
        self.on_press = None;
        self
    }

    /// A bar of `swatch` under the icon of a small button, named in the
    /// tooltip and to a screen reader so that the colour is never the only cue.
    pub(crate) fn bar(mut self, swatch: &Swatch) -> Self {
        let name = swatch.label();
        self.bar = Some(swatch.paint());
        self.tooltip = format!("{} ({name})", self.tooltip).into();
        self.spoken = Some(format!("{}, {name}", self.label).into());
        self
    }

    pub(crate) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// An icon with a thin bar of the swatch's colour under it. An empty swatch is
/// an outlined bar and a mixed one a dashed bar.
fn bar_icon(glyph: SharedString, paint: Paint) -> impl IntoElement {
    let (p, m) = (palette(), theme::metrics());
    let bar = div()
        .flex_none()
        .w(px(m.icon_sm))
        .h(px(m.s4 * 0.75))
        .rounded(px(m.s2));
    let bar = match paint {
        Paint::Colour(colour) => bar.bg(colour),
        Paint::None => bar.border_1().border_color(p.border_strong),
        Paint::Mixed => bar.border_1().border_dashed().border_color(p.muted),
    };
    text::column()
        .items_center()
        .gap(px(m.s2 / 2.))
        .child(icon_at(glyph, m.icon_sm))
        .child(bar)
}

impl Selectable for CommandButton {
    fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
    fn is_selected(&self) -> bool {
        self.selected
    }
}

impl RenderOnce for CommandButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // What had focus before the press, kept across the frames between
        // mouse down and click.
        let key = ElementId::Name(format!("{}-target", self.id).into());
        let target = window.use_keyed_state(key, cx, |_, _| None::<FocusHandle>);
        let label = self.label.clone();
        let spoken = self.spoken.unwrap_or_else(|| label.clone());
        let (glyph, bar) = (self.glyph.clone(), self.bar);
        let button = control(
            self.id,
            Variant::Ghost,
            false,
            self.selected,
            self.disabled,
            Join::None,
        )
        .accessibility_label(spoken)
        .map(|this| match self.size {
            ButtonSize::Large => this
                .flex_col()
                .h_full()
                .min_w(px(theme::metrics().large_button_min))
                .px(px(theme::metrics().s4))
                .gap(px(theme::metrics().s2))
                .child(icon_at(self.glyph, theme::metrics().icon_lg))
                .child(text::body(label).text_size(px(theme::typography().small)))
                .when(self.caret, |this| {
                    this.child(icon(Glyph::ChevronDown, theme::metrics().icon_sm).muted())
                }),
            ButtonSize::Small => this
                .justify_start()
                .h(px(theme::metrics().control_sm))
                .px(px(theme::metrics().s4))
                .gap(px(theme::metrics().s6))
                .when(self.tick, |this| {
                    this.child(
                        div()
                            .flex_none()
                            .w(px(theme::metrics().icon_sm))
                            .h(px(theme::metrics().icon_sm))
                            .flex()
                            .items_center()
                            .justify_center()
                            .children(
                                self.selected
                                    .then(|| icon(Glyph::Check, theme::metrics().icon_sm).muted()),
                            ),
                    )
                })
                .child(match bar {
                    Some(bar) => bar_icon(glyph, bar).into_any_element(),
                    None => icon_at(glyph, theme::metrics().icon_sm).into_any_element(),
                })
                .child(text::body(label))
                .when(self.caret, |this| {
                    this.child(icon(Glyph::ChevronDown, theme::metrics().icon_sm).muted())
                }),
            ButtonSize::Icon => this.size(px(theme::metrics().control_sm)).child(match bar {
                Some(bar) => bar_icon(glyph, bar).into_any_element(),
                None => icon_at(glyph, theme::metrics().icon_sm).into_any_element(),
            }),
            ButtonSize::Bar => this
                .size(px(crate::title_bar::BAR_SQUARE))
                .child(icon_at(self.glyph, theme::metrics().icon)),
            ButtonSize::LargeChevron => this
                .h(px(theme::metrics().s16))
                .w_full()
                .child(icon_at(self.glyph, theme::metrics().icon_sm)),
            ButtonSize::Chevron => this
                .h(px(theme::metrics().control_sm))
                .w(px(theme::metrics().s16))
                .child(icon_at(self.glyph, theme::metrics().icon_sm)),
        })
        .when_some(self.on_press, |this, press| {
            let captured = target.clone();
            this.capture_any_mouse_down(move |_, window, cx| {
                let focused = window.focused(cx);
                captured.update(cx, |target, _| *target = focused);
            })
            .on_click(move |event: &ClickEvent, window, cx| {
                let target = match event {
                    ClickEvent::Mouse(_) => target.read(cx).clone(),
                    _ => None,
                };
                if let Some(target) = &target {
                    target.focus(window, cx);
                }
                press(target, window, cx)
            })
        });
        tooltip(button, Some(self.tooltip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Command;
    use gpui_kit::{Context, Render, TestAppContext};

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            gpui_kit::div()
        }
    }

    #[gpui_kit::test]
    fn a_button_follows_its_command(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let (_, window) = cx.add_window_view(|_, _| Empty);
        let _commands = window.update(|window, cx| {
            Commands::register_in(
                window,
                [
                    Command::new("plain", "Plain"),
                    Command::new("off", "Off").enabled_when(|_, _| false),
                    Command::new("on", "On").checked_when(|_, _| true),
                    Command::new("keyed", "Keyed").shortcut("ctrl-k"),
                ],
                cx,
            )
        });
        window.update(|window, cx| {
            for (id, label, selected, disabled, tooltip) in [
                ("plain", "Plain", false, false, "Plain"),
                ("off", "Off", false, true, "Off"),
                ("on", "On", true, false, "On"),
                ("keyed", "Keyed", false, false, "Keyed (Ctrl+K)"),
                ("missing", "missing", false, true, "missing"),
            ] {
                let button =
                    CommandButton::command("b".into(), id, ButtonSize::Small, None, window, cx);
                let found = (
                    &*button.label,
                    button.selected,
                    button.disabled,
                    &*button.tooltip,
                );
                assert_eq!(found, (label, selected, disabled, tooltip), "{id}");
            }
            let ticked =
                CommandButton::command("b".into(), "on", ButtonSize::Small, None, window, cx)
                    .check();
            assert!(
                ticked.tick && ticked.selected,
                "a check button ticks while on"
            );
        });
    }
}
