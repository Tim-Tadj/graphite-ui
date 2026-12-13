//! Tool switches over 10,000 visible items (graphite-ui#126):
//! `cargo bench -p graphite-ui-canvas --bench tools`. Each switch prints its
//! p50, p99 and max, and so does the first pointer move after arming a draw
//! tool, which is where snapping gathers its targets, and the first move
//! after an edit, which gathers them again. Judged against T.
use criterion::{Criterion, criterion_group, criterion_main};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    CanvasState, DrawKind, DrawTool, Item, ItemId, ItemLayer, LayerId, LayerProps, Length,
    MeasureKind, MeasureTool, Placement, Rect, SelectTool, ShapeStyle, Space2d, Stroke, Token,
    WorldRect,
};
use graphite_ui_view::{Button, Modifiers, Tool, ToolEvent, ToolStack, View2d, ViewInput};
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIDE: usize = 100;
const RUNS: usize = 200;

fn state() -> CanvasState {
    let stroke = Stroke::new(Token::Text, Length::World(0.5));
    let items = (0..SIDE * SIDE).map(|i| {
        let at = DVec2::new((i % SIDE) as f64, (i / SIDE) as f64) * 10. + 1.;
        let item: Arc<dyn Item> = Arc::new(Rect::new(
            WorldRect::new(at, at + DVec2::splat(7.)),
            ShapeStyle::filled(Token::Accent).stroke(stroke.clone()),
        ));
        (ItemId(i as u64), item, Placement::default())
    });
    let view = View2d {
        center: DVec2::splat(500.),
        ..View2d::default()
    };
    CanvasState::default()
        .with_layer(
            LayerId(0),
            LayerProps::new("items"),
            ItemLayer::from_items(items),
        )
        .with_view(view, DVec2::splat(1000.))
}

fn draw() -> Box<dyn Tool<Space2d>> {
    Box::new(DrawTool::new(DrawKind::Rectangle))
}

fn moved(cx: &CanvasState, i: usize) -> ToolEvent<DVec2> {
    let position = DVec2::new(503.3 + (i % 7) as f64, 497.1);
    ToolEvent {
        world: Some(cx.to_world(position)),
        input: ViewInput::Move {
            position,
            modifiers: Modifiers::NONE,
        },
        time: 0.,
    }
}

fn input(cx: &CanvasState, input: ViewInput) -> ToolEvent<DVec2> {
    ToolEvent {
        world: input.position().map(|p| cx.to_world(p)),
        input,
        time: 0.,
    }
}

/// A press and release at `position`, as one click.
fn click(stack: &mut ToolStack<Space2d>, cx: &mut CanvasState, position: DVec2) {
    let (button, modifiers) = (Button::Left, Modifiers::NONE);
    let down = input(
        cx,
        ViewInput::Down {
            button,
            position,
            modifiers,
            clicks: 1,
        },
    );
    stack.active_mut().event(&down, cx);
    let up = input(
        cx,
        ViewInput::Up {
            button,
            position,
            modifiers,
        },
    );
    stack.active_mut().event(&up, cx);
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

fn timed(f: impl FnOnce()) -> Duration {
    let start = Instant::now();
    f();
    start.elapsed()
}

fn tools(c: &mut Criterion) {
    let mut cx = state();
    let mut stack = ToolStack::<Space2d>::new(Box::new(SelectTool::new()));
    let (mut arm, mut draw_to_draw, mut disarm) = (vec![], vec![], vec![]);
    let (mut first_move, mut after_edit) = (vec![], vec![]);
    for i in 0..RUNS {
        arm.push(timed(|| stack.set_tool(draw(), &mut cx)));
        let event = moved(&cx, i);
        first_move.push(timed(|| {
            stack.active_mut().event(&event, &mut cx);
        }));
        draw_to_draw.push(timed(|| stack.set_tool(draw(), &mut cx)));
        disarm.push(timed(|| while stack.pop(&mut cx).is_some() {}));
        // An edit drops the kept targets; the next snap gathers them again.
        stack.set_tool(draw(), &mut cx);
        cx.layer_mut::<ItemLayer>(LayerId(0));
        let event = moved(&cx, i);
        after_edit.push(timed(|| {
            stack.active_mut().event(&event, &mut cx);
        }));
        while stack.pop(&mut cx).is_some() {}
    }
    report("arm a draw tool from Select", arm);
    report("first move after arming", first_move);
    report("draw tool to draw tool", draw_to_draw);
    report("draw tool back to Select", disarm);
    report("first move after an edit", after_edit);

    // Length measures with snap on: every first click and every second, which commits.
    stack.set_tool(Box::new(MeasureTool::new(MeasureKind::Length)), &mut cx);
    let mut clicks = vec![];
    for i in 0..RUNS * 2 {
        let at = DVec2::new(303.3 + (i % 50) as f64 * 7., 297.1 + (i % 2) as f64 * 40.);
        clicks.push(timed(|| click(&mut stack, &mut cx, at)));
    }
    report("measure click with snap on", clicks);
    while stack.pop(&mut cx).is_some() {}
    c.bench_function("tools/draw to draw, then a move", |b| {
        b.iter(|| {
            stack.set_tool(draw(), &mut cx);
            let event = moved(&cx, 0);
            black_box(stack.active_mut().event(&event, &mut cx));
        })
    });
}

criterion_group!(benches, tools);
criterion_main!(benches);
