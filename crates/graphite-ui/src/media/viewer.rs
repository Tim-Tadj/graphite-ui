//! A picture in a window: zoom, pan, fit and 1:1, with a band of controls.
use super::image::{Image, play_button};
use super::paint::{self, CRISP_ZOOM, Crop, Playback};
use super::source::{ImageSource, Loaded};
use super::view::{self, Nav, V2, View, ViewerBindings};
use crate::icons::Glyph;
use crate::strings::Text;
use crate::text::{self, TextExt};
use crate::theme::{self, palette};
use crate::{Button, IconButton};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    App, AppContext, Bounds, Context, CursorStyle, Entity, FocusHandle, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Point, Refineable, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, StyleRefinement, Styled, Window, canvas, div, point,
    px, size,
};
use std::sync::Arc;

/// One wheel line, in pixels, for converting wheel travel to notches.
const LINE: f32 = view::NOTCH_PIXELS;

struct Drag {
    button: MouseButton,
    from: Point<Pixels>,
    placed: view::Placed,
}

/// What the viewer remembers: where the picture is, not which picture.
pub struct ImageViewerState {
    view: View,
    area: Bounds<Pixels>,
    image: V2,
    shown: Option<u64>,
    drag: Option<Drag>,
    focus: FocusHandle,
    playback: Entity<Playback>,
    animated: bool,
    magnified: Option<(Crop, Arc<gpui_kit::RenderImage>)>,
}

impl ImageViewerState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            view: View::Fit,
            area: Bounds::default(),
            image: (0., 0.),
            shown: None,
            drag: None,
            focus: cx.focus_handle().tab_stop(true),
            playback: cx.new(|_| Playback::default()),
            animated: false,
            magnified: None,
        }
    }

    fn window(&self) -> V2 {
        (self.area.size.width.into(), self.area.size.height.into())
    }

    /// The zoom on show, 1 being one picture pixel per screen pixel.
    pub fn zoom(&self) -> f32 {
        self.view.placed(self.image, self.window()).zoom
    }

    pub fn is_fit(&self) -> bool {
        self.view.is_fit()
    }

    pub fn navigate(&mut self, nav: Nav, cx: &mut Context<Self>) {
        self.view.nav(nav, self.image, self.window());
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Starts from fit again when `source` is a different picture.
    fn show(&mut self, source: &ImageSource, animated: bool) {
        let identity = Some(source.identity());
        if self.shown != identity {
            self.shown = identity;
            self.view = View::Fit;
            self.drag = None;
        }
        self.animated = animated;
    }

    fn pan(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let delta = position - drag.from;
        self.view.pan_from(
            drag.placed,
            (delta.x.into(), delta.y.into()),
            self.image,
            self.window(),
        );
        cx.notify();
    }

    fn begin(&mut self, button: MouseButton, position: Point<Pixels>) {
        let placed = self.view.placed(self.image, self.window());
        self.drag = Some(Drag {
            button,
            from: position,
            placed,
        });
    }

    fn wheel(&mut self, delta_y: f32, position: Point<Pixels>, cx: &mut Context<Self>) {
        let at = position - self.area.origin;
        self.view.zoom_at(
            view::wheel_factor(delta_y),
            (at.x.into(), at.y.into()),
            self.image,
            self.window(),
        );
        cx.notify();
    }

    fn paint(
        &mut self,
        area: Bounds<Pixels>,
        data: &Arc<gpui_kit::RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.area.size != area.size {
            cx.notify();
        }
        self.area = area;
        let frame = self
            .playback
            .update(cx, |playback, cx| playback.frame(data, window, cx));
        let pixels = data.size(frame);
        self.image = (pixels.width.0 as f32, pixels.height.0 as f32);
        let placed = self.view.placed(self.image, self.window());
        let origin = area.origin + {
            let at = view::origin(placed, self.window());
            point(px(at.0), px(at.1))
        };
        if placed.zoom < CRISP_ZOOM {
            self.drop_magnified(window);
            let image = Bounds::new(
                origin,
                size(
                    px(self.image.0 * placed.zoom),
                    px(self.image.1 * placed.zoom),
                ),
            );
            let _ = window.paint_image(area, image, Default::default(), data.clone(), frame, false);
            return;
        }
        let dpi = window.scale_factor();
        let device = |p: Pixels| f32::from(p) * dpi;
        let Some(crop) = paint::crop(
            data,
            frame,
            (device(origin.x), device(origin.y)),
            placed.zoom * dpi,
            [
                device(area.origin.x),
                device(area.origin.y),
                device(area.size.width),
                device(area.size.height),
            ],
        ) else {
            return;
        };
        if self.magnified.as_ref().map(|(shown, _)| shown) != Some(&crop) {
            self.drop_magnified(window);
            self.magnified = paint::magnify(data, &crop).map(|image| (crop, image));
        }
        if let Some((crop, image)) = &self.magnified {
            let [x, y, width, height] = crop.device.map(|v| v as f32 / dpi);
            let bounds = Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
            let _ = window.paint_image(bounds, bounds, Default::default(), image.clone(), 0, false);
        }
    }

    fn drop_magnified(&mut self, window: &mut Window) {
        if let Some((_, image)) = self.magnified.take() {
            let _ = window.drop_image(image);
        }
    }
}

