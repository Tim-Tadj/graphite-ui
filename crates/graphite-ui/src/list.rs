//! Scrolling lists, their rows and the empty state shown in their place.
use super::button::Click;
use super::row::{self, RowFrame, RowState};
use super::section::Section;
use super::status::tag;
use super::text::{self, TextExt};
use crate::RunCommand;
use crate::clipboard::{self, is_copy_command, is_copy_key};
use crate::icons::{icon, icon_at};
use crate::scroll::{self, Handle, ScrollbarExt, ScrollbarStyle, scroll_area};
use crate::theme::{self, palette};
use crate::typing::ContainerKeys;
use gpui_kit::component::IconNamed;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Div, ElementId, FocusHandle,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, RenderOnce,
    Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, UniformListScrollHandle,
    Window, div, px, uniform_list,
};
use std::ops::Range;
use std::rc::Rc;

pub(crate) type KeyAction = Box<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;
type RenderRows = Box<dyn Fn(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static>;

/// Rows built on demand: only the visible range of `count` equal-height rows.
struct Uniform {
    count: usize,
    scroll: UniformListScrollHandle,
    render: RenderRows,
}

/// A scrolling column of full-width `ListRow`s (or `list_section` captions).
#[derive(IntoElement)]
pub struct List {
    id: ElementId,
    rows: Vec<AnyElement>,
    uniform: Option<Uniform>,
    scroll: Option<ScrollHandle>,
    focus: Option<FocusHandle>,
    on_delete: Option<KeyAction>,
    on_copy: Option<KeyAction>,
    copy_text: Option<CopyText>,
    on_key: Option<KeyAction>,
    on_click_empty: Option<Click>,
    scrollbar: ScrollbarStyle,
}

impl ScrollbarExt for List {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

type CopyText = Rc<dyn Fn(&mut Window, &mut App) -> Option<String>>;

impl List {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            rows: Vec::new(),
            uniform: None,
            scroll: None,
            focus: None,
            on_delete: None,
            on_copy: None,
            copy_text: None,
            on_key: None,
            on_click_empty: None,
            scrollbar: ScrollbarStyle::default(),
        }
    }

    /// A virtual list of `count` rows of one height; `render` builds a range.
    pub fn uniform(
        id: impl Into<ElementId>,
        count: usize,
        scroll: &UniformListScrollHandle,
        render: impl Fn(Range<usize>, &mut Window, &mut App) -> Vec<AnyElement> + 'static,
    ) -> Self {
        Self {
            uniform: Some(Uniform {
                count,
                scroll: scroll.clone(),
                render: Box::new(render),
            }),
            ..Self::new(id)
        }
    }

    /// Scrolls a list of children through `handle`, so a keyboard move can
    /// bring a row into view with `scroll_to_item` and its place among them.
    pub fn scroll(mut self, handle: &ScrollHandle) -> Self {
        self.scroll = Some(handle.clone());
        self
    }

    /// The list takes this focus on any click, so its keys work while rows scroll away.
    pub fn focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// Runs when Delete is pressed while the list or one of its rows has focus.
    pub fn on_delete(mut self, f: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_delete = Some(Box::new(f));
        self
    }

    /// Runs on Ctrl+C while the list has focus.
    pub fn on_copy(mut self, f: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_copy = Some(Box::new(f));
        self
    }

    /// The text of the selected rows, which the list writes to the clipboard
    /// on Ctrl+C and on the `edit.copy` command while it has focus; `None`
    /// copies nothing. A list cannot read its rows, so the application says.
    pub fn copy_text(
        mut self,
        f: impl Fn(&mut Window, &mut App) -> Option<String> + 'static,
    ) -> Self {
        self.copy_text = Some(Rc::new(f));
        self
    }

    /// Any other key while the list has focus; call `stop_propagation` when handled.
    pub fn on_key(mut self, f: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_key = Some(Box::new(f));
        self
    }

    /// Runs on a click in the list that lands on no clickable row, such as
    /// the space under the last one, where a selection is cleared.
    pub fn on_click_empty(
        mut self,
        f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click_empty = Some(Box::new(f));
        self
    }
}

fn copy_rows(f: &CopyText, window: &mut Window, cx: &mut App) -> bool {
    let text = f(window, cx).filter(|text| !text.is_empty());
    text.map(|text| clipboard::write(text, cx)).is_some()
}

impl ParentElement for List {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.rows.extend(elements);
    }
}

