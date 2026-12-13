//! A settings window body: a searchable list of sections on the left, rows of
//! label, description and one control on the right, and an optional footer.
//! Rows are rebuilt by the caller at every render; the [`SettingsState`] keeps
//! the search, the scroll position and the row being revealed.
use crate::button::IconButton;
use crate::field::search_field;
use crate::icons::{Glyph, icon};
use crate::scroll::ScrollFrame;
use crate::sidebar::{Sidebar, SidebarGroup, SidebarItem};
use crate::strings::Text;
use crate::theme::{self, Tone, palette};
use crate::{InputEvent, InputState};
use crate::{motion, text};
use gpui_kit::component::IconNamed;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, AppContext, Context, ElementId, Entity,
    InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

/// A glyph kept as its path, which is all the section list needs of it.
struct Stored(SharedString);

impl IconNamed for Stored {
    fn path(self) -> SharedString {
        self.0
    }
}

/// An element id made of a fixed part and a key.
pub(crate) fn keyed(part: &'static str, key: &SharedString) -> ElementId {
    (ElementId::from(part), key.clone()).into()
}

type Reset = Rc<dyn Fn(&mut Window, &mut App)>;

/// One setting: its label and description, the control that edits it, and
/// the marks of UI-SH-903. A locked row dims its control and blocks the
/// pointer; the caller disables the control too, so the keyboard cannot reach it.
pub struct SettingRow {
    key: SharedString,
    label: SharedString,
    description: Option<SharedString>,
    control: Option<AnyElement>,
    modified: bool,
    on_reset: Option<Reset>,
    locked: Option<SharedString>,
    needs_restart: bool,
}

impl SettingRow {
    /// `key` identifies the row for search and [`SettingsState::reveal`].
    pub fn new(key: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            description: None,
            control: None,
            modified: false,
            on_reset: None,
            locked: None,
            needs_restart: false,
        }
    }
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }
    /// The control on the right: a switch, a [`Segmented`](crate::Segmented),
    /// a field or a button.
    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }
    /// Marks the value as changed from its default.
    pub fn modified(mut self, modified: bool) -> Self {
        self.modified = modified;
        self
    }
    /// The reset arrow beside the dot of a modified row.
    pub fn on_reset(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_reset = Some(Rc::new(f));
        self
    }
    /// Fixed by the machine; `reason` is the tooltip of the lock.
    pub fn locked(mut self, reason: impl Into<SharedString>) -> Self {
        self.locked = Some(reason.into());
        self
    }
    pub fn needs_restart(mut self, needs_restart: bool) -> Self {
        self.needs_restart = needs_restart;
        self
    }
}

/// A titled group of rows with an icon in the section list.
pub struct SettingsSection {
    id: SharedString,
    label: SharedString,
    glyph: SharedString,
    rows: Vec<SettingRow>,
}

impl SettingsSection {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        glyph: impl IconNamed,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            glyph: glyph.path(),
            rows: Vec::new(),
        }
    }
    pub fn row(mut self, row: SettingRow) -> Self {
        self.rows.push(row);
        self
    }
    pub fn rows(mut self, rows: impl IntoIterator<Item = SettingRow>) -> Self {
        self.rows.extend(rows);
        self
    }
}

/// `c` lower-cased to one character of the same width in bytes, so a match
/// in the folded text is a match at the same bytes of the original.
fn fold_char(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) if l.len_utf8() == c.len_utf8() => l,
        _ => c,
    }
}

fn fold(text: &str) -> String {
    text.chars().map(fold_char).collect()
}

/// The words of `query`, folded; a row matches when it holds all of them.
pub(crate) fn terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(fold).collect()
}

/// Where the words of a query fall in a row's label and description.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Hit {
    pub label: Vec<Range<usize>>,
    pub description: Vec<Range<usize>>,
}

