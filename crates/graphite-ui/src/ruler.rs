//! A strip of ticks along one edge of a view, measuring one axis.
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Bounds, ElementId, FontFeatures, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, ShapedLine, SharedString, StatefulInteractiveElement, Styled, TextAlign,
    TextRun, Window, canvas, div, point, px,
};
use std::sync::Arc;

/// A mark on a [`Ruler`], in pixels from its start.
#[derive(Clone, Debug, PartialEq)]
pub struct RulerTick {
    pub at: f32,
    pub label: Option<SharedString>,
    pub major: bool,
}

impl RulerTick {
    /// A full-height mark with its value beside it.
    pub fn major(at: f32, label: impl Into<SharedString>) -> Self {
        Self {
            at,
            label: Some(label.into()),
            major: true,
        }
    }
    pub fn minor(at: f32) -> Self {
        Self {
            at,
            label: None,
            major: false,
        }
    }
}

/// Ticks and labels along the top (horizontal) or left (vertical) edge of a
/// view, a marker at the pointer, a band over the selection's extent and
/// the unit at the far end. The caller places the ticks; a view binds it,
/// as `graphite-ui-canvas`'s `CanvasRuler` does.
#[derive(IntoElement)]
pub struct Ruler {
    id: ElementId,
    vertical: bool,
    ticks: Vec<RulerTick>,
    pointer: Option<f32>,
    extent: Option<(f32, f32)>,
    unit: Option<SharedString>,
    hidden: bool,
}

impl Ruler {
    fn with(id: impl Into<ElementId>, vertical: bool) -> Self {
        Self {
            id: id.into(),
            vertical,
            ticks: Vec::new(),
            pointer: None,
            extent: None,
            unit: None,
            hidden: false,
        }
    }
    /// Along the x axis, above a view.
    pub fn horizontal(id: impl Into<ElementId>) -> Self {
        Self::with(id, false)
    }
    /// Along the y axis, left of a view, with level labels.
    pub fn vertical(id: impl Into<ElementId>) -> Self {
        Self::with(id, true)
    }
    pub fn ticks(mut self, ticks: impl IntoIterator<Item = RulerTick>) -> Self {
        self.ticks.extend(ticks);
        self
    }
    /// Marks the pointer, in pixels from the start.
    pub fn pointer(mut self, at: f32) -> Self {
        self.pointer = Some(at);
        self
    }
    /// Shades `from..to` pixels, such as the selection's extent.
    pub fn extent(mut self, from: f32, to: f32) -> Self {
        self.extent = Some((from.min(to), from.max(to)));
        self
    }
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }
    /// Keeps the strip but shows nothing on it, as while a view is rotated.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }
}

/// `text` in the ruler's label style.
fn shape(text: SharedString, window: &Window) -> ShapedLine {
    let style = window.text_style();
    let mut font = style.font();
    font.features = FontFeatures(Arc::new(vec![("tnum".into(), 1)]));
    let run = TextRun {
        len: text.len(),
        font,
        color: palette().muted,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text, px(theme::typography().small), &[run], None)
}

/// Labels beside their ticks, leaving out any that would touch an earlier
/// one, the unit at the far end or the end itself.
fn place_labels(
    labels: Vec<(f32, SharedString)>,
    unit: Option<f32>,
    vertical: bool,
    bounds: Bounds<Pixels>,
    window: &Window,
) -> Vec<(gpui_kit::Point<Pixels>, ShapedLine)> {
    let (m, t) = (theme::metrics(), theme::typography());
    let length = f32::from(if vertical {
        bounds.size.height
    } else {
        bounds.size.width
    });
    let lines: Vec<_> = labels
        .into_iter()
        .map(|(at, label)| (at, shape(label, window)))
        .collect();
    let spans: Vec<(f32, f32)> = lines
        .iter()
        .map(|(at, line)| {
            let start = if vertical { *at } else { at + m.s2 };
            let along = if vertical {
                t.small_line
            } else {
                f32::from(line.width)
            };
            (start, start + along)
        })
        .collect();
    let keep = fitting(&spans, length - unit.unwrap_or(0.), m.s2);
    lines
        .into_iter()
        .zip(spans)
        .zip(keep)
        .filter(|(_, keep)| *keep)
        .map(|(((_, line), (start, _)), _)| {
            let origin = if vertical {
                let right = bounds.size.width - px(m.s4) - line.width;
                point(right, px(start + t.ink_lift))
            } else {
                point(px(start), px(t.ink_lift))
            };
            (bounds.origin + origin, line)
        })
        .collect()
}

