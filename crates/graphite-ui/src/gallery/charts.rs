//! Stat tiles and Kit's charts drawn in the Graphite palette.
use super::{GalleryPage, sample, sample_group};
use crate::chart::{BarChart, LineChart};
use crate::theme::{self, palette};
use crate::{self as ui, PanelHeader, Stat, Tone, text};
use gpui_kit::{AnyElement, IntoElement, ParentElement, SharedString, Styled, div, px};

const CHART: f32 = 180.;
/// Day, drawings processed, seconds per drawing.
const WEEK: [(&str, f64, f64); 7] = [
    ("Mon", 184., 6.4),
    ("Tue", 212., 6.1),
    ("Wed", 96., 7.8),
    ("Thu", 248., 5.9),
    ("Fri", 231., 5.2),
    ("Sat", 12., 5.4),
    ("Sun", 0., 0.),
];

impl GalleryPage {
    pub(super) fn charts(&self) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let p = palette();
        let day = |day: &(&'static str, f64, f64)| SharedString::from(day.0);
        let stats = ui::panel()
            .flex_none()
            .child(PanelHeader::new("Stat tiles"))
            .child(
                ui::panel_body().child(
                    text::row()
                        .items_start()
                        .gap(px(theme::metrics().s16))
                        .child(
                            Stat::new("Processed", "983")
                                .delta("+12%", Tone::Success)
                                .note("this week"),
                        )
                        .child(ui::v_divider())
                        .child(
                            Stat::new("Per drawing", "6.1")
                                .unit("s")
                                .delta("−0.4 s", Tone::Success)
                                .note("median"),
                        )
                        .child(ui::v_divider())
                        .child(
                            Stat::new("Failed", "7")
                                .delta("+3", Tone::Danger)
                                .note("5 missing xrefs"),
                        )
                        .child(ui::v_divider())
                        .child(Stat::new("Presets", "14")),
                ),
            );
        let bars = sample_group("Drawings processed each day").child(
            div().h(px(CHART)).child(
                BarChart::new(WEEK)
                    .band(day)
                    .value(|day| day.1)
                    .fill(move |_, _, _, _| p.accent),
            ),
        );
        let line = sample_group("Seconds per drawing").child(
            div().h(px(CHART)).child(
                LineChart::new(WEEK.into_iter().take(6))
                    .x(day)
                    .y(|day| day.2)
                    .stroke(p.accent)
                    .dot(),
            ),
        );
        (
            vec![stats.into_any_element(), sample("Bar chart", bars)],
            vec![sample("Line chart", line)],
        )
    }
}
