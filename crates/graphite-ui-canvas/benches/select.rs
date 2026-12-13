//! Box and lasso selection over 10,000 mixed items (UI-SH-001, 002, 010):
//! `cargo bench -p graphite-ui-canvas --bench select`. Each drag prints its
//! per-move p50, p99 and max (the live highlight); the frame that first shows
//! a selection of every item, and the one after, print beside a quiet frame.
//! Judged against T.
use criterion::{Criterion, criterion_group, criterion_main};
use graphite_ui::gpui_kit::{
    Modifiers as Keys, MouseButton, TestAppContext, VisualTestContext, point, px,
};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    CanvasState, CanvasView, Item, ItemId, ItemKey, ItemLayer, Label, LayerId, LayerProps, Length,
    Placement, Polyline, Rect, SelectTool, ShapeStyle, Space2d, Stroke, TextStyle, Token, VelloCpu,
    WorldRect,
};
use graphite_ui_view::{
    Button, Containment, Modifiers, NearestPick, SelectOp, Tool, ToolEvent, View2d, ViewInput,
};
use std::f64::consts::{PI, TAU};
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIDE: usize = 100;
/// The press of most drags: in a gap between items.
const PRESS: DVec2 = DVec2::new(499.5, 499.5);
/// The press of a lasso drawn round the page, on its left edge.
const EDGE: DVec2 = DVec2::new(9.5, 499.5);

fn layer(items: impl Iterator<Item = (Arc<dyn Item>, Placement)>) -> ItemLayer {
    ItemLayer::from_items(
        items
            .enumerate()
            .map(|(i, (item, at))| (ItemId(i as u64), item, at)),
    )
}

/// Rectangles, polylines and labels on a 1,000-unit grid, a pixel a unit.
fn state(items: impl Iterator<Item = (Arc<dyn Item>, Placement)>) -> CanvasState {
    let view = View2d {
        center: DVec2::splat(500.),
        ..View2d::default()
    };
    let mut cx = CanvasState::default()
        .with_layer(LayerId(0), LayerProps::new("items"), layer(items))
        .with_view(view, DVec2::splat(1000.));
    cx.pick_policy = Box::new(NearestPick { radius: 0.5 });
    cx
}

fn mixed(i: usize, at: DVec2) -> Arc<dyn Item> {
    let stroke = Stroke::new(Token::Text, Length::World(0.5));
    match i % 3 {
        0 => Arc::new(Rect::new(
            WorldRect::new(at, at + DVec2::splat(7.)),
            ShapeStyle::filled(Token::Accent).stroke(stroke),
        )),
        1 => Arc::new(Polyline::new(
            [(0., 0.), (3., 7.), (5., 1.), (7., 6.)]
                .map(|(x, y)| at + DVec2::new(x, y))
                .to_vec(),
            stroke,
        )),
        _ => Arc::new(Label::new(
            format!("T{i}"),
            at,
            TextStyle::default().size(Length::World(4.)),
        )),
    }
}

fn grid_items() -> impl Iterator<Item = (Arc<dyn Item>, Placement)> {
    (0..SIDE * SIDE).map(|i| {
        let at = DVec2::new((i % SIDE) as f64, (i / SIDE) as f64) * 10. + 1.;
        (mixed(i, at), Placement::default())
    })
}

fn event(input: ViewInput, cx: &CanvasState) -> ToolEvent<DVec2> {
    ToolEvent {
        world: input.position().map(|p| cx.to_world(p)),
        input,
        time: 0.,
    }
}

/// One drag from `press` through `path`, cancelled at the end; the time of each move.
fn drag(
    cx: &mut CanvasState,
    tool: &mut dyn Tool<Space2d>,
    modifiers: Modifiers,
    press: DVec2,
    path: &[DVec2],
) -> Vec<Duration> {
    let down = ViewInput::Down {
        button: Button::Left,
        position: press,
        modifiers,
        clicks: 1,
    };
    tool.event(&event(down, cx), cx);
    let mut times = Vec::with_capacity(path.len());
    for &position in path {
        let moved = event(
            ViewInput::Move {
                position,
                modifiers,
            },
            cx,
        );
        let start = Instant::now();
        tool.event(&moved, cx);
        times.push(start.elapsed());
    }
    black_box(cx.preview().map(|p| p.len()));
    tool.cancel(cx);
    times
}

/// A circle about the press, so the box grows over every item and its
/// direction flips twice.
fn box_path() -> Vec<DVec2> {
    (1..=400)
        .map(|i| PRESS + DVec2::from_angle(i as f64 / 400. * TAU) * 480. * (i as f64 / 40.).min(1.))
        .collect()
}

/// 256 points of a five-pointed star about the press: concave, crossing back past it.
fn star_path() -> Vec<DVec2> {
    (1..=256)
        .map(|i| {
            let t = i as f64 / 256. * TAU;
            PRESS + DVec2::from_angle(t) * 450. * (0.6 + 0.4 * (5. * t).sin())
        })
        .collect()
}

/// 256 points round the page from its left edge: each new vertex's triangle
/// spans up to half the page.
fn round_path() -> Vec<DVec2> {
    (1..=256)
        .map(|i| DVec2::splat(500.) + DVec2::from_angle(PI + i as f64 / 256. * TAU) * 490.5)
        .collect()
}

fn report(name: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e3;
    println!(
        "{name}: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms over {}",
        at(0.5),
        at(0.99),
        at(1.),
        times.len()
    );
}

