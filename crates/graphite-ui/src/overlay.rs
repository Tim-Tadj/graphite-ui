//! Modal dialogs, message boxes, wizards and sheets on the Kit overlay layers,
//! popovers on its popover, toasts and tool windows on Graphite root layers,
//! and the code editor field.
mod message;
mod tasks;
mod toast;
mod tool_window;

pub use message::{
    ButtonOrder, MessageBox, MessageResult, MessageView, Wizard, WizardView, alert, confirm,
    open_wizard, prompt,
};
pub use tasks::{
    TaskCentre, TaskId, TaskInfo, TaskList, TaskProgress, TaskSettings, TaskSpec, TaskState,
    TaskStatus, cancel_task, retry_task, task_centre, task_status, toast_job,
};
pub use toast::{
    Job, Toast, ToastLayer, ToastPlacement, ToastRecord, ToastSettings, dismiss_toast,
    notification_button, notify, open_notification_center, toast_layer,
};
pub use tool_window::{ToolWindow, ToolWindowLayer, close_tool_window, open_tool_window};

use super::button::IconButton;
use super::text;
use crate::icons::Glyph;
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::{Root, Selectable};
use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::Dialog as KitDialog;
pub use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::input::{Editor, EditorState, InputHighlighter};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::sheet::Sheet as KitSheet;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, FontWeight, IntoElement,
    ParentElement, SharedString, Styled, Window, div, px,
};
use std::cell::Cell;
use std::rc::Rc;

/// Mount the toast and tool-window layers in every window opened afterwards.
pub(crate) fn init(cx: &mut App) {
    Root::register_plugin(cx, ToolWindowLayer::new);
    Root::register_plugin(cx, ToastLayer::new);
    tasks::init(cx);
}

/// The Kit puts `gap_y_2` (half a rem) between a dialog's title and body.
const KIT_TITLE_GAP_REM: f32 = 0.5;
const FULL_HEIGHT: f32 = 10_000.;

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
    entrance: DialogEntrance,
    initial_focus: Option<FocusHandle>,
    on_enter: Option<Close>,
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
            entrance: DialogEntrance::FadeSlide,
            initial_focus: None,
            on_enter: None,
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
    /// Footer actions, right-aligned in order; [`ButtonOrder`] says where
    /// ready-made dialogs put the primary.
    pub fn action(mut self, element: impl IntoElement) -> Self {
        self.actions.push(element.into_any_element());
        self
    }
    /// How it enters and leaves; Kit shows the final state at once under
    /// reduced motion. Defaults to a fade with a short settle.
    pub fn entrance(mut self, entrance: DialogEntrance) -> Self {
        self.entrance = entrance;
        self
    }
    /// Focused once when the dialog opens, e.g. its first field; otherwise
    /// the dialog itself holds focus and Enter runs [`Self::on_enter`].
    pub fn initial_focus(mut self, focus: FocusHandle) -> Self {
        self.initial_focus = Some(focus);
        self
    }
    /// Enter anywhere in the dialog except a multi-line field, which keeps
    /// Enter for new lines. Without it, Enter does nothing.
    pub fn on_enter(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_enter = Some(Rc::new(f));
        self
    }

    fn into_kit(self, kit: KitDialog, close: Close, veto: Veto, window: &Window) -> KitDialog {
        let p = palette();
        let on_enter = self.on_enter;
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
                    .pl(px(theme::metrics().s16))
                    .pr(px(theme::metrics().s8))
                    .pt(px(theme::metrics().s12))
                    .pb(px(if self.tabs.is_some() {
                        theme::metrics().s2
                    } else {
                        theme::metrics().s12
                    }))
                    .child(
                        text::column()
                            .flex_1()
                            .gap(px(theme::metrics().s2))
                            .child(text::title(self.title))
                            .children(self.subtitle.map(text::small)),
                    )
                    .when(self.closable, |this| {
                        this.child(
                            IconButton::new("dialog-close", Glyph::Close, Text::Close.get())
                                .on_click(move |_, window, cx| {
                                    if header_veto(window, cx) {
                                        window.close_dialog(cx);
                                        header_close(window, cx)
                                    }
                                }),
                        )
                    }),
            )
            .children(self.tabs.map(|tabs| {
                div()
                    .flex()
                    .h(px(theme::metrics().panel_header))
                    .px(px(theme::metrics().s8))
                    .child(tabs)
            }));
        let body = if self.fill {
            div()
                .relative()
                .flex_1()
                .min_h(px(theme::metrics().fill_min_height))
                .child(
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
                .p(px(theme::metrics().s16))
                .gap(px(theme::metrics().s12))
                .children(self.body)
        };
        let has_footer = !(self.leading.is_empty() && self.actions.is_empty());
        let footer = text::row()
            .px(px(theme::metrics().s16))
            .py(px(theme::metrics().s12))
            .gap(px(theme::metrics().s16))
            .border_t_1()
            .border_color(p.border)
            .child(
                text::row()
                    .flex_1()
                    .gap(px(theme::metrics().s8))
                    .children(self.leading),
            )
            .child(
                text::row()
                    .flex_none()
                    .gap(px(theme::metrics().s8))
                    .children(self.actions),
            );
        kit.w(px(self.size.width()))
            .when_some(self.size.height(), |kit, height| kit.h(px(height)))
            .p_0()
            .gap_0()
            .bg(p.surface)
            .border_color(p.border)
            .rounded(px(theme::metrics().panel_radius))
            .text_color(p.text)
            .text_size(px(theme::typography().body))
            .close_button(false)
            .entrance(self.entrance)
            .on_ok(move |_, window, cx| {
                if let Some(f) = &on_enter {
                    f(window, cx);
                }
                false
            })
            .on_cancel(move |_, window, cx| veto(window, cx))
            .on_close(move |_, window, cx| close(window, cx))
            .title(header)
            .child(body)
            .when(has_footer, |kit| kit.footer(footer))
    }
}

