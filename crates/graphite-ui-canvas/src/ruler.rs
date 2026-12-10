//! A ruler beside a canvas, measuring one axis through its scale.
use crate::drawing::is_level;
use crate::geom::WorldRect;
use crate::scale::{LinearScale, Scale};
use crate::view::{CanvasView, PointerWatch};
use glam::DVec2;
use graphite_ui::gpui_kit::{
    App, Context, DispatchPhase, Entity, EventEmitter, Hitbox, HitboxBehavior, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, ScrollDelta, ScrollEvent, SharedString, Styled, Subscription, Window, canvas,
    div,
};
use graphite_ui::{Ruler, RulerTick};
use graphite_ui_view::{InputPreset, View2d, actions};
use std::sync::Arc;

/// Pixels a press moves before it is a pan along the ruler or a guide drag
/// across it.
const SLOP: f64 = 3.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RulerAxis {
    /// Above the canvas, measuring x.
    X,
    /// Left of the canvas, measuring y.
    Y,
}

impl RulerAxis {
    fn of(self, v: DVec2) -> f64 {
        match self {
            Self::X => v.x,
            Self::Y => v.y,
        }
    }
    fn across(self, v: DVec2) -> f64 {
        match self {
            Self::X => v.y,
            Self::Y => v.x,
        }
    }
    fn only(self, v: f64) -> DVec2 {
        match self {
            Self::X => DVec2::new(v, 0.),
            Self::Y => DVec2::new(0., v),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RulerEvent {
    /// A drag from the ruler ended over the canvas at `world`: a guide
    /// across the ruler's axis, such as a horizontal one at `world.y` from
    /// the x ruler. The application adds it.
    GuideRequested { axis: RulerAxis, world: DVec2 },
}

struct Drag {
    start: DVec2,
    last: DVec2,
    guide: Option<bool>,
}

/// A [`Ruler`] bound to a [`CanvasView`]: ticks of one axis through a
/// [`Scale`], the pointer and the selection's extent; hidden while the view
/// is rotated. The wheel zooms about the pointer, only this axis where the
/// preset zooms axes apart (`plot`); dragging along pans this axis and
/// dragging into the canvas reports [`RulerEvent::GuideRequested`]. Place it
/// flush with the canvas edge it measures.
pub struct CanvasRuler {
    view: Entity<CanvasView>,
    axis: RulerAxis,
    scale: Arc<dyn Scale>,
    unit: SharedString,
    drag: Option<Drag>,
    _watch: PointerWatch,
    _observe: Subscription,
}

impl EventEmitter<RulerEvent> for CanvasRuler {}

impl CanvasRuler {
    pub fn new(view: &Entity<CanvasView>, axis: RulerAxis, cx: &mut Context<Self>) -> Self {
        Self {
            view: view.clone(),
            axis,
            scale: Arc::new(LinearScale),
            unit: SharedString::default(),
            drag: None,
            _watch: view.read(cx).watch_pointer(),
            _observe: cx.observe(view, |_, _, cx| cx.notify()),
        }
    }
    /// The scale world coordinates are read through; linear by default.
    pub fn scale(mut self, scale: impl Scale + 'static) -> Self {
        self.scale = Arc::new(scale);
        self
    }
    pub fn unit(mut self, unit: impl Into<SharedString>) -> Self {
        self.unit = unit.into();
        self
    }

    fn local(&self, at: Point<Pixels>, cx: &App) -> DVec2 {
        let at = DVec2::new(f32::from(at.x).into(), f32::from(at.y).into());
        at - self.view.read(cx).window_origin()
    }
    fn wheel(&mut self, at: DVec2, notches: f64, cx: &mut Context<Self>) {
        let axis = self.axis;
        self.view.update(cx, |canvas, cx| {
            let size = canvas.state().size();
            let next = wheel_view(canvas.view(), canvas.preset(), axis, at, notches, size);
            canvas.set_view(next, cx);
        });
    }
    fn down(&mut self, at: DVec2) {
        self.drag = Some(Drag {
            start: at,
            last: at,
            guide: None,
        });
    }
    fn moved(&mut self, at: DVec2, cx: &mut Context<Self>) {
        let axis = self.axis;
        let Some(drag) = &mut self.drag else {
            return;
        };
        let moved = at - drag.start;
        if drag.guide.is_none() && moved.length() >= SLOP {
            drag.guide = Some(axis.of(moved).abs() < axis.across(moved).abs());
        }
        let delta = at - drag.last;
        drag.last = at;
        if drag.guide == Some(true) {
            self.view.update(cx, |canvas, cx| {
                let guide = canvas_point(canvas, at).map(|world| (axis, world));
                canvas.preview_guide(guide, cx);
            });
        } else if drag.guide == Some(false) {
            self.view.update(cx, |canvas, cx| {
                let mut next = *canvas.view();
                next.pan(axis.only(axis.of(delta)));
                canvas.set_view(next, cx);
            });
        }
    }
    fn up(&mut self, at: DVec2, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if drag.guide != Some(true) {
            return;
        }
        let world = self.view.update(cx, |canvas, cx| {
            canvas.preview_guide(None, cx);
            canvas_point(canvas, at)
        });
        if let Some(world) = world {
            cx.emit(RulerEvent::GuideRequested {
                axis: self.axis,
                world,
            });
        }
    }
}

/// The world under canvas point `at`, when it is over the canvas.
fn canvas_point(canvas: &CanvasView, at: DVec2) -> Option<DVec2> {
    let inside = WorldRect::new(DVec2::ZERO, canvas.state().size()).contains(at);
    inside.then(|| canvas.screen_to_world(at))
}

/// The view after `notches` of wheel at canvas point `at` over an `axis`
/// ruler: that axis alone where the preset binds an axis zoom, else both.
fn wheel_view(
    view: &View2d,
    preset: &InputPreset,
    axis: RulerAxis,
    at: DVec2,
    notches: f64,
    size: DVec2,
) -> View2d {
    let bindings = &preset.bindings;
    let apart = [actions::ZOOM_X, actions::ZOOM_Y]
        .iter()
        .any(|id| bindings.for_action(id).next().is_some());
    let step = bindings
        .for_action(actions::ZOOM)
        .next()
        .map_or(1.2, |b| b.params.step);
    let factor = step.powf(notches);
    let anchor = match axis {
        RulerAxis::X => DVec2::new(at.x, size.y / 2.),
        RulerAxis::Y => DVec2::new(size.x / 2., at.y),
    };
    let mut next = *view;
    if apart {
        let mut both = DVec2::ONE;
        match axis {
            RulerAxis::X => both.x = factor,
            RulerAxis::Y => both.y = factor,
        }
        next.zoom_axes_about(both, anchor, size, &preset.nav);
    } else {
        next.zoom_about(factor, anchor, size, &preset.nav);
    }
    next
}

/// The ticks of `axis` across a canvas of `size` through `scale`, in pixels
/// from its edge; `None` while the view is rotated.
fn ruler_ticks(
    view: &View2d,
    size: DVec2,
    axis: RulerAxis,
    scale: &dyn Scale,
) -> Option<Vec<RulerTick>> {
    if !is_level(view.rotation) {
        return None;
    }
    let length = axis.of(size);
    let across = size / 2. - axis.only(axis.of(size / 2.));
    let ends = [across, across + axis.only(length)].map(|p| view.to_world(p, size));
    let [a, b] = ends.map(|w| scale.inverse(axis.of(w)));
    let mut ticks: Vec<RulerTick> = scale
        .ticks(a.min(b), a.max(b), length)
        .into_iter()
        .filter_map(|tick| {
            let world = ends[0] + axis.only(scale.forward(tick.value) - axis.of(ends[0]));
            let at = axis.of(view.to_screen(world, size));
            (0.0..=length).contains(&at).then(|| {
                if tick.major {
                    RulerTick::major(at as f32, tick.label)
                } else {
                    RulerTick::minor(at as f32)
                }
            })
        })
        .collect();
    ticks.sort_by(|a, b| a.at.total_cmp(&b.at));
    if ticks.iter().all(|t| t.major) {
        // Linear between labels, as every scale without minor ticks is.
        let minor = subdivide(&ticks, length as f32);
        ticks.extend(minor);
    }
    Some(ticks)
}

/// Minor marks between and beyond evenly spaced major ones: five parts
/// where there is room, else two.
fn subdivide(majors: &[RulerTick], length: f32) -> Vec<RulerTick> {
    let [first, second, ..] = majors else {
        return Vec::new();
    };
    let gap = second.at - first.at;
    let parts = if gap >= 50. {
        5
    } else if gap >= 20. {
        2
    } else {
        return Vec::new();
    };
    let step = gap / parts as f32;
    let start = first.at - (first.at / step).floor() * step;
    (0..)
        .map(|i| start + i as f32 * step)
        .take_while(|at| *at <= length)
        .filter(|at| majors.iter().all(|m| (m.at - at).abs() > step / 2.))
        .map(RulerTick::minor)
        .collect()
}

fn listen(ruler: &Entity<CanvasRuler>, hitbox: &Hitbox, window: &mut Window) {
    let (target, area) = (ruler.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && area.is_hovered(window)
        {
            window.capture_pointer(area.id);
            target.update(cx, |this, cx| this.down(this.local(event.position, cx)));
            cx.stop_propagation();
        }
    });
    let target = ruler.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).drag.is_some() {
            target.update(cx, |this, cx| {
                this.moved(this.local(event.position, cx), cx)
            });
        }
    });
    let target = ruler.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).drag.is_some() {
            target.update(cx, |this, cx| this.up(this.local(event.position, cx), cx));
            window.release_pointer();
        }
    });
    let (target, area) = (ruler.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.should_handle_scroll(window) {
            let notches = match event.delta {
                ScrollDelta::Lines(d) => f64::from(d.y),
                ScrollDelta::Pixels(d) => f64::from(f32::from(d.y)) / 40.,
            };
            target.update(cx, |this, cx| {
                this.wheel(this.local(event.position, cx), notches, cx)
            });
            cx.stop_propagation();
        }
    });
}

