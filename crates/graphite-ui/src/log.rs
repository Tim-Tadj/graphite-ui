//! A monospaced, sunken, virtualized log readout with per-line tone colouring,
//! path and command spans, and search-match backgrounds.
use super::text;
use crate::strings::Text;
use crate::theme::{self, Tone, palette};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::{
    App, ElementId, HighlightStyle, Hsla, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, Styled, StyledText, UniformListScrollHandle, Window, div, px,
    uniform_list,
};
use std::ops::Range;
use std::sync::Arc;

const MAX_SPANS: usize = 256;
const PATH_EXTENSIONS: &[&str] = &["dwg", "dxf", "lsp", "scr", "arx", "exe", "log"];
const PROMPT_PREFIXES: &[&str] = &[
    "Enter ",
    "Select ",
    "Specify ",
    "Really want ",
    "View Locking ",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Command,
    Prompt,
    Path,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Span {
    range: Range<usize>,
    role: Option<Role>,
    matched: bool,
}

fn starts_with_ignore_case(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn raw_ranges(text: &str, out: &mut Vec<(Range<usize>, Role)>) {
    let leading = text.len() - text.trim_start().len();
    let trimmed = &text[leading..];
    if starts_with_ignore_case(trimmed, "Command:") {
        let label_end = leading + "Command:".len();
        out.push((leading..label_end, Role::Prompt));
        let start = text[label_end..]
            .char_indices()
            .find(|(_, c)| !c.is_whitespace())
            .map_or(text.len(), |(offset, _)| label_end + offset);
        if start < text.len() {
            out.push((start..text.len(), Role::Command));
        }
    } else if PROMPT_PREFIXES
        .iter()
        .any(|prefix| starts_with_ignore_case(trimmed, prefix))
    {
        out.push((leading..text.len(), Role::Prompt));
    } else if trimmed.starts_with('_') || trimmed.starts_with("-_") {
        let end = trimmed
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map_or(text.len(), |(offset, _)| leading + offset);
        out.push((leading..end, Role::Command));
    }
}

fn path_ranges(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut index = 0;
    while index + 2 < bytes.len() && ranges.len() < MAX_SPANS {
        let drive = bytes[index].is_ascii_alphabetic()
            && bytes[index + 1] == b':'
            && matches!(bytes[index + 2], b'\\' | b'/');
        let unc = index + 3 < bytes.len()
            && bytes[index] == b'\\'
            && bytes[index + 1] == b'\\'
            && !bytes[index + 2].is_ascii_whitespace();
        if !drive && !unc {
            index += 1;
            continue;
        }
        let start = index;
        index += if drive { 3 } else { 2 };
        let mut known_end = None;
        while index < bytes.len() && !b"\"\t\r\n<>|".contains(&bytes[index]) {
            if bytes[index] == b'.' {
                let from = index + 1;
                let to = from
                    + bytes[from..]
                        .iter()
                        .take(6)
                        .take_while(|b| b.is_ascii_alphanumeric())
                        .count();
                if to - from <= 5
                    && PATH_EXTENSIONS
                        .iter()
                        .any(|known| text[from..to].eq_ignore_ascii_case(known))
                {
                    known_end = Some(to);
                }
            }
            index += 1;
        }
        let end = known_end.unwrap_or(index);
        ranges.push(start..end);
        index = index.max(end).max(start + 1);
    }
    ranges
}

/// Byte ranges of `text` matching `needle` case-insensitively, on char boundaries.
fn match_ranges(text: &str, needle: &str) -> Vec<Range<usize>> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut folded = String::new();
    let mut sources = Vec::new();
    for (start, c) in text.char_indices() {
        for lower in c.to_lowercase() {
            folded.push(lower);
            sources.extend(std::iter::repeat_n(
                start..start + c.len_utf8(),
                lower.len_utf8(),
            ));
        }
    }
    folded
        .match_indices(&needle)
        .take(MAX_SPANS)
        .map(|(start, found)| sources[start].start..sources[start + found.len() - 1].end)
        .collect()
}

/// The ordered, non-overlapping styled segments of one log line; later roles
/// win over earlier ones.
fn spans(text: &str, raw: bool, internal: Option<Internal>, search: &str) -> Vec<Span> {
    let mut roles = Vec::new();
    if raw {
        raw_ranges(text, &mut roles);
    }
    roles.extend(path_ranges(text).into_iter().map(|r| (r, Role::Path)));
    let internal = internal.map(|ranges| ranges(text)).unwrap_or_default();
    roles.extend(internal.into_iter().map(|r| (r, Role::Internal)));
    let matches = match_ranges(text, search);
    if roles.is_empty() && matches.is_empty() {
        return Vec::new();
    }
    let mut cuts: Vec<usize> = [0, text.len()]
        .into_iter()
        .chain(roles.iter().flat_map(|(r, _)| [r.start, r.end]))
        .chain(matches.iter().flat_map(|r| [r.start, r.end]))
        .filter(|&at| text.is_char_boundary(at))
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let covers = |range: &Range<usize>, at: usize| range.start <= at && at < range.end;
    let mut out: Vec<Span> = Vec::new();
    for pair in cuts.windows(2) {
        let range = pair[0]..pair[1];
        let role = roles
            .iter()
            .rev()
            .find(|(r, _)| covers(r, range.start))
            .map(|(_, role)| *role);
        let matched = matches.iter().any(|r| covers(r, range.start));
        match out.last_mut() {
            Some(last) if last.role == role && last.matched == matched => {
                last.range.end = range.end
            }
            _ => out.push(Span {
                range,
                role,
                matched,
            }),
        }
    }
    out
}

fn tone_color(tone: Tone) -> Hsla {
    let p = palette();
    match tone {
        Tone::Neutral => p.muted,
        tone => p.tone(tone).text,
    }
}

fn highlights(spans: Vec<Span>) -> Vec<(Range<usize>, HighlightStyle)> {
    let p = palette();
    spans
        .into_iter()
        .map(|span| {
            let color = span.role.map(|role| match role {
                Role::Command | Role::Path => p.info.text,
                Role::Prompt => p.warning.text,
                Role::Internal => p.faint,
            });
            let style = HighlightStyle {
                color,
                background_color: span.matched.then_some(p.warning.tint),
                ..HighlightStyle::default()
            };
            (span.range, style)
        })
        .collect()
}

/// Length of the path starting at `rest` (to the closing quote when quoted,
/// else to the end of the line), or `None` if no drive-letter or UNC path starts there.
fn path_len(rest: &str, quote: Option<char>) -> Option<usize> {
    let b = rest.as_bytes();
    let drive =
        b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    (drive || rest.starts_with(r"\\"))
        .then(|| quote.and_then(|q| rest.find(q)).unwrap_or(rest.len()))
}

/// Classify a log line by the outcome words in its message; paths never count.
fn log_tone(line: &str) -> Tone {
    let mut message = String::new();
    let mut quote = None;
    let mut previous: Option<char> = None;
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if previous.is_none_or(|p| !p.is_alphanumeric())
            && let Some(len) = path_len(rest, quote)
        {
            rest = &rest[len..];
            previous = None;
            continue;
        }
        quote = matches!(c, '"' | '\'').then_some(c);
        message.push(c);
        previous = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    let message = message.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| message.contains(word));
    if has(&["fail", "error"]) {
        Tone::Danger
    } else if has(&["warning", "cancel", "stopping", "review"]) {
        Tone::Warning
    } else if has(&["complete", "succeeded"]) {
        Tone::Success
    } else {
        Tone::Neutral
    }
}

