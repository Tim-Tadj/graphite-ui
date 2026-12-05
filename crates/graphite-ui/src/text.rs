//! Typography and small layout helpers shared by every component and page.
use crate::theme::{self, palette};
use gpui_kit::{
    Div, FontFeatures, FontWeight, HighlightStyle, IntoElement, ParentElement, SharedString,
    Styled, StyledText, div, px,
};
use std::ops::Range;
use std::sync::Arc;

pub(crate) const BODY_LINE: f32 = 18.;
const SMALL_LINE: f32 = 16.;
const TITLE_LINE: f32 = 20.;
// Segoe UI's ink sits below the middle of its line box; single lines are lifted
// so they read as centred beside icons and inside controls.
const INK_LIFT: f32 = -1.;
const MARK_TINT: f32 = 0.16;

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
        .top(px(INK_LIFT))
        .child(text)
}

pub fn body(text: impl Into<SharedString>) -> Div {
    line(text.into(), theme::BODY, BODY_LINE)
}

/// A body line with the bytes of `mark` tinted, as a filter match is.
pub fn marked(text: impl Into<SharedString>, mark: Option<Range<usize>>) -> Div {
    let p = palette();
    let style = HighlightStyle {
        color: Some(p.accent),
        font_weight: Some(STRONG),
        background_color: Some(p.accent.opacity(MARK_TINT)),
        ..HighlightStyle::default()
    };
    let text = StyledText::new(text).with_highlights(mark.map(|mark| (mark, style)));
    line(text, theme::BODY, BODY_LINE)
}

pub fn label(text: impl Into<SharedString>) -> Div {
    body(text).font_weight(MEDIUM)
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    body(text).font_weight(STRONG)
}

pub fn title(text: impl Into<SharedString>) -> Div {
    line(text.into(), theme::TITLE, TITLE_LINE).font_weight(STRONG)
}

pub fn small(text: impl Into<SharedString>) -> Div {
    line(text.into(), theme::SMALL, SMALL_LINE).text_color(palette().muted)
}

pub fn mono(text: impl Into<SharedString>) -> Div {
    line(text.into(), theme::MONO, SMALL_LINE).font_family(theme::mono_family())
}

pub fn section_label(text: impl Into<SharedString>) -> Div {
    small(text).font_weight(MEDIUM)
}

/// Wrapping secondary copy for descriptions and hints.
pub fn paragraph(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(theme::BODY))
        .line_height(px(BODY_LINE))
        .text_color(palette().muted)
        .child(text.into())
}

pub fn hint(text: impl Into<SharedString>) -> Div {
    div()
        .min_w_0()
        .text_size(px(theme::SMALL))
        .line_height(px(SMALL_LINE))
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
    div().flex().items_center().min_w_0().gap(px(theme::S6))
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
        .h(px(theme::ICON))
        .mx(px(theme::S2))
        .bg(palette().border)
}

/// A small filled circle carrying a status tone.
pub fn dot(tone: theme::Tone) -> Div {
    div()
        .flex_none()
        .size(px(theme::S8))
        .rounded_full()
        .bg(palette().tone(tone).solid)
}
