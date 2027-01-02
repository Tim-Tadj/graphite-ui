//! Number fields, sliders, radio groups, comboboxes, colour fields and text
//! areas, with the one validation presentation they share.
use super::{FIELD_WIDTH, GalleryPage, field, sample, sample_group, wrap};
use crate::theme;
use crate::{
    self as ui, ColorPickerState, ComboboxModel, FormRow, FormSection, InputEvent, InputState,
    Menu, MenuItem, NumberField, NumberRange, NumberText, RadioGroup, Slider, SliderEvent,
    SliderState, TextareaState, text,
};
use gpui_kit::{AnyElement, Context, Entity, Hsla, ParentElement, Styled, Window, div, px, rgb};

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
const LINETYPES: [&str; 8] = [
    "Continuous",
    "Hidden",
    "Hidden2",
    "Center",
    "Center2",
    "Dashed",
    "Dashdot",
    "Phantom",
];
/// CAD colour index 1 to 9.
const INDEX_COLORS: [u32; 9] = [
    0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xffffff, 0x808080, 0xc0c0c0,
];
const PLACEHOLDER: &str = "Notes printed in the title block";
const NOTES: &str = "Issued for coordination.\nDimensions are in millimetres unless noted.\nDo not scale from this drawing.";

pub struct Inputs {
    lineweight: Entity<InputState>,
    copies: Entity<InputState>,
    small_copies: Entity<InputState>,
    preset_lineweight: Entity<InputState>,
    form_lineweight: Entity<InputState>,
    out_of_range: Entity<InputState>,
    disabled_number: Entity<InputState>,
    scale: Entity<SliderState>,
    opacity: Entity<SliderState>,
    plain: Entity<SliderState>,
    fixed: Entity<SliderState>,
    plot_area: usize,
    orientation: usize,
    linetype: Entity<ComboboxModel>,
    no_linetype: Entity<ComboboxModel>,
    form_linetype: Entity<ComboboxModel>,
    layer_color: Entity<ColorPickerState>,
    form_color: Entity<ColorPickerState>,
    notes: [Entity<TextareaState>; 3],
    empty_notes: Entity<TextareaState>,
}

