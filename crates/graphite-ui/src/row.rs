//! The row language lists, tables and trees share: full-width rows with a
//! hairline separator, the fills and marks of each state, the trailing edge,
//! the disclosure chevron and the tri-state checkbox of tree rows and cells.
use super::button::{Click, focus_ring, tooltip};
use crate::icons::{Glyph, icon};
use crate::theme::{self, palette};
use gpui_kit::base::{Checkbox, CheckboxIndicator, CheckboxState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, ElementId, Hsla, InteractiveElement, IntoElement,
    ParentElement, Refineable, RenderOnce, Role, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Window, div, px, rems, transparent_black,
};

/// The hover group of a row; descendants reveal themselves with [`revealed`].
const GROUP: &str = "graphite-row";

#[derive(Clone, Copy)]
pub(crate) struct RowState {
    pub selected: bool,
    /// The keyboard cursor is on this row.
    pub cursor: bool,
    /// The list holds focus; a selection elsewhere reads as inactive.
    pub active: bool,
    pub disabled: bool,
    pub striped: bool,
}

impl Default for RowState {
    fn default() -> Self {
        Self {
            selected: false,
            cursor: false,
            active: true,
            disabled: false,
            striped: false,
        }
    }
}

impl RowState {
    fn fill(&self) -> Hsla {
        let p = palette();
        match (self.selected, self.active) {
            (true, true) => p.row_selected,
            (true, false) => p.row_inactive,
            _ if self.striped => p.row_stripe,
            _ => transparent_black(),
        }
    }
}

/// A row container: it owns the fill, separator, selection bar, cursor outline
/// and click of one row, and lays its children out in a line.
#[derive(IntoElement)]
pub(crate) struct RowFrame {
    id: ElementId,
    height: f32,
    role: Role,
    state: RowState,
    separator: bool,
    focusable: bool,
    expanded: Option<bool>,
    level: Option<usize>,
    label: Option<SharedString>,
    tooltip: Option<SharedString>,
    on_click: Option<Click>,
    style: StyleRefinement,
    children: Vec<AnyElement>,
}

impl RowFrame {
    pub fn new(id: impl Into<ElementId>, height: f32, role: Role) -> Self {
        Self {
            id: id.into(),
            height,
            role,
            state: RowState::default(),
            separator: true,
            focusable: false,
            expanded: None,
            level: None,
            label: None,
            tooltip: None,
            on_click: None,
            style: StyleRefinement::default(),
            children: Vec::new(),
        }
    }
    pub fn state(mut self, state: RowState) -> Self {
        self.state = state;
        self
    }
    pub fn separator(mut self, separator: bool) -> Self {
        self.separator = separator;
        self
    }
    /// A clickable row takes keyboard focus and activates on Enter and Space.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
    /// The open state a branch row reports, and its depth counted from one.
    pub fn branch(mut self, expanded: Option<bool>, level: usize) -> Self {
        self.expanded = expanded;
        self.level = Some(level);
        self
    }
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
    pub fn tooltip(mut self, text: Option<SharedString>) -> Self {
        self.tooltip = text;
        self
    }
    pub fn on_click(mut self, on_click: Option<Click>) -> Self {
        self.on_click = on_click;
        self
    }
}

impl Styled for RowFrame {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl ParentElement for RowFrame {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for RowFrame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let state = self.state;
        let clickable = self.on_click.is_some() && !state.disabled;
        let focus = (clickable && self.focusable).then(|| {
            window
                .use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle())
                .read(cx)
                .clone()
        });
        let cursor = state.cursor
            || focus
                .as_ref()
                .is_some_and(|focus| focus.is_focused(window) && window.last_input_was_keyboard());
        let mut row = div()
            .id(self.id)
            .group(GROUP)
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(self.height))
            .bg(state.fill())
            .text_size(px(theme::typography().body))
            .text_color(p.text);
        row.style().refine(&self.style);
        let row = row
            .role(self.role)
            .aria_selected(state.selected)
            .when_some(self.label, |this, label| this.aria_label(label))
            .when_some(self.expanded, |this, open| this.aria_expanded(open))
            .when_some(self.level, |this, level| this.aria_level(level))
            .when(state.disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .when(clickable && !state.selected, |this| {
                this.hover(|style| style.bg(p.hover))
            })
            .when_some(focus, |this, focus| this.track_focus(&focus))
            .when_some(self.on_click, |this, f| {
                this.on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    if clickable {
                        f(event, window, cx);
                    }
                })
            })
            .when(self.separator, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(1.))
                        .bg(p.border),
                )
            })
            .when(state.selected, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(theme::metrics().row_bar))
                        .bg(if state.active { p.accent } else { p.faint }),
                )
            })
            .children(self.children)
            .when(cursor, |this| {
                this.child(div().absolute().inset_0().border_1().border_color(p.accent))
            });
        tooltip(row, self.tooltip)
    }
}