/// `None` when some word is in none of `fields`; no words match everything.
pub(crate) fn matches(terms: &[String], label: &str, description: &str, key: &str) -> Option<Hit> {
    let fields = [label, description, key].map(fold);
    if !terms.iter().all(|t| fields.iter().any(|f| f.contains(t))) {
        return None;
    }
    let ranges = |at: usize| {
        let found = terms.iter().filter_map(|t| {
            let at = fields[at].find(t.as_str())?;
            Some(at..at + t.len())
        });
        found.collect()
    };
    Some(Hit {
        label: ranges(0),
        description: ranges(1),
    })
}

#[derive(Clone)]
enum Target {
    /// `fresh`: the last layout is of the rows now shown, so its bounds can be trusted.
    Row(SharedString, bool),
    Section(SharedString),
}

/// What a [`SettingsView`] keeps between renders.
pub struct SettingsState {
    search: Entity<InputState>,
    query: SharedString,
    scroll: ScrollHandle,
    active: Option<SharedString>,
    scroll_to: Option<Target>,
    flash: Option<(SharedString, u32)>,
    flashes: u32,
    _search: Subscription,
}

impl SettingsState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(Text::SettingsSearch.get().to_string())
        });
        let subscription = cx.subscribe(&search, |this, search, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = search.read(cx).value();
                this.flash = None;
                cx.notify();
            }
        });
        Self {
            search,
            query: SharedString::default(),
            scroll: ScrollHandle::new(),
            active: None,
            scroll_to: None,
            flash: None,
            flashes: 0,
            _search: subscription,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Filters the rows to those matching `query`.
    pub fn set_query(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value(query, window, cx));
        // set_value raises no change event, so the filter is applied here.
        self.query = query.to_owned().into();
        self.flash = None;
        cx.notify();
    }

    /// Clears the search, scrolls to the row `key` with its section heading
    /// when both fit in view, else to the row alone, and flashes the row; under
    /// reduced motion it scrolls and does not flash. The caller opens the
    /// window first when this follows a command such as "Settings: name".
    pub fn reveal(&mut self, key: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let key = key.into();
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        let fresh = self.query.is_empty();
        self.query = SharedString::default();
        self.flashes += 1;
        self.flash = (!motion::reduced(cx)).then(|| (key.clone(), self.flashes));
        self.scroll_to = Some(Target::Row(key, fresh));
    }

    /// The row now flashing, if any.
    pub fn flashing(&self) -> Option<&str> {
        self.flash.as_ref().map(|(key, _)| &**key)
    }

    /// Moves focus to the search box.
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    fn go_to_section(&mut self, id: SharedString) {
        self.active = Some(id.clone());
        self.scroll_to = Some(Target::Section(id));
    }
}

/// The settings body: sections on the left with a search box over them, rows
/// on the right. Put it in a window of the caller's; the footer is the
/// caller's too (Restart now, Reset all).
#[derive(IntoElement)]
pub struct SettingsView {
    id: ElementId,
    state: Entity<SettingsState>,
    sections: Vec<SettingsSection>,
    footer: Option<AnyElement>,
}

impl SettingsView {
    pub fn new(id: impl Into<ElementId>, state: &Entity<SettingsState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            sections: Vec::new(),
            footer: None,
        }
    }
    pub fn section(mut self, section: SettingsSection) -> Self {
        self.sections.push(section);
        self
    }
    /// A band under the rows, such as buttons for Restart now and Reset all.
    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }
}

struct Visible {
    section: SettingsSection,
    rows: Vec<(SettingRow, Hit)>,
}

fn visible(sections: Vec<SettingsSection>, query: &str) -> Vec<Visible> {
    let terms = terms(query);
    sections
        .into_iter()
        .filter_map(|mut section| {
            let rows = std::mem::take(&mut section.rows);
            let rows: Vec<_> = rows
                .into_iter()
                .filter_map(|row| {
                    let description = row.description.as_deref().unwrap_or("");
                    let hit = matches(&terms, &row.label, description, &row.key)?;
                    Some((row, hit))
                })
                .collect();
            (!rows.is_empty()).then_some(Visible { section, rows })
        })
        .collect()
}

