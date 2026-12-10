//! Shortcut hints, label/value facts and loading placeholders.
use super::{GalleryPage, sample, sample_group, wrap};
use crate::theme;
use crate::{self as ui, Badge, KeyValue, PanelHeader, Tone, text};
use gpui_kit::{AnyElement, IntoElement, ParentElement, Styled, div, px};

const SHORTCUTS: [(&str, &str); 5] = [
    ("Run the batch", "f5"),
    ("Find a drawing", "ctrl-f"),
    ("Command palette", "ctrl-shift-p"),
    ("Rename", "f2"),
    ("Save all, then close", "ctrl-k ctrl-w"),
];
const LOADING_ROWS: [f32; 4] = [220., 180., 240., 160.];

impl GalleryPage {
    pub(super) fn facts(&self) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let keys = sample_group("One stroke, modifiers, and a chord")
            .child(
                wrap()
                    .gap(px(theme::metrics().s12))
                    .child(ui::kbd("enter"))
                    .child(ui::kbd("escape"))
                    .child(ui::kbd("ctrl-s"))
                    .child(ui::kbd("ctrl-shift-p"))
                    .child(ui::kbd("alt-up"))
                    .child(ui::kbd("ctrl-k ctrl-w")),
            )
            .child(text::section_label("Beside what they do"))
            .child(
                text::column()
                    .gap(px(theme::metrics().s6))
                    .children(SHORTCUTS.map(|(action, keys)| {
                        text::row()
                            .child(text::body(action).flex_1())
                            .child(ui::kbd(keys))
                    })),
            );
        let drawing = KeyValue::new()
            .item("Sheet", "A-101 Ground Floor Plan")
            .row("Status", Badge::new("Issued for coordination", Tone::Info))
            .item("Revision", "C · 02 Dec 2026")
            .item("Scale", "1:100 at A1")
            .item("Layers", "42, 3 frozen")
            .mono(
                "Path",
                r"C:\Projects\Riverside Clinic\Sheets\A-101 Ground Floor Plan.dwg",
            );
        let run = KeyValue::new()
            .label_width(140.)
            .item("Drawings processed", "128")
            .row("Result", Badge::new("2 failed", Tone::Danger).dot())
            .item("Elapsed", "4 min 12 s")
            .item("Host", "Headless console");
        let rows = ui::panel()
            .flex_none()
            .child(PanelHeader::new("Drawings · loading"))
            .children(LOADING_ROWS.map(|width| {
                text::row()
                    .h(px(theme::metrics().row))
                    .px(px(theme::metrics().s12))
                    .gap(px(theme::metrics().s8))
                    .child(ui::skeleton().flex_none().size(px(theme::metrics().icon)))
                    .child(ui::skeleton_line(width))
                    .child(ui::spacer())
                    .child(ui::skeleton_line(48.))
            }));
        let blocks = sample_group("Blocks sized like what they stand in for")
            .child(
                text::row()
                    .items_start()
                    .gap(px(theme::metrics().s12))
                    .child(ui::skeleton().flex_none().w(px(120.)).h(px(84.)))
                    .child(
                        text::column()
                            .flex_1()
                            .gap(px(theme::metrics().s8))
                            .pt(px(theme::metrics().s4))
                            .child(ui::skeleton_line(180.))
                            .child(ui::skeleton_line(260.))
                            .child(ui::skeleton_line(120.)),
                    ),
            )
            .child(text::section_label("A control and a button"))
            .child(
                text::row()
                    .gap(px(theme::metrics().s8))
                    .child(ui::skeleton().w(px(240.)).h(px(theme::metrics().control)))
                    .child(ui::skeleton().w(px(88.)).h(px(theme::metrics().control))),
            );
        (
            vec![
                sample("Shortcut hints", keys),
                sample(
                    "Facts",
                    sample_group("Labels share one column; a value is text or any element")
                        .child(drawing)
                        .child(div().h(px(theme::metrics().s4)))
                        .child(text::section_label("A wider label column"))
                        .child(run),
                ),
            ],
            vec![rows.into_any_element(), sample("Skeleton", blocks)],
        )
    }
}
