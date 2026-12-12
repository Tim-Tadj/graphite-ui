//! Auto-fit and leader routing per keystroke and pointer move (UI-MK-002,
//! 003): `cargo bench -p graphite-ui-canvas --bench text`. Each also prints
//! its p50, p99 and max, the numbers judged against T.
use criterion::{Criterion, criterion_group, criterion_main};
use graphite_ui_canvas::glam::DVec2;
use graphite_ui_canvas::leader::{Knee, Side, route};
use graphite_ui_canvas::{AutoFit, Length, TextItem, TextStyle, WorldRect};
use std::hint::black_box;
use std::time::{Duration, Instant};

/// Prints the p50, p99 and max of `run` over `rounds`.
fn spread(name: &str, rounds: usize, mut run: impl FnMut(usize)) {
    let mut times: Vec<Duration> = (0..rounds)
        .map(|i| {
            let start = Instant::now();
            run(i);
            start.elapsed()
        })
        .collect();
    times.sort();
    let at = |q: f64| times[((times.len() - 1) as f64 * q) as usize];
    println!(
        "{name}: p50 {:?} p99 {:?} max {:?}",
        at(0.5),
        at(0.99),
        at(1.)
    );
}

fn text(c: &mut Criterion) {
    let words: Vec<String> = (0..500).map(|i| format!("word{}", i % 37)).collect();
    let body = words.join(" ");
    let style = TextStyle::default().size(Length::World(12.));
    let fit = AutoFit {
        max_width: 240.,
        ..AutoFit::ems(12.)
    };
    let item = TextItem::new(body.clone(), DVec2::ZERO, style).auto_fit(fit);
    // Each keystroke adds a character at the end, as typing does.
    let typed: Vec<String> = (0..64)
        .map(|i| format!("{body}{}", "x".repeat(i)))
        .collect();
    c.bench_function("auto_fit_500_words_keystroke", |b| {
        let mut i = 0;
        b.iter(|| {
            i = (i + 1) % typed.len();
            black_box(item.with_text(typed[i].clone()))
        })
    });
    spread("auto-fit keystroke, 500 words", 500, |i| {
        black_box(item.with_text(typed[i % typed.len()].clone()));
    });
    let text_box = WorldRect::new(DVec2::new(100., 100.), DVec2::new(300., 160.));
    let tips: Vec<DVec2> = (0..1000)
        .map(|i| DVec2::from_angle(i as f64 * 0.01) * 200. + text_box.center())
        .collect();
    let knee = Knee::Auto { stub: 18. };
    c.bench_function("route_pointer_move", |b| {
        let (mut i, mut side) = (0, None::<Side>);
        b.iter(|| {
            i = (i + 1) % tips.len();
            let leader = route(black_box(tips[i]), &text_box, knee, side);
            side = Some(leader.side);
            leader
        })
    });
    let mut side = None;
    spread("route per pointer move", 10_000, |i| {
        side = Some(route(tips[i % tips.len()], &text_box, knee, side).side);
    });
}

criterion_group!(benches, text);
criterion_main!(benches);
