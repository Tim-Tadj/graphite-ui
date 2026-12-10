//! Rulers along the edges of a view: ticks, the pointer, the selection's
//! extent and the unit.
use super::{GalleryPage, sample};
use crate::theme::{self, palette};
use crate::{Ruler, RulerTick, text};
use gpui_kit::{AnyElement, IntoElement, ParentElement, Styled, div, px};

const LENGTH: f32 = 360.;
const STEP: f32 = 40.;

/// Every `STEP` pixels a labelled tick of `per` units, with four minor ones between.
fn ticks(per: f32) -> Vec<RulerTick> {
    let count = (LENGTH / STEP * 5.) as usize;
    (0..=count)
        .map(|i| {
            let at = i as f32 * STEP / 5.;
            if i % 5 == 0 {
                RulerTick::major(at, format!("{}", (i / 5) as f32 * per))
            } else {
                RulerTick::minor(at)
            }
        })
        .collect()
}

impl GalleryPage {
    pub(super) fn rulers(&self) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let (p, m) = (palette(), theme::metrics());
        let framed = div()
            .w(px(LENGTH + m.ruler_wide))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .child(
                        div()
                            .flex_none()
                            .w(px(m.ruler_wide))
                            .h(px(m.ruler))
                            .bg(p.surface),
                    )
                    .child(
                        Ruler::horizontal("ruler-x")
                            .ticks(ticks(50.))
                            .pointer(132.)
                            .extent(80., 200.)
                            .unit("mm"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .h(px(240.))
                    .child(
                        Ruler::vertical("ruler-y")
                            .ticks(ticks(10.))
                            .pointer(96.)
                            .unit("kPa"),
                    )
                    .child(div().flex_1().h_full().bg(p.sunken)),
            );
        let plain = text::column()
            .gap(px(m.s8))
            .child(text::small("Ticks only"))
            .child(
                div()
                    .w(px(LENGTH))
                    .child(Ruler::horizontal("ruler-plain").ticks(ticks(1.))),
            )
            .child(text::small("Hidden while the view is rotated"))
            .child(
                div().w(px(LENGTH)).child(
                    Ruler::horizontal("ruler-hidden")
                        .ticks(ticks(1.))
                        .hidden(true),
                ),
            );
        (
            vec![sample("Rulers around a view", framed)],
            vec![sample("States", plain.into_any_element())],
        )
    }
}
