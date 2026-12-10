//! Small read-only displays: shortcut hints, label/value facts and loading
//! placeholders.
use super::text::{self, TextExt};
use crate::theme::{self, Tone, palette};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::{
    AnyElement, App, Div, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, px,
};

/// `keys` in keystroke syntax (`ctrl-shift-p`) as the platform writes it
/// (`Ctrl+Shift+P`); anything else is shown as given.
pub(crate) fn key_label(keys: &str) -> SharedString {
    match crate::keymap::strokes(keys) {
        Some(strokes) => {
            let labels: Vec<_> = strokes.iter().map(Kbd::format).collect();
            labels.join(" ").into()
        }
        None => keys.to_owned().into(),
    }
}

/// A shortcut hint as key caps; separate the strokes of a chord with spaces.
pub fn kbd(keys: &str) -> Div {
    let p = palette();
    text::row()
        .flex_none()
        .gap(px(theme::metrics().s4))
        .children(keys.split_whitespace().map(|stroke| {
            text::row()
                .flex_none()
                .justify_center()
                .h(px(theme::metrics().key))
                .min_w(px(theme::metrics().key))
                .px(px(theme::metrics().s4))
                .rounded(px(theme::metrics().s4))
                .border_1()
                .border_color(p.border_strong)
                .bg(p.sunken)
                .child(text::small(key_label(stroke)).font_weight(text::MEDIUM))
        }))
}

/// Facts as rows of a label beside its value, with the labels aligned.
#[derive(IntoElement)]
pub struct KeyValue {
    label_width: f32,
    rows: Vec<(SharedString, AnyElement)>,
}

impl Default for KeyValue {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyValue {
    pub fn new() -> Self {
        Self {
            label_width: theme::metrics().fact_label,
            rows: Vec::new(),
        }
    }
    pub fn label_width(mut self, width: f32) -> Self {
        self.label_width = width;
        self
    }
    /// A plain text value.
    pub fn item(self, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        self.row(label, text::body(value).flex_1())
    }
    /// A monospaced value that wraps, such as a path.
    pub fn mono(self, label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        let value = text::hint(value).font_family(theme::mono_family());
        self.row(label, value.flex_1())
    }
    /// Any element as the value, such as a badge.
    pub fn row(mut self, label: impl Into<SharedString>, value: impl IntoElement) -> Self {
        self.rows.push((label.into(), value.into_any_element()));
        self
    }
}

impl RenderOnce for KeyValue {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let width = self.label_width;
        text::column()
            .gap(px(theme::metrics().s8))
            .children(self.rows.into_iter().map(|(label, value)| {
                text::row()
                    .items_start()
                    .gap(px(theme::metrics().s12))
                    .child(
                        text::small(label)
                            .flex_none()
                            .w(px(width))
                            .line_height(px(theme::typography().body_line)),
                    )
                    .child(value)
            }))
    }
}

/// A headline number under its label, with an optional unit, change and note.
#[derive(IntoElement)]
pub struct Stat {
    label: SharedString,
    value: SharedString,
    unit: Option<SharedString>,
    delta: Option<(SharedString, Tone)>,
    note: Option<SharedString>,
}

impl Stat {
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            unit: None,
            delta: None,
            note: None,
        }
    }
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = Some(unit.into());
        self
    }
    /// The change since the last period, coloured by whether it is good news.
    pub fn delta(mut self, delta: impl Into<SharedString>, tone: Tone) -> Self {
        self.delta = Some((delta.into(), tone));
        self
    }
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }
}

impl RenderOnce for Stat {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let delta = self.delta.map(|(delta, tone)| {
            text::small(delta)
                .font_weight(text::MEDIUM)
                .text_color(p.tone(tone).text)
                .flex_none()
                .tabular()
        });
        text::column()
            .flex_1()
            .min_w_0()
            .gap(px(theme::metrics().s2))
            .child(text::small(self.label).truncate())
            .child(
                text::row()
                    .items_baseline()
                    .gap(px(theme::metrics().s4))
                    .child(
                        text::body(self.value)
                            .text_size(px(theme::typography().stat_value))
                            .line_height(px(theme::typography().stat_line))
                            .font_weight(text::STRONG)
                            .tabular(),
                    )
                    .children(self.unit.map(text::small)),
            )
            .child(
                text::row()
                    .gap(px(theme::metrics().s6))
                    .children(delta)
                    .children(self.note.map(|note| text::small(note).faint().truncate())),
            )
    }
}

/// A pulsing block that stands in for content still loading; size it like
/// what it replaces.
pub fn skeleton() -> Skeleton {
    Skeleton::new().rounded(px(theme::metrics().radius))
}

/// A skeleton the height of a line of text.
pub fn skeleton_line(width: f32) -> Skeleton {
    skeleton()
        .w(px(width))
        .h(px(theme::metrics().skeleton_line))
}