impl Render for CanvasRuler {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let canvas_view = self.view.read(cx);
        let (view, size) = (*canvas_view.view(), canvas_view.state().size());
        let axis = self.axis;
        let ruler = match axis {
            RulerAxis::X => Ruler::horizontal("canvas-ruler-x"),
            RulerAxis::Y => Ruler::vertical("canvas-ruler-y"),
        };
        let ruler = if self.unit.is_empty() {
            ruler
        } else {
            ruler.unit(self.unit.clone())
        };
        let ruler = match ruler_ticks(&view, size, axis, self.scale.as_ref()) {
            None => ruler.hidden(true),
            Some(ticks) => {
                let state = canvas_view.state();
                let extent = canvas_view
                    .selection()
                    .rows()
                    .iter()
                    .filter_map(|key| state.item_bounds(*key))
                    .fold(WorldRect::EMPTY, WorldRect::union);
                let ruler = match canvas_view.pointer() {
                    Some(at) => ruler.pointer(axis.of(at) as f32),
                    None => ruler,
                };
                let ruler = ruler.ticks(ticks);
                if extent.is_empty() {
                    ruler
                } else {
                    let [a, b] = [extent.min, extent.max].map(|w| axis.of(view.to_screen(w, size)));
                    ruler.extent(a as f32, b as f32)
                }
            }
        };
        let this = cx.entity();
        let surface = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| listen(&this, &hitbox, window),
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let frame = div().relative().flex_none();
        let frame = match axis {
            RulerAxis::X => frame.w_full(),
            RulerAxis::Y => frame.h_full(),
        };
        frame
            .id(("canvas-ruler", cx.entity_id()))
            .child(ruler)
            .child(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::presets;
    use crate::scale::LogScale;

    #[test]
    fn ticks_follow_the_view_and_hide_when_turned() {
        let size = DVec2::new(400., 200.);
        let view = |x: f64, scale: f64, rotation: f64, y_up: bool| View2d {
            center: DVec2::new(x, 0.),
            scale,
            rotation,
            y_up,
            aspect: 1.,
        };
        let log = LogScale::default();
        // (view, axis, scale, then the first tick on screen and its label)
        type Case<'a> = (View2d, RulerAxis, &'a dyn Scale, Option<(f32, &'a str)>);
        let cases: [Case; 6] = [
            (
                view(0., 1., 0., false),
                RulerAxis::X,
                &LinearScale,
                Some((0., "-200")),
            ),
            (
                view(30., 1., 0., false),
                RulerAxis::X,
                &LinearScale,
                Some((70., "-100")),
            ),
            (
                view(0., 1., 0., false),
                RulerAxis::Y,
                &LinearScale,
                Some((0., "-100")),
            ),
            (
                view(0., 1., 0., true),
                RulerAxis::Y,
                &LinearScale,
                Some((0., "100")),
            ),
            (
                view(1., 100., 0., false),
                RulerAxis::X,
                &log,
                Some((100., "1")),
            ),
            (view(0., 1., 0.3, false), RulerAxis::X, &LinearScale, None),
        ];
        for (i, (v, axis, scale, expected)) in cases.into_iter().enumerate() {
            let first = ruler_ticks(&v, size, axis, scale).map(|ticks| {
                let tick = &ticks[0];
                (tick.at.round(), tick.label.clone().unwrap_or_default())
            });
            let expected = expected.map(|(at, label)| (at, SharedString::from(label)));
            assert_eq!(first, expected, "case {i}");
        }
        let ticks = ruler_ticks(&view(0., 1., 0., false), size, RulerAxis::X, &LinearScale);
        let minor = ticks.map(|t| t.iter().filter(|t| !t.major).count());
        assert_eq!(
            minor,
            Some(16),
            "four between labels a hundred pixels apart"
        );
    }

    #[test]
    fn the_wheel_zooms_one_axis_only_where_the_preset_does() {
        let size = DVec2::new(400., 200.);
        let at = DVec2::new(100., 50.);
        // (preset, axis, then the x and y scale after one notch in)
        let cases = [
            (presets::plot(), RulerAxis::X, (1.2, 1.)),
            (presets::plot(), RulerAxis::Y, (1., 1.2)),
            (presets::default(), RulerAxis::X, (1.2, 1.2)),
        ];
        for (preset, axis, (x, y)) in cases {
            let next = wheel_view(&View2d::default(), &preset, axis, at, 1., size);
            let scale = next.axis_scale();
            assert!(
                (scale - DVec2::new(x, y)).abs().max_element() < 1e-9,
                "{}",
                preset.name
            );
            // The world under the pointer stays along the ruler's axis.
            let before = View2d::default().to_world(at, size);
            let after = next.to_world(at, size);
            assert!((axis.of(before) - axis.of(after)).abs() < 1e-9);
        }
    }

    struct Host {
        canvas: Entity<CanvasView>,
        ruler: Option<Entity<CanvasRuler>>,
    }
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .size_full()
                .children(self.ruler.clone())
                .child(div().flex_1().child(self.canvas.clone()))
        }
    }