/// A picture with zoom and pan. Keep the state in your view; pass the same
/// state each frame together with the picture.
#[derive(IntoElement)]
pub struct ImageViewer {
    id: gpui_kit::ElementId,
    state: Entity<ImageViewerState>,
    source: ImageSource,
    bindings: ViewerBindings,
    label: Option<SharedString>,
    style: StyleRefinement,
}

impl ImageViewer {
    pub fn new(
        id: impl Into<gpui_kit::ElementId>,
        state: &Entity<ImageViewerState>,
        source: impl Into<ImageSource>,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            source: source.into(),
            bindings: ViewerBindings::DEFAULT,
            label: None,
            style: StyleRefinement::default(),
        }
    }

    /// Replaces the keys and mouse buttons the viewer reacts to.
    pub fn bindings(mut self, bindings: ViewerBindings) -> Self {
        self.bindings = bindings;
        self
    }

    /// What assistive technology calls the picture; "Image viewer" by default.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
}

impl Styled for ImageViewer {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for ImageViewer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = palette();
        let (id, state, bindings) = (self.id, self.state, self.bindings);
        let loaded = self.source.load(0, window, cx);
        let animated = matches!(&loaded, Loaded::Ready(data) if data.frame_count() > 1);
        state.update(cx, |state, _| state.show(&self.source, animated));
        let (focus, playback, dragging) = {
            let state = state.read(cx);
            (
                state.focus.clone(),
                state.playback.clone(),
                state.drag.is_some(),
            )
        };

