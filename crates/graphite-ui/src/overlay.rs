//! Modal dialogs, confirmations and sheets on the Kit overlay layers, popovers
//! on its popover, toasts on its notification layer and the code editor field.
use super::button::{Button, IconButton};
use super::status::{tone_glyph, tone_icon};
use super::text;
use crate::icons::{Glyph, icon};
use crate::theme::{self, Tone, palette};
use gpui_kit::base::Selectable;
use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::Dialog as KitDialog;
use gpui_kit::component::input::{Editor, EditorState, InputHighlighter};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::sheet::Sheet as KitSheet;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FontWeight, IntoElement,
    ParentElement, SharedString, Styled, Window, div, px,
};
use std::rc::Rc;

/// The Kit puts `gap_y_2` (half a rem) between a dialog's title and body.
const KIT_TITLE_GAP_REM: f32 = 0.5;
const FILL_MIN_HEIGHT: f32 = 240.;
const FULL_HEIGHT: f32 = 10_000.;
const SHEET_WIDTH: f32 = 380.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DialogSize {
    /// Confirmations and short notes; the height follows the content.
    Sm,
    /// Single forms; the height follows the content.
    Md,
    /// Fixed-height workspaces such as a list beside a form.
    Lg,
    /// As tall as the window allows.
    Full,
}

impl DialogSize {
    fn width(self) -> f32 {
        match self {
            Self::Sm => 440.,
            Self::Md => 600.,
            Self::Lg => 880.,
            Self::Full => 1100.,
        }
    }
    fn height(self) -> Option<f32> {
        match self {
            Self::Sm | Self::Md => None,
            Self::Lg => Some(640.),
            Self::Full => Some(FULL_HEIGHT),
        }
    }
}

/// A view shown in a modal dialog; `dialog` runs on every frame it is open.
pub trait DialogView: 'static + Sized {
    fn dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Dialog;
    /// Every dismissal (Escape, backdrop, header close) asks first; return
    /// false to keep the dialog open, e.g. while asking about unsaved changes.
    fn should_close(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        true
    }
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;
type Veto = Rc<dyn Fn(&mut Window, &mut App) -> bool>;

/// A titled modal: header with optional tabs, a scrolling body and a footer
/// with leading status and trailing actions.
pub struct Dialog {
    title: SharedString,
    subtitle: Option<SharedString>,
    size: DialogSize,
    tabs: Option<AnyElement>,
    fill: bool,
    closable: bool,
    body: Vec<AnyElement>,
    leading: Vec<AnyElement>,
    actions: Vec<AnyElement>,
}

impl Dialog {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            size: DialogSize::Md,
            tabs: None,
            fill: false,
            closable: true,
            body: Vec::new(),
            leading: Vec::new(),
            actions: Vec::new(),
        }
    }
    pub fn subtitle(mut self, text: impl Into<SharedString>) -> Self {
        self.subtitle = Some(text.into());
        self
    }
    pub fn size(mut self, size: DialogSize) -> Self {
        self.size = size;
        self
    }
    /// Underline tabs under the title, for dialogs with sub-views.
    pub fn tabs(mut self, tabs: impl IntoElement) -> Self {
        self.tabs = Some(tabs.into_any_element());
        self
    }
    /// The body fills the fixed height unpadded and its children manage their
    /// own scrolling, e.g. a list beside a form. Only for `Lg` and `Full`.
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }
    /// Without the header close button, for a dialog whose footer always
    /// offers a way out; Escape and the backdrop still dismiss it.
    pub fn closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }
    /// Status or secondary controls at the start of the footer.
    pub fn footer(mut self, element: impl IntoElement) -> Self {
        self.leading.push(element.into_any_element());
        self
    }
    /// Footer actions, right-aligned in order; put the primary last.
    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
        self
    }

    fn into_kit(self, kit: KitDialog, close: Close, veto: Veto, window: &Window) -> KitDialog {
        let p = palette();
        let (header_close, header_veto) = (close.clone(), veto.clone());
        let header = text::column()
            .w_full()
            .font_weight(FontWeight::NORMAL)
            .border_b_1()
            .border_color(p.border)
            .mb(-window.rem_size() * KIT_TITLE_GAP_REM)
            .child(
                text::row()
                    .items_start()
                    .pl(px(theme::S16))
                    .pr(px(theme::S8))
                    .pt(px(theme::S12))
                    .pb(px(if self.tabs.is_some() {
                        theme::S2
                    } else {
                        theme::S12
                    }))
                    .child(
                        text::column()
                            .flex_1()
                            .gap(px(theme::S2))
                            .child(text::title(self.title))
                            .children(self.subtitle.map(text::small)),
                    )
                    .when(self.closable, |this| {
                        this.child(
                            IconButton::new("dialog-close", Glyph::Close, "Close").on_click(
                                move |_, window, cx| {
                                    if header_veto(window, cx) {
                                        header_close(window, cx)
                                    }
                                },
                            ),
                        )
                    }),
            )
            .children(self.tabs.map(|tabs| {
                div()
                    .flex()
                    .h(px(theme::PANEL_HEADER))
                    .px(px(theme::S8))
                    .child(tabs)
            }));
        let body = if self.fill {
            div().relative().flex_1().min_h(px(FILL_MIN_HEIGHT)).child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .bg(p.background)
                    .children(self.body),
            )
        } else {
            text::column()
                .flex_1()
                .p(px(theme::S16))
                .gap(px(theme::S12))
                .children(self.body)
        };
        let has_footer = !(self.leading.is_empty() && self.actions.is_empty());
        let footer = text::row()
            .px(px(theme::S16))
            .py(px(theme::S12))
            .gap(px(theme::S16))
            .border_t_1()
            .border_color(p.border)
            .child(
                text::row()
                    .flex_1()
                    .gap(px(theme::S8))
                    .children(self.leading),
            )
            .child(
                text::row()
                    .flex_none()
                    .gap(px(theme::S8))
                    .children(self.actions),
            );
        kit.w(px(self.size.width()))
            .when_some(self.size.height(), |kit, height| kit.h(px(height)))
            .p_0()
            .gap_0()
            .bg(p.surface)
            .border_color(p.border)
            .rounded(px(theme::PANEL_RADIUS))
            .text_color(p.text)
            .text_size(px(theme::BODY))
            .close_button(false)
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, window, cx| veto(window, cx))
            .on_close(move |_, window, cx| close(window, cx))
            .title(header)
            .child(body)
            .when(has_footer, |kit| kit.footer(footer))
    }
}

