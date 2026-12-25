//! A colour ramp edited as stops on a gradient: add, drag and remove stops
//! and pick each one's colour. [`ColorRamp`] is the value, usable anywhere a
//! sampled colour scale is wanted, such as colouring a 3D viewport by height.
use crate::ids::part_id;
use crate::strings::Text;
use crate::theme::{self, palette};
use crate::typing::ContainerKeys;
use crate::{Glyph, IconButton, color_field, color_state};
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState};
use gpui_kit::{
    App, AppContext, Bounds, Context, DispatchPhase, ElementId, Entity, EventEmitter, FocusHandle,
    Focusable, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Rgba, Role,
    StatefulInteractiveElement, Styled, Window, canvas, div, linear_color_stop, linear_gradient,
    px, relative,
};

/// A colour at a position along the ramp, `0.0` to `1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    pub position: f32,
    pub color: Hsla,
}

/// Colour stops in order of position, at least two, blended in sRGB.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorRamp {
    stops: Vec<Stop>,
}

fn blend(from: Rgba, to: Rgba, amount: f32) -> Rgba {
    let mix = |a: f32, b: f32| a + (b - a) * amount;
    Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: 1.,
    }
}

/// `t` on the ramp, with NaN taken as the first end.
fn unit(t: f32) -> f32 {
    if t.is_nan() { 0. } else { t.clamp(0., 1.) }
}

impl ColorRamp {
    /// Stops given in any order; positions are clamped to the ramp. Fewer
    /// than two stops are filled out with the end that is missing.
    pub fn new(stops: impl IntoIterator<Item = (f32, Hsla)>) -> Self {
        let mut stops: Vec<Stop> = stops
            .into_iter()
            .map(|(position, color)| Stop {
                position: unit(position),
                color,
            })
            .collect();
        stops.sort_by(|a, b| a.position.total_cmp(&b.position));
        let grey = |l| gpui_kit::hsla(0., 0., l, 1.);
        match stops.len() {
            0 => {
                stops = vec![
                    Stop {
                        position: 0.,
                        color: grey(0.),
                    },
                    Stop {
                        position: 1.,
                        color: grey(1.),
                    },
                ]
            }
            1 => {
                let only = stops[0];
                let other = if only.position < 1. { 1. } else { 0. };
                stops.push(Stop {
                    position: other,
                    color: only.color,
                });
                stops.sort_by(|a, b| a.position.total_cmp(&b.position));
            }
            _ => {}
        }
        Self { stops }
    }

    pub fn stops(&self) -> &[Stop] {
        &self.stops
    }

    fn rgba_at(&self, t: f32) -> Rgba {
        let t = unit(t);
        let first = self.stops[0];
        let last = self.stops[self.stops.len() - 1];
        if t <= first.position {
            return first.color.into();
        }
        if t >= last.position {
            return last.color.into();
        }
        let upper = self.stops.partition_point(|stop| stop.position <= t);
        let (a, b) = (self.stops[upper - 1], self.stops[upper]);
        let span = b.position - a.position;
        let amount = if span > 0. {
            (t - a.position) / span
        } else {
            0.
        };
        blend(a.color.into(), b.color.into(), amount)
    }

    /// The colour at `t`, held at the end stops outside them.
    pub fn at(&self, t: f32) -> Hsla {
        self.rgba_at(t).into()
    }

    /// The colour at `t` as red, green and blue from 0 to 1.
    pub fn rgb_at(&self, t: f32) -> [f32; 3] {
        let c = self.rgba_at(t);
        [c.r, c.g, c.b]
    }

    /// `count` colours evenly from the first end to the last, as a lookup table.
    pub fn samples(&self, count: usize) -> Vec<[f32; 3]> {
        let last = count.saturating_sub(1).max(1) as f32;
        (0..count).map(|at| self.rgb_at(at as f32 / last)).collect()
    }

    /// Adds a stop at `position` in the colour the ramp has there and returns
    /// its index.
    pub fn add(&mut self, position: f32) -> usize {
        let position = unit(position);
        let color = self.at(position);
        let at = self.stops.partition_point(|stop| stop.position <= position);
        self.stops.insert(at, Stop { position, color });
        at
    }

