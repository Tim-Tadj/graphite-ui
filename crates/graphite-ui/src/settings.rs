//! A settings window body: a searchable list of sections on the left, rows of
//! label, description and one control on the right, and an optional footer.
//! Rows are rebuilt by the caller at every render; the [`SettingsState`] keeps
//! the search, the scroll position and the row being revealed. Only the rows
//! near the viewport are laid out and painted, so the frame costs the same
//! however many rows the caller lists.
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
    Animation, AnimationExt, AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle,
    InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, point, px,
};
use std::collections::HashMap;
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
    if terms.is_empty() {
        return Some(Hit::default());
    }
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
    Row(SharedString),
    Section(SharedString),
}

/// Pixels laid out beyond each edge of the viewport.
const OVERSCAN: f32 = 160.;
/// The viewport height until a first layout has measured it.
const UNKNOWN_VIEWPORT: f32 = 900.;
/// Tab stops kept laid out either side of the row holding focus, so that Tab and
/// Shift-Tab always find the next stop, which an unrendered row has none of.
const TAB_REACH: usize = 3;
/// Frames a scroll target is aimed again while the heights around it settle.
const SETTLE_FRAMES: u8 = 8;

/// Something that takes a place in the scrolling column.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Slot {
    Heading(SharedString),
    Row(SharedString),
}

enum Entry {
    Heading(SharedString, SharedString),
    Row(SettingRow, Hit),
}

impl Entry {
    fn slot(&self) -> Slot {
        match self {
            Entry::Heading(id, _) => Slot::Heading(id.clone()),
            Entry::Row(row, _) => Slot::Row(row.key.clone()),
        }
    }

    /// A locked row's control is disabled by the caller, so it has no stop.
    fn has_stop(&self) -> bool {
        matches!(self, Entry::Row(row, _) if row.control.is_some() && row.locked.is_none())
    }
}

#[derive(Clone, Copy)]
enum Align {
    Top,
    /// The least scroll that shows the slot whole.
    Nearest,
}

/// A scroll position set from a slot rather than from pixels, as the heights
/// above it are estimates until the rows have been laid out once.
struct Aim {
    slot: Slot,
    align: Align,
    frames: u8,
}

/// A slot laid out by the last frame: its child of the scroll column and its
/// place among that frame's entries.
struct Shown {
    slot: Slot,
    child: usize,
    entry: usize,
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
    heights: HashMap<Slot, f32>,
    shown: Vec<Shown>,
    laid: usize,
    row_focus: HashMap<SharedString, FocusHandle>,
    focused: Option<SharedString>,
    aim: Option<Aim>,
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
            heights: HashMap::new(),
            shown: Vec::new(),
            laid: 0,
            row_focus: HashMap::new(),
            focused: None,
            aim: None,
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
        self.query = SharedString::default();
        self.flashes += 1;
        self.flash = (!motion::reduced(cx)).then(|| (key.clone(), self.flashes));
        self.scroll_to = Some(Target::Row(key));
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

