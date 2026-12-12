//! The categorical colours of each appearance, with their contrast against the
//! panel surface.
use super::sample;
use crate::theme::{self, Appearance, palette};
use crate::{TextExt, text};
use gpui_kit::{AnyElement, IntoElement, ParentElement, Styled, div, px};

const SWATCH: f32 = 48.;

fn swatches() -> AnyElement {
    let p = palette();
    text::row()
        .gap(px(theme::metrics().s12))
        .children(p.categorical.into_iter().enumerate().map(|(at, colour)| {
            text::column()
                .gap(px(theme::metrics().s4))
                .child(
                    div()
                        .size(px(SWATCH))
                        .rounded(px(theme::metrics().radius))
                        .bg(colour),
                )
                .child(
                    text::small(format!(
                        "{}  {:.1}:1",
                        at + 1,
                        theme::contrast(colour, p.surface)
                    ))
                    .muted(),
                )
                .into_any_element()
        }))
        .into_any_element()
}

pub(super) fn categorical() -> AnyElement {
    let light = theme::scope(|spec| spec.appearance = Appearance::Light, swatches);
    let dark = theme::scope(|spec| spec.appearance = Appearance::Dark, swatches);
    sample(
        "Categorical colours",
        text::column()
            .gap(px(theme::metrics().s8))
            .child(text::small("Light").muted())
            .child(light)
            .child(text::small("Dark").muted())
            .child(dark),
    )
}
