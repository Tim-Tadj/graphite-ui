//! Bounded resizable panes on Kit's resizable panels and retained state.
use crate::theme::{self, palette};
use gpui_kit::base::{ResizeHandleRenderer, ResizeHandleState, h_resizable, v_resizable};
use gpui_kit::component::resizable::{ResizableState, resizable_panel};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Axis, ElementId, Entity, IntoElement, ParentElement, Pixels, RenderOnce,
    Styled, Window, div, px, transparent_black,
};
use std::rc::Rc;

/// The starting size and bounds of the two panes of [`split`].
pub struct SplitSizes {
    /// The first pane's starting size; `None` shares the space equally.
    pub initial: Option<f32>,
    pub first_min: f32,
    pub second_min: f32,
}

/// One pane of a [`PaneGroup`]. Sizes are along the group's axis and include
/// half of the standard panel gap on each side that has a neighbour.
pub struct Pane {
    content: AnyElement,
    size: Option<f32>,
    min: f32,
    max: f32,
    collapsed: bool,
}

impl Pane {
    pub fn new(content: impl IntoElement) -> Self {
        Self {
            content: content.into_any_element(),
            size: None,
            min: 0.,
            max: f32::MAX,
            collapsed: false,
        }
    }
    /// The starting size, such as one saved from [`PaneGroup::on_resize`].
    /// Panes without one share the space that is left.
    pub fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }
    pub fn min(mut self, min: f32) -> Self {
        self.min = min;
        self
    }
    pub fn max(mut self, max: f32) -> Self {
        self.max = max;
        self
    }
    /// Takes the pane out of the layout, with its handle; the others share
    /// its space. Expanding it again gives it back the size it had.
    pub fn collapsed(mut self, collapsed: bool) -> Self {
        self.collapsed = collapsed;
        self
    }
}

/// What the group remembers between frames: which panes were collapsed, and
/// every pane's last size, so that expanding restores it.
#[derive(Clone, Default)]
struct Memory {
    collapsed: Vec<bool>,
    sizes: Vec<f32>,
}

impl Memory {
    /// The sizes of all panes, collapsed ones as they were when they left.
    fn all(&self, visible: &[f32]) -> Vec<f32> {
        let mut shown = visible.iter();
        let live = self.collapsed.iter().zip(&self.sizes);
        live.map(|(collapsed, size)| match collapsed {
            true => *size,
            false => shown.next().copied().unwrap_or(*size),
        })
        .collect()
    }
}

fn pixels(sizes: &[Pixels]) -> Vec<f32> {
    sizes.iter().map(|size| size.as_f32()).collect()
}

/// Moves Kit's state from the collapsed set it last saw to `now`.
fn sync_collapsed(
    memory: &mut Memory,
    state: &mut ResizableState,
    panes: &[Pane],
    cx: &mut gpui_kit::Context<ResizableState>,
) {
    let now: Vec<bool> = panes.iter().map(|pane| pane.collapsed).collect();
    if memory.collapsed.len() != now.len() {
        memory.sizes = panes
            .iter()
            .map(|pane| pane.size.unwrap_or(pane.min))
            .collect();
        memory.collapsed = now;
        return;
    }
    for (ix, pane) in panes.iter().enumerate() {
        if memory.collapsed[ix] == pane.collapsed {
            continue;
        }
        let at = memory.collapsed[..ix].iter().filter(|c| !**c).count();
        if pane.collapsed {
            if let Some(size) = state.sizes().get(at) {
                memory.sizes[ix] = size.as_f32();
                state.remove_panel(at, cx);
            }
        } else {
            let size = memory.sizes[ix].clamp(pane.min, pane.max);
            state.insert_panel(Some(px(size)), Some(at), cx);
        }
        memory.collapsed[ix] = pane.collapsed;
    }
    let visible = memory.collapsed.iter().filter(|c| !**c).count();
    if state.sizes().len() == visible {
        let shown = pixels(state.sizes());
        memory.sizes = memory.all(&shown);
    }
}

