//! A canvas of generated nodes, links and labels over a grid, drawn from
//! `VelloCpu` tiles. `GRAPHITE_CANVAS_ITEMS=100000` sets the node count,
//! `GRAPHITE_CANVAS_ROTATE=0.4` turns the view, `GRAPHITE_CANVAS_REPORT=1`
//! prints plan, raster and paint times once the tiles are drawn,
//! `GRAPHITE_CANVAS_GESTURE=select` (or `box`, `lasso`, `move`, `reshape`,
//! `snap`, `edit`) zooms in and stages that gesture mid-way, for captures,
//! `GRAPHITE_CANVAS_RULERS=1` adds rulers, a zoom control, a scale bar and
//! a minimap,
//! `GRAPHITE_UI_DARK=1` starts dark, `GRAPHITE_UI_SIZE=1280x800` sizes the
//! window and `GRAPHITE_UI_BACKGROUND=1` opens it without the focus.
use graphite_ui::gpui_kit::{
    App, AppContext, Bounds, Context, Entity, Focusable, IntoElement, ParentElement, Render,
    Styled, Window, WindowBounds, WindowOptions, application, div, open_window, px, size,
};
use graphite_ui::prelude::*;
use graphite_ui::{Assets, Commands, UndoStack};
use graphite_ui_canvas::glam::{DAffine2, DVec2};
use graphite_ui_canvas::{
    Align, Baseline, CanvasEvent, CanvasOptions, CanvasPane, CanvasRuler, CanvasView, EditKind,
    Ellipse, GridLayer, GridStyle, ImmediateLayer, Item, ItemId, ItemLayer, Label, LayerId,
    LayerProps, Length, Paint, Placement, Polyline, Rect, RulerAxis, SelectTool, ShapeStyle,
    Stroke, TextStyle, Token, WorldRect, commands,
};
use graphite_ui_view::{Button, Modifiers, SelectOp, View2d, ViewInput};
use std::sync::Arc;
use std::time::Duration;

fn env<T: std::str::FromStr>(name: &str) -> Option<T> {
    std::env::var(name).ok()?.parse().ok()
}

/// Nodes on a jittered grid, each linked to its right and lower neighbour,
/// with a label; every seventh label is rotated and every node group of
/// sixteen sits under its own small rotation.
fn scene(count: usize) -> (ItemLayer, ItemLayer) {
    let side = (count as f64).sqrt().ceil() as usize;
    let tones = [
        Token::Accent,
        Token::Info,
        Token::Success,
        Token::Warning,
        Token::Danger,
    ];
    let at = |i: usize| {
        let (x, y) = ((i % side) as f64, (i / side) as f64);
        let jitter = ((i * 7919) % 13) as f64 - 6.;
        DVec2::new(160. + x * 140. + jitter, 110. + y * 90. - jitter)
    };
    let mut nodes: Vec<(ItemId, Arc<dyn Item>, Placement)> = Vec::with_capacity(count * 2);
    let mut links: Vec<(ItemId, Arc<dyn Item>, Placement)> = Vec::with_capacity(count * 2);
    let link = Stroke::new(Paint::Faded(Token::Muted, 0.7), Length::Pixels(1.25));
    for i in 0..count {
        let p = at(i);
        let tone = tones[i % tones.len()];
        let style = ShapeStyle::filled(Paint::Faded(tone, 0.18))
            .stroke(Stroke::new(tone, Length::Pixels(1.5)));
        let body = WorldRect::new(DVec2::new(-48., -22.), DVec2::new(48., 22.));
        let turn = if (i / 16) % 5 == 4 { 0.35 } else { 0. };
        let placement = Placement::transform(DAffine2::from_angle_translation(turn, p));
        let shape: Arc<dyn Item> = if i % 9 == 0 {
            Arc::new(Ellipse::new(DVec2::ZERO, DVec2::new(48., 22.), style))
        } else {
            Arc::new(Rect::new(body, style).radius(8.))
        };
        nodes.push((ItemId(i as u64 * 2), shape, placement));
        let angle = if i % 7 == 3 { -0.5 } else { 0. };
        let text = TextStyle::default()
            .size(Length::World(13.))
            .align(Align::Center)
            .baseline(Baseline::Middle)
            .angle(angle)
            .priority((count - i) as i32);
        let label = Label::new(format!("Node {i}"), DVec2::ZERO, text);
        nodes.push((ItemId(i as u64 * 2 + 1), Arc::new(label), placement.z(1.)));
        for next in [i + 1, i + side] {
            if next < count && (next % side != 0 || next == i + side) {
                let line = Polyline::new(vec![p, at(next)], link.clone());
                links.push((
                    ItemId((i * 2 + usize::from(next != i + 1)) as u64),
                    Arc::new(line),
                    Placement::default(),
                ));
            }
        }
    }
    (ItemLayer::from_items(links), ItemLayer::from_items(nodes))
}