    /// The children of the scroll column: spacers for what is far from the
    /// viewport and elements for the rest, laid out from heights measured
    /// while the rows were last in view and estimated until then.
    fn frame(
        &mut self,
        entries: Vec<Entry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let m = theme::metrics();
        let slots: Vec<Slot> = entries.iter().map(Entry::slot).collect();
        let stops: Vec<bool> = entries.iter().map(Entry::has_stop).collect();

        let last = std::mem::take(&mut self.shown);
        let mut grown = Vec::new();
        // Bounds of a column that was not painted since are of other children.
        let painted = self.scroll.children_count() == self.laid;
        for shown in last.iter().filter(|_| painted) {
            let Some(bounds) = self.scroll.bounds_for_item(shown.child) else {
                continue;
            };
            let height = bounds.size.height.as_f32();
            let before = self.heights.insert(shown.slot.clone(), height);
            let same = slots.get(shown.entry) == Some(&shown.slot);
            if let Some(before) = before.filter(|b| (b - height).abs() > 0.5) {
                grown.push((same.then_some(shown.entry), height - before));
            }
        }
        let heights: Vec<f32> = slots
            .iter()
            .map(|slot| {
                *self.heights.entry(slot.clone()).or_insert(match slot {
                    Slot::Heading(_) => m.row,
                    Slot::Row(_) => m.row_two,
                })
            })
            .collect();
        let (mut tops, mut total) = (Vec::with_capacity(heights.len()), 0.);
        for height in &heights {
            tops.push(total);
            total += height;
        }

        let viewport = match self.scroll.bounds().size.height.as_f32() {
            height if height > 0. => height,
            _ => UNKNOWN_VIEWPORT,
        };
        let max = (total - viewport).max(0.);
        let offset = self.scroll.offset();
        let mut scrolled = -offset.y.as_f32();
        // A row that grew above the view in the last frame pushed it down.
        let pushed: f32 = grown
            .iter()
            .filter(|(entry, _)| entry.is_some_and(|e| tops[e] + heights[e] <= scrolled))
            .map(|(_, by)| by)
            .sum();
        scrolled += pushed;

        if let Some(target) = self.scroll_to.take() {
            self.aim = aim_at(target, &slots, &tops, &heights, viewport);
        }
        let focused = last.iter().find_map(|shown| match &shown.slot {
            Slot::Row(key) if self.holds_focus(key, window, cx) => Some(key.clone()),
            _ => None,
        });
        if focused != self.focused {
            self.focused = focused.clone();
            if self.aim.is_none() {
                self.aim = focused.map(|key| Aim {
                    slot: Slot::Row(key),
                    align: Align::Nearest,
                    frames: SETTLE_FRAMES,
                });
            }
        }
        let aimed = self
            .aim
            .as_ref()
            .and_then(|aim| Some((slots.iter().position(|s| *s == aim.slot)?, aim.align)));
        match aimed {
            Some((at, align)) => {
                let (top, bottom) = (tops[at], tops[at] + heights[at]);
                let fits = bottom - top <= viewport;
                scrolled = match align {
                    Align::Nearest if top >= scrolled && bottom <= scrolled + viewport => scrolled,
                    Align::Nearest if top > scrolled && fits => bottom - viewport,
                    _ => top,
                };
            }
            None => self.aim = None,
        }
        let scrolled = scrolled.clamp(0., max);
        if (scrolled + offset.y.as_f32()).abs() > 0.5 {
            self.scroll.set_offset(point(offset.x, px(-scrolled)));
        }

        let first = tops
            .partition_point(|&top| top <= scrolled - OVERSCAN)
            .saturating_sub(1);
        let end = tops.partition_point(|&top| top < scrolled + viewport + OVERSCAN);
        let near_focus = self
            .focused
            .as_ref()
            .map_or_else(Vec::new, |key| reach(&slots, &stops, key));
        let flash = self.flash.clone();
        let spacer = |height: f32| div().flex_none().h(px(height)).into_any_element();
        let (mut children, mut gap, mut entered) = (Vec::new(), 0., false);
        for (at, entry) in entries.into_iter().enumerate() {
            if !(first..end).contains(&at) && !near_focus.contains(&at) {
                gap += heights[at];
                continue;
            }
            if gap > 0. {
                children.push(spacer(gap));
                gap = 0.;
            }
            let kept = last.binary_search_by_key(&at, |shown| shown.entry);
            entered |= !kept.is_ok_and(|i| last[i].slot == slots[at]);
            self.shown.push(Shown {
                slot: slots[at].clone(),
                child: children.len(),
                entry: at,
            });
            children.push(match entry {
                Entry::Heading(_, label) => text::section_label(label)
                    .flex_none()
                    .pt(px(m.s16))
                    .pb(px(m.s4))
                    .px(px(m.s16))
                    .into_any_element(),
                Entry::Row(row, hit) => {
                    let focus = self
                        .row_focus
                        .entry(row.key.clone())
                        .or_insert_with(|| cx.focus_handle())
                        .clone();
                    let flash = flash.as_ref().filter(|(k, _)| *k == row.key).map(|f| f.1);
                    row_element(row, hit, flash, &focus)
                }
            });
        }
        if gap > 0. {
            children.push(spacer(gap));
        }
        self.laid = children.len();

        if let Some(aim) = &mut self.aim {
            aim.frames -= 1;
            if (grown.is_empty() && !entered) || aim.frames == 0 {
                self.aim = None;
            }
        }
        // Rows laid out for the first time are measured by the next frame.
        if entered || self.aim.is_some() {
            window.request_animation_frame();
        }
        children
    }

    fn holds_focus(&self, key: &SharedString, window: &Window, cx: &App) -> bool {
        self.row_focus
            .get(key)
            .is_some_and(|focus| focus.contains_focused(window, cx))
    }
}

/// Where to scroll for `target`: its section heading with it when both fit
/// in view, else the row alone.
fn aim_at(
    target: Target,
    slots: &[Slot],
    tops: &[f32],
    heights: &[f32],
    viewport: f32,
) -> Option<Aim> {
    let frames = SETTLE_FRAMES;
    match target {
        Target::Section(id) => {
            let slot = Slot::Heading(id);
            slots.contains(&slot).then_some(Aim {
                slot,
                align: Align::Top,
                frames,
            })
        }
        Target::Row(key) => {
            let at = slots
                .iter()
                .position(|s| matches!(s, Slot::Row(k) if *k == key))?;
            let heading = slots[..at]
                .iter()
                .rposition(|s| matches!(s, Slot::Heading(_)))
                .unwrap_or(at);
            let fits = tops[at] + heights[at] - tops[heading] <= viewport;
            Some(match fits {
                true => Aim {
                    slot: slots[heading].clone(),
                    align: Align::Top,
                    frames,
                },
                false => Aim {
                    slot: slots[at].clone(),
                    align: Align::Nearest,
                    frames,
                },
            })
        }
    }
}