fn mark(
    glyph: Glyph,
    label: SharedString,
    tone: gpui_kit::Hsla,
    id: ElementId,
) -> impl IntoElement {
    let m = theme::metrics();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .role(Role::Image)
        .aria_label(label.clone())
        .text_color(tone)
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(icon(glyph, m.icon_sm))
}

fn row_element(row: SettingRow, hit: Hit, flash: Option<u32>) -> AnyElement {
    let (m, p) = (theme::metrics(), palette());
    let SettingRow {
        key,
        label,
        description,
        control,
        modified,
        on_reset,
        locked,
        needs_restart,
    } = row;
    let marks = text::row()
        .flex_none()
        .gap(px(m.s4))
        .when(modified, |this| {
            let reset = on_reset.filter(|_| locked.is_none());
            this.child(
                div()
                    .id(keyed("modified", &key))
                    .flex()
                    .flex_none()
                    .role(Role::Image)
                    .aria_label(Text::SettingsModified.get())
                    .tooltip(|window, cx| {
                        Tooltip::new(Text::SettingsModified.get()).build(window, cx)
                    })
                    .child(text::dot(Tone::Info).bg(p.accent)),
            )
            .when_some(reset, |this, reset| {
                this.child(
                    IconButton::new(
                        keyed("reset", &key),
                        Glyph::Undo,
                        Text::SettingsReset.fill(&[("name", &label)]),
                    )
                    .small()
                    .on_click(move |_, window, cx| reset(window, cx)),
                )
            })
        })
        .when_some(locked.clone(), |this, reason| {
            this.child(mark(
                Glyph::Lock,
                Text::SettingsLocked.fill(&[("reason", &reason)]),
                p.muted,
                keyed("locked", &key),
            ))
        })
        .when(needs_restart, |this| {
            this.child(mark(
                Glyph::Reload,
                Text::SettingsRestart.get(),
                p.warning.text,
                keyed("restart", &key),
            ))
        });
    let face = text::column()
        .flex_1()
        .min_w_0()
        .child(
            text::row()
                .gap(px(m.s8))
                .child(text::marked_all(label.clone(), hit.label).font_weight(text::MEDIUM))
                .child(marks),
        )
        .children(description.map(|d| text::marked_small(d, hit.description)));
    let controls = control.map(|control| {
        let locked = locked.is_some();
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .max_w_1_2()
            .when(locked, |this| this.opacity(p.alpha.disabled))
            .child(control)
            .when(locked, |this| {
                this.child(div().absolute().size_full().occlude())
            })
    });
    let tint = flash.map(|count| {
        div()
            .absolute()
            .size_full()
            .rounded(px(m.radius))
            .bg(p.accent)
            .with_animation(
                (SharedString::from(format!("flash-{key}")), count as usize),
                Animation::new(Duration::from_millis(1200)),
                move |this, t| this.opacity(p.alpha.mark * 2. * (1. - t)),
            )
    });
    div()
        .id(keyed("setting", &key))
        .relative()
        .flex()
        .items_center()
        .gap(px(m.s16))
        .min_h(px(m.row_two))
        .px(px(m.s16))
        .py(px(m.s8))
        .border_b_1()
        .border_color(p.border)
        .role(Role::Group)
        .aria_label(label)
        .children(tint)
        .child(face)
        .children(controls)
        .into_any_element()
}

impl RenderOnce for SettingsView {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (m, p) = (theme::metrics(), palette());
        let (search, query, scroll, active, flash) = {
            let state = self.state.read(cx);
            (
                state.search.clone(),
                state.query.clone(),
                state.scroll.clone(),
                state.active.clone(),
                state.flash.clone(),
            )
        };
        let nav: Vec<_> = self
            .sections
            .iter()
            .map(|s| (s.id.clone(), s.label.clone(), s.glyph.clone()))
            .collect();
        let sections = visible(self.sections, &query);