impl ParentElement for Dialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

/// Show `view` in a modal; `on_close` runs when the Kit dismisses it (Escape,
/// backdrop) and when its header close button is pressed, each only after
/// `DialogView::should_close` agreed.
pub fn open_dialog<V: DialogView>(
    view: Entity<V>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let close: Close = Rc::new(on_close);
    let veto: Veto = {
        let view = view.clone();
        Rc::new(move |window, cx| view.update(cx, |view, cx| view.should_close(window, cx)))
    };
    window.open_dialog(cx, move |kit, window, cx| {
        let spec = view.update(cx, |view, cx| view.dialog(window, cx));
        spec.into_kit(kit, close.clone(), veto.clone(), window)
    });
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// A small modal that asks before an action runs: a tone icon beside the
/// message, then Cancel and the confirming button.
pub struct Confirm {
    title: SharedString,
    message: SharedString,
    tone: Tone,
    confirm: SharedString,
    cancel: SharedString,
    on_confirm: Option<Run>,
}

impl Confirm {
    pub fn new(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            tone: Tone::Neutral,
            confirm: "Confirm".into(),
            cancel: "Cancel".into(),
            on_confirm: None,
        }
    }
    /// `Tone::Danger` makes the confirming button a danger button.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
    pub fn confirm_label(mut self, label: impl Into<SharedString>) -> Self {
        self.confirm = label.into();
        self
    }
    pub fn cancel_label(mut self, label: impl Into<SharedString>) -> Self {
        self.cancel = label.into();
        self
    }
    /// Runs after the dialog has closed.
    pub fn on_confirm(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(Rc::new(f));
        self
    }
    pub fn open(self, window: &mut Window, cx: &mut App) {
        open_dialog(cx.new(|_| self), |_, _| {}, window, cx);
    }
}

impl DialogView for Confirm {
    fn dialog(&mut self, _: &mut Window, _: &mut Context<Self>) -> Dialog {
        let on_confirm = self.on_confirm.clone();
        let confirm =
            Button::new("confirm-ok", self.confirm.clone()).on_click(move |_, window, cx| {
                window.close_dialog(cx);
                if let Some(run) = &on_confirm {
                    run(window, cx);
                }
            });
        Dialog::new(self.title.clone())
            .size(DialogSize::Sm)
            .closable(false)
            .child(
                text::row()
                    .items_start()
                    .gap(px(theme::S8))
                    .when(self.tone != Tone::Neutral, |this| {
                        this.child(div().flex_none().pt(px(1.)).child(tone_icon(self.tone)))
                    })
                    .child(text::paragraph(self.message.clone()).flex_1()),
            )
            .action(
                Button::new("confirm-cancel", self.cancel.clone())
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .action(if self.tone == Tone::Danger {
                confirm.danger()
            } else {
                confirm.primary()
            })
    }
}

/// A floating surface under `trigger`, which stays selected while it is open.
/// Give it a width and add content with `child` or Kit's `content`.
pub fn popover(
    id: impl Into<ElementId>,
    trigger: impl Selectable + IntoElement + 'static,
) -> Popover {
    Popover::new(id)
        .trigger(trigger)
        .p(px(theme::S12))
        .gap(px(theme::S8))
        .rounded(px(theme::PANEL_RADIUS))
        .text_size(px(theme::BODY))
}

/// A drawer on the trailing edge of the window: a title, a scrolling body and
/// footer actions. Escape, the backdrop and its close button dismiss it.
pub struct Sheet {
    title: SharedString,
    subtitle: Option<SharedString>,
    width: f32,
    body: Vec<AnyElement>,
    actions: Vec<AnyElement>,
}

impl Sheet {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            width: SHEET_WIDTH,
            body: Vec::new(),
            actions: Vec::new(),
        }
    }
    pub fn subtitle(mut self, text: impl Into<SharedString>) -> Self {
        self.subtitle = Some(text.into());
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    /// Footer actions, right-aligned in order; put the primary last.
    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
        self
    }

    fn into_kit(self, kit: KitSheet) -> KitSheet {
        let p = palette();
        let has_actions = !self.actions.is_empty();
        kit.size(px(self.width))
            .px(px(0.))
            .bg(p.surface)
            .border_color(p.border)
            .text_color(p.text)
            .text_size(px(theme::BODY))
            .title(
                text::column()
                    .gap(px(theme::S2))
                    .font_weight(FontWeight::NORMAL)
                    .child(text::title(self.title))
                    .children(self.subtitle.map(text::small)),
            )
            .child(text::divider())
            .child(
                text::column()
                    .flex_none()
                    .p(px(theme::S16))
                    .gap(px(theme::S12))
                    .children(self.body),
            )
            .when(has_actions, |kit| {
                kit.footer(
                    text::row()
                        .flex_1()
                        .justify_end()
                        .gap(px(theme::S8))
                        .children(self.actions),
                )
            })
    }
}