impl FluentBuilder for Dialog {}
impl FluentBuilder for Sheet {}

impl ParentElement for Dialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

/// Show `view` in a modal; `on_close` runs when the Kit dismisses it (Escape,
/// backdrop) and when its header close button is pressed, each only after
/// `DialogView::should_close` agreed. Kit traps focus inside it, gives Escape
/// to the newest of stacked dialogs and returns focus to the opener.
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
    let focused = Rc::new(Cell::new(false));
    window.open_dialog(cx, move |kit, window, cx| {
        let mut spec = view.update(cx, |view, cx| view.dialog(window, cx));
        if let Some(focus) = spec.initial_focus.take()
            && !focused.replace(true)
        {
            window.defer(cx, move |window, cx| focus.focus(window, cx));
        }
        spec.into_kit(kit, close.clone(), veto.clone(), window)
    });
}

/// A floating surface under `trigger`, which stays selected while it is open.
/// Give it a width and add content with `child` or Kit's `content`.
pub fn popover(
    id: impl Into<ElementId>,
    trigger: impl Selectable + IntoElement + 'static,
) -> Popover {
    Popover::new(id)
        .trigger(trigger)
        .p(px(theme::metrics().s12))
        .gap(px(theme::metrics().s8))
        .rounded(px(theme::metrics().panel_radius))
        .text_size(px(theme::typography().body))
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
            width: theme::metrics().sheet_width,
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
            .text_size(px(theme::typography().body))
            .title(
                text::column()
                    .gap(px(theme::metrics().s2))
                    .font_weight(FontWeight::NORMAL)
                    .child(text::title(self.title))
                    .children(self.subtitle.map(text::small)),
            )
            .child(text::divider())
            .child(
                text::column()
                    .flex_none()
                    .p(px(theme::metrics().s16))
                    .gap(px(theme::metrics().s12))
                    .children(self.body),
            )
            .when(has_actions, |kit| {
                kit.footer(
                    text::row()
                        .flex_1()
                        .justify_end()
                        .gap(px(theme::metrics().s8))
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
        .aria_label(Text::CodeEditor.get())
        .size_full()
        .bg(p.sunken)
        .border_color(p.border)
        .rounded(px(theme::metrics().radius))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Tone;
    use gpui_kit::{FocusHandle, InteractiveElement, Render, TestAppContext, VisualTestContext};
    use std::cell::RefCell;
    use std::time::Duration;

    struct Opener(FocusHandle);

    impl Render for Opener {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().track_focus(&self.0)
        }
    }

    /// Enter takes a box's default way out, Escape cancels, and either way
    /// focus goes back to what opened it.
    #[gpui_kit::test]
    fn keys_close_a_message_box_and_return_focus(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let opener = cx.update(|cx| cx.focus_handle());
        let focus = opener.clone();
        let window = cx.add_window(move |window, cx| {
            let view = cx.new(|_| Opener(focus));
            Root::new(view, window, cx)
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let cases = [
            (Tone::Neutral, "enter", true),
            (Tone::Neutral, "escape", false),
            (Tone::Danger, "enter", false),
        ];
        for (tone, key, confirmed) in cases {
            let seen = Rc::new(RefCell::new(Vec::new()));
            let log = seen.clone();
            cx.update(|window, cx| {
                opener.focus(window, cx);
                message::confirm("Title", "Message")
                    .tone(tone)
                    .on_result(move |result, _, _| log.borrow_mut().push(result.confirmed))
                    .open(window, cx);
            });
            cx.run_until_parked();
            cx.simulate_keystrokes(key);
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            assert_eq!(*seen.borrow(), [confirmed], "{key} on {tone:?}");
            cx.update(|window, cx| {
                assert!(!window.has_active_dialog(cx), "{key} on {tone:?} closes");
                assert!(opener.is_focused(window), "{key} on {tone:?} refocuses");
            });
        }
    }

    /// What the box reports is what the field held and which button ended it.
    #[gpui_kit::test]
    fn a_message_box_reports_its_text_and_how_it_ended(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| Opener(cx.focus_handle()));
            Root::new(view, window, cx)
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let result = |confirmed, text: &str| MessageResult {
            confirmed,
            text: text.to_string().into(),
            dont_ask: false,
        };
        let cases = [
            (message::alert("T", "M"), "", "enter", result(true, "")),
            (message::prompt("T", "M"), "ab", "enter", result(true, "ab")),
            (
                message::prompt("T", "M").initial("a"),
                "",
                "escape",
                result(false, "a"),
            ),
            (
                message::confirm("T", "M").require_text("ok"),
                "ok",
                "enter",
                result(true, "ok"),
            ),
            (
                message::confirm("T", "M").require_text("ok"),
                "no",
                "escape",
                result(false, "no"),
            ),
        ];
        for (at, (spec, typed, key, expected)) in cases.into_iter().enumerate() {
            let seen = Rc::new(RefCell::new(Vec::new()));
            let log = seen.clone();
            cx.update(|window, cx| {
                spec.on_result(move |result, _, _| log.borrow_mut().push(result.clone()))
                    .open(window, cx);
            });
            cx.run_until_parked();
            cx.simulate_input(typed);
            cx.simulate_keystrokes(key);
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            assert_eq!(*seen.borrow(), [expected], "case {at}");
        }
    }

    struct Probe {
        allow: bool,
    }

    impl DialogView for Probe {
        fn dialog(&mut self, _: &mut Window, _: &mut Context<Self>) -> Dialog {
            Dialog::new("Probe").child(text::paragraph("Body"))
        }

        fn should_close(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
            self.allow
        }
    }

    /// The header X dismisses through the Kit: allowed closes once, vetoed stays.
    #[gpui_kit::test]
    fn the_header_close_dismisses_unless_vetoed(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|cx| Opener(cx.focus_handle()));
            Root::new(view, window, cx)
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let cases = [(false, true, 0), (true, false, 1)];
        for (allow, open, closes) in cases {
            let seen = Rc::new(Cell::new(0));
            let log = seen.clone();
            cx.update(|window, cx| {
                open_dialog(
                    cx.new(|_| Probe { allow }),
                    move |_, _| log.set(log.get() + 1),
                    window,
                    cx,
                );
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
            let at = cx.update(|window, _| {
                let id: gpui_kit::ElementId = "dialog-close".into();
                let mut found = gpui_base::test_support::find_all(window, &[], &id);
                found.retain(gpui_base::test_support::ElementSnapshot::visible);
                found.dedup_by_key(|e| format!("{:?}", e.bounds()));
                assert_eq!(found.len(), 1, "the header close");
                found[0].bounds().center()
            });
            cx.simulate_click(at, gpui_kit::Modifiers::default());
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.update(|window, cx| {
                assert_eq!(window.has_active_dialog(cx), open, "allow {allow}");
            });
            assert_eq!(seen.get(), closes, "allow {allow}");
            if open {
                cx.update(|window, cx| window.close_dialog(cx));
                cx.executor().advance_clock(Duration::from_secs(1));
                cx.run_until_parked();
            }
        }
    }
}