        let surface = match loaded {
            Loaded::Ready(data) => {
                let target = state.clone();
                div().absolute().inset_0().child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |_, bounds, window, cx| {
                            target.update(cx, |state, cx| state.paint(bounds, &data, window, cx));
                        },
                    )
                    .size_full(),
                )
            }
            Loaded::Pending => div()
                .absolute()
                .inset_0()
                .child(Image::loading((id.clone(), "wait")).size_full().radius(0.)),
            Loaded::Failed(reason) => div().absolute().inset_0().child(
                Image::failed((id.clone(), "error"), reason)
                    .size_full()
                    .radius(0.),
            ),
        };

        let mut viewport = div()
            .id((id.clone(), "viewport"))
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(p.sunken)
            .role(Role::Image)
            .aria_label(self.label.unwrap_or_else(|| Text::ImageViewer.get()))
            .track_focus(&focus)
            .focus_visible(crate::button::focus_ring)
            .cursor(if dragging {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .child(surface);
        for button in bindings.pan_buttons.iter().copied() {
            let (down, up, focus) = (state.clone(), state.clone(), focus.clone());
            viewport = viewport
                .on_mouse_down(button, move |event, window, cx| {
                    window.focus(&focus, cx);
                    down.update(cx, |state, _| state.begin(button, event.position));
                })
                .on_mouse_up(button, move |_, _, cx| {
                    up.update(cx, |state, cx| {
                        state.drag = None;
                        cx.notify();
                    })
                });
        }
        let (moving, leaving, wheel, keys) =
            (state.clone(), state.clone(), state.clone(), state.clone());
        let viewport = viewport
            .on_mouse_move(move |event, _, cx| {
                moving.update(cx, |state, cx| match (&state.drag, event.pressed_button) {
                    (Some(drag), Some(button)) if drag.button == button => {
                        state.pan(event.position, cx)
                    }
                    (Some(_), _) => {
                        state.drag = None;
                        cx.notify();
                    }
                    _ => {}
                })
            })
            .on_mouse_up_out(MouseButton::Left, {
                move |_, _, cx| leaving.update(cx, |state, _| state.drag = None)
            })
            .when(bindings.wheel_zooms, |viewport| {
                viewport.on_scroll(move |event, _, cx| {
                    let delta = event.delta.pixel_delta(px(LINE)).y;
                    cx.stop_propagation();
                    wheel.update(cx, |state, cx| {
                        state.wheel(delta.into(), event.position, cx)
                    });
                })
            })
            .on_key_down(move |event, _, cx| {
                let keystroke = &event.keystroke;
                let modifiers = keystroke.modifiers;
                if modifiers.control || modifiers.alt || modifiers.platform {
                    return;
                }
                if let Some(nav) = bindings.command(&keystroke.key, keystroke.key_char.as_deref()) {
                    cx.stop_propagation();
                    keys.update(cx, |state, cx| state.navigate(nav, cx));
                }
            });

        let (zoom, fit) = {
            let state = state.read(cx);
            (state.zoom(), state.is_fit())
        };
        let command = |name: &'static str, glyph: Glyph, label: Text, nav: Nav| {
            let target = state.clone();
            IconButton::new((id.clone(), name), glyph, label.get())
                .small()
                .selected(nav == Nav::Fit && fit)
                .on_click(move |_, _, cx| target.update(cx, |state, cx| state.navigate(nav, cx)))
        };
        let target = state.clone();
        let actual = Button::new((id.clone(), "actual"), Text::ImageOneToOne.get())
            .ghost()
            .small()
            .selected(zoom == 1.)
            .tooltip(Text::FitActual.get())
            .on_click(move |_, _, cx| {
                target.update(cx, |state, cx| state.navigate(Nav::Actual, cx))
            });
        let bar = text::row()
            .flex_none()
            .h(px(theme::metrics().control))
            .px(px(theme::metrics().s8))
            .gap(px(theme::metrics().s2))
            .border_t_1()
            .border_color(p.border)
            .bg(p.surface)
            .child(
                text::mono(view::percent(zoom))
                    .tabular()
                    .muted()
                    .w(px(theme::metrics().readout)),
            )
            .when(animated, |bar| {
                bar.child(play_button((id.clone(), "play").into(), &playback, cx))
            })
            .child(text::spacer())
            .child(command("fit", Glyph::ZoomFit, Text::ImageFit, Nav::Fit))
            .child(actual)
            .child(command(
                "out",
                Glyph::ZoomOut,
                Text::ViewZoomOut,
                Nav::ZoomOut,
            ))
            .child(command("in", Glyph::ZoomIn, Text::ViewZoomIn, Nav::ZoomIn));

        let mut root = div().id(id).flex().flex_col().min_h_0();
        root.style().refine(&self.style);
        root.child(viewport).child(bar)
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;
    use gpui_kit::{
        Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Render,
        RenderImage, ScrollDelta, ScrollEvent, TestAppContext,
    };
    use image::{Frame, RgbaImage};

    struct Host {
        state: Entity<ImageViewerState>,
        source: ImageSource,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(ImageViewer::new("viewer", &self.state, self.source.clone()).size_full())
        }
    }

    #[gpui_kit::test]
    fn wheel_drag_and_keys_move_the_view(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let picture = RenderImage::new(vec![Frame::new(RgbaImage::new(100, 50))]);
        let source = ImageSource::render(Arc::new(picture));
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            state: cx.new(ImageViewerState::new),
            source,
        });
        let state = host.read_with(cx, |host, _| host.state.clone());
        let draw = |cx: &mut gpui_kit::VisualTestContext| {
            cx.update(|window, cx| window.draw(cx).clear(cx))
        };
        let send = |cx: &mut gpui_kit::VisualTestContext, event: PlatformInput| {
            cx.update(|window, cx| window.dispatch_event(event, cx));
            draw(cx);
        };
        let placed = |cx: &mut gpui_kit::VisualTestContext| {
            state.read_with(cx, |state, _| {
                state.view.placed(state.image, state.window())
            })
        };
        draw(cx);
        draw(cx);
        let at = point(px(300.), px(200.));
        let modifiers = Modifiers::default();
        let fit = placed(cx).zoom;
        assert!(state.read_with(cx, |state, _| state.is_fit()));

        let scroll = ScrollEvent {
            position: at,
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..ScrollEvent::default()
        };
        send(cx, PlatformInput::Scroll(scroll));
        let zoomed = placed(cx);
        assert!(zoomed.zoom > fit, "the wheel zooms in");

        let down = |button| {
            PlatformInput::MouseDown(MouseDownEvent {
                button,
                position: at,
                modifiers,
                click_count: 1,
                first_mouse: false,
            })
        };
        send(cx, down(MouseButton::Middle));
        send(
            cx,
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at - point(px(60.), px(0.)),
                pressed_button: Some(MouseButton::Middle),
                modifiers,
            }),
        );
        send(
            cx,
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Middle,
                position: at,
                modifiers,
                click_count: 1,
            }),
        );
        assert!(placed(cx).center.0 > zoomed.center.0, "a middle drag pans");

        cx.update(|window, cx| {
            window.blur(cx);
            window.focus_next(cx);
        });
        let reachable = cx.update(|window, cx| state.read(cx).focus.is_focused(window));
        assert!(reachable, "Tab reaches the viewer");
        cx.simulate_keystrokes("1");
        assert_eq!(placed(cx).zoom, 1., "1 shows actual size");
        cx.simulate_keystrokes("0");
        assert!(
            state.read_with(cx, |state, _| state.is_fit()),
            "0 fits the window"
        );
    }
}
