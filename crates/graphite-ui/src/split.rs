//! A bounded two-pane group on Kit's resizable panels and retained state.
use crate::theme::{self, palette};
use gpui_kit::base::{ResizeHandleRenderer, ResizeHandleState, h_resizable, v_resizable};
use gpui_kit::component::resizable::{ResizableState, resizable_panel};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, Axis, Entity, IntoElement, ParentElement, Pixels, Styled, div, px,
    transparent_black,
};
use std::rc::Rc;

pub struct SplitSizes {
    /// The first pane's starting size; `None` shares the space equally.
    pub initial: Option<f32>,
    pub first_min: f32,
    pub second_min: f32,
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
    let half = px(theme::metrics().s8 / 2.);
    let (group, first, second) = match axis {
        Axis::Horizontal => (
            h_resizable(id),
            div().size_full().pr(half).child(first),
            div().size_full().pl(half).child(second),
        ),
        Axis::Vertical => (
            v_resizable(id),
            div().size_full().pb(half).child(first),
            div().size_full().pt(half).child(second),
        ),
    };
    group
        .with_handle_appearance(handle())
        .with_state(state)
        .child(
            resizable_panel()
                .when_some(sizes.initial, |panel, initial| panel.size(px(initial)))
                .size_range(px(sizes.first_min)..Pixels::MAX)
                .child(first),
        )
        .child(
            resizable_panel()
                .size_range(px(sizes.second_min)..Pixels::MAX)
                .child(second),
        )
}

#[cfg(test)]
mod tests {
    use super::{SplitSizes, split};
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
}
