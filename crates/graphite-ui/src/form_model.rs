//! The state behind a form: values, dirty tracking, validators and submit
//! gating over any fields. The caller owns the domain data; a [`Form`] only
//! holds each field's text and reports changes and the submitted values.
use super::number::{NumberRange, NumberText};
use crate::strings::Text;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Task, Window,
};
use std::rc::Rc;

/// When a field is checked; submitting always checks every field. A field that
/// shows an error is checked again on each change so the message clears as the
/// user fixes it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValidateOn {
    Change,
    #[default]
    Blur,
    Submit,
}

type Check = Rc<dyn Fn(&str) -> Option<SharedString>>;
type CheckLater = Rc<dyn Fn(&str, &mut App) -> Task<Option<SharedString>>>;

/// One rule for one field: it returns the message to show, or `None` when the
/// value passes. Rules other than [`Validator::required`] pass an empty value.
#[derive(Clone)]
pub enum Validator {
    Now(Check),
    Later(CheckLater),
}

impl Validator {
    pub fn required() -> Self {
        Self::Now(Rc::new(|value| {
            value.trim().is_empty().then(|| Text::Required.get())
        }))
    }
    /// A number inside `range`, with the messages of [`NumberRange`].
    pub fn range(range: NumberRange, reader: NumberText) -> Self {
        Self::custom(move |value| range.parse_in(&reader, value).err())
    }
    /// A value matching the regular expression `pattern`, else `message`;
    /// an invalid expression is the caller's to report, not a panic.
    pub fn pattern(pattern: &str, message: impl Into<SharedString>) -> Result<Self, regex::Error> {
        let pattern = regex::Regex::new(pattern)?;
        let message = message.into();
        Ok(Self::custom(move |value| {
            (!pattern.is_match(value)).then(|| message.clone())
        }))
    }
    pub fn custom(f: impl Fn(&str) -> Option<SharedString> + 'static) -> Self {
        Self::Now(Rc::new(
            move |value| {
                if value.is_empty() { None } else { f(value) }
            },
        ))
    }
    /// A rule that waits, such as a name that the server must confirm is free;
    /// it runs only when the rules that answer at once pass.
    pub fn custom_async(
        f: impl Fn(&str, &mut App) -> Task<Option<SharedString>> + 'static,
    ) -> Self {
        Self::Later(Rc::new(f))
    }
}

struct Field {
    name: SharedString,
    value: SharedString,
    initial: SharedString,
    touched: bool,
    error: Option<SharedString>,
    checking: bool,
    // Bumped by every check so that a late answer for an old value is dropped.
    ticket: u64,
    validators: Vec<Validator>,
    focus: Option<FocusHandle>,
}

impl Field {
    fn first_error(&self) -> Option<SharedString> {
        self.validators
            .iter()
            .find_map(|validator| match validator {
                Validator::Now(check) => check(&self.value),
                Validator::Later(_) => None,
            })
    }
}

/// What a [`Form`] reports to `cx.subscribe`.
#[derive(Clone, Debug, PartialEq)]
pub enum FormEvent {
    /// A field's value changed, by the user, `set_value` or `reset`.
    Changed(SharedString),
    /// Every field passed; the values in field order. The form stays busy until
    /// [`Form::finish`] or [`Form::fail`].
    Submit(Vec<(SharedString, SharedString)>),
    Reset,
}

/// Field values with their initial values, validators and error state. Create
/// it with `cx.new(|_| Form::new(ValidateOn::Blur).field(..))`.
pub struct Form {
    fields: Vec<Field>,
    on: ValidateOn,
    busy: bool,
    submitting: bool,
}

impl EventEmitter<FormEvent> for Form {}

impl Form {
    pub fn new(on: ValidateOn) -> Self {
        Self {
            fields: Vec::new(),
            on,
            busy: false,
            submitting: false,
        }
    }