        let mut target = self.state.update(cx, |state, _| state.scroll_to.take());
        let mut children: Vec<AnyElement> = Vec::new();
        for Visible { section, rows } in sections {
            let heading = children.len();
            if matches!(&target, Some(Target::Section(id)) if *id == section.id) {
                scroll.scroll_to_top_of_item(heading);
                target = None;
            }
            children.push(
                text::section_label(section.label.clone())
                    .flex_none()
                    .pt(px(m.s16))
                    .pb(px(m.s4))
                    .px(px(m.s16))
                    .into_any_element(),
            );
            for (row, hit) in rows {
                if let Some(Target::Row(key, fresh)) = &target
                    && *key == row.key
                {
                    let at = children.len();
                    let span = fresh
                        .then(|| {
                            Some((
                                scroll.bounds_for_item(heading)?,
                                scroll.bounds_for_item(at)?,
                            ))
                        })
                        .flatten()
                        .map(|(head, row)| row.bottom() - head.top());
                    match span {
                        Some(span) if span <= scroll.bounds().size.height => {
                            scroll.scroll_to_top_of_item(heading)
                        }
                        _ => scroll.scroll_to_item(at),
                    }
                    target = None;
                }
                let flash = flash.as_ref().filter(|(k, _)| *k == row.key).map(|f| f.1);
                children.push(row_element(row, hit, flash));
            }
        }
        let empty = children.is_empty();

        let items = nav.into_iter().map(|(id, label, glyph)| {
            let state = self.state.clone();
            let shown = active.as_ref() == Some(&id);
            SidebarItem::new(Stored(glyph), label)
                .active(shown)
                .on_click(move |_, _, cx| {
                    let id = id.clone();
                    state.update(cx, |state, cx| {
                        state.go_to_section(id);
                        cx.notify();
                    });
                })
        });
        let nav = Sidebar::new((self.id.clone(), "sections"))
            .header(
                div()
                    .w(px(m.sidebar - 2. * m.s8))
                    .pb(px(m.s8))
                    .child(search_field(&search)),
            )
            .group(SidebarGroup::new(items));

        let body = if empty {
            crate::EmptyState::new(Glyph::Search, Text::SettingsNoMatch.get())
                .hint(Text::SettingsNoMatchHint.get())
                .into_any_element()
        } else {
            ScrollFrame::new(
                (self.id.clone(), "rows"),
                div()
                    .id((self.id.clone(), "scroll"))
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .children(children),
            )
            .vertical(&scroll)
            .into_any_element()
        };
        let state = self.state.clone();
        div()
            .id(self.id)
            .size_full()
            .flex()
            .on_key_down(move |event, window, cx| {
                let keys = &event.keystroke;
                if keys.key == "f" && (keys.modifiers.control || keys.modifiers.platform) {
                    state.update(cx, |state, cx| state.focus_search(window, cx));
                }
            })
            .child(nav)
            .child(
                text::column()
                    .flex_1()
                    .min_w_0()
                    .border_l_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(div().absolute().size_full().child(body)),
                    )
                    .children(self.footer.map(|footer| {
                        text::row()
                            .flex_none()
                            .justify_end()
                            .gap(px(m.s8))
                            .px(px(m.s16))
                            .py(px(m.s8))
                            .border_t_1()
                            .border_color(p.border)
                            .child(footer)
                    })),
            )
    }
}

