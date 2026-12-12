//! Box and lasso selection over 10,000 mixed items (UI-SH-001, 002, 010):
//! `cargo bench -p graphite-ui-canvas --bench select`. Each drag also prints
//! its per-move p50, p99 and max, the numbers judged against T.
use criterion::{Criterion, criterion_group, criterion_main};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    CanvasState, Item, ItemId, ItemLayer, Label, LayerId, LayerProps, Length, Placement, Polyline,
    Rect, SelectTool, ShapeStyle, Space2d, Stroke, TextStyle, Token, WorldRect,
};
use graphite_ui_view::{
    Button, Containment, Modifiers, NearestPick, Tool, ToolEvent, View2d, ViewInput,
};
use std::f64::consts::TAU;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIDE: usize = 100;
/// The press of every drag: in a gap between items.
const PRESS: DVec2 = DVec2::new(499.5, 499.5);

/// Rectangles, polylines and labels on a 1,000-unit grid, a pixel a unit.
fn state(items: impl Iterator<Item = (Arc<dyn Item>, Placement)>) -> CanvasState {
    let layer = ItemLayer::from_items(
        items
            .enumerate()
            .map(|(i, (item, at))| (ItemId(i as u64), item, at)),
    );
    let view = View2d {
        center: DVec2::splat(500.),
        ..View2d::default()
    };
    let mut cx = CanvasState::default()
        .with_layer(LayerId(0), LayerProps::new("items"), layer)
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

fn grid() -> CanvasState {
    state((0..SIDE * SIDE).map(|i| {
        let at = DVec2::new((i % SIDE) as f64, (i / SIDE) as f64) * 10. + 1.;
        (mixed(i, at), Placement::default())
    }))
}

fn event(input: ViewInput, cx: &CanvasState) -> ToolEvent<DVec2> {
    ToolEvent {
        world: input.position().map(|p| cx.to_world(p)),
        input,
        time: 0.,
    }
}

/// One drag from the press through `path`, cancelled at the end; the time of each move.
fn drag(
    cx: &mut CanvasState,
    tool: &mut dyn Tool<Space2d>,
    modifiers: Modifiers,
    path: &[DVec2],
) -> Vec<Duration> {
    let down = ViewInput::Down {
        button: Button::Left,
        position: PRESS,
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
fn lasso_path() -> Vec<DVec2> {
    (1..=256)
        .map(|i| {
            let t = i as f64 / 256. * TAU;
            PRESS + DVec2::from_angle(t) * 450. * (0.6 + 0.4 * (5. * t).sin())
        })
        .collect()
}

fn report(name: &str, mut times: Vec<Duration>) {
    times.sort_unstable();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e3;
    println!(
        "{name}: per move p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms over {} moves",
        at(0.5),
        at(0.99),
        at(1.),
        times.len()
    );
}

fn select(c: &mut Criterion) {
    let mut cx = grid();
    let drags: [(&str, SelectTool, Modifiers, Vec<DVec2>); 2] = [
        (
            "box",
            SelectTool::new().preview(true),
            Modifiers::NONE,
            box_path(),
        ),
        (
            "lasso 256",
            SelectTool::new().lasso(Modifiers::ALT).preview(true),
            Modifiers::ALT,
            lasso_path(),
        ),
    ];
    for (name, mut tool, modifiers, path) in drags {
        let times: Vec<Duration> = (0..5)
            .flat_map(|_| drag(&mut cx, &mut tool, modifiers, &path))
            .collect();
        report(name, times);
        c.bench_function(
            &format!("select/{name} drag of {} moves", path.len()),
            |b| b.iter(|| drag(&mut cx, &mut tool, modifiers, &path)),
        );
    }

    // Release hit tests at their worst: every item straddles the outline.
    let straddling_box = state((0..SIDE * SIDE).map(|i| {
        let at = DVec2::new(495., i as f64 * 0.1);
        (mixed(i, at), Placement::default())
    }));
    let window =
        [(500., -10.), (900., -10.), (900., 1010.), (500., 1010.)].map(|(x, y)| DVec2::new(x, y));
    let circle: Vec<DVec2> = (0..256)
        .map(|i| PRESS + DVec2::from_angle(i as f64 / 256. * TAU) * 400.)
        .collect();
    let straddling_lasso = state((0..SIDE * SIDE).map(|i| {
        let at = PRESS + DVec2::from_angle(i as f64 / 1e4 * TAU) * 400. - 3.5;
        (mixed(i, at), Placement::default())
    }));
    for (name, cx, outline) in [
        ("box release, all straddling", &straddling_box, &window[..]),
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

criterion_group!(benches, select);
criterion_main!(benches);