type Lines = Arc<Vec<(Tone, SharedString)>>;
type Internal = fn(&str) -> Vec<Range<usize>>;

#[derive(IntoElement)]
pub struct LogView {
    id: ElementId,
    lines: Lines,
    raw: bool,
    internal: Option<Internal>,
    search: SharedString,
    placeholder: SharedString,
}

impl LogView {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            lines: Arc::default(),
            raw: false,
            internal: None,
            search: SharedString::default(),
            placeholder: Text::NoActivity.get(),
        }
    }
    pub fn line(mut self, tone: Tone, text: impl Into<SharedString>) -> Self {
        Arc::make_mut(&mut self.lines).push((tone, text.into()));
        self
    }
    /// Add lines, toning each with `log_tone`.
    pub fn lines<T: Into<SharedString>>(mut self, lines: impl IntoIterator<Item = T>) -> Self {
        Arc::make_mut(&mut self.lines).extend(lines.into_iter().map(|line| {
            let line: SharedString = line.into();
            (log_tone(&line), text::display_text(&line).into())
        }));
        self
    }
    /// Show an already toned log without copying it.
    pub fn shared(mut self, lines: Lines) -> Self {
        self.lines = lines;
        self
    }
    /// Highlight CAD console commands and prompts as in a raw transcript.
    pub fn raw(mut self, raw: bool) -> Self {
        self.raw = raw;
        self
    }
    /// Draw the byte ranges `ranges` finds in a line faint, such as
    /// identifiers a program generated.
    pub fn internal(mut self, ranges: fn(&str) -> Vec<Range<usize>>) -> Self {
        self.internal = Some(ranges);
        self
    }
    /// Give matches of `search` a background.
    pub fn search(mut self, search: impl Into<SharedString>) -> Self {
        self.search = search.into();
        self
    }
    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }
}