    #[gpui::test]
    fn a_guide_drag_previews_then_requests_and_rulers_watch_the_pointer(
        cx: &mut graphite_ui::gpui_kit::TestAppContext,
    ) {
        use graphite_ui::gpui_kit::{AppContext, Modifiers, point, px};
        use graphite_ui_view::ViewInput;
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;
        cx.update(graphite_ui::init);
        let (host, cx) = cx.add_window_view(|_, cx| Host {
            canvas: cx.new(CanvasView::new),
            ruler: None,
        });
        let canvas = host.read_with(cx, |h, _| h.canvas.clone());
        let notified = Rc::new(Cell::new(0));
        let count = notified.clone();
        cx.update(|_, cx| {
            cx.observe(&canvas, move |_, _| count.set(count.get() + 1))
                .detach()
        });
        let moves = |cx: &mut graphite_ui::gpui_kit::VisualTestContext| {
            notified.set(0);
            for x in [10., 20.] {
                let position = DVec2::new(x, 40.);
                let modifiers = graphite_ui_view::Modifiers::default();
                canvas.update(cx, |c, cx| {
                    c.input(
                        ViewInput::Move {
                            position,
                            modifiers,
                        },
                        cx,
                    )
                });
            }
            notified.get()
        };
        assert_eq!(moves(cx), 0, "nothing watches the pointer");
        let ruler = cx.update(|_, cx| cx.new(|cx| CanvasRuler::new(&canvas, RulerAxis::X, cx)));
        host.update(cx, |h, cx| {
            h.ruler = Some(ruler.clone());
            cx.notify()
        });
        assert_eq!(moves(cx), 2, "a ruler shows the pointer");

        let requests = Rc::new(RefCell::new(Vec::new()));
        let seen = requests.clone();
        cx.update(|_, cx| {
            cx.subscribe(&ruler, move |_, event: &RulerEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let none = Modifiers::default();
        let (from, to) = (point(px(100.), px(10.)), point(px(100.), px(120.)));
        cx.simulate_mouse_down(from, MouseButton::Left, none);
        cx.simulate_mouse_move(to, MouseButton::Left, none);
        let shown = canvas.read_with(cx, |c, _| c.guide_preview());
        assert!(matches!(shown, Some((RulerAxis::X, _))), "{shown:?}");
        cx.simulate_mouse_up(to, MouseButton::Left, none);
        assert_eq!(canvas.read_with(cx, |c, _| c.guide_preview()), None);
        let world = shown.map(|(_, world)| world).unwrap_or_default();
        assert_eq!(
            *requests.borrow(),
            [RulerEvent::GuideRequested {
                axis: RulerAxis::X,
                world
            }]
        );
    }
}