#[cfg(test)]
#[allow(
    clippy::single_range_in_vec_init,
    reason = "ranges are the expected values"
)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_every_word_in_label_description_or_key() {
        let hit = |label: &[Range<usize>], description: &[Range<usize>]| {
            Some(Hit {
                label: label.to_vec(),
                description: description.to_vec(),
            })
        };
        for (query, expected) in [
            ("", hit(&[], &[])),
            ("autosave", hit(&[], &[])),
            ("RECOVERY", hit(&[0..8], &[])),
            ("journal delay", hit(&[9..16], &[19..26, 4..9])),
            ("recovery_delay", hit(&[], &[])),
            ("recovery nothing", None),
            ("ä", None),
        ] {
            let found = matches(
                &terms(query),
                "Recovery journal",
                "The delay before a journal is written",
                "files.recovery_delay autosave",
            );
            assert_eq!(found, expected, "{query}");
        }
    }

    #[test]
    fn highlights_land_on_the_original_bytes() {
        for (label, query, expected) in [
            ("Recovery journal", "journal", vec![9..16]),
            ("Recovery journal", "journal recovery", vec![9..16, 0..8]),
            ("Ärger mit Übung", "übung", vec![11..17]),
            ("Straße", "strasse", vec![]),
        ] {
            let hit = matches(&terms(query), label, "", label);
            assert_eq!(
                hit.map(|h| h.label).unwrap_or_default(),
                expected,
                "{label}"
            );
        }
    }

    #[test]
    fn rows_and_sections_follow_the_query() {
        let sections = || {
            vec![
                SettingsSection::new("a", "Appearance", Glyph::Settings)
                    .row(SettingRow::new("theme", "Theme").description("Light or dark"))
                    .row(SettingRow::new("scale", "UI scale")),
                SettingsSection::new("f", "Files", Glyph::Settings)
                    .row(SettingRow::new("journal", "Recovery journal")),
            ]
        };
        for (query, expected) in [
            ("", vec!["theme", "scale", "journal"]),
            ("dark", vec!["theme"]),
            ("SCALE", vec!["scale"]),
            ("journal", vec!["journal"]),
            ("zzz", vec![]),
        ] {
            let keys: Vec<_> = visible(sections(), query)
                .iter()
                .flat_map(|v| v.rows.iter().map(|(r, _)| r.key.to_string()))
                .collect();
            assert_eq!(keys, expected, "{query}");
        }
    }

    struct Host(Entity<SettingsState>);
    impl gpui_kit::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let long = (0..60).fold(
                SettingsSection::new("b", "Long", Glyph::Settings),
                |s, i| s.row(SettingRow::new(format!("b{i}"), format!("Row {i}"))),
            );
            SettingsView::new("settings", &self.0)
                .section(
                    SettingsSection::new("a", "Short", Glyph::Settings)
                        .row(SettingRow::new("a0", "First")),
                )
                .section(long)
        }
    }

    #[gpui_kit::test]
    fn reveal_shows_the_row_and_its_heading_only_when_both_fit(cx: &mut gpui_kit::TestAppContext) {
        let mut window = crate::testing::open_view(cx, |window, cx| {
            Host(cx.new(|cx| SettingsState::new(window, cx)))
        });
        // Children: 0 heading Short, 1 a0, 2 heading Long, 3 + i for b{i}.
        for (key, row, heading, heading_shown) in [
            ("a0", 1, 0, true),
            ("b59", 62, 2, false),
            ("b1", 4, 2, true),
        ] {
            window.update_view(|host, window, cx| {
                host.0.update(cx, |state, cx| state.reveal(key, window, cx))
            });
            window.draw();
            window.draw();
            let scroll = window.update_view(|host, _, cx| host.0.read(cx).scroll.clone());
            let view = scroll.bounds();
            let inside = |ix: usize| {
                let b = scroll.bounds_for_item(ix).expect("laid out") + scroll.offset();
                b.top() >= view.top() - px(2.) && b.bottom() <= view.bottom()
            };
            eprintln!(
                "{key}: view {view:?} row {:?} head {:?} off {:?}",
                scroll.bounds_for_item(row),
                scroll.bounds_for_item(heading),
                scroll.offset()
            );
            assert!(inside(row), "{key}: row");
            assert_eq!(inside(heading), heading_shown, "{key}: heading");
        }
    }

    #[gpui_kit::test]
    fn set_query_filters_and_reveal_clears_it(cx: &mut gpui_kit::TestAppContext) {
        let mut window = crate::testing::open_view(cx, |window, cx| {
            Host(cx.new(|cx| SettingsState::new(window, cx)))
        });
        for (reveal, expected) in [(false, "dark"), (true, "")] {
            let query = window.update_view(|host, window, cx| {
                host.0.update(cx, |state, cx| {
                    if reveal {
                        state.reveal("theme", window, cx);
                    } else {
                        state.set_query("dark", window, cx);
                    }
                    state.query().to_owned()
                })
            });
            assert_eq!(query, expected);
        }
    }
}
