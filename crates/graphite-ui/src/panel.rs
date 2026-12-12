//! Surfaces: panels with headers, and the page, action and status bands.
use super::status::count_badge;
use super::text::{self, TextExt};
use crate::strings::Text;
use crate::theme::{self, Tone, palette};
use crate::{Glyph, Menu, MenuButton};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Div, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled,
    Window, div, px,
};

/// A bordered surface column; add a `PanelHeader`, toolbars and a body.
pub fn panel() -> Div {
    let p = palette();
    text::column()
        .overflow_hidden()
        .rounded(px(theme::components().panel.radius))
        .border_1()
        .border_color(p.border)
        .bg(p.surface)
}

/// A row under the header for filters and secondary actions.
pub fn panel_toolbar() -> Div {
    text::row()
        .flex_none()
        .px(px(theme::metrics().s8))
        .py(px(theme::metrics().s6))
        .border_b_1()
        .border_color(palette().border)
}

/// Padded panel content for anything that is not a list.
pub fn panel_body() -> Div {
    text::column()
        .p(px(theme::components().panel.padding))
        .gap(px(theme::metrics().s8))
}

#[derive(IntoElement)]
pub struct PanelHeader {
    title: SharedString,
    count: Option<SharedString>,
    actions: Vec<AnyElement>,
    overflow: Option<AnyElement>,
}

impl PanelHeader {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            count: None,
            actions: Vec::new(),
            overflow: None,
        }
    }
    /// A [`Toolbar`](crate::Toolbar) or any row of icon buttons, at the end of the header.
    pub fn actions(mut self, toolbar: impl IntoElement) -> Self {
        self.actions.push(toolbar.into_any_element());
        self
    }
    /// A "more" button after the actions that opens the menu `build` returns.
    pub fn overflow(mut self, build: impl Fn(&mut Window, &mut App) -> Menu + 'static) -> Self {
        let label = Text::MoreOptions.fill(&[("label", &self.title)]);
        let id = ElementId::Name(format!("panel-overflow-{}", self.title).into());
        self.overflow = Some(
            MenuButton::icon_only(id, Glyph::More, label)
                .ghost()
                .small()
                .align_end()
                .menu(build)
                .into_any_element(),
        );
        self
    }
    pub fn count(mut self, count: impl Into<SharedString>) -> Self {
        self.count = Some(count.into());
        self
    }
    /// Counts the rows under the header, or how many of them are selected.
    pub fn selected(self, selected: usize, total: usize) -> Self {
        self.count(if selected == 0 {
            total.to_string()
        } else {
            format!("{selected} of {total} selected")
        })
    }
}

impl ParentElement for PanelHeader {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.actions.extend(elements);
    }
}

impl RenderOnce for PanelHeader {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        text::row()
            .flex_none()
            .h(px(theme::components().panel.header))
            .pl(px(theme::metrics().s12))
            .pr(px(theme::metrics().s6))
            .gap(px(theme::metrics().s8))
            .border_b_1()
            .border_color(palette().border)
            .child(text::heading(self.title))
            .children(self.count.map(|count| count_badge(count).flex_shrink(1.)))
            .child(text::spacer())
            .child(
                text::row()
                    .flex_none()
                    .gap(px(theme::metrics().s2))
                    .children(self.actions)
                    .children(self.overflow),
            )
    }
}

/// The band under a panel body: a line of small text and trailing controls.
#[derive(IntoElement)]
pub struct PanelFooter {
    text: SharedString,
    trailing: Vec<AnyElement>,
}

impl PanelFooter {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            trailing: Vec::new(),
        }
    }
}

impl ParentElement for PanelFooter {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.trailing.extend(elements);
    }
}

impl RenderOnce for PanelFooter {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        text::row()
            .flex_none()
            .h(px(theme::panel::FOOTER_H))
            .px(px(theme::panel::PAD_X))
            .gap(px(theme::metrics().s8))
            .border_t_1()
            .border_color(palette().border)
            .child(text::small(self.text).muted())
            .child(text::spacer())
            .children(self.trailing)
    }
}