impl RenderOnce for List {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (on_delete, on_copy, on_key) = (self.on_delete, self.on_copy, self.on_key);
        let (copy_keys, copy_command) = (self.copy_text.clone(), self.copy_text);
        let keys = move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
            if is_copy_key(event, cx)
                && copy_keys.as_ref().is_some_and(|f| copy_rows(f, window, cx))
            {
                cx.stop_propagation();
                return;
            }
            let keystroke = &event.keystroke;
            let action = match keystroke.key.as_str() {
                "delete" => on_delete.as_ref(),
                "c" if keystroke.modifiers.secondary(cx) => on_copy.as_ref(),
                _ => None,
            };
            match action {
                Some(action) => {
                    cx.stop_propagation();
                    action(event, window, cx);
                }
                None => {
                    if let Some(on_key) = &on_key {
                        on_key(event, window, cx);
                    }
                }
            }
        };
        let (focus, on_click_empty, style) = (self.focus, self.on_click_empty, self.scrollbar);
        let attach = move |element: Div| {
            let mut element =
                element
                    .on_container_key(keys)
                    .on_action(move |action: &RunCommand, window, cx| {
                        let copied = is_copy_command(action)
                            && copy_command
                                .as_ref()
                                .is_some_and(|f| copy_rows(f, window, cx));
                        if !copied {
                            cx.propagate();
                        }
                    });
            if let Some(on_click_empty) = on_click_empty {
                element.interactivity().on_click(on_click_empty);
            }
            match focus {
                Some(focus) => element
                    .track_focus(&focus)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        window.focus(&focus, cx)
                    }),
                None => element,
            }
        };
        match self.uniform {
            Some(Uniform {
                count,
                scroll,
                render,
            }) => {
                let row = scroll
                    .0
                    .borrow()
                    .last_item_size
                    .filter(|_| count > 0)
                    .map(|size| size.contents.height / count as f32);
                let handle = Handle::new(&scroll);
                let handle = row.map_or(handle.clone(), |row| handle.step(row));
                attach(div().relative().flex_1().min_h_0())
                    .id(self.id.clone())
                    .child(scroll::frame(
                        self.id.clone(),
                        style,
                        uniform_list((self.id, "rows"), count, render)
                            .track_scroll(&scroll)
                            .size_full(),
                        Some(handle),
                        None,
                    ))
                    .into_any_element()
            }
            None => match self.scroll {
                Some(scroll) => attach(div().relative().flex_1().min_h_0())
                    .id(self.id.clone())
                    .child(scroll::frame(
                        self.id.clone(),
                        style,
                        text::column()
                            .id((self.id, "rows"))
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .children(self.rows),
                        Some(Handle::new(&scroll)),
                        None,
                    ))
                    .into_any_element(),
                None => scroll_area(self.id, attach(text::column()).children(self.rows))
                    .scrollbar(style)
                    .into_any_element(),
            },
        }
    }
}

/// A caption band that groups rows inside a `List`: either the rows that
/// follow it, or its own children, which [`Section::open`] can collapse.
pub fn list_section(label: impl Into<SharedString>) -> Section {
    let label = label.into();
    Section::new(label.clone(), label).band().fixed()
}

/// One full-width row: a container, so trailing actions are its siblings'
/// peers rather than buttons nested in a button.
#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    primary: SharedString,
    secondary: Option<SharedString>,
    index: Option<usize>,
    leading: Option<AnyElement>,
    tag: Option<SharedString>,
    meta: Option<SharedString>,
    trailing: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    mono: bool,
    two_line: bool,
    separator: bool,
    state: RowState,
    tooltip: Option<SharedString>,
    on_click: Option<Click>,
}

