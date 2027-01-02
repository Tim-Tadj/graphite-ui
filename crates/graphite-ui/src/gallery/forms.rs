//! The form model on the "Forms and layout" page: validation, dirty and
//! submit gating, and the loading, failed and empty states.
use super::{FIELD_WIDTH, GalleryPage, SAMPLE_HEIGHT, sample, wrap};
use crate::strings::Text;
use crate::theme;
use crate::{
    self as ui, Button, EmptyState, Form, FormEvent, FormRow, FormSection, Glyph, InputState,
    Loadable, NumberField, NumberRange, NumberText, Segmented, SelectModel, ValidateOn, Validator,
    text,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, IntoElement, ParentElement, Styled, Window, div,
    px,
};
use std::time::Duration;

const LINEWEIGHT: NumberRange = NumberRange {
    min: Some(0.05),
    max: Some(2.11),
    step: 0.05,
};
const COPIES: NumberRange = NumberRange {
    min: Some(1.),
    max: Some(99.),
    step: 1.,
};
const NARROW_PANE: f32 = 400.;
const REVISION_TAKEN: &str = "B";
const SAVE_TIME: Duration = Duration::from_millis(900);
const CHECK_TIME: Duration = Duration::from_millis(500);
const SHEETS: [&str; 3] = ["A-101 Ground floor", "A-102 First floor", "A-201 Sections"];

pub struct Forms {
    form: Entity<Form>,
    code: Entity<InputState>,
    lineweight: Entity<InputState>,
    revision: Entity<InputState>,
    device: Entity<SelectModel>,
    copies: Entity<InputState>,
    saved: bool,
}