fn select(c: &mut Criterion) {
    let mut cx = state(grid_items());
    let lasso = || SelectTool::new().lasso(Modifiers::ALT).preview(true);
    let boxed = || SelectTool::new().preview(true);
    type Drag = (&'static str, SelectTool, Modifiers, DVec2, Vec<DVec2>);
    let drags: [Drag; 3] = [
        ("box", boxed(), Modifiers::NONE, PRESS, box_path()),
        (
            "lasso 256 star",
            lasso(),
            Modifiers::ALT,
            PRESS,
            star_path(),
        ),
        (
            "lasso 256 round",
            lasso(),
            Modifiers::ALT,
            EDGE,
            round_path(),
        ),
    ];
    for (name, mut tool, modifiers, press, path) in drags {
        for (kind, containment) in [
            ("window", Containment::Inside),
            ("crossing", Containment::Touching),
        ] {
            cx.containment = containment;
            let times: Vec<Duration> = (0..5)
                .flat_map(|_| drag(&mut cx, &mut tool, modifiers, press, &path))
                .collect();
            report(&format!("{name} {kind}, live highlight per move"), times);
            c.bench_function(
                &format!("select/{name} {kind} drag of {} moves", path.len()),
                |b| b.iter(|| drag(&mut cx, &mut tool, modifiers, press, &path)),
            );
        }
    }

    // Release hit tests over the grid, and at their worst: every item straddles the outline.
    let window = |x0: f64, y0: f64, x1: f64, y1: f64| {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| DVec2::new(x, y))
    };
    let middle = window(100.5, 100.5, 900.5, 900.5);
    let round: Vec<DVec2> = std::iter::once(EDGE).chain(round_path()).collect();
    let straddling_box = state((0..SIDE * SIDE).map(|i| {
        let at = DVec2::new(495., i as f64 * 0.1);
        (mixed(i, at), Placement::default())
    }));
    let straddle = window(500., -10., 900., 1010.);
    let circle: Vec<DVec2> = (0..256)
        .map(|i| PRESS + DVec2::from_angle(i as f64 / 256. * TAU) * 400.)
        .collect();
    let straddling_lasso = state((0..SIDE * SIDE).map(|i| {
        let at = PRESS + DVec2::from_angle(i as f64 / 1e4 * TAU) * 400. - 3.5;
        (mixed(i, at), Placement::default())
    }));
    for (name, cx, outline) in [
        ("box release", &cx, &middle[..]),
        ("lasso 256 round release", &cx, &round[..]),
        (
            "box release, all straddling",
            &straddling_box,
            &straddle[..],
        ),
        (
            "lasso 256 release, all straddling",
            &straddling_lasso,
            &circle[..],
        ),
    ] {
        for containment in [Containment::Inside, Containment::Touching] {
            let hits = cx.region_path(outline, containment).len();
            c.bench_function(
                &format!("select/{name} {containment:?} ({hits} hit)"),
                |b| b.iter(|| cx.region_path(black_box(outline), containment)),
            );
        }
    }
}

/// The frame that first shows a selection of every item, beside a quiet
/// frame, drawn in a test window (CPU time; no GPU).
fn selection_frame() {
    let mut app = TestAppContext::single();
    app.update(graphite_ui::init);
    let (canvas, cx) = app.add_window_view(|_, cx| {
        CanvasView::new(cx)
            .with_rasterizer(Arc::new(VelloCpu::default()))
            .with_layer(LayerProps::new("items"), layer(grid_items()))
    });
    let draw = |cx: &mut VisualTestContext| {
        let start = Instant::now();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let spent = start.elapsed();
        cx.run_until_parked();
        spent
    };
    canvas.update(cx, |c, cx| c.fit(cx));
    for _ in 0..10 {
        draw(cx);
    }
    let keys: Vec<ItemKey> = (0..(SIDE * SIDE) as u64)
        .map(|i| (LayerId(0), ItemId(i)))
        .collect();
    let (mut quiet, mut first, mut second, mut held) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for _ in 0..30 {
        quiet.push(draw(cx));
        let start = Instant::now();
        canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &keys, cx));
        let selected = start.elapsed();
        first.push(selected + draw(cx));
        second.push(draw(cx));
        for _ in 0..39 {
            draw(cx);
        }
        held.push(draw(cx));
        canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &[], cx));
        draw(cx);
    }
    // A box drag over every item with a live preview, still a moment
    // before its release, as a hand is.
    canvas.update(cx, |c, cx| {
        c.set_tool(Box::new(SelectTool::new().preview(true)), cx)
    });
    let screen = |world: f64, cx: &mut VisualTestContext| {
        let at = canvas.read_with(cx, |c, _| c.world_to_screen(DVec2::splat(world)));
        point(px(at.x as f32), px(at.y as f32))
    };
    let mut released = Vec::new();
    for _ in 0..30 {
        let from = screen(0.5, cx);
        cx.simulate_mouse_down(from, MouseButton::Left, Keys::default());
        for step in 1..=20 {
            let to = screen(0.5 + 999. * step as f64 / 20., cx);
            cx.simulate_mouse_move(to, MouseButton::Left, Keys::default());
            draw(cx);
        }
        for _ in 0..10 {
            draw(cx);
        }
        let to = screen(999.5, cx);
        let start = Instant::now();
        cx.simulate_mouse_up(to, MouseButton::Left, Keys::default());
        let up = start.elapsed();
        released.push(up + draw(cx));
        canvas.update(cx, |c, cx| c.select(SelectOp::Replace, &[], cx));
        draw(cx);
    }
    report("frame, nothing selected", quiet);
    report("select 10,000 and its first frame", first);
    report("select 10,000, its second frame", second);
    report("box release of 10,000 and its first frame", released);
    report("frame, 10,000 selected, settled", held);
}

fn benches(c: &mut Criterion) {
    selection_frame();
    select(c);
}

criterion_group!(group, benches);
criterion_main!(group);
