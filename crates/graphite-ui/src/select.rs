//! Select and combobox: a field that opens its options under itself. Base's
//! select root owns the trigger's keys and accessibility and Kit's list the
//! options' keys, search and look; the popup scrolls under the library's bars.
//! The models keep the methods of Kit's `SelectState` and `ComboboxState`,
//! which they replace.
use crate::scroll::{self, Handle, ScrollbarExt, ScrollbarStyle};
use crate::strings::Text;
use crate::theme::{self, palette};
use gpui_kit::base::{
    Align, ElementExt, POPUP_PRIORITY, Positioner, ScrollbarHandle, Select as SelectRoot,
};
use gpui_kit::component::combobox::ComboboxEvent;
use gpui_kit::component::list::{List, ListDelegate, ListState};
use gpui_kit::component::searchable_list::{
    SearchableListDelegate, SearchableListItemElement, SearchableVec,
};
use gpui_kit::component::select::{Caret, SelectEvent};
use gpui_kit::component::{Icon, IconName, IndexPath, Placement, ThemeStyled};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, DismissEvent, Div, Element, ElementId, Entity,
    EventEmitter, FocusHandle, Focusable, GlobalElementId, InspectorElementId, InteractiveElement,
    Interactivity, IntoElement, LayoutId, MouseDownEvent, ParentElement, Pixels, Render,
    SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Subscription, Task,
    WeakEntity, Window, deferred, div, px, rems,
};

pub type Choices = SearchableVec<SharedString>;
/// What `cx.subscribe` on a `SelectModel` receives when the choice changes.
pub type SelectChange = SelectEvent<Choices>;
/// What `cx.subscribe` on a `ComboboxModel` receives when the choice changes.
pub type ComboboxChange = ComboboxEvent<Choices>;
/// The state of a [`select`]: one option chosen.
pub type SelectModel = ChoiceModel<false>;
/// The state of a [`combobox`]: options found by typing, one chosen or, with
/// `multiple`, several.
pub type ComboboxModel = ChoiceModel<true>;

// Kit's select measures, so the fields look as they did on Kit's.
const POPUP_GAP: Pixels = px(6.);
const POPUP_MARGIN: Pixels = px(8.);
const POPUP_MAX_HEIGHT: f32 = 20.;

fn choices<S: AsRef<str>>(options: &[S]) -> Choices {
    let options: Vec<SharedString> = options
        .iter()
        .map(|option| SharedString::from(option.as_ref().to_owned()))
        .collect();
    SearchableVec::new(options)
}

