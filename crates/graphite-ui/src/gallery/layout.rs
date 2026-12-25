//! Forms, typography, panels, bands and the split.
use super::{FIELD_WIDTH, GalleryPage, SAMPLE_HEIGHT, forms, sample};
use crate::theme;
use crate::{
    self as ui, ActionBar, Button, FormRow, FormSection, Glyph, IconButton, PageBar, PanelHeader,
    PathField, Segmented, SplitSizes, StatusBar, TextExt, Tone, text,
};
use gpui_kit::{AnyElement, App, Axis, IntoElement, ParentElement, Styled, Window, div, px};

impl GalleryPage {
    pub(super) fn layout(&self, window: &Window, cx: &App) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let compact = ui::is_compact(window);
        let form = FormSection::new("Form section")
            .description(
                "A titled group of label and control rows; click its header to collapse it.",
            )
            .collapsible(true)
            .child(
                FormRow::new("Run with")
                    .hint("The CAD host used for batch runs.")
                    .compact(compact)
                    .child(ui::select(&self.select, "Run with", FIELD_WIDTH)),
            )
            .child(
                FormRow::new("Output folder")
                    .compact(compact)
                    .child(PathField::new(
                        "form-path",
                        Some(r"C:\Projects\Riverside Clinic\Output".into()),
                    )),
            )
            .child(
                FormRow::new("Plot style table")
                    .hint("The CTB or STB file applied to every sheet.")
                    .error(Some("This file no longer exists. Choose another."))
                    .below(text::hint("Named plot styles need an STB file."))
                    .compact(compact)
                    .child(PathField::new(
                        "form-path-error",
                        Some(r"Z:\Standards\Plot Styles\Riverside.ctb".into()),
                    )),
            )
            .child(
                FormRow::new("Plot scale")
                    .hint("A short control keeps its width, and so does its error ring.")
                    .fit()
                    .error(Some("Fit needs a plot area of Extents or Limits."))
                    .compact(compact)
                    .child(
                        Segmented::new("form-scale", "Plot scale", 0)
                            .option("Fit")
                            .option("1:1")
                            .option("1:2"),
                    ),
            )
            .child(
                FormRow::new("Overwrite outputs")
                    .hint("Otherwise the run stops if an output exists.")
                    .compact(compact)
                    .child(ui::switch(
                        "form-switch",
                        "Overwrite outputs",
                        self.switched,
                    )),
            )
            .child(
                FormRow::new("Theme").compact(compact).child(
                    Segmented::new("form-theme", "Theme", usize::from(theme::is_dark()))
                        .option("Light")
                        .option("Dark"),
                ),
            );
        let typography = text::column()
            .gap(px(theme::metrics().s6))
            .child(text::title("Title 15 semibold"))
            .child(text::heading("Heading 13 semibold"))
            .child(text::label("Label 13 medium · Segoe UI draws it semibold"))
            .child(text::body("Body 13 regular"))
            .child(text::body("Muted body").muted())
            .child(text::small("Small 11.5 muted"))
            .child(text::section_label("Section label"))
            .child(text::mono("MONO 12  -PURGE  _ALL  *  _NO"))
            .child(text::body("0123456789  tabular").tabular())
            .child(ui::divider())
            .child(text::paragraph(
                "Paragraph text wraps across lines and is used for descriptions.",
            ))
            .child(text::hint("Hint text wraps too and sits under labels."));
        let panel = ui::panel()
            .flex_none()
            .h(px(SAMPLE_HEIGHT))
            .child(
                PanelHeader::new("Panel header")
                    .count("12")
                    .child(
                        Button::new("panel-add", "Add drawings")
                            .small()
                            .icon(Glyph::Add),
                    )
                    .child(IconButton::new("panel-folder", Glyph::FolderOpen, "Add folder").small())
                    .child(ui::v_divider())
                    .child(
                        IconButton::new("panel-remove", Glyph::Remove, "Remove selected").small(),
                    ),
            )
            .child(
                ui::panel_toolbar()
                    .child(ui::search_field(&self.search))
                    .child(
                        Button::new("toolbar-action", "Toolbar action")
                            .ghost()
                            .small(),
                    ),
            )
            .child(ui::panel_body().child(text::paragraph("Panel body with 12px padding.")));
        let bands = ui::panel()
            .flex_none()
            .child(
                PageBar::new("Page bar")
                    .leading(text::small("context"))
                    .child(
                        Button::new("bar-ghost", "Load setup")
                            .ghost()
                            .icon(Glyph::FolderOpen),
                    )
                    .child(IconButton::new(
                        "bar-icon",
                        Glyph::Tool,
                        "Execution settings",
                    )),
            )
            .child(
                ActionBar::new()
                    .leading(ui::dot(Tone::Success))
                    .leading(text::label("Ready").flex_none())
                    .leading(text::small("4 drawings · 2 scripts · 3 commands"))
                    .child(Button::new("bar-secondary", "Prepare preview"))
                    .child(
                        Button::new("bar-primary", "Run batch")
                            .primary()
                            .icon(Glyph::Run),
                    ),
            )
            .child(
                ActionBar::new()
                    .stacked(true)
                    .leading(text::label("Stacked action bar"))
                    .child(
                        Button::new("bar-stop", "Stop run")
                            .danger()
                            .icon(Glyph::Stop),
                    ),
            )
            .child(
                StatusBar::new(Tone::Warning, "Headless console · demo data")
                    .note("v0.0.0 · status bar"),
            );
        let pane = |label: &'static str| {
            ui::panel()
                .size_full()
                .items_center()
                .justify_center()
                .child(text::small(label))
                .into_any_element()
        };
        let split = div().flex_none().h(px(SAMPLE_HEIGHT)).child(ui::split(
            "gallery-split",
            Axis::Horizontal,
            &self.split,
            pane("First pane · drag the gap"),
            pane("Second pane"),
            SplitSizes {
                initial: Some(220.),
                first_min: 120.,
                second_min: 120.,
            },
        ));
        (
            vec![
                form.into_any_element(),
                self.forms.narrow(),
                self.forms.model(compact, cx),
                bands.into_any_element(),
            ],
            vec![
                panel.into_any_element(),
                sample("Typography", typography),
                split.into_any_element(),
                forms::Forms::loads(),
            ],
        )
    }
}
