//! Ready-made modals: alert, confirm and prompt message boxes that report a
//! result, and a stepped wizard.
use super::toast::Job;
use super::{Dialog, DialogSize, DialogView, open_dialog};
use crate::button::Button;
use crate::choice::Stepper;
use crate::field::{checkbox, text_field};
use crate::status::{Banner, spinner, tone_icon};
use crate::text;
use crate::theme::{self, Tone};
use gpui_kit::component::WindowExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, Global, IntoElement, ParentElement,
    SharedString, Styled, Task, Window, div, px,
};
use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Poll, Waker};

/// Where the primary button sits among footer buttons. Primary last matches
/// Kit's own dialogs and the existing pages; Windows' native order puts it
/// first, which an application can choose with [`ButtonOrder::set`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ButtonOrder {
    #[default]
    PrimaryLast,
    PrimaryFirst,
}

impl Global for ButtonOrder {}

impl ButtonOrder {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or_default()
    }
    pub fn set(self, cx: &mut App) {
        cx.set_global(self);
    }
    /// Add `secondary` and `primary` to `dialog` in this order.
    pub fn place(
        self,
        dialog: Dialog,
        secondary: impl IntoElement,
        primary: impl IntoElement,
    ) -> Dialog {
        match self {
            Self::PrimaryLast => dialog.action(secondary).action(primary),
            Self::PrimaryFirst => dialog.action(primary).action(secondary),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Alert,
    Confirm,
    Prompt,
}

/// How a message box ended. `text` is the prompt's value; `dont_ask` is the
/// "Don't ask again" box, for the caller to store.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MessageResult {
    pub confirmed: bool,
    pub text: SharedString,
    pub dont_ask: bool,
}

type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type OnResult = Rc<dyn Fn(&MessageResult, &mut Window, &mut App)>;
type Validate = Rc<dyn Fn(&str) -> Result<(), SharedString>>;
type Start = Rc<dyn Fn(&MessageResult, &mut Window, &mut App) -> Job>;

/// A small modal: a tone icon beside the message, an optional prompt field,
/// then the safe and confirming buttons. Danger boxes confirm with a danger
/// button, and Enter takes the safe way out.
#[derive(Clone)]
pub struct MessageBox {
    kind: Kind,
    title: SharedString,
    message: SharedString,
    tone: Tone,
    confirm: SharedString,
    cancel: SharedString,
    dont_ask: Option<SharedString>,
    require: Option<SharedString>,
    initial: SharedString,
    placeholder: SharedString,
    validate: Option<Validate>,
    start: Option<Start>,
    on_result: Option<OnResult>,
    on_confirm: Option<Run>,
}

/// The confirmation builder: [`MessageBox::new`] is a confirm box.
pub type Confirm = MessageBox;

pub fn alert(title: impl Into<SharedString>, message: impl Into<SharedString>) -> MessageBox {
    MessageBox::of(Kind::Alert, title, message).confirm_label("OK")
}
pub fn confirm(title: impl Into<SharedString>, message: impl Into<SharedString>) -> MessageBox {
    MessageBox::new(title, message)
}
pub fn prompt(title: impl Into<SharedString>, message: impl Into<SharedString>) -> MessageBox {
    MessageBox::of(Kind::Prompt, title, message).confirm_label("OK")
}

impl MessageBox {
    pub fn new(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self::of(Kind::Confirm, title, message)
    }
    fn of(kind: Kind, title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            kind,
            title: title.into(),
            message: message.into(),
            tone: Tone::Neutral,
            confirm: "Confirm".into(),
            cancel: "Cancel".into(),
            dont_ask: None,
            require: None,
            initial: SharedString::default(),
            placeholder: SharedString::default(),
            validate: None,
            start: None,
            on_result: None,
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
    /// A "Don't ask again" checkbox; its value is in [`MessageResult::dont_ask`].
    pub fn dont_ask_again(mut self, label: impl Into<SharedString>) -> Self {
        self.dont_ask = Some(label.into());
        self
    }
    /// The confirming button stays disabled until `text` is typed exactly.
    pub fn require_text(mut self, text: impl Into<SharedString>) -> Self {
        self.require = Some(text.into());
        self
    }
    /// The prompt field's starting value.
    pub fn initial(mut self, text: impl Into<SharedString>) -> Self {
        self.initial = text.into();
        self
    }
    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }
    /// Checks the prompt's value on confirm; an error shows under the field.
    pub fn validate(mut self, f: impl Fn(&str) -> Result<(), SharedString> + 'static) -> Self {
        self.validate = Some(Rc::new(f));
        self
    }
    /// Confirming starts `f`'s job: the box shows busy until it ends, closes on
    /// success and shows the error inline on failure. Cancel drops the job.
    pub fn run(
        mut self,
        f: impl Fn(&MessageResult, &mut Window, &mut App) -> Job + 'static,
    ) -> Self {
        self.start = Some(Rc::new(f));
        self
    }
    /// Runs once the box has closed, however it closed.
    pub fn on_result(
        mut self,
        f: impl Fn(&MessageResult, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_result = Some(Rc::new(f));
        self
    }
    /// Runs after the box has closed confirmed.
    pub fn on_confirm(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_confirm = Some(Rc::new(f));
        self
    }

    pub fn open(self, window: &mut Window, cx: &mut App) {
        let needs_field = self.kind == Kind::Prompt || self.require.is_some();
        let (initial, placeholder) = (self.initial.clone(), self.placeholder.clone());
        let view = cx.new(|cx: &mut Context<MessageView>| {
            let input = needs_field.then(|| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(placeholder)
                        .default_value(initial)
                });
                cx.subscribe(
                    &input,
                    |view: &mut MessageView, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            view.error = None;
                            cx.notify();
                        }
                    },
                )
                .detach();
                input
            });
            MessageView {
                spec: self,
                input,
                dont_ask: false,
                busy: None,
                error: None,
                done: false,
            }
        });
        open_dialog(view, |_, _| {}, window, cx);
    }

    /// Open it and resolve once it closes.
    pub fn result(
        self,
        window: &mut Window,
        cx: &mut App,
    ) -> impl Future<Output = MessageResult> + use<> {
        let slot: Slot = Rc::default();
        let sender = slot.clone();
        let previous = self.on_result.clone();
        self.on_result(move |result, window, cx| {
            if let Some(f) = &previous {
                f(result, window, cx);
            }
            let mut slot = sender.borrow_mut();
            slot.0 = Some(result.clone());
            if let Some(waker) = slot.1.take() {
                waker.wake();
            }
        })
        .open(window, cx);
        Outcome(slot)
    }
}

