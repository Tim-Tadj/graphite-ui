//! The menu a right-click or a long press on an element opens at the pointer.
//! Like Kit's context menu it is an element of its own, so its listeners go in
//! before the element's: they bubble after the element has selected a row or
//! focused an input under the press. The press bubbles on, so a container
//! still takes focus; only the innermost menu opens.
use super::{Build, Menu, MenuPopup};
use crate::theme;
use gpui_kit::base::{POPUP_PRIORITY, Root, TextSelection};
use gpui_kit::component::WindowExt;
use gpui_kit::component::input::AnyInputState;
use gpui_kit::{
    AnyElement, App, Bounds, DismissEvent, Element, ElementId, Entity, FocusHandle, Focusable,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, InteractiveElement, IntoElement,
    LayoutId, LongPressEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Point,
    StyleRefinement, Styled, Subscription, TouchPhase, Window, anchored, deferred, div, px,
};
use std::cell::Cell;
use std::rc::Rc;

thread_local! {
    /// Set by the innermost menu a press opens until it opens, so the menus
    /// of the elements around it leave the press alone.
    static CLAIMED: Cell<bool> = const { Cell::new(false) };
}

/// The menu a right-click on `element` opens. Rows drawn from one call site
/// need ids of their own, or they share one open menu.
#[track_caller]
pub fn context_menu<E: InteractiveElement + ParentElement + Styled>(
    mut element: E,
    build: impl Fn(&mut Window, &mut App) -> Menu + 'static,
) -> ContextMenu<E> {
    let caller = std::panic::Location::caller();
    let id = element
        .interactivity()
        .element_id
        .clone()
        .map(|id| ElementId::Name(format!("context-menu-{id:?}").into()))
        .unwrap_or(ElementId::CodeLocation(*caller));
    ContextMenu {
        id,
        element: Some(element),
        build: Rc::new(build),
        style: StyleRefinement::default(),
    }
}

/// An element with the menu its right-click opens; see [`context_menu`].
pub struct ContextMenu<E> {
    id: ElementId,
    element: Option<E>,
    build: Build,
    /// Stands in for the element's style once it is laid out.
    style: StyleRefinement,
}

impl<E: ParentElement> ParentElement for ContextMenu<E> {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        if let Some(element) = &mut self.element {
            element.extend(elements);
        }
    }
}

impl<E: Styled> Styled for ContextMenu<E> {
    fn style(&mut self) -> &mut StyleRefinement {
        match &mut self.element {
            Some(element) => element.style(),
            None => &mut self.style,
        }
    }
}

impl<E: ParentElement + IntoElement + 'static> IntoElement for ContextMenu<E> {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

/// The open menu of one [`ContextMenu`].
#[derive(Default)]
pub struct Opened {
    menu: Option<Entity<MenuPopup>>,
    at: Point<Pixels>,
    _dismiss: Option<Subscription>,
}

/// Over the whole window, so the wheel cannot move what the menu was opened on.
fn layer(menu: Entity<MenuPopup>, at: Point<Pixels>, window: &Window) -> impl IntoElement {
    let size = window.bounds().size;
    let still = div()
        .w(size.width)
        .h(size.height)
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .child(
            anchored()
                .position(at)
                .snap_to_window_with_margin(px(theme::metrics().s8))
                .child(menu),
        );
    deferred(anchored().position(Point::default()).child(still)).with_priority(POPUP_PRIORITY)
}

impl<E: ParentElement + IntoElement + 'static> Element for ContextMenu<E> {
    type RequestLayoutState = (AnyElement, Entity<Opened>);
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = window.use_keyed_state("context-menu", cx, |_, _| Opened::default());
        let opened = state.read(cx);
        let layer = (opened.menu.clone()).map(|menu| layer(menu, opened.at, window));
        let element = self.element.take().expect("a context menu lays out once");
        let mut element = element.children(layer).into_any_element();
        (element.request_layout(window, cx), (element, state))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (element, _): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        element.prepaint(window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (element, state): &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (opened, build, hit) = (state.clone(), self.build.clone(), hitbox.clone());
        // A finger has no right button. Text that selects under a long press
        // keeps it.
        window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
            if phase.bubble()
                && event.phase == TouchPhase::Started
                && !window.default_prevented()
                && hit.is_hovered(window)
                && !TextSelection::is_selectable_at(event.start_position, window, cx)
            {
                window.prevent_default();
                open(&opened, &build, event.start_position, window, cx);
            }
        });
        let (opened, build, hit) = (state.clone(), self.build.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase.bubble() && event.button == MouseButton::Right && hit.is_hovered(window) {
                open(&opened, &build, event.position, window, cx);
            }
        });
        element.paint(window, cx);
    }
}

fn open(
    opened: &Entity<Opened>,
    build: &Build,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if CLAIMED.replace(true) {
        return;
    }
    let (opened, build) = (opened.clone(), build.clone());
    // After the press, so an input under it has taken focus to hand back
    // when the menu closes.
    window.defer(cx, move |window, cx| {
        CLAIMED.set(false);
        let menu = MenuPopup::build(build(window, cx), None, window, cx);
        if menu.read(cx).is_empty() {
            return;
        }
        let focus = menu.focus_handle(cx);
        // Kit tracks the focused input only in a window under its root.
        let rooted = window.root::<Root>().flatten().is_some();
        if rooted && let Some(input) = window.focused_input(cx) {
            keep_selection(&input, at, &focus, cx);
        }
        focus.focus(window, cx);
        let weak = opened.downgrade();
        let dismiss = window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
            weak.update(cx, |opened, _| opened.menu = None).ok();
            window.refresh();
        });
        opened.update(cx, |opened, _| {
            *opened = Opened {
                menu: Some(menu),
                at,
                _dismiss: Some(dismiss),
            }
        });
        window.refresh();
    });
}

/// The input pressed on keeps its selection lit while its menu has focus, so
/// Copy and Cut can be seen to act on it.
fn keep_selection(input: &AnyInputState, at: Point<Pixels>, menu: &FocusHandle, cx: &mut App) {
    let menu = Some(menu.clone());
    match input {
        AnyInputState::Input(state) if state.read(cx).input_bounds().contains(&at) => {
            state.update(cx, |state, cx| state.set_selection_focus(menu, cx))
        }
        AnyInputState::Textarea(state) if state.read(cx).input_bounds().contains(&at) => {
            state.update(cx, |state, cx| state.set_selection_focus(menu, cx))
        }
        AnyInputState::Editor(state) if state.read(cx).input_bounds().contains(&at) => {
            state.update(cx, |state, cx| state.set_selection_focus(menu, cx))
        }
        _ => {}
    }
}