/// State for a [`select`], with option `selected` chosen.
pub fn select_state<S: AsRef<str>>(
    options: &[S],
    selected: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SelectModel> {
    let options = choices(options);
    cx.new(|cx| SelectModel::new(options, Some(IndexPath::new(selected)), window, cx))
}

/// State for a [`combobox`]; `selected` may be empty.
pub fn combobox_state<S: AsRef<str>>(
    options: &[S],
    selected: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ComboboxModel> {
    let (options, selected) = (choices(options), selected.map(IndexPath::new));
    cx.new(|cx| ComboboxModel::new(options, selected.into_iter().collect(), window, cx))
}

/// The options of a select or, with `COMBOBOX`, a combobox, what is chosen
/// and whether the list is open. Emits `SelectChange` from a select,
/// `ComboboxChange` from a combobox, and [`DismissEvent`] when the list closes.
pub struct ChoiceModel<const COMBOBOX: bool> {
    list: Entity<ListState<Options<COMBOBOX>>>,
    selection: Vec<(IndexPath, SharedString)>,
    open: bool,
    /// Drawn once laid out, so a gutter that only an overflow needs is
    /// measured before the list is seen.
    shown: bool,
    multiple: bool,
    searchable: bool,
    focus: FocusHandle,
    bounds: Bounds<Pixels>,
    /// How far below the popup's top its list starts, under a search field.
    list_top: Pixels,
    name: Option<SharedString>,
    placeholder: SharedString,
    scrollbar: ScrollbarStyle,
    _blur: Subscription,
}

impl<const C: bool> EventEmitter<SelectChange> for ChoiceModel<C> {}
impl<const C: bool> EventEmitter<ComboboxChange> for ChoiceModel<C> {}
impl<const C: bool> EventEmitter<DismissEvent> for ChoiceModel<C> {}

impl<const C: bool> Focusable for ChoiceModel<C> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl<const C: bool> ChoiceModel<C> {
    fn build(
        choices: Choices,
        selected: Vec<IndexPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let selection = selected
            .into_iter()
            .filter_map(|ix| Some((ix, choices.item(ix)?.clone())))
            .collect();
        let options = Options {
            choices,
            model: cx.weak_entity(),
            chosen: Vec::new(),
            highlighted: None,
            query: SharedString::default(),
        };
        let list = cx.new(|cx| ListState::new(options, window, cx));
        // Focus moved elsewhere, as by Tab or the application, stays there.
        // Once focus settles, as it moves while the list is mid-update.
        let blur = cx.on_focus_out(&list.focus_handle(cx), window, |_, _, window, cx| {
            cx.defer_in(window, |model, window, cx| {
                let within = model.list.focus_handle(cx).contains_focused(window, cx);
                if !within && !model.focus.is_focused(window) {
                    model.dismiss(window, cx);
                }
            })
        });
        let mut model = Self {
            list,
            selection,
            open: false,
            shown: false,
            multiple: false,
            searchable: C,
            focus: cx.focus_handle(),
            bounds: Bounds::default(),
            list_top: px(0.),
            name: None,
            placeholder: SharedString::default(),
            scrollbar: ScrollbarStyle::default(),
            _blur: blur,
        };
        model.sync(window, cx);
        model
    }

    /// Whether the list has a search field over it; a combobox's has.
    pub fn searchable(mut self, searchable: bool) -> Self {
        self.searchable = searchable;
        self
    }

    fn values(&self) -> Vec<SharedString> {
        self.selection
            .iter()
            .map(|(_, value)| value.clone())
            .collect()
    }

    /// Replaces the options, keeping the chosen ones that are still among them.
    pub fn set_items(&mut self, items: Choices, window: &mut Window, cx: &mut Context<Self>) {
        self.selection
            .retain_mut(|(ix, value)| items.position(value).map(|at| *ix = at).is_some());
        self.list
            .update(cx, |list, _| list.delegate_mut().choices = items);
        self.sync(window, cx);
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    fn select_indices(
        &mut self,
        indices: impl IntoIterator<Item = IndexPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = &self.list.read(cx).delegate().choices;
        self.selection = indices
            .into_iter()
            .filter_map(|ix| Some((ix, options.item(ix)?.clone())))
            .collect();
        self.sync(window, cx);
    }

    /// Clears the search and checks and lights the chosen options.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (chosen, first) = (self.values(), self.selection.first().map(|(ix, _)| *ix));
        self.list.update(cx, |list, cx| {
            list.set_query("", window, cx);
            list.delegate_mut().chosen = chosen;
            list.set_selected_index(first, window, cx);
        });
        cx.notify();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        (self.open, self.shown) = (true, false);
        self.sync(window, cx);
        let searchable = self.searchable;
        self.list.update(cx, |list, cx| {
            list.set_searchable(searchable, cx);
            list.scroll_to_selected_item(window, cx);
            list.focus(window, cx);
        });
    }

    /// An option was confirmed: a multiple combobox toggles it and stays
    /// open, anything else closes with it chosen.
    fn pick(
        &mut self,
        picked: (IndexPath, SharedString),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.multiple {
            return self.close(Some(picked), window, cx);
        }
        match self.selection.iter().position(|(ix, _)| *ix == picked.0) {
            Some(at) => drop(self.selection.remove(at)),
            None => self.selection.push(picked),
        }
        cx.emit(ComboboxEvent::<Choices>::Change(self.values()));
        let chosen = self.values();
        self.list
            .update(cx, |list, _| list.delegate_mut().chosen = chosen);
        cx.notify();
    }

    /// Closes the list with `picked` chosen, or nothing changed, and hands
    /// focus back to the trigger.
    fn close(
        &mut self,
        picked: Option<(IndexPath, SharedString)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.open {
            return;
        }
        let changed = picked
            .as_ref()
            .is_some_and(|picked| self.selection != [picked.clone()]);
        if let Some(picked) = picked.clone() {
            self.selection = vec![picked];
        }
        if C {
            if changed {
                cx.emit(ComboboxEvent::<Choices>::Change(self.values()));
            }
            cx.emit(ComboboxEvent::<Choices>::Confirm(self.values()));
        } else if let Some((_, value)) = picked {
            cx.emit(SelectEvent::<Choices>::Confirm(Some(value)));
        }
        self.focus.focus(window, cx);
        self.dismiss(window, cx);
    }

    /// Closes the list and leaves focus and the choice as they are.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.open) {
            self.sync(window, cx);
            cx.emit(DismissEvent);
        }
    }
}