    /// Adds a field named `name` starting at `initial`.
    pub fn field(
        mut self,
        name: impl Into<SharedString>,
        initial: impl Into<SharedString>,
        validators: impl IntoIterator<Item = Validator>,
    ) -> Self {
        let initial = initial.into();
        self.fields.push(Field {
            name: name.into(),
            value: initial.clone(),
            initial,
            touched: false,
            error: None,
            checking: false,
            ticket: 0,
            validators: validators.into_iter().collect(),
            focus: None,
        });
        self
    }

    fn get(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.name == name)
    }
    fn index(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|field| field.name == name)
    }

    pub fn value(&self, name: &str) -> SharedString {
        self.get(name).map(|f| f.value.clone()).unwrap_or_default()
    }
    /// The message to show beside the field, for [`FormRow::error`](crate::FormRow::error).
    pub fn error(&self, name: &str) -> Option<SharedString> {
        self.get(name).and_then(|field| field.error.clone())
    }
    pub fn touched(&self, name: &str) -> bool {
        self.get(name).is_some_and(|field| field.touched)
    }
    pub fn dirty(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|field| field.value != field.initial)
    }
    /// An async rule is still answering for the field.
    pub fn checking(&self, name: &str) -> bool {
        self.get(name).is_some_and(|field| field.checking)
    }
    pub fn is_dirty(&self) -> bool {
        self.fields.iter().any(|field| field.value != field.initial)
    }
    pub fn values(&self) -> Vec<(SharedString, SharedString)> {
        let pair = |field: &Field| (field.name.clone(), field.value.clone());
        self.fields.iter().map(pair).collect()
    }
    /// Submitted and not yet [`finish`](Self::finish)ed or [`fail`](Self::fail)ed,
    /// or waiting on async rules.
    pub fn busy(&self) -> bool {
        self.busy || self.submitting
    }
    /// Every field passes its rules that answer at once, none shows an error
    /// and no async rule is running.
    pub fn is_valid(&self) -> bool {
        self.fields
            .iter()
            .all(|field| field.error.is_none() && !field.checking && field.first_error().is_none())
    }
    /// For `Button::disabled(!form.can_submit())`: valid and not busy.
    pub fn can_submit(&self) -> bool {
        !self.busy() && self.is_valid()
    }

    /// Lets [`submit`](Self::submit) focus `name` when it is the first invalid
    /// field; [`bind_input`] does this.
    pub fn set_focus(&mut self, name: &str, handle: FocusHandle) {
        if let Some(at) = self.index(name) {
            self.fields[at].focus = Some(handle);
        }
    }

    /// The user or the app changed `name`.
    pub fn set_value(
        &mut self,
        name: &str,
        value: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(at), value) = (self.index(name), value.into()) else {
            return;
        };
        if self.fields[at].value == value {
            return;
        }
        self.fields[at].value = value;
        cx.emit(FormEvent::Changed(name.to_owned().into()));
        if self.on == ValidateOn::Change || self.fields[at].error.is_some() || self.submitting {
            self.check(at, window, cx);
        } else {
            self.fields[at].ticket += 1;
            self.fields[at].checking = false;
        }
        self.settled(window, cx);
        cx.notify();
    }

    /// Focus left `name`.
    pub fn blur(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.index(name) else { return };
        self.fields[at].touched = true;
        if self.on != ValidateOn::Submit {
            self.check(at, window, cx);
        }
        cx.notify();
    }

    /// Shows an error that only the app can know, such as a server's refusal.
    pub fn set_error(
        &mut self,
        name: &str,
        error: Option<impl Into<SharedString>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(at) = self.index(name) {
            self.fields[at].error = error.map(Into::into);
            cx.notify();
        }
    }

    /// Back to the initial values with no errors, nothing touched, not busy.
    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        self.submitting = false;
        let mut changed = Vec::new();
        for field in &mut self.fields {
            if field.value != field.initial {
                field.value = field.initial.clone();
                changed.push(field.name.clone());
            }
            field.touched = false;
            field.error = None;
            field.checking = false;
            field.ticket += 1;
        }
        for name in changed {
            cx.emit(FormEvent::Changed(name));
        }
        cx.emit(FormEvent::Reset);
        cx.notify();
    }

    /// Checks every field; when all pass, reports [`FormEvent::Submit`] and goes
    /// busy, else focuses the first invalid field. Does nothing while busy.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.submitting = true;
        for at in 0..self.fields.len() {
            self.fields[at].touched = true;
            self.check(at, window, cx);
        }
        self.settled(window, cx);
        cx.notify();
    }

    /// The submit was saved: the values become the new initial values.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        for field in &mut self.fields {
            field.initial = field.value.clone();
        }
        cx.notify();
    }

    /// The submit failed: the form is editable again and stays dirty.
    pub fn fail(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        cx.notify();
    }

    fn check(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let field = &mut self.fields[at];
        field.ticket += 1;
        field.error = field.first_error();
        field.checking = false;
        let value = field.value.clone();
        let tasks: Vec<_> = match field.error {
            Some(_) => Vec::new(),
            None => field
                .validators
                .iter()
                .filter_map(|validator| match validator {
                    Validator::Later(check) if !value.is_empty() => Some(check(&value, cx)),
                    _ => None,
                })
                .collect(),
        };
        if tasks.is_empty() {
            return;
        }
        let ticket = field.ticket;
        field.checking = true;
        cx.spawn_in(window, async move |this, cx| {
            let mut error = None;
            for task in tasks {
                error = error.or(task.await);
            }
            this.update_in(cx, |form, window, cx| {
                form.answer(at, ticket, error, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn answer(
        &mut self,
        at: usize,
        ticket: u64,
        error: Option<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let field = &mut self.fields[at];
        if field.ticket != ticket {
            return;
        }
        field.checking = false;
        field.error = error;
        self.settled(window, cx);
        cx.notify();
    }

    /// Finishes a submit once no async rule is still running.
    fn settled(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.submitting || self.fields.iter().any(|field| field.checking) {
            return;
        }
        self.submitting = false;
        let invalid = self.fields.iter().find(|field| field.error.is_some());
        match invalid {
            Some(field) => {
                if let Some(handle) = &field.focus {
                    handle.focus(window, cx);
                }
            }
            None => {
                self.busy = true;
                cx.emit(FormEvent::Submit(self.values()));
            }
        }
    }
}

/// Ties a text input (a `NumberField` state too) to the field `name`: the
/// form follows its text and blur, its focus handle is the one `submit`
/// focuses, and the input shows the form's value after a reset.
pub fn bind_input(
    form: &Entity<Form>,
    name: &'static str,
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = input.focus_handle(cx);
    form.update(cx, |form, _| form.set_focus(name, handle));
    let target = form.clone();
    window
        .subscribe(input, cx, move |input, event, window, cx| match event {
            InputEvent::Change => {
                let text = input.read(cx).value();
                target.update(cx, |form, cx| form.set_value(name, text, window, cx));
            }
            InputEvent::Blur => target.update(cx, |form, cx| form.blur(name, window, cx)),
            _ => {}
        })
        .detach();
    let input = input.clone();
    window
        .subscribe(form, cx, move |form, event, window, cx| {
            if matches!(event, FormEvent::Changed(changed) if changed == name) {
                let value = form.read(cx).value(name);
                if input.read(cx).value() != value {
                    input.update(cx, |input, cx| input.set_value(value, window, cx));
                }
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext, IntoElement, Render, TestAppContext, div};

    struct Empty;
    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn rules() -> Vec<Validator> {
        vec![Validator::required()]
    }

    #[test]
    fn validators_pass_empty_values_except_required() {
        let range = Validator::range(NumberRange::new(1., 5., 1.), NumberText::point());
        assert!(Validator::pattern("(", "Bad.").is_err());
        let pattern = Validator::pattern("^[A-Z]{2}-\\d+$", "Use AB-12.").unwrap();
        let custom = Validator::custom(|v| (v == "bad").then(|| "No.".into()));
        for (validator, value, expected) in [
            (Validator::required(), "", Some("This field is required.")),
            (Validator::required(), "  ", Some("This field is required.")),
            (Validator::required(), "x", None),
            (range.clone(), "", None),
            (range.clone(), "9", Some("Enter a number from 1 to 5.")),
            (range, "3", None),
            (pattern.clone(), "", None),
            (pattern.clone(), "ab", Some("Use AB-12.")),
            (pattern, "AB-12", None),
            (custom.clone(), "bad", Some("No.")),
            (custom, "good", None),
        ] {
            let Validator::Now(check) = validator else {
                unreachable!()
            };
            assert_eq!(check(value).as_deref(), expected, "{value:?}");
        }
    }

    fn form(
        on: ValidateOn,
        cx: &mut TestAppContext,
    ) -> (Entity<Form>, &mut gpui_kit::VisualTestContext) {
        let (_, window) = cx.add_window_view(|_, _| Empty);
        let form = window.update(|_, cx| {
            cx.new(|_| {
                Form::new(on)
                    .field("name", "", rules())
                    .field("note", "a", [])
            })
        });
        (form, window)
    }

    #[gpui_kit::test]
    fn timing_decides_when_an_error_shows(cx: &mut TestAppContext) {
        for (on, after_change, after_blur) in [
            (ValidateOn::Change, true, true),
            (ValidateOn::Blur, false, true),
            (ValidateOn::Submit, false, false),
        ] {
            let (form, window) = form(on, cx);
            window.update(|window, cx| {
                form.update(cx, |f, cx| {
                    f.set_value("name", "x", window, cx);
                    f.set_value("name", "", window, cx);
                });
                assert_eq!(
                    form.read(cx).error("name").is_some(),
                    after_change,
                    "{on:?}"
                );
                form.update(cx, |f, cx| f.blur("name", window, cx));
                assert_eq!(form.read(cx).error("name").is_some(), after_blur, "{on:?}");
            });
        }
    }

    type Seen = Rc<std::cell::RefCell<Vec<FormEvent>>>;

    fn watch(form: &Entity<Form>, window: &mut gpui_kit::VisualTestContext) -> Seen {
        let seen = Seen::default();
        let log = seen.clone();
        window.update(|_, cx| {
            cx.subscribe(form, move |_, event: &FormEvent, _| {
                log.borrow_mut().push(event.clone())
            })
            .detach()
        });
        seen
    }

    fn act(
        form: &Entity<Form>,
        window: &mut gpui_kit::VisualTestContext,
        f: impl FnOnce(&mut Form, &mut Window, &mut Context<Form>),
    ) {
        window.update(|window, cx| form.update(cx, |form, cx| f(form, window, cx)));
    }

    #[gpui_kit::test]
    fn dirty_follows_the_initial_value_and_reset_restores_it(cx: &mut TestAppContext) {
        let (form, window) = form(ValidateOn::Blur, cx);
        let seen = watch(&form, window);
        let dirty = |window: &mut gpui_kit::VisualTestContext| {
            window.update(|_, cx| (form.read(cx).dirty("note"), form.read(cx).is_dirty()))
        };
        act(&form, window, |f, w, cx| f.set_value("note", "b", w, cx));
        assert_eq!(dirty(window), (true, true));
        act(&form, window, |f, w, cx| f.set_value("note", "a", w, cx));
        assert_eq!(dirty(window), (false, false));
        act(&form, window, |f, w, cx| {
            f.set_value("note", "b", w, cx);
            f.blur("name", w, cx);
        });
        act(&form, window, |f, _, cx| f.reset(cx));
        window.update(|_, cx| {
            let form = form.read(cx);
            assert_eq!(&*form.value("note"), "a");
            assert!(!form.is_dirty() && !form.touched("name") && form.error("name").is_none());
        });
        assert_eq!(seen.borrow().last(), Some(&FormEvent::Reset));
    }

    #[gpui_kit::test]
    fn submit_is_gated_by_validity_and_busy(cx: &mut TestAppContext) {
        let (form, window) = form(ValidateOn::Submit, cx);
        let seen = watch(&form, window);
        let submits = || {
            seen.borrow()
                .iter()
                .filter(|event| matches!(event, FormEvent::Submit(_)))
                .count()
        };
        let state = |window: &mut gpui_kit::VisualTestContext| {
            window.update(|_, cx| {
                let form = form.read(cx);
                (form.can_submit(), form.busy(), form.error("name").is_some())
            })
        };
        let first = window.update(|_, cx| cx.focus_handle());
        let handle = first.clone();
        act(&form, window, move |f, _, _| f.set_focus("name", handle));
        assert_eq!(state(window), (false, false, false), "required and empty");
        act(&form, window, |f, w, cx| f.submit(w, cx));
        assert_eq!((submits(), state(window)), (0, (false, false, true)));
        window.update(|window, _| assert!(first.is_focused(window), "first invalid field"));
        act(&form, window, |f, w, cx| {
            f.set_value("name", "Sheet", w, cx)
        });
        assert_eq!(
            state(window),
            (true, false, false),
            "fixing clears the error"
        );
        act(&form, window, |f, w, cx| f.submit(w, cx));
        assert_eq!((submits(), state(window)), (1, (false, true, false)));
        act(&form, window, |f, w, cx| f.submit(w, cx));
        assert_eq!(submits(), 1, "busy ignores a second submit");
        act(&form, window, |f, _, cx| f.finish(cx));
        assert_eq!(state(window), (true, false, false));
        window.update(|_, cx| assert!(!form.read(cx).is_dirty()));
    }

    #[gpui_kit::test]
    async fn an_async_rule_gates_submit_until_it_answers(cx: &mut TestAppContext) {
        let (_, window) = cx.add_window_view(|_, _| Empty);
        let form = window.update(|_, cx| {
            cx.new(|_| {
                Form::new(ValidateOn::Change).field(
                    "name",
                    "",
                    [Validator::custom_async(|value, cx| {
                        let taken = value == "taken";
                        cx.background_spawn(async move { taken.then(|| "Taken.".into()) })
                    })],
                )
            })
        });
        window.update(|window, cx| {
            form.update(cx, |f, cx| f.set_value("name", "taken", window, cx));
            assert!(form.read(cx).checking("name") && !form.read(cx).can_submit());
        });
        window.run_until_parked();
        window.update(|window, cx| {
            assert_eq!(form.read(cx).error("name").as_deref(), Some("Taken."));
            form.update(cx, |f, cx| f.set_value("name", "free", window, cx));
        });
        window.run_until_parked();
        window.update(|_, cx| assert!(form.read(cx).can_submit()));
    }

    #[gpui_kit::test]
    async fn an_edit_during_an_async_submit_still_settles_it(cx: &mut TestAppContext) {
        for (on, edit) in [
            (ValidateOn::Change, ""),
            (ValidateOn::Blur, ""),
            (ValidateOn::Submit, ""),
            (ValidateOn::Submit, "y"),
        ] {
            let (_, window) = cx.add_window_view(|_, _| Empty);
            let form = window.update(|_, cx| {
                cx.new(|_| {
                    Form::new(on).field(
                        "name",
                        "x",
                        [Validator::custom_async(|_, cx| {
                            cx.background_spawn(async { None })
                        })],
                    )
                })
            });
            let seen = watch(&form, window);
            act(&form, window, |f, w, cx| f.submit(w, cx));
            act(&form, window, |f, w, cx| f.set_value("name", edit, w, cx));
            window.run_until_parked();
            let submitted = seen
                .borrow()
                .iter()
                .any(|event| matches!(event, FormEvent::Submit(_)));
            assert!(submitted, "{on:?} {edit:?}");
            act(&form, window, |f, _, cx| f.finish(cx));
            window.update(|_, cx| assert!(!form.read(cx).busy(), "{on:?} {edit:?}"));
        }
    }
}
