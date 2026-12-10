//! Events down a line, newest where the caller puts it, each with its time,
//! a tone and what happened.
use crate::ids::part_id;
use crate::text::{self, TextExt};
use crate::theme::{self, Tone, palette};
use crate::{Glyph, icon};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

/// One entry of a [`Timeline`].
pub struct TimelineEvent {
    time: SharedString,
    title: SharedString,
    body: Option<AnyElement>,
    tone: Tone,
    glyph: Option<Glyph>,
}

impl TimelineEvent {
    pub fn new(time: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            time: time.into(),
            title: title.into(),
            body: None,
            tone: Tone::Neutral,
            glyph: None,
        }
    }
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
    /// An icon in the marker in place of the dot.
    pub fn glyph(mut self, glyph: Glyph) -> Self {
        self.glyph = Some(glyph);
        self
    }
    /// Wrapping detail text under the title.
    pub fn detail(self, detail: impl Into<SharedString>) -> Self {
        self.body(text::hint(detail))
    }
    /// Any element under the title.
    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }
}

/// Events in the order given, joined by a hairline.
#[derive(IntoElement)]
pub struct Timeline {
    id: ElementId,
    name: SharedString,
    time_width: f32,
    events: Vec<TimelineEvent>,
}

impl Timeline {
    pub fn new(id: impl Into<ElementId>, name: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            time_width: theme::metrics().fact_label,
            events: Vec::new(),
        }
    }
    /// The width of the column of times.
    pub fn time_width(mut self, width: f32) -> Self {
        self.time_width = width;
        self
    }
    pub fn event(mut self, event: TimelineEvent) -> Self {
        self.events.push(event);
        self
    }
    pub fn events(mut self, events: impl IntoIterator<Item = TimelineEvent>) -> Self {
        self.events.extend(events);
        self
    }
}

impl RenderOnce for Timeline {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let m = theme::metrics();
        let last = self.events.len().saturating_sub(1);
        let marker = m.icon_md;
        div()
            .id(self.id.clone())
            .role(Role::List)
            .aria_label(self.name)
            .flex()
            .flex_col()
            .children(self.events.into_iter().enumerate().map(|(at, event)| {
                let tone = p.tone(event.tone);
                let color = match event.tone {
                    Tone::Neutral => p.faint,
                    _ => tone.solid,
                };
                let mark = match event.glyph {
                    Some(glyph) => icon(glyph, m.icon_sm).text_color(color).into_any_element(),
                    None => text::dot(event.tone).bg(color).into_any_element(),
                };
                div()
                    .id(part_id(&self.id, at))
                    .role(Role::ListItem)
                    .aria_label(format!("{}: {}", event.time, event.title))
                    .flex()
                    .gap(px(m.s8))
                    .child(
                        text::small(event.time)
                            .flex_none()
                            .w(px(self.time_width))
                            .text_right()
                            .tabular()
                            .line_height(px(marker)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_center()
                            .w(px(marker))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(marker))
                                    .child(mark),
                            )
                            .when(at != last, |this| {
                                this.child(div().flex_1().w(px(1.)).bg(p.border))
                            }),
                    )
                    .child(
                        text::column()
                            .flex_1()
                            .gap(px(m.s2))
                            .pb(px(if at == last { 0. } else { m.s12 }))
                            .child(text::label(event.title).line_height(px(marker)))
                            .children(event.body),
                    )
            }))
    }
}
