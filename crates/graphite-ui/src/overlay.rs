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
    AnyElement, App, AppContext, ClickEvent, Context, ElementId, Entity, EntityId, FocusHandle,
    FontWeight, Global, IntoElement, ParentElement, SharedString, Styled, Window, WindowId, div,
    px,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

/// Mount the toast and tool-window layers in every window opened afterwards.
pub(crate) fn init(cx: &mut App) {
    Root::register_plugin(cx, ToolWindowLayer::new);
    Root::register_plugin(cx, ToastLayer::new);
    cx.on_window_closed(|cx, id| {
        cx.default_global::<DialogStack>().0.remove(&id);
    })
    .detach();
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

    fn into_kit(self, kit: KitDialog, dismiss: Close, window: &Window) -> KitDialog {
        let p = palette();
        let on_enter = self.on_enter;
        let header_dismiss = dismiss.clone();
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
                                .on_click(move |_, window, cx| header_dismiss(window, cx)),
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
            .on_cancel(move |_, window, cx| {
                dismiss(window, cx);
                false
            })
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

struct OpenDialog {
    view: EntityId,
    /// Closed from code while another covers it; it goes with that one.
    ended: Rc<Cell<bool>>,
}

/// The dialogs of each window, the newest last. Kit can close only its newest.
#[derive(Default)]
struct DialogStack(HashMap<WindowId, Vec<OpenDialog>>);

impl Global for DialogStack {}

/// Closes the dialog showing `view` in this window, whichever is on top, without asking
/// `should_close` or calling `on_close`: the caller knows. One that others cover is unseen from
/// now on and goes with them. Does nothing when `view` is not showing.
pub fn close_dialog(view: EntityId, window: &mut Window, cx: &mut App) {
    end_dialog(view, window, cx);
}

/// Whether `view` is showing in this window and not ended under another.
fn is_showing(view: EntityId, window: &mut Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    cx.default_global::<DialogStack>()
        .0
        .get(&id)
        .is_some_and(|open| {
            open.iter()
                .any(|dialog| dialog.view == view && !dialog.ended.get())
        })
}

#[expect(
    clippy::disallowed_methods,
    reason = "the one Kit close, of the dialog known to be its newest"
)]
fn end_dialog(view: EntityId, window: &mut Window, cx: &mut App) -> bool {
    let id = window.window_handle().window_id();
    let Some(open) = cx.default_global::<DialogStack>().0.get_mut(&id) else {
        return false;
    };
    let is_open = |dialog: &OpenDialog| dialog.view == view && !dialog.ended.get();
    let Some(at) = open.iter().rposition(is_open) else {
        return false;
    };
    if at + 1 < open.len() {
        open[at].ended.set(true);
        window.refresh();
        return true;
    }
    let kept = open[..at].iter().rposition(|dialog| !dialog.ended.get());
    let kept = kept.map_or(0, |last| last + 1);
    open.truncate(kept);
    for _ in kept..=at {
        window.close_dialog(cx);
    }
    true
}

/// Opens a Kit dialog that [`close_dialog`] knows as `view`.
#[expect(
    clippy::disallowed_methods,
    reason = "the one Kit opener behind open_dialog"
)]
pub(crate) fn open_tracked(
    view: EntityId,
    build: impl Fn(KitDialog, &mut Window, &mut App) -> KitDialog + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let ended = Rc::new(Cell::new(false));
    let dialogs = &mut cx.default_global::<DialogStack>().0;
    let id = window.window_handle().window_id();
    dialogs.entry(id).or_default().push(OpenDialog {
        view,
        ended: ended.clone(),
    });
    // Kit must never close a dialog itself: every handler says no and closes by identity.
    let close = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
        close_dialog(view, window, cx);
        false
    };
    window.open_dialog(cx, move |kit, window, cx| {
        if ended.get() {
            return kit.w(px(0.)).min_h_0().p_0().border_0().close_button(false);
        }
        build(kit.on_ok(close).on_cancel(close), window, cx)
    });
}