struct Demo {
    canvas: Entity<CanvasView>,
    rulers: Option<[Entity<CanvasRuler>; 2]>,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let count = env("GRAPHITE_CANVAS_ITEMS").unwrap_or(2_000);
        let (links, nodes) = scene(count);
        // The world origin, a fixed size at any zoom: an immediate layer of
        // shapes in pixels anchored at a world point.
        let origin = ImmediateLayer::new(|painter, _| {
            let stroke = Stroke::new(Token::Muted, Length::Pixels(1.));
            painter.push_pixels(DVec2::ZERO);
            painter.line(DVec2::new(-8., 0.), DVec2::new(8., 0.), &stroke);
            painter.line(DVec2::new(0., -8.), DVec2::new(0., 8.), &stroke);
            painter.ellipse(DVec2::ZERO, DVec2::splat(3.), &ShapeStyle::stroked(stroke));
            painter.pop_transform();
        });
        let ruled = std::env::var_os("GRAPHITE_CANVAS_RULERS").is_some();
        let mut options = CanvasOptions::default().stats(true).zoom_control(ruled);
        if ruled {
            options = options.scale_bar("mm").minimap(true);
        }
        let history = cx.new(|_| UndoStack::new());
        let canvas = cx.new(|cx| {
            let mut canvas = CanvasView::new(cx)
                .with_history(history)
                .with_options(options)
                .with_layer(
                    LayerProps::new("Grid"),
                    GridLayer::new(GridStyle::default()),
                )
                .with_layer(LayerProps::new("Links"), links)
                .with_layer(LayerProps::new("Nodes"), nodes)
                .with_layer(LayerProps::new("Origin"), origin);
            if std::env::var_os("GRAPHITE_CANVAS_GESTURE").is_some() {
                canvas = canvas.with_view(View2d {
                    center: DVec2::new(300., 165.),
                    scale: 1.4,
                    ..View2d::default()
                });
            } else if ruled {
                // Part of the scene, so the minimap has a view to outline.
                canvas = canvas.with_view(View2d {
                    center: DVec2::new(1100., 800.),
                    scale: 0.6,
                    ..View2d::default()
                });
            } else if let Some(rotation) = env::<f64>("GRAPHITE_CANVAS_ROTATE") {
                let scale = env("GRAPHITE_CANVAS_SCALE").unwrap_or(1.);
                canvas = canvas.with_view(View2d {
                    center: DVec2::new(580., 370.),
                    scale,
                    rotation,
                    ..View2d::default()
                });
            }
            // Alt-drag on empty space lassos; boxes and lassos tint what they would select.
            let select = SelectTool::new().lasso(Modifiers::ALT).preview(true);
            canvas.set_tool(Box::new(select), cx);
            let nodes = LayerId(2);
            canvas.select(
                SelectOp::Replace,
                &[(nodes, ItemId(2)), (nodes, ItemId(4))],
                cx,
            );
            canvas
        });
        Commands::register(commands(canvas.read(cx).preset()), cx).detach();
        cx.subscribe(&canvas, |_, canvas, event: &CanvasEvent, cx| {
            if let CanvasEvent::EditRequested(edit) = event {
                canvas.update(cx, |canvas, cx| {
                    copy_or_delete(canvas, &edit.kind, &edit.items, cx)
                });
            }
        })
        .detach();
        let focus = canvas.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        if std::env::var_os("GRAPHITE_CANVAS_REPORT").is_some() {
            report(canvas.clone(), cx);
        }
        if let Ok(gesture) = std::env::var("GRAPHITE_CANVAS_GESTURE") {
            stage(canvas.clone(), gesture, cx);
        }
        let rulers = ruled.then(|| {
            [RulerAxis::X, RulerAxis::Y]
                .map(|axis| cx.new(|cx| CanvasRuler::new(&canvas, axis, cx).unit("mm")))
        });
        Self { canvas, rulers }
    }
}

