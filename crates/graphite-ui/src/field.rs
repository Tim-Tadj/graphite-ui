//! Kit inputs, text areas, selects, comboboxes, colour pickers, checkboxes and
//! switches at the library token sizes.
use super::button::{Button, Click, tooltip};
use super::text::{self, TextExt};
use crate::icons::{Glyph, icon, icon_at};
use crate::paths::{PickKind, PickOptions, pick_path};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::color_picker::{ColorPickerState, ColorSelect};
use gpui_kit::component::combobox::{Combobox, ComboboxEvent, ComboboxState};
use gpui_kit::component::date_picker::{DatePicker, DatePickerState};
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::searchable_list::SearchableVec;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable, IconNamed, IndexPath, Sizable, ThemeStyled};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, ClickEvent, Div, ElementId, Entity, Focusable, Hsla, InteractiveElement,
    IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div, px,
};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub type Choices = SearchableVec<SharedString>;
pub type SelectModel = SelectState<Choices>;
/// What `cx.subscribe` on a `SelectModel` receives when the choice changes.
pub type SelectChange = SelectEvent<Choices>;
pub type ComboboxModel = ComboboxState<Choices>;
/// What `cx.subscribe` on a `ComboboxModel` receives when the choice changes.
pub type ComboboxChange = ComboboxEvent<Choices>;

fn choices<S: AsRef<str>>(options: &[S]) -> Choices {
    SearchableVec::new(
        options
            .iter()
            .map(|option| SharedString::from(option.as_ref().to_owned()))
            .collect::<Vec<SharedString>>(),
    )
}