/// Show `view` in a modal. `on_close` runs once it is gone when the person dismissed it, by
/// Escape, the backdrop or its header close button, after `DialogView::should_close` agreed;
/// [`close_dialog`] calls nobody. Kit traps focus inside it, gives Escape to the newest of
/// stacked dialogs and returns focus to the opener.
pub fn open_dialog<V: DialogView>(
    view: Entity<V>,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let id = view.entity_id();
    let asked = view.clone();
    let dismiss: Close = Rc::new(move |window, cx| {
        let agreed = is_showing(id, window, cx)
            && asked.update(cx, |view, cx| view.should_close(window, cx));
        if agreed {
            end_dialog(id, window, cx);
            on_close(window, cx);
        }
    });
    let focused = Rc::new(Cell::new(false));
    let build = move |kit, window: &mut Window, cx: &mut App| {
        let mut spec = view.update(cx, |view, cx| view.dialog(window, cx));
        if let Some(focus) = spec.initial_focus.take()
            && !focused.replace(true)
        {
            window.defer(cx, move |window, cx| focus.focus(window, cx));
        }
        spec.into_kit(kit, dismiss.clone(), window)
    };
    open_tracked(id, build, window, cx);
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
    use gpui_kit::{
        FocusHandle, Focusable, InteractiveElement, Render, TestAppContext, TestSupportExt,
        VisualTestContext,
    };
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
            let view = cx.update(|_, cx| cx.new(|_| Probe { allow }));
            let view_id = view.entity_id();
            cx.update(|window, cx| {
                open_dialog(view.clone(), move |_, _| log.set(log.get() + 1), window, cx);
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
                cx.update(|window, cx| close_dialog(view_id, window, cx));
                cx.executor().advance_clock(Duration::from_secs(1));
                cx.run_until_parked();
            }
        }
    }

    struct StackProbe {
        name: &'static str,
        allow: bool,
        editor: Option<Entity<gpui_kit::component::input::InputState>>,
    }

    impl DialogView for StackProbe {
        fn dialog(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Dialog {
            let me = cx.entity_id();
            let name = self.name;
            let mut dialog = Dialog::new(name)
                .child(div().id(name).test_support().child(text::paragraph(name)))
                .action(
                    crate::button::Button::new("probe-close", "Close")
                        .on_click(move |_, window, cx| close_dialog(me, window, cx)),
                );
            if let Some(editor) = &self.editor {
                dialog = dialog.initial_focus(editor.read(cx).focus_handle(cx));
                dialog
                    .body
                    .push(crate::field::text_field(editor).into_any_element());
            }
            dialog
        }

        fn should_close(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
            self.allow
        }
    }

    fn built(cx: &mut VisualTestContext, id: &'static str) -> usize {
        cx.update(|window, _| {
            let id: gpui_kit::ElementId = id.into();
            gpui_base::test_support::find_all(window, &[], &id).len()
        })
    }

    fn click_shown(cx: &mut VisualTestContext, id: &'static str) {
        let at = cx.update(|window, _| {
            let id: gpui_kit::ElementId = id.into();
            let found: Vec<_> = gpui_base::test_support::find_all(window, &[], &id)
                .into_iter()
                .filter(|e| e.visible())
                .map(|e| e.bounds().center())
                .collect();
            assert!(!found.is_empty(), "one shown {id}");
            *found.last().unwrap()
        });
        cx.simulate_click(at, gpui_kit::Modifiers::default());
        settle(cx);
    }

    fn settle(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }

    fn stack_window(cx: &mut TestAppContext) -> (VisualTestContext, FocusHandle) {
        cx.update(crate::init);
        let opener = cx.update(|cx| cx.focus_handle());
        let focus = opener.clone();
        let window = cx.add_window(move |window, cx| {
            let view = cx.new(|_| Opener(focus));
            Root::new(view, window, cx)
        });
        (VisualTestContext::from_window(window.into(), cx), opener)
    }

    fn open_stack(
        cx: &mut VisualTestContext,
        name: &'static str,
        allow: bool,
        editor: Option<Entity<gpui_kit::component::input::InputState>>,
    ) -> (gpui_kit::EntityId, Rc<Cell<usize>>) {
        let closed = Rc::new(Cell::new(0));
        let log = closed.clone();
        let view = cx.update(|window, cx| {
            let view = cx.new(|_| StackProbe {
                name,
                allow,
                editor,
            });
            let id = view.entity_id();
            open_dialog(view, move |_, _| log.set(log.get() + 1), window, cx);
            id
        });
        settle(cx);
        (view, closed)
    }

    /// A dialog closed by identity under another is unseen and unanswered
    /// while covered, then closes itself the moment it surfaces.
    #[gpui_kit::test]
    fn a_dialog_closed_under_another_closes_when_it_surfaces(cx: &mut TestAppContext) {
        let (mut cx, opener) = stack_window(cx);
        cx.update(|window, cx| opener.focus(window, cx));
        let (a, a_closed) = open_stack(&mut cx, "probe-a", true, None);
        let editor = cx.update(|window, cx| {
            cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx).placeholder("B"))
        });
        let (_b, b_closed) = open_stack(&mut cx, "probe-b", true, Some(editor.clone()));
        cx.update(|window, cx| {
            assert!(window.has_active_dialog(cx), "B open");
        });
        assert_eq!(
            (built(&mut cx, "probe-a"), built(&mut cx, "probe-b")),
            (1, 1)
        );

        cx.update(|window, cx| close_dialog(a, window, cx));
        settle(&mut cx);
        assert_eq!(built(&mut cx, "probe-a"), 0, "A unseen under B");
        assert_eq!(built(&mut cx, "probe-b"), 1, "B untouched");
        assert_eq!(a_closed.get(), 0, "A not answered while covered");

        cx.simulate_input("hi");
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| editor.read(cx).value().to_string()),
            "hi",
            "B has the typed text"
        );
        assert_eq!(b_closed.get(), 0);
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!(b_closed.get(), 1, "B answered by Escape");
        assert_eq!(a_closed.get(), 0, "closed from code, A tells nobody");
        assert_eq!(built(&mut cx, "probe-a"), 0);
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx), "nothing left");
            assert!(opener.is_focused(window), "focus back in the window");
        });
    }

    /// The header close of the top dialog asks `should_close`; a veto keeps
    /// both dialogs, the covered one still ended under it.
    #[gpui_kit::test]
    fn a_vetoed_header_close_keeps_the_ended_dialog_ended(cx: &mut TestAppContext) {
        let (mut cx, _opener) = stack_window(cx);
        let (a, a_closed) = open_stack(&mut cx, "probe-a", true, None);
        let (_b, b_closed) = open_stack(&mut cx, "probe-b", false, None);
        cx.update(|window, cx| close_dialog(a, window, cx));
        settle(&mut cx);

        click_shown(&mut cx, "dialog-close");
        assert_eq!((b_closed.get(), a_closed.get()), (0, 0), "veto keeps B");
        cx.update(|window, cx| {
            assert!(window.has_active_dialog(cx), "B still open");
        });
        assert_eq!(built(&mut cx, "probe-a"), 0, "A still unseen");

        cx.update(|window, cx| close_dialog(_b, window, cx));
        settle(&mut cx);
        assert_eq!(
            (b_closed.get(), a_closed.get()),
            (0, 0),
            "closed from code, both tell nobody"
        );
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx), "nothing left");
        });
    }

    /// B closes by its own button, A then by identity, and a new dialog C
    /// opens and closes as usual: nothing is left at any point.
    #[gpui_kit::test]
    fn own_button_then_identity_leaves_nothing(cx: &mut TestAppContext) {
        let (mut cx, _opener) = stack_window(cx);
        let (a, a_closed) = open_stack(&mut cx, "probe-a", true, None);
        let (_b, b_closed) = open_stack(&mut cx, "probe-b", true, None);

        click_shown(&mut cx, "probe-close");
        assert_eq!(b_closed.get(), 0, "its own button tells nobody");
        assert_eq!(built(&mut cx, "probe-a"), 1, "A shown again");

        cx.update(|window, cx| close_dialog(a, window, cx));
        settle(&mut cx);
        assert_eq!(a_closed.get(), 0, "nor does a close by identity");
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx), "nothing left");
        });

        let (c, c_closed) = open_stack(&mut cx, "probe-c", true, None);
        assert_eq!(built(&mut cx, "probe-c"), 1, "C opens");
        cx.update(|window, cx| close_dialog(c, window, cx));
        settle(&mut cx);
        assert_eq!(c_closed.get(), 0, "C tells nobody");
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx), "nothing left after C");
        });
    }

    fn shown(cx: &mut VisualTestContext) -> Vec<&'static str> {
        let all = ["probe-a", "probe-b", "probe-c"];
        all.into_iter().filter(|name| built(cx, name) > 0).collect()
    }

    fn field(cx: &mut VisualTestContext) -> Entity<gpui_kit::component::input::InputState> {
        cx.update(|window, cx| cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx)))
    }

    /// `on_close` is the person's dismissal: it runs once the dialog is gone, so the
    /// next dialog it opens stays. A close from code calls nobody.
    #[gpui_kit::test]
    fn only_a_dismissal_calls_on_close_and_it_may_open_the_next(cx: &mut TestAppContext) {
        let (mut cx, _opener) = stack_window(cx);
        for (way, next) in [("escape", true), ("header", true), ("code", false)] {
            let a = cx.update(|window, cx| {
                let view = |name| StackProbe {
                    name,
                    allow: true,
                    editor: None,
                };
                let a = cx.new(|_| view("probe-a"));
                let id = a.entity_id();
                let then = move |window: &mut Window, cx: &mut App| {
                    open_dialog(cx.new(|_| view("probe-b")), |_, _| {}, window, cx)
                };
                open_dialog(a, then, window, cx);
                id
            });
            settle(&mut cx);
            match way {
                "escape" => cx.simulate_keystrokes("escape"),
                "header" => click_shown(&mut cx, "dialog-close"),
                _ => cx.update(|window, cx| close_dialog(a, window, cx)),
            }
            settle(&mut cx);
            let expected: &[&str] = if next { &["probe-b"] } else { &[] };
            assert_eq!(shown(&mut cx), expected, "{way}");
            cx.simulate_keystrokes("escape");
            settle(&mut cx);
            assert_eq!(shown(&mut cx), [""; 0], "{way}: nothing left");
        }
    }

    /// Dialogs ended under others take no room, go with the one that covers them without
    /// showing again, and hand the focus on to what is left.
    #[gpui_kit::test]
    fn ended_dialogs_go_with_the_one_above_them(cx: &mut TestAppContext) {
        let (mut cx, opener) = stack_window(cx);
        // (ended under C, keys, shown after)
        let cases: [(&[usize], &str, &[&str]); 5] = [
            (&[1], "escape", &["probe-a"]),
            (&[1], "escape escape", &[]),
            (&[0, 1], "escape", &[]),
            (&[1, 0], "escape", &[]),
            (&[0], "escape", &["probe-b"]),
        ];
        for (ended, keys, left) in cases {
            let case = format!("{ended:?}, {keys}");
            cx.update(|window, cx| opener.focus(window, cx));
            let fields = [field(&mut cx), field(&mut cx)];
            let (a, a_closed) = open_stack(&mut cx, "probe-a", true, Some(fields[0].clone()));
            let (b, b_closed) = open_stack(&mut cx, "probe-b", true, Some(fields[1].clone()));
            let (_, c_closed) = open_stack(&mut cx, "probe-c", true, None);
            for at in ended {
                cx.update(|window, cx| close_dialog([a, b][*at], window, cx));
                settle(&mut cx);
                let room = cx.debug_bounds(["dialog-0", "dialog-1"][*at]);
                let room = room.map(|b| (b.size.width, b.size.height));
                assert_eq!(room, Some((px(0.), px(0.))), "{case}: {at} takes no room");
            }
            cx.simulate_keystrokes(keys);
            cx.update(|window, cx| window.draw(cx).clear(cx));
            for at in ended {
                let name = ["probe-a", "probe-b"][*at];
                assert_eq!(built(&mut cx, name), 0, "{case}: {name} stays unseen");
            }
            settle(&mut cx);
            assert_eq!(shown(&mut cx), left, "{case}");
            let focused = cx.update(|window, cx| match left {
                ["probe-a"] => fields[0].read(cx).focus_handle(cx).is_focused(window),
                ["probe-b"] => fields[1].read(cx).focus_handle(cx).is_focused(window),
                _ => opener.is_focused(window),
            });
            assert!(focused, "{case}: focus");
            let by_hand = keys.split(' ').count();
            let told = c_closed.get() + a_closed.get() + b_closed.get();
            assert_eq!(told, by_hand, "{case}: each dismissal told once");
            for id in [a, b] {
                cx.update(|window, cx| close_dialog(id, window, cx));
            }
            settle(&mut cx);
            assert_eq!(shown(&mut cx), [""; 0], "{case}: nothing left");
        }
    }

    /// A box whose job ends while another dialog covers it answers once and is not left behind.
    #[gpui_kit::test]
    fn a_message_box_that_ends_covered_answers_once(cx: &mut TestAppContext) {
        let (mut cx, _opener) = stack_window(cx);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        cx.update(|window, cx| {
            message::confirm("Title", "Message")
                .run(|_, _, cx| {
                    let wait = cx.background_executor().timer(Duration::from_secs(60));
                    cx.background_executor().spawn(async move {
                        wait.await;
                        Ok(())
                    })
                })
                .on_result(move |result, _, _| log.borrow_mut().push(result.confirmed))
                .open(window, cx);
        });
        settle(&mut cx);
        cx.simulate_keystrokes("enter");
        let (_, _) = open_stack(&mut cx, "probe-b", true, None);
        assert_eq!(*seen.borrow(), [false; 0], "still running");
        cx.executor().advance_clock(Duration::from_secs(60));
        settle(&mut cx);
        assert_eq!(*seen.borrow(), [true], "answered");
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!(*seen.borrow(), [true], "answered once");
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx), "nothing left"));
    }

    #[gpui_kit::test]
    fn a_closed_window_leaves_no_dialog_behind(cx: &mut TestAppContext) {
        let (mut cx, _opener) = stack_window(cx);
        let view = cx.update(|window, cx| {
            let view = cx.new(|_| Probe { allow: true });
            open_dialog(view.clone(), |_, _| {}, window, cx);
            view.downgrade()
        });
        settle(&mut cx);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
        cx.cx
            .update(|cx| assert_eq!(cx.default_global::<DialogStack>().0.len(), 0));
        cx.cx.update(|_| {});
        assert!(view.upgrade().is_none(), "the view is let go");
    }

    type Hook = Rc<RefCell<Option<Box<dyn Fn(&mut Window, &mut App, gpui_kit::EntityId)>>>>;

    struct HookProbe {
        name: &'static str,
        allow: bool,
        should_hook: Hook,
    }

    impl DialogView for HookProbe {
        fn dialog(&mut self, _: &mut Window, _: &mut Context<Self>) -> Dialog {
            Dialog::new(self.name).child(
                div()
                    .id(self.name)
                    .test_support()
                    .child(text::paragraph(self.name)),
            )
        }

        fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
            if let Some(f) = self.should_hook.borrow_mut().take() {
                let me = cx.entity_id();
                f(window, cx, me);
            }
            self.allow
        }
    }

    fn hook_dialog(
        cx: &mut VisualTestContext,
        name: &'static str,
        allow: bool,
    ) -> (Hook, Rc<Cell<usize>>) {
        let should_hook: Hook = Rc::new(RefCell::new(None));
        let closed = Rc::new(Cell::new(0));
        let (hook, log) = (should_hook.clone(), closed.clone());
        cx.update(|window, cx| {
            open_dialog(
                cx.new(|_| HookProbe {
                    name,
                    allow,
                    should_hook: hook,
                }),
                move |_, _| log.set(log.get() + 1),
                window,
                cx,
            );
        });
        settle(cx);
        (should_hook, closed)
    }

    /// A `should_close` that opens the next dialog and agrees: the first dialog
    /// is gone under it and its dismissal is told once.
    #[gpui_kit::test]
    fn should_close_may_open_the_next_and_still_tell_once(cx: &mut TestAppContext) {
        use gpui_kit::AppContext as _;
        let (mut cx, _opener) = stack_window(cx);
        let (should_hook, a_closed) = hook_dialog(&mut cx, "probe-a", true);
        let d_closed = Rc::new(Cell::new(0));
        let log = d_closed.clone();
        *should_hook.borrow_mut() = Some(Box::new(move |window, cx, _me| {
            let d = cx.new(|_| StackProbe {
                name: "probe-b",
                allow: true,
                editor: None,
            });
            let value = log.clone();
            open_dialog(d, move |_, _| value.set(value.get() + 1), window, cx);
        }));
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!(built(&mut cx, "probe-a"), 0, "A gone");
        assert_eq!(
            built(&mut cx, "probe-b"),
            1,
            "opened from should_close stays"
        );
        assert_eq!(a_closed.get(), 1, "A dismissal told once");
        assert_eq!(d_closed.get(), 0);
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!((a_closed.get(), d_closed.get()), (1, 1));
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx)));
    }

    /// A `should_close` that closes its own dialog and agrees: the person
    /// dismissed it, so `on_close` still runs once.
    #[gpui_kit::test]
    fn a_should_close_that_closes_itself_still_tells_once(cx: &mut TestAppContext) {
        let (mut cx, _opener) = stack_window(cx);
        let (should_hook, a_closed) = hook_dialog(&mut cx, "probe-a", true);
        *should_hook.borrow_mut() = Some(Box::new(|window, cx, me| close_dialog(me, window, cx)));
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!(built(&mut cx, "probe-a"), 0, "A gone");
        assert_eq!(
            a_closed.get(),
            1,
            "person dismissed and should_close agreed"
        );
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx)));
    }

    struct FinishProbe {
        finished: Rc<Cell<usize>>,
    }

    impl WizardView for FinishProbe {
        fn title(&self) -> SharedString {
            "Wizard".into()
        }
        fn steps(&self) -> Vec<SharedString> {
            vec!["One".into(), "Two".into()]
        }
        fn step(&mut self, _index: usize, _: &mut Window, _: &mut Context<Self>) -> AnyElement {
            div().child(text::paragraph("Step")).into_any_element()
        }
        fn finish(&mut self, _: &mut Window, _: &mut Context<Self>) {
            self.finished.set(self.finished.get() + 1);
        }
    }

    #[gpui_kit::test]
    fn wizard_finish_and_cancel_close_once(cx: &mut TestAppContext) {
        use gpui_kit::AppContext as _;
        let (mut cx, _opener) = stack_window(cx);
        let finished = Rc::new(Cell::new(0));
        let open_wizard_probe = |cx: &mut VisualTestContext, finished: Rc<Cell<usize>>| {
            cx.update(|window, cx| {
                let view = cx.new(|_| FinishProbe { finished });
                message::open_wizard(view, window, cx);
            });
            settle(cx);
        };
        open_wizard_probe(&mut cx, finished.clone());
        click_shown(&mut cx, "wizard-next");
        click_shown(&mut cx, "wizard-next");
        assert_eq!(finished.get(), 1, "finish runs once");
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx), "finish closes"));

        open_wizard_probe(&mut cx, finished.clone());
        click_shown(&mut cx, "wizard-cancel");
        assert_eq!(finished.get(), 1, "cancel does not finish");
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx), "cancel closes"));

        open_wizard_probe(&mut cx, finished.clone());
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!(finished.get(), 1, "escape does not finish");
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx), "escape closes"));

        open_wizard_probe(&mut cx, finished.clone());
        let (_b, b_closed) = open_stack(&mut cx, "probe-b", true, None);
        cx.simulate_keystrokes("escape");
        settle(&mut cx);
        assert_eq!(b_closed.get(), 1, "escape answers the dialog above");
        cx.update(|window, cx| assert!(window.has_active_dialog(cx), "wizard remains"));
        click_shown(&mut cx, "wizard-cancel");
        assert_eq!(finished.get(), 1);
        cx.update(|window, cx| assert!(!window.has_active_dialog(cx), "nothing left"));
    }

    #[gpui_kit::test]
    fn message_box_buttons_answer_once(cx: &mut TestAppContext) {
        let (mut cx, _opener) = stack_window(cx);
        let seen = Rc::new(RefCell::new(Vec::new()));
        for button in ["message-ok", "message-cancel"] {
            let log = seen.clone();
            cx.update(|window, cx| {
                message::confirm("Title", "Message")
                    .on_result(move |result, _, _| log.borrow_mut().push(result.confirmed))
                    .open(window, cx);
            });
            settle(&mut cx);
            click_shown(&mut cx, button);
            cx.update(|window, cx| assert!(!window.has_active_dialog(cx), "{button} closes"));
        }
        assert_eq!(*seen.borrow(), [true, false]);
    }
}
