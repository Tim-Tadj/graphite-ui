//! Status carriers: badges, tags, banners, progress and spinners.
use super::text::{self, TextExt};
use crate::icons::{Glyph, icon, icon_at};
use crate::theme::{self, Tone, palette};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{IconNamed, Sizable, Size};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Div, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled,
    Window, div, px,
};

pub fn tone_glyph(tone: Tone) -> Glyph {
    match tone {
        Tone::Neutral | Tone::Info => Glyph::Info,
        Tone::Success => Glyph::Success,
        Tone::Warning => Glyph::Warning,
        Tone::Danger => Glyph::Failure,
    }
}

/// A status icon in its tone colour.
pub fn tone_icon(tone: Tone) -> impl IntoElement {
    icon(tone_glyph(tone), theme::metrics().icon).text_color(palette().tone(tone).solid)
}

#[derive(IntoElement)]
pub struct Badge {
    label: SharedString,
    tone: Tone,
    dot: bool,
    glyph: Option<SharedString>,
}

impl Badge {
    pub fn new(label: impl Into<SharedString>, tone: Tone) -> Self {
        Self {
            label: label.into(),
            tone,
            dot: false,
            glyph: None,
        }
    }
    pub fn dot(mut self) -> Self {
        self.dot = true;
        self
    }
    pub fn icon(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = Some(glyph.path());
        self
    }
}

impl RenderOnce for Badge {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let colors = palette().tone(self.tone);
        text::row()
            .flex_none()
            .h(px(theme::metrics().badge))
            .px(px(theme::metrics().s8))
            .gap(px(theme::metrics().s4))
            .rounded_full()
            .bg(colors.tint)
            .text_color(colors.text)
            .when(self.dot, |this| {
                this.child(
                    div()
                        .flex_none()
                        .size(px(theme::metrics().s6))
                        .rounded_full()
                        .bg(colors.solid),
                )
            })
            .children(
                self.glyph
                    .map(|path| icon_at(path, theme::metrics().badge_icon)),
            )
            .child(
                text::small(self.label)
                    .font_weight(text::MEDIUM)
                    .text_color(colors.text),
            )
    }
}

/// A neutral pill for counts beside a title.
pub fn count_badge(count: impl Into<SharedString>) -> Div {
    let p = palette();
    text::row()
        .flex_none()
        .justify_center()
        .h(px(theme::metrics().status_chip))
        .min_w(px(theme::metrics().status_chip))
        .px(px(theme::metrics().s6))
        .rounded_full()
        .bg(p.hover)
        .child(text::small(count).font_weight(text::MEDIUM).tabular())
}

/// A small outlined label, such as the script a command came from.
pub fn tag(label: impl Into<SharedString>) -> Div {
    text::row()
        .flex_none()
        .h(px(theme::metrics().status_chip))
        .px(px(theme::metrics().s6))
        .rounded(px(theme::metrics().s4))
        .border_1()
        .border_color(palette().border_strong)
        .child(text::small(label))
}

#[derive(IntoElement)]
pub struct Banner {
    tone: Tone,
    message: SharedString,
    actions: Vec<AnyElement>,
}

impl Banner {
    pub fn new(tone: Tone, message: impl Into<SharedString>) -> Self {
        Self {
            tone,
            message: message.into(),
            actions: Vec::new(),
        }
    }
}

impl ParentElement for Banner {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.actions.extend(elements);
    }
}

impl RenderOnce for Banner {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let colors = palette().tone(self.tone);
        text::row()
            .flex_none()
            .items_start()
            .px(px(theme::metrics().s12))
            .py(px(theme::metrics().s8))
            .gap(px(theme::metrics().s8))
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(colors.solid.opacity(theme::palette().alpha.tone_border))
            .bg(colors.tint)
            .child(div().flex_none().pt(px(1.)).child(tone_icon(self.tone)))
            .child(
                text::paragraph(self.message)
                    .flex_1()
                    .text_color(palette().text),
            )
            .children(self.actions)
    }
}

/// A 4px determinate bar; `fraction` is clamped to 0..=1 and `name` is what a
/// screen reader announces.
pub fn progress_bar(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    fraction: f32,
    tone: Tone,
) -> impl IntoElement {
    let color = match tone {
        Tone::Neutral => palette().accent,
        tone => palette().tone(tone).solid,
    };
    div().w_full().h(px(theme::metrics().progress_bar)).child(
        Progress::new(id)
            .accessibility_label(name)
            .value(fraction.clamp(0., 1.) * 100.)
            .color(color)
            .with_size(Size::XSmall),
    )
}

pub fn spinner() -> Spinner {
    Spinner::new()
        .color(palette().accent)
        .with_size(Size::Size(px(theme::metrics().icon_sm)))
}