/// Shows `element` only while its row is hovered, unless `shown` already.
pub(crate) fn revealed(element: Div, shown: bool) -> Div {
    if shown {
        element
    } else {
        element
            .invisible()
            .group_hover(GROUP, |style| style.visible())
    }
}

/// The trailing edge of a row: content that is always there, then actions
/// shown only while the row is hovered or `shown`.
pub(crate) fn trailing(
    persistent: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    shown: bool,
) -> Option<Div> {
    let group = || {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(theme::metrics().s4))
    };
    if persistent.is_empty() && actions.is_empty() {
        return None;
    }
    Some(
        group()
            .children(persistent)
            .when(!actions.is_empty(), |this| {
                this.child(revealed(group().children(actions), shown))
            }),
    )
}

/// The disclosure mark of a branch, a section or an accordion panel.
pub(crate) fn chevron(open: bool) -> Div {
    let glyph = if open {
        Glyph::ChevronDown
    } else {
        Glyph::ChevronRight
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(theme::metrics().chevron))
        .rounded(px(theme::metrics().s4))
        .text_color(palette().muted)
        .child(icon(glyph, theme::metrics().chevron_icon))
}

type Checked = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A tri-state checkbox without a label, for a table cell or a tree row.
/// Its click never reaches the row behind it.
#[derive(IntoElement)]
pub struct Check {
    id: ElementId,
    state: CheckboxState,
    label: SharedString,
    disabled: bool,
    tab_stop: bool,
    on_change: Option<Checked>,
}

impl Check {
    pub fn new(
        id: impl Into<ElementId>,
        state: impl Into<CheckState>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.into().0,
            label: label.into(),
            disabled: false,
            tab_stop: true,
            on_change: None,
        }
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// Leave the checkbox out of Tab order, as inside a list with its own keys.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }
    /// Runs on activation; the event carries the Shift that extends a range.
    pub fn on_change(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(f));
        self
    }
}

/// A checkbox state from either a `bool` or a tri-state value.
pub struct CheckState(CheckboxState);

impl From<bool> for CheckState {
    fn from(checked: bool) -> Self {
        Self(if checked {
            CheckboxState::Checked
        } else {
            CheckboxState::Unchecked
        })
    }
}

impl From<CheckboxState> for CheckState {
    fn from(state: CheckboxState) -> Self {
        Self(state)
    }
}

impl RenderOnce for Check {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let mark = match self.state {
            CheckboxState::Unchecked => None,
            CheckboxState::Checked => Some(
                icon(Glyph::Check, theme::metrics().check_mark)
                    .text_color(p.on_accent)
                    .into_any_element(),
            ),
            CheckboxState::Indeterminate => Some(
                div()
                    .w(px(theme::metrics().s8))
                    .h(px(theme::metrics().s2))
                    .rounded_full()
                    .bg(p.on_accent)
                    .into_any_element(),
            ),
        };
        let filled = |style: gpui_kit::base::StateStyle| style.bg(p.accent).border_color(p.accent);
        Checkbox::new(self.id)
            .state(self.state)
            .disabled(self.disabled)
            .tab_stop(self.tab_stop)
            .accessibility_label(self.label)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(theme::metrics().check_box))
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(transparent_black())
            .styles(|styles| {
                styles.disabled(|style| style.opacity(theme::palette().alpha.disabled))
            })
            .focus_visible(focus_ring)
            .when_some(self.on_change, |this, f| {
                this.on_change(move |_, event, window, cx| {
                    cx.stop_propagation();
                    f(event, window, cx);
                })
            })
            .child(
                CheckboxIndicator::new()
                    .state(self.state)
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(rems(1.))
                    .rounded(px(theme::metrics().s4))
                    .border_1()
                    .border_color(p.border_strong)
                    .bg(p.surface)
                    .styles(|styles| styles.checked(filled).indeterminate(filled))
                    .children(mark),
            )
    }
}
