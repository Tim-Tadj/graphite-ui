//! A small overview of a canvas's whole extent with the view outlined.
use crate::view::CanvasView;
use glam::DVec2;
use graphite_ui::gpui_kit::{
    App, Bounds, Context, DispatchPhase, Entity, Hitbox, HitboxBehavior, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, Role, ScrollDelta, ScrollEvent, StatefulInteractiveElement, Styled,
    Subscription, WeakEntity, Window, canvas, div, px,
};
use graphite_ui::strings::Text;
use graphite_ui::theme::{self, palette};
use graphite_ui_view::View2d;

/// The whole extent of a [`CanvasView`] at a coarse scale, turned with the
/// view, and the view's outline. Dragging pans the canvas, a press outside
/// the outline centres it there and the wheel zooms it. It fills its
/// parent; the canvas plans and rasterises it as a second view through the
/// same tile cache.
pub struct Minimap {
    /// Weak, so that a canvas may own its minimap.
    view: WeakEntity<CanvasView>,
    /// The world point held while dragging, and the canvas's centre then.
    grab: Option<(DVec2, DVec2)>,
    /// Its top left in the window, as last painted.
    origin: DVec2,
    _observe: Subscription,
}

impl Minimap {
    pub fn new(view: &Entity<CanvasView>, cx: &mut Context<Self>) -> Self {
        let canvas = view.downgrade();
        cx.on_release(move |_, cx| {
            if let Some(canvas) = canvas.upgrade() {
                canvas.update(cx, |canvas, cx| canvas.set_overview_size(None, cx));
            }
        })
        .detach();
        Self {
            view: view.downgrade(),
            grab: None,
            origin: DVec2::ZERO,
            _observe: cx.observe(view, |_, _, cx| cx.notify()),
        }
    }

    /// The world under a window position, through the minimap's view.
    fn world(&self, at: Point<Pixels>, cx: &App) -> Option<(DVec2, View2d)> {
        let at = DVec2::new(f32::from(at.x).into(), f32::from(at.y).into()) - self.origin;
        let canvas = self.view.upgrade()?;
        let canvas = canvas.read(cx);
        let overview = canvas.overview_view()?;
        let size = canvas.overview_size()?;
        Some((overview.to_world(at, size), overview))
    }
    fn down(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some((world, overview)), Some(canvas)) = (self.world(at, cx), self.view.upgrade())
        else {
            return;
        };
        let canvas = canvas.read(cx);
        let size = canvas.overview_size().unwrap_or(DVec2::ONE);
        let outline = canvas
            .view_corners()
            .map(|corner| overview.to_screen(corner, size));
        let local = overview.to_screen(world, size);
        let center = canvas.view().center;
        if inside(&outline, local) {
            self.grab = Some((world, center));
        } else {
            self.grab = Some((world, world));
            self.pan_to(world, cx);
        }
    }
    fn moved(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (Some((held, center)), Some((world, _))) = (self.grab, self.world(at, cx)) else {
            return;
        };
        self.pan_to(center + world - held, cx);
    }
    fn pan_to(&mut self, center: DVec2, cx: &mut Context<Self>) {
        self.view
            .update(cx, |canvas, cx| {
                let next = View2d {
                    center,
                    ..*canvas.view()
                };
                canvas.set_view(next, cx);
            })
            .ok();
    }
    fn wheel(&mut self, notches: f64, cx: &mut Context<Self>) {
        self.view
            .update(cx, |canvas, cx| {
                let size = canvas.state().size();
                let step = canvas
                    .preset()
                    .bindings
                    .for_action(graphite_ui_view::actions::ZOOM)
                    .next()
                    .map_or(1.2, |b| b.params.step);
                let mut next = *canvas.view();
                next.zoom_about(step.powf(notches), size / 2., size, &canvas.preset().nav);
                canvas.set_view(next, cx);
            })
            .ok();
    }
}

/// Whether `point` lies within the convex polygon `corners`.
fn inside(corners: &[DVec2; 4], point: DVec2) -> bool {
    let sides = (0..4).map(|i| {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        (b - a).perp_dot(point - a)
    });
    let (mut left, mut right) = (false, false);
    for side in sides {
        left |= side < 0.;
        right |= side > 0.;
    }
    !(left && right)
}

fn listen(map: &Entity<Minimap>, hitbox: &Hitbox, window: &mut Window) {
    let (target, area) = (map.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && area.is_hovered(window)
        {
            window.capture_pointer(area.id);
            target.update(cx, |this, cx| this.down(event.position, cx));
            cx.stop_propagation();
        }
    });
    let target = map.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).grab.is_some() {
            target.update(cx, |this, cx| this.moved(event.position, cx));
        }
    });
    let target = map.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).grab.is_some() {
            target.update(cx, |this, _| this.grab = None);
            window.release_pointer();
        }
    });
    let (target, area) = (map.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.should_handle_scroll(window) {
            let notches = match event.delta {
                ScrollDelta::Lines(d) => f64::from(d.y),
                ScrollDelta::Pixels(d) => f64::from(f32::from(d.y)) / 40.,
            };
            target.update(cx, |this, cx| this.wheel(notches, cx));
            cx.stop_propagation();
        }
    });
}