/// The canvas leaves copies and deletes to the application, which owns ids.
fn copy_or_delete(
    canvas: &mut CanvasView,
    kind: &EditKind,
    items: &[(LayerId, ItemId)],
    cx: &mut Context<CanvasView>,
) {
    for &(layer, id) in items {
        canvas.update_layer::<ItemLayer, _>(layer, cx, |layer| match kind {
            EditKind::Delete => _ = layer.remove(id),
            EditKind::Duplicate(by) => {
                let (Some(item), Some(at)) = (layer.get(id).cloned(), layer.placement(id)) else {
                    return;
                };
                let fresh = ItemId(layer.ids().map(|i| i.0).max().unwrap_or(0) + 1);
                let moved = DAffine2::from_translation(*by) * at.transform;
                layer.insert_placed(fresh, item, Placement::transform(moved).z(at.z));
            }
            _ => {}
        });
    }
}

/// Plays the pointer input of a gesture over nodes 0, 1 and 20 and stops
/// before its release, once the canvas has a size.
fn stage(canvas: Entity<CanvasView>, gesture: String, cx: &mut Context<Demo>) {
    cx.spawn(async move |_, cx| {
        cx.background_executor()
            .timer(Duration::from_millis(500))
            .await;
        cx.update(|cx| {
            canvas.update(cx, |canvas, cx| {
                let (body, label) = ((LayerId(2), ItemId(2)), (LayerId(2), ItemId(3)));
                let screen =
                    |canvas: &CanvasView, x: f64, y: f64| canvas.world_to_screen(DVec2::new(x, y));
                let modifiers = if gesture == "lasso" {
                    Modifiers::ALT
                } else {
                    Modifiers::NONE
                };
                let press = |at: DVec2, clicks: usize| ViewInput::Down {
                    button: Button::Left,
                    position: at,
                    modifiers,
                    clicks,
                };
                let to = |at: DVec2| ViewInput::Move {
                    position: at,
                    modifiers,
                };
                let release = |at: DVec2| ViewInput::Up {
                    button: Button::Left,
                    position: at,
                    modifiers,
                };
                // (select first, press, drag through, clicks)
                let (select, from, path, clicks): (Vec<_>, DVec2, Vec<DVec2>, usize) =
                    match gesture.as_str() {
                        "select" => (vec![], DVec2::new(326., 130.), vec![], 1),
                        "box" => (
                            vec![],
                            DVec2::new(90., 70.),
                            vec![DVec2::new(200., 120.), DVec2::new(360., 150.)],
                            1,
                        ),
                        "lasso" => (
                            vec![],
                            DVec2::new(500., 244.),
                            [
                                (505., 170.),
                                (420., 145.),
                                (330., 150.),
                                (250., 165.),
                                (240., 230.),
                                (330., 255.),
                                (420., 252.),
                            ]
                            .map(|(x, y)| DVec2::new(x, y))
                            .to_vec(),
                            1,
                        ),
                        "move" => (
                            vec![body, label],
                            DVec2::new(296., 114.),
                            vec![DVec2::new(320., 130.), DVec2::new(350., 170.)],
                            1,
                        ),
                        "reshape" => (
                            vec![body],
                            DVec2::new(344., 136.),
                            vec![DVec2::new(370., 150.), DVec2::new(392., 166.)],
                            1,
                        ),
                        "snap" => (
                            vec![body, label],
                            DVec2::new(296., 114.),
                            vec![DVec2::new(270., 160.), DVec2::new(258., 203.)],
                            1,
                        ),
                        _ => (vec![], DVec2::new(296., 114.), vec![], 2),
                    };
                canvas.select(SelectOp::Replace, &select, cx);
                let from = screen(canvas, from.x, from.y);
                canvas.input(to(from), cx);
                for click in 1..=clicks {
                    canvas.input(press(from, click), cx);
                    if path.is_empty() {
                        canvas.input(release(from), cx);
                    }
                }
                for at in path {
                    canvas.input(to(screen(canvas, at.x, at.y)), cx);
                }
            })
        });
    })
    .detach();
}