/// Which `spans` (start, end along the ruler) to keep, in order of start:
/// each a `gap` clear of the last kept one and ending before `end`.
fn fitting(spans: &[(f32, f32)], end: f32, gap: f32) -> Vec<bool> {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by(|a, b| spans[*a].0.total_cmp(&spans[*b].0));
    let mut keep = vec![false; spans.len()];
    let mut free = f32::NEG_INFINITY;
    for i in order {
        let (start, stop) = spans[i];
        if start >= free && stop <= end && start >= 0. {
            keep[i] = true;
            free = stop + gap;
        }
    }
    keep
}

impl RenderOnce for Ruler {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let (p, m, t) = (palette(), theme::metrics(), theme::typography());
        let vertical = self.vertical;
        // A span along the ruler, `length` pixels across it from its inner edge.
        let span = move |at: f32, along: f32, across: Option<f32>| {
            let place = div().absolute();
            if vertical {
                let place = place.top(px(at)).h(px(along)).right_0();
                match across {
                    Some(w) => place.w(px(w)),
                    None => place.left_0(),
                }
            } else {
                let place = place.left(px(at)).w(px(along)).bottom_0();
                match across {
                    Some(h) => place.h(px(h)),
                    None => place.top_0(),
                }
            }
        };
        let root = div()
            .id(self.id)
            .role(Role::Group)
            .relative()
            .flex_none()
            .overflow_hidden()
            .bg(p.surface)
            .border_color(p.border)
            .map(|root| {
                if vertical {
                    root.h_full().w(px(m.ruler_wide)).border_r_1()
                } else {
                    root.w_full().h(px(m.ruler)).border_b_1()
                }
            });
        if self.hidden {
            return root;
        }
        let unit_size = self.unit.as_ref().map(|unit| {
            let width = f32::from(shape(unit.clone(), window).width);
            if vertical {
                t.small_line
            } else {
                width + 2. * m.s4
            }
        });
        let labels: Vec<(f32, SharedString)> = self
            .ticks
            .iter()
            .filter_map(|tick| Some((tick.at, tick.label.clone()?)))
            .collect();
        let labels = canvas(
            move |bounds, window, _| place_labels(labels, unit_size, vertical, bounds, window),
            move |_, placed, window, cx| {
                for (origin, line) in placed {
                    line.paint(origin, px(t.small_line), TextAlign::Left, None, window, cx)
                        .ok();
                }
            },
        )
        .absolute()
        .size_full();
        let unit = self.unit.map(|unit| {
            let text = text::small(unit).whitespace_nowrap();
            let corner = div().absolute().bg(p.surface).px(px(m.s4)).child(text);
            if vertical {
                corner.bottom_0().left_0().right_0()
            } else {
                corner.top_0().bottom_0().right_0()
            }
        });
        root.children(
            self.extent
                .map(|(from, to)| span(from, to - from, None).bg(p.selected)),
        )
        .children(self.ticks.iter().map(|tick| {
            let across = (!tick.major).then_some(m.ruler_tick);
            let color = if tick.major {
                p.border_strong
            } else {
                p.border
            };
            span(tick.at, 1., across).bg(color)
        }))
        .child(labels)
        .children(self.pointer.map(|at| span(at, 1., None).bg(p.accent)))
        .children(unit)
    }
}

#[cfg(test)]
mod tests {
    use super::fitting;

    #[test]
    fn labels_never_touch_each_other_the_unit_or_the_end() {
        // (spans, end, then which are kept)
        type Case<'a> = (&'a [(f32, f32)], f32, &'a [bool]);
        let cases: [Case; 4] = [
            (&[(0., 10.), (20., 30.)], 100., &[true, true]),
            (
                &[(0., 10.), (11., 21.), (30., 40.)],
                100.,
                &[true, false, true],
            ),
            (&[(80., 96.), (60., 70.)], 90., &[false, true]),
            (&[(-5., 5.), (10., 20.)], 100., &[false, true]),
        ];
        for (i, (spans, end, kept)) in cases.into_iter().enumerate() {
            assert_eq!(fitting(spans, end, 4.), kept, "case {i}");
        }
    }
}