impl ListRow {
    pub fn new(id: impl Into<ElementId>, primary: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            primary: primary.into(),
            secondary: None,
            index: None,
            leading: None,
            tag: None,
            meta: None,
            trailing: Vec::new(),
            actions: Vec::new(),
            mono: false,
            two_line: false,
            separator: true,
            state: RowState::default(),
            tooltip: None,
            on_click: None,
        }
    }
    /// A second, small muted line; the row becomes two-line.
    pub fn secondary(mut self, text: impl Into<SharedString>) -> Self {
        self.secondary = Some(text.into());
        self
    }
    /// Two-line height without a second line, so one list keeps one row height.
    pub fn two_line(mut self) -> Self {
        self.two_line = true;
        self
    }
    /// A right-aligned ordinal before the content.
    pub fn index(mut self, index: usize) -> Self {
        self.index = Some(index);
        self
    }
    pub fn icon(self, glyph: impl IconNamed) -> Self {
        self.leading(icon(glyph, theme::metrics().icon).faint())
    }
    /// Any leading element: a status dot, a tone icon or a drag grip.
    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }
    pub fn tag(mut self, label: impl Into<SharedString>) -> Self {
        self.tag = Some(label.into());
        self
    }
    /// Small muted text at the end of the row.
    pub fn meta(mut self, text: impl Into<SharedString>) -> Self {
        self.meta = Some(text.into());
        self
    }
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self
    }
    pub fn selected(mut self, selected: bool) -> Self {
        self.state.selected = selected;
        self
    }
    /// Whether the list holds focus; a selection in an unfocused list is grey.
    pub fn focused(mut self, focused: bool) -> Self {
        self.state.active = focused;
        self
    }
    /// Outlines the row the list's keyboard cursor is on.
    pub fn cursor(mut self, cursor: bool) -> Self {
        self.state.cursor = cursor;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.state.disabled = disabled;
        self
    }
    /// Drop the hairline under the row.
    pub fn separator(mut self, separator: bool) -> Self {
        self.separator = separator;
        self
    }
    /// The zebra fill of every other row in a list without separators.
    pub fn striped(mut self, striped: bool) -> Self {
        self.state.striped = striped;
        self
    }
    /// A trailing action shown only while the row is hovered, selected or
    /// under the cursor; children stay visible before it.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }
    /// Hover text, e.g. the full path a truncated line stands for.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
    /// Without this the row is static: no hover and no pointer affordance.
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Leads with a grip that drags `value`, shown as `label`; rows built
    /// this way accept a dropped `T` through `on_drop`.
    pub fn reorderable<T: 'static>(
        mut self,
        value: T,
        label: impl Into<SharedString>,
        on_drop: impl Fn(&T, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let label = label.into();
        let id = self.id.clone();
        self.leading = Some(
            drag_grip()
                .id((id.clone(), "grip"))
                .h_full()
                .justify_center()
                .cursor_grab()
                .on_drag(value, move |_, _, _, cx| {
                    let label = label.clone();
                    cx.new(|_| DragPreview(label))
                })
                .into_any_element(),
        );
        div()
            .id((id, "drop"))
            .w_full()
            .drag_over::<T>(|style, _, _, _| style.bg(palette().hover))
            .on_drop(on_drop)
            .child(self)
    }
}

/// The chip that follows the pointer while rows are dragged.
pub(crate) struct DragPreview(pub SharedString);

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drag_chip(self.0.clone())
    }
}

pub(crate) fn drag_chip(label: SharedString) -> Div {
    let p = palette();
    div()
        .px(px(theme::metrics().s8))
        .py(px(theme::metrics().s4))
        .rounded(px(theme::metrics().radius))
        .border_1()
        .border_color(p.border_strong)
        .bg(p.surface)
        .shadow_md()
        .text_size(px(theme::typography().body))
        .text_color(p.text)
        .child(label)
}

/// Trailing content that is always visible: badges, toggles or actions.
impl ParentElement for ListRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.trailing.extend(elements);
    }
}

impl RenderOnce for ListRow {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let state = self.state;
        let name: SharedString = match &self.secondary {
            Some(secondary) => format!("{} · {secondary}", self.primary).into(),
            None => self.primary.clone(),
        };
        let primary = if self.mono {
            text::mono(self.primary)
        } else {
            text::body(self.primary)
        };
        let headline = text::row()
            .gap(px(theme::metrics().s8))
            .child(primary)
            .children(self.tag.map(tag));
        let height = if self.two_line || self.secondary.is_some() {
            theme::metrics().row_two
        } else {
            theme::metrics().row
        };
        let role = if self.on_click.is_some() {
            Role::ListBoxOption
        } else {
            Role::ListItem
        };
        RowFrame::new(self.id, height, role)
            .state(state)
            .separator(self.separator)
            .focusable(true)
            .label(name)
            .tooltip(self.tooltip)
            .on_click(self.on_click)
            .px(px(theme::metrics().s8))
            .gap(px(theme::metrics().s8))
            .children(self.index.map(|index| {
                text::small(index.to_string())
                    .flex_none()
                    .w(px(theme::metrics().index_column))
                    .text_right()
                    .tabular()
                    .faint()
            }))
            .children(self.leading)
            .child(
                text::column()
                    .flex_1()
                    .child(headline)
                    .children(self.secondary.map(text::small)),
            )
            .children(self.meta.map(|meta| text::small(meta).flex_none()))
            .children(row::trailing(
                self.trailing,
                self.actions,
                state.selected || state.cursor,
            ))
    }
}

