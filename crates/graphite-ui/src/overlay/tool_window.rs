//! Tool windows: floating, draggable panels that leave the app usable around
//! them, on a root plugin above the app and below modal dialogs.
use crate::button::IconButton;
use crate::icons::Glyph;
use crate::strings::Text;
use crate::text;
use crate::theme::{self, palette};
use gpui_kit::base::{Root, RootPlugin};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, Bounds, Context, CursorStyle, Entity, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, point, px, size,
};
use std::rc::Rc;

type Build = Rc<dyn Fn(&mut Window, &mut App) -> ToolWindow>;
type Moved = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;
type Closed = Rc<dyn Fn(&mut Window, &mut App)>;

/// The contents of a tool window: a title bar that drags it, a body, and an
/// optional resize grip. Built on every frame it is open.
pub struct ToolWindow {
    title: SharedString,
    resizable: bool,
    body: Vec<AnyElement>,
    on_change: Option<Moved>,
    on_close: Option<Closed>,
}

impl ToolWindow {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            resizable: false,
            body: Vec::new(),
            on_change: None,
            on_close: None,
        }
    }
    pub fn resizable(mut self, resizable: bool) -> Self {
        self.resizable = resizable;
        self
    }
    /// The bounds after each move or resize, for the caller to persist.
    pub fn on_change(
        mut self,
        f: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }
    pub fn on_close(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(f));
        self
    }
}

impl ParentElement for ToolWindow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Move,
    Resize,
}

struct Open {
    id: SharedString,
    bounds: Bounds<Pixels>,
    build: Build,
}

/// The per-window tool windows, mounted by [`crate::init`] as a root plugin.
pub struct ToolWindowLayer {
    open: Vec<Open>,
    drag: Option<(usize, Grab, Point<Pixels>, Bounds<Pixels>)>,
}

impl RootPlugin for ToolWindowLayer {}

fn layer(window: &Window, cx: &App) -> Option<Entity<ToolWindowLayer>> {
    window.root::<Root>()??.read(cx).plugin::<ToolWindowLayer>()
}

/// Show tool window `id` at `bounds`, or raise it if it is already open.
pub fn open_tool_window(
    id: impl Into<SharedString>,
    bounds: Bounds<Pixels>,
    build: impl Fn(&mut Window, &mut App) -> ToolWindow + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(layer) = layer(window, cx) else {
        return;
    };
    let id = id.into();
    layer.update(cx, |layer, cx| {
        match layer.open.iter().position(|open| open.id == id) {
            Some(at) => {
                layer.raise(at);
            }
            None => layer.open.push(Open {
                id,
                bounds,
                build: Rc::new(build),
            }),
        }
        cx.notify();
    });
}

pub fn close_tool_window(id: &str, window: &mut Window, cx: &mut App) {
    if let Some(layer) = layer(window, cx) {
        layer.update(cx, |layer, cx| {
            layer.open.retain(|open| open.id != id);
            cx.notify();
        });
    }
}

/// `start` moved or resized by `delta`, kept reachable inside `viewport`.
fn dragged(
    grab: Grab,
    start: Bounds<Pixels>,
    delta: Point<Pixels>,
    viewport: gpui_kit::Size<Pixels>,
) -> Bounds<Pixels> {
    let keep = px(theme::metrics().keep_visible);
    match grab {
        Grab::Move => {
            let x =
                (start.origin.x + delta.x).clamp(keep - start.size.width, viewport.width - keep);
            let y = (start.origin.y + delta.y).clamp(px(0.), (viewport.height - keep).max(px(0.)));
            Bounds::new(point(x, y), start.size)
        }
        Grab::Resize => {
            let w = (start.size.width + delta.x).max(px(theme::metrics().tool_window_min_width));
            let h = (start.size.height + delta.y).max(px(theme::metrics().tool_window_min_height));
            Bounds::new(start.origin, size(w, h))
        }
    }
}

impl ToolWindowLayer {
    pub(crate) fn new(_: &mut Window, _: &mut Context<Self>) -> Self {
        Self {
            open: Vec::new(),
            drag: None,
        }
    }

    /// Ids of the open tool windows, back to front.
    pub fn ids(&self) -> Vec<SharedString> {
        self.open.iter().map(|open| open.id.clone()).collect()
    }

    fn raise(&mut self, at: usize) -> usize {
        let open = self.open.remove(at);
        self.open.push(open);
        self.open.len() - 1
    }

