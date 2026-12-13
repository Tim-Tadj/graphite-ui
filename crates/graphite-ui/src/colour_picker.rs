//! A custom colour picker: a saturation and value square, a hue strip and a
//! hex field. Edits preview as they happen and commit once per gesture.
use crate::button::{Button, focus_ring};
use crate::field::text_field;
use crate::strings::Text;
use crate::swatch::hex;
use crate::theme::{self, palette};
use crate::{Swatch, motion, text};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Animation, AnimationExt, App, AppContext, Bounds, Context, DispatchPhase, ElementId, Entity,
    EventEmitter, FocusHandle, Focusable, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Render, Rgba,
    Role, StatefulInteractiveElement, Styled, Window, black, canvas, div, linear_color_stop,
    linear_gradient, px, relative, rgb, white,
};
use std::f32::consts::TAU;
use std::rc::Rc;
use std::time::Duration;

type Add = Rc<dyn Fn(&Hsla, &mut Window, &mut App)>;

/// A colour from `#rgb` or `#rrggbb`, with or without the `#` and with
/// surrounding space; `None` for anything else.
pub fn parse_hex(text: &str) -> Option<Hsla> {
    let digits = text.trim();
    let digits = digits.strip_prefix('#').unwrap_or(digits);
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    let value = match digits.len() {
        6 => value,
        3 => [8, 4, 0]
            .iter()
            .fold(0, |all, shift| all << 8 | ((value >> shift & 0xf) * 17)),
        _ => return None,
    };
    Some(rgb(value).into())
}

/// `#rrggbb`, lower case; opacity is not shown.
pub fn hex_string(colour: Hsla) -> String {
    hex(colour)
}

/// Hue in degrees, saturation and value from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hsv {
    h: f32,
    s: f32,
    v: f32,
}

impl Hsv {
    fn rgb(self) -> [f32; 3] {
        let f = |n: f32| {
            let k = (n + self.h / 60.) % 6.;
            self.v - self.v * self.s * k.min(4. - k).clamp(0., 1.)
        };
        [f(5.), f(3.), f(1.)]
    }

    fn colour(self) -> Hsla {
        let [r, g, b] = self.rgb();
        Rgba { r, g, b, a: 1. }.into()
    }

    /// A grey keeps `keep`'s hue, since it has none of its own.
    fn of(colour: Hsla, keep: Hsv) -> Self {
        let Rgba { r, g, b, .. } = colour.into();
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let span = max - min;
        let h = if span <= f32::EPSILON {
            keep.h
        } else if max == r {
            60. * ((g - b) / span).rem_euclid(6.)
        } else if max == g {
            60. * ((b - r) / span + 2.)
        } else {
            60. * ((r - g) / span + 4.)
        };
        Hsv {
            h,
            s: if max > 0. { span / max } else { 0. },
            v: max,
        }
    }