type Slot = Rc<RefCell<(Option<MessageResult>, Option<Waker>)>>;
struct Outcome(Slot);

impl Future for Outcome {
    type Output = MessageResult;
    fn poll(self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<MessageResult> {
        let mut slot = self.0.borrow_mut();
        match slot.0.take() {
            Some(result) => Poll::Ready(result),
            None => {
                slot.1 = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

pub struct MessageView {
    spec: MessageBox,
    input: Option<Entity<InputState>>,
    dont_ask: bool,
    busy: Option<Task<()>>,
    error: Option<SharedString>,
    done: bool,
}

impl MessageView {
    fn text(&self, cx: &App) -> SharedString {
        self.input
            .as_ref()
            .map(|input| input.read(cx).value())
            .unwrap_or_default()
    }

    fn may_confirm(&self, cx: &App) -> bool {
        self.busy.is_none()
            && self
                .spec
                .require
                .as_ref()
                .is_none_or(|required| *required == self.text(cx))
    }

    fn result(&self, confirmed: bool, cx: &App) -> MessageResult {
        MessageResult {
            confirmed,
            text: self.text(cx),
            dont_ask: self.dont_ask,
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.may_confirm(cx) {
            return;
        }
        let result = self.result(true, cx);
        if let Some(Err(error)) = self.spec.validate.as_ref().map(|f| f(&result.text)) {
            self.error = Some(error);
            return cx.notify();
        }
        let Some(start) = self.spec.start.clone() else {
            return self.finish(result, true, window, cx);
        };
        self.error = None;
        let job = start(&result, window, cx);
        self.busy = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = job.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = None;
                match outcome {
                    Ok(()) => this.finish(result, true, window, cx),
                    Err(error) => {
                        this.error = Some(error);
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Drops a running job, which cancels it, and reports the cancel.
    fn cancel(&mut self, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = None;
        let result = self.result(false, cx);
        self.finish(result, close, window, cx);
    }

    fn finish(
        &mut self,
        result: MessageResult,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::replace(&mut self.done, true) {
            return;
        }
        if close {
            window.close_dialog(cx);
        }
        let (on_result, on_confirm) = (self.spec.on_result.clone(), self.spec.on_confirm.clone());
        window.defer(cx, move |window, cx| {
            if let Some(f) = on_result {
                f(&result, window, cx);
            }
            if let (true, Some(f)) = (result.confirmed, on_confirm) {
                f(window, cx);
            }
        });
    }
}

impl DialogView for MessageView {
    fn dialog(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let spec = &self.spec;
        let danger = spec.tone == Tone::Danger;
        let ok = Button::new("message-ok", spec.confirm.clone())
            .disabled(!self.may_confirm(cx))
            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)));
        let ok = if danger { ok.danger() } else { ok.primary() };
        let cancel = Button::new("message-cancel", spec.cancel.clone())
            .on_click(cx.listener(|this, _, window, cx| this.cancel(true, window, cx)));
        let field = self.input.as_ref().map(|input| {
            let label = match &spec.require {
                Some(required) => format!("Type {required} to confirm"),
                None => String::new(),
            };
            text::column()
                .gap(px(theme::S4))
                .when(!label.is_empty(), |this| this.child(text::small(label)))
                .child(text_field(input))
        });
        let dont_ask = spec.dont_ask.clone().map(|label| {
            checkbox("message-dont-ask", label, self.dont_ask).on_click(cx.listener(
                |this, checked: &bool, _, cx| {
                    this.dont_ask = *checked;
                    cx.notify();
                },
            ))
        });
        let dialog = Dialog::new(spec.title.clone())
            .size(DialogSize::Sm)
            .closable(false)
            .when_some(self.input.as_ref(), |dialog, input| {
                dialog.initial_focus(input.focus_handle(cx))
            })
            .on_enter(on_enter(cx, move |this, window, cx| {
                // The safe button is the default of a danger box until the
                // typed name unlocks the destructive one.
                if danger && this.spec.require.is_none() {
                    this.cancel(true, window, cx)
                } else {
                    this.confirm(window, cx)
                }
            }))
            .child(
                text::row()
                    .items_start()
                    .gap(px(theme::S8))
                    .when(spec.tone != Tone::Neutral, |this| {
                        this.child(div().flex_none().pt(px(1.)).child(tone_icon(spec.tone)))
                    })
                    .child(text::paragraph(spec.message.clone()).flex_1()),
            )
            .children(field)
            .children(
                self.error
                    .clone()
                    .map(|error| Banner::new(Tone::Danger, error)),
            )
            .when_some(dont_ask, |dialog, dont_ask| dialog.footer(dont_ask))
            .when(self.busy.is_some(), |dialog| {
                dialog.footer(
                    text::row()
                        .gap(px(theme::S6))
                        .child(spinner())
                        .child(text::small("Working…")),
                )
            });
        if spec.kind == Kind::Alert {
            dialog.action(ok)
        } else {
            ButtonOrder::get(cx).place(dialog, cancel, ok)
        }
    }

    fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.cancel(false, window, cx);
        true
    }
}

fn on_enter<V: 'static>(
    cx: &Context<V>,
    f: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
    let view = cx.entity().downgrade();
    move |window, cx| {
        view.update(cx, |view, cx| f(view, window, cx)).ok();
    }
}

/// The steps of a [`Wizard`]: their names, content and checks.
pub trait WizardView: 'static + Sized {
    fn title(&self) -> SharedString;
    fn steps(&self) -> Vec<SharedString>;
    fn step(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement;
    /// Checked by Next and Finish; an error shows in the dialog.
    fn validate(
        &mut self,
        _index: usize,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        Ok(())
    }
    /// Runs when Finish passes validation; the wizard closes afterwards.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>);
}

/// A modal with a stepper, Back, Cancel and Next or Finish. Earlier steps
/// can be revisited from the stepper; later ones only through Next.
pub struct Wizard<V: WizardView> {
    view: Entity<V>,
    step: usize,
    error: Option<SharedString>,
}

pub fn open_wizard<V: WizardView>(view: Entity<V>, window: &mut Window, cx: &mut App) {
    let wizard = cx.new(|_| Wizard {
        view,
        step: 0,
        error: None,
    });
    open_dialog(wizard, |_, _| {}, window, cx);
}

impl<V: WizardView> Wizard<V> {
    fn next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (step, view) = (self.step, self.view.clone());
        let last = view.read(cx).steps().len().saturating_sub(1);
        match view.update(cx, |view, cx| view.validate(step, window, cx)) {
            Err(error) => self.error = Some(error),
            Ok(()) if step < last => {
                self.step += 1;
                self.error = None;
            }
            Ok(()) => {
                view.update(cx, |view, cx| view.finish(window, cx));
                window.close_dialog(cx);
            }
        }
        cx.notify();
    }

    fn back(&mut self, to: usize, cx: &mut Context<Self>) {
        if to < self.step {
            self.step = to;
            self.error = None;
            cx.notify();
        }
    }
}

impl<V: WizardView> DialogView for Wizard<V> {
    fn dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Dialog {
        let view = self.view.clone();
        let (title, steps) = {
            let v = view.read(cx);
            (v.title(), v.steps())
        };
        let (step, count) = (self.step, steps.len());
        let body = view.update(cx, |view, cx| view.step(step, window, cx));
        let stepper = steps.into_iter().fold(
            Stepper::new("wizard-steps", "Steps", step)
                .on_change(cx.listener(|this, to: &usize, _, cx| this.back(*to, cx))),
            |stepper, name| stepper.option(name),
        );
        let last = step + 1 >= count;
        let next = Button::new("wizard-next", if last { "Finish" } else { "Next" })
            .primary()
            .on_click(cx.listener(|this, _, window, cx| this.next(window, cx)));
        let back = Button::new("wizard-back", "Back")
            .disabled(step == 0)
            .on_click(cx.listener(move |this, _, _, cx| this.back(step.saturating_sub(1), cx)));
        let dialog = Dialog::new(title)
            .size(DialogSize::Md)
            .on_enter(on_enter(cx, |this, window, cx| this.next(window, cx)))
            .child(stepper)
            .child(text::divider())
            .child(body)
            .children(
                self.error
                    .clone()
                    .map(|error| Banner::new(Tone::Danger, error)),
            )
            .footer(text::small(format!("Step {} of {count}", step + 1)))
            .action(back);
        ButtonOrder::get(cx).place(
            dialog,
            Button::new("wizard-cancel", "Cancel")
                .on_click(|_, window, cx| window.close_dialog(cx)),
            next,
        )
    }
}