impl Inputs {
    pub fn new(window: &mut Window, cx: &mut Context<GalleryPage>) -> Self {
        let lineweight = ui::number_state("0.35", LINEWEIGHT, NumberText::point(), window, cx);
        let out_of_range = ui::number_state("2.50", LINEWEIGHT, NumberText::point(), window, cx);
        let form_lineweight = ui::number_state("0.02", LINEWEIGHT, NumberText::point(), window, cx);
        for number in [&out_of_range, &form_lineweight] {
            cx.subscribe(number, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
        }
        let scale = ui::slider_state(10., 200., 5., 100., cx);
        let opacity = ui::slider_state(0., 1., 0.05, 0.6, cx);
        for slider in [&scale, &opacity] {
            cx.subscribe(slider, |_, _, _: &SliderEvent, cx| cx.notify())
                .detach();
        }
        let color = || Hsla::from(rgb(INDEX_COLORS[3]));
        let notes = [(); 3].map(|_| {
            let notes = ui::text_area_state(PLACEHOLDER, 3, window, cx);
            notes.update(cx, |notes, cx| notes.set_value(NOTES, window, cx));
            notes
        });
        Self {
            lineweight,
            copies: ui::number_state("2", COPIES, NumberText::point(), window, cx),
            small_copies: ui::number_state("12", COPIES, NumberText::point(), window, cx),
            preset_lineweight: ui::number_state(
                "0.50",
                LINEWEIGHT,
                NumberText::point(),
                window,
                cx,
            ),
            form_lineweight,
            out_of_range,
            disabled_number: ui::number_state("1.00", LINEWEIGHT, NumberText::point(), window, cx),
            scale,
            opacity,
            plain: ui::slider_state(0., 100., 1., 70., cx),
            fixed: ui::slider_state(0., 100., 1., 35., cx),
            plot_area: 1,
            orientation: 0,
            linetype: ui::combobox_state(&LINETYPES, Some(3), window, cx),
            no_linetype: ui::combobox_state(&LINETYPES, None, window, cx),
            form_linetype: ui::combobox_state(&LINETYPES, None, window, cx),
            layer_color: ui::color_state(color(), window, cx),
            form_color: ui::color_state(color(), window, cx),
            notes,
            empty_notes: ui::text_area_state(PLACEHOLDER, 3, window, cx),
        }
    }
}

impl GalleryPage {
    pub(super) fn inputs(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let inputs = &self.inputs;
        let compact = ui::is_compact(window);
        let error = |state: &Entity<InputState>| {
            LINEWEIGHT.error_in(&NumberText::point(), &state.read(cx).value())
        };
        let numbers = sample_group("Arrow keys and, with focus, the wheel step the value")
            .child(
                wrap()
                    .items_start()
                    .child(
                        NumberField::new(
                            &inputs.lineweight,
                            LINEWEIGHT,
                            "Lineweight",
                            NumberText::point(),
                        )
                        .unit("mm"),
                    )
                    .child(
                        NumberField::new(&inputs.copies, COPIES, "Copies", NumberText::point())
                            .width(80.),
                    )
                    .child(
                        NumberField::new(
                            &inputs.disabled_number,
                            LINEWEIGHT,
                            "Disabled",
                            NumberText::point(),
                        )
                        .unit("mm")
                        .disabled(true),
                    )
                    .child(
                        NumberField::new(
                            &inputs.small_copies,
                            COPIES,
                            "Small copies",
                            NumberText::point(),
                        )
                        .width(80.)
                        .small(),
                    )
                    .child({
                        let preset = inputs.preset_lineweight.clone();
                        NumberField::new(
                            &preset,
                            LINEWEIGHT,
                            "Lineweight presets",
                            NumberText::point(),
                        )
                        .width(160.)
                        .small()
                        .unit("mm")
                        .presets(move |_, _| {
                            let preset = preset.clone();
                            Menu::new().item(MenuItem::new("0.25 mm").on_click(
                                move |_, window, cx| {
                                    preset
                                        .update(cx, |state, cx| state.set_value("0.25", window, cx))
                                },
                            ))
                        })
                    }),
            )
            .child(text::section_label("Invalid, outside a form"))
            .child(ui::validated(
                NumberField::new(
                    &inputs.out_of_range,
                    LINEWEIGHT,
                    "Lineweight",
                    NumberText::point(),
                )
                .unit("mm"),
                error(&inputs.out_of_range),
            ));
        let percent = |value: f32| format!("{value:.0}%");
        let sliders = text::column()
            .gap(px(theme::metrics().s4))
            .child(Slider::new(&inputs.scale, "Linetype scale").readout(percent))
            .child(Slider::new(&inputs.opacity, "Xref fade").readout(|value| format!("{value:.2}")))
            .child(Slider::new(&inputs.plain, "No readout"))
            .child(
                Slider::new(&inputs.fixed, "Disabled")
                    .readout(percent)
                    .disabled(true),
            );
        let radios = sample_group("Vertical")
            .child(
                RadioGroup::new("plot-area", "Plot area", inputs.plot_area)
                    .option("Display")
                    .option("Extents")
                    .option("Limits")
                    .option("Window")
                    .on_change(cx.listener(|page, index: &usize, _, cx| {
                        page.inputs.plot_area = *index;
                        cx.notify();
                    })),
            )
            .child(text::section_label("Horizontal, and disabled"))
            .child(
                RadioGroup::new("orientation", "Orientation", inputs.orientation)
                    .option("Portrait")
                    .option("Landscape")
                    .horizontal()
                    .on_change(cx.listener(|page, index: &usize, _, cx| {
                        page.inputs.orientation = *index;
                        cx.notify();
                    })),
            )
            .child(
                RadioGroup::new("orientation-disabled", "Disabled", 1)
                    .option("Portrait")
                    .option("Landscape")
                    .horizontal()
                    .disabled(true),
            );
        let swatches = || INDEX_COLORS.map(|color| Hsla::from(rgb(color)));
        let pickers = sample_group("Combobox: a select that filters as you type")
            .child(
                wrap()
                    .child(self.trigger(
                        "combobox",
                        ui::combobox(&inputs.linetype, "Linetype", FIELD_WIDTH),
                    ))
                    .child(ui::combobox(
                        &inputs.no_linetype,
                        "Choose a linetype",
                        FIELD_WIDTH,
                    )),
            )
            .child(text::section_label(
                "Colour field, offering the index colours first",
            ))
            .child(wrap().child(self.trigger(
                "color-picker",
                ui::color_field(&inputs.layer_color, "Layer colour", swatches(), FIELD_WIDTH),
            )));
        let areas = wrap()
            .items_start()
            .child(field(ui::text_area(&inputs.notes[0])))
            .child(field(ui::text_area(&inputs.empty_notes)))
            .child(field(ui::text_area(&inputs.notes[1]).disabled(true)));
        let form = FormSection::new("In a form")
            .description("Every field takes its error from FormRow::error.")
            .child(
                FormRow::new("Lineweight")
                    .hint("0.05 to 2.11 mm.")
                    .fit()
                    .error(error(&inputs.form_lineweight))
                    .compact(compact)
                    .child(
                        NumberField::new(
                            &inputs.form_lineweight,
                            LINEWEIGHT,
                            "Lineweight",
                            NumberText::point(),
                        )
                        .unit("mm"),
                    ),
            )
            .child(
                FormRow::new("Linetype")
                    .fit()
                    .error(Some("Load this linetype before assigning it."))
                    .compact(compact)
                    .child(ui::combobox(
                        &inputs.form_linetype,
                        "Choose a linetype",
                        FIELD_WIDTH,
                    )),
            )
            .child(
                FormRow::new("Layer colour")
                    .fit()
                    .compact(compact)
                    .child(ui::color_field(
                        &inputs.form_color,
                        "Layer colour",
                        swatches(),
                        FIELD_WIDTH,
                    )),
            )
            .child(
                FormRow::new("Title block notes")
                    .error(Some("Notes are limited to two lines on an A4 title block."))
                    .compact(compact)
                    .child(div().flex_1().child(ui::text_area(&inputs.notes[2]))),
            );
        (
            vec![
                sample("Number field", numbers),
                sample("Slider", sliders),
                sample("Radio group", radios),
            ],
            vec![
                sample("Combobox and colour field", pickers),
                sample("Text area", areas),
                gpui_kit::IntoElement::into_any_element(form),
            ],
        )
    }
}
