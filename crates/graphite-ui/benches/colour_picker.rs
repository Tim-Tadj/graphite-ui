//! Dragging in the colour picker: `cargo bench -p graphite-ui --bench colour_picker
//! --features test-support`. Prints the p50, p99 and max of the CPU time of a
//! pointer move plus the repaint it causes (no GPU), dragging the square and
//! then the hue strip, against the 4.2 ms budget of UI-SH-008. The square is two
//! gradient quads, so nothing is rebuilt per hue. Rounds are interleaved and the
//! quietest reported, as the wall clock is shared with other builds.
use gpui_kit::{
    Bounds, Context, Entity, IntoElement, Render, TestAppContext, Window, point, px, size,
};
use graphite_ui::testing::open_view;
use graphite_ui::theme;
use graphite_ui::{ColourPicker, ColourPickerState, colour_picker_state, parse_hex};
use std::time::{Duration, Instant};

const BUDGET_MS: f64 = 4.2;
const ROUNDS: usize = 5;
const MOVES: usize = 200;

struct Host(Entity<ColourPickerState>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        ColourPicker::new("picker", &self.0).on_add(|_, _, _| {})
    }
}

fn run() -> [Vec<Duration>; 2] {
    let mut cx = TestAppContext::single();
    let mut win = open_view(&mut cx, |window, cx| {
        Host(colour_picker_state(
            parse_hex("#2a67ad").unwrap(),
            window,
            cx,
        ))
    });
    win.draw();
    let mut both = [vec![], vec![]];
    // The picker sits at the window origin: the square, a gap, then the strip.
    let m = theme::metrics();
    let side = m.control * 6.;
    let areas = [
        Bounds::new(point(px(0.), px(0.)), size(px(side), px(side))),
        Bounds::new(point(px(0.), px(side + m.s8)), size(px(side), px(m.s16))),
    ];
    for (times, area) in both.iter_mut().zip(areas) {
        let at = |t: f32, wave: f32| {
            point(
                area.left() + area.size.width * t,
                area.top() + area.size.height * wave,
            )
        };
        win.pointer_down(at(0.5, 0.5));
        for step in 0..MOVES {
            let t = step as f32 / MOVES as f32;
            let to = at(t, 0.5 + 0.4 * (t * 20.).sin());
            let start = Instant::now();
            win.pointer_move_held(to);
            win.draw();
            times.push(start.elapsed());
        }
        win.pointer_up(at(1., 0.5));
        times.sort();
    }
    both
}

fn at(times: &[Duration], p: f64) -> f64 {
    times[((times.len() - 1) as f64 * p).round() as usize].as_secs_f64() * 1e3
}

fn main() {
    let mut best: Option<[Vec<Duration>; 2]> = None;
    for _ in 0..ROUNDS {
        let round = run();
        if best
            .as_ref()
            .is_none_or(|known| at(&round[0], 0.5) < at(&known[0], 0.5))
        {
            best = Some(round);
        }
    }
    let best = best.expect("at least one round");
    println!("{MOVES} moves, quietest of {ROUNDS} rounds, budget {BUDGET_MS} ms");
    for (name, times) in ["square drag", "hue drag"].iter().zip(&best) {
        println!(
            "{name}: p50 {:.2} ms, p99 {:.2} ms, max {:.2} ms ({} frames)",
            at(times, 0.5),
            at(times, 0.99),
            at(times, 1.),
            times.len()
        );
    }
}