/// The handle is invisible at rest: the gap between panes is the affordance.
fn handle() -> ResizeHandleRenderer {
    Rc::new(|handle, _, _| {
        let p = palette();
        let line = div().flex_none().bg(match handle.state() {
            ResizeHandleState::Idle => transparent_black(),
            ResizeHandleState::Hovered => p.border_strong,
            ResizeHandleState::Pressed | ResizeHandleState::Dragging => p.accent,
        });
        Some(match handle.axis() {
            Axis::Horizontal => line.w(px(1.)).h_full().into_any_element(),
            Axis::Vertical => line.h(px(1.)).w_full().into_any_element(),
        })
    })
}

type Resized = Rc<dyn Fn(&[f32], &mut Window, &mut App)>;

/// Any number of panes along one axis, each with its own bounds, separated by
/// the standard panel gap; keep the `ResizableState` in your view.
#[derive(IntoElement)]
pub struct PaneGroup {
    id: ElementId,
    axis: Axis,
    state: Entity<ResizableState>,
    panes: Vec<Pane>,
    on_resize: Option<Resized>,
}

impl PaneGroup {
    pub fn new(id: impl Into<ElementId>, axis: Axis, state: &Entity<ResizableState>) -> Self {
        Self {
            id: id.into(),
            axis,
            state: state.clone(),
            panes: Vec::new(),
            on_resize: None,
        }
    }
    pub fn pane(mut self, pane: Pane) -> Self {
        self.panes.push(pane);
        self
    }
    /// Called when a drag ends with the sizes of all panes, collapsed ones
    /// included; save them and pass them back to [`Pane::size`].
    pub fn on_resize(mut self, f: impl Fn(&[f32], &mut Window, &mut App) + 'static) -> Self {
        self.on_resize = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for PaneGroup {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let half = px(theme::metrics().s8 / 2.);
        let memory =
            window.use_keyed_state(format!("{}-panes", self.id), cx, |_, _| Memory::default());
        let mut remembered = memory.read(cx).clone();
        self.state.update(cx, |state, cx| {
            sync_collapsed(&mut remembered, state, &self.panes, cx)
        });
        memory.update(cx, |memory, _| *memory = remembered);

        let shown: Vec<Pane> = self.panes.into_iter().filter(|p| !p.collapsed).collect();
        let last = shown.len().saturating_sub(1);
        let horizontal = self.axis == Axis::Horizontal;
        let group = if horizontal {
            h_resizable(self.id)
        } else {
            v_resizable(self.id)
        };
        let on_resize = self.on_resize;
        let group = group
            .with_handle_appearance(handle())
            .with_state(&self.state)
            .on_resize(move |state, window, cx| {
                let Some(on_resize) = &on_resize else { return };
                let visible = pixels(state.read(cx).sizes());
                let all = memory.read(cx).all(&visible);
                on_resize(&all, window, cx);
            });
        shown
            .into_iter()
            .enumerate()
            .fold(group, |group, (at, pane)| {
                let (before, after) = (at > 0, at < last);
                let content = div().size_full().child(pane.content);
                let content = match (horizontal, before, after) {
                    (true, ..) => content
                        .when(before, |c| c.pl(half))
                        .when(after, |c| c.pr(half)),
                    (false, ..) => content
                        .when(before, |c| c.pt(half))
                        .when(after, |c| c.pb(half)),
                };
                group.child(
                    resizable_panel()
                        .when_some(pane.size, |panel, size| panel.size(px(size)))
                        .size_range(px(pane.min)..px(pane.max))
                        .child(content),
                )
            })
    }
}

/// Two panes separated by the standard panel gap; sizes are for the panes
/// including half of that gap each.
pub fn split(
    id: &'static str,
    axis: Axis,
    state: &Entity<ResizableState>,
    first: AnyElement,
    second: AnyElement,
    sizes: SplitSizes,
) -> impl IntoElement {
    let first = Pane::new(first).min(sizes.first_min);
    let first = match sizes.initial {
        Some(initial) => first.size(initial),
        None => first,
    };
    PaneGroup::new(id, axis, state)
        .pane(first)
        .pane(Pane::new(second).min(sizes.second_min))
}

#[cfg(test)]
mod tests {
    use super::{Pane, PaneGroup, SplitSizes, split};
    use gpui_kit::component::resizable::ResizableState;
    use gpui_kit::{
        AppContext, Axis, Context, Entity, InteractiveElement, IntoElement, Modifiers, MouseButton,
        ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window, div, point, px,
    };

