use super::*;
use crate::commands::ids;
use crate::geom::WorldRect;
use crate::plan::RasterPose;
use crate::state::CanvasEvent;
use glam::DVec2;
use graphite_ui::gpui_kit::prelude::FluentBuilder;
use graphite_ui::gpui_kit::{
    AnyElement, App, AppContext, Context, DispatchPhase, Entity, Hitbox, HitboxBehavior,
    InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, ModifiersChangedEvent,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PinchEvent, Pixels, Point, Render,
    RenderOnce, ScrollEvent, Styled, ViewElement, Window, canvas, div, px,
};
use graphite_ui::strings::Text;
use graphite_ui::theme::{self, palette};
use graphite_ui::{RunCommand, TEXT_INPUT, UndoStack};
use graphite_ui_view::{
    QualityBadge, RenderBackend, ScaleBar, StatsOverlay, ViewInfo, ViewInput, ZoomControl,
    run_hooks,
};
use std::time::Instant;

pub(super) fn listen(view: &Entity<CanvasView>, hitbox: &Hitbox, window: &mut Window) {
    let origin = hitbox.bounds.origin;
    let local = move |p: Point<Pixels>| {
        DVec2::new(
            f32::from(p.x - origin.x).into(),
            f32::from(p.y - origin.y).into(),
        )
    };
    let relative = move |mut input: ViewInput, at: Point<Pixels>| {
        let at = local(at);
        match &mut input {
            ViewInput::Scroll(s) => s.position = at,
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
        if phase != DispatchPhase::Bubble {
            return;
        }
        let (hovered, pressed) = (area.is_hovered(window), target.read(cx).pressed > 0);
        if hovered || pressed {
            target.update(cx, |this, cx| {
                // A button held over the canvas is no longer down: its
                // release went to another window or element.
                if pressed && event.pressed_button.is_none() {
                    this.lose_input(cx);
                }
                this.handle(relative(event.into(), event.position), cx)
            });
        } else if target.read(cx).hovered {
            target.update(cx, |this, cx| {
                this.hovered = false;
                if this.armed.cursor.is_some() {
                    cx.notify();
                }
            });
        }
    });
    let target = view.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && target.read(cx).pressed > 0 {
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

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let began = Instant::now();
        let current = palette();
        if current != self.palette {
            self.palette = current;
            self.revisions.all();
            self.plan = None;
            self.retire_sprites();
        }
        if !self.hooks.is_empty() {
            let now = self.now();
            self.clock
                .advance(self.hooked.map_or(0., |then| now - then));
            let more = run_hooks(&mut self.hooks, &self.clock, &mut self.state);
            self.hooked = more.then_some(now);
            if more {
                window.request_animation_frame();
            }
        }
        self.collect_changes();
        if let Some(transition) = &self.transition {
            let now = self.now();
            let (view, done) = (transition.sample(now), transition.done(now));
            if done {
                self.transition = None;
            } else {
                window.request_animation_frame();
            }
            let view = self.constraint.constrain(view, self.state.size);
            if view != self.state.view {
                self.state.view = view;
                if done {
                    self.raster = RasterPose::of(&view);
                } else {
                    self.follow_raster(cx);
                }
                self.plan = None;
                cx.emit(CanvasEvent::ViewChanged(view));
            }
        }
        if let Some(last) = self.glide {
            let now = self.now();
            match self.inertia.step(now - last, &self.preset.nav) {
                Some(delta) if !graphite_ui::motion::reduced(cx) => {
                    self.glide = Some(now);
                    let mut next = self.state.view;
                    next.pan(delta);
                    self.apply_view(next, cx);
                    window.request_animation_frame();
                }
                _ => {
                    self.glide = None;
                    self.inertia.stop();
                }
            }
        }
        // A canvas may move to another window, whose focus and activation it
        // follows from then on.
        let id = window.window_handle().window_id();
        if self._focus_watch.as_ref().is_none_or(|(of, _)| *of != id) {
            let blur = cx.on_blur(&self.focus, window, |this, _, cx| this.lose_input(cx));
            let active = cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.lose_input(cx);
                }
            });
            self._focus_watch = Some((id, [blur, active]));
        }
        let (sized, painted) = (cx.entity(), cx.entity());
        let surface = canvas(
            move |bounds, window, cx| {
                let pixel = window.scale_factor();
                sized.update(cx, |this, cx| this.prepaint(bounds, pixel, cx));
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                painted.update(cx, |this, cx| this.paint(bounds, window, cx));
                if let Some(cursor) = painted.read(cx).cursor() {
                    window.set_cursor_style(cursor_style(cursor), &hitbox);
                }
                listen(&painted, &hitbox, window);
            },
        )
        .absolute()
        .size_full();
        let editor = self.editor_element(window, cx);
        self.frame_work = began.elapsed().as_secs_f64() * 1e3;
        if self.options.minimap != self.minimap.is_some() {
            let canvas = cx.entity();
            self.minimap =
                (self.options.minimap).then(|| cx.new(|cx| crate::Minimap::new(&canvas, cx)));
        }
        let minimap = self
            .minimap
            .clone()
            .map(|map| div().occlude().w(px(MINIMAP.0)).h(px(MINIMAP.1)).child(map));
        let background = self.options.background.resolve(&self.palette);
        let metrics = theme::metrics();
        let stats = self
            .options
            .stats
            .then(|| StatsOverlay::new(ViewInfo::stats(self)));
        let badge = self.options.backend_badge.then(|| {
            let mut badge = QualityBadge::new("canvas-quality", ViewInfo::quality(self));
            if let Some(RenderBackend::Cpu(reason)) = &self.backend {
                badge = badge
                    .label(Text::CanvasCpu.get())
                    .tip(Text::CanvasCpuTip.fill(&[("reason", &reason.describe())]));
            }
            badge
        });
        let zoom = self.options.zoom_control.then(|| {
            let canvas = cx.entity();
            let control = ZoomControl::new("canvas-zoom")
                .zoom(self.state.view.scale)
                .on_command(move |id, _, cx| {
                    canvas.update(cx, |canvas, cx| canvas.run_command(id, cx));
                });
            div().occlude().child(control)
        });
        let scale_bar = self.options.scale_bar.clone().map(|unit| {
            let bar = ScaleBar::new(Some(1. / self.state.view.scale)).unit(unit);
            div()
                .px(px(metrics.s8))
                .py(px(metrics.s4))
                .rounded(px(metrics.radius))
                .border_1()
                .border_color(self.palette.border)
                .bg(self.palette.surface)
                .child(bar)
        });
        // While an entry takes typed text, a shortcut that types a
        // character (`-` to zoom out) is off, as in a text field.
        let typing = self.prompt.is_some() || self.state.typing();
        div()
            .when(typing, |d| d.key_context(TEXT_INPUT))
            .track_focus(&self.focus)
            // Keys typed into the text editor are not the canvas's.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.state.editing.is_some() {
                    return;
                }
                let key = event.keystroke.key.as_str();
                if this.prompt_key(key, cx) {
                    return;
                }
                let m = event.keystroke.modifiers;
                let text = event.keystroke.key_char.as_deref();
                if let Some(text) = text.filter(|t| !t.chars().any(char::is_control))
                    && !(m.control || m.alt || m.platform)
                    && this.type_text(text, cx)
                {
                    return;
                }
                this.handle(event.into(), cx)
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if this.state.editing.is_none() {
                    this.handle(event.into(), cx)
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &ModifiersChangedEvent, _, cx| {
                if this.state.editing.is_none() {
                    this.handle(event.into(), cx)
                }
            }))
            .on_action(cx.listener(|this, action: &RunCommand, window, cx| {
                let undo = action.id == ids::UNDO;
                if let Some(history) = this
                    .history
                    .clone()
                    .filter(|_| undo || action.id == ids::REDO)
                {
                    // The step updates this canvas, so it runs once this update is done.
                    window.defer(cx, move |window, cx| {
                        if undo {
                            UndoStack::undo(&history, window, cx);
                        } else {
                            UndoStack::redo(&history, window, cx);
                        }
                    });
                } else if !this.run_command(&action.id, cx) {
                    cx.propagate();
                }
            }))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(background)
            .child(surface)
            .children(editor)
            .children(self.pill_element())
            .children(self.prompt_element())
            .child(corners(badge, zoom, scale_bar, minimap, stats))
    }
}