    fn step(self, part: Part, key: &str, fine: bool) -> Option<Self> {
        let amount = if fine { 1. } else { 10. };
        let (dx, dy) = match key {
            "left" => (-1., 0.),
            "right" => (1., 0.),
            "up" => (0., 1.),
            "down" => (0., -1.),
            _ => return None,
        };
        Some(match part {
            Part::Hue => Hsv {
                h: (self.h + (dx + dy) * amount).clamp(0., 360.),
                ..self
            },
            Part::Square => Hsv {
                s: (self.s + dx * amount / 100.).clamp(0., 1.),
                v: (self.v + dy * amount / 100.).clamp(0., 1.),
                ..self
            },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Square,
    Hue,
}

/// What a [`ColourPickerState`] reports.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColourPickerEvent {
    /// The colour is being changed; show it, but keep the old one to return to.
    Preview(Hsla),
    /// The gesture ended: the pointer was released, Enter was pressed or a
    /// typed hex was accepted. One per gesture.
    Commit(Hsla),
    /// Esc ended the gesture; this is the colour it was restored to.
    Cancel(Hsla),
}

/// The colour being picked and the gesture under way.
pub struct ColourPickerState {
    hsv: Hsv,
    /// The value a gesture began from; `Some` while a change is uncommitted.
    pending: Option<Hsv>,
    drag: Option<Part>,
    square: Bounds<Pixels>,
    strip: Bounds<Pixels>,
    square_focus: FocusHandle,
    hue_focus: FocusHandle,
    hex: Entity<InputState>,
    shakes: usize,
}

impl EventEmitter<ColourPickerEvent> for ColourPickerState {}

impl Focusable for ColourPickerState {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.square_focus.clone()
    }
}

/// Builds the state of a [`ColourPicker`] showing `colour`. Subscribe to
/// [`ColourPickerEvent`] on it.
pub fn colour_picker_state(
    colour: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ColourPickerState> {
    cx.new(|cx| {
        let hsv = Hsv::of(
            colour,
            Hsv {
                h: 0.,
                s: 0.,
                v: 0.,
            },
        );
        let hex = cx.new(|cx| InputState::new(window, cx).default_value(hex_string(colour)));
        cx.subscribe_in(
            &hex,
            window,
            |this: &mut ColourPickerState, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let text = input.read(cx).value();
                    this.type_hex(&text, window, cx);
                }
            },
        )
        .detach();
        let square_focus = cx.focus_handle().tab_stop(true);
        let hue_focus = cx.focus_handle().tab_stop(true);
        for focus in [&square_focus, &hue_focus] {
            cx.on_focus_out(focus, window, |this, _, _, cx| this.commit(cx))
                .detach();
        }
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.commit(cx);
            }
        })
        .detach();
        ColourPickerState {
            hsv,
            pending: None,
            drag: None,
            square: Bounds::default(),
            strip: Bounds::default(),
            square_focus,
            hue_focus,
            hex,
            shakes: 0,
        }
    })
}

impl ColourPickerState {
    pub fn colour(&self) -> Hsla {
        self.hsv.colour()
    }

    /// Shows `colour` without reporting it, as when the selection changes.
    pub fn set_colour(&mut self, colour: Hsla, window: &mut Window, cx: &mut Context<Self>) {
        self.hsv = Hsv::of(colour, self.hsv);
        self.pending = None;
        self.drag = None;
        self.show_hex(window, cx);
        cx.notify();
    }

    fn show_hex(&self, window: &mut Window, cx: &mut Context<Self>) {
        let text = hex_string(self.colour());
        self.hex
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }

    fn preview(&mut self, hsv: Hsv, window: &mut Window, cx: &mut Context<Self>) {
        if hsv == self.hsv {
            return;
        }
        self.pending.get_or_insert(self.hsv);
        self.hsv = hsv;
        self.show_hex(window, cx);
        cx.emit(ColourPickerEvent::Preview(self.colour()));
        cx.notify();
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        if self.pending.take().is_some() {
            cx.emit(ColourPickerEvent::Commit(self.colour()));
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.drag = None;
        let Some(from) = self.pending.take() else {
            return false;
        };
        self.hsv = from;
        self.show_hex(window, cx);
        cx.emit(ColourPickerEvent::Cancel(self.colour()));
        cx.notify();
        true
    }

    fn type_hex(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        match parse_hex(text) {
            Some(colour) => {
                let hsv = Hsv::of(colour, self.hsv);
                self.preview(hsv, window, cx);
                self.commit(cx);
                self.show_hex(window, cx);
            }
            None => {
                self.shakes += 1;
                self.show_hex(window, cx);
                cx.notify();
            }
        }
    }

    fn drag_to(
        &mut self,
        part: Part,
        at: gpui_kit::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unit = |from: Pixels, start: Pixels, span: Pixels| {
            let span = f32::from(span);
            if span > 0. {
                (f32::from(from - start) / span).clamp(0., 1.)
            } else {
                0.
            }
        };
        let hsv = match part {
            Part::Square => Hsv {
                s: unit(at.x, self.square.left(), self.square.size.width),
                v: 1. - unit(at.y, self.square.top(), self.square.size.height),
                ..self.hsv
            },
            Part::Hue => Hsv {
                h: unit(at.x, self.strip.left(), self.strip.size.width) * 360.,
                ..self.hsv
            },
        };
        self.preview(hsv, window, cx);
    }

    fn key(
        &mut self,
        part: Part,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = event.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return;
        }
        let key = event.keystroke.key.as_str();
        if key == "enter" {
            self.commit(cx);
        } else if let Some(hsv) = self.hsv.step(part, key, !m.shift) {
            self.preview(hsv, window, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }
}

impl Render for ColourPickerState {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A saturation and value square over a hue strip, a hex field and a preview.
/// Arrows move the focused part by 1 % (1 degree of hue), Shift by 10 times
/// that; Tab walks square, strip and hex; Esc before a commit restores the
/// colour. A drag commits on release and the keys on Enter; losing focus or
/// the window's activation commits what is pending. `on_add` is the Add to palette button.
#[derive(IntoElement)]
pub struct ColourPicker {
    id: ElementId,
    state: Entity<ColourPickerState>,
    on_add: Option<Add>,
    can_add: bool,
}

impl ColourPicker {
    pub fn new(id: impl Into<ElementId>, state: &Entity<ColourPickerState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            on_add: None,
            can_add: true,
        }
    }
    /// Shows an Add to palette button that calls `f` with the colour.
    pub fn on_add(mut self, f: impl Fn(&Hsla, &mut Window, &mut App) + 'static) -> Self {
        self.on_add = Some(Rc::new(f));
        self
    }
    /// Disables Add to palette, as when the palette is full.
    pub fn can_add(mut self, can_add: bool) -> Self {
        self.can_add = can_add;
        self
    }
}

/// Records the bounds of `part` and, for the square, listens for the drag.
fn tracker(state: &Entity<ColourPickerState>, part: Part) -> impl IntoElement {
    let state = state.clone();
    canvas(
        |_, _, _| (),
        move |bounds, (), window, cx| {
            state.update(cx, |s, _| match part {
                Part::Square => s.square = bounds,
                Part::Hue => s.strip = bounds,
            });
            if part != Part::Square {
                return;
            }
            let moving = state.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    moving.update(cx, |s, cx| {
                        if let Some(part) = s.drag {
                            if event.pressed_button == Some(MouseButton::Left) {
                                s.drag_to(part, event.position, window, cx);
                            } else {
                                s.commit(cx);
                            }
                        }
                    });
                }
            });
            let released = state.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    released.update(cx, |s, cx| s.commit(cx));
                }
            });
        },
    )
    .absolute()
    .size_full()
}

impl gpui_kit::RenderOnce for ColourPicker {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let state = self.state.clone();
        let (hsv, square_focus, hue_focus, hex, shakes) = {
            let s = state.read(cx);
            (
                s.hsv,
                s.square_focus.clone(),
                s.hue_focus.clone(),
                s.hex.clone(),
                s.shakes,
            )
        };
        let side = m.control * 6.;
        let handle = m.s12;
        let pure = Hsv {
            s: 1.,
            v: 1.,
            ..hsv
        }
        .colour();