impl RenderOnce for LogView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let frame = text::column()
            .flex_1()
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(p.border)
            .bg(p.sunken)
            .overflow_hidden();
        if self.lines.is_empty() {
            return frame.child(
                text::column()
                    .px(px(theme::metrics().s8))
                    .py(px(theme::metrics().s6))
                    .child(text::small(self.placeholder)),
            );
        }
        let scroll = window.use_keyed_state((self.id.clone(), "scroll"), cx, |_, _| {
            UniformListScrollHandle::new()
        });
        let handle = scroll.read(cx).clone();
        let (lines, raw, search) = (self.lines.clone(), self.raw, self.search);
        let internal = self.internal;
        let rows = uniform_list(
            (self.id.clone(), "rows"),
            lines.len(),
            move |range, _, _| {
                lines[range]
                    .iter()
                    .map(|(tone, line)| {
                        #[cfg(test)]
                        tests::ROWS_BUILT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let styled = StyledText::new(line.clone());
                        let spans = spans(line, raw, internal, &search);
                        let styled = if spans.is_empty() {
                            styled
                        } else {
                            styled.with_highlights(highlights(spans))
                        };
                        div()
                            .h(px(theme::metrics().log_row))
                            .px(px(theme::metrics().s8))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .line_height(px(theme::metrics().log_row))
                            .text_size(px(theme::typography().mono))
                            .font_family(theme::mono_family())
                            .text_color(tone_color(*tone))
                            .child(styled)
                    })
                    .collect()
            },
        )
        .track_scroll(&handle)
        .size_full()
        .py(px(theme::metrics().s4));
        frame.child(
            div()
                .id(self.id)
                .relative()
                .flex_1()
                .min_h_0()
                .child(rows)
                .vertical_scrollbar(&handle),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Context, Render, TestAppContext};
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub static ROWS_BUILT: AtomicUsize = AtomicUsize::new(0);

    #[gpui_kit::test]
    fn a_fifty_thousand_line_log_builds_only_visible_rows(cx: &mut TestAppContext) {
        let lines: Lines = Arc::new(
            (0..50_000)
                .map(|n| (Tone::Neutral, format!(r"Line {n}: C:\x\a.dwg done").into()))
                .collect(),
        );
        struct Host(Lines);
        impl Render for Host {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .size_full()
                    .flex()
                    .child(LogView::new("big").shared(self.0.clone()).search("done"))
            }
        }
        let started = std::time::Instant::now();
        let (_host, cx) = cx.add_window_view(|_, _| Host(lines));
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let built = ROWS_BUILT.load(Ordering::Relaxed);
        eprintln!(
            "50,000 lines: {built} rows built in {:?}",
            started.elapsed()
        );
        assert!(built > 0 && built < 500, "{built} rows built");
    }

    #[test]
    fn spans_mark_roles_paths_and_matches() {
        let path = r"C:\a b\x.dwg";
        let end = 5 + path.len();
        type Expected = Vec<(Range<usize>, Option<Role>, bool)>;
        fn generated(text: &str) -> Vec<Range<usize>> {
            text.find("tmp_").map(|at| at..at + 5).into_iter().collect()
        }
        let cases: Vec<(String, bool, &str, Expected)> = vec![
            ("plain".into(), false, "", vec![]),
            (
                "hello WORLD".into(),
                false,
                "world",
                vec![(0..6, None, false), (6..11, None, true)],
            ),
            (
                format!("Open {path} ok"),
                false,
                "",
                vec![
                    (0..5, None, false),
                    (5..end, Some(Role::Path), false),
                    (end..end + 3, None, false),
                ],
            ),
            (
                "Command: _.QSAVE".into(),
                true,
                "",
                vec![
                    (0..8, Some(Role::Prompt), false),
                    (8..9, None, false),
                    (9..16, Some(Role::Command), false),
                ],
            ),
            ("Command: _.QSAVE".into(), false, "", vec![]),
            (
                "Specify point:".into(),
                true,
                "",
                vec![(0..14, Some(Role::Prompt), false)],
            ),
            (
                "Command: (setq tmp_x 1)".into(),
                true,
                "",
                vec![
                    (0..8, Some(Role::Prompt), false),
                    (8..9, None, false),
                    (9..15, Some(Role::Command), false),
                    (15..20, Some(Role::Internal), false),
                    (20..23, Some(Role::Command), false),
                ],
            ),
            (
                "İstanbul".into(),
                false,
                "\u{307}",
                vec![(0..2, None, true), (2..9, None, false)],
            ),
        ];
        for (text, raw, search, expected) in cases {
            let got: Vec<_> = spans(&text, raw, Some(generated), search)
                .into_iter()
                .map(|s| (s.range, s.role, s.matched))
                .collect();
            assert_eq!(got, expected, "{text}");
        }
    }

    #[test]
    fn tone_comes_from_the_message_not_paths() {
        let mut cases = vec![
            ("Run failed".to_owned(), Tone::Danger),
            ("Warning: slow".to_owned(), Tone::Warning),
            ("Run complete".to_owned(), Tone::Success),
            ("Queued the next run".to_owned(), Tone::Neutral),
            (
                r#"Failed to open "C:\a b\x.dwg" now"#.to_owned(),
                Tone::Danger,
            ),
            (
                r#"Opened "C:\failed dir\x.dwg" with warning"#.to_owned(),
                Tone::Warning,
            ),
        ];
        for word in ["review", "complete", "failed", "error", "warning", "cancel"] {
            for path in [
                format!(r"C:\x\run-{word}\a b.dwg"),
                format!(r"\\?\C:\x\{word}\a.dwg"),
                format!(r"\\server\{word}\a.dwg"),
                format!("D:/x/{word}/a.dwg"),
            ] {
                cases.push((format!("Using console: {path}"), Tone::Neutral));
            }
        }
        for (line, tone) in cases {
            assert_eq!(log_tone(&line), tone, "{line}");
        }
    }
}
