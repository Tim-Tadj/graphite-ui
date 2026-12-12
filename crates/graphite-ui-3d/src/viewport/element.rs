use super::*;
use crate::cube::{self};
use crate::overlay;
use glam::{DVec2, DVec3, Vec2};
use graphite_ui::RunCommand;
use graphite_ui::gpui_kit::{
    AnyElement, App, Context, DispatchPhase, Entity, Hitbox, HitboxBehavior, InteractiveElement,
    IntoElement, ModifiersChangedEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PinchEvent, Pixels, Point, Render, RenderOnce, Rgba, ScrollEvent, Styled,
    ViewElement, Window, canvas, div, px,
};
use graphite_ui::strings::Text;
use graphite_ui::theme::palette;
use graphite_ui_view::{
    Cause, Degraded, QualityBadge, RenderBackend, ScaleBar, StatsOverlay, ViewInfo, ViewInput,
    ZoomControl,
};

pub(super) fn listen(view: &Entity<Viewport3d>, hitbox: &Hitbox, window: &mut Window) {
    let origin = hitbox.bounds.origin;
    let relative = move |mut input: ViewInput, at: Point<Pixels>| {
        let at = DVec2::new(
            f32::from(at.x - origin.x).into(),
            f32::from(at.y - origin.y).into(),
        );
        match &mut input {
            ViewInput::Scroll(sample) => sample.position = at,
            ViewInput::Pinch { position, .. }
            | ViewInput::Down { position, .. }
            | ViewInput::Move { position, .. }
            | ViewInput::Up { position, .. } => *position = at,
            _ => {}
        }
        input
    };
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            window.capture_pointer(area.id);
            let focus = target.read(cx).focus.clone();
            window.focus(&focus, cx);
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            cx.stop_propagation();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
        let hovered = area.is_hovered(window);
        if phase == DispatchPhase::Bubble && (hovered || target.read(cx).router.is_pressed()) {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx);
                if !hovered {
                    this.pointer = None;
                }
            });
        }
    });
    let target = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).router.is_pressed() {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            window.release_pointer();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.should_handle_scroll(window) {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            cx.stop_propagation();
        }
    });
    let (target, area) = (view.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &PinchEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && area.is_hovered(window) {
            target.update(cx, |this, cx| {
                this.handle(relative(event.into(), event.position), cx)
            });
            cx.stop_propagation();
        }
    });
}