/// The row `key` and the [`TAB_REACH`] rows with a stop nearest it on each side;
/// the rows between them have none, so Tab never needs them laid out.
fn reach(slots: &[Slot], stops: &[bool], key: &SharedString) -> Vec<usize> {
    let Some(at) = slots
        .iter()
        .position(|s| matches!(s, Slot::Row(k) if k == key))
    else {
        return Vec::new();
    };
    let before = (0..at).rev().filter(|&i| stops[i]).take(TAB_REACH);
    let after = (at + 1..slots.len()).filter(|&i| stops[i]).take(TAB_REACH);
    before.chain([at]).chain(after).collect()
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

fn row_element(row: SettingRow, hit: Hit, flash: Option<u32>, focus: &FocusHandle) -> AnyElement {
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
        .track_focus(focus)
        // The handle is for finding the focused row, not a place to click into.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (m, p) = (theme::metrics(), palette());
        let (search, query, scroll, active) = {
            let state = self.state.read(cx);
            (
                state.search.clone(),
                state.query.clone(),
                state.scroll.clone(),
                state.active.clone(),
            )
        };
        let nav: Vec<_> = self
            .sections
            .iter()
            .map(|s| (s.id.clone(), s.label.clone(), s.glyph.clone()))
            .collect();
        let mut entries = Vec::new();
        for Visible { section, rows } in visible(self.sections, &query) {
            entries.push(Entry::Heading(section.id, section.label));
            entries.extend(rows.into_iter().map(|(row, hit)| Entry::Row(row, hit)));
        }
        let empty = entries.is_empty();
        let children = self
            .state
            .update(cx, |state, cx| state.frame(entries, window, cx));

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

    /// `one_stop`: every row but b0 is locked, as an admin policy could leave them.
    struct Host(Entity<SettingsState>, usize, bool);
    impl gpui_kit::Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let long = (0..self.1).fold(
                SettingsSection::new("b", "Long", Glyph::Settings),
                |s, i| {
                    let row = SettingRow::new(format!("b{i}"), format!("Row {i}"));
                    // A run of rows with no stop, longer than the laid-out window.
                    s.row(match i {
                        _ if self.2 && i > 0 => row.locked("Policy").control(text::small("locked")),
                        1..=14 => row,
                        15..=30 => row.locked("Fixed").control(text::small("locked")),
                        _ => row.control(crate::Button::new(format!("go{i}"), "Go")),
                    })
                },
            );
            let view = SettingsView::new("settings", &self.0)
                .section(
                    SettingsSection::new("a", "Short", Glyph::Settings)
                        .row(SettingRow::new("a0", "First")),
                )
                .section(long);
            div().w(px(1000.)).h(px(320.)).child(view)
        }
    }

    type Win = crate::testing::TestWindow<Host>;

    fn open(cx: &mut gpui_kit::TestAppContext, rows: usize) -> Win {
        open_with(cx, rows, false)
    }

    fn open_with(cx: &mut gpui_kit::TestAppContext, rows: usize, one_stop: bool) -> Win {
        let mut window = crate::testing::open_view(cx, move |window, cx| {
            Host(cx.new(|cx| SettingsState::new(window, cx)), rows, one_stop)
        });
        settle(&mut window);
        window
    }

    /// Frames until measured heights and scroll aims have converged.
    fn settle(window: &mut Win) {
        for _ in 0..=SETTLE_FRAMES {
            window.draw();
            if window.update_view(|host, _, cx| host.0.read(cx).aim.is_none()) {
                break;
            }
        }
        window.draw();
    }

    /// What the last frame laid out, as (key, whole in the viewport).
    fn laid_out(window: &mut Win) -> Vec<(String, bool)> {
        window.update_view(|host, _, cx| {
            let state = host.0.read(cx);
            let view = state.scroll.bounds();
            state
                .shown
                .iter()
                .filter_map(|shown| {
                    let key = match &shown.slot {
                        Slot::Heading(id) => format!("heading {id}"),
                        Slot::Row(key) => key.to_string(),
                    };
                    let b = state.scroll.bounds_for_item(shown.child)? + state.scroll.offset();
                    Some((
                        key,
                        b.top() >= view.top() - px(2.) && b.bottom() <= view.bottom(),
                    ))
                })
                .collect()
        })
    }

    fn whole(window: &mut Win, key: &str) -> bool {
        laid_out(window).iter().any(|(k, whole)| k == key && *whole)
    }

    fn extent(window: &mut Win) -> f32 {
        window.update_view(|host, _, cx| host.0.read(cx).scroll.max_offset().y.as_f32())
    }

    fn reveal(window: &mut Win, key: &'static str) {
        window.update_view(|host, window, cx| {
            host.0.update(cx, |state, cx| state.reveal(key, window, cx))
        });
        settle(window);
    }

    #[gpui_kit::test]
    fn frame_work_does_not_grow_with_the_rows_off_screen(cx: &mut gpui_kit::TestAppContext) {
        let mut laid = Vec::new();
        let mut extents = Vec::new();
        for rows in [60, 400, 2000] {
            let mut window = open(cx, rows);
            laid.push(laid_out(&mut window).len());
            extents.push(extent(&mut window));
        }
        // One row has a stop and 999 are locked: holding focus must not lay them out.
        let mut window = open_with(cx, 1000, true);
        window.click("go0");
        settle(&mut window);
        laid.push(laid_out(&mut window).len());
        assert!(laid[0] < 30, "{laid:?}");
        assert_eq!(laid[0], laid[1], "{laid:?}");
        assert_eq!(laid[0], laid[2], "{laid:?}");
        assert!(laid[3] <= laid[0] + 2, "{laid:?}");
        // The scroll bar still spans every row: seven times the rows, over six times the range.
        assert!(extents[2] > extents[0] * 6., "{extents:?}");
    }

    #[gpui_kit::test]
    fn reveal_shows_the_row_and_its_heading_only_when_both_fit(cx: &mut gpui_kit::TestAppContext) {
        let mut window = open(cx, 200);
        for (key, heading, heading_shown) in [
            ("a0", "heading a", true),
            ("b199", "heading b", false),
            ("b1", "heading b", true),
            ("b100", "heading b", false),
        ] {
            reveal(&mut window, key);
            assert!(whole(&mut window, key), "{key}: row");
            assert_eq!(whole(&mut window, heading), heading_shown, "{key}: heading");
            assert!(laid_out(&mut window).len() < 30, "{key}: rows laid out");
        }
    }

    #[gpui_kit::test]
    fn search_finds_rows_that_were_off_screen(cx: &mut gpui_kit::TestAppContext) {
        let mut window = open(cx, 200);
        for (query, expected) in [
            ("Row 150", vec!["b150"]),
            ("zzz", vec![]),
            ("b19", vec!["b19", "b190", "b191", "b192", "b193", "b194"]),
        ] {
            window.update_view(|host, window, cx| {
                host.0
                    .update(cx, |state, cx| state.set_query(query, window, cx))
            });
            settle(&mut window);
            let rows: Vec<_> = laid_out(&mut window)
                .into_iter()
                .filter(|(key, _)| !key.starts_with("heading"))
                .map(|(key, _)| key)
                .collect();
            assert_eq!(
                &rows[..expected.len().min(rows.len())],
                &expected[..],
                "{query}"
            );
        }
    }

    #[gpui_kit::test]
    fn tab_reaches_rows_that_were_off_screen_and_back(cx: &mut gpui_kit::TestAppContext) {
        let mut window = open(cx, 200);
        window.click("go0");
        for (forward, steps, expected) in [(true, 4, "b34"), (false, 2, "b32")] {
            assert!(!forward || !whole(&mut window, expected), "off screen");
            for _ in 0..steps {
                window.update(|window, cx| match forward {
                    true => window.focus_next(cx),
                    false => window.focus_prev(cx),
                });
                window.draw();
            }
            settle(&mut window);
            let focused = window.update_view(|host, _, cx| host.0.read(cx).focused.clone());
            assert_eq!(focused.as_deref(), Some(expected), "{forward}");
            assert!(whole(&mut window, expected), "{forward}: in view");
            assert!(laid_out(&mut window).len() < 30, "{forward}: rows laid out");
        }
    }

    #[gpui_kit::test]
    fn a_click_on_a_row_leaves_focus_where_it_was(cx: &mut gpui_kit::TestAppContext) {
        let mut window = open(cx, 60);
        window.click("go0");
        let focus = |window: &mut Win| window.update(|w, cx| w.focused(cx));
        let before = focus(&mut window);
        assert!(before.is_some());
        let row = window.update_view(|host, _, cx| {
            let state = host.0.read(cx);
            let child = (state.shown.iter()).find(|s| s.slot == Slot::Row("b3".into()));
            let bounds = state
                .scroll
                .bounds_for_item(child.expect("b3 is laid out").child);
            bounds.expect("b3 is painted") + state.scroll.offset()
        });
        window.click_at(row.center());
        assert!(focus(&mut window) == before, "focus moved");
    }

    #[gpui_kit::test]
    fn set_query_filters_and_reveal_clears_it(cx: &mut gpui_kit::TestAppContext) {
        let mut window = open(cx, 60);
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