/// The canvas's own overlays in its corners, in rows and columns so that
/// none covers another at any size: a long statistics line shrinks the
/// space between, and the minimap stands above the statistics.
pub(super) fn corners(
    top_left: Option<impl IntoElement>,
    top_right: Option<impl IntoElement>,
    bottom_left: Option<impl IntoElement>,
    minimap: Option<impl IntoElement>,
    stats: Option<impl IntoElement>,
) -> impl IntoElement {
    fn slot(name: &'static str, element: Option<impl IntoElement>) -> Option<impl IntoElement> {
        element.map(|element| div().debug_selector(|| name.into()).child(element))
    }
    let gap = px(theme::metrics().s8);
    let row = || div().flex().flex_none().gap(gap);
    div()
        .absolute()
        .size_full()
        .p(gap)
        .flex()
        .flex_col()
        .justify_between()
        .child(
            row()
                .items_start()
                .children(slot("canvas-badge", top_left))
                .child(div().flex_1())
                .children(slot("canvas-zoom", top_right)),
        )
        .child(
            row()
                .items_end()
                .children(slot("canvas-scale-bar", bottom_left))
                .child(div().flex_1())
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .gap(px(theme::metrics().s4))
                        .children(slot("canvas-minimap", minimap))
                        .children(slot("canvas-stats", stats)),
                ),
        )
}

/// A canvas with GPUI elements laid over it: free children positioned by the
/// caller, and children anchored to world points that follow the view.
pub struct CanvasPane {
    view: Entity<CanvasView>,
    children: Vec<AnyElement>,
    anchored: Vec<(DVec2, AnyElement)>,
}

impl CanvasPane {
    pub fn new(view: &Entity<CanvasView>) -> Self {
        Self {
            view: view.clone(),
            children: Vec::new(),
            anchored: Vec::new(),
        }
    }
    /// Puts the top left corner of `element` where `world` is drawn; it is
    /// left out while that point is off the canvas.
    pub fn anchor(mut self, world: DVec2, element: impl IntoElement) -> Self {
        self.anchored.push((world, element.into_any_element()));
        self
    }
}

impl IntoElement for CanvasPane {
    type Element = ViewElement<Self>;
    fn into_element(self) -> Self::Element {
        ViewElement::new(self)
    }
}

impl ParentElement for CanvasPane {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for CanvasPane {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let view = self.view.read(cx);
        let frame = WorldRect::new(DVec2::ZERO, view.state.size);
        let anchored: Vec<_> = self
            .anchored
            .into_iter()
            .filter_map(|(world, element)| {
                let at = view.world_to_screen(world);
                frame.contains(at).then(|| {
                    div()
                        .absolute()
                        .left(px(at.x as f32))
                        .top(px(at.y as f32))
                        .child(element)
                })
            })
            .collect();
        div()
            .relative()
            .size_full()
            .child(self.view)
            .children(anchored)
            .children(self.children)
    }
}