        let grab = |part: Part, state: &Entity<ColourPickerState>, focus: &FocusHandle| {
            let (state, focus) = (state.clone(), focus.clone());
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                window.focus(&focus, cx);
                state.update(cx, |s, cx| {
                    s.drag = Some(part);
                    s.drag_to(part, event.position, window, cx);
                });
            }
        };
        let keys = |part: Part, state: &Entity<ColourPickerState>| {
            let state = state.clone();
            move |event: &KeyDownEvent, window: &mut Window, cx: &mut App| {
                state.update(cx, |s, cx| s.key(part, event, window, cx));
            }
        };

        let square = div()
            .id((self.id.clone(), "square"))
            .test_support()
            .role(Role::Slider)
            .aria_label(Text::PickerSquare.get())
            .aria_value(Text::PickerSquareValue.fill(&[
                ("saturation", &(hsv.s * 100.).round()),
                ("value", &(hsv.v * 100.).round()),
            ]))
            .track_focus(&square_focus)
            .focus_visible(focus_ring)
            .on_key_down(keys(Part::Square, &state))
            .on_mouse_down(MouseButton::Left, grab(Part::Square, &state, &square_focus))
            .relative()
            .flex_none()
            .size(px(side))
            .rounded(px(m.radius))
            .overflow_hidden()
            .border_1()
            .border_color(p.border_strong)
            .cursor_crosshair()
            .bg(pure)
            .child(div().absolute().size_full().bg(linear_gradient(
                90.,
                linear_color_stop(white(), 0.),
                linear_color_stop(white().opacity(0.), 1.),
            )))
            .child(div().absolute().size_full().bg(linear_gradient(
                180.,
                linear_color_stop(black().opacity(0.), 0.),
                linear_color_stop(black(), 1.),
            )))
            .child(
                div()
                    .absolute()
                    .left(relative(hsv.s))
                    .top(relative(1. - hsv.v))
                    .ml(px(-handle / 2.))
                    .mt(px(-handle / 2.))
                    .size(px(handle))
                    .rounded_full()
                    .border_2()
                    .border_color(white())
                    .shadow_sm()
                    .bg(hsv.colour()),
            )
            .child(tracker(&state, Part::Square));

        let stops: Vec<Hsla> = (0..=6)
            .map(|n| {
                Hsv {
                    h: n as f32 * 60.,
                    s: 1.,
                    v: 1.,
                }
                .colour()
            })
            .collect();
        let segments = stops.windows(2).map(|pair| {
            div().h_full().flex_1().bg(linear_gradient(
                90.,
                linear_color_stop(pair[0], 0.),
                linear_color_stop(pair[1], 1.),
            ))
        });
        let strip = div()
            .id((self.id.clone(), "hue"))
            .test_support()
            .role(Role::Slider)
            .aria_label(Text::PickerHue.get())
            .aria_value(format!("{}", hsv.h.round()))
            .aria_numeric_value(f64::from(hsv.h))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(360.)
            .track_focus(&hue_focus)
            .focus_visible(focus_ring)
            .on_key_down(keys(Part::Hue, &state))
            .on_mouse_down(MouseButton::Left, grab(Part::Hue, &state, &hue_focus))
            .relative()
            .flex_none()
            .w(px(side))
            .h(px(m.s16))
            .rounded(px(m.radius))
            .border_1()
            .border_color(p.border_strong)
            .cursor_pointer()
            .child(
                div()
                    .size_full()
                    .flex()
                    .overflow_hidden()
                    .rounded(px(m.radius))
                    .children(segments),
            )
            .child(
                div()
                    .absolute()
                    .top(px(-m.s2))
                    .bottom(px(-m.s2))
                    .left(relative(hsv.h / 360.))
                    .ml(px(-m.s4))
                    .w(px(m.s8))
                    .rounded(px(m.s2))
                    .border_2()
                    .border_color(p.text)
                    .shadow_sm()
                    .bg(pure),
            )
            .child(tracker(&state, Part::Hue));

        let reduced = motion::reduced(cx);
        let field = div().id((self.id.clone(), "hex")).flex_1().min_w_0().child(
            text_field(&hex)
                .aria_label(Text::PickerHex.get())
                .when(shakes > 0, |input| input.border_color(p.danger.solid)),
        );
        let field = if shakes > 0 && !reduced {
            field
                .with_animation(
                    ("shake", shakes),
                    Animation::new(Duration::from_millis(240)),
                    move |this, t| this.ml(px(m.s4 * (t * 3. * TAU).sin() * (1. - t))),
                )
                .into_any_element()
        } else {
            field.into_any_element()
        };
        let add = self.on_add.map(|add| {
            let state = state.clone();
            Button::new((self.id.clone(), "add"), Text::PickerAdd.get())
                .small()
                .disabled(!self.can_add)
                .on_click(move |_, window, cx| {
                    let colour = state.read(cx).colour();
                    add(&colour, window, cx);
                })
        });

        div()
            .id(self.id.clone())
            .test_support()
            .role(Role::Group)
            .aria_label(Text::PickerName.get())
            .flex()
            .flex_col()
            .flex_none()
            .w(px(side))
            .gap(px(m.s8))
            .on_key_down({
                let state = state.clone();
                move |event, window, cx| {
                    if event.keystroke.key == "escape"
                        && state.update(cx, |s, cx| s.cancel(window, cx))
                    {
                        cx.stop_propagation();
                    }
                }
            })
            .child(square)
            .child(strip)
            .child(
                text::row()
                    .gap(px(m.s8))
                    .child(Swatch::new(hsv.colour()).id((self.id.clone(), "preview")))
                    .child(field),
            )
            .children(add)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parses_loosely_and_formats_strictly() {
        for (text, expected) in [
            ("#2a67ad", Some("#2a67ad")),
            ("2A67AD", Some("#2a67ad")),
            ("  #f80 ", Some("#ff8800")),
            ("f80", Some("#ff8800")),
            ("#000", Some("#000000")),
            ("", None),
            ("#", None),
            ("#12", None),
            ("#1234", None),
            ("#12345", None),
            ("#1234567", None),
            ("#ggg", None),
            ("#+12345", None),
            ("##fff", None),
        ] {
            let got = parse_hex(text).map(hex_string);
            assert_eq!(got.as_deref(), expected, "{text:?}");
        }
    }

    #[test]
    fn hsv_and_rgb_round_trip_through_hex() {
        let none = Hsv {
            h: 0.,
            s: 0.,
            v: 0.,
        };
        for text in [
            "#000000", "#ffffff", "#ff0000", "#00ff00", "#0000ff", "#2a67ad", "#e8710a", "#808080",
            "#123456", "#fedcba", "#ffff00", "#00ffff", "#ff00ff",
        ] {
            let colour = parse_hex(text).unwrap();
            assert_eq!(hex_string(Hsv::of(colour, none).colour()), text);
        }
        let blue = Hsv::of(parse_hex("#0000ff").unwrap(), none);
        assert_eq!((blue.h, blue.s, blue.v), (240., 1., 1.));
        let grey = Hsv::of(parse_hex("#808080").unwrap(), Hsv { h: 200., ..none });
        assert_eq!(grey.h, 200., "a grey keeps the hue it had");
        let black = Hsv::of(parse_hex("#000000").unwrap(), Hsv { h: 200., ..none });
        assert_eq!((black.h, black.s, black.v), (200., 0., 0.));
    }

    #[test]
    fn dragging_to_an_extreme_and_back_keeps_hue_and_saturation() {
        let from = Hsv {
            h: 200.,
            s: 0.5,
            v: 0.5,
        };
        for (part, key, back, expected) in [
            (Part::Square, "down", "up", (200., 0.5)),
            (Part::Square, "left", "right", (200., 0.01)),
            (Part::Hue, "right", "left", (359., 0.5)),
        ] {
            let mut at = from;
            for _ in 0..200 {
                at = at.step(part, key, false).unwrap();
            }
            let at = at.step(part, back, true).unwrap();
            assert_eq!((at.h, at.s), expected, "{key}");
        }
        let (zero, full) = (Hsv { h: 0., ..from }, Hsv { h: 360., ..from });
        assert_eq!(
            hex_string(zero.colour()),
            hex_string(full.colour()),
            "360 wraps"
        );
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    use gpui_kit::{Modifiers, TestAppContext, VisualTestContext, point};

    struct Host {
        state: Entity<ColourPickerState>,
        log: Rc<std::cell::RefCell<Vec<ColourPickerEvent>>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            ColourPicker::new("picker", &self.state)
        }
    }

    fn open(cx: &mut TestAppContext) -> (Entity<Host>, &mut VisualTestContext) {
        cx.update(crate::init);
        let (host, cx) = cx.add_window_view(|window, cx| {
            let state = colour_picker_state(parse_hex("#808080").unwrap(), window, cx);
            let log = Rc::new(std::cell::RefCell::new(vec![]));
            let seen = log.clone();
            cx.subscribe(&state, move |_, _, event: &ColourPickerEvent, _| {
                seen.borrow_mut().push(*event)
            })
            .detach();
            Host { state, log }
        });
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        (host, cx)
    }

    fn kinds(host: &Entity<Host>, cx: &VisualTestContext) -> String {
        cx.read_entity(host, |host, _| {
            host.log
                .borrow()
                .iter()
                .map(|event| match event {
                    ColourPickerEvent::Preview(_) => 'p',
                    ColourPickerEvent::Commit(_) => 'c',
                    ColourPickerEvent::Cancel(_) => 'x',
                })
                .collect()
        })
    }

    fn square_at(
        host: &Entity<Host>,
        cx: &VisualTestContext,
        x: f32,
        y: f32,
    ) -> gpui_kit::Point<Pixels> {
        let square = cx.read_entity(host, |host, cx| host.state.read(cx).square);
        point(square.left() + px(x), square.top() + px(y))
    }

    #[gpui_kit::test]
    fn dragging_the_square_previews_then_commits_once(cx: &mut TestAppContext) {
        let none = Modifiers::default();
        let (host, cx) = open(cx);
        let (a, b, c) = (
            square_at(&host, cx, 20., 20.),
            square_at(&host, cx, 60., 70.),
            square_at(&host, cx, 90., 40.),
        );
        cx.simulate_mouse_down(a, MouseButton::Left, none);
        cx.simulate_mouse_move(b, Some(MouseButton::Left), none);
        cx.simulate_mouse_move(c, Some(MouseButton::Left), none);
        assert_eq!(
            kinds(&host, cx),
            "ppp",
            "previews only while the button is down"
        );
        cx.simulate_mouse_up(c, MouseButton::Left, none);
        assert_eq!(kinds(&host, cx), "pppc");
    }

    #[gpui_kit::test]
    fn leaving_the_square_or_the_window_ends_the_drag_with_one_commit(cx: &mut TestAppContext) {
        let none = Modifiers::default();
        for end in ["outside", "deactivated", "lost button"] {
            let (host, cx) = open(cx);
            let (a, b) = (
                square_at(&host, cx, 20., 20.),
                square_at(&host, cx, 60., 70.),
            );
            let far = square_at(&host, cx, -500., 900.);
            cx.simulate_mouse_down(a, MouseButton::Left, none);
            cx.simulate_mouse_move(b, Some(MouseButton::Left), none);
            match end {
                "outside" => {
                    cx.simulate_mouse_move(far, Some(MouseButton::Left), none);
                    cx.simulate_mouse_up(far, MouseButton::Left, none);
                }
                "deactivated" => cx.deactivate_window(),
                _ => cx.simulate_mouse_move(far, None, none),
            }
            cx.simulate_mouse_move(b, Some(MouseButton::Left), none);
            cx.simulate_mouse_up(b, MouseButton::Left, none);
            let expected = if end == "outside" { "pppc" } else { "ppc" };
            assert_eq!(
                kinds(&host, cx).replace("pp", "p"),
                expected.replace("pp", "p"),
                "{end}"
            );
            assert_eq!(kinds(&host, cx).matches('c').count(), 1, "{end}");
        }
    }

    #[gpui_kit::test]
    fn escape_after_key_previews_restores_the_original(cx: &mut TestAppContext) {
        let (host, cx) = open(cx);
        let from = cx.read_entity(&host, |host, cx| host.state.read(cx).colour());
        cx.update(|window, cx| {
            let focus = host.read(cx).state.read(cx).square_focus.clone();
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes("shift-up shift-right escape");
        assert_eq!(kinds(&host, cx), "ppx");
        let now = cx.read_entity(&host, |host, cx| host.state.read(cx).colour());
        assert_eq!(hex_string(now), hex_string(from));
    }

    #[gpui_kit::test]
    fn square_and_strip_have_names_and_values(cx: &mut TestAppContext) {
        let mut win = crate::testing::open_element(cx, |window, cx| {
            let state = colour_picker_state(parse_hex("#808080").unwrap(), window, cx);
            ColourPicker::new("picker", &state)
        });
        win.draw();
        for (name, value) in [
            ("Saturation and value", "Saturation 0%, value 50%"),
            ("Hue", "0"),
        ] {
            let found = win.find(crate::testing::By::role(Role::Slider, name));
            if found.is_none() {
                for e in win.snapshots() {
                    eprintln!(
                        "{:?} {:?} {:?} {}",
                        e.role(),
                        e.label(),
                        e.value(),
                        e.visible()
                    );
                }
            }
            let found = found.expect(name);
            assert_eq!(found.value(), Some(value), "{name}");
        }
    }

    #[gpui_kit::test]
    fn escape_restores_the_colour_and_leaves_no_commit(cx: &mut TestAppContext) {
        let none = Modifiers::default();
        let (host, cx) = open(cx);
        let from = cx.read_entity(&host, |host, cx| host.state.read(cx).colour());
        let (a, b) = (
            square_at(&host, cx, 20., 20.),
            square_at(&host, cx, 60., 70.),
        );
        cx.simulate_mouse_down(a, MouseButton::Left, none);
        cx.simulate_mouse_move(b, Some(MouseButton::Left), none);
        cx.simulate_keystrokes("escape");
        cx.simulate_mouse_move(a, Some(MouseButton::Left), none);
        cx.simulate_mouse_up(a, MouseButton::Left, none);
        assert_eq!(kinds(&host, cx), "ppx");
        let now = cx.read_entity(&host, |host, cx| host.state.read(cx).colour());
        assert_eq!(hex_string(now), hex_string(from));
    }

    #[gpui_kit::test]
    fn keys_move_the_focused_part_and_enter_commits(cx: &mut TestAppContext) {
        // From #808080: s 0, v 128/255 and hue 0; the last figure is the change in v.
        for (part, keys, expected, events) in [
            (Part::Square, "right", (0., 0.01, 0.), "p"),
            (Part::Square, "shift-right", (0., 0.1, 0.), "p"),
            (Part::Square, "shift-up shift-up", (0., 0., 0.2), "pp"),
            (Part::Square, "left", (0., 0., 0.), ""),
            (Part::Square, "up enter", (0., 0., 0.01), "pc"),
            (Part::Hue, "shift-right", (10., 0., 0.), "p"),
            (Part::Hue, "left", (0., 0., 0.), ""),
            (Part::Hue, "x", (0., 0., 0.), ""),
        ] {
            let (host, cx) = open(cx);
            cx.update(|window, cx| {
                let state = host.read(cx).state.read(cx);
                let focus = match part {
                    Part::Square => state.square_focus.clone(),
                    Part::Hue => state.hue_focus.clone(),
                };
                window.focus(&focus, cx);
            });
            cx.simulate_keystrokes(keys);
            let got = cx.read_entity(&host, |host, cx| host.state.read(cx).hsv);
            let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
            assert!(
                near(got.h, expected.0)
                    && near(got.s, expected.1)
                    && near(got.v, 128. / 255. + expected.2),
                "{keys}: {got:?}"
            );
            assert_eq!(kinds(&host, cx), events, "{keys}");
        }
    }

    #[gpui_kit::test]
    fn a_typed_hex_commits_and_a_bad_one_changes_nothing(cx: &mut TestAppContext) {
        let (host, cx) = open(cx);
        let state = cx.read_entity(&host, |host, _| host.state.clone());
        for (text, events, shown) in [("f80", "pc", "#ff8800"), ("nope", "pc", "#ff8800")] {
            cx.update(|window, cx| state.update(cx, |s, cx| s.type_hex(text, window, cx)));
            assert_eq!(kinds(&host, cx), events, "{text}");
            let now = cx.read_entity(&state, |s, _| hex_string(s.colour()));
            assert_eq!(now, shown, "{text}");
        }
        assert_eq!(cx.read_entity(&state, |s, _| s.shakes), 1);
    }
}
