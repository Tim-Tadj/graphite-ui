//! Buttons, choices, fields and toggles.
use super::{FIELD_WIDTH, GalleryPage, VARIANTS, field, sample, sample_group, wrap};
use crate::theme;
use crate::{
    self as ui, Button, Glyph, IconButton, PathField, Segmented, StatusItem, Tabs, TextExt, text,
};
use gpui_kit::{AnyElement, Context, ParentElement, Styled, div, px};

impl GalleryPage {
    pub(super) fn controls(&self, cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let pick = cx.listener(|this, index: &usize, _, cx| {
            this.choice = *index;
            cx.notify();
        });
        let buttons = |small: bool| {
            let sized = move |button: Button| if small { button.small() } else { button };
            sample_group(if small { "Small" } else { "Medium" })
                .child(wrap().children(VARIANTS.map(|(variant, label)| {
                    sized(Button::new(
                        ("button", variant as usize + 10 * usize::from(small)),
                        label,
                    ))
                    .variant(variant)
                })))
                .child(wrap().children(VARIANTS.map(|(variant, label)| {
                    sized(Button::new(
                        ("icon", variant as usize + 10 * usize::from(small)),
                        label,
                    ))
                    .variant(variant)
                    .icon(Glyph::Add)
                })))
                .child(
                    wrap()
                        .child(
                            sized(Button::new(("selected", usize::from(small)), "Selected"))
                                .selected(true),
                        )
                        .child(
                            sized(Button::new(
                                ("ghost-selected", usize::from(small)),
                                "Ghost selected",
                            ))
                            .ghost()
                            .selected(true),
                        )
                        .children(VARIANTS.map(|(variant, label)| {
                            sized(Button::new(
                                ("disabled", variant as usize + 10 * usize::from(small)),
                                label,
                            ))
                            .variant(variant)
                            .disabled(true)
                        })),
                )
        };
        let icon_buttons = wrap()
            .child(IconButton::new("ib-ghost", Glyph::Edit, "Ghost"))
            .child(IconButton::new("ib-secondary", Glyph::Add, "Secondary").secondary())
            .child(IconButton::new("ib-selected", Glyph::Settings, "Selected").selected(true))
            .child(IconButton::new("ib-disabled", Glyph::Remove, "Disabled").disabled(true))
            .child(ui::v_divider())
            .child(IconButton::new("ibs-ghost", Glyph::Edit, "Small ghost").small())
            .child(
                IconButton::new("ibs-secondary", Glyph::Add, "Small secondary")
                    .secondary()
                    .small(),
            )
            .child(
                IconButton::new("ibs-selected", Glyph::MoveUp, "Small selected")
                    .small()
                    .selected(true),
            )
            .child(
                IconButton::new("ibs-disabled", Glyph::Remove, "Small disabled")
                    .small()
                    .disabled(true),
            );
        let status_items = wrap()
            .child(StatusItem::new("si-text", "1:100").icon(Glyph::Ruler))
            .child(
                StatusItem::new("si-icon", "Previous page")
                    .icon(Glyph::ChevronLeft)
                    .icon_only(),
            )
            .child(StatusItem::new("si-selected", "Fit width").selected(true))
            .child(StatusItem::new("si-disabled", "87%").disabled(true));
        let choices = sample_group("Segmented")
            .child(
                wrap()
                    .child(
                        Segmented::new("seg-plain", "Output mode", self.choice.min(1))
                            .option("Copies")
                            .option("In place")
                            .on_change(pick),
                    )
                    .child(
                        Segmented::new("seg-icons", "View", 1)
                            .icon_option(Glyph::Folder, "Batch")
                            .icon_option(Glyph::Reload, "Workflows")
                            .icon_option(Glyph::Calendar, "History"),
                    )
                    .child(
                        Segmented::new("seg-disabled", "Disabled", 0)
                            .option("All")
                            .option("Needs attention")
                            .disabled(true),
                    ),
            )
            .child(text::section_label("Tabs"))
            .child(
                div()
                    .flex()
                    .h(px(theme::metrics().panel_header))
                    .border_b_1()
                    .border_color(theme::palette().border)
                    .child(
                        Tabs::new("tabs-sample", "Sample tabs", self.choice)
                            .icon_option(Glyph::Folder, "Batch")
                            .icon_option(Glyph::Reload, "Workflows")
                            .option("History")
                            .on_change(cx.listener(|this, index: &usize, _, cx| {
                                this.choice = *index;
                                cx.notify();
                            })),
                    )
                    .child(ui::spacer())
                    .child(
                        Tabs::new("tabs-disabled", "Disabled tabs", 0)
                            .option("Runs")
                            .option("Drawing issues")
                            .disabled(true),
                    ),
            );
        let fields =
            sample_group("Text and search")
                .child(
                    wrap()
                        .child(field(ui::text_field(&self.empty_text)))
                        .child(field(ui::text_field(&self.filled_text)))
                        .child(field(ui::text_field(&self.disabled_text).disabled(true))),
                )
                .child(
                    wrap()
                        .child(field(ui::search_field(&self.search)))
                        .child(field(ui::search_field(&self.filled_search))),
                )
                .child(text::section_label("Select"))
                .child(wrap().child(
                    self.trigger("select", ui::select(&self.select, "Run with", FIELD_WIDTH)),
                ))
                .child(text::section_label("Path"))
                .child(PathField::new(
                    "path-set",
                    Some(r"C:\Projects\Riverside Clinic\Output".into()),
                ))
                .child(
                    PathField::new("path-empty", None)
                        .placeholder("Choose an output folder")
                        .action("Choose folder"),
                )
                .child(
                    PathField::new("path-disabled", Some("Example: Floor Plan.dwg".into()))
                        .glyph(Glyph::Preview)
                        .disabled(true),
                );
        let toggles = sample_group("Checkbox")
            .child(
                wrap()
                    .gap(px(theme::metrics().s16))
                    .child(
                        ui::checkbox("check", "Overwrite existing", self.checked).on_click(
                            cx.listener(|this, checked: &bool, _, cx| {
                                this.checked = *checked;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(ui::checkbox("check-off", "Unchecked", false))
                    .child(ui::checkbox("check-disabled", "Disabled", true).disabled(true))
                    .child(
                        ui::checkbox("check-disabled-off", "Disabled off", false).disabled(true),
                    ),
            )
            .child(text::section_label("Switch"))
            .child(
                wrap()
                    .gap(px(theme::metrics().s16))
                    .child(
                        ui::switch("switch", "Remove content outside viewports", self.switched)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.switched = *checked;
                                cx.notify();
                            })),
                    )
                    .child(ui::switch("switch-off", "Off", false))
                    .child(ui::switch("switch-disabled", "Disabled", true).disabled(true))
                    .child(ui::switch("switch-disabled-off", "Disabled off", false).disabled(true)),
            );
        let glyphs = wrap().gap(px(theme::metrics().s12)).children(
            Glyph::ALL
                .iter()
                .map(|glyph| ui::icon(*glyph, theme::metrics().icon).muted()),
        );
        (
            vec![
                sample("Buttons", buttons(false).child(buttons(true))),
                sample("Icon buttons", icon_buttons),
                sample("Status items", status_items),
                sample("Checkbox and switch", toggles),
                sample("Icon vocabulary", glyphs),
            ],
            vec![
                sample("Segmented and tabs", choices),
                sample("Fields", fields),
            ],
        )
    }
}