impl SelectModel {
    pub fn new(
        items: Choices,
        selected_index: Option<IndexPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(items, selected_index.into_iter().collect(), window, cx)
    }

    pub fn selected_index(&self, _: &App) -> Option<IndexPath> {
        self.selection.first().map(|(ix, _)| *ix)
    }

    pub fn selected_value(&self) -> Option<&SharedString> {
        self.selection.first().map(|(_, value)| value)
    }

    /// Chooses option `index`, or none, without emitting a change.
    pub fn set_selected_index(
        &mut self,
        index: Option<IndexPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_indices(index, window, cx);
    }

    /// Chooses `value` if it is an option, else none, without emitting a change.
    pub fn set_selected_value(
        &mut self,
        value: &SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = self.list.read(cx).delegate().choices.position(value);
        self.select_indices(at, window, cx);
    }
}

impl ComboboxModel {
    pub fn new(
        items: Choices,
        selected_indices: Vec<IndexPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(items, selected_indices, window, cx)
    }

    /// Confirming an option toggles it and leaves the list open.
    pub fn multiple(mut self, multiple: bool) -> Self {
        self.multiple = multiple;
        self
    }

    pub fn selected_values(&self) -> Vec<SharedString> {
        self.values()
    }

    pub fn selected_value(&self) -> Option<SharedString> {
        self.selection.first().map(|(_, value)| value.clone())
    }

    pub fn selection(&self) -> &[(IndexPath, SharedString)] {
        &self.selection
    }

    /// Chooses the options among `values`, without emitting a change.
    pub fn set_selected_values(
        &mut self,
        values: &[SharedString],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let options = &self.list.read(cx).delegate().choices;
        let indices: Vec<_> = values.iter().filter_map(|v| options.position(v)).collect();
        self.select_indices(indices, window, cx);
    }

    /// Chooses the options at `indices`, without emitting a change.
    pub fn set_selected_indices(
        &mut self,
        indices: impl IntoIterator<Item = IndexPath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_indices(indices, window, cx);
    }

    /// Adds option `index`; false if it was chosen already or is no option.
    pub fn add_selected_index(&mut self, index: IndexPath, cx: &mut Context<Self>) -> bool {
        let options = &self.list.read(cx).delegate().choices;
        let Some(value) = options.item(index).cloned() else {
            return false;
        };
        if self.selection.iter().any(|(_, chosen)| *chosen == value) {
            return false;
        }
        self.selection.push((index, value));
        self.checks(cx);
        true
    }

    /// Removes option `index`; false if it was not chosen.
    pub fn remove_selected_index(&mut self, index: IndexPath, cx: &mut Context<Self>) -> bool {
        let before = self.selection.len();
        self.selection.retain(|(ix, _)| *ix != index);
        let removed = self.selection.len() != before;
        if removed {
            self.checks(cx);
        }
        removed
    }

    /// Chooses nothing and emits the change.
    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selection.clear();
        self.checks(cx);
        cx.emit(ComboboxEvent::<Choices>::Change(Vec::new()));
    }

    /// The search typed over the list.
    pub fn query(&self, cx: &App) -> SharedString {
        self.list.read(cx).delegate().query.clone()
    }

    /// Searches for `query`, as if typed over the list.
    pub fn set_query(&self, query: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
        let query = query.into();
        self.list
            .update(cx, |list, cx| list.set_query(&query, window, cx));
    }

    fn checks(&mut self, cx: &mut Context<Self>) {
        let chosen = self.values();
        self.list
            .update(cx, |list, _| list.delegate_mut().chosen = chosen);
        cx.notify();
    }
}

