//! A strip of ticks along one edge of a view, measuring one axis.
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, Div, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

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

impl RenderOnce for Ruler {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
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
        let label = move |at: f32, label: SharedString| -> Div {
            let text = text::small(label).tabular().whitespace_nowrap();
            if vertical {
                div().absolute().top(px(at)).right(px(m.s4)).child(text)
            } else {
                div().absolute().left(px(at + m.s2)).top_0().child(text)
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
        .children(
            self.ticks
                .into_iter()
                .filter_map(|tick| Some(label(tick.at, tick.label?))),
        )
        .children(self.pointer.map(|at| span(at, 1., None).bg(p.accent)))
        .children(unit)
    }
}
