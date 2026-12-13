//! A measure tool's pointer move with snapping over 10,000 items, ortho or
//! polar tracking, an open typed entry and a readout callback (UI-ME-002):
//! `cargo bench -p graphite-ui-canvas --bench measure`. Each also prints its
//! per-move p50, p99 and max, the numbers judged against T.
use criterion::{Criterion, criterion_group, criterion_main};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::{
    Calibration, CanvasState, DecimalUnits, Item, ItemId, ItemLayer, LayerId, LayerProps, Length,
    MeasureKind, MeasureTool, Placement, Polyline, Readout, Stroke, Token, UnitFormat,
};
use graphite_ui_view::{Button, Modifiers, Tool, ToolEvent, View2d, ViewInput};
use std::f64::consts::TAU;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIDE: usize = 100;

/// Polylines on a 1,000-unit grid, a pixel a unit, to snap to.
fn state() -> CanvasState {
    let stroke = Stroke::new(Token::Text, Length::World(0.5));
    let items = (0..SIDE * SIDE).map(|i| {
        let at = DVec2::new((i % SIDE) as f64, (i / SIDE) as f64) * 10. + 1.;
        let points = [(0., 0.), (3., 7.), (5., 1.), (7., 6.)]
            .map(|(x, y)| at + DVec2::new(x, y))
            .to_vec();
        let item: Arc<dyn Item> = Arc::new(Polyline::new(points, stroke.clone()));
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

fn event(input: ViewInput, cx: &CanvasState) -> ToolEvent<DVec2> {
    ToolEvent {
        world: input.position().map(|p| cx.to_world(p)),
        input,
        time: 0.,
    }
}

fn tool() -> MeasureTool {
    let units = DecimalUnits::new("m", 2);
    MeasureTool::new(MeasureKind::Polyline)
        .scale(Calibration::uniform(0.02))
        .typed_input(true)
        .readout(move |p| {
            Readout::new()
                .text(format!("{} {:.0}°", units.length(p.length), p.angle))
                .text(p.measurement.readout(&p.scale, &units))
        })
}

/// Places three points, opens `typed` if any, then moves round a circle;
/// the time of each move.
fn run(cx: &mut CanvasState, tool: &mut MeasureTool, typed: &str) -> Vec<Duration> {
    let none = Modifiers::NONE;
    for at in [(500., 500.), (620., 505.), (640., 610.)] {
        let position = DVec2::from(at);
        let down = ViewInput::Down {
            button: Button::Left,
            position,
            modifiers: none,
            clicks: 1,
        };
        tool.event(&event(down, cx), cx);
        let up = ViewInput::Up {
            button: Button::Left,
            position,
            modifiers: none,
        };
        tool.event(&event(up, cx), cx);
    }
    if !typed.is_empty() {
        tool.event(&event(ViewInput::Text(typed.to_owned().into()), cx), cx);
    }
    let times = (0..400)
        .map(|i| {
            let position = DVec2::new(640., 610.) + DVec2::from_angle(i as f64 / 400. * TAU) * 300.;
            let moved = event(
                ViewInput::Move {
                    position,
                    modifiers: none,
                },
                cx,
            );
            let start = Instant::now();
            tool.event(&moved, cx);
            start.elapsed()
        })
        .collect();
    black_box(cx.typing());
    while tool.cancel(cx) {}
    times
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

fn measure(c: &mut Criterion) {
    let mut cx = state();
    let mut tool = tool();
    tool.activate(&mut cx);
    // (name, ortho, polar steps, typed)
    let cases: [(&str, bool, &[f32], &str); 3] = [
        ("snap and readout", false, &[], ""),
        ("snap, polar 15 and a typed 4.5<30", false, &[15.], "4.5<30"),
        ("snap, ortho and a typed 4.5", true, &[], "4.5"),
    ];
    for (name, ortho, polar, typed) in cases {
        cx.ortho_lock = ortho;
        cx.polar_angles = polar.to_vec();
        let times: Vec<Duration> = (0..5)
            .flat_map(|_| run(&mut cx, &mut tool, typed))
            .collect();
        report(name, times);
        c.bench_function(&format!("measure/{name}, 400 moves"), |b| {
            b.iter(|| run(&mut cx, &mut tool, typed))
        });
    }
}

criterion_group!(benches, measure);
criterion_main!(benches);