/// The options as Kit's list reads them.
struct Options<const C: bool> {
    choices: Choices,
    model: WeakEntity<ChoiceModel<C>>,
    /// The options drawn with a check mark.
    chosen: Vec<SharedString>,
    highlighted: Option<IndexPath>,
    query: SharedString,
}

impl<const C: bool> Options<C> {
    fn close(
        &self,
        picked: Option<(IndexPath, SharedString)>,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        let model = self.model.clone();
        // The model updates this list as it closes, which it cannot while
        // the list is mid-update.
        window.defer(cx, move |window, cx| {
            model
                .update(cx, |model, cx| match picked {
                    Some(picked) => model.pick(picked, window, cx),
                    None => model.close(None, window, cx),
                })
                .ok();
        });
    }
}

impl<const C: bool> ListDelegate for Options<C> {
    type Item = SearchableListItemElement;

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.choices.items_count(section)
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<Self::Item> {
        let item = self.choices.item(ix)?;
        Some(
            SearchableListItemElement::new(ix.row)
                .checked(self.chosen.contains(item))
                .check_icon(Icon::new(IconName::Check))
                .child(div().min_w_0().truncate().child(item.clone())),
        )
    }

    fn perform_search(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.query = query.to_owned().into();
        self.choices.perform_search(query, window, cx)
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.highlighted = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let picked = self
            .highlighted
            .and_then(|ix| self.choices.item(ix).cloned().map(|value| (ix, value)));
        if picked.is_some() {
            self.close(picked, window, cx);
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        self.close(None, window, cx);
    }
}

/// A select or, with `COMBOBOX`, a combobox in a fixed-width box, which
/// takes the styles, id and listeners set on the field.
pub struct ChoiceField<const COMBOBOX: bool> {
    model: Option<Entity<ChoiceModel<COMBOBOX>>>,
    name: SharedString,
    placeholder: SharedString,
    scrollbar: ScrollbarStyle,
    root: Div,
}

fn field<const C: bool>(
    model: &Entity<ChoiceModel<C>>,
    name: SharedString,
    placeholder: SharedString,
    width: f32,
) -> ChoiceField<C> {
    ChoiceField {
        model: Some(model.clone()),
        name,
        placeholder,
        scrollbar: ScrollbarStyle::default(),
        root: div().min_w_0().w(px(width)).h(px(theme::metrics().control)),
    }
}

/// A select of fixed options; subscribe to `SelectChange` on the state.
pub fn select(
    state: &Entity<SelectModel>,
    name: impl Into<SharedString>,
    width: f32,
) -> ChoiceField<false> {
    field(state, name.into(), Text::NotSelected.get(), width)
}

/// A select that filters its options as the user types; subscribe to
/// `ComboboxChange` on the state.
pub fn combobox(
    state: &Entity<ComboboxModel>,
    placeholder: impl Into<SharedString>,
    width: f32,
) -> ChoiceField<true> {
    let placeholder = placeholder.into();
    field(state, placeholder.clone(), placeholder, width)
}

impl<const C: bool> ScrollbarExt for ChoiceField<C> {
    fn scrollbar_style(&mut self) -> &mut ScrollbarStyle {
        &mut self.scrollbar
    }
}

impl<const C: bool> Styled for ChoiceField<C> {
    fn style(&mut self) -> &mut StyleRefinement {
        self.root.style()
    }
}

impl<const C: bool> InteractiveElement for ChoiceField<C> {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.root.interactivity()
    }
}

impl<const C: bool> ParentElement for ChoiceField<C> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.root.extend(elements);
    }
}

impl<const C: bool> IntoElement for ChoiceField<C> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl<const C: bool> Element for ChoiceField<C> {
    type RequestLayoutState = <Div as Element>::RequestLayoutState;
    type PrepaintState = <Div as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.root)
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        Element::source_location(&self.root)
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        if let Some(model) = self.model.take() {
            model.update(cx, |model, _| {
                model.name = Some(self.name.clone());
                model.placeholder = self.placeholder.clone();
                model.scrollbar = self.scrollbar;
            });
            self.root.extend([model.into_any_element()]);
        }
        self.root.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.root
            .prepaint(id, inspector_id, bounds, layout, window, cx)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.root
            .paint(id, inspector_id, bounds, layout, prepaint, window, cx);
    }
}