    /// Removes a stop unless only two are left.
    pub fn remove(&mut self, index: usize) -> bool {
        let removable = self.stops.len() > 2 && index < self.stops.len();
        if removable {
            self.stops.remove(index);
        }
        removable
    }

    /// Moves a stop, stopping at its neighbours so indices stay valid, and
    /// returns where it ended up.
    pub fn move_to(&mut self, index: usize, position: f32) -> f32 {
        let Some(stop) = self.stops.get(index) else {
            return position;
        };
        let low = index
            .checked_sub(1)
            .map_or(0., |at| self.stops[at].position);
        let high = self.stops.get(index + 1).map_or(1., |next| next.position);
        let moved = unit(position).clamp(low, high);
        if stop.position != moved {
            self.stops[index].position = moved;
        }
        moved
    }

    pub fn set_color(&mut self, index: usize, color: Hsla) {
        if let Some(stop) = self.stops.get_mut(index) {
            stop.color = color;
        }
    }
}

/// What a [`RampState`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RampEvent {
    /// A stop was added, moved, recoloured or removed.
    Changed,
}

/// The ramp being edited and which of its stops is selected.
pub struct RampState {
    ramp: ColorRamp,
    selected: usize,
    dragging: bool,
    track: Bounds<Pixels>,
    picker: Entity<ColorPickerState>,
    focus: FocusHandle,
}

impl EventEmitter<RampEvent> for RampState {}

impl Focusable for RampState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Builds the state of a [`RampEditor`] holding `ramp`.
pub fn ramp_state(ramp: ColorRamp, window: &mut Window, cx: &mut App) -> Entity<RampState> {
    cx.new(|cx| {
        let picker = color_state(ramp.stops()[0].color, window, cx);
        cx.subscribe(&picker, |this: &mut RampState, _, event, cx| {
            if let ColorPickerEvent::Change(Some(color)) = event {
                this.ramp.set_color(this.selected, *color);
                cx.emit(RampEvent::Changed);
                cx.notify();
            }
        })
        .detach();
        RampState {
            ramp,
            selected: 0,
            dragging: false,
            track: Bounds::default(),
            picker,
            focus: cx.focus_handle(),
        }
    })
}

impl RampState {
    pub fn ramp(&self) -> &ColorRamp {
        &self.ramp
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = index.min(self.ramp.stops.len() - 1);
        let color = self.ramp.stops[self.selected].color;
        self.picker
            .update(cx, |picker, cx| picker.set_value(color, window, cx));
        cx.notify();
    }

    fn fraction_at(&self, x: Pixels) -> f32 {
        let width = f32::from(self.track.size.width);
        if width > 0. {
            f32::from(x - self.track.left()) / width
        } else {
            0.
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(RampEvent::Changed);
        cx.notify();
    }

    fn add_at(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.ramp.add(self.fraction_at(x));
        self.select(at, window, cx);
        self.dragging = true;
        self.changed(cx);
    }

    fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let position = self.fraction_at(x);
        self.ramp.move_to(self.selected, position);
        self.changed(cx);
    }

