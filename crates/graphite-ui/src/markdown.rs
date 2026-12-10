//! Markdown as themed rich text, with fenced code coloured from the palette.
use crate::theme::{self, palette};
use gpui_kit::base::text::CodeBlock;
use gpui_kit::base::{TextView, TextViewStyle};
use gpui_kit::{
    App, ClickEvent, ElementId, HighlightStyle, Hsla, IntoElement, RenderOnce, SharedString,
    StyleRefinement, Styled, Window, px, rems,
};
use std::ops::Range;
use std::sync::Arc;

type Highlights = Vec<(Range<usize>, HighlightStyle)>;
type CodeHighlighter = Arc<dyn Fn(&CodeBlock) -> Highlights + Send + Sync>;
type LinkHandler = Arc<dyn Fn(&SharedString, &ClickEvent, &mut Window, &mut App) + Send + Sync>;

/// Colours for `//`, `;;` and `#` comments, quoted strings and numbers in
/// any language; the same ranges a language highlighter would return.
fn basic_highlights(code: &str, colors: [Hsla; 3]) -> Highlights {
    let [comment, string, number] = colors;
    let paint = |color| HighlightStyle {
        color: Some(color),
        ..HighlightStyle::default()
    };
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &code[at..];
        let comment_len = ["//", ";;", "#"]
            .iter()
            .any(|mark| rest.starts_with(mark))
            .then(|| rest.find('\n').unwrap_or(rest.len()));
        let (len, color) = match bytes[at] {
            _ if comment_len.is_some() => (comment_len.unwrap_or(0), comment),
            quote @ (b'"' | b'\'') => {
                let end = rest[1..].find(quote as char).map_or(rest.len(), |n| n + 2);
                (end, string)
            }
            b'0'..=b'9' if at == 0 || !bytes[at - 1].is_ascii_alphanumeric() => {
                let digits = rest
                    .bytes()
                    .take_while(|b| b.is_ascii_digit() || *b == b'.');
                (digits.count(), number)
            }
            _ => {
                at += rest.chars().next().map_or(1, char::len_utf8);
                continue;
            }
        };
        out.push((at..at + len, paint(color)));
        at += len.max(1);
    }
    out
}

/// Markdown text on the page's colours: headings, lists, quotes, tables,
/// links, inline code and fenced code blocks.
#[derive(IntoElement)]
pub struct Markdown {
    id: ElementId,
    source: SharedString,
    selectable: bool,
    highlighter: Option<CodeHighlighter>,
    on_link: Option<LinkHandler>,
}

impl Markdown {
    pub fn new(id: impl Into<ElementId>, source: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            source: source.into(),
            selectable: true,
            highlighter: None,
            on_link: None,
        }
    }
    /// Whether the text can be selected and copied; on by default.
    pub fn selectable(mut self, selectable: bool) -> Self {
        self.selectable = selectable;
        self
    }
    /// Colours fenced code with a language highlighter of the application's
    /// own instead of the built-in comment, string and number colours.
    pub fn code_highlighter(
        mut self,
        highlighter: impl Fn(&CodeBlock) -> Highlights + Send + Sync + 'static,
    ) -> Self {
        self.highlighter = Some(Arc::new(highlighter));
        self
    }
    /// Takes over a click on a link, which otherwise opens in the browser.
    pub fn on_link(
        mut self,
        f: impl Fn(&SharedString, &ClickEvent, &mut Window, &mut App) + Send + Sync + 'static,
    ) -> Self {
        self.on_link = Some(Arc::new(f));
        self
    }
}

impl RenderOnce for Markdown {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let t = theme::typography();
        let m = theme::metrics();
        let mut code = StyleRefinement::default();
        code = code
            .bg(p.sunken)
            .border_1()
            .border_color(p.border)
            .rounded(px(m.radius))
            .p(px(m.s8))
            .font_family(theme::mono_family())
            .text_size(px(t.mono));
        let style = TextViewStyle::default()
            .with_foreground(p.text)
            .with_muted_foreground(p.muted)
            .with_link(p.accent)
            .with_selection(p.selected)
            .with_code_background(p.sunken)
            .with_border(p.border)
            .with_dark(theme::is_dark())
            .with_paragraph_gap(rems(m.s8 / f32::from(window.rem_size())))
            .with_code_block(code)
            .with_inline_code(HighlightStyle {
                background_color: Some(p.sunken),
                color: Some(p.text),
                ..HighlightStyle::default()
            });
        let colors = [p.faint, p.success.text, p.info.text];
        let highlighter = self.highlighter.unwrap_or_else(|| {
            Arc::new(move |block: &CodeBlock| basic_highlights(&block.code(), colors))
        });
        let view = TextView::markdown(self.id, self.source)
            .style(style)
            .selectable(self.selectable)
            .shared_code_block_highlighter(highlighter);
        match self.on_link {
            Some(on_link) => {
                view.on_link_click(move |url, event, window, cx| on_link(url, event, window, cx))
            }
            None => view,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::hsla;

    #[test]
    fn code_colours_comments_strings_and_numbers() {
        let (c, s, n) = (
            hsla(0.1, 1., 0.5, 1.),
            hsla(0.4, 1., 0.5, 1.),
            hsla(0.7, 1., 0.5, 1.),
        );
        let code = "x = \"a b\" + 12 // done\nname2 = 3.5";
        let got: Vec<_> = basic_highlights(code, [c, s, n])
            .into_iter()
            .map(|(range, style)| (&code[range], style.color))
            .collect();
        assert_eq!(
            got,
            [
                ("\"a b\"", Some(s)),
                ("12", Some(n)),
                ("// done", Some(c)),
                ("3.5", Some(n)),
            ]
        );
    }
}
