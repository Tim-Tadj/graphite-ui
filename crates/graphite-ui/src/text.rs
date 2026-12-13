//! Typography and small layout helpers shared by every component and page.
use crate::theme::{self, palette};
use gpui_kit::{
    Div, FontFeatures, FontWeight, HighlightStyle, IntoElement, ParentElement, SharedString,
    Styled, StyledText, div, px,
};
use std::ops::Range;
use std::sync::Arc;

pub const MEDIUM: FontWeight = FontWeight::MEDIUM;
pub const STRONG: FontWeight = FontWeight::SEMIBOLD;

/// `text` with Windows verbatim path prefixes removed, for display only.
pub fn display_text(text: &str) -> String {
    text.replace(r"\\?\UNC\", r"\\").replace(r"\\?\", "")
}

fn line(text: impl IntoElement, size: f32, height: f32) -> Div {
    div()
        .min_w_0()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(size))
        .line_height(px(height))
        .relative()
        .top(px(theme::typography().ink_lift))
        .child(text)
}

pub fn body(text: impl Into<SharedString>) -> Div {
    line(
        text.into(),
        theme::typography().body,
        theme::typography().body_line,
    )
}

/// A body line with the bytes of `mark` tinted, as a filter match is.
pub fn marked(text: impl Into<SharedString>, mark: Option<Range<usize>>) -> Div {
    marked_all(text, mark)
}

/// A body line with every range of bytes tinted. Ranges that are empty, past
/// the end, inside a character or overlap an earlier one are skipped.
pub fn marked_all(
    text: impl Into<SharedString>,
    marks: impl IntoIterator<Item = Range<usize>>,
) -> Div {
    let (size, height) = (theme::typography().body, theme::typography().body_line);
    line(tinted(text.into(), marks), size, height)
}

/// [`marked_all`] in the small, muted style of a hint.
pub fn marked_small(
    text: impl Into<SharedString>,
    marks: impl IntoIterator<Item = Range<usize>>,
) -> Div {
    let (size, height) = (theme::typography().small, theme::typography().small_line);
    line(tinted(text.into(), marks), size, height).text_color(palette().muted)
}

fn tinted(text: SharedString, marks: impl IntoIterator<Item = Range<usize>>) -> StyledText {
    let p = palette();
    let style = HighlightStyle {
        color: Some(p.accent),
        font_weight: Some(STRONG),
        background_color: Some(p.accent.opacity(p.alpha.mark)),
        ..HighlightStyle::default()
    };
    let mut marks: Vec<Range<usize>> = marks
        .into_iter()
        .filter(|mark| {
            mark.start < mark.end
                && text.is_char_boundary(mark.start)
                && text.is_char_boundary(mark.end)
        })
        .collect();
    marks.sort_by_key(|mark| mark.start);
    let mut end = 0;
    marks.retain(|mark| {
        let kept = mark.start >= end;
        end = end.max(mark.end);
        kept
    });
    StyledText::new(text).with_highlights(marks.into_iter().map(|mark| (mark, style)))
}

pub fn label(text: impl Into<SharedString>) -> Div {
    body(text).font_weight(MEDIUM)
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    body(text).font_weight(STRONG)
}

pub fn title(text: impl Into<SharedString>) -> Div {
    line(
        text.into(),
        theme::typography().title,
        theme::typography().title_line,
    )
    .font_weight(STRONG)
}

pub fn small(text: impl Into<SharedString>) -> Div {
    line(
        text.into(),
        theme::typography().small,
        theme::typography().small_line,
    )
    .text_color(palette().muted)
}

pub fn mono(text: impl Into<SharedString>) -> Div {
    line(
        text.into(),
        theme::typography().mono,
        theme::typography().small_line,
    )
    .font_family(theme::mono_family())
}

pub fn section_label(text: impl Into<SharedString>) -> Div {
    small(text).font_weight(MEDIUM)
}

/// Wrapping secondary copy for descriptions and hints.
pub fn paragraph(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(theme::typography().body))
        .line_height(px(theme::typography().body_line))
        .text_color(palette().muted)
        .child(text.into())
}

pub fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(theme::typography().small))
        .line_height(px(theme::typography().small_line))
        .text_color(palette().muted)
        .child(text.into())
}

pub trait TextExt: Styled + Sized {
    fn tabular(self) -> Self {
        self.font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
    }
    fn muted(self) -> Self {
        self.text_color(palette().muted)
    }
    fn faint(self) -> Self {
        self.text_color(palette().faint)
    }
}
impl<T: Styled> TextExt for T {}

pub fn row() -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(theme::metrics().s6))
}

pub fn column() -> Div {
    div().flex().flex_col().min_w_0().min_h_0()
}

pub fn spacer() -> Div {
    div().flex_1().min_w_0()
}

pub fn divider() -> Div {
    div().flex_none().h(px(1.)).w_full().bg(palette().border)
}

pub fn v_divider() -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(theme::metrics().icon))
        .mx(px(theme::metrics().s2))
        .bg(palette().border)
}

/// A small filled circle carrying a status tone.
pub fn dot(tone: theme::Tone) -> Div {
    div()
        .flex_none()
        .size(px(theme::metrics().s8))
        .rounded_full()
        .bg(palette().tone(tone).solid)
}