impl<const C: bool> Render for ChoiceModel<C> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let (open, shown, bounds) = (self.open, self.shown, self.bounds);
        let lit = open || self.focus.is_focused(window);
        let list = self.list.clone();
        let content_focus = list.focus_handle(cx);
        let value =
            (!self.selection.is_empty()).then(|| SharedString::from(self.values().join(", ")));
        let handle = Handle::new(list.read(cx).scroll_handle()).below(self.list_top);
        let id = cx.entity_id();
        let title = match value.clone() {
            Some(value) => div().child(value),
            None => div().text_color(p.muted).child(self.placeholder.clone()),
        };
        let trigger = div()
            .id("input")
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .border_1()
            .border_color(if lit { p.accent } else { p.border_strong })
            .rounded(px(m.radius))
            .bg(p.sunken)
            .text_color(p.text)
            .text_sm()
            .h(px(m.control))
            .px(px(m.s8))
            .map(|this| match C {
                true => this.py(px(m.s8)),
                false => this.pt(px(0.)).pb(px(m.s2)),
            })
            .when(lit, |this| this.focus_ring_style(window, cx))
            .on_click(cx.listener(|model, _, window, cx| {
                cx.stop_propagation();
                match model.open {
                    true => model.close(None, window, cx),
                    false => model.open(window, cx),
                }
            }))
            .child(
                div()
                    .id("inner")
                    .flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .id("title")
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .truncate()
                            .child(title),
                    )
                    .child(Caret::new(Default::default()).text_color(p.muted)),
            );
        let model = cx.entity();
        let root = SelectRoot::new(("choice", id))
            .open(open)
            .focus_handle(&self.focus)
            .content_focus_handle(&content_focus)
            .when_some(self.name.clone(), |root, name| {
                root.accessibility_label(name)
            })
            .accessibility_value(value.unwrap_or(self.placeholder.clone()))
            .on_open_change({
                let model = model.clone();
                move |open, window, cx| {
                    model.update(cx, |model, cx| match open {
                        true => model.open(window, cx),
                        false => model.close(None, window, cx),
                    })
                }
            })
            .size_full()
            .child(trigger);
        let popup = open.then(|| {
            let surface = div()
                .occlude()
                .w(bounds.size.width)
                .flex()
                .flex_col()
                .popover_style(cx)
                .when(!shown, |this| this.opacity(0.))
                .on_mouse_down_out(cx.listener(|model, event: &MouseDownEvent, window, cx| {
                    // A press on the trigger toggles it on release.
                    if !model.bounds.contains(&event.position) {
                        cx.stop_propagation();
                        model.close(None, window, cx);
                    }
                }))
                .on_prepaint({
                    let model = model.clone();
                    move |bounds, _, cx| {
                        model.update(cx, |model, cx| {
                            let list = model.list.read(cx).scroll_handle().viewport_bounds();
                            let top = (list.top() - bounds.top()).max(px(0.));
                            if top != model.list_top || !model.shown {
                                (model.list_top, model.shown) = (top, true);
                                cx.notify();
                            }
                        })
                    }
                })
                .child(scroll::frame(
                    ("choice-scroll", id),
                    self.scrollbar,
                    List::new(&list)
                        .scrollbar_visible(false)
                        .when(self.searchable, |list| {
                            list.search_placeholder(Text::Search.get())
                        })
                        .max_h(rems(POPUP_MAX_HEIGHT))
                        .p_1(),
                    Some(handle),
                    None,
                ));
            deferred(
                Positioner::side(bounds)
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(POPUP_GAP)
                    .margin(POPUP_MARGIN)
                    .child(surface),
            )
            .with_priority(POPUP_PRIORITY)
        });
        div()
            .size_full()
            .relative()
            .on_prepaint(move |bounds, _, cx| model.update(cx, |model, _| model.bounds = bounds))
            .child(root)
            .children(popup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Modifiers, TestAppContext, VisualTestContext, point};
    use std::cell::RefCell;
    use std::rc::Rc;

    type Log = Rc<RefCell<Vec<String>>>;

    struct Bench {
        select: Entity<SelectModel>,
        combo: Entity<ComboboxModel>,
        other: FocusHandle,
        style: ScrollbarStyle,
    }

    impl Render for Bench {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(select(&self.select, "Sheet", 200.).scrollbar(self.style))
                .child(combobox(&self.combo, "Linetype", 200.))
                .child(div().id("other").track_focus(&self.other).size(px(20.)))
        }
    }

    fn draw(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
        }
    }

    fn bench(
        style: ScrollbarStyle,
        cx: &mut TestAppContext,
    ) -> (Entity<Bench>, Log, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        let log = Log::default();
        let seen = log.clone();
        let (bench, cx) = cx.add_window_view(|window, cx| {
            let sheets: Vec<String> = (0..40).map(|at| format!("Sheet {at}")).collect();
            let select = select_state(&sheets, 0, window, cx);
            let combo = combobox_state(&["Continuous", "Dashed", "Hidden"], None, window, cx);
            let log = seen.clone();
            cx.subscribe(&select, move |_, _, event: &SelectChange, _| {
                let SelectEvent::Confirm(value) = event;
                log.borrow_mut()
                    .push(format!("select {}", value.clone().unwrap_or_default()));
            })
            .detach();
            cx.subscribe(&combo, move |_, _, event: &ComboboxChange, _| {
                let (kind, values) = match event {
                    ComboboxEvent::Change(values) => ("change", values),
                    ComboboxEvent::Confirm(values) => ("confirm", values),
                };
                seen.borrow_mut()
                    .push(format!("{kind} {}", values.join(", ")));
            })
            .detach();
            Bench {
                select,
                combo,
                other: cx.focus_handle(),
                style,
            }
        });
        // Focus events only reach an active window.
        cx.update(|window, _| window.activate_window());
        draw(cx);
        (bench, log, cx)
    }

    #[gpui_kit::test]
    fn clicks_and_keys_open_choose_and_close(cx: &mut TestAppContext) {
        for (name, steps, events, open, focused) in [
            (
                "a click opens a select",
                &["click select"][..],
                &[][..],
                true,
                None,
            ),
            ("down opens it", &["focus select", "down"], &[], true, None),
            (
                "enter chooses the lit option",
                &["click select", "down", "enter"],
                &["select Sheet 1"],
                false,
                Some("select"),
            ),
            (
                "escape closes with nothing changed",
                &["click select", "down", "escape"],
                &[],
                false,
                Some("select"),
            ),
            (
                "a press outside closes",
                &["click select", "outside"],
                &[],
                false,
                None,
            ),
            (
                "focus moved away stays there and confirms nothing",
                &["click combo", "blur"],
                &[],
                false,
                Some("other"),
            ),
            (
                "enter in a combobox changes and confirms",
                &["click combo", "down", "enter"],
                &["change Continuous", "confirm Continuous"],
                false,
                Some("combo"),
            ),
        ] {
            let (bench, log, cx) = bench(ScrollbarStyle::default(), cx);
            let (select, combo, other) = bench.read_with(cx, |bench, _| {
                (
                    bench.select.clone(),
                    bench.combo.clone(),
                    bench.other.clone(),
                )
            });
            let middle = |cx: &mut VisualTestContext, combobox: bool| match combobox {
                true => combo.read_with(cx, |model, _| model.bounds.center()),
                false => select.read_with(cx, |model, _| model.bounds.center()),
            };
            for step in steps {
                match *step {
                    "click select" | "click combo" => {
                        let at = middle(cx, *step == "click combo");
                        cx.simulate_click(at, Modifiers::default());
                    }
                    "outside" => cx.simulate_click(point(px(600.), px(400.)), Modifiers::default()),
                    "focus select" => {
                        let focus = select.read_with(cx, |model, _| model.focus.clone());
                        cx.update(|window, cx| focus.focus(window, cx));
                    }
                    "blur" => cx.update(|window, cx| other.focus(window, cx)),
                    keys => cx.simulate_keystrokes(keys),
                }
                draw(cx);
            }
            let opened = cx.update(|_, cx| select.read(cx).open || combo.read(cx).open);
            assert_eq!(opened, open, "{name}");
            assert_eq!(*log.borrow(), events, "{name}");
            if let Some(focused) = focused {
                let expected = match focused {
                    "select" => select.read_with(cx, |model, _| model.focus.clone()),
                    "combo" => combo.read_with(cx, |model, _| model.focus.clone()),
                    _ => other.clone(),
                };
                let now = cx.update(|window, cx| window.focused(cx));
                assert_eq!(now, Some(expected), "{name}");
            }
        }
    }

    #[gpui_kit::test]
    fn a_duplicate_label_picks_its_own_index(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let seen: Log = Log::default();
        let logged = seen.clone();
        let (bench, cx) = cx.add_window_view(|window, cx| {
            let select = select_state(&["Acrobat", "Acrobat"], 0, window, cx);
            let log = logged.clone();
            cx.subscribe(&select, move |_, select, event: &SelectChange, cx| {
                let SelectEvent::Confirm(value) = event;
                let at = select.read(cx).selected_index(cx).map(|ix| ix.row);
                log.borrow_mut()
                    .push(format!("{} at {at:?}", value.clone().unwrap_or_default()));
            })
            .detach();
            Bench {
                select,
                combo: combobox_state(&["Continuous"], None, window, cx),
                other: cx.focus_handle(),
                style: ScrollbarStyle::default(),
            }
        });
        cx.update(|window, _| window.activate_window());
        draw(cx);
        let select = bench.read_with(cx, |bench, _| bench.select.clone());
        let at = select.read_with(cx, |model, _| model.bounds.center());
        cx.simulate_click(at, Modifiers::default());
        draw(cx);
        cx.simulate_keystrokes("down");
        draw(cx);
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert_eq!(*seen.borrow(), ["Acrobat at Some(1)"]);
    }

    #[gpui_kit::test]
    fn a_classic_bar_takes_a_gutter_beside_the_options(cx: &mut TestAppContext) {
        for (name, style, gutter) in [
            ("overlaid", ScrollbarStyle::default(), 0.),
            ("classic", ScrollbarStyle::classic(), 12.),
        ] {
            let (bench, _, cx) = bench(style, cx);
            let select = bench.read_with(cx, |bench, _| bench.select.clone());
            cx.update(|window, cx| select.update(cx, |model, cx| model.open(window, cx)));
            draw(cx);
            let (popup, list) = select.read_with(cx, |model, cx| {
                let list = model.list.read(cx).scroll_handle().viewport_bounds();
                (model.bounds.size.width, list.size.width)
            });
            assert_eq!(f32::from(popup - list), gutter, "{name}");
        }
    }

    /// Every call a caller of Kit's `SelectState` and `ComboboxState` made.
    #[allow(dead_code)]
    fn kit_era_calls(
        select_model: &Entity<SelectModel>,
        combo: &Entity<ComboboxModel>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let value = SharedString::from("A");
        select_model.update(cx, |model, cx| {
            let _: Option<IndexPath> = model.selected_index(cx);
            let _: Option<&SharedString> = model.selected_value();
            model.set_selected_index(Some(IndexPath::new(0)), window, cx);
            model.set_selected_value(&value, window, cx);
            model.set_items(choices(&["A"]), window, cx);
            model.focus(window, cx);
        });
        combo.update(cx, |model, cx| {
            let _: Vec<SharedString> = model.selected_values();
            let _: Option<SharedString> = model.selected_value();
            let _: &[(IndexPath, SharedString)] = model.selection();
            model.set_selected_values(std::slice::from_ref(&value), window, cx);
            model.set_selected_indices([IndexPath::new(0)], window, cx);
            let _: bool = model.add_selected_index(IndexPath::new(0), cx);
            let _: bool = model.remove_selected_index(IndexPath::new(0), cx);
            model.clear_selection(cx);
            model.set_items(choices(&["A"]), window, cx);
            model.focus(window, cx);
            let _: SharedString = model.query(cx);
            model.set_query("A", window, cx);
        });
        let items = || choices(&["A"]);
        let _ = cx.new(|cx| SelectModel::new(items(), None, window, cx).searchable(true));
        let _ = cx.new(|cx| ComboboxModel::new(items(), vec![], window, cx).multiple(true));
        let _ = div()
            .child(select(select_model, "Sheet", 100.).flex_1().id("sheet"))
            .child(
                combobox(combo, "Pick", 100.)
                    .flex_1()
                    .id("pick")
                    .on_click(|_, _, _| {}),
            );
    }
}
