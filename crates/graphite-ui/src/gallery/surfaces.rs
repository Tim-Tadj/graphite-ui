//! Popovers, confirmations and the side sheet.
use super::overlays::confirmed_notice;
use super::{FIELD_WIDTH, GalleryPage, sample, sample_group, wrap};
use crate::{
    self as ui, Badge, Button, FormRow, Glyph, IconButton, KeyValue, MessageBox, Sheet, Tone, text,
};
use gpui_kit::{Anchor, AnyElement, App, Context, IntoElement, ParentElement, Styled, Window, px};

const POPOVER: f32 = 280.;
const FILTERS: [(&str, bool); 4] = [
    ("Architectural", true),
    ("Structural", true),
    ("Mechanical", false),
    ("Electrical", false),
];

fn filter_popover(id: &'static str, trigger: Button, anchor: Anchor) -> impl IntoElement {
    ui::popover(id, trigger)
        .anchor(anchor)
        .w(px(POPOVER))
        .child(text::heading("Show disciplines"))
        .children(
            FILTERS.iter().enumerate().map(|(index, (name, on))| {
                ui::checkbox((id, index), *name, *on).into_any_element()
            }),
        )
        .child(text::hint(
            "Frozen layers stay hidden whatever is ticked here.",
        ))
}

pub(super) fn properties(_: &mut Window, _: &mut App) -> Sheet {
    Sheet::new("A-101 Ground Floor Plan")
        .subtitle(r"C:\Projects\Riverside Clinic\Sheets")
        .child(
            KeyValue::new()
                .row("Status", Badge::new("Issued for coordination", Tone::Info))
                .item("Revision", "C · 02 Dec 2026")
                .item("Scale", "1:100 at A1")
                .item("Drawn by", "M. Okafor")
                .mono("Plot style", "Riverside monochrome.ctb"),
        )
        .child(ui::divider())
        .child(FormRow::new("Batch").compact(true).child(ui::switch(
            "sheet-include",
            "Include in batch",
            true,
        )))
        .child(
            FormRow::new("Plot to")
                .compact(true)
                .child(ui::PathField::new(
                    "sheet-path",
                    Some(r"Output\A-101.pdf".into()),
                )),
        )
        .action(
            Button::new("sheet-cancel", "Close").on_click(|_, window, cx| {
                ui::close_sheet(window, cx);
            }),
        )
        .action(
            Button::new("sheet-apply", "Apply")
                .primary()
                .on_click(|_, window, cx| {
                    ui::close_sheet(window, cx);
                    ui::notify(Tone::Success, "Sheet properties applied.", window, cx);
                }),
        )
}

pub(super) fn delete_layer() -> MessageBox {
    ui::confirm(
        "Delete layer A-FURN?",
        "37 objects on this layer are deleted with it. This cannot be undone once the drawing is saved.",
    )
    .tone(Tone::Danger)
    .confirm_label("Delete layer")
    .cancel_label("Keep layer")
    .on_result(confirmed_notice("Deleted layer A-FURN."))
}

impl GalleryPage {
    pub(super) fn surfaces(&self, _: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let popovers = sample_group("The trigger stays selected while its popover is open").child(
            wrap()
                .child(self.trigger(
                    "popover",
                    filter_popover(
                        "popover-start",
                        Button::new("popover-start-trigger", "Filter").icon(Glyph::Search),
                        Anchor::TopLeft,
                    ),
                ))
                .child(filter_popover(
                    "popover-end",
                    Button::new("popover-end-trigger", "Aligned to the end"),
                    Anchor::TopRight,
                ))
                .child(
                    ui::popover(
                        "popover-info",
                        IconButton::new("popover-info-trigger", Glyph::Info, "About plot scale"),
                    )
                    .w(px(FIELD_WIDTH))
                    .child(text::paragraph(
                        "Fit scales each sheet to its paper; 1:1 plots model units as millimetres.",
                    )),
                ),
        );
        let confirm = |id: &'static str, label: &'static str, dialog: fn() -> MessageBox| {
            Button::new(id, label).on_click(move |_, window, cx| dialog().open(window, cx))
        };
        let confirms = sample_group("Title, message, tone and the two labels").child(
            wrap()
                .child(confirm("confirm-danger", "Delete layer…", delete_layer))
                .child(confirm("confirm-warning", "Run in place…", || {
                    ui::confirm(
                        "Run on the original drawings?",
                        "In place: changes are saved to the 4 selected drawings, not to copies.",
                    )
                    .tone(Tone::Warning)
                    .confirm_label("Run in place")
                }))
                .child(confirm("confirm-neutral", "Reset columns…", || {
                    ui::confirm(
                        "Reset column widths?",
                        "Every table returns to its default column widths and order.",
                    )
                    .confirm_label("Reset")
                })),
        );
        let sheets = sample_group("A drawer for details that should not cover the page").child(
            wrap().child(Button::new("open-sheet", "Sheet properties").on_click(
                |_, window, cx| {
                    ui::open_sheet(properties, window, cx);
                },
            )),
        );
        (
            vec![sample("Popover", popovers), sample("Sheet", sheets)],
            vec![sample("Confirm", confirms)],
        )
    }
}