    fn remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ramp.remove(self.selected) {
            self.select(self.selected, window, cx);
            self.changed(cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let step = if event.keystroke.modifiers.shift {
            0.1
        } else {
            0.01
        };
        let last = self.ramp.stops.len() - 1;
        match event.keystroke.key.as_str() {
            "left" | "right" => {
                let sign = if event.keystroke.key == "left" {
                    -1.
                } else {
                    1.
                };
                let at = self.ramp.stops[self.selected].position;
                self.ramp.move_to(self.selected, at + sign * step);
                self.changed(cx);
            }
            "up" => self.select(self.selected.saturating_sub(1), window, cx),
            "down" => self.select((self.selected + 1).min(last), window, cx),
            "delete" | "backspace" => self.remove_selected(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for RampState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A gradient bar with a handle per stop. Click the bar to add a stop, drag
/// a handle to move it, Delete or the button to remove the selected one;
/// Left and Right nudge it and Up and Down choose another.
#[derive(IntoElement)]
pub struct RampEditor {
    id: ElementId,
    state: Entity<RampState>,
}

impl RampEditor {
    pub fn new(id: impl Into<ElementId>, state: &Entity<RampState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
        }
    }
}

impl gpui_kit::RenderOnce for RampEditor {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let m = theme::metrics();
        let state = self.state.clone();
        let (ramp, selected, focus, picker) = {
            let s = state.read(cx);
            (
                s.ramp.clone(),
                s.selected,
                s.focus.clone(),
                s.picker.clone(),
            )
        };
        let bar_height = m.control;
        let handle = m.s12;
        let segments = ramp.stops().windows(2).map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            div()
                .h_full()
                .flex_none()
                .w(relative(b.position - a.position))
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(a.color, 0.),
                    linear_color_stop(b.color, 1.),
                ))
        });
        let first = ramp.stops()[0];
        let last = ramp.stops()[ramp.stops().len() - 1];
        let handles = ramp.stops().iter().enumerate().map(|(at, stop)| {
            let on = at == selected;
            let me = state.clone();
            div()
                .id(part_id(&self.id, at))
                .role(Role::Slider)
                .aria_label(Text::RampStop.fill(&[("position", &(stop.position * 100.).round())]))
                .aria_numeric_value(f64::from(stop.position))
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(1.)
                .absolute()
                .top_0()
                .left(relative(stop.position))
                .ml(px(-handle / 2.))
                .w(px(handle))
                .h(px(bar_height))
                .rounded(px(m.s2))
                .border_2()
                .border_color(if on { p.text } else { p.surface })
                .bg(stop.color)
                .shadow_sm()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    me.update(cx, |state, cx| {
                        state.select(at, window, cx);
                        state.dragging = true;
                        window.focus(&state.focus.clone(), cx);
                    });
                })
        });
        let bar_state = state.clone();
        let paint_state = state.clone();
        let track = div()
            .relative()
            .w_full()
            .h(px(bar_height))
            .child(
                div()
                    .size_full()
                    .flex()
                    .rounded(px(m.radius))
                    .border_1()
                    .border_color(p.border)
                    .overflow_hidden()
                    .child(div().h_full().w(relative(first.position)).bg(first.color))
                    .children(segments)
                    .child(div().h_full().flex_1().bg(last.color))
                    .on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, window, cx| {
                            bar_state.update(cx, |state, cx| {
                                let focus = state.focus.clone();
                                window.focus(&focus, cx);
                                state.add_at(event.position.x, window, cx);
                            });
                        },
                    ),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, cx| {
                        paint_state.update(cx, |state, _| state.track = bounds);
                        let moving = paint_state.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                moving.update(cx, |state, cx| {
                                    if state.dragging {
                                        state.drag_to(event.position.x, cx);
                                    }
                                });
                            }
                        });
                        let released = paint_state.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Bubble {
                                released.update(cx, |state, _| state.dragging = false);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .children(handles);
        let key_state = state.clone();
        let remove_state = state.clone();
        let position = (ramp.stops()[selected].position * 100.).round();
        div()
            .id(self.id.clone())
            .role(Role::Group)
            .aria_label(Text::RampBar.get())
            .track_focus(&focus)
            .on_container_key(move |event, window, cx| {
                key_state.update(cx, |state, cx| state.key(event, window, cx));
            })
            .flex()
            .flex_col()
            .gap(px(m.s8))
            .child(div().px(px(handle / 2.)).child(track))
            .child(
                crate::text::row()
                    .gap(px(m.s8))
                    .child(color_field(
                        &picker,
                        Text::RampBar.get(),
                        [],
                        m.number_width + m.s16,
                    ))
                    .child(crate::text::small(format!("{position:.0} %")).min_w(px(m.icon_lg)))
                    .child(
                        IconButton::new(
                            part_id(&self.id, "remove"),
                            Glyph::Remove,
                            Text::RampRemove.get(),
                        )
                        .small()
                        .disabled(ramp.stops().len() <= 2)
                        .on_click(move |_, window, cx| {
                            remove_state.update(cx, |state, cx| state.remove_selected(window, cx));
                        }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::open_view;
    use gpui_kit::{Context, Render, TestAppContext, hsla};

    struct Editor(Entity<RampState>);

    impl Render for Editor {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            RampEditor::new("ramp", &self.0)
        }
    }

    #[gpui_kit::test]
    fn backspace_removes_the_stop_but_not_from_the_colour_field(cx: &mut TestAppContext) {
        let mut window = open_view(cx, |window, cx| {
            let ramp = ColorRamp::new([(0., grey(0.)), (0.5, grey(0.5)), (1., grey(1.))]);
            Editor(ramp_state(ramp, window, cx))
        });
        let ramp = window.update_view(|editor, _, _| editor.0.clone());
        for (in_field, left) in [(true, 3), (false, 2)] {
            let (picker, bar) =
                ramp.read_with(window.app(), |s, _| (s.picker.clone(), s.focus.clone()));
            window.update(|_, cx| picker.update(cx, |picker, cx| picker.set_open(in_field, cx)));
            window.settle();
            window.update(|window, cx| match in_field {
                true => {
                    let hex = picker.read(cx).hex_input().clone();
                    hex.focus_handle(cx).focus(window, cx);
                }
                false => bar.focus(window, cx),
            });
            window.press("ctrl-a backspace backspace");
            let stops = ramp.read_with(window.app(), |state, _| state.ramp().stops().len());
            assert_eq!(stops, left, "in the colour field: {in_field}");
        }
    }

    fn grey(l: f32) -> Hsla {
        hsla(0., 0., l, 1.)
    }

    fn lightness(ramp: &ColorRamp, t: f32) -> f32 {
        ramp.rgb_at(t)[0]
    }

    #[test]
    fn colours_blend_between_stops_and_hold_at_the_ends() {
        let ramp = ColorRamp::new([(0.2, grey(0.)), (0.6, grey(1.)), (0.4, grey(0.5))]);
        let positions: Vec<_> = ramp.stops().iter().map(|s| s.position).collect();
        assert_eq!(positions, [0.2, 0.4, 0.6]);
        for (t, expected) in [
            (0., 0.),
            (0.2, 0.),
            (0.3, 0.25),
            (0.4, 0.5),
            (0.5, 0.75),
            (0.9, 1.),
        ] {
            let got = lightness(&ramp, t);
            assert!((got - expected).abs() < 0.01, "{t}: {got} vs {expected}");
        }
        let table = ramp.samples(3);
        assert_eq!(table.len(), 3);
        assert!((table[2][0] - 1.).abs() < 0.01);
    }

    #[test]
    fn stops_are_added_moved_and_removed_within_their_neighbours() {
        let mut ramp = ColorRamp::new([(0., grey(0.)), (1., grey(1.))]);
        let at = ramp.add(0.5);
        assert_eq!(at, 1);
        assert!((lightness(&ramp, 0.5) - 0.5).abs() < 0.01);
        for (index, wanted, landed) in [(1, 2., 1.), (1, -1., 0.), (1, 0.7, 0.7), (0, 0.9, 0.7)] {
            assert_eq!(ramp.move_to(index, wanted), landed, "{index} {wanted}");
        }
        assert!(ramp.remove(1));
        assert!(!ramp.remove(0), "two stops stay");
        assert_eq!(ramp.stops().len(), 2);
        assert_eq!(ColorRamp::new([(0.3, grey(0.2))]).stops().len(), 2);
        assert_eq!(ColorRamp::new([]).stops().len(), 2);
    }

    #[test]
    fn nan_is_taken_as_the_first_end() {
        let mut ramp = ColorRamp::new([(f32::NAN, grey(0.)), (1., grey(1.))]);
        assert_eq!(ramp.stops()[0].position, 0.);
        assert_eq!(lightness(&ramp, f32::NAN), 0.);
        assert_eq!(ramp.at(f32::NAN), ramp.at(0.));
        let added = ramp.add(f32::NAN);
        assert_eq!(ramp.stops()[added].position, 0.);
        assert_eq!(ramp.move_to(2, f32::NAN), 0., "down to its neighbour");
    }
}