impl Forms {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let (code, lineweight, revision) = ("A-9", "2.50", "A");
        let form = cx.new(|_| {
            Form::new(ValidateOn::Blur)
                .field(
                    "code",
                    code,
                    [
                        Validator::required(),
                        Validator::pattern(
                            r"^[A-Z]-\d{3}$",
                            "Use a letter, a dash and three digits.",
                        )
                        .expect("the sample pattern is valid"),
                    ],
                )
                .field(
                    "lineweight",
                    lineweight,
                    [Validator::range(LINEWEIGHT, NumberText::point())],
                )
                .field(
                    "revision",
                    revision,
                    [Validator::custom_async(|value, cx| {
                        let taken = value == REVISION_TAKEN;
                        cx.spawn(async move |cx| {
                            cx.background_executor().timer(CHECK_TIME).await;
                            taken.then(|| "Revision B is already issued.".into())
                        })
                    })],
                )
        });
        let input = |text: &'static str, window: &mut Window, cx: &mut Context<GalleryPage>| {
            let state = ui::input_state("Required", window, cx);
            state.update(cx, |state, cx| state.set_value(text, window, cx));
            state
        };
        let code = input(code, window, cx);
        let copies = input("2", window, cx);
        let revision = input(revision, window, cx);
        let lineweight = ui::number_state(lineweight, LINEWEIGHT, NumberText::point(), window, cx);
        for (name, state) in [
            ("code", &code),
            ("lineweight", &lineweight),
            ("revision", &revision),
        ] {
            ui::bind_input(&form, name, state, window, cx);
        }
        // Errors that a first visit would only show after a blur.
        form.update(cx, |form, cx| {
            form.blur("code", window, cx);
            form.blur("lineweight", window, cx);
        });
        cx.observe(&form, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&form, |page, form, event: &FormEvent, cx| match event {
            FormEvent::Submit(_) => {
                page.forms.saved = false;
                let form = form.clone();
                cx.spawn(async move |page, cx| {
                    cx.background_executor().timer(SAVE_TIME).await;
                    form.update(cx, |form, cx| form.finish(cx));
                    page.update(cx, |page, cx| {
                        page.forms.saved = true;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            FormEvent::Changed(_) => page.forms.saved = false,
            FormEvent::Reset => {}
        })
        .detach();
        Self {
            form,
            code,
            lineweight,
            revision,
            device: ui::select_state(&["Office A3 colour", "Large-format plotter"], 0, window, cx),
            copies,
            saved: false,
        }
    }

    pub fn narrow(&self) -> AnyElement {
        let form = FormSection::new("Form in a narrow pane")
            .label_width(112.)
            .child(FormRow::new("Plot device").child(ui::select(
                &self.device,
                "Plot device",
                NARROW_PANE,
            )))
            .child(
                FormRow::new("Sheets").child(
                    Segmented::new("narrow-sheets", "Sheets", 0)
                        .option("All")
                        .option("Current")
                        .option("Range"),
                ),
            )
            .child(FormRow::new("Copies").child(
                NumberField::new(&self.copies, COPIES, "Copies", NumberText::point()).fill(),
            ))
            .child(FormRow::new("Collate").child(ui::checkbox(
                "narrow-collate",
                "Collate copies",
                true,
            )));
        div().w(px(NARROW_PANE)).child(form).into_any_element()
    }

    /// The form model: errors beside their fields, and the buttons it gates.
    pub fn model(&self, compact: bool, cx: &App) -> AnyElement {
        let form = self.form.read(cx);
        let status = match (form.busy(), form.is_dirty(), self.saved) {
            (true, ..) => Text::Working.get(),
            (_, _, true) => "Saved".into(),
            (_, true, _) => "Unsaved changes".into(),
            _ => "No changes".into(),
        };
        let (submit, reset) = (self.form.clone(), self.form.clone());
        let rows = text::column()
            .gap(px(theme::metrics().s12))
            .child(
                FormRow::new("Sheet code")
                    .hint("Checked when you leave the field.")
                    .error(form.error("code"))
                    .compact(compact)
                    .child(ui::text_field(&self.code)),
            )
            .child(
                FormRow::new("Lineweight")
                    .fit()
                    .error(form.error("lineweight"))
                    .compact(compact)
                    .child(
                        NumberField::new(
                            &self.lineweight,
                            LINEWEIGHT,
                            "Lineweight",
                            NumberText::point(),
                        )
                        .unit("mm"),
                    ),
            )
            .child(
                FormRow::new("Revision")
                    .hint("B is taken; the check takes a moment.")
                    .error(form.error("revision"))
                    .when(form.checking("revision"), |row| {
                        row.below(text::hint(Text::Checking.get()))
                    })
                    .compact(compact)
                    .child(ui::text_field(&self.revision)),
            )
            .child(
                text::row()
                    .gap(px(theme::metrics().s8))
                    .child(text::small(status).flex_1())
                    .child(
                        Button::new("form-model-reset", "Reset")
                            .ghost()
                            .disabled(!form.is_dirty() || form.busy())
                            .on_click(move |_, _, cx| reset.update(cx, |form, cx| form.reset(cx))),
                    )
                    .child(
                        Button::new("form-model-submit", "Save")
                            .primary()
                            .disabled(!form.can_submit())
                            .on_click(move |_, window, cx| {
                                submit.update(cx, |form, cx| form.submit(window, cx))
                            }),
                    ),
            );
        sample("Form model", rows)
    }

    /// Each state of a [`Loadable`] in a box of its own.
    pub fn loads() -> AnyElement {
        let list = |sheets: &Vec<&'static str>| {
            Some(
                text::column()
                    .p(px(theme::metrics().s8))
                    .children(sheets.iter().map(|sheet| text::body(*sheet)))
                    .into_any_element(),
            )
            .filter(|_| !sheets.is_empty())
        };
        let cell = |title: &'static str, view: ui::LoadView| {
            text::column()
                .gap(px(theme::metrics().s4))
                .child(text::section_label(title))
                .child(
                    ui::panel()
                        .w(px(FIELD_WIDTH))
                        .h(px(SAMPLE_HEIGHT))
                        .child(div().flex().flex_1().child(view)),
                )
        };
        let sheets = |load: Loadable<Vec<&'static str>>| load.view(list);
        let content = wrap()
            .child(cell("Loading", sheets(Loadable::Loading)))
            .child(cell(
                "Failed",
                sheets(Loadable::Failed("The server did not answer.".into()))
                    .on_retry(|_, _, _| {}),
            ))
            .child(cell(
                "Empty",
                sheets(Loadable::Ready(Vec::new())).empty(
                    EmptyState::new(Glyph::Folder, "No sheets yet")
                        .hint("Add a drawing to create the first."),
                ),
            ))
            .child(cell("Ready", sheets(Loadable::Ready(SHEETS.to_vec()))));
        sample("Loading, failed and empty", content)
    }
}
