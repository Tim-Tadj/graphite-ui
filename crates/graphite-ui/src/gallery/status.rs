//! Badges, progress, banners, the empty state and the log view.
use super::{GalleryPage, SAMPLE_HEIGHT, TONES, sample, sample_group, wrap};
use crate::theme;
use crate::{
    self as ui, Badge, Banner, Button, EmptyState, Glyph, LogView, PanelHeader, Tone, text,
};
use gpui_kit::{AnyElement, IntoElement, ParentElement, Styled, px};

impl GalleryPage {
    pub(super) fn status(&self) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let badges = sample_group("Badges")
            .child(wrap().children(TONES.map(|(tone, label)| Badge::new(label, tone))))
            .child(wrap().children(TONES.map(|(tone, label)| Badge::new(label, tone).dot())))
            .child(wrap().children(
                TONES.map(|(tone, label)| Badge::new(label, tone).icon(ui::tone_glyph(tone))),
            ))
            .child(text::section_label(
                "Count badges, tags, dots and tone icons",
            ))
            .child(
                wrap()
                    .child(ui::count_badge("4"))
                    .child(ui::count_badge("128"))
                    .child(ui::count_badge("3 rows"))
                    .child(ui::tag("layer-report.lsp"))
                    .child(ui::tag("Bundled"))
                    .children(TONES.map(|(tone, _)| ui::dot(tone)))
                    .children(TONES.map(|(tone, _)| ui::tone_icon(tone).into_any_element())),
            );
        let progress = sample_group("Progress")
            .children(TONES.iter().enumerate().map(|(index, (tone, label))| {
                text::row()
                    .gap(px(theme::metrics().s12))
                    .child(text::small(*label).w(px(60.)))
                    .child(ui::progress_bar(
                        ("progress", index),
                        *label,
                        0.2 * (index + 1) as f32,
                        *tone,
                    ))
            }))
            .child(
                text::row()
                    .gap(px(theme::metrics().s8))
                    .child(ui::spinner())
                    .child(text::body("Running · 1 of 4")),
            );
        let banners = text::column()
            .gap(px(theme::metrics().s8))
            .child(Banner::new(
                Tone::Info,
                "Scripts load top to bottom before the command sequence runs.",
            ))
            .child(Banner::new(Tone::Success, "All 4 drawings completed."))
            .child(
                Banner::new(
                    Tone::Warning,
                    "In place: changes are saved to the original drawings.",
                )
                .child(Button::new("banner-action", "Use copies").small()),
            )
            .child(Banner::new(
                Tone::Danger,
                "A-102 Reflected Ceiling.dwg failed. Later drawings were not run.",
            ));
        let empty = EmptyState::new(Glyph::Empty, "No drawings selected")
            .hint("Add DWG files or a folder to build this batch.")
            .action(Button::new("empty-action", "Add drawings").icon(Glyph::Add));
        let log = LogView::new("gallery-log")
            .line(Tone::Neutral, "10:24:01  Opened example drawing")
            .lines([
                "10:24:02  Warning: layer not found",
                "10:24:03  Drawing completed",
                "10:24:04  Error: command failed",
            ]);
        (
            vec![
                sample("Badges and tags", badges),
                sample("Progress and spinner", progress),
                sample("Banners", banners),
            ],
            vec![
                ui::panel()
                    .flex_none()
                    .h(px(SAMPLE_HEIGHT))
                    .child(PanelHeader::new("Empty state"))
                    .child(empty)
                    .into_any_element(),
                sample(
                    "Log view",
                    text::column()
                        .h(px(SAMPLE_HEIGHT - theme::metrics().panel_header))
                        .child(log),
                ),
            ],
        )
    }
}