/// Prints the canvas statistics once every wanted tile is drawn.
fn report(canvas: Entity<CanvasView>, cx: &mut Context<Demo>) {
    cx.spawn(async move |_, cx| {
        let started = std::time::Instant::now();
        loop {
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let stats = cx.update(|cx| canvas.read(cx).stats());
            let late = started.elapsed() > Duration::from_secs(30);
            if late || (stats.tiles_wanted > 0 && stats.tiles_pending == 0) {
                if late {
                    println!("still drawing after 30 s: {stats:?}");
                }
                println!(
                    "item drawings {} · tiles {} drawn in {:.0} ms ({:.1} ms each) · labels {} (culled {}) · plan {:.2} ms · paint {:.2} ms",
                    stats.items_drawn,
                    stats.tiles_drawn,
                    started.elapsed().as_secs_f64() * 1e3,
                    stats.raster_ms,
                    stats.labels_drawn,
                    stats.labels_culled,
                    stats.plan_ms,
                    stats.paint_ms,
                );
                return;
            }
        }
    })
    .detach();
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let note = div()
            .absolute()
            .top(px(theme::metrics().s8))
            .left(px(theme::metrics().s8))
            .flex_none()
            .child(graphite_ui::text::small("0, 0"));
        let m = theme::metrics();
        let pane = CanvasPane::new(&self.canvas).anchor(DVec2::new(2., 2.), note);
        let root = div().size_full().bg(palette().background);
        let Some([x, y]) = self.rulers.clone() else {
            return root.child(pane);
        };
        let corner = div().flex_none().w(px(m.ruler_wide)).h(px(m.ruler));
        root.flex()
            .flex_col()
            .child(div().flex().flex_none().child(corner).child(x))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(y)
                    .child(div().flex_1().h_full().child(pane)),
            )
    }
}

fn window_options(cx: &App) -> WindowOptions {
    let parsed = std::env::var("GRAPHITE_UI_SIZE").ok().and_then(|wanted| {
        let (width, height) = wanted.split_once('x')?;
        Some((width.parse().ok()?, height.parse().ok()?))
    });
    let (width, height) = parsed.unwrap_or((1280., 800.));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        focus: std::env::var_os("GRAPHITE_UI_BACKGROUND").is_none(),
        ..WindowOptions::default()
    }
}

fn main() {
    application()
        .with_assets(Assets::default())
        .run(|cx: &mut App| {
            graphite_ui::init(cx);
            theme::set_appearance(
                theme::Appearance::from_dark(std::env::var_os("GRAPHITE_UI_DARK").is_some()),
                cx,
            );
            open_window(window_options(cx), cx, |window, cx| {
                window.set_window_title("Canvas");
                cx.new(|cx| Demo::new(window, cx))
            })
            .expect("failed to open the canvas window");
        });
}