fn band(leading: Vec<AnyElement>, trailing: Vec<AnyElement>) -> Div {
    text::row()
        .flex_none()
        .px(px(theme::metrics().s12))
        .gap(px(theme::metrics().s16))
        .bg(palette().surface)
        .border_color(palette().border)
        .child(
            text::row()
                .flex_1()
                .h_full()
                .gap(px(theme::metrics().s8))
                .children(leading),
        )
        .child(
            text::row()
                .flex_none()
                .gap(px(theme::metrics().s6))
                .children(trailing),
        )
}

macro_rules! band_builder {
    ($name:ident) => {
        impl $name {
            /// Elements placed at the start of the band.
            pub fn leading(mut self, element: impl IntoElement) -> Self {
                self.leading.push(element.into_any_element());
                self
            }
        }
        impl ParentElement for $name {
            fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
                self.trailing.extend(elements);
            }
        }
    };
}

/// The band under the top bar: page title, context controls, trailing actions.
#[derive(IntoElement)]
pub struct PageBar {
    title: SharedString,
    back: Option<AnyElement>,
    leading: Vec<AnyElement>,
    trailing: Vec<AnyElement>,
}
band_builder!(PageBar);

impl PageBar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            back: None,
            leading: Vec::new(),
            trailing: Vec::new(),
        }
    }
    /// A control before the title, for drill-down pages.
    pub fn back(mut self, element: impl IntoElement) -> Self {
        self.back = Some(element.into_any_element());
        self
    }
}

impl RenderOnce for PageBar {
    fn render(mut self, _: &mut Window, _: &mut App) -> impl IntoElement {
        self.leading
            .insert(0, text::title(self.title).flex_none().into_any_element());
        if let Some(back) = self.back {
            self.leading.insert(0, back);
        }
        band(self.leading, self.trailing)
            .h(px(theme::metrics().page_bar))
            .border_b_1()
    }
}

/// The bottom band of a page: summary on the left, actions on the right.
#[derive(IntoElement, Default)]
pub struct ActionBar {
    leading: Vec<AnyElement>,
    trailing: Vec<AnyElement>,
    stacked: bool,
}
band_builder!(ActionBar);

impl ActionBar {
    pub fn new() -> Self {
        Self::default()
    }
    /// Stack the two groups in narrow windows.
    pub fn stacked(mut self, stacked: bool) -> Self {
        self.stacked = stacked;
        self
    }
}

impl RenderOnce for ActionBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        if !self.stacked {
            return band(self.leading, self.trailing)
                .min_h(px(theme::metrics().page_bar))
                .py(px(theme::metrics().s8))
                .border_t_1();
        }
        let group =
            |children: Vec<AnyElement>| text::row().gap(px(theme::metrics().s8)).children(children);
        text::column()
            .flex_none()
            .px(px(theme::metrics().s12))
            .py(px(theme::metrics().s8))
            .gap(px(theme::metrics().s8))
            .bg(palette().surface)
            .border_color(palette().border)
            .border_t_1()
            .child(group(self.leading).flex_wrap())
            .child(group(self.trailing).justify_end())
    }
}

#[derive(IntoElement)]
pub struct StatusBar {
    tone: Tone,
    status: SharedString,
    note: Option<SharedString>,
}

impl StatusBar {
    pub fn new(tone: Tone, status: impl Into<SharedString>) -> Self {
        Self {
            tone,
            status: status.into(),
            note: None,
        }
    }
    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }
}

impl RenderOnce for StatusBar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        text::row()
            .flex_none()
            .h(px(theme::metrics().status_bar))
            .px(px(theme::metrics().s12))
            .bg(p.surface)
            .border_t_1()
            .border_color(p.border)
            .child(text::dot(self.tone))
            .child(text::small(self.status))
            .child(text::spacer())
            .when_some(self.note, |this, note| {
                this.child(text::small(note).faint())
            })
    }
}

/// Narrow windows stack side-by-side panes and form rows.
pub fn is_compact(window: &Window) -> bool {
    crate::Breakpoint::of(window) == crate::Breakpoint::Compact
}

/// The root of every page: a column filling the space under the top bar.
pub fn page() -> Div {
    text::column().flex_1()
}

/// The padded page area between a `PageBar` and an `ActionBar`.
pub fn workspace() -> Div {
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .p(px(theme::metrics().s12))
        .bg(palette().background)
}