/// Six dots marking a row that can be reordered.
pub fn drag_grip() -> Div {
    let dot = || div().size(px(2.)).rounded_full().bg(palette().faint);
    let pair = || div().flex().gap(px(2.)).child(dot()).child(dot());
    text::column()
        .flex_none()
        .gap(px(2.))
        .child(pair())
        .child(pair())
        .child(pair())
}

#[derive(IntoElement)]
pub struct EmptyState {
    glyph: SharedString,
    title: SharedString,
    hint: Option<SharedString>,
    action: Option<AnyElement>,
}

impl EmptyState {
    pub fn new(glyph: impl IconNamed, title: impl Into<SharedString>) -> Self {
        Self {
            glyph: glyph.path(),
            title: title.into(),
            hint: None,
            action: None,
        }
    }
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        text::column()
            .flex_1()
            .items_center()
            .justify_center()
            .p(px(theme::metrics().s16))
            .gap(px(theme::metrics().s4))
            .child(icon_at(self.glyph, theme::metrics().empty_icon).faint())
            .child(text::label(self.title).pt(px(theme::metrics().s4)))
            .children(self.hint.map(|hint| text::hint(hint).text_center()))
            .children(
                self.action
                    .map(|action| div().pt(px(theme::metrics().s8)).child(action)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::{RowSelection, walk};
    use gpui_kit::{TestAppContext, point};
    use std::cell::Cell;
    use std::rc::Rc;

    struct Drawings {
        built: Rc<Cell<usize>>,
        scroll: UniformListScrollHandle,
    }

    impl Render for Drawings {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let built = self.built.clone();
            div().size_full().flex().flex_col().child(List::uniform(
                "drawings",
                5_000,
                &self.scroll,
                move |range, _, _| {
                    built.set(built.get() + range.len());
                    range
                        .map(|row| {
                            ListRow::new(("drawing", row), format!("Drawing {row}.dwg"))
                                .index(row + 1)
                                .secondary(r"C:\Projects\Site")
                                .into_any_element()
                        })
                        .collect()
                },
            ))
        }
    }

    #[gpui_kit::test]
    fn a_five_thousand_row_list_builds_only_visible_rows(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let built = Rc::new(Cell::new(0));
        let (_, window) = cx.add_window_view(|_, _| Drawings {
            built: built.clone(),
            scroll: UniformListScrollHandle::new(),
        });
        window.update(|window, cx| window.draw(cx).clear(cx));
        let built = built.get();
        assert!(built > 0 && built < 100, "{built} of 5,000 rows built");
    }

    struct Sheets {
        focus: FocusHandle,
        selection: RowSelection,
    }

    impl Render for Sheets {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let focused = self.focus.contains_focused(window, cx);
            let visible = || (0..walk::ROWS).collect::<Vec<_>>();
            let rows = visible().into_iter().map(|row| {
                ListRow::new(("sheet", row), format!("A-10{row}"))
                    .selected(self.selection.contains(row))
                    .focused(focused)
                    .cursor(focused && self.selection.is_cursor(row))
                    .on_click(cx.listener(move |this, event, _, cx| {
                        this.selection.click(row, event, &visible(), cx);
                        cx.notify();
                    }))
            });
            div().size_full().flex().flex_col().child(
                List::new("sheets")
                    .focus(&self.focus)
                    .on_key(cx.listener(move |this, event, _, cx| {
                        if this.selection.key_down(event, &visible(), cx).is_some() {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
                    .on_click_empty(cx.listener(|this, _, _, cx| {
                        this.selection.clear();
                        cx.notify();
                    }))
                    .children(rows),
            )
        }
    }

    #[gpui_kit::test]
    fn clicks_and_keys_select_rows_through_the_window(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx) = cx.add_window_view(|_, cx| Sheets {
            focus: cx.focus_handle(),
            selection: RowSelection::default(),
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        walk::run(
            cx,
            |row| {
                let row = row.unwrap_or(walk::ROWS + 1);
                point(px(40.), px(theme::metrics().row * (row as f32 + 0.5)))
            },
            |cx| {
                view.read_with(cx, |view, _| {
                    view.selection.rows().iter().copied().collect()
                })
            },
        );
    }
}