impl Render for Viewport3d {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = self
            .options
            .background
            .unwrap_or_else(|| rgb(palette().sunken));
        if background != self.background {
            self.background = background;
            self.invalidate(cx);
        }
        if !self.focus.is_focused(window) && !self.router.held().is_empty() {
            for action in self.router.cancel() {
                self.act(action, cx);
            }
        }
        if !self.focus.is_focused(window) && !self.held_moves.is_empty() {
            self.release_moves(cx);
        }
        let (now, reduced) = (self.now(), graphite_ui::motion::reduced(cx));
        if self.animate(now, reduced, cx) {
            window.request_animation_frame();
        }
        let zoom = self.options.zoom_control.then(|| {
            let view = cx.entity();
            overlay::zoom_control(
                ZoomControl::new("viewport-zoom").on_command(move |id, _, cx| {
                    view.update(cx, |view, cx| view.run_command(id, cx));
                }),
            )
        });
        let scale_bar = self
            .shown
            .as_ref()
            .filter(|_| self.options.scale_bar)
            .map(|_| {
                let bar = ScaleBar::new(self.units_per_pixel()).unit(self.options.unit);
                overlay::scale_bar(bar, self.focus_note())
            });
        let (sized, painted) = (cx.entity(), cx.entity());
        let surface = canvas(
            move |bounds, window, cx| {
                let logical = Vec2::new(bounds.size.width.into(), bounds.size.height.into());
                let scale = window.scale_factor();
                sized.update(cx, |this, cx| this.resize(logical, scale, cx));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                painted.update(cx, |this, _| this.paint(bounds, window));
                listen(&painted, &hitbox, window);
            },
        )
        .absolute()
        .size_full();
        let [red, green, blue] = self.background;
        let pivot = self
            .controller
            .pivot()
            .filter(|_| self.orbiting)
            .and_then(|pivot| self.screen_position(pivot))
            .map(overlay::pivot_marker);
        let shown = self.shown.as_ref();
        let labels: Vec<_> = (self.measurements.iter())
            .flat_map(|m| m.overlay(DVec3::Z, self.options.unit).labels)
            .chain(self.overlay.labels.iter().cloned())
            .filter_map(|(world, text)| Some(overlay::label(self.screen_position(world)?, text)))
            .collect();
        let marker = (self.tool_cx.snap.as_ref())
            .filter(|_| self.tools.active().id() != "navigate")
            .and_then(|snap| self.screen_position(snap.position))
            .map(overlay::snap_marker);
        let outline = (self.overlay.outline.len() > 1)
            .then(|| overlay::outline(self.overlay.outline.clone()));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                this.set_shift(event.modifiers.shift, cx);
                this.handle(event.into(), cx)
            }))
            .on_action(cx.listener(|this, action: &RunCommand, _, cx| {
                if !this.run_command(&action.id, cx) {
                    cx.propagate();
                }
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(Rgba {
                r: f32::from(red) / 255.,
                g: f32::from(green) / 255.,
                b: f32::from(blue) / 255.,
                a: 1.,
            })
            .child(surface)
            .children(
                shown.filter(|_| self.options.gizmo).map(|_| {
                    cube::view_cube(cx.entity(), &self.camera, self.cube_labels(), self.cube)
                }),
            )
            .children(pivot)
            .children(outline)
            .children(labels)
            .children(marker)
            .child(overlay::corners(
                zoom,
                shown
                    .filter(|_| self.options.legend)
                    .and_then(|shown| shown.scene.legend())
                    .map(|legend| overlay::legend(&legend)),
                scale_bar,
                shown
                    .filter(|_| self.options.stats)
                    .map(|_| StatsOverlay::new(ViewInfo::stats(self))),
            ))
    }
}

/// A viewport with elements laid over it. Children are positioned by the
/// caller, relative to the viewport; one that takes clicks should
/// `occlude()` so the viewport does not act on them too.
pub struct ViewportPane {
    view: Entity<Viewport3d>,
    children: Vec<AnyElement>,
    anchored: Vec<(DVec3, AnyElement)>,
}

impl ViewportPane {
    pub fn new(view: &Entity<Viewport3d>) -> Self {
        Self {
            view: view.clone(),
            children: Vec::new(),
            anchored: Vec::new(),
        }
    }
    /// Puts the top left corner of `element` where `world` is drawn, and
    /// leaves it out while that point is out of view.
    pub fn anchor(mut self, world: DVec3, element: impl IntoElement) -> Self {
        self.anchored.push((world, element.into_any_element()));
        self
    }
}

impl IntoElement for ViewportPane {
    type Element = ViewElement<Self>;

    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl ParentElement for ViewportPane {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ViewportPane {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let view = self.view.read(cx);
        // Drawing on the CPU is a lasting reduction even where every kind
        // keeps its features, so the badge shows it.
        let badge = view.options.backend_badge.then(|| {
            let mut quality = view.quality().clone();
            let cpu = match view.backend() {
                Some(RenderBackend::Cpu(reason)) => Some(*reason),
                _ => None,
            };
            if cpu.is_some() {
                quality.push("renderer", Degraded::Reduced, Cause::CpuBackend);
            }
            let mut badge = QualityBadge::new("viewport-quality", quality);
            if let Some(reason) = cpu {
                badge = badge
                    .label(Text::Viewport3dCpu.get())
                    .tip(Text::Viewport3dCpuTip.fill(&[("reason", &reason.describe())]));
            }
            let margin = px(graphite_ui::theme::metrics().s8);
            div().absolute().top(margin).left(margin).child(badge)
        });
        let anchored: Vec<_> = self
            .anchored
            .into_iter()
            .filter_map(|(world, element)| {
                let at = view.screen_position(world)?;
                Some(div().absolute().left(at.x).top(at.y).child(element))
            })
            .collect();
        div()
            .relative()
            .size_full()
            .child(self.view)
            .children(badge)
            .children(anchored)
            .children(self.children)
    }
}