impl ParentElement for Sheet {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

/// Show the sheet `build` describes; it runs on every frame the sheet is open.
pub fn open_sheet(
    build: impl Fn(&mut Window, &mut App) -> Sheet + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_sheet(cx, move |kit, window, cx| build(window, cx).into_kit(kit));
}

pub fn close_sheet(window: &mut Window, cx: &mut App) {
    window.close_sheet(cx);
}

/// A transient toast in the window corner.
pub fn notify(tone: Tone, message: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let glyph = icon(tone_glyph(tone), theme::ICON).text_color(match tone {
        Tone::Neutral => palette().muted,
        tone => palette().tone(tone).solid,
    });
    window.push_notification(
        Notification::new()
            .message(message)
            .icon(glyph)
            .text_color(palette().text),
        cx,
    );
}

struct ToastSlot;
type ToastAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// The one application notice toast: a newer one replaces it. Transient
/// toasts hide after a few seconds (paused while hovered); persistent ones stay
/// until dismissed or their action runs.
pub struct Toast {
    tone: Tone,
    title: SharedString,
    message: SharedString,
    persistent: bool,
    action: Option<(SharedString, ToastAction)>,
    on_close: Option<ToastAction>,
}

impl Toast {
    pub fn new(
        tone: Tone,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
    ) -> Self {
        Self {
            tone,
            title: title.into(),
            message: message.into(),
            persistent: false,
            action: None,
            on_close: None,
        }
    }
    pub fn persistent(mut self, persistent: bool) -> Self {
        self.persistent = persistent;
        self
    }
    /// A button under the message; pressing it dismisses the toast first.
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        f: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some((label.into(), Rc::new(f)));
        self
    }
    /// Runs however the toast closes: timeout, dismiss, action or replacement.
    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }

    pub fn show(self, window: &mut Window, cx: &mut App) {
        let glyph = icon(tone_glyph(self.tone), theme::ICON).text_color(match self.tone {
            Tone::Neutral => palette().muted,
            tone => palette().tone(tone).solid,
        });
        let action = self.action;
        let on_close = self.on_close;
        window.push_notification(
            Notification::new()
                .id::<ToastSlot>()
                .icon(glyph)
                .title(self.title)
                .message(self.message)
                .text_color(palette().text)
                .autohide(!self.persistent)
                .when_some(action, |note, (label, run)| {
                    note.content(move |_, _, cx| {
                        let run = run.clone();
                        div()
                            .pt(px(theme::S8))
                            .child(Button::new("toast-action", label.clone()).small().on_click(
                                cx.listener(move |note, _, window, cx| {
                                    note.dismiss(window, cx);
                                    run(window, cx);
                                }),
                            ))
                            .into_any_element()
                    })
                })
                .when_some(on_close, |note, f| {
                    note.on_close(move |window, cx| f(window, cx))
                }),
            cx,
        );
    }
}

pub fn dismiss_toast(window: &mut Window, cx: &mut App) {
    window.remove_notification::<ToastSlot>(cx);
}

/// State for [`code_editor`]. `highlighter` builds the syntax highlighter, or
/// returns `None` for plain text.
pub fn code_editor_state(
    text: impl Into<SharedString>,
    highlighter: impl Fn() -> Option<Box<dyn InputHighlighter>> + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let text = text.into();
    cx.new(|cx| {
        let mut state = EditorState::new(window, cx)
            .soft_wrap(false)
            .default_value(text);
        state.set_highlighter_factory(Rc::new(move |_: &str| highlighter()), cx);
        state
    })
}

/// A monospaced, line-numbered code editor on a sunken surface; it fills
/// its container, so give the parent a height.
pub fn code_editor(state: &Entity<EditorState>) -> Editor {
    let p = palette();
    Editor::new(state)
        .size_full()
        .bg(p.sunken)
        .border_color(p.border)
        .rounded(px(theme::RADIUS))
}