    struct SplitHarness {
        state: Entity<ResizableState>,
        axis: Axis,
    }
    impl Render for SplitHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(600.))
                .h(px(400.))
                .flex()
                .flex_col()
                .child(
                    div().w_full().h(px(350.)).child(split(
                        "test-split",
                        self.axis,
                        &self.state,
                        div().size_full().into_any_element(),
                        div()
                            .size_full()
                            .debug_selector(|| "second-pane".into())
                            .into_any_element(),
                        SplitSizes {
                            initial: Some(180.),
                            first_min: 120.,
                            second_min: 140.,
                        },
                    )),
                )
                .child(div().h(px(50.)).w_full().debug_selector(|| "footer".into()))
        }
    }

    #[gpui_kit::test]
    fn divider_pointer_drag_clamps_and_preserves_footer(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let (view, visual) = cx.add_window_view(move |_, cx| SplitHarness {
                state: cx.new(|_| ResizableState::default()),
                axis,
            });
            let draw =
                |cx: &mut VisualTestContext| cx.update(|window, cx| window.draw(cx).clear(cx));
            draw(visual);
            draw(visual);
            let bounds = visual.debug_bounds("second-pane").unwrap();
            let footer_before = visual.debug_bounds("footer").unwrap();
            let before = visual.update(|_, cx| view.read(cx).state.read(cx).sizes().clone());
            let start = if axis == Axis::Horizontal {
                point(bounds.left() - px(2.), px(100.))
            } else {
                point(px(100.), bounds.top() - px(2.))
            };
            let target = if axis == Axis::Horizontal {
                point(px(500.), px(100.))
            } else {
                point(px(100.), px(330.))
            };
            visual.simulate_mouse_move(start, None, Modifiers::default());
            draw(visual);
            visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            draw(visual);
            let engaged = if axis == Axis::Horizontal {
                point(start.x + px(12.), start.y)
            } else {
                point(start.x, start.y + px(12.))
            };
            visual.simulate_mouse_move(engaged, Some(MouseButton::Left), Modifiers::default());
            draw(visual);
            visual.simulate_mouse_move(target, Some(MouseButton::Left), Modifiers::default());
            draw(visual);
            visual.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
            draw(visual);
            let sizes = visual.update(|_, cx| view.read(cx).state.read(cx).sizes().clone());
            assert_eq!(sizes.len(), 2);
            assert!(
                sizes[0] > before[0],
                "drag did not move divider: {before:?} -> {sizes:?}"
            );
            assert!(
                sizes[1] >= px(140.),
                "second pane fell below minimum: {sizes:?}"
            );
            assert_eq!(visual.debug_bounds("footer").unwrap(), footer_before);
            draw(visual);
            assert_eq!(
                visual.update(|_, cx| view.read(cx).state.read(cx).sizes().clone()),
                sizes
            );

            let bounds = visual.debug_bounds("second-pane").unwrap();
            let start = if axis == Axis::Horizontal {
                point(bounds.left() - px(2.), px(100.))
            } else {
                point(px(100.), bounds.top() - px(2.))
            };
            let engaged = if axis == Axis::Horizontal {
                point(start.x - px(12.), start.y)
            } else {
                point(start.x, start.y - px(12.))
            };
            let target = if axis == Axis::Horizontal {
                point(px(5.), px(100.))
            } else {
                point(px(100.), px(5.))
            };
            visual.simulate_mouse_move(start, None, Modifiers::default());
            draw(visual);
            visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            draw(visual);
            visual.simulate_mouse_move(engaged, Some(MouseButton::Left), Modifiers::default());
            draw(visual);
            visual.simulate_mouse_move(target, Some(MouseButton::Left), Modifiers::default());
            draw(visual);
            visual.simulate_mouse_up(target, MouseButton::Left, Modifiers::default());
            draw(visual);
            let reversed = visual.update(|_, cx| view.read(cx).state.read(cx).sizes().clone());
            assert!(
                reversed[0] < sizes[0] && reversed[0] >= px(120.),
                "first pane minimum: {reversed:?}"
            );
            assert!((reversed[0] + reversed[1] - sizes[0] - sizes[1]).abs() < px(1.));
            assert_eq!(visual.debug_bounds("footer").unwrap(), footer_before);
        }
    }

    struct GroupHarness {
        state: Entity<ResizableState>,
        collapsed: bool,
    }
    impl Render for GroupHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let pane = |name: &'static str| {
                Pane::new(div().size_full().debug_selector(move || name.into()))
            };
            div().w(px(600.)).h(px(100.)).child(
                PaneGroup::new("test-group", Axis::Horizontal, &self.state)
                    .pane(pane("a").size(150.).min(100.).max(200.))
                    .pane(pane("b").size(200.).min(100.).collapsed(self.collapsed))
                    .pane(pane("c").min(100.)),
            )
        }
    }

    #[gpui_kit::test]
    fn panes_keep_their_bounds_fill_the_group_and_remember_a_collapsed_size(
        cx: &mut TestAppContext,
    ) {
        cx.update(gpui_kit::init);
        let (view, visual) = cx.add_window_view(|_, cx| GroupHarness {
            state: cx.new(|_| ResizableState::default()),
            collapsed: false,
        });
        let draw = |cx: &mut VisualTestContext| {
            for _ in 0..2 {
                cx.update(|window, cx| window.draw(cx).clear(cx));
            }
        };
        let sizes = |cx: &mut VisualTestContext| {
            let sizes = cx.update(|_, cx| view.read(cx).state.read(cx).sizes().clone());
            sizes.iter().map(|s| s.as_f32().round()).collect::<Vec<_>>()
        };
        let drag_to = |cx: &mut VisualTestContext, x: f32| {
            let handle = point(cx.debug_bounds("b").unwrap().left() - px(2.), px(50.));
            let end = point(px(x), px(50.));
            let held = Some(MouseButton::Left);
            cx.simulate_mouse_move(handle, None, Modifiers::default());
            cx.simulate_mouse_down(handle, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(
                point(handle.x + px(8.), handle.y),
                held,
                Modifiers::default(),
            );
            cx.simulate_mouse_move(end, held, Modifiers::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            draw(cx);
        };
        draw(visual);
        assert_eq!(sizes(visual), [150., 200., 250.]);
        // Past the first pane's maximum, then past its minimum.
        for (x, first) in [(450., 200.), (5., 100.)] {
            drag_to(visual, x);
            let now = sizes(visual);
            assert_eq!((now[0], now.iter().sum::<f32>()), (first, 600.), "{now:?}");
            assert!(now[1] >= 100. && now[2] >= 100., "{now:?}");
        }
        drag_to(visual, 250.);
        let before = sizes(visual);
        for collapsed in [true, false] {
            view.update(visual, |view, cx| {
                view.collapsed = collapsed;
                cx.notify();
            });
            draw(visual);
            let now = sizes(visual);
            assert_eq!(now.len(), if collapsed { 2 } else { 3 });
            assert_eq!(now.iter().sum::<f32>(), 600., "{now:?}");
        }
        let after = sizes(visual);
        assert!(
            (after[1] - before[1]).abs() <= 1.,
            "{before:?} -> {after:?}"
        );
    }
}