fn size_of(bounds: Bounds<Pixels>) -> DVec2 {
    DVec2::new(
        f32::from(bounds.size.width).into(),
        f32::from(bounds.size.height).into(),
    )
}

impl Render for Minimap {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (p, m) = (palette(), theme::metrics());
        let (sized, painted, map) = (self.view.clone(), self.view.clone(), cx.entity());
        let surface = canvas(
            move |bounds, window, cx| {
                sized
                    .update(cx, |canvas, cx| {
                        canvas.set_overview_size(Some(size_of(bounds)), cx)
                    })
                    .ok();
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                painted
                    .update(cx, |canvas, cx| canvas.paint_overview(bounds, window, cx))
                    .ok();
                let origin = DVec2::new(
                    f32::from(bounds.origin.x).into(),
                    f32::from(bounds.origin.y).into(),
                );
                map.update(cx, |this, _| this.origin = origin);
                listen(&map, &hitbox, window);
            },
        )
        .size_full();
        div()
            .id(("canvas-minimap", cx.entity_id()))
            .role(Role::Image)
            .aria_label(Text::ViewMinimap.get())
            .size_full()
            .overflow_hidden()
            .rounded(px(m.radius))
            .border_1()
            .border_color(p.border)
            .child(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::WorldRect;
    use crate::item::{ItemId, Rect};
    use crate::layer::{ItemLayer, LayerProps};
    use crate::paint::{ShapeStyle, Token};
    use graphite_ui::gpui_kit::{AppContext, Modifiers, TestAppContext, point};

    #[test]
    fn the_outline_holds_what_is_inside_it() {
        let turned = [
            DVec2::new(0., 5.),
            DVec2::new(5., 0.),
            DVec2::new(10., 5.),
            DVec2::new(5., 10.),
        ];
        for (point, expected) in [
            (DVec2::new(5., 5.), true),
            (DVec2::new(1., 1.), false),
            (DVec2::new(9., 5.), true),
            (DVec2::new(5., 11.), false),
        ] {
            assert_eq!(inside(&turned, point), expected, "{point}");
        }
    }

    struct Host {
        canvas: Entity<CanvasView>,
        map: Entity<Minimap>,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(self.canvas.clone())
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w(px(200.))
                        .h(px(100.))
                        .child(self.map.clone()),
                )
        }
    }

    #[gpui::test]
    fn the_minimap_plans_the_extent_and_moves_the_view(cx: &mut TestAppContext) {
        cx.update(graphite_ui::init);
        let mut layer = ItemLayer::new();
        for (id, x) in [(1, 0.), (2, 10000.)] {
            let rect = WorldRect::new(DVec2::new(x, 0.), DVec2::new(x + 40., 400.));
            layer.insert(
                ItemId(id),
                Rect::new(rect, ShapeStyle::filled(Token::Accent)),
            );
        }
        let view = View2d {
            center: DVec2::new(200., 200.),
            ..View2d::default()
        };
        let (host, cx) = cx.add_window_view(|_, cx| {
            let canvas = cx.new(|cx| {
                CanvasView::new(cx)
                    .with_view(view)
                    .with_layer(LayerProps::new("items"), layer)
            });
            let map = cx.new(|cx| Minimap::new(&canvas, cx));
            Host { canvas, map }
        });
        for _ in 0..4 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
        }
        let canvas = host.read_with(cx, |h, _| h.canvas.clone());
        let (overview, size) = canvas.read_with(cx, |c, _| {
            (
                c.overview_view().expect("planned"),
                c.overview_size().unwrap(),
            )
        });
        assert_eq!(size, DVec2::new(198., 98.), "inside its border");
        let ends =
            [DVec2::new(0., 200.), DVec2::new(10040., 200.)].map(|w| overview.to_screen(w, size));
        assert!(
            ends[0].x > 0. && ends[1].x < size.x && (ends[1].x - ends[0].x) > size.x * 0.8,
            "the extent fills the width: {ends:?}"
        );
        // A press outside the outline centres the view there, a drag pans it.
        let none = Modifiers::default();
        let at = |screen: DVec2| point(px(screen.x as f32 + 1.), px(screen.y as f32 + 1.));
        let target = overview.to_screen(DVec2::new(9000., 200.), size);
        cx.simulate_mouse_down(at(target), MouseButton::Left, none);
        let centre = canvas.read_with(cx, |c, _| c.view().center);
        assert!(
            centre.distance(DVec2::new(9000., 200.)) < 1. / overview.scale,
            "{centre}"
        );
        cx.simulate_mouse_move(at(target + DVec2::new(-10., 0.)), MouseButton::Left, none);
        cx.simulate_mouse_up(at(target + DVec2::new(-10., 0.)), MouseButton::Left, none);
        let moved = canvas.read_with(cx, |c, _| c.view().center) - centre;
        assert!(
            (moved.x + 10. / overview.scale).abs() < 1e-6 && moved.y.abs() < 1e-6,
            "{moved}"
        );
    }
}