pub fn input_state(
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

pub fn select_state<S: AsRef<str>>(
    options: &[S],
    selected: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectModel> {
    let items = choices(options);
    cx.new(|cx| SelectState::new(items, Some(IndexPath::new(selected)), window, cx))
}

/// State for a [`combobox`]; `selected` may be empty.
pub fn combobox_state<S: AsRef<str>>(
    options: &[S],
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ComboboxModel> {
    let selected = selected.map(IndexPath::new).into_iter().collect();
    cx.new(|cx| ComboboxState::new(choices(options), selected, window, cx))
}

/// State for a [`color_field`]; subscribe to Kit's `ColorPickerEvent` on it.
pub fn color_state(
    color: impl Into<Hsla>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ColorPickerState> {
    cx.new(|cx| ColorPickerState::new(window, cx).default_value(color))
}

/// State for a [`text_area`] at least `rows` lines tall.
pub fn text_area_state(
    placeholder: &'static str,
    rows: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<TextareaState> {
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .placeholder(placeholder)
            .rows(rows)
    })
}

/// A single-line text input that fills the width of its container.
pub fn text_field(state: &Entity<InputState>) -> Input {
    // Input's inherent `h` only affects multiline editors; the Styled method
    // sizes the single-line frame.
    Styled::h(Input::new(state), px(theme::metrics().control))
        .px(px(theme::metrics().s8))
        .pt(px(0.))
        .pb(px(theme::metrics().s2))
        .bg(palette().sunken)
}

/// A multi-line text input that fills the width of its container and scrolls
/// past the rows its state asks for.
pub fn text_area(state: &Entity<TextareaState>) -> Textarea {
    Textarea::new(state).bg(palette().sunken)
}

pub fn search_field(state: &Entity<InputState>) -> Input {
    text_field(state)
        .prefix(icon(Glyph::Search, theme::metrics().icon_sm).faint())
        .cleanable(true)
}

/// A Kit select in a fixed-width box; subscribe to `SelectChange` on the state.
pub fn select(state: &Entity<SelectModel>, name: impl Into<SharedString>, width: f32) -> Div {
    boxed(width).child(
        Select::new(state)
            .accessibility_label(name.into())
            .h(px(theme::metrics().control))
            .px(px(theme::metrics().s8))
            .pt(px(0.))
            .pb(px(theme::metrics().s2))
            .bg(palette().sunken),
    )
}

/// The frame of a field whose Kit part draws no chrome of its own.
pub(crate) fn frame(focused: bool, disabled: bool, window: &mut Window, cx: &mut App) -> Div {
    let p = palette();
    div()
        .rounded(px(theme::metrics().radius))
        .border_1()
        .border_color(if focused { p.accent } else { p.border_strong })
        .bg(p.sunken)
        .text_size(px(theme::typography().body))
        .when(disabled, |this| {
            this.opacity(theme::palette().alpha.disabled)
        })
        .when(focused, |this| this.focus_ring_style(window, cx))
}

fn boxed(width: f32) -> Div {
    div().min_w_0().w(px(width)).h(px(theme::metrics().control))
}

/// A select that filters its options as the user types; subscribe to
/// `ComboboxChange` on the state.
pub fn combobox(
    state: &Entity<ComboboxModel>,
    placeholder: impl Into<SharedString>,
    width: f32,
) -> Div {
    boxed(width).child(
        Combobox::new(state)
            .placeholder(placeholder)
            .search_placeholder(Text::Search.get())
            .h(px(theme::metrics().control))
            .px(px(theme::metrics().s8))
            .bg(palette().sunken),
    )
}

/// A swatch and its hex value that open Kit's colour picker; `swatches` are
/// offered first, such as the colours of a drawing standard.
pub fn color_field(
    state: &Entity<ColorPickerState>,
    name: impl Into<SharedString>,
    swatches: impl IntoIterator<Item = Hsla>,
    width: f32,
) -> Div {
    let swatches: Vec<Hsla> = swatches.into_iter().collect();
    boxed(width).child(
        ColorSelect::new(state)
            .accessibility_label(name)
            .when(!swatches.is_empty(), |this| this.featured_colors(swatches))
            .h(px(theme::metrics().control))
            .bg(palette().sunken),
    )
}

/// State for a [`date_field`]; `date` is ISO, such as `2026-12-02`. Subscribe
/// to Kit's `DatePickerEvent` on it for changes.
pub fn date_state(
    date: Option<&str>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<DatePickerState> {
    cx.new(|cx| {
        let mut state = DatePickerState::new(window, cx).date_format(Text::DateFormat.get());
        let date = date.and_then(|date| date.parse().ok());
        state.set_date(Date::Single(date), window, cx);
        state
    })
}

/// A date that opens Kit's calendar and can be cleared.
#[derive(IntoElement)]
pub struct DateField {
    state: Entity<DatePickerState>,
    placeholder: SharedString,
    width: f32,
    disabled: bool,
}

pub fn date_field(
    state: &Entity<DatePickerState>,
    placeholder: impl Into<SharedString>,
    width: f32,
) -> DateField {
    DateField {
        state: state.clone(),
        placeholder: placeholder.into(),
        width,
        disabled: false,
    }
}

impl DateField {
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl RenderOnce for DateField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focused = self.state.focus_handle(cx).contains_focused(window, cx);
        frame(focused && !self.disabled, self.disabled, window, cx)
            .flex()
            .items_center()
            .min_w_0()
            .w(px(self.width))
            .h(px(theme::metrics().control))
            .child(
                DatePicker::new(&self.state)
                    .placeholder(self.placeholder)
                    .cleanable(true)
                    .appearance(false)
                    .disabled(self.disabled)
                    .small(),
            )
    }
}

type Toggled = Box<dyn Fn(&bool, &mut Window, &mut App)>;

/// A labelled checkbox or switch; `on_click` receives the new value.
#[derive(IntoElement)]
pub struct Toggle {
    switch: bool,
    id: ElementId,
    label: SharedString,
    checked: bool,
    disabled: bool,
    on_click: Option<Toggled>,
}

fn toggle(switch: bool, id: ElementId, label: SharedString, checked: bool) -> Toggle {
    Toggle {
        switch,
        id,
        label,
        checked,
        disabled: false,
        on_click: None,
    }
}

pub fn checkbox(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Toggle {
    toggle(false, id.into(), label.into(), checked)
}

pub fn switch(id: impl Into<ElementId>, label: impl Into<SharedString>, checked: bool) -> Toggle {
    toggle(true, id.into(), label.into(), checked)
}

impl Toggle {
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let disabled = self.disabled;
        if self.switch {
            // Kit fades the track itself, so only the label is dimmed here.
            return text::row()
                .flex_none()
                .gap(px(theme::metrics().s8))
                .child(
                    Switch::new(self.id)
                        .accessibility_label(self.label.clone())
                        .checked(self.checked)
                        .disabled(disabled)
                        .small()
                        .when_some(self.on_click, |this, f| this.on_click(f)),
                )
                .child(text::body(self.label).when(disabled, |this| {
                    this.opacity(theme::palette().alpha.disabled)
                }));
        }
        text::row()
            .flex_none()
            .when(disabled, |this| {
                this.opacity(theme::palette().alpha.disabled_checkbox)
            })
            .child(
                Checkbox::new(self.id)
                    .label(self.label)
                    .checked(self.checked)
                    .disabled(disabled)
                    .when_some(self.on_click, |this, f| this.on_click(f)),
            )
    }
}

/// A read-only path readout with the button that would choose a new path.
#[derive(IntoElement)]
pub struct PathField {
    id: ElementId,
    path: Option<SharedString>,
    placeholder: SharedString,
    action: SharedString,
    glyph: SharedString,
    disabled: bool,
    on_choose: Option<Click>,
    browse: Option<Browse>,
}

struct Browse {
    kind: PickKind,
    options: PickOptions,
    on_pick: Picked,
}

type Picked = Rc<dyn Fn(PathBuf, &mut App)>;

impl PathField {
    pub fn new(id: impl Into<ElementId>, path: Option<SharedString>) -> Self {
        Self {
            id: id.into(),
            path,
            placeholder: Text::NotSelected.get(),
            action: Text::Choose.get(),
            glyph: Glyph::Folder.path(),
            disabled: false,
            on_choose: None,
            browse: None,
        }
    }
    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }
    pub fn action(mut self, label: impl Into<SharedString>) -> Self {
        self.action = label.into();
        self
    }
    pub fn glyph(mut self, glyph: impl IconNamed) -> Self {
        self.glyph = glyph.path();
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn on_choose(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_choose = Some(Box::new(f));
        self
    }
    /// The button opens the platform's dialog for `kind` and calls `on_pick`
    /// with the path chosen, the first of several. The dialog starts beside
    /// the current path unless `options` say where, and offers its name when saving.
    pub fn browse(
        mut self,
        kind: PickKind,
        options: PickOptions,
        on_pick: impl Fn(PathBuf, &mut App) + 'static,
    ) -> Self {
        let options = self.start(kind, options);
        self.browse = Some(Browse {
            kind,
            options,
            on_pick: Rc::new(on_pick),
        });
        self
    }

    fn start(&self, kind: PickKind, mut options: PickOptions) -> PickOptions {
        let current = self.path.as_deref().map(Path::new);
        if options.directory.is_none() {
            let start = match kind {
                PickKind::Folder => current,
                _ => current.and_then(Path::parent),
            };
            options.directory = start.map(Path::to_path_buf);
        }
        if options.name.is_none() && kind == PickKind::Save {
            let name = current.and_then(Path::file_name);
            options.name = name.map(|name| name.to_string_lossy().into_owned());
        }
        options
    }
}

impl RenderOnce for PathField {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let p = palette();
        let empty = self.path.is_none();
        let full = self.path.clone();
        let readout = text::row()
            .id(ElementId::Name(format!("{}-path", self.id).into()))
            .flex_1()
            .h(px(theme::metrics().control))
            .px(px(theme::metrics().s8))
            .rounded(px(theme::metrics().radius))
            .border_1()
            .border_color(p.border)
            .bg(p.sunken)
            .when(self.disabled, |this| {
                this.opacity(theme::palette().alpha.disabled)
            })
            .child(icon_at(self.glyph, theme::metrics().icon_sm).faint())
            .child(
                text::body(self.path.unwrap_or(self.placeholder))
                    .flex_1()
                    .when(empty, |this| this.faint()),
            );
        let (on_choose, browse) = (self.on_choose, self.browse);
        let click = (on_choose.is_some() || browse.is_some()).then_some(
            move |event: &ClickEvent, window: &mut Window, cx: &mut App| {
                if let Some(on_choose) = &on_choose {
                    on_choose(event, window, cx);
                }
                if let Some(Browse {
                    kind,
                    options,
                    on_pick,
                }) = &browse
                {
                    let on_pick = on_pick.clone();
                    pick_path(*kind, options.clone(), cx, move |paths, cx| {
                        if let Some(path) = paths.into_iter().next() {
                            on_pick(path, cx);
                        }
                    });
                }
            },
        );
        text::row().flex_1().child(tooltip(readout, full)).child(
            Button::new(self.id, self.action)
                .disabled(self.disabled)
                .when_some(click, |this, f| this.on_click(f)),
        )
    }
}