    fn grab(&mut self, at: usize, grab: Grab, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let at = self.raise(at);
        self.drag = Some((at, grab, event.position, self.open[at].bounds));
        cx.notify();
    }

    fn panel(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (id, bounds, build) = {
            let open = &self.open[at];
            (open.id.clone(), open.bounds, open.build.clone())
        };
        let spec = build(window, cx);
        let p = palette();
        let on_close = spec.on_close.clone();
        let close_id = id.clone();
        div()
            .id(("tool-window", at))
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .occlude()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(p.surface)
            .border_1()
            .border_color(p.border_strong)
            .rounded(px(theme::metrics().panel_radius))
            .shadow_lg()
            .text_color(p.text)
            .text_size(px(theme::typography().body))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.raise(at);
                    cx.notify();
                }),
            )
            .child(
                text::row()
                    .id("tool-window-title")
                    .flex_none()
                    .h(px(theme::metrics().panel_header))
                    .pl(px(theme::metrics().s12))
                    .pr(px(theme::metrics().s4))
                    .border_b_1()
                    .border_color(p.border)
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.grab(at, Grab::Move, event, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(text::heading(spec.title).flex_1())
                    .child(
                        IconButton::new("tool-window-close", Glyph::Close, Text::Close.get())
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open.retain(|open| open.id != close_id);
                                cx.notify();
                                if let Some(f) = &on_close {
                                    f(window, cx);
                                }
                            })),
                    ),
            )
            .child(
                text::column()
                    .id("tool-window-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(theme::metrics().s12))
                    .gap(px(theme::metrics().s8))
                    .children(spec.body),
            )
            .when(spec.resizable, |this| {
                this.child(
                    div()
                        .id("tool-window-grip")
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .size(px(theme::metrics().grip))
                        .cursor(CursorStyle::ResizeUpLeftDownRight)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                this.grab(at, Grab::Resize, event, cx);
                                cx.stop_propagation();
                            }),
                        ),
                )
            })
            .into_any_element()
    }

    fn end_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, ..)) = self.drag.take() else {
            return;
        };
        cx.notify();
        let Some(open) = self.open.get(at) else {
            return;
        };
        let (bounds, build) = (open.bounds, open.build.clone());
        if let Some(f) = build(window, cx).on_change {
            f(bounds, window, cx);
        }
    }
}

impl Render for ToolWindowLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panels: Vec<AnyElement> = (0..self.open.len())
            .map(|at| self.panel(at, window, cx))
            .collect();
        let viewport = window.viewport_size();
        let grab = self.drag.map(|(_, grab, ..)| grab);
        div()
            .absolute()
            .size_full()
            .children(panels)
            // While dragging, a shield takes every move so the pointer may
            // leave the panel without losing it.
            .when_some(grab, |this, grab| {
                this.child(
                    div()
                        .id("tool-window-drag")
                        .absolute()
                        .size_full()
                        .occlude()
                        .cursor(match grab {
                            Grab::Move => CursorStyle::ClosedHand,
                            Grab::Resize => CursorStyle::ResizeUpLeftDownRight,
                        })
                        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                            if let Some((at, grab, from, start)) = this.drag {
                                this.open[at].bounds =
                                    dragged(grab, start, event.position - from, viewport);
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| this.end_drag(window, cx)),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_keeps_the_panel_reachable() {
        let viewport = size(px(800.), px(600.));
        let start = Bounds::new(point(px(100.), px(100.)), size(px(300.), px(200.)));
        let cases = [
            (Grab::Move, (50., 20.), (150., 120., 300., 200.)),
            (
                Grab::Move,
                (-1000., -1000.),
                (theme::metrics().keep_visible - 300., 0., 300., 200.),
            ),
            (
                Grab::Move,
                (1000., 1000.),
                (
                    800. - theme::metrics().keep_visible,
                    600. - theme::metrics().keep_visible,
                    300.,
                    200.,
                ),
            ),
            (Grab::Resize, (40., -30.), (100., 100., 340., 170.)),
            (
                Grab::Resize,
                (-500., -500.),
                (
                    100.,
                    100.,
                    theme::metrics().tool_window_min_width,
                    theme::metrics().tool_window_min_height,
                ),
            ),
        ];
        for (grab, (dx, dy), (x, y, w, h)) in cases {
            let moved = dragged(grab, start, point(px(dx), px(dy)), viewport);
            assert_eq!(moved, Bounds::new(point(px(x), px(y)), size(px(w), px(h))));
        }
    }
}
